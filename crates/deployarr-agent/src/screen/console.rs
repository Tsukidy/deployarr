//! [`Screen`], which puts the views on the Windows console and reads its
//! keys.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows::Win32::System::Console::{
    BACKGROUND_BLUE, BACKGROUND_GREEN, BACKGROUND_RED, CHAR_INFO, CHAR_INFO_0, CONSOLE_CURSOR_INFO,
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CONSOLE_TEXTMODE_BUFFER, COORD,
    CreateConsoleScreenBuffer, ENABLE_EXTENDED_FLAGS, FOREGROUND_BLUE, FOREGROUND_GREEN,
    FOREGROUND_INTENSITY, FOREGROUND_RED, FlushConsoleInputBuffer, GetConsoleMode,
    GetConsoleScreenBufferInfo, GetConsoleWindow, GetLargestConsoleWindowSize, INPUT_RECORD,
    KEY_EVENT, KEY_EVENT_RECORD, ReadConsoleInputW, SMALL_RECT, SetConsoleActiveScreenBuffer,
    SetConsoleCursorInfo, SetConsoleCursorPosition, SetConsoleMode, SetConsoleScreenBufferSize,
    SetConsoleWindowInfo, WriteConsoleOutputW,
};
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_F8, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, ShowWindow};
use windows::core::PWSTR;

use super::{Ask, Frame, Key, Size, Style, View};

/// How often the input thread checks whether the screen was dropped, in
/// milliseconds.
const STOP_CHECK_MS: u32 = 100;

/// The full-screen console screen.
///
/// It draws into a screen buffer of its own, so nothing that a child process
/// writes to the console it inherited changes the screen. A thread reads the
/// keys all the time, so F8 works in every view, and also while the agent is
/// busy and shows progress.
pub struct Screen {
    buffer: Buffer,
    /// What the buffer shows, so an equal frame is not written again.
    shown: Option<(Size, Frame)>,
    keys: Receiver<Key>,
    input: Arc<OwnedHandle>,
    /// The mode that the console's input had before.
    input_mode: CONSOLE_MODE,
    command_prompts: Arc<CommandPrompts>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

impl Screen {
    /// Takes over the process's console. With `f8`, the boot image's F8
    /// setting, F8 opens a command prompt.
    ///
    /// # Errors
    ///
    /// The error of the console call that failed, such as when the process
    /// has no console.
    pub fn open(f8: bool) -> io::Result<Self> {
        let input = Arc::new(open_input()?);
        let mut input_mode = CONSOLE_MODE::default();
        // SAFETY: the handle is open, and `input_mode` is valid for the call.
        unsafe { GetConsoleMode(handle(&input), &raw mut input_mode) }?;
        let buffer = Buffer::create()?;
        buffer.fill_the_screen()?;
        // The mode leaves out `ENABLE_PROCESSED_INPUT`, with which Ctrl+C
        // ends the agent, and `ENABLE_QUICK_EDIT_MODE`, with which a click
        // stops the output.
        // SAFETY: the handle is open.
        unsafe { SetConsoleMode(handle(&input), ENABLE_EXTENDED_FLAGS) }?;
        let command_prompts = Arc::new(CommandPrompts::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, keys) = mpsc::channel();
        let reader = std::thread::spawn({
            let input = Arc::clone(&input);
            let command_prompts = Arc::clone(&command_prompts);
            let stop = Arc::clone(&stop);
            move || {
                let mut decoder = Decoder::default();
                while !stop.load(Ordering::SeqCst) {
                    // A failed read has no one to report to. It ends the
                    // thread, and the next view that waits for a key fails.
                    let Ok(records) = read_input(&input) else {
                        return;
                    };
                    for record in records {
                        for press in decoder.decode(&record) {
                            match press {
                                Press::Key(key) => {
                                    if sender.send(key).is_err() {
                                        return;
                                    }
                                }
                                Press::F8 if f8 => command_prompts.open(),
                                Press::F8 => {}
                            }
                        }
                    }
                }
            }
        });
        Ok(Self {
            buffer,
            shown: None,
            keys,
            input,
            input_mode,
            command_prompts,
            stop,
            reader: Some(reader),
        })
    }

    /// Draws `view` and returns.
    ///
    /// # Errors
    ///
    /// The error of the console call that failed.
    pub fn show(&mut self, view: &impl View) -> io::Result<()> {
        let size = self.buffer.size()?;
        let frame = view.draw(size);
        if self.shown.as_ref() != Some(&(size, frame.clone())) {
            self.buffer.write(&frame)?;
            self.shown = Some((size, frame));
        }
        Ok(())
    }

    /// Shows `view` until the technician answers it, and returns the answer.
    ///
    /// Keys from before the view was on the screen are dropped. Otherwise a
    /// key that was pressed too early could pick an entry of a list that the
    /// technician has not seen.
    ///
    /// # Errors
    ///
    /// The error of the console call that failed.
    pub fn ask<A: Ask>(&mut self, mut view: A) -> io::Result<A::Answer> {
        // SAFETY: the handle is open.
        unsafe { FlushConsoleInputBuffer(handle(&self.input)) }?;
        self.keys.try_iter().for_each(drop);
        loop {
            self.show(&view)?;
            let first = self
                .keys
                .recv()
                .map_err(|_| io::Error::other("the console's input cannot be read"))?;
            // A scanner types faster than the console draws, so the view gets
            // every key that waits before it is drawn again.
            for key in std::iter::once(first).chain(self.keys.try_iter()) {
                if let Some(answer) = view.key(key) {
                    return Ok(answer);
                }
            }
        }
    }

    /// Whether a command prompt that F8 opened still runs. The agent does
    /// not restart WinPE while one does.
    pub fn command_prompt_runs(&self) -> bool {
        self.command_prompts.any_runs()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        // SAFETY: the handle is open. The console shows its earlier screen
        // buffer again when `buffer` closes.
        let _ = unsafe { SetConsoleMode(handle(&self.input), self.input_mode) };
    }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

/// The console's input, also when standard input is a pipe or a file.
fn open_input() -> io::Result<OwnedHandle> {
    let input = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONIN$")?;
    Ok(input.into())
}

/// Waits up to [`STOP_CHECK_MS`] for input, and returns the events that are
/// there.
fn read_input(input: &OwnedHandle) -> io::Result<Vec<INPUT_RECORD>> {
    // SAFETY: the handle is open.
    if unsafe { WaitForSingleObject(handle(input), STOP_CHECK_MS) } != WAIT_OBJECT_0 {
        return Ok(Vec::new());
    }
    let mut records = vec![INPUT_RECORD::default(); 128];
    let mut read = 0;
    // SAFETY: the handle is open, and the buffer and the count are valid for
    // the call.
    unsafe { ReadConsoleInputW(handle(input), &mut records, &raw mut read) }?;
    records.truncate(read as usize);
    Ok(records)
}

/// What the technician pressed.
#[derive(Clone, Copy)]
enum Press {
    Key(Key),
    F8,
}

/// Turns console input events into key presses.
#[derive(Default)]
struct Decoder {
    /// The first half of a character that the console sends as two events.
    high_surrogate: Option<u16>,
}

impl Decoder {
    /// The presses of one event, more than one when a held key repeats.
    fn decode(&mut self, record: &INPUT_RECORD) -> impl Iterator<Item = Press> + use<> {
        let mut press = None;
        let mut repeat = 0;
        if u32::from(record.EventType) == KEY_EVENT {
            // SAFETY: `EventType` says that the event is a key event.
            let event = unsafe { record.Event.KeyEvent };
            if event.bKeyDown.as_bool() {
                press = self.key_down(&event);
                repeat = usize::from(event.wRepeatCount.max(1));
            }
        }
        press.into_iter().flat_map(move |press| {
            // A held F8 opens one command prompt.
            let count = if matches!(press, Press::F8) {
                1
            } else {
                repeat
            };
            std::iter::repeat_n(press, count)
        })
    }

    fn key_down(&mut self, event: &KEY_EVENT_RECORD) -> Option<Press> {
        let key = match VIRTUAL_KEY(event.wVirtualKeyCode) {
            VK_F8 => return Some(Press::F8),
            VK_RETURN => Key::Enter,
            VK_BACK => Key::Backspace,
            VK_TAB => Key::Tab,
            VK_UP => Key::Up,
            VK_DOWN => Key::Down,
            _ => {
                // SAFETY: `ReadConsoleInputW` fills in the UTF-16 unit.
                let unit = unsafe { event.uChar.UnicodeChar };
                Key::Char(self.character(unit)?)
            }
        };
        Some(Press::Key(key))
    }

    /// The character that `unit` completes, unless it is a control character.
    /// A key that types nothing, such as Shift, has the unit 0.
    fn character(&mut self, unit: u16) -> Option<char> {
        let units = match self.high_surrogate.take() {
            Some(high) => vec![high, unit],
            None if (0xD800..0xDC00).contains(&unit) => {
                self.high_surrogate = Some(unit);
                return None;
            }
            None => vec![unit],
        };
        let typed = char::decode_utf16(units).next()?.ok()?;
        (!typed.is_control()).then_some(typed)
    }
}

/// The command prompts that F8 opened.
#[derive(Default)]
struct CommandPrompts(Mutex<Vec<OwnedHandle>>);

impl CommandPrompts {
    /// Opens one. F8 is for debugging, so a failure to open one changes
    /// nothing else.
    fn open(&self) {
        if let Ok(process) = start_command_prompt() {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(process);
        }
    }

    fn any_runs(&self) -> bool {
        let mut processes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: each handle is open. A process handle is signaled once its
        // process ended.
        processes
            .retain(|process| unsafe { WaitForSingleObject(handle(process), 0) } != WAIT_OBJECT_0);
        !processes.is_empty()
    }
}

/// Starts `cmd.exe` in a new console, and returns the process.
///
/// `std::process::Command` would give it the agent's standard handles, so
/// the new console would stay empty.
fn start_command_prompt() -> io::Result<OwnedHandle> {
    let mut command_line: Vec<u16> = "cmd.exe\0".encode_utf16().collect();
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).expect("STARTUPINFOW fits in a u32"),
        ..STARTUPINFOW::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: the command line is writable, ends with a NUL, and outlives the
    // call, as `startup` and `info` do.
    unsafe {
        CreateProcessW(
            None,
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE,
            None,
            None,
            &raw const startup,
            &raw mut info,
        )
    }?;
    // SAFETY: `CreateProcessW` succeeded, so both handles are open, and
    // nothing else owns them.
    unsafe {
        drop(OwnedHandle::from_raw_handle(info.hThread.0));
        Ok(OwnedHandle::from_raw_handle(info.hProcess.0))
    }
}

/// A console screen buffer.
struct Buffer(OwnedHandle);

impl Buffer {
    fn create() -> io::Result<Self> {
        // SAFETY: the call takes no pointer.
        let buffer = unsafe {
            CreateConsoleScreenBuffer(
                (GENERIC_READ | GENERIC_WRITE).0,
                (FILE_SHARE_READ | FILE_SHARE_WRITE).0,
                None,
                CONSOLE_TEXTMODE_BUFFER,
                None,
            )
        }?;
        // SAFETY: the call succeeded, so the handle is open, and nothing else
        // owns it.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(buffer.0) }))
    }

    /// Shows this buffer in the console, and makes the console's window as
    /// large as the display allows. A window that cannot grow still shows
    /// every view, so only the first step can fail.
    fn fill_the_screen(&self) -> io::Result<()> {
        let buffer = handle(&self.0);
        // SAFETY: the handle is open, and the rectangle is valid for its call.
        unsafe {
            SetConsoleActiveScreenBuffer(buffer)?;
            let largest = GetLargestConsoleWindowSize(buffer);
            let _ = SetConsoleScreenBufferSize(buffer, largest);
            let window = SMALL_RECT {
                Left: 0,
                Top: 0,
                Right: largest.X.saturating_sub(1),
                Bottom: largest.Y.saturating_sub(1),
            };
            let _ = SetConsoleWindowInfo(buffer, true, &raw const window);
            let _ = ShowWindow(GetConsoleWindow(), SW_MAXIMIZE);
        }
        Ok(())
    }

    /// The part of the buffer that the window shows.
    fn window(&self) -> io::Result<SMALL_RECT> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: the handle is open, and `info` is valid for the call.
        unsafe { GetConsoleScreenBufferInfo(handle(&self.0), &raw mut info) }?;
        Ok(info.srWindow)
    }

    fn size(&self) -> io::Result<Size> {
        let window = self.window()?;
        let length =
            |first: i16, last: i16| usize::try_from(i32::from(last) - i32::from(first) + 1);
        Ok(Size {
            columns: length(window.Left, window.Right).unwrap_or(0),
            rows: length(window.Top, window.Bottom).unwrap_or(0),
        })
    }

    /// Writes `frame` over the whole window, one row at a time.
    fn write(&self, frame: &Frame) -> io::Result<()> {
        let window = self.window()?;
        let Size { columns, rows } = self.size()?;
        let buffer = handle(&self.0);
        let width = i16::try_from(columns).unwrap_or(i16::MAX);
        let mut lines = frame.lines.iter();
        for row in (window.Top..=window.Bottom).take(rows) {
            let (text, style) = lines
                .next()
                .map_or(("", Style::Plain), |line| (line.text.as_str(), line.style));
            let mut cells: Vec<CHAR_INFO> = text
                .encode_utf16()
                .chain(std::iter::repeat(u16::from(b' ')))
                .take(columns)
                .map(|unit| CHAR_INFO {
                    Char: CHAR_INFO_0 { UnicodeChar: unit },
                    Attributes: attributes(style),
                })
                .collect();
            let mut region = SMALL_RECT {
                Left: window.Left,
                Top: row,
                Right: window.Right,
                Bottom: row,
            };
            // SAFETY: the handle is open, `cells` holds one row of `width`
            // cells, and `region` is valid for the call.
            unsafe {
                WriteConsoleOutputW(
                    buffer,
                    cells.as_mut_ptr(),
                    COORD { X: width, Y: 1 },
                    COORD { X: 0, Y: 0 },
                    &raw mut region,
                )
            }?;
        }
        if let Some((column, row)) = frame.cursor {
            let position = COORD {
                X: window.Left + i16::try_from(column).unwrap_or(0),
                Y: window.Top + i16::try_from(row).unwrap_or(0),
            };
            // SAFETY: the handle is open.
            unsafe { SetConsoleCursorPosition(buffer, position) }?;
        }
        let cursor = CONSOLE_CURSOR_INFO {
            dwSize: 25,
            bVisible: frame.cursor.is_some().into(),
        };
        // SAFETY: the handle is open, and `cursor` is valid for the call.
        unsafe { SetConsoleCursorInfo(buffer, &raw const cursor) }?;
        Ok(())
    }
}

/// The colors of a line.
fn attributes(style: Style) -> u16 {
    let white = FOREGROUND_RED | FOREGROUND_GREEN | FOREGROUND_BLUE;
    let colors = match style {
        Style::Plain => white,
        Style::Title => white | FOREGROUND_INTENSITY,
        Style::Selected => BACKGROUND_RED | BACKGROUND_GREEN | BACKGROUND_BLUE,
        Style::Error => FOREGROUND_RED | FOREGROUND_INTENSITY,
    };
    colors.0
}

#[cfg(test)]
mod tests;

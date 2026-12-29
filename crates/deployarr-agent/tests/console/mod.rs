//! Helpers that type into the test process's console and read its screen.

use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    COORD, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    ReadConsoleOutputCharacterW, WriteConsoleInputW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

fn console_file(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .expect("open the console")
}

/// Types `keys` in one burst, each a key and the UTF-16 unit that it types.
pub fn send(keys: &[(VIRTUAL_KEY, u16)]) {
    let input = console_file("CONIN$");
    let records: Vec<INPUT_RECORD> = keys
        .iter()
        .flat_map(|key| [(key, true), (key, false)])
        .map(|((key, unit), down)| INPUT_RECORD {
            EventType: u16::try_from(KEY_EVENT).expect("an event type"),
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: down.into(),
                    wRepeatCount: 1,
                    wVirtualKeyCode: key.0,
                    uChar: KEY_EVENT_RECORD_0 { UnicodeChar: *unit },
                    ..KEY_EVENT_RECORD::default()
                },
            },
        })
        .collect();
    let mut written = 0;
    // SAFETY: the handle is open, and the records and the count are valid for
    // the call.
    unsafe { WriteConsoleInputW(HANDLE(input.as_raw_handle()), &records, &raw mut written) }
        .expect("write the console's input");
    assert_eq!(written as usize, records.len());
}

/// The first 4,096 cells of the screen that the console shows.
pub fn screen_text() -> String {
    let output = console_file("CONOUT$");
    let mut units = vec![0; 4096];
    let mut read = 0;
    // SAFETY: the handle is open, and the buffer and the count are valid for
    // the call.
    unsafe {
        ReadConsoleOutputCharacterW(
            HANDLE(output.as_raw_handle()),
            &mut units,
            COORD { X: 0, Y: 0 },
            &raw mut read,
        )
    }
    .expect("read the screen");
    String::from_utf16_lossy(&units[..read as usize])
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "waited too long for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

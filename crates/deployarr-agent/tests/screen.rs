//! Runs a [`Screen`] in a console of its own and types into it, on the
//! Windows that runs the test. CI runs it on its Windows job.
//!
//! The test process leaves the console it got, so its keys reach no other
//! process. One process has one console, so this file holds one test.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::process::Command;
use std::time::{Duration, Instant};

use deployarr_agent::screen::console::Screen;
use deployarr_agent::screen::{ListView, PromptView};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    AllocConsole, COORD, FreeConsole, INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD,
    KEY_EVENT_RECORD_0, ReadConsoleOutputCharacterW, WriteConsoleInputW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_F8, VK_RETURN};

fn console_file(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .expect("open the console")
}

/// Types `keys` in one burst, each a key and the UTF-16 unit that it types.
fn send(keys: &[(VIRTUAL_KEY, u16)]) {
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

/// `text` as a scanner types it, with Enter at its end.
fn scan(text: &str) -> Vec<(VIRTUAL_KEY, u16)> {
    let mut keys: Vec<_> = text
        .encode_utf16()
        .map(|unit| (VIRTUAL_KEY(unit), unit))
        .collect();
    keys.push((VK_RETURN, 13));
    keys
}

/// The first 4,096 cells of the screen that the console shows.
fn screen_text() -> String {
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

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "waited too long for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs `ask` on `screen`, and types `keys` once the screen shows `title`.
fn answer<T: Send>(
    screen: &mut Screen,
    title: &str,
    keys: &[(VIRTUAL_KEY, u16)],
    ask: impl FnOnce(&mut Screen) -> std::io::Result<T> + Send,
) -> T {
    std::thread::scope(|scope| {
        let asking = scope.spawn(|| ask(screen).expect("the console works"));
        wait_until(title, || screen_text().contains(title));
        send(keys);
        asking.join().expect("the view ends")
    })
}

fn list(title: &str) -> ListView {
    let entries = vec!["First".to_owned(), "Second".to_owned()];
    ListView::new(title.to_owned(), entries.try_into().expect("entries"))
}

/// Ends the `cmd.exe` processes that this process started.
fn end_command_prompts() {
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"ParentProcessId={} and Name='cmd.exe'\" | \
         ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}",
        std::process::id()
    );
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .expect("run PowerShell");
    assert!(status.success());
}

#[test]
fn the_screen_takes_scanned_keys_and_f8_opens_a_command_prompt_when_it_is_on() {
    // SAFETY: neither call takes a pointer. The test harness writes to a pipe
    // or a file, or loses its output with the old console.
    unsafe {
        let _ = FreeConsole();
        AllocConsole().expect("a console");
    }

    let mut screen = Screen::open(false).expect("the screen");
    let spec = r#"{
        "id": "order",
        "title": "Order prompt",
        "field": [
            { "key": "order_no", "label": "Order number", "max_len": 40 },
            { "key": "pin", "label": "PIN", "max_len": 6, "secret": true }
        ]
    }"#;
    let prompt = PromptView::new(serde_json::from_str(spec).expect("a prompt"));
    let burst = [scan("AB-1234"), scan("9876")].concat();
    let answers = answer(&mut screen, "Order prompt", &burst, |screen| {
        screen.ask(prompt)
    });
    let answers: Vec<(&str, &str)> = answers
        .0
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    assert_eq!(answers, [("order_no", "AB-1234"), ("pin", "9876")]);

    // With the setting off, F8 opens nothing, and the list still takes the
    // keys after it.
    let keys = [(VK_F8, 0), (VK_DOWN, 0), (VK_RETURN, 13)];
    let picked = answer(&mut screen, "List with F8 off", &keys, |screen| {
        screen.ask(list("List with F8 off"))
    });
    assert_eq!(picked, 1);
    assert!(!screen.command_prompt_runs());
    drop(screen);

    let mut screen = Screen::open(true).expect("the screen");
    let picked = answer(&mut screen, "List with F8 on", &keys, |screen| {
        screen.ask(list("List with F8 on"))
    });
    assert_eq!(picked, 1);
    // The input thread took F8 before the keys that ended the list.
    assert!(screen.command_prompt_runs());
    end_command_prompts();
    wait_until("the end of the command prompt", || {
        !screen.command_prompt_runs()
    });
}

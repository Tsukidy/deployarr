//! Runs a [`Screen`] in a console of its own and types into it, on the
//! Windows that runs the test. CI runs it on its Windows job.
//!
//! The test process leaves the console it got, so its keys reach no other
//! process. One process has one console, so this file holds one test.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

mod console;

use std::process::Command;

use deployarr_agent::screen::console::Screen;
use deployarr_agent::screen::{ListView, PromptView};
use windows::Win32::System::Console::{AllocConsole, FreeConsole};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_F8, VK_RETURN};

use console::{screen_text, send, wait_until};

/// `text` as a scanner types it, with Enter at its end.
fn scan(text: &str) -> Vec<(VIRTUAL_KEY, u16)> {
    let mut keys: Vec<_> = text
        .encode_utf16()
        .map(|unit| (VIRTUAL_KEY(unit), unit))
        .collect();
    keys.push((VK_RETURN, 13));
    keys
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

//! Runs `deployarr-agent winpe` in a console of its own with a bad agent
//! config file, and types into it. CI runs it on its Windows job.
//!
//! The PC that runs the test has no `wpeinit`, so the agent also shows that
//! problem, and goes on. One process has one console, so this file holds one
//! test.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

mod console;

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::System::Console::{
    AttachConsole, CTRL_BREAK_EVENT, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleWindow,
    SetConsoleCtrlHandler,
};
use windows::Win32::System::Threading::CREATE_NEW_CONSOLE;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_R, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMenuState, GetSystemMenu, MF_BYCOMMAND, SC_CLOSE,
};
use windows::core::BOOL;

use console::{screen_text, send, wait_until};

/// The agent, which ends with the test, and its folder.
struct Agent {
    process: Child,
    folder: PathBuf,
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Keeps the test itself running when it sends Ctrl+Break to its console.
unsafe extern "system" fn ignore(_event: u32) -> BOOL {
    true.into()
}

#[test]
fn a_fatal_error_stays_on_the_screen_until_the_technician_restarts_the_pc() {
    let folder = std::env::temp_dir().join(format!("deployarr-winpe-test-{}", std::process::id()));
    std::fs::create_dir(&folder).expect("create the test folder");
    let exe = folder.join("deployarr-agent.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_deployarr-agent"), &exe).expect("copy the agent");
    std::fs::write(folder.join("agent.toml"), "server_url = 1\n").expect("write the config file");
    let process = Command::new(&exe)
        .arg("winpe")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NEW_CONSOLE.0)
        .spawn()
        .expect("start the agent");
    let mut agent = Agent { process, folder };

    // SAFETY: neither call takes a pointer. The test harness writes to a pipe
    // or a file, or loses its output with the old console.
    let _ = unsafe { FreeConsole() };
    let id = agent.process.id();
    wait_until("the agent's console", || {
        // SAFETY: as above.
        unsafe { AttachConsole(id) }.is_ok()
    });
    // The agent draws the footer last, so the whole message is there with it.
    let stopped = || {
        let text = screen_text();
        text.contains("deployarr: the deployment cannot go on")
            && text.contains("Press R to restart the PC.")
    };
    wait_until("the fatal error", stopped);
    let text = screen_text();
    for part in ["agent.toml", "cannot start wpeinit"] {
        assert!(text.contains(part), "{part} is not in {text}");
    }

    // Any other key changes nothing, and the agent keeps running. So does
    // Ctrl+Break, a signal that ends a process with no handler for it.
    send(&[(VK_RETURN, 13)]);
    // SAFETY: `ignore` is valid for the life of the process, and group 0 is
    // every process of the console.
    unsafe {
        SetConsoleCtrlHandler(Some(ignore), true).expect("ignore Ctrl+Break in the test");
        GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0).expect("send Ctrl+Break");
    }
    std::thread::sleep(Duration::from_secs(1));
    let status = agent.process.try_wait().expect("query the agent");
    assert_eq!(status, None, "the agent ended by itself");
    assert!(stopped(), "{}", screen_text());
    // SAFETY: the calls take handles that the system checks.
    let close = unsafe {
        GetMenuState(
            GetSystemMenu(GetConsoleWindow(), false),
            SC_CLOSE,
            MF_BYCOMMAND,
        )
    };
    assert_eq!(close, u32::MAX, "the window still has its Close command");

    // On the technician's request the agent ends, and WinPE then restarts.
    send(&[(VK_R, u16::from(b'r'))]);
    let mut status = None;
    wait_until("the agent to end", || {
        status = agent.process.try_wait().expect("query the agent");
        status.is_some()
    });
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}

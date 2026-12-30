//! `deployarr-agent winpe`, which `winpeshl.ini` starts as WinPE's shell.
//!
//! WinPE restarts the PC when its shell ends. So [`run`] returns only when
//! the technician asked for a restart, and otherwise shows what happened and
//! waits.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use deployarr_core::agent_api::AgentConfig;
use deployarr_engine::Severity;
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GetConsoleWindow, SetConsoleCtrlHandler,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, GetSystemMenu, MF_BYCOMMAND, SC_CLOSE};
use windows::core::BOOL;

use super::boot_server;
use super::network::adapters;
use super::start::{
    Files, NetworkWait, Programs, Start, Ui, wait_for_command_prompts, with_problems,
};
use crate::deployment::{
    CONFIG_FILE, KeepAwake, LOG_COMPONENT, LOG_FILE, Log, Paths, local_now, windows_directory,
};
use crate::folder;
use crate::process::system_directory;
use crate::screen::console::Screen;
use crate::screen::{MessageKind, MessageView, StatusView, StopView};

/// The folder of the WinPE driver set, beside the agent's executable.
pub const DRIVERS_FOLDER: &str = "drivers";

/// The file beside the agent's executable that turns F8 on. Only its
/// presence counts.
pub const F8_FILE: &str = "f8";

/// How often the agent checks whether a command prompt still runs, before a
/// restart.
const COMMAND_PROMPT_CHECK: Duration = Duration::from_millis(500);

/// Where the last panic was, for the screen.
static PANIC: Mutex<Option<String>> = Mutex::new(None);

impl Ui for Screen {
    fn show(&mut self, view: &StatusView) -> io::Result<()> {
        Screen::show(self, view)
    }

    fn message(&mut self, view: MessageView) -> io::Result<()> {
        self.ask(view)
    }

    fn stopped(&mut self, view: StopView) -> io::Result<()> {
        self.ask(view)
    }

    fn command_prompt_runs(&self) -> bool {
        Screen::command_prompt_runs(self)
    }
}

/// Runs the agent as WinPE's shell. It returns only when the technician
/// asked for a restart and no command prompt that F8 opened still runs.
pub fn run() -> ExitCode {
    // A panic's message can hold any value, so only its place is kept.
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(ToString::to_string);
        *PANIC.lock().unwrap_or_else(PoisonError::into_inner) = place;
    }));
    let kept = keep_console();
    let folder = agent_folder();
    let f8 = folder
        .as_ref()
        .is_ok_and(|folder| folder.join(F8_FILE).exists());
    let mut screen = match Screen::open(f8) {
        Ok(screen) => screen,
        Err(error) => stay(&format!("cannot open the console screen: {error}")),
    };
    let mut problems = Vec::new();
    let mut log = match open_log() {
        Ok(log) => Some(log),
        Err(error) => {
            problems.push(format!("The agent writes no log: {error}"));
            None
        }
    };
    let mut note = |severity, text: &str| {
        if let Some(log) = &mut log {
            log.note(severity, text);
        }
    };
    note(Severity::Info, "The agent starts in WinPE");
    if let Err(error) = kept {
        note(
            Severity::Warning,
            &format!("a key or a click in the console can end the agent: {error}"),
        );
    }
    let awake = KeepAwake::start();
    if awake.is_none() {
        note(
            Severity::Warning,
            "cannot keep the PC awake, so it can go to sleep during the deployment",
        );
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        start(&folder, &mut screen, &mut note, &mut problems)
    }));
    let view = match result {
        Ok(Ok(config)) => MessageView {
            kind: MessageKind::Notice,
            title: "deployarr: ready".to_owned(),
            text: with_problems(
                &format!(
                    "WinPE is ready, and the server is {}. This version of the agent does not \
                     register from WinPE yet.",
                    config.server_url
                ),
                &problems,
            ),
        },
        Ok(Err(error)) => fatal(&error, &problems),
        Err(_) => {
            let place = PANIC.lock().unwrap_or_else(PoisonError::into_inner).take();
            let place = place.as_deref().unwrap_or("an unknown place");
            fatal(
                &format!("the agent has a defect and stopped at {place}"),
                &problems,
            )
        }
    };
    let severity = match view.kind {
        MessageKind::Notice => Severity::Info,
        MessageKind::Error => Severity::Error,
    };
    note(severity, &view.text);
    let restart = screen.stopped(StopView(view)).and_then(|()| {
        note(Severity::Info, "The technician asked for a restart");
        wait_for_command_prompts(&mut screen, COMMAND_PROMPT_CHECK)
    });
    match restart {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            note(
                Severity::Error,
                &format!("the console screen failed: {error}"),
            );
            // The console shows its own buffer again, which the message
            // goes to.
            drop(screen);
            stay(&format!("the console screen failed: {error}"))
        }
    }
}

/// Stops Ctrl+C, Ctrl+Break, and the Close command of the console's window
/// from ending the agent, which would restart the PC. Windows sends
/// Ctrl+Break as a signal in every input mode, so the screen's mode does not
/// stop it.
fn keep_console() -> io::Result<()> {
    unsafe extern "system" fn ignore(event: u32) -> BOOL {
        matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT).into()
    }
    // SAFETY: `ignore` is valid for the life of the process. The two calls on
    // the window take handles that the system checks.
    unsafe {
        SetConsoleCtrlHandler(Some(ignore), true)?;
        DeleteMenu(
            GetSystemMenu(GetConsoleWindow(), false),
            SC_CLOSE,
            MF_BYCOMMAND,
        )?;
    }
    Ok(())
}

/// Runs the start with the boot image's files. `problems` holds the problems
/// so far, and gets the ones of the start.
fn start(
    folder: &io::Result<PathBuf>,
    screen: &mut Screen,
    log: &mut dyn FnMut(Severity, &str),
    problems: &mut Vec<String>,
) -> Result<AgentConfig, String> {
    let folder = folder
        .as_ref()
        .map_err(|error| format!("cannot find the agent's own folder: {error}"))?;
    let files = files(folder)?;
    let mut start = Start {
        ui: screen,
        log,
        files: &files,
        boot_server_reply: &mut boot_server::read,
        adapters: &mut adapters,
        network: NetworkWait::AGENT,
        problems,
    };
    start.run().map_err(|error| error.to_string())
}

fn fatal(error: &str, problems: &[String]) -> MessageView {
    MessageView {
        kind: MessageKind::Error,
        title: "deployarr: the deployment cannot go on".to_owned(),
        text: with_problems(error, problems),
    }
}

/// The folder of the agent's executable, where the boot image's files for
/// the agent are.
fn agent_folder() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().unwrap_or(Path::new("")).to_owned())
}

/// The files of the start, with the boot image's in `folder`.
fn files(folder: &Path) -> Result<Files, String> {
    let system32 = system_directory().map_err(|error| error.to_string())?;
    let windows =
        windows_directory().map_err(|error| format!("cannot find the Windows folder: {error}"))?;
    Ok(Files {
        programs: Programs::in_folder(Path::new(&system32)),
        drivers: folder.join(DRIVERS_FOLDER),
        config: folder.join(CONFIG_FILE),
        setupapi_log: windows.join("INF").join("setupapi.dev.log"),
    })
}

/// Opens the agent's CMTrace log at the place that it has in every Windows.
fn open_log() -> Result<Log, String> {
    let paths = Paths::system().map_err(|error| error.to_string())?;
    // `ensure` creates only the last folder, and a boot image can lack its
    // parent, `Windows\Temp`.
    if let Some(parent) = paths.log.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    folder::ensure(&paths.log).map_err(|error| error.to_string())?;
    let path = paths.log.join(LOG_FILE);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // SAFETY: the call reads the calling thread's ID and needs no input.
    let thread = unsafe { GetCurrentThreadId() };
    Ok(Log::new(file, LOG_COMPONENT, thread, local_now))
}

/// Writes `message` to the plain console and never returns, for an agent
/// that has no screen.
fn stay(message: &str) -> ! {
    // `eprintln!` would panic, and so end the agent, when the write fails.
    let _ = writeln!(io::stderr(), "deployarr-agent: {message}");
    loop {
        std::thread::park();
    }
}

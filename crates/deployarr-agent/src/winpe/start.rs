//! The start of the agent in WinPE: `wpeinit`, the boot image's drivers, the
//! agent config file, and the wait for the network.
//!
//! `docs/architecture/agent.md#start-in-winpe` holds the rules. No text here
//! can hold a secret. The boot image and the agent config file hold none.

use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use deployarr_core::agent_api::AgentConfig;
use deployarr_engine::Severity;
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

use super::network::Adapter;
use super::{boot_server, device_problems, inf_text, lines_that_name};
use crate::screen::{MessageKind, MessageView, StatusView, StopView};
use crate::server::{ConfigError, read_config};

#[cfg(test)]
mod tests;

/// The title of each view of the start.
const TITLE: &str = "deployarr: starting";

/// What the start and the stop need of the console screen.
///
/// `screen::console::Screen` is the real one. Tests use a stand-in.
pub trait Ui {
    /// Shows `view` and returns.
    ///
    /// # Errors
    ///
    /// The error of the console call that failed, as for each method.
    fn show(&mut self, view: &StatusView) -> io::Result<()>;

    /// Shows `view` until the technician presses a key.
    fn message(&mut self, view: MessageView) -> io::Result<()>;

    /// Shows `view` until the technician asks for a restart.
    fn stopped(&mut self, view: StopView) -> io::Result<()>;

    /// Whether a command prompt that F8 opened still runs.
    fn command_prompt_runs(&self) -> bool;
}

/// The Windows programs that the start runs.
#[derive(Debug, Clone)]
pub struct Programs {
    pub wpeinit: PathBuf,
    pub drvload: PathBuf,
    pub pnputil: PathBuf,
}

impl Programs {
    /// The programs in `system32`, the system folder.
    pub fn in_folder(system32: &Path) -> Self {
        Self {
            wpeinit: system32.join("wpeinit.exe"),
            drvload: system32.join("drvload.exe"),
            pnputil: system32.join("pnputil.exe"),
        }
    }
}

/// Where the start finds its files.
#[derive(Debug, Clone)]
pub struct Files {
    pub programs: Programs,
    /// The folder with the WinPE driver set.
    pub drivers: PathBuf,
    /// The agent config file.
    pub config: PathBuf,
    /// Windows' log of device installs, `setupapi.dev.log`.
    pub setupapi_log: PathBuf,
}

/// How the agent waits for the network.
#[derive(Debug, Clone, Copy)]
pub struct NetworkWait {
    /// The time after which the agent shows a message.
    pub limit: Duration,
    /// The time between two reads of the adapters.
    pub interval: Duration,
}

impl NetworkWait {
    /// The agent's wait. Its limit covers a switch port that sends nothing
    /// for its first 30 to 50 seconds, and the DHCP client's retries after
    /// that.
    pub const AGENT: Self = Self {
        limit: Duration::from_secs(120),
        interval: Duration::from_secs(1),
    };
}

/// The start of the agent in WinPE.
pub struct Start<'a> {
    pub ui: &'a mut dyn Ui,
    pub log: &'a mut dyn FnMut(Severity, &str),
    pub files: &'a Files,
    /// Reads the registry value `BootServerReply`, or `None` when it is
    /// missing.
    pub boot_server_reply: &'a mut dyn FnMut() -> io::Result<Option<Vec<u8>>>,
    /// Lists the network adapters.
    pub adapters: &'a mut dyn FnMut() -> io::Result<Vec<Adapter>>,
    pub network: NetworkWait,
    /// What went wrong and did not stop the start, such as a driver that did
    /// not load. The screen shows it until the start ends.
    pub problems: &'a mut Vec<String>,
}

impl Start<'_> {
    /// Runs the start, and returns the agent config file once an adapter has
    /// an address.
    ///
    /// The config file comes before the wait for the network, so a bad file
    /// shows at once.
    ///
    /// # Errors
    ///
    /// A [`StartError`] when the agent cannot go on. A failed `wpeinit` and
    /// a driver that does not load go to [`Self::problems`] instead.
    pub fn run(&mut self) -> Result<AgentConfig, StartError> {
        self.initialize()?;
        self.log_boot_server();
        self.load_drivers()?;
        let config = read_config(&self.files.config).map_err(|error| StartError::Config {
            path: self.files.config.clone(),
            error,
        })?;
        (self.log)(
            Severity::Info,
            &format!("The server is {}", config.server_url),
        );
        self.wait_for_network()?;
        Ok(config)
    }

    fn show(&mut self, step: &str, details: &str) -> Result<(), StartError> {
        let view = StatusView {
            title: TITLE.to_owned(),
            step: step.to_owned(),
            details: details.to_owned(),
            problems: self.problems.clone(),
        };
        self.ui.show(&view).map_err(StartError::Screen)
    }

    fn problem(&mut self, text: String) {
        (self.log)(Severity::Warning, &text);
        self.problems.push(text);
    }

    /// Runs `wpeinit` and waits for it. When it fails, the start goes on,
    /// because the wait for the network then shows what is missing.
    fn initialize(&mut self) -> Result<(), StartError> {
        self.show("Initializing WinPE", "")?;
        let status = Command::new(&self.files.programs.wpeinit)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(status) if status.success() => {
                (self.log)(Severity::Info, "wpeinit initialized WinPE");
            }
            Ok(status) => self.problem(format!("wpeinit ended with {}", exit_text(status))),
            Err(error) => self.problem(format!("cannot start wpeinit: {error}")),
        }
        Ok(())
    }

    /// Logs which PXE server booted WinPE. Nothing else reads the reply, so a
    /// value that the agent cannot read is only a warning in the log.
    fn log_boot_server(&mut self) {
        match boot_server::line((self.boot_server_reply)()) {
            Ok(Some(line)) => (self.log)(Severity::Info, &line),
            Ok(None) => {}
            Err(warning) => (self.log)(Severity::Warning, &warning),
        }
    }

    /// Loads each INF in the driver folder and its subfolders, in the order
    /// of their paths.
    fn load_drivers(&mut self) -> Result<(), StartError> {
        let folder = self.files.drivers.clone();
        let mut infs = Vec::new();
        // An image that needs no drivers can hold no folder.
        if folder.exists() {
            let mut errors = Vec::new();
            find_infs(&folder, &mut infs, &mut errors);
            for error in errors {
                self.problem(error);
            }
        }
        infs.sort();
        (self.log)(
            Severity::Info,
            &format!("{} holds {} INF files", folder.display(), infs.len()),
        );
        for (index, inf) in infs.iter().enumerate() {
            let step = format!("Loading driver {} of {}", index + 1, infs.len());
            self.show(&step, &inf.display().to_string())?;
            self.load_driver(inf);
        }
        Ok(())
    }

    fn load_driver(&mut self, inf: &Path) {
        let log_start = fs::metadata(&self.files.setupapi_log).map_or(0, |log| log.len());
        let result = run(&self.files.programs.drvload, &[inf.as_os_str()]);
        let outcome = match &result {
            Ok(output) => format!(
                "drvload ended with {}. Its output:\n{}",
                exit_text(output.status),
                output_text(output)
            ),
            Err(error) => format!("cannot start drvload: {error}"),
        };
        if result.is_ok_and(|output| output.status.success()) {
            (self.log)(
                Severity::Info,
                &format!("Loaded the driver {}. {outcome}", inf.display()),
            );
            return;
        }
        let text = format!(
            "The driver {} did not load. {outcome}\n{}\n{}",
            inf.display(),
            self.devices_of(inf),
            self.setupapi_lines(inf, log_start)
        );
        self.problem(text);
    }

    /// The devices that `inf` names, each with its problem code.
    fn devices_of(&self, inf: &Path) -> String {
        let inf = match fs::read(inf) {
            Ok(bytes) => inf_text(&bytes),
            Err(error) => return format!("Its devices are unknown: cannot read the INF: {error}"),
        };
        let arguments = ["/enum-devices", "/deviceids"].map(AsRef::as_ref);
        match run(&self.files.programs.pnputil, &arguments) {
            Ok(output) if output.status.success() => {
                let devices = device_problems(&output_text(&output), &inf);
                if devices.is_empty() {
                    "The PC has no device that the INF names.".to_owned()
                } else {
                    devices
                        .iter()
                        .map(|device| format!("Device {device}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            Ok(output) => format!(
                "Its devices are unknown: pnputil ended with {}: {}",
                exit_text(output.status),
                output_text(&output)
            ),
            Err(error) => format!("Its devices are unknown: cannot start pnputil: {error}"),
        }
    }

    /// The lines of `setupapi.dev.log` from byte `start` on, where the log
    /// ended before the load, that name `inf`.
    fn setupapi_lines(&self, inf: &Path, start: u64) -> String {
        let log = &self.files.setupapi_log;
        let added = match read_from(log, start) {
            Ok(added) => added,
            Err(error) => return format!("Cannot read {}: {error}", log.display()),
        };
        let name = inf.file_name().unwrap_or_default().to_string_lossy();
        let lines = lines_that_name(&added, &name);
        if lines.is_empty() {
            format!("{} does not name the INF.", log.display())
        } else {
            format!("{} says:\n{}", log.display(), lines.join("\n"))
        }
    }

    /// Waits until an adapter has an address. At the time limit it shows a
    /// message with the adapters, and a key press starts the wait again.
    fn wait_for_network(&mut self) -> Result<(), StartError> {
        loop {
            let start = Instant::now();
            let adapters = loop {
                let found = (self.adapters)();
                let ready = found
                    .as_ref()
                    .is_ok_and(|adapters| adapters.iter().any(Adapter::is_ready));
                let adapters = adapters_text(&found);
                if ready {
                    (self.log)(Severity::Info, &format!("The network is ready. {adapters}"));
                    return Ok(());
                }
                if start.elapsed() >= self.network.limit {
                    break adapters;
                }
                self.show("Waiting until a network adapter has an address", &adapters)?;
                std::thread::sleep(self.network.interval);
            };
            let text = format!(
                "No network adapter got an address within {} seconds. {adapters}",
                self.network.limit.as_secs()
            );
            (self.log)(Severity::Error, &text);
            let text = with_problems(
                &format!(
                    "{text}\n\nCheck the cable and the DHCP server. A key press starts the wait again."
                ),
                self.problems,
            );
            self.ui
                .message(MessageView {
                    kind: MessageKind::Error,
                    title: "deployarr: no network".to_owned(),
                    text,
                })
                .map_err(StartError::Screen)?;
        }
    }
}

/// `text`, and then each of `problems`.
pub fn with_problems(text: &str, problems: &[String]) -> String {
    let mut text = text.to_owned();
    for problem in problems {
        text.push_str("\n\n");
        text.push_str(problem);
    }
    text
}

/// Waits until no command prompt that F8 opened runs. The agent calls it
/// before every restart of WinPE.
///
/// # Errors
///
/// The error of the console call that failed.
pub fn wait_for_command_prompts(ui: &mut dyn Ui, interval: Duration) -> io::Result<()> {
    while ui.command_prompt_runs() {
        ui.show(&StatusView {
            title: "deployarr: restarting".to_owned(),
            step: "The PC restarts when every command prompt that F8 opened is closed.".to_owned(),
            ..StatusView::default()
        })?;
        std::thread::sleep(interval);
    }
    Ok(())
}

/// Why the start cannot go on.
#[derive(Debug)]
pub enum StartError {
    /// The console screen failed, so nothing can be shown.
    Screen(io::Error),
    /// The agent config file cannot be read or does not parse.
    Config { path: PathBuf, error: ConfigError },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Screen(error) => write!(f, "the console screen failed: {error}"),
            Self::Config { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Screen(error) => Some(error),
            Self::Config { error, .. } => Some(error),
        }
    }
}

/// Adds each INF file in `folder` and its subfolders to `infs`, and the error
/// of each folder that cannot be read to `errors`.
fn find_infs(folder: &Path, infs: &mut Vec<PathBuf>, errors: &mut Vec<String>) {
    let entries = fs::read_dir(folder).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let entries = match entries {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!(
                "cannot read the driver folder {}: {error}",
                folder.display()
            ));
            return;
        }
    };
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            find_infs(&path, infs, errors);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("inf"))
        {
            infs.push(path);
        }
    }
}

/// Runs `program` until it ends, and keeps its output.
fn run(program: &Path, arguments: &[&std::ffi::OsStr]) -> io::Result<Output> {
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
}

/// The exit code in decimal, and in hex as Windows writes its error codes.
fn exit_text(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code} (0x{code:08X})"),
        None => "no exit code".to_owned(),
    }
}

/// What a program wrote to its output and its error output.
fn output_text(output: &Output) -> String {
    let text = [&output.stdout, &output.stderr].map(|bytes| console_text(bytes));
    text.join("\n").trim().to_owned()
}

/// `bytes` as text. A Windows program writes to a pipe in the OEM code page,
/// unless the bytes are valid UTF-8.
fn console_text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    // Each byte gives at most one UTF-16 unit in an OEM code page.
    let mut units = vec![0; bytes.len()];
    // SAFETY: both slices are valid for the call.
    let length = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut units),
        )
    };
    units.truncate(usize::try_from(length).unwrap_or(0));
    String::from_utf16_lossy(&units)
}

/// The text of the file at `path` from byte `start` on, or the whole text
/// when the file is shorter, because it was then started again.
fn read_from(path: &Path, start: u64) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() >= start {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn adapters_text(adapters: &io::Result<Vec<Adapter>>) -> String {
    match adapters {
        Ok(adapters) if adapters.is_empty() => {
            "WinPE has no network adapter. The boot image can lack its driver.".to_owned()
        }
        Ok(adapters) => adapters
            .iter()
            .fold("Network adapters:".to_owned(), |text, adapter| {
                format!("{text}\n{adapter}")
            }),
        Err(error) => format!("Cannot list the network adapters: {error}"),
    }
}

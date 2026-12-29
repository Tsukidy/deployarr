//! The process runner for `RunCommand` and `RunPowerShell` steps.
//!
//! Each step's process runs in its own job object, so every process that it
//! starts, and every process that those start, is in the same job. The runner
//! waits for the step's own process. When the step's `max_runtime_secs`
//! passes first, the runner ends every process in the job and waits until
//! none is left. When the step's process exits in time, the runner takes its
//! exit code and closes the job. A process that the step left running goes
//! on running.
//!
//! Given a [`crate::var`] channel, the runner adds its address to the step's
//! environment, and puts the agent's folder first in the step's `PATH`, so
//! the step's processes can run `deployarr-agent var get` and `var set` by
//! name.
//!
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` and
//! `docs/architecture/agent.md#agent` hold the rules.
//!
//! No error holds the command line, an argument, or a path, because that
//! text can hold a secret.

use std::ffi::OsString;
use std::fmt;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use deployarr_core::action::{ExitCodes, StepLimits};
use deployarr_engine::ExecOutcome;
use windows::Win32::Foundation::{
    E_FAIL, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_TIMEOUT, HANDLE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, QueryInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess, INFINITE,
    OpenProcess, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, ResumeThread, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows::core::{HRESULT, PCWSTR, PWSTR, WIN32_ERROR};

use crate::var::{ADDRESS_VAR, Address};

#[cfg(test)]
mod tests;

/// The code that a step fails with when its `max_runtime_secs` passes:
/// `ERROR_TIMEOUT`, 1460. The runner also ends each process in the job with
/// this exit code.
pub const TIMED_OUT: i32 = 1460;

/// How long the runner waits for the job to empty after it ends the job's
/// processes. Ending a process does not wait for it to exit.
const END_TREE_WAIT: Duration = Duration::from_secs(30);

/// How often the runner checks whether the job is empty.
const END_TREE_POLL: Duration = Duration::from_millis(10);

/// The variable that names the folders where Windows and the shells look for
/// a program that a command names without a folder.
const PATH_VAR: &str = "PATH";

/// The folder of the agent's exe, which the runner puts first in the `PATH`
/// of a step that has a variable channel, or the error that kept the agent
/// from finding it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDir(Result<PathBuf, HRESULT>);

impl AgentDir {
    /// The folder `dir`, such as the folder of the agent that `cargo test`
    /// built.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self(Ok(dir.into()))
    }

    /// The folder of the running exe, from [`std::env::current_exe`]. In the
    /// `deployarr-agent` binary, that is the agent's folder. When the call
    /// fails, a step with a channel fails with its error before its process
    /// starts.
    pub fn current() -> Self {
        let dir = match std::env::current_exe() {
            Ok(exe) => exe
                .parent()
                .map(Path::to_path_buf)
                .ok_or(ERROR_PATH_NOT_FOUND.to_hresult()),
            Err(error) => Err(match error.raw_os_error() {
                Some(code) if code != 0 => WIN32_ERROR(code.cast_unsigned()).to_hresult(),
                _ => E_FAIL,
            }),
        };
        Self(dir)
    }

    fn path(&self) -> Result<&Path, RunError> {
        self.0.as_deref().map_err(|&code| RunError {
            stage: Stage::FindAgent,
            error: code.into(),
        })
    }
}

/// How a step's process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exit {
    /// The step's process exited with this code. A code at or above
    /// `0x80000000` is its signed value, as in [`ExitCodes`].
    Code(i32),
    /// The step's `max_runtime_secs` passed, and the runner ended every
    /// process in the job.
    TimedOut,
}

impl Exit {
    /// The step's outcome under its exit codes.
    ///
    /// A code in `exit.success()` succeeds. A code in `exit.reboot()`, 3010
    /// and 1641 by default, succeeds and then reboots. Any other code fails
    /// the step with that code. A timeout fails the step with [`TIMED_OUT`].
    pub fn outcome(self, exit: &ExitCodes) -> ExecOutcome {
        match self {
            Self::Code(code) if exit.success().contains(&code) => ExecOutcome::Succeeded,
            Self::Code(code) if exit.reboot().contains(&code) => {
                ExecOutcome::Reboot { rerun: false }
            }
            Self::Code(code) => ExecOutcome::Failed { code },
            Self::TimedOut => ExecOutcome::Failed { code: TIMED_OUT },
        }
    }
}

/// What the runner was doing when a Windows call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Checking the command line, the working folder, or the script path, or
    /// finding `powershell.exe`.
    Prepare,
    /// Finding the agent's folder, which the `PATH` of a step with a channel
    /// starts with.
    FindAgent,
    CreateJob,
    StartProcess,
    AssignToJob,
    Wait,
    /// Ending the job's processes after a timeout, or waiting for them to
    /// exit.
    EndTree,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Prepare => "prepare the step's process",
            Self::FindAgent => "find the folder of the agent's exe for the step's `PATH`",
            Self::CreateJob => "create the step's job object",
            Self::StartProcess => "start the step's process",
            Self::AssignToJob => "put the step's process in its job object",
            Self::Wait => "wait for the step's process",
            Self::EndTree => "end the step's processes",
        })
    }
}

/// A Windows call failed, so the step's process did not run, or the runner
/// could not tell how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunError {
    pub stage: Stage,
    pub error: windows::core::Error,
}

impl RunError {
    /// The error's HRESULT, which the step can fail with. A Win32 error code
    /// becomes the HRESULT that `HRESULT_FROM_WIN32` gives. It is never 0.
    pub fn code(&self) -> i32 {
        match self.error.code().0 {
            0 => E_FAIL.0,
            code => code,
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { stage, error } = self;
        write!(f, "could not {stage}: {error}")
    }
}

impl std::error::Error for RunError {}

/// Runs a `RunCommand` step's substituted command line in `working_dir`, or
/// in the agent's working folder when it is `None`.
///
/// The process gets the agent's environment. With a `channel`, it also gets
/// the channel's address in [`ADDRESS_VAR`], and `agent`'s folder first in
/// its `PATH`. Without a channel, `agent` is not read.
///
/// `CreateProcessW` gets the command line unchanged, with no application
/// name. So Windows finds the program the way `CreateProcessW` does, and no
/// shell reads the line. A command that needs `cmd.exe` starts it.
///
/// # Errors
///
/// A [`RunError`] when a Windows call fails. A command line or a working
/// folder that holds NUL fails with `ERROR_INVALID_PARAMETER`. With a
/// channel, an `agent` whose folder the agent could not find fails with
/// [`Stage::FindAgent`].
pub fn run_command(
    command: &str,
    working_dir: Option<&str>,
    limits: &StepLimits,
    channel: Option<&Address>,
    agent: &AgentDir,
) -> Result<Exit, RunError> {
    let command_line = wide(command)?;
    let working_dir = working_dir.map(wide).transpose()?;
    let environment = channel
        .map(|channel| environment(channel.as_str(), agent))
        .transpose()?;
    run(
        None,
        command_line,
        working_dir.as_deref(),
        limits,
        environment,
    )
}

/// Runs a `RunPowerShell` step: `powershell.exe -NoProfile -ExecutionPolicy
/// Bypass -File <script>`, then each of `args` as its own argument, in the
/// agent's working folder.
///
/// `script` is a local file that holds the script. The runner starts
/// `powershell.exe` from the system folder that `GetSystemDirectoryW` names,
/// and quotes the script path and each argument so that the C runtime's
/// rules read each one back unchanged. The process gets the agent's
/// environment. With a `channel`, it also gets the channel's address in
/// [`ADDRESS_VAR`], and `agent`'s folder first in its `PATH`. Without a
/// channel, `agent` is not read.
///
/// # Errors
///
/// A [`RunError`] when a Windows call fails. A script path or an argument
/// that holds NUL, or a script path that is not valid Unicode, fails with
/// `ERROR_INVALID_PARAMETER`. With a channel, an `agent` whose folder the
/// agent could not find fails with [`Stage::FindAgent`].
pub fn run_powershell(
    script: &Path,
    args: &[String],
    limits: &StepLimits,
    channel: Option<&Address>,
    agent: &AgentDir,
) -> Result<Exit, RunError> {
    let script = script
        .to_str()
        .ok_or_else(|| prepare_error(ERROR_INVALID_PARAMETER))?;
    let powershell = format!(
        "{}\\WindowsPowerShell\\v1.0\\powershell.exe",
        system_directory()?
    );
    let mut command = String::new();
    push_arg(&mut command, &powershell);
    command.push_str(" -NoProfile -ExecutionPolicy Bypass -File ");
    push_arg(&mut command, script);
    for arg in args {
        command.push(' ');
        push_arg(&mut command, arg);
    }
    let application = wide(&powershell)?;
    let environment = channel
        .map(|channel| environment(channel.as_str(), agent))
        .transpose()?;
    run(
        Some(&application),
        wide(&command)?,
        None,
        limits,
        environment,
    )
}

/// Appends `arg` in double quotes, by the rules that the C runtime and
/// `CommandLineToArgvW` read a command line with.
///
/// Inside the quotes, a `"` becomes `\"`. A run of backslashes stays as it is
/// unless a `"` or the closing quote follows it. Then each backslash is
/// doubled.
pub(crate) fn push_arg(command: &mut String, arg: &str) {
    command.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // The run is already in `command` once. Double it, and escape
                // the quote.
                command.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        command.push(c);
    }
    // Double the last run, so the closing quote stays a quote.
    command.extend(std::iter::repeat_n('\\', backslashes));
    command.push('"');
}

/// The system folder, such as `C:\Windows\System32`, from
/// `GetSystemDirectoryW`.
pub(crate) fn system_directory() -> Result<String, RunError> {
    let mut buffer = vec![0_u16; 260];
    loop {
        // SAFETY: `buffer` is a valid place for the folder's units.
        let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) };
        let length = length as usize;
        if length == 0 {
            return Err(RunError {
                stage: Stage::Prepare,
                error: windows::core::Error::from_thread(),
            });
        }
        if length < buffer.len() {
            return String::from_utf16(&buffer[..length])
                .map_err(|_| prepare_error(ERROR_INVALID_PARAMETER));
        }
        // The buffer was too small, and `length` counts the NUL.
        buffer.resize(length, 0);
    }
}

/// `text` as a NUL-terminated UTF-16 string. Text that holds a NUL fails,
/// because Windows would read only the text before it.
fn wide(text: &str) -> Result<Vec<u16>, RunError> {
    if text.contains('\0') {
        return Err(prepare_error(ERROR_INVALID_PARAMETER));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}

/// The environment block for a step's process with the channel at
/// `address`: the agent's own variables, as [`environment_block`] changes them.
///
/// # Errors
///
/// A [`RunError`] at [`Stage::FindAgent`] when the agent could not find its
/// folder. Then the step's process does not start, because its `PATH` would
/// lack the agent.
fn environment(address: &str, agent: &AgentDir) -> Result<Vec<u16>, RunError> {
    Ok(environment_block(
        std::env::vars_os(),
        address,
        agent.path()?,
    ))
}

/// The environment block of `vars`, with two changes.
///
/// - [`ADDRESS_VAR`] holds `address`, in place of any value it had.
/// - `PATH` starts with `agent_dir`, then a `;`, then the value that `vars`
///   gave it, unchanged. When `vars` gives `PATH` no value, or an empty one,
///   it is `agent_dir` alone. Windows compares names without regard to case,
///   so the block keeps one `PATH`, with the name and the value of the first
///   one in `vars`.
///
/// The block is sorted by name without regard to case, as Windows keeps its
/// own. Each entry is `name=value` and a NUL, and one more NUL ends the
/// block.
fn environment_block(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    address: &str,
    agent_dir: &Path,
) -> Vec<u16> {
    let mut path = None;
    let mut kept = Vec::new();
    for (name, value) in vars {
        if name.eq_ignore_ascii_case(PATH_VAR) {
            if path.is_none() {
                path = Some((name, value));
            }
        } else if !name.eq_ignore_ascii_case(ADDRESS_VAR) {
            kept.push((name, value));
        }
    }
    let mut vars = kept;
    let (name, rest) = path.unwrap_or_else(|| (PATH_VAR.into(), OsString::new()));
    let mut value = agent_dir.as_os_str().to_owned();
    if !rest.is_empty() {
        value.push(";");
        value.push(rest);
    }
    vars.push((name, value));
    vars.push((ADDRESS_VAR.into(), address.into()));
    vars.sort_by_cached_key(|(name, _)| {
        name.encode_wide()
            .map(|unit| match u8::try_from(unit) {
                Ok(byte) => u16::from(byte.to_ascii_uppercase()),
                Err(_) => unit,
            })
            .collect::<Vec<_>>()
    });
    let mut block = Vec::new();
    for (name, value) in &vars {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn prepare_error(code: WIN32_ERROR) -> RunError {
    RunError {
        stage: Stage::Prepare,
        error: code.into(),
    }
}

fn error_at(stage: Stage) -> impl FnOnce(windows::core::Error) -> RunError {
    move |error| RunError { stage, error }
}

/// Starts the process suspended, puts it in a new job object, resumes it, and
/// waits for it within the step's time limit. With no `environment` block,
/// the process gets the agent's environment.
fn run(
    application: Option<&[u16]>,
    mut command_line: Vec<u16>,
    working_dir: Option<&[u16]>,
    limits: &StepLimits,
    environment: Option<Vec<u16>>,
) -> Result<Exit, RunError> {
    let job = Job::create()?;
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).expect("STARTUPINFOW fits in a u32"),
        ..STARTUPINFOW::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: each string is NUL-terminated and outlives the call, and
    // `command_line` is writable, as `CreateProcessW` needs. The environment
    // block ends with two NULs and outlives the call. `startup` and `info`
    // are valid for the call.
    unsafe {
        CreateProcessW(
            application.map_or(PCWSTR::null(), |units| PCWSTR(units.as_ptr())),
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            environment
                .as_ref()
                .map(|block| block.as_ptr().cast::<std::ffi::c_void>()),
            working_dir.map_or(PCWSTR::null(), |units| PCWSTR(units.as_ptr())),
            &raw const startup,
            &raw mut info,
        )
    }
    .map_err(error_at(Stage::StartProcess))?;
    // SAFETY: `CreateProcessW` succeeded, so both handles are open, and
    // nothing else owns them.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess.0),
            OwnedHandle::from_raw_handle(info.hThread.0),
        )
    };
    if let Err(error) = job.assign(&process) {
        // The process has not run any code yet, and no job holds it. The
        // step fails with the assign error whether this succeeds or not.
        // SAFETY: `process` is open.
        let _ = unsafe { TerminateProcess(handle(&process), TIMED_OUT.cast_unsigned()) };
        return Err(error);
    }
    // SAFETY: `thread` is open, and it is the process's suspended first
    // thread.
    if unsafe { ResumeThread(handle(&thread)) } == u32::MAX {
        let error = RunError {
            stage: Stage::StartProcess,
            error: windows::core::Error::from_thread(),
        };
        job.end_tree()?;
        return Err(error);
    }
    drop(thread);
    match wait(&process, limits) {
        Ok(Some(code)) => Ok(Exit::Code(code)),
        Ok(None) => {
            job.end_tree()?;
            Ok(Exit::TimedOut)
        }
        Err(error) => {
            // The runner cannot watch the step's process, so it ends the
            // process tree rather than leave it running unwatched.
            job.end_tree()?;
            Err(error)
        }
    }
}

/// Waits for `process` until the step's `max_runtime_secs` passes. Returns
/// its exit code, or `None` when the time passes first.
fn wait(process: &OwnedHandle, limits: &StepLimits) -> Result<Option<i32>, RunError> {
    let deadline = limits
        .max_runtime_secs
        .map(|secs| Instant::now() + Duration::from_secs(secs.get().into()));
    if !wait_until(process, deadline, Stage::Wait)? {
        return Ok(None);
    }
    let mut code = 0_u32;
    // SAFETY: `process` is open, and `code` is a valid place for the exit
    // code.
    unsafe { GetExitCodeProcess(handle(process), &raw mut code) }.map_err(error_at(Stage::Wait))?;
    Ok(Some(code.cast_signed()))
}

/// Waits until `object` is signaled, or until `deadline` passes, or with no
/// deadline for as long as it takes. Returns whether it was signaled.
fn wait_until(
    object: &OwnedHandle,
    deadline: Option<Instant>,
    stage: Stage,
) -> Result<bool, RunError> {
    loop {
        let millis = match deadline {
            None => INFINITE,
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                // Round up, so the wait never ends before the deadline. A wait
                // longer than `INFINITE - 1` milliseconds waits again.
                u32::try_from(remaining.as_micros().div_ceil(1000))
                    .unwrap_or(INFINITE - 1)
                    .min(INFINITE - 1)
            }
        };
        // SAFETY: `object` is open.
        let event = unsafe { WaitForSingleObject(handle(object), millis) };
        if event == WAIT_OBJECT_0 {
            return Ok(true);
        }
        if event != WAIT_TIMEOUT {
            return Err(RunError {
                stage,
                error: windows::core::Error::from_thread(),
            });
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(false);
        }
    }
}

/// A job object that the runner closes when it drops. Closing it ends no
/// process.
struct Job(OwnedHandle);

impl Job {
    fn create() -> Result<Self, RunError> {
        // SAFETY: the job has no name and default security.
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .map_err(error_at(Stage::CreateJob))?;
        // SAFETY: `CreateJobObjectW` succeeded, so the handle is open, and
        // nothing else owns it.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(job.0) }))
    }

    fn assign(&self, process: &OwnedHandle) -> Result<(), RunError> {
        // SAFETY: both handles are open.
        unsafe { AssignProcessToJobObject(handle(&self.0), handle(process)) }
            .map_err(error_at(Stage::AssignToJob))
    }

    /// Ends every process in the job and waits until none is left.
    ///
    /// A process leaves the job's count before its handle is signaled, so an
    /// empty job does not yet mean that each process has exited. The runner
    /// opens each process while it is still in the job, where its ID still
    /// names it, and waits for each handle after it ends the job. It checks
    /// the job again after each pass, in case a process started another one
    /// while the job was ending.
    fn end_tree(&self) -> Result<(), RunError> {
        let deadline = Instant::now() + END_TREE_WAIT;
        let mut processes = Vec::new();
        loop {
            for id in self.process_ids()? {
                // SAFETY: the call opens a process by ID and needs no other
                // input.
                // A process that is already gone fails to open, and the
                // runner has nothing to wait for.
                if let Ok(process) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, id) } {
                    // SAFETY: `OpenProcess` succeeded, so the handle is open,
                    // and nothing else owns it.
                    processes.push(unsafe { OwnedHandle::from_raw_handle(process.0) });
                }
            }
            // SAFETY: the job is open.
            unsafe { TerminateJobObject(handle(&self.0), TIMED_OUT.cast_unsigned()) }
                .map_err(error_at(Stage::EndTree))?;
            for process in &processes {
                if !wait_until(process, Some(deadline), Stage::EndTree)? {
                    return Err(RunError {
                        stage: Stage::EndTree,
                        error: ERROR_TIMEOUT.into(),
                    });
                }
            }
            if self.active_processes()? == 0 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(RunError {
                    stage: Stage::EndTree,
                    error: ERROR_TIMEOUT.into(),
                });
            }
            std::thread::sleep(END_TREE_POLL);
        }
    }

    /// The IDs of the processes in the job.
    fn process_ids(&self) -> Result<Vec<u32>, RunError> {
        let mut capacity = 16_usize;
        loop {
            // The list's header, two `u32` counts, fills the first `usize`,
            // and the IDs follow it.
            let mut buffer = vec![0_usize; 1 + capacity];
            // SAFETY: the job is open, and `buffer` is a valid place for a
            // list of the size given.
            let result = unsafe {
                QueryInformationJobObject(
                    Some(handle(&self.0)),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    u32::try_from(size_of_val(buffer.as_slice()))
                        .expect("the ID list fits in a u32"),
                    None,
                )
            };
            // SAFETY: `buffer` starts with the list's header, is aligned for
            // it, and holds at least two `usize` values.
            let header = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            match result {
                Ok(()) => {
                    let count = (header.NumberOfProcessIdsInList as usize).min(capacity);
                    // A process ID always fits in a `u32`.
                    return Ok(buffer[1..=count].iter().map(|&id| id as u32).collect());
                }
                Err(error) if error.code() == ERROR_MORE_DATA.to_hresult() => {
                    capacity = (header.NumberOfAssignedProcesses as usize).max(capacity * 2);
                }
                Err(error) => {
                    return Err(RunError {
                        stage: Stage::EndTree,
                        error,
                    });
                }
            }
        }
    }

    /// How many processes in the job are still running.
    fn active_processes(&self) -> Result<u32, RunError> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the job is open, and `info` is a valid place for the
        // accounting information of the size given.
        unsafe {
            QueryInformationJobObject(
                Some(handle(&self.0)),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
                    .expect("the accounting information fits in a u32"),
                None,
            )
        }
        .map_err(error_at(Stage::EndTree))?;
        Ok(info.ActiveProcesses)
    }
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

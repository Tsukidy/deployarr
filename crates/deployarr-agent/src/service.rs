//! The `DeployarrAgent` Windows service: installing it, running as it, and
//! removing it.
//!
//! The service starts automatically, runs as LocalSystem, and restarts on
//! failure, as `docs/architecture/agent.md#handoff-from-winpe-to-the-new-os`
//! says. Its command line is `"<agent exe>" service "<content folder>"` for
//! a deployment from a local sequence file, and `"<agent exe>" service
//! --server` for a deployment that the server sent.
//!
//! When a step asks for a restart, the service restarts Windows and stops
//! with no error. It starts again at boot and goes on with the deployment.
//! When a run finishes, the agent deletes the service. When a run fails, the
//! agent sets it to start on demand. `docs/architecture/agent.md#agent`
//! holds the rules.

use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

use windows::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_HANDLE, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_MARKED_FOR_DELETE, NO_ERROR,
};
use windows::Win32::Storage::FileSystem::DELETE;
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, CreateServiceW, DeleteService,
    ENUM_SERVICE_TYPE, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    RegisterServiceCtrlHandlerExW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE, SERVICE_DEMAND_START,
    SERVICE_ERROR, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_NO_CHANGE,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE,
    SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::content::Content;
use crate::deployment::{self, Paths};
use crate::process::push_arg;
use crate::reboot::WindowsReboot;

#[cfg(test)]
mod tests;

/// What the end of a run does to the agent's service.
///
/// [`WindowsService`] is the real one. Tests use a fake that records the
/// calls.
pub trait ServiceControl {
    /// Deletes the service. A service that is not installed is not an
    /// error.
    ///
    /// # Errors
    ///
    /// Any error from the delete.
    fn delete(&mut self) -> io::Result<()>;

    /// Sets the service to start on demand, so that it does not start at
    /// boot. A service that is not installed is not an error.
    ///
    /// # Errors
    ///
    /// Any error from the change.
    fn set_demand_start(&mut self) -> io::Result<()>;
}

/// The [`ServiceControl`] of the `DeployarrAgent` service, through the
/// service control manager.
#[derive(Debug, Default)]
pub struct WindowsService;

impl ServiceControl for WindowsService {
    fn delete(&mut self) -> io::Result<()> {
        delete().map_err(io::Error::from)
    }

    fn set_demand_start(&mut self) -> io::Result<()> {
        set_demand_start().map_err(io::Error::from)
    }
}

/// The service's name.
pub const NAME: &str = "DeployarrAgent";

/// The argument of the `service` command for a deployment that the server
/// sent, in place of a content folder.
pub const SERVER_FLAG: &str = "--server";

/// The service's name as a NUL-terminated wide string.
const NAME_W: PCWSTR = w!("DeployarrAgent");

/// The name that the Services console shows.
const DISPLAY_NAME: PCWSTR = w!("deployarr agent");

/// How long the service control manager waits before it restarts the
/// service after a failure: one minute.
const RESTART_DELAY_MS: u32 = 60_000;

/// The service-specific exit code of a run that did not finish.
const RUN_FAILED: u32 = 1;

/// `ERROR_SERVICE_SPECIFIC_ERROR`: the service's exit code is in
/// `dwServiceSpecificExitCode`.
const ERROR_SERVICE_SPECIFIC_ERROR: u32 = 1066;

/// Where the service reads the deployment's content from. `main` sets it
/// before it hands the process to the service control manager.
static CONTENT: OnceLock<Content> = OnceLock::new();

/// A handle to the service control manager or a service. Dropping it closes
/// the handle.
struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and nothing else closes it.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Creates the `DeployarrAgent` service and starts it: automatic start,
/// LocalSystem, and a restart one minute after each failure. The service
/// runs `exe` with the `service` command and the folder of `content`, or
/// with `service --server` when `content` is the server.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_SERVICE_EXISTS` when the service is already installed, or
/// `ERROR_ACCESS_DENIED` when the caller is not an administrator. A path that
/// is not valid Unicode fails with `ERROR_INVALID_PARAMETER`.
pub fn install(exe: &Path, content: &Content) -> windows::core::Result<()> {
    let invalid =
        || windows::core::Error::from(windows::Win32::Foundation::ERROR_INVALID_PARAMETER);
    let mut command = String::new();
    push_arg(&mut command, exe.to_str().ok_or_else(invalid)?);
    command.push_str(" service ");
    match content {
        Content::Folder(dir) => push_arg(&mut command, dir.to_str().ok_or_else(invalid)?),
        Content::Server => command.push_str(SERVER_FLAG),
    }
    let command = HSTRING::from(command);

    // SAFETY: the call takes no pointers, and the default database.
    let manager = ScHandle(unsafe {
        OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CREATE_SERVICE)
    }?);
    // SAFETY: each string is NUL-terminated and outlives the call. A null
    // account is LocalSystem.
    let service = ScHandle(unsafe {
        CreateServiceW(
            manager.0,
            NAME_W,
            DISPLAY_NAME,
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            &command,
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }?);
    // A service that is half set up would start at the next boot, so a
    // failure after the create deletes it.
    configure_and_start(&service).inspect_err(|_| {
        // SAFETY: the service is open. The step's own error is the one to
        // report, whether the delete succeeds or not.
        let _ = unsafe { DeleteService(service.0) };
    })
}

/// Sets the service to restart after each failure, and starts it.
fn configure_and_start(service: &ScHandle) -> windows::core::Result<()> {
    let mut actions = [SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: RESTART_DELAY_MS,
    }];
    // With one action, the service control manager repeats it for every
    // later failure.
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 0,
        lpRebootMsg: PWSTR::null(),
        lpCommand: PWSTR::null(),
        cActions: 1,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: `failure` and the array it points to outlive the call.
    unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            Some((&raw const failure).cast()),
        )
    }?;
    // SAFETY: the service is open, and it takes no arguments.
    unsafe { StartServiceW(service.0, None) }
}

/// Opens the `DeployarrAgent` service with `access`, or `None` when it is not
/// installed.
fn open(access: u32) -> windows::core::Result<Option<ScHandle>> {
    // SAFETY: the call takes no pointers, and the default database.
    let manager =
        ScHandle(unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }?);
    // SAFETY: the manager is open, and the name is NUL-terminated.
    match unsafe { OpenServiceW(manager.0, NAME_W, access) } {
        Ok(service) => Ok(Some(ScHandle(service))),
        Err(error) if error.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the `DeployarrAgent` service is installed, running or not.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_ACCESS_DENIED`.
pub fn is_installed() -> windows::core::Result<bool> {
    Ok(open(SERVICE_QUERY_STATUS)?.is_some())
}

/// Whether the `DeployarrAgent` service is installed and not stopped.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_ACCESS_DENIED`.
pub fn is_running() -> windows::core::Result<bool> {
    let Some(service) = open(SERVICE_QUERY_STATUS)? else {
        return Ok(false);
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: the service is open, and `status` is valid for the call.
    unsafe { QueryServiceStatus(service.0, &raw mut status) }?;
    Ok(status.dwCurrentState != SERVICE_STOPPED)
}

/// Deletes the `DeployarrAgent` service. A service that is not installed, or
/// that is already marked for deletion, is not an error. The service control
/// manager deletes a running service once it stops.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_ACCESS_DENIED` when the caller is not an administrator.
pub fn delete() -> windows::core::Result<()> {
    let Some(service) = open(DELETE.0)? else {
        return Ok(());
    };
    // SAFETY: the service is open with `DELETE` access.
    match unsafe { DeleteService(service.0) } {
        Err(error) if error.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => Ok(()),
        result => result,
    }
}

/// Sets the `DeployarrAgent` service to start on demand. A service that is
/// not installed, or that is marked for deletion, is not an error.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_ACCESS_DENIED` when the caller is not an administrator.
pub fn set_demand_start() -> windows::core::Result<()> {
    let Some(service) = open(SERVICE_CHANGE_CONFIG)? else {
        return Ok(());
    };
    // SAFETY: the service is open with `SERVICE_CHANGE_CONFIG` access. Every
    // other setting is `SERVICE_NO_CHANGE` or null, so it stays.
    let result = unsafe {
        ChangeServiceConfigW(
            service.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_DEMAND_START,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    };
    match result {
        Err(error) if error.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => Ok(()),
        result => result,
    }
}

/// Hands the process to the service control manager, which runs the
/// deployment with the content from `content` as the `DeployarrAgent`
/// service.
/// Returns when the service stops. When the service cannot report the
/// stopped state, its thread ends the process with exit code 1 instead, so
/// this does not return.
///
/// # Errors
///
/// Any error from `StartServiceCtrlDispatcherW`, such as
/// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT` when the process is not a
/// service.
pub fn dispatch(content: Content) -> windows::core::Result<()> {
    let _ = CONTENT.set(content);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(NAME_W.as_ptr().cast_mut()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table ends with an empty entry, and it outlives the call,
    // which returns when the service stops. The dispatcher never writes
    // through the name.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
}

/// The service's entry point, which the service control manager calls on a
/// thread of its own.
///
/// The dispatcher in [`dispatch`] returns only after the service reports
/// `SERVICE_STOPPED`. So when the thread cannot make that report, it ends the
/// process with [`UNREPORTED_EXIT`] instead of returning. The service control
/// manager then counts a failure.
extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    if let End::Exit(code) = serve(&mut WindowsStatus::default(), run_deployment) {
        std::process::exit(code);
    }
}

/// Runs the deployment with the service's content, and returns whether
/// it ended without an error. `deployment::run` writes why a run failed to
/// the agent's log. A run that restarts Windows has not failed.
fn run_deployment() -> bool {
    match (CONTENT.get(), Paths::system()) {
        (Some(content), Ok(paths)) => deployment::run(
            content,
            &paths,
            &mut WindowsReboot::new(),
            &mut WindowsService,
        )
        .is_ok(),
        _ => false,
    }
}

/// The process exit code when the service's thread cannot report the stopped
/// state.
const UNREPORTED_EXIT: i32 = 1;

/// How the service's thread ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The thread returns, and the dispatcher returns after it.
    Return,
    /// The thread ends the process with this exit code, because the
    /// dispatcher would wait for a stopped report that never comes.
    Exit(i32),
}

/// The calls through which the service's thread reports its state to the
/// service control manager.
///
/// [`WindowsStatus`] is the real one. Tests use a fake that fails on
/// request.
trait StatusReport {
    /// Registers the service's control handler.
    ///
    /// # Errors
    ///
    /// Any error from the registration.
    fn register(&mut self) -> windows::core::Result<()>;

    /// Reports `state`, with `exit` as the Win32 exit code and `specific` as
    /// the service-specific exit code.
    ///
    /// # Errors
    ///
    /// Any error from the report.
    fn report(
        &mut self,
        state: SERVICE_STATUS_CURRENT_STATE,
        exit: u32,
        specific: u32,
    ) -> windows::core::Result<()>;
}

/// Registers the control handler, reports the running state, runs `run`,
/// and reports the stopped state with its result.
///
/// A failed report of the running state changes nothing, because the run
/// still goes on and ends with the stopped report. When the handler does not
/// register, the thread runs no deployment. When the handler does not
/// register or the stopped report fails, the service control manager never
/// gets the stopped state, so the thread must end the process.
fn serve(status: &mut dyn StatusReport, run: impl FnOnce() -> bool) -> End {
    if status.register().is_err() {
        return End::Exit(UNREPORTED_EXIT);
    }
    let _ = status.report(SERVICE_RUNNING, NO_ERROR.0, 0);
    let (exit, specific) = if run() {
        (NO_ERROR.0, 0)
    } else {
        (ERROR_SERVICE_SPECIFIC_ERROR, RUN_FAILED)
    };
    match status.report(SERVICE_STOPPED, exit, specific) {
        Ok(()) => End::Return,
        Err(_) => End::Exit(UNREPORTED_EXIT),
    }
}

/// The [`StatusReport`] of the `DeployarrAgent` service, through
/// `RegisterServiceCtrlHandlerExW` and `SetServiceStatus`.
#[derive(Debug, Default)]
struct WindowsStatus(Option<SERVICE_STATUS_HANDLE>);

impl StatusReport for WindowsStatus {
    fn register(&mut self) -> windows::core::Result<()> {
        // SAFETY: the name is NUL-terminated, and the handler needs no
        // context.
        self.0 = Some(unsafe { RegisterServiceCtrlHandlerExW(NAME_W, Some(handler), None) }?);
        Ok(())
    }

    fn report(
        &mut self,
        state: SERVICE_STATUS_CURRENT_STATE,
        exit: u32,
        specific: u32,
    ) -> windows::core::Result<()> {
        let handle = self
            .0
            .ok_or_else(|| windows::core::Error::from(ERROR_INVALID_HANDLE))?;
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: 0,
            dwWin32ExitCode: exit,
            dwServiceSpecificExitCode: specific,
            dwCheckPoint: 0,
            dwWaitHint: 0,
        };
        // SAFETY: the handle came from `RegisterServiceCtrlHandlerExW`, and
        // `status` is valid for the call.
        unsafe { SetServiceStatus(handle, &raw const status) }
    }
}

/// Answers the service control manager. The service accepts no control,
/// because a step cannot stop part way. It answers an interrogation.
extern "system" fn handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    if control == SERVICE_CONTROL_INTERROGATE {
        NO_ERROR.0
    } else {
        ERROR_CALL_NOT_IMPLEMENTED.0
    }
}

//! The `DeployarrAgent` Windows service: installing it, and running as it.
//!
//! The service starts automatically, runs as LocalSystem, and restarts on
//! failure, as `docs/architecture/agent.md#handoff-from-winpe-to-the-new-os`
//! says. Its command line is `"<agent exe>" service "<content folder>"`.
//!
//! When a step asks for a restart, the service restarts Windows and stops
//! with no error. It starts again at boot and goes on with the deployment.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, CreateServiceW, DeleteService, OpenSCManagerW,
    RegisterServiceCtrlHandlerExW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE,
    SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONSW, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE,
    SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::deployment::{self, Paths};
use crate::process::push_arg;
use crate::reboot::WindowsReboot;

/// The service's name.
pub const NAME: &str = "DeployarrAgent";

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

/// Where the service runs a sequence's content from. `main` sets it before it
/// hands the process to the service control manager.
static CONTENT: OnceLock<PathBuf> = OnceLock::new();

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
/// runs `exe` with the `service` command and `content`.
///
/// # Errors
///
/// Any error from the service control manager, such as
/// `ERROR_SERVICE_EXISTS` when the service is already installed, or
/// `ERROR_ACCESS_DENIED` when the caller is not an administrator. A path that
/// is not valid Unicode fails with `ERROR_INVALID_PARAMETER`.
pub fn install(exe: &Path, content: &Path) -> windows::core::Result<()> {
    let invalid =
        || windows::core::Error::from(windows::Win32::Foundation::ERROR_INVALID_PARAMETER);
    let mut command = String::new();
    push_arg(&mut command, exe.to_str().ok_or_else(invalid)?);
    command.push_str(" service ");
    push_arg(&mut command, content.to_str().ok_or_else(invalid)?);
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

/// Hands the process to the service control manager, which runs the
/// deployment with the content in `content` as the `DeployarrAgent` service.
/// Returns when the service stops.
///
/// # Errors
///
/// Any error from `StartServiceCtrlDispatcherW`, such as
/// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT` when the process is not a
/// service.
pub fn dispatch(content: PathBuf) -> windows::core::Result<()> {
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
extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SAFETY: the name is NUL-terminated, and the handler needs no context.
    let Ok(status) = (unsafe { RegisterServiceCtrlHandlerExW(NAME_W, Some(handler), None) }) else {
        return;
    };
    set_status(status, SERVICE_RUNNING, NO_ERROR.0, 0);
    // `deployment::run` writes why a run failed to the agent's log. A run
    // that restarts Windows has not failed.
    let finished = match (CONTENT.get(), Paths::system()) {
        (Some(content), Ok(paths)) => {
            deployment::run(content, &paths, &mut WindowsReboot::new()).is_ok()
        }
        _ => false,
    };
    if finished {
        set_status(status, SERVICE_STOPPED, NO_ERROR.0, 0);
    } else {
        set_status(
            status,
            SERVICE_STOPPED,
            ERROR_SERVICE_SPECIFIC_ERROR,
            RUN_FAILED,
        );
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

fn set_status(
    handle: SERVICE_STATUS_HANDLE,
    state: SERVICE_STATUS_CURRENT_STATE,
    exit: u32,
    specific: u32,
) {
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
    // `status` is valid for the call. A failed report leaves nothing to do.
    let _ = unsafe { SetServiceStatus(handle, &raw const status) };
}

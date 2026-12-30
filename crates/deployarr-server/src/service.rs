//! Runs the server under the Windows service control manager.
//!
//! The service's command line is `deployarr-server --config <file> service`.
//! A stop or a system shutdown request stops the server as a signal does on
//! Linux, and the service then reports exit code 0. A config file that does
//! not load, a failed start, or a failed listener reports the
//! service-specific exit code 1.
//!
//! The service has no standard error, so its log goes to the Windows Event
//! Log. See [`event_log`].

use std::ffi::OsString;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use tokio::sync::Notify;
use tracing::{error, info};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::{define_windows_service, service_dispatcher};

use crate::db::BUSY_TIMEOUT;
use crate::{Config, STOP_GRACE};

pub mod event_log;
#[cfg(test)]
mod tests;

/// The service's name.
pub const NAME: &str = "DeployarrServer";

/// The exit code that a config file that does not load, a failed start, or a
/// failed listener reports.
pub const FAILED: u32 = 1;

/// How long the service control manager waits for the next report of a start
/// before it counts the service as hung.
const START_WAIT: Duration = Duration::from_secs(60);

/// How often a start that still runs reports. The scan of a large driver
/// folder takes longer than [`START_WAIT`].
const START_REPORT: Duration = Duration::from_secs(20);

/// The config file's path, which `run` passes to the service's thread. The
/// thread loads the file, so that a file that does not load reports a
/// failed start to the service control manager.
static CONFIG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The outcome that the service's thread passes back to `run`. The thread
/// stores it before it reports the stopped state. See [`service_main`].
static OUTCOME: Mutex<Option<anyhow::Result<()>>> = Mutex::new(None);

/// Connects to the service control manager, loads the config file at
/// `config`, and serves until the service stops. Returns the service's
/// outcome, so the process exits with code 0 only after a clean stop. Fails
/// when the process was not started as a service.
pub fn run(config: PathBuf) -> anyhow::Result<()> {
    *CONFIG.lock().unwrap_or_else(PoisonError::into_inner) = Some(config);
    service_dispatcher::start(NAME, ffi_service_main)
        .context("connect to the service control manager")?;
    OUTCOME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| Err(anyhow::anyhow!("the service stopped without an outcome")))
}

define_windows_service!(ffi_service_main, service_main);

/// The service's thread, which the service control manager starts.
///
/// The thread logs the outcome's error and stores the outcome in [`OUTCOME`]
/// before it reports the stopped state, and does nothing after that report
/// that the outcome depends on. `service_dispatcher::start` returns once the
/// service control manager reads the stopped state, and the process can end
/// then, so an outcome stored after the report could reach `run` too late,
/// and `run` would read no outcome. The report is the thread's last step, so
/// `run` needs no way to wait for the thread, which the dispatcher starts
/// and does not hand to `run`.
///
/// When the thread cannot report the stopped state, the dispatcher would
/// wait for it forever and `run` would not return. So the thread ends the
/// process with [`UNREPORTED_EXIT`] instead, after it logs the errors. See
/// [`report_stopped`].
fn service_main(_arguments: Vec<OsString>) {
    let mut status = None;
    let outcome = serve(&mut status);
    if let Err(error) = &outcome {
        log(error);
    }
    let exit = if outcome.is_ok() { 0 } else { FAILED };
    *OUTCOME.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
    let end = report_stopped(status, |status| {
        report(status, ServiceState::Stopped, exit, 0, Duration::ZERO)
    });
    if let End::Exit(code) = end {
        std::process::exit(code);
    }
}

/// The process exit code when the service's thread cannot report the stopped
/// state: [`FAILED`].
const UNREPORTED_EXIT: i32 = FAILED as i32;

/// How the service's thread ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The thread returns, and `run` returns the stored outcome.
    Return,
    /// The thread ends the process with this exit code, because the
    /// dispatcher would wait for a stopped report that never comes.
    Exit(i32),
}

/// Reports the stopped state through `status` with `report`, and says how
/// the thread ends.
///
/// With no status handle, the control handler did not register or the
/// service started twice, so the service control manager never saw the
/// service start and cannot read a stopped state. When `report` fails, the
/// service control manager did not read it either. Both end the process with
/// [`UNREPORTED_EXIT`]. A failed report's error is logged first. The service
/// control manager then sees a process that ended without reporting the
/// stopped state, and gets no service-specific exit code.
fn report_stopped<H>(status: Option<H>, report: impl FnOnce(H) -> anyhow::Result<()>) -> End {
    let Some(status) = status else {
        return End::Exit(UNREPORTED_EXIT);
    };
    match report(status) {
        Ok(()) => End::Return,
        Err(error) => {
            log(&error);
            End::Exit(UNREPORTED_EXIT)
        }
    }
}

/// Runs the service until it stops, and sets `status` to the handle that
/// reports its state once the control handler is registered. Reports every
/// state but the stopped state, which [`service_main`] reports.
fn serve(status: &mut Option<ServiceStatusHandle>) -> anyhow::Result<()> {
    let path = CONFIG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .context("the service started twice")?;
    let stop = Arc::new(Notify::new());
    let requested = Arc::clone(&stop);
    let handle = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            // `notify_one` keeps the request until the server waits for it.
            requested.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })
    .context("register the service control handler")?;
    *status = Some(handle);

    report(handle, ServiceState::StartPending, 0, 0, START_WAIT)?;
    let config = Config::load(&path)?;
    let runtime = tokio::runtime::Runtime::new().context("start the runtime")?;
    runtime.block_on(async {
        let mut start = pin!(crate::start(&config));
        let mut checkpoint = 0;
        let server = loop {
            tokio::select! {
                server = &mut start => break server?,
                () = tokio::time::sleep(START_REPORT) => {
                    checkpoint += 1;
                    report(handle, ServiceState::StartPending, 0, checkpoint, START_WAIT)?;
                }
            }
        };
        report(handle, ServiceState::Running, 0, 0, Duration::ZERO)?;
        info!("running as the {NAME} service");
        server
            .run_until(async {
                stop.notified().await;
                // The stop can take up to the grace period, plus a second for
                // the add-on host, plus the time to close the database, which
                // waits for a write that still waits for the write lock.
                let wait = STOP_GRACE + BUSY_TIMEOUT + Duration::from_secs(5);
                if let Err(error) = report(handle, ServiceState::StopPending, 0, 0, wait) {
                    error!("{error:#}");
                }
            })
            .await
    })
}

/// Logs `error` with its causes.
fn log(error: &anyhow::Error) {
    error!("{error:#}");
}

/// Tells the service control manager the service's state. A running service
/// accepts stop and shutdown requests. A state that is pending for longer
/// than `wait_hint` reports again with a higher `checkpoint`.
fn report(
    status: ServiceStatusHandle,
    state: ServiceState,
    exit: u32,
    checkpoint: u32,
    wait_hint: Duration,
) -> anyhow::Result<()> {
    let controls_accepted = if state == ServiceState::Running {
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
    } else {
        ServiceControlAccept::empty()
    };
    let exit_code = if exit == 0 {
        ServiceExitCode::Win32(0)
    } else {
        ServiceExitCode::ServiceSpecific(exit)
    };
    status
        .set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted,
            exit_code,
            checkpoint,
            wait_hint,
            process_id: None,
        })
        .with_context(|| format!("report the service state {state:?}"))
}

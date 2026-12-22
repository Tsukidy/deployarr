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

use crate::{Config, STOP_GRACE};

pub mod event_log;

/// The service's name.
pub const NAME: &str = "DeployarrServer";

/// The exit code that a config file that does not load, a failed start, or a
/// failed listener reports.
pub const FAILED: u32 = 1;

/// How long the service control manager waits for the start before it
/// counts the service as hung.
const START_WAIT: Duration = Duration::from_secs(60);

/// The config file's path, which `run` passes to the service's thread. The
/// thread loads the file, so that a file that does not load reports a
/// failed start to the service control manager.
static CONFIG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The outcome that the service's thread passes back to `run`.
static OUTCOME: Mutex<Option<anyhow::Result<()>>> = Mutex::new(None);

/// Connects to the service control manager, loads the config file at
/// `config`, and serves until the service stops. Fails when the process was
/// not started as a service.
pub fn run(config: PathBuf) -> anyhow::Result<()> {
    *CONFIG.lock().unwrap_or_else(PoisonError::into_inner) = Some(config);
    service_dispatcher::start(NAME, ffi_service_main)
        .context("connect to the service control manager")?;
    OUTCOME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or(Ok(()))
}

define_windows_service!(ffi_service_main, service_main);

/// The service's thread, which the service control manager starts.
fn service_main(_arguments: Vec<OsString>) {
    let outcome = serve();
    *OUTCOME.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
}

/// Runs the service, and logs each error before it reports the stopped
/// state. The process can end as soon as the service control manager reads
/// that state, so a line logged after it can be lost.
fn serve() -> anyhow::Result<()> {
    let path = CONFIG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .context("the service started twice")
        .inspect_err(log)?;
    let stop = Arc::new(Notify::new());
    let requested = Arc::clone(&stop);
    let status = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            // `notify_one` keeps the request until the server waits for it.
            requested.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })
    .context("register the service control handler")
    .inspect_err(log)?;

    report(status, ServiceState::StartPending, 0, START_WAIT).inspect_err(log)?;
    let outcome = Config::load(&path).and_then(|config| {
        let runtime = tokio::runtime::Runtime::new().context("start the runtime")?;
        runtime.block_on(async {
            let server = crate::start(&config).await?;
            report(status, ServiceState::Running, 0, Duration::ZERO)?;
            info!("running as the {NAME} service");
            server
                .run_until(async {
                    stop.notified().await;
                    // The stop can take up to the grace period, plus the time
                    // to close the database.
                    let wait = STOP_GRACE + Duration::from_secs(5);
                    if let Err(error) = report(status, ServiceState::StopPending, 0, wait) {
                        error!("{error:#}");
                    }
                })
                .await
        })
    });
    if let Err(error) = &outcome {
        log(error);
    }
    let exit = if outcome.is_ok() { 0 } else { FAILED };
    report(status, ServiceState::Stopped, exit, Duration::ZERO).inspect_err(log)?;
    outcome
}

/// Logs `error` with its causes.
fn log(error: &anyhow::Error) {
    error!("{error:#}");
}

/// Tells the service control manager the service's state. A running service
/// accepts stop and shutdown requests.
fn report(
    status: ServiceStatusHandle,
    state: ServiceState,
    exit: u32,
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
            checkpoint: 0,
            wait_hint,
            process_id: None,
        })
        .with_context(|| format!("report the service state {state:?}"))
}

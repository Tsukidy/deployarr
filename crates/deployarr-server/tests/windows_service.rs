//! The `DeployarrServer` Windows service starts, serves the health route
//! over HTTPS, and stops cleanly on a stop request with exit code 0. A
//! service whose config file does not load stops with the service-specific
//! exit code 1.
//!
//! The tests install services, so `cargo test` skips them. CI runs them on
//! its Windows job with `cargo test -p deployarr-server --test
//! windows_service -- --ignored`. They need an administrator, and no
//! installed `DeployarrServer` or `DeployarrServerBadConfig` service.

#![cfg(windows)]

mod common;

use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use common::{TestDir, get_health};
use deployarr_server::service::{FAILED, NAME};
use windows_service::service::{
    Service, ServiceAccess, ServiceErrorControl, ServiceExitCode, ServiceInfo, ServiceStartType,
    ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

/// How long the test waits for the service at each stage.
const WAIT: Duration = Duration::from_secs(120);

/// Deletes the service at the end, whether the test passed or not.
struct Installed(Service);

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = self.0.stop();
        let _ = wait_for(&self.0, ServiceState::Stopped);
        let _ = self.0.delete();
    }
}

/// Waits until the service reaches `state`, and returns its exit code then.
fn wait_for(service: &Service, state: ServiceState) -> Result<ServiceExitCode, String> {
    let start = Instant::now();
    loop {
        let status = service.query_status().map_err(|error| error.to_string())?;
        if status.current_state == state {
            return Ok(status.exit_code);
        }
        if status.current_state == ServiceState::Stopped || start.elapsed() > WAIT {
            return Err(format!(
                "the service is {:?} with exit code {:?}, not {state:?}",
                status.current_state, status.exit_code
            ));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// A loopback port that no listener holds now.
fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port()
}

/// Installs the service `name`, whose command line runs `service` with the
/// config file at `config`.
fn install(name: &str, config: PathBuf) -> Installed {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .expect("connect to the service control manager");
    let info = ServiceInfo {
        name: OsString::from(name),
        display_name: OsString::from(name),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand,
        error_control: ServiceErrorControl::Normal,
        executable_path: env!("CARGO_BIN_EXE_deployarr-server").into(),
        launch_arguments: vec![
            OsString::from("--config"),
            config.into_os_string(),
            OsString::from("service"),
        ],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    Installed(
        manager
            .create_service(
                &info,
                ServiceAccess::START
                    | ServiceAccess::STOP
                    | ServiceAccess::QUERY_STATUS
                    | ServiceAccess::DELETE,
            )
            .expect("install the service"),
    )
}

#[test]
#[ignore = "installs the DeployarrServer service, which needs an administrator"]
fn the_service_serves_and_stops_cleanly() {
    let dir = TestDir::create("windows-service");
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, free_port()));
    let config = dir.write_config(&addr.to_string());
    let service = install(NAME, config);

    service.0.start::<&str>(&[]).expect("start the service");
    wait_for(&service.0, ServiceState::Running).expect("the service runs");

    let response = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(response.ends_with("\r\n\r\nok"), "{response}");

    service.0.stop().expect("stop the service");
    let exit = wait_for(&service.0, ServiceState::Stopped).expect("the service stops");
    assert_eq!(exit, ServiceExitCode::Win32(0));
    assert!(
        std::net::TcpStream::connect(addr).is_err(),
        "the listener is still open"
    );
}

/// The process runs one service, so the service control manager does not
/// check the name that the server gives it, and this test can use its own
/// name beside the other test.
#[test]
#[ignore = "installs the DeployarrServerBadConfig service, which needs an administrator"]
fn a_config_file_that_does_not_load_reports_a_failed_start() {
    let dir = TestDir::create("windows-service-bad-config");
    // `listen` holds no socket address, so the config file does not load.
    let config = dir.write_config("not an address");
    let service = install("DeployarrServerBadConfig", config);

    // The service may stop before the start call returns, so the test reads
    // the exit code from the stopped state either way.
    let _ = service.0.start::<&str>(&[]);
    let exit = wait_for(&service.0, ServiceState::Stopped).expect("the service stops");
    assert_eq!(exit, ServiceExitCode::ServiceSpecific(FAILED));
}

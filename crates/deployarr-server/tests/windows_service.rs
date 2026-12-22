//! The `DeployarrServer` Windows service starts, serves the health route
//! over HTTPS, and stops cleanly on a stop request with exit code 0. A
//! service whose config file does not load stops with the service-specific
//! exit code 1. The service process's own exit code is 0 after the clean
//! stop and not 0 after the failure. Both write their log to the Windows
//! Event Log, under a source that no install step registered.
//!
//! The tests install services, so `cargo test` skips them. CI runs them on
//! its Windows job with `cargo test -p deployarr-server --test
//! windows_service -- --ignored`. They need an administrator, no installed
//! `DeployarrServer` or `DeployarrServerBadConfig` service, and no
//! registered `DeployarrServer` event source.

#![cfg(windows)]

mod common;

use std::ffi::OsString;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};
use std::{ptr, thread};

use common::{TestDir, get_health};
use deployarr_server::service::event_log::SOURCE;
use deployarr_server::service::{FAILED, NAME};
use windows_service::service::{
    Service, ServiceAccess, ServiceErrorControl, ServiceExitCode, ServiceInfo, ServiceStartType,
    ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_OUTBOUND, WriteFile};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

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

/// A handle to the service process, which keeps the process's exit code
/// readable after the process ends.
struct Process(OwnedHandle);

impl Process {
    /// Opens the process with the id `id`, which must still run.
    fn open(id: u32) -> Self {
        // SAFETY: the call takes no pointers.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
        assert!(
            !handle.is_null(),
            "open the service process {id}: {}",
            io::Error::last_os_error()
        );
        // SAFETY: the handle is open, and nothing else owns it.
        Self(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// Waits until the process ends, and returns its exit code.
    fn exit_code(&self) -> u32 {
        let start = Instant::now();
        loop {
            let mut code = 0;
            // SAFETY: the handle is open, and `code` outlives the call.
            let read = unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) };
            assert!(
                read != 0,
                "read the service process's exit code: {}",
                io::Error::last_os_error()
            );
            if code != STILL_ACTIVE as u32 {
                return code;
            }
            assert!(start.elapsed() < WAIT, "the service process still runs");
            thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Serves `text` once as a config file at a new named pipe, and returns the
/// pipe's path. The returned receiver gets the process that reads the pipe,
/// which the thread opens before it writes `text`, so the process cannot
/// end before the test holds it.
fn serve_config(text: String) -> (PathBuf, mpsc::Receiver<Process>) {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a time after 1970")
        .as_nanos();
    let path = format!(
        r"\\.\pipe\deployarr-server-test-{}-{nanos}",
        std::process::id()
    );
    let name: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the
    // call, and a null security descriptor means the default one.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_OUTBOUND,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            0,
            0,
            ptr::null(),
        )
    };
    assert!(
        pipe != INVALID_HANDLE_VALUE,
        "create the pipe {path}: {}",
        io::Error::last_os_error()
    );
    // SAFETY: the handle is open, and nothing else owns it.
    let pipe = unsafe { OwnedHandle::from_raw_handle(pipe) };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let handle = pipe.as_raw_handle();
        // SAFETY: the pipe is open, and a null `OVERLAPPED` means a blocking
        // call.
        let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) } != 0
            || io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32);
        assert!(
            connected,
            "connect the pipe: {}",
            io::Error::last_os_error()
        );
        let mut id = 0;
        // SAFETY: the pipe is open, and `id` outlives the call.
        let read = unsafe { GetNamedPipeClientProcessId(handle, &mut id) };
        assert!(
            read != 0,
            "read the pipe's client process id: {}",
            io::Error::last_os_error()
        );
        let process = Process::open(id);
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let mut written = 0;
            // SAFETY: the pipe is open, `rest` and `written` outlive the
            // call, and a null `OVERLAPPED` means a blocking call.
            let wrote = unsafe {
                WriteFile(
                    handle,
                    rest.as_ptr(),
                    u32::try_from(rest.len()).unwrap_or(u32::MAX),
                    &mut written,
                    ptr::null_mut(),
                )
            };
            assert!(
                wrote != 0,
                "write the config to the pipe: {}",
                io::Error::last_os_error()
            );
            rest = &rest[written as usize..];
        }
        // Waits until the client read the text. Dropping the pipe then
        // closes it, which the client reads as the end of the file.
        // SAFETY: the pipe is open.
        unsafe { FlushFileBuffers(handle) };
        drop(pipe);
        let _ = sender.send(process);
    });
    (PathBuf::from(path), receiver)
}

/// A loopback port that no listener holds now.
fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port()
}

/// The `Level` that the Event Log gives an error entry.
const ERROR: u8 = 2;

/// The `Level` that the Event Log gives a warning entry.
const WARNING: u8 = 3;

/// The `Level` that the Event Log gives an information entry.
const INFORMATION: u8 = 4;

/// One entry that the server wrote to the Event Log.
#[derive(Debug)]
struct Entry {
    level: u8,
    text: String,
}

/// The text between the first `start` and the next `end` in `xml`.
fn between<'a>(xml: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = xml.find(start)? + start.len();
    let to = from + xml[from..].find(end)?;
    Some(&xml[from..to])
}

/// Undoes the escapes of XML text.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The Application log's entries under the server's source since `started`,
/// newest first, and the XML that `wevtutil` printed. The query takes a
/// minute more, so it misses no entry.
fn event_log_entries(started: Instant) -> (Vec<Entry>, String) {
    let since = started.elapsed() + Duration::from_secs(60);
    let query = format!(
        "/q:\"*[System[Provider[@Name='{SOURCE}'] and TimeCreated[timediff(@SystemTime) <= {}]]]\"",
        since.as_millis()
    );
    let output = Command::new("wevtutil")
        .args(["qe", "Application"])
        .raw_arg(query)
        .args(["/f:xml", "/rd:true"])
        .output()
        .expect("run wevtutil");
    assert!(
        output.status.success(),
        "wevtutil failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let xml = String::from_utf8_lossy(&output.stdout).into_owned();
    let entries = xml
        .split("</Event>")
        .filter_map(|event| {
            // The element may carry attributes, so the text starts after the
            // first `>`.
            let data = between(event, "<Data", "</Data>")?;
            Some(Entry {
                level: between(event, "<Level>", "</Level>")?.parse().ok()?,
                text: unescape(&data[data.find('>')? + 1..]),
            })
        })
        .collect();
    (entries, xml)
}

/// Waits until the server's entries since `started` pass `check`, and
/// fails with the entries when they do not.
fn wait_for_entries(started: Instant, check: impl Fn(&[Entry]) -> bool) {
    let waiting = Instant::now();
    loop {
        let (entries, xml) = event_log_entries(started);
        if check(&entries) {
            return;
        }
        assert!(
            waiting.elapsed() < WAIT,
            "the Event Log lacks an entry: {entries:#?}\n{xml}"
        );
        thread::sleep(Duration::from_secs(1));
    }
}

/// Fails when an install step registered the server's event source, so the
/// tests show that the service logs without one.
fn assert_source_not_registered() {
    let key = format!(r"HKLM\SYSTEM\CurrentControlSet\Services\EventLog\Application\{SOURCE}");
    let status = Command::new("reg")
        .args(["query", &key])
        .output()
        .expect("run reg")
        .status;
    assert!(!status.success(), "the event source is registered at {key}");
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
    let started = Instant::now();
    assert_source_not_registered();
    let dir = TestDir::create("windows-service");
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, free_port()));
    let config = dir.write_config(&addr.to_string());
    // The setting logs a warning at each start.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&config)
        .and_then(|mut file| file.write_all(b"admin_allow_remote = true\n"))
        .expect("turn on admin_allow_remote");
    let service = install(NAME, config);

    service.0.start::<&str>(&[]).expect("start the service");
    wait_for(&service.0, ServiceState::Running).expect("the service runs");
    let id = service
        .0
        .query_status()
        .expect("query the service")
        .process_id
        .expect("a running service's process id");
    let process = Process::open(id);

    let response = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(response.ends_with("\r\n\r\nok"), "{response}");

    service.0.stop().expect("stop the service");
    let exit = wait_for(&service.0, ServiceState::Stopped).expect("the service stops");
    assert_eq!(exit, ServiceExitCode::Win32(0));
    assert_eq!(process.exit_code(), 0, "the service process's exit code");
    assert!(
        std::net::TcpStream::connect(addr).is_err(),
        "the listener is still open"
    );

    // The port is this run's, so the listening entry marks the run. The
    // warning comes before it and the stop after it. The list is newest
    // first.
    let listening = format!("deployarr_server: listening for HTTPS address={addr}");
    wait_for_entries(started, |entries| {
        let Some(at) = entries
            .iter()
            .position(|entry| entry.level == INFORMATION && entry.text.ends_with(&listening))
        else {
            return false;
        };
        let stopped = entries[..at].iter().any(|entry| {
            entry.level == INFORMATION && entry.text.ends_with("deployarr_server: stopped")
        });
        let warned = entries[at..].iter().any(|entry| {
            entry.level == WARNING && entry.text.contains("`admin_allow_remote` is on")
        });
        stopped && warned
    });
}

/// The process runs one service, so the service control manager does not
/// check the name that the server gives it, and this test can use its own
/// name beside the other test.
#[test]
#[ignore = "installs the DeployarrServerBadConfig service, which needs an administrator"]
fn a_config_file_that_does_not_load_reports_a_failed_start() {
    let dir = TestDir::create("windows-service-bad-config");
    // `listen` holds no socket address, so the config file does not load.
    let text =
        std::fs::read_to_string(dir.write_config("not an address")).expect("read the config");
    // The service reads the file from a pipe, so the test opens the service
    // process before the process can end, and reads its exit code.
    let (config, reader) = serve_config(text);
    let started = Instant::now();
    let path = config.display().to_string();
    let service = install("DeployarrServerBadConfig", config);

    // The service may stop before the start call returns, so the test reads
    // the exit code from the stopped state either way.
    let _ = service.0.start::<&str>(&[]);
    let process = reader
        .recv_timeout(WAIT)
        .expect("the service reads the config from the pipe");
    let exit = wait_for(&service.0, ServiceState::Stopped).expect("the service stops");
    assert_eq!(exit, ServiceExitCode::ServiceSpecific(FAILED));
    assert_ne!(process.exit_code(), 0, "the service process's exit code");

    // The pipe's name holds the test's process id and the time, so the
    // error's text marks the run.
    let load_error = format!("check the config file {path}");
    wait_for_entries(started, |entries| {
        entries
            .iter()
            .any(|entry| entry.level == ERROR && entry.text.contains(&load_error))
    });
}

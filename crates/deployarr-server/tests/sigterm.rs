//! `deployarr-server serve` stops cleanly on SIGTERM, which `systemctl stop`
//! sends: it closes its listeners and its database, logs that it stopped,
//! and exits with code 0.

#![cfg(unix)]

mod common;
mod serve;

use std::process::Command;
use std::sync::mpsc;

use common::{TestDir, get_health};
use serve::WAIT;

#[test]
fn serve_stops_cleanly_on_sigterm() {
    let dir = TestDir::create("sigterm");
    let config = dir.write_config("127.0.0.1:0");
    let (mut server, addr, mut seen, log) = serve::start(&config);

    let response = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(response.ends_with("\r\n\r\nok"), "{response}");

    stop(&mut server, &log, &mut seen);
    assert!(
        seen.iter().any(|line| line.ends_with("stopped")),
        "{seen:#?}"
    );
}

/// The start waits for the driver scan, and a stop does not.
#[test]
fn sigterm_stops_a_start_that_still_scans_the_driver_folder() {
    let dir = TestDir::create("sigterm-scan");
    let config = dir.write_config("127.0.0.1:0");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("driver_dir = \"drivers\"\n");
    std::fs::write(&config, text).unwrap();
    let drivers = config.with_file_name("drivers");
    std::fs::create_dir(&drivers).unwrap();
    std::fs::write(drivers.join("a.inf"), "[Version]\nClass=Net\n").unwrap();
    // The file takes no space on the disk, and its hash takes minutes.
    std::fs::File::create(drivers.join("a.sys"))
        .and_then(|file| file.set_len(1 << 38))
        .unwrap();
    let (mut server, log) = serve::spawn(&config);
    let mut seen = Vec::new();
    while !seen
        .last()
        .is_some_and(|line: &String| line.contains("read the driver folder"))
    {
        seen.push(log.recv_timeout(WAIT).expect("the scan starts"));
    }

    stop(&mut server, &log, &mut seen);

    assert!(
        !seen.iter().any(|line| line.contains("listening")),
        "{seen:#?}"
    );
}

/// Sends SIGTERM to the server, and waits until it exits with code 0. Adds
/// the rest of its log to `seen`.
fn stop(server: &mut serve::Server, log: &mpsc::Receiver<String>, seen: &mut Vec<String>) {
    let kill = Command::new("kill")
        .arg("-TERM")
        .arg(server.0.id().to_string())
        .status()
        .expect("run kill");
    assert!(kill.success());
    // The pipe closes when the server exits.
    loop {
        match log.recv_timeout(WAIT) {
            Ok(line) => seen.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the server did not stop: {seen:#?}"),
        }
    }
    let status = server.0.wait().expect("wait for the server");
    assert!(status.success(), "{status}: {seen:#?}");
    assert!(
        seen.iter().any(|line| line.contains("received SIGTERM")),
        "{seen:#?}"
    );
}

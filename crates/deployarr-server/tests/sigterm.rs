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
    assert!(
        seen.iter().any(|line| line.ends_with("stopped")),
        "{seen:#?}"
    );
}

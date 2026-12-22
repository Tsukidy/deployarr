//! `deployarr-server serve` stops cleanly on SIGTERM, which `systemctl stop`
//! sends: it closes its listeners and its database, logs that it stopped,
//! and exits with code 0.

#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use common::{TestDir, get_health};

/// How long the test waits for the server at each stage.
const WAIT: Duration = Duration::from_secs(60);

/// Kills the server if the test ends before the server does.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn serve_stops_cleanly_on_sigterm() {
    let dir = TestDir::create("sigterm");
    let config = dir.write_config("127.0.0.1:0");
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_deployarr-server"))
            .arg("--config")
            .arg(&config)
            .arg("serve")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the server"),
    );

    // The log names the port that the listener took.
    let stderr = server.0.stderr.take().expect("the server's stderr");
    let (lines, log) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = Vec::new();
    let addr: SocketAddr = loop {
        let line = log
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("no listener in the log: {seen:#?}"));
        let addr = line
            .contains("listening for HTTPS")
            .then(|| line.split_once("address=").map(|(_, addr)| addr.trim()))
            .flatten()
            .map(|addr| addr.parse().expect("a socket address"));
        seen.push(line);
        if let Some(addr) = addr {
            break addr;
        }
    };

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

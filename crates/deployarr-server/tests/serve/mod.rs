//! Runs `deployarr-server serve` for the tests that need the whole server.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// How long a test waits for the server at each stage.
pub const WAIT: Duration = Duration::from_secs(60);

/// Kills the server if the test ends before the server does.
pub struct Server(pub Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs the server with the config file `config`. Returns the server, and a
/// receiver of each line of its log. The receiver disconnects when the server
/// exits. On Unix the server has the usual umask of 022, whatever the umask
/// of the test is.
pub fn spawn(config: &Path) -> (Server, mpsc::Receiver<String>) {
    const PROGRAM: &str = env!("CARGO_BIN_EXE_deployarr-server");
    #[cfg(unix)]
    let mut command = {
        let mut shell = Command::new("sh");
        shell.args(["-c", "umask 022 && exec \"$0\" \"$@\"", PROGRAM]);
        shell
    };
    #[cfg(not(unix))]
    let mut command = Command::new(PROGRAM);
    let mut server = Server(
        command
            .arg("--config")
            .arg(config)
            .arg("serve")
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the server"),
    );

    let stderr = server.0.stderr.take().expect("the server's stderr");
    let (lines, log) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            // A failed test shows the server's log.
            println!("server: {line}");
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    (server, log)
}

/// Starts the server with the config file `config`, which names one
/// listener, and waits until it listens. Returns the server, the address
/// that its listener took, the log up to there, and a receiver of each later
/// line of the log, as [`spawn`] does.
pub fn start(config: &Path) -> (Server, SocketAddr, Vec<String>, mpsc::Receiver<String>) {
    let (server, log) = spawn(config);
    // The log names the port that the listener took.
    let mut seen = Vec::new();
    loop {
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
            return (server, addr, seen, log);
        }
    }
}

//! The whole server with a local admin password in its config file: the
//! deployment and the secrets route hold the password, and no log line and no
//! error does.

mod common;

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{TestDir, connect, get_health};
use serde_json::{Value, json};

const PASSWORD: &str = "hunter2-Sw0rdfish";
const MAC: &str = "00:15:5D:01:02:03";

/// Kills the server when the test ends.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn server(config: &Path, command: &str) -> Command {
    let mut server = Command::new(env!("CARGO_BIN_EXE_deployarr-server"));
    server
        .arg("--config")
        .arg(config)
        .arg(command)
        // The most that the server can log.
        .env("RUST_LOG", "trace")
        .stdin(Stdio::null());
    server
}

/// Waits until the log at `path` names the address of the listener.
fn listening(path: &Path) -> SocketAddr {
    let start = Instant::now();
    loop {
        let log = std::fs::read_to_string(path).expect("read the log");
        let addr = log
            .lines()
            .filter(|line| line.contains("listening for HTTPS"))
            .find_map(|line| line.split_once("address=")?.1.trim().parse().ok());
        if let Some(addr) = addr {
            return addr;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no listener: {log}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// Sends a JSON request, and returns the whole answer.
fn send(dir: &TestDir, addr: SocketAddr, method: &str, path: &str, body: &Value) -> String {
    let body = body.to_string();
    let mut tls = connect(addr, dir.ca_cert()).expect("connect to the server");
    write!(
        tls,
        "{method} /api/v1/{path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("send the request");
    let mut answer = Vec::new();
    match tls.read_to_end(&mut answer) {
        Ok(_) => {}
        // The server may close without a TLS close_notify.
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {}
        Err(error) => panic!("{method} {path}: {error}"),
    }
    String::from_utf8(answer).expect("a UTF-8 answer")
}

fn json_of(answer: &str) -> Value {
    let (_, body) = answer.split_once("\r\n\r\n").expect("an answer's body");
    serde_json::from_str(body).unwrap_or_else(|error| panic!("{answer}: {error}"))
}

#[test]
fn a_deployment_gets_the_password_and_no_log_line_holds_it() {
    let dir = TestDir::create("local-admin");
    let config = dir.write_config("127.0.0.1:0");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(&format!("local_admin_password = \"{PASSWORD}\"\n"));
    std::fs::write(&config, text).unwrap();
    let log = config.with_extension("log");
    let child = server(&config, "serve")
        .stdout(Stdio::null())
        .stderr(File::create(&log).unwrap())
        .spawn()
        .expect("start the server");
    let _server = Server(child);
    let addr = listening(&log);
    let health = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(health.ends_with("ok"), "{health}");

    let meta = |id: &str| {
        let id = format!("00000000-0000-4000-8000-{id:0>12}");
        json!({ "id": id, "name": "x", "enabled": true, "continue_on_error": false })
    };
    let sequence = json!({
        "schema_version": 1, "id": "W11", "version": 1, "name": "W11",
        "default_vars": [{ "name": "EndState", "value": "ReadyToUse" }],
        "root": { "meta": meta("1"), "children": [{ "step": {
            "meta": meta("2"), "run_in": "win_pe",
            "action": { "partition_disk": { "layout": "uefi-gpt" } },
        } }] },
    });
    let saved = send(&dir, addr, "POST", "admin/task-sequences", &sequence);
    assert!(saved.starts_with("HTTP/1.1 201"), "{saved}");
    let record = json!({ "mac": MAC, "task_sequence": "W11" });
    let stored = send(&dir, addr, "POST", "admin/pre-staged-records", &record);
    assert!(stored.starts_with("HTTP/1.1 201"), "{stored}");
    let registration = json!({
        "identity": [{ "kind": "mac", "value": MAC }], "environment": "win_pe",
    });
    let answer = send(&dir, addr, "POST", "agent/registrations", &registration);
    assert!(answer.contains(PASSWORD), "{answer}");
    let id = json_of(&answer)["registered"]["deployment_id"].clone();
    let deployment = format!("admin/deployments/{}", id.as_str().unwrap());
    let secrets = send(
        &dir,
        addr,
        "GET",
        &format!("{deployment}/secrets"),
        &json!({}),
    );
    assert_eq!(
        json_of(&secrets),
        json!([{ "name": "LocalAdminPassword", "value": { "scalar": PASSWORD },
                 "source": "server" }])
    );
    let variables = send(
        &dir,
        addr,
        "GET",
        &format!("{deployment}/variables"),
        &json!({}),
    );
    assert!(variables.contains("LocalAdminPassword"), "{variables}");
    assert!(!variables.contains(PASSWORD), "{variables}");

    // The server logs before it answers, so the log holds each request.
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(log.contains("DEBUG"), "{log}");
    for line in log.lines() {
        assert!(!line.contains(PASSWORD), "{line}");
    }
}

#[test]
fn a_misspelled_key_stops_every_command_with_an_error_that_leaves_the_password_out() {
    let dir = TestDir::create("local-admin-misspelled");
    let config = dir.write_config("127.0.0.1:0");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str(&format!("local_admin_pasword = \"{PASSWORD}\"\n"));
    std::fs::write(&config, text).unwrap();
    for command in ["serve", "ca-cert"] {
        let output = server(&config, command).output().expect("run the server");
        assert!(!output.status.success(), "{command}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("line 4: unknown field `local_admin_pasword`"),
            "{error}"
        );
        assert!(!error.contains(PASSWORD), "{error}");
    }
}

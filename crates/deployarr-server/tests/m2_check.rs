//! The second bullet of the M2 check in `docs/roadmap.md`: the same test
//! passes with the server on Linux and on Windows.
//!
//! The test runs `deployarr-server serve` and plays both the admin and the
//! agent over HTTPS. The admin saves a task sequence, uploads its script,
//! and pre-stages a PC. The agent registers, downloads the script, and sends
//! events, a heartbeat, a result, and its log. The admin reads them back
//! from both server-sent event streams.

mod common;
mod serve;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::sync::mpsc;
use std::thread;

use common::{TestDir, Tls, connect, get_health};
use deployarr_core::action::ActionKind;
use deployarr_core::agent_api::{
    DeploymentResult, Event, EventBatch, NumberedEvent, RegisterAnswer, Registered,
};
use deployarr_core::monitor::{DeploymentState, DeploymentSummary, StoredEvent};
use rustls::pki_types::CertificateDer;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use serve::WAIT;
use sha2::Digest;

const ADMIN: &str = "/api/v1/admin";
const AGENT: &str = "/api/v1/agent";
const JSON: &str = "Content-Type: application/json\r\n";
const MAC: &str = "00:15:5D:01:02:03";
const STEP: &str = "00000000-0000-4000-8000-000000000002";
const SCRIPT: &[u8] = b"param($Name)\r\nWrite-Output $Name\r\n";

/// An HTTPS client of the server that trusts only its CA.
struct Client {
    addr: SocketAddr,
    ca: CertificateDer<'static>,
}

impl Client {
    /// Sends a request on a new connection. `headers` holds whole lines, each
    /// with its CRLF. Returns the connection after the answer's head, and the
    /// head.
    fn send(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        body: &[u8],
    ) -> (BufReader<Tls>, String) {
        let mut tls = connect(self.addr, self.ca.clone()).expect("connect to the server");
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
             Content-Length: {}\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(body);
        tls.write_all(&request).expect("send the request");
        let mut tls = BufReader::new(tls);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            let read = tls.read_line(&mut head).expect("read the answer's head");
            assert!(read > 0, "{method} {path}: the answer ended at {head:?}");
        }
        (tls, head)
    }

    /// Sends a request, and returns the answer's status and body.
    fn call(&self, method: &str, path: &str, headers: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let (mut tls, head) = self.send(method, path, headers, body);
        let length = header(&head, "content-length").map_or(0, |length| {
            length.parse().expect("the answer's Content-Length")
        });
        assert_eq!(header(&head, "transfer-encoding"), None, "{head}");
        let mut answer = vec![0; length];
        tls.read_exact(&mut answer).expect("read the answer's body");
        (status(&head), answer)
    }

    /// Sends a request that must get `expected`, and returns the body.
    fn expect(
        &self,
        expected: u16,
        method: &str,
        path: &str,
        headers: &str,
        body: &[u8],
    ) -> Vec<u8> {
        let (status, answer) = self.call(method, path, headers, body);
        assert_eq!(
            status,
            expected,
            "{method} {path}: {}",
            String::from_utf8_lossy(&answer)
        );
        answer
    }

    /// Opens the server-sent event stream at `path`.
    fn stream<T: DeserializeOwned + Send + 'static>(&self, path: &str) -> Events<T> {
        let (tls, head) = self.send("GET", path, "Accept: text/event-stream\r\n", b"");
        assert_eq!(status(&head), 200, "{head}");
        assert_eq!(
            header(&head, "content-type").as_deref(),
            Some("text/event-stream")
        );
        assert_eq!(
            header(&head, "transfer-encoding").as_deref(),
            Some("chunked")
        );
        let (events, received) = mpsc::channel();
        // The thread ends when the server does.
        thread::spawn(move || {
            let mut id = None;
            let mut data = String::new();
            for line in BufReader::new(Chunked::new(tls)).lines() {
                let Ok(line) = line else { break };
                if let Some(value) = line.strip_prefix("id:") {
                    id = Some(value.trim().to_owned());
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push_str(value.trim());
                } else if line.is_empty() && !data.is_empty() {
                    let event = serde_json::from_str(&data)
                        .unwrap_or_else(|error| panic!("the event {data}: {error}"));
                    if events.send((id.take(), event)).is_err() {
                        break;
                    }
                    data.clear();
                }
            }
        });
        Events(received)
    }
}

/// The status code of an answer's head.
fn status(head: &str) -> u16 {
    head.split(' ')
        .nth(1)
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("no status in {head:?}"))
}

/// The value of the header `name` in an answer's head.
fn header(head: &str, name: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_owned())
}

/// The body of an answer with `Transfer-Encoding: chunked`.
struct Chunked<R> {
    inner: R,
    /// The bytes left in the current chunk.
    left: usize,
    first: bool,
}

impl<R: BufRead> Chunked<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            left: 0,
            first: true,
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            let mut line = String::new();
            if !self.first {
                // The CRLF after the last chunk's bytes.
                self.inner.read_line(&mut line)?;
                line.clear();
            }
            self.first = false;
            self.inner.read_line(&mut line)?;
            self.left = usize::from_str_radix(line.trim(), 16).map_err(io::Error::other)?;
            if self.left == 0 {
                return Ok(0);
            }
        }
        let most = buffer.len().min(self.left);
        let read = self.inner.read(&mut buffer[..most])?;
        self.left -= read;
        Ok(read)
    }
}

/// The events of one stream, each with its ID.
struct Events<T>(mpsc::Receiver<(Option<String>, T)>);

impl<T> Events<T> {
    /// The next event. Fails when none comes within [`WAIT`].
    fn next(&self) -> (Option<String>, T) {
        self.0
            .recv_timeout(WAIT)
            .expect("the stream sent no further event")
    }
}

fn parse<T: DeserializeOwned>(json: &[u8]) -> T {
    serde_json::from_slice(json)
        .unwrap_or_else(|error| panic!("{}: {error}", String::from_utf8_lossy(json)))
}

fn to_json<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("write the JSON")
}

#[test]
fn a_deployment_runs_over_https_and_both_streams_show_it() {
    let dir = TestDir::create("m2-check");
    let config = dir.write_config("127.0.0.1:0");
    // The log's receiver stays, so the server can always write its log.
    let (_server, addr, _, _log) = serve::start(&config);
    let health = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(health.ends_with("\r\n\r\nok"), "{health}");
    let client = Client {
        addr,
        ca: dir.ca_cert(),
    };

    // The admin saves the task sequence and its content, and pre-stages the
    // PC.
    let sequence = json!({
        "schema_version": 1,
        "id": "M2-CHECK",
        "version": 1,
        "name": "M2 check",
        "default_vars": [
            { "name": "OSDComputerName", "value": "from-the-default" },
            { "name": "TimeZone", "value": "UTC" },
        ],
        "root": {
            "meta": {
                "id": "00000000-0000-4000-8000-000000000001",
                "name": "M2 check",
                "enabled": true,
                "continue_on_error": false,
            },
            "children": [{ "step": {
                "meta": {
                    "id": STEP,
                    "name": "Write the name",
                    "enabled": true,
                    "continue_on_error": false,
                },
                "run_in": "full_os",
                "action": { "run_powershell": {
                    "script": "scripts/name.ps1",
                    "args": ["%OSDComputerName%"],
                } },
            } }],
        },
    });
    let saved: Value = parse(&client.expect(
        201,
        "POST",
        &format!("{ADMIN}/task-sequences"),
        JSON,
        &to_json(&sequence),
    ));
    assert_eq!(saved["saved"]["version"], 1, "{saved}");
    client.expect(
        201,
        "PUT",
        &format!("{ADMIN}/content/scripts/name.ps1"),
        "",
        SCRIPT,
    );
    let record = json!({
        "mac": MAC,
        "task_sequence": "M2-CHECK",
        "variables": [{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }],
    });
    client.expect(
        201,
        "POST",
        &format!("{ADMIN}/pre-staged-records"),
        JSON,
        &to_json(&record),
    );
    let list = client.stream::<DeploymentSummary>(&format!("{ADMIN}/deployments/stream"));

    // The agent registers, and gets the program, the variables, and the
    // content that the server froze. The list stream shows the deployment.
    let registration = json!({ "identity": [{ "kind": "mac", "value": MAC }] });
    let answer = client.expect(
        201,
        "POST",
        &format!("{AGENT}/registrations"),
        JSON,
        &to_json(&registration),
    );
    let RegisterAnswer::Registered(Registered {
        deployment_id,
        program,
        variables,
        manifest,
        drivers: _,
        images: _,
        credential,
    }) = parse(&answer)
    else {
        panic!("the server refused the registration");
    };
    let program = serde_json::to_string(&program).expect("write the program");
    assert!(program.contains(STEP), "{program}");
    let variables = serde_json::to_string(&variables).expect("write the variables");
    assert!(variables.contains("PC-042"), "{variables}");
    assert!(variables.contains("UTC"), "{variables}");
    assert!(!variables.contains("from-the-default"), "{variables}");
    assert_eq!(manifest.len(), 1, "{manifest:?}");
    assert_eq!(manifest[0].content.to_string(), "scripts/name.ps1");
    assert_eq!(manifest[0].size, SCRIPT.len() as u64);
    let (_, created) = list.next();
    assert_eq!(created.id, deployment_id);
    assert_eq!(created.mac, MAC);
    assert_eq!(created.state, DeploymentState::Running);
    assert_eq!(created.task_sequence.to_string(), "M2-CHECK");
    assert_eq!(created.version, 1);
    assert_eq!(created.current_step, None);
    assert_eq!(created.last_heartbeat_at, None);

    // The agent downloads the content with the deployment's credential.
    let deployment = format!("{AGENT}/deployments/{}", deployment_id.0);
    let bearer = format!("Authorization: Bearer {}\r\n", credential.expose());
    let json_bearer = format!("{JSON}{bearer}");
    let blob = client.expect(
        200,
        "GET",
        &format!("{deployment}/blobs/{}", manifest[0].sha256),
        &bearer,
        b"",
    );
    assert_eq!(blob, SCRIPT);
    assert_eq!(
        <[u8; 32]>::from(sha2::Sha256::digest(&blob)),
        *manifest[0].sha256.as_bytes()
    );

    // One event reaches the server before the deployment's stream opens, and
    // the others after.
    let sent: Vec<Event> = parse(&to_json(&json!([
        { "step_start": {
            "node": STEP,
            "kind": "run_powershell",
            "templates": ["%OSDComputerName%"],
        } },
        { "log": { "node": STEP, "severity": "info", "text": "PC-042" } },
        { "step_end": { "node": STEP, "end": "succeeded" } },
    ])));
    let send_events = |first: u64, events: &[Event]| {
        let batch = EventBatch {
            events: (first..)
                .zip(events)
                .map(|(number, event)| NumberedEvent {
                    number,
                    event: event.clone(),
                })
                .collect(),
        };
        client.expect(
            204,
            "POST",
            &format!("{deployment}/events"),
            &json_bearer,
            &to_json(&batch),
        );
    };
    send_events(1, &sent[..1]);
    let events = client.stream::<StoredEvent>(&format!(
        "{ADMIN}/deployments/{}/events/stream",
        deployment_id.0
    ));
    // The stream has sent what the server held, so it can send the other
    // events only when it sees each change.
    let mut streamed = vec![events.next()];
    let (_, started) = list.next();
    assert_eq!(started.id, deployment_id);
    let step = started.current_step.expect("the list shows the step");
    assert_eq!(step.node.0.to_string(), STEP);
    assert_eq!(step.kind, ActionKind::RunPowerShell);

    client.expect(
        204,
        "POST",
        &format!("{deployment}/heartbeat"),
        &bearer,
        b"",
    );
    let (_, beat) = list.next();
    assert!(beat.last_heartbeat_at.is_some(), "{beat:?}");

    send_events(2, &sent[1..]);
    let (_, ended) = list.next();
    assert_eq!(ended.current_step, None);
    assert_eq!(ended.state, DeploymentState::Running);

    client.expect(
        204,
        "PUT",
        &format!("{deployment}/result"),
        &json_bearer,
        &to_json(&DeploymentResult::Succeeded),
    );
    let (_, finished) = list.next();
    assert_eq!(finished.id, deployment_id);
    assert_eq!(finished.state, DeploymentState::Succeeded);
    assert_eq!(finished.error, None);
    client.expect(
        204,
        "PUT",
        &format!("{deployment}/log"),
        &bearer,
        b"the CMTrace log",
    );

    // The deployment's stream sent each event once, in order, under its
    // number, and the events route answers the same ones.
    streamed.extend((1..sent.len()).map(|_| events.next()));
    let streamed: Vec<StoredEvent> = sent
        .iter()
        .zip(1..)
        .zip(streamed)
        .map(|((event, number), (id, stored))| {
            assert_eq!(id, Some(stored.seq.to_string()));
            assert_eq!(stored.number, number);
            assert_eq!(stored.event, *event);
            stored
        })
        .collect();
    let stored: Vec<StoredEvent> = parse(&client.expect(
        200,
        "GET",
        &format!("{ADMIN}/deployments/{}/events", deployment_id.0),
        "",
        b"",
    ));
    assert_eq!(stored, streamed);
}

//! Helpers for the tests that run steps on the Windows that runs them, and a
//! test HTTPS server of the agent API.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deployarr_core::sequence::NodeId;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value as Json, json};

/// A folder that no other test run uses at the same time. Dropping it
/// deletes it.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn create(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-{label}-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The path of `name` as PowerShell text in single quotes.
    pub fn quoted(&self, name: &str) -> String {
        let path = self.file(name);
        let path = path.to_str().expect("the temp folder is valid UTF-8");
        format!("'{}'", path.replace('\'', "''"))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

pub fn id(n: u32) -> NodeId {
    serde_json::from_value(json!(id_text(n))).expect("a valid node ID")
}

fn meta(n: u32) -> Json {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

pub fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "full_os", "action": action } })
}

pub fn set_variable(n: u32, name: &str, value: &str) -> Json {
    step(
        n,
        json!({ "set_variable": { "name": name, "value": value } }),
    )
}

pub fn command(n: u32, command: &str) -> Json {
    step(
        n,
        json!({ "run_command": { "command": command, "working_dir": null } }),
    )
}

pub fn powershell(n: u32, script: &str, args: &[&str]) -> Json {
    step(
        n,
        json!({ "run_powershell": { "script": script, "args": args } }),
    )
}

/// A `Restart` step into `into`, `installed_os` or `win_pe`.
pub fn restart(n: u32, into: &str) -> Json {
    step(n, json!({ "restart": { "into": into } }))
}

/// A task sequence document with these steps under its root.
pub fn sequence(children: Vec<Json>) -> String {
    json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": children },
    })
    .to_string()
}

/// A request as [`TestServer`] read it.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// The `Authorization` header's value.
    pub authorization: Option<String>,
    /// The `Content-Type` header's value.
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    /// When the server read the request.
    pub at: Instant,
    /// The status that the server answered.
    pub status: u16,
}

/// What gives [`TestServer`]'s status for a request's path and body.
type Answer = Box<dyn Fn(&str, &[u8]) -> u16 + Send>;

/// A test HTTPS server of the agent API on loopback. It answers every
/// request with 204, or the status that [`TestServer::set_answer`] gives, and
/// no body, records it, and closes the connection.
///
/// While it is down, it closes each connection as soon as it accepts it,
/// before the TLS handshake, so every call fails and it records nothing.
/// Its threads run until the test process ends.
pub struct TestServer {
    /// `https://127.0.0.1:<port>`.
    pub url: String,
    /// The CA certificate that signed the server's certificate, in PEM form.
    pub ca_pem: String,
    shared: Arc<ServerShared>,
}

struct ServerShared {
    requests: Mutex<Vec<Request>>,
    answer: Mutex<Answer>,
    down: AtomicBool,
    /// How many connections the server closed while it was down.
    refused: AtomicU32,
}

impl TestServer {
    pub fn start() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
        params
            .distinguished_name
            .push(DnType::CommonName, "deployarr test CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca_key = KeyPair::generate().expect("a CA key");
        let ca_pem = params.self_signed(&ca_key).expect("a CA certificate").pem();
        let issuer = Issuer::new(params, ca_key);
        let key = KeyPair::generate().expect("a server key");
        let cert = CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .expect("server params")
            .signed_by(&key, &issuer)
            .expect("a server certificate");
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("the default TLS versions")
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(cert.der().to_vec())], key)
            .expect("a server config"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let url = format!(
            "https://{}",
            listener.local_addr().expect("the bound address")
        );
        let shared = Arc::new(ServerShared {
            requests: Mutex::new(Vec::new()),
            answer: Mutex::new(Box::new(|_, _| 204)),
            down: AtomicBool::new(false),
            refused: AtomicU32::new(0),
        });
        let accepting = Arc::clone(&shared);
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                if accepting.down.load(Ordering::SeqCst) {
                    accepting.refused.fetch_add(1, Ordering::SeqCst);
                    drop(socket);
                    continue;
                }
                let config = Arc::clone(&config);
                let shared = Arc::clone(&accepting);
                std::thread::spawn(move || {
                    let _ = serve(socket, config, &shared);
                });
            }
        });
        Self {
            url,
            ca_pem,
            shared,
        }
    }

    /// Takes the server down, or brings it back up.
    pub fn set_down(&self, down: bool) {
        self.shared.down.store(down, Ordering::SeqCst);
    }

    /// Sets what gives the status of each later answer, from the request's
    /// path and body.
    pub fn set_answer(&self, answer: impl Fn(&str, &[u8]) -> u16 + Send + 'static) {
        *self
            .shared
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Box::new(answer);
    }

    /// How many connections the server closed while it was down.
    pub fn refused(&self) -> u32 {
        self.shared.refused.load(Ordering::SeqCst)
    }

    /// The agent config file's text for this server.
    pub fn agent_config(&self) -> String {
        format!(
            "server_url = \"{}\"\nca_certificate = \"\"\"\n{}\"\"\"\n",
            self.url, self.ca_pem
        )
    }

    /// A client of this server, from an agent config file in `dir`.
    pub fn client(&self, dir: &TestDir) -> crate::server::ServerClient {
        let file = dir.file("test-server.toml");
        std::fs::write(&file, self.agent_config()).expect("write the agent config file");
        let config = crate::server::read_config(&file).expect("read the agent config file");
        crate::server::ServerClient::new(&config).expect("a client")
    }

    /// Every request so far, in the order the server read them.
    pub fn requests(&self) -> Vec<Request> {
        self.shared
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits up to 60 seconds until `done` holds for the requests so far.
    pub fn wait_for(&self, what: &str, done: impl Fn(&[Request]) -> bool) {
        let start = Instant::now();
        while !done(&self.requests()) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the server got no {what}: {:?}",
                self.requests()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Reads one request from `socket`, records it, and answers it.
fn serve(
    socket: TcpStream,
    config: Arc<rustls::ServerConfig>,
    shared: &ServerShared,
) -> io::Result<()> {
    let connection = rustls::ServerConnection::new(config).map_err(io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(connection, socket);
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let mut length = 0;
    let mut authorization = None;
    let mut content_type = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().to_owned();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().map_err(io::Error::other)?,
            "authorization" => authorization = Some(value),
            "content-type" => content_type = Some(value),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    let status = shared.answer.lock().unwrap_or_else(PoisonError::into_inner)(&path, &body);
    shared
        .requests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Request {
            method,
            path,
            authorization,
            content_type,
            body,
            at: Instant::now(),
            status,
        });
    stream.write_all(format!("HTTP/1.1 {status} Test\r\nConnection: close\r\n\r\n").as_bytes())?;
    stream.conn.send_close_notify();
    stream.flush()
}

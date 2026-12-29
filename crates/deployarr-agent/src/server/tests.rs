//! Tests of the HTTPS client and of [`ServerContent`] against a test HTTPS
//! server on loopback. CI runs them on its Windows job.

use std::error::Error;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{AgentConfig, Credential, ManifestEntry, Sha256};
use deployarr_core::deployment::DeploymentId;
use deployarr_engine::ContentSource;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::Digest;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use uuid::Uuid;

use super::{
    BODY_BUDGET_BASE, BODY_BUDGET_RATE, Blob, CONNECT_TIMEOUT, CONTENT_ATTEMPTS,
    CONTENT_FIRST_RETRY_DELAY, ContentError, ContentFailure, DownloadError, READ_TIMEOUT,
    RESPONSE_TIMEOUT, ReportBody, ReportMethod, Retry, ServerClient, ServerContent, Timeouts,
    read_config,
};
use crate::registration::{RegisterError, register};
use crate::testing::TestDir;

/// A CA that signs test server certificates.
struct TestCa {
    pem: String,
    issuer: Issuer<'static, KeyPair>,
}

impl TestCa {
    fn new(name: &str) -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
        params.distinguished_name.push(DnType::CommonName, name);
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate().expect("a CA key");
        let cert = params.self_signed(&key).expect("a CA certificate");
        Self {
            pem: cert.pem(),
            issuer: Issuer::new(params, key),
        }
    }

    /// A certificate for `127.0.0.1` that this CA signs, and its key. With
    /// `valid`, it is valid only from the start of the first year to the
    /// start of the second.
    fn server_cert(
        &self,
        valid: Option<(i32, i32)>,
    ) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let mut params = CertificateParams::new(vec!["127.0.0.1".to_owned()]).expect("params");
        if let Some((from, to)) = valid {
            params.not_before = rcgen::date_time_ymd(from, 1, 1);
            params.not_after = rcgen::date_time_ymd(to, 1, 1);
        }
        let key = KeyPair::generate().expect("a server key");
        let cert = params
            .signed_by(&key, &self.issuer)
            .expect("a server certificate");
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        (cert.der().clone(), key)
    }
}

/// A TLS server config with a certificate for `127.0.0.1` that `ca` signs.
fn tls_config(ca: &TestCa) -> Arc<rustls::ServerConfig> {
    tls_config_with(ca.server_cert(None))
}

fn tls_config_with(
    (cert, key): (CertificateDer<'static>, PrivateKeyDer<'static>),
) -> Arc<rustls::ServerConfig> {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("the default TLS versions")
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .expect("a server config");
    Arc::new(config)
}

/// Answers the request on `socket` over TLS with `answer`, the whole HTTP
/// response, and returns the request's head, or the error that ended the
/// connection, such as a refused handshake.
fn answer_one(
    socket: TcpStream,
    config: Arc<rustls::ServerConfig>,
    answer: &[u8],
) -> io::Result<String> {
    let connection = rustls::ServerConnection::new(config).map_err(io::Error::other)?;
    let mut stream = rustls::StreamOwned::new(connection, socket);
    let mut head = Vec::new();
    let mut buf = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = stream.read(&mut buf)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&buf[..read]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    // A socket that closes with unread bytes resets the connection, and the
    // client can then lose the answer, so read the request's body first.
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(Ok(0), |(_, value)| value.trim().parse())
        .map_err(io::Error::other)?;
    stream.read_exact(&mut vec![0; length])?;
    stream.write_all(answer)?;
    stream.conn.send_close_notify();
    stream.flush()?;
    Ok(head)
}

/// An HTTPS server on loopback that answers one connection with `answer`,
/// the whole HTTP response. Its thread returns the request's head, or the
/// error that ended the connection, such as a refused handshake.
fn serve_once(ca: &TestCa, answer: Vec<u8>) -> (SocketAddr, JoinHandle<io::Result<String>>) {
    serve_once_with(tls_config(ca), answer)
}

fn serve_once_with(
    config: Arc<rustls::ServerConfig>,
    answer: Vec<u8>,
) -> (SocketAddr, JoinHandle<io::Result<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    let thread = std::thread::spawn(move || {
        let (socket, _) = listener.accept()?;
        answer_one(socket, config, &answer)
    });
    (addr, thread)
}

/// A server on loopback that accepts every connection and never sends a
/// byte. It holds each connection open until `stop` is set, and its thread
/// returns how many connections it accepted.
fn serve_silence() -> (SocketAddr, Arc<AtomicBool>, JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    listener
        .set_nonblocking(true)
        .expect("a nonblocking listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        let mut held = Vec::new();
        while !stopped.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((socket, _)) => held.push(socket),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        }
        held.len()
    });
    (addr, stop, thread)
}

/// An HTTPS server on loopback that answers the first request with 302 and a
/// `Location` on itself, and every later one with 204. It runs until the flag
/// is set, and its thread returns the head of each request.
fn serve_redirect(ca: &TestCa) -> (SocketAddr, Arc<AtomicBool>, JoinHandle<Vec<String>>) {
    let config = tls_config(ca);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    listener
        .set_nonblocking(true)
        .expect("a nonblocking listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        let redirect = format!(
            "HTTP/1.1 302 Found\r\nLocation: https://{addr}/elsewhere\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let no_content = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
        let mut heads = Vec::new();
        while !stopped.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((socket, _)) => {
                    // On Windows the socket is nonblocking like the listener.
                    socket.set_nonblocking(false).expect("a blocking socket");
                    let answer = if heads.is_empty() {
                        redirect.as_str()
                    } else {
                        no_content
                    };
                    let head = answer_one(socket, Arc::clone(&config), answer.as_bytes());
                    heads.push(head.expect("a request"));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        }
        heads
    });
    (addr, stop, thread)
}

/// Short timeouts, so a test of a silent server ends in seconds. The body
/// budget is [`TEST_SECOND`] for any blob of a test.
const TEST_TIMEOUTS: Timeouts = Timeouts {
    connect: TEST_SECOND,
    response: TEST_SECOND,
    read: TEST_SECOND,
    body_base: TEST_SECOND,
    body_rate: u64::MAX,
};

const TEST_SECOND: Duration = Duration::from_secs(1);

/// Three attempts with short waits between them.
const TEST_RETRY: Retry = Retry {
    attempts: 3,
    first_delay: Duration::from_millis(100),
};

fn ok(body: &[u8]) -> Vec<u8> {
    let mut answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    answer.extend_from_slice(body);
    answer
}

/// The agent config file that holds `ca`'s certificate and the URL of
/// `addr`, written to `dir` and read back.
fn config_file(dir: &TestDir, ca: &TestCa, addr: SocketAddr) -> AgentConfig {
    let file = dir.file("agent.toml");
    let text = format!(
        "server_url = \"https://{addr}\"\nca_certificate = \"\"\"\n{}\"\"\"\n",
        ca.pem
    );
    std::fs::write(&file, text).expect("write the agent config file");
    read_config(&file).expect("read the agent config file")
}

/// A client from an agent config file that holds `ca`'s certificate and the
/// URL of `addr`.
fn client_from_file(dir: &TestDir, ca: &TestCa, addr: SocketAddr) -> ServerClient {
    ServerClient::new(&config_file(dir, ca, addr)).expect("a client")
}

/// A client like [`client_from_file`]'s with `timeouts`.
fn quick_client(dir: &TestDir, ca: &TestCa, addr: SocketAddr, timeouts: Timeouts) -> ServerClient {
    ServerClient::with_timeouts(&config_file(dir, ca, addr), timeouts).expect("a client")
}

fn credential() -> Credential {
    Credential::from_random_bytes([7; 32])
}

fn content_ref(text: &str) -> ContentRef {
    text.parse().expect("a ContentRef")
}

fn entry(content: &str, blob: &[u8]) -> ManifestEntry {
    ManifestEntry {
        content: content_ref(content),
        sha256: Sha256::from_bytes(sha2::Sha256::digest(blob).into()),
        size: blob.len() as u64,
    }
}

/// A deployment ID whose hyphenated lowercase text is
/// [`DEPLOYMENT_ID_TEXT`].
fn deployment_id() -> DeploymentId {
    DeploymentId(Uuid::from_u128(0x6a4c_2f7e_0b1d_4e3a_9c58_d0e1_f2a3_b649))
}

/// The text that the blob path holds for [`deployment_id`].
const DEPLOYMENT_ID_TEXT: &str = "6a4c2f7e-0b1d-4e3a-9c58-d0e1f2a3b649";

/// The `rustls` error somewhere in `error`'s chain.
fn tls_error<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a rustls::Error> {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(tls) = error.downcast_ref::<rustls::Error>() {
            return Some(tls);
        }
        next = match error.downcast_ref::<ureq::Error>() {
            Some(ureq::Error::Rustls(tls)) => return Some(tls),
            Some(ureq::Error::Io(io)) => io.get_ref().map(|inner| inner as _),
            _ => match error.downcast_ref::<io::Error>() {
                Some(io) => io.get_ref().map(|inner| inner as _),
                None => error.source(),
            },
        };
    }
    None
}

fn content_error(error: &io::Error) -> &ContentError {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ContentError>())
        .unwrap_or_else(|| panic!("not a ContentError: {error}"))
}

#[test]
fn a_server_with_a_certificate_from_the_files_ca_is_accepted() {
    let dir = TestDir::create("server-accepted");
    let ca = TestCa::new("deployarr test CA");
    let blob = b"Write-Output 'hello'\r\n";
    let (addr, server) = serve_once(&ca, ok(blob));
    let entry = entry("scripts/hello.ps1", blob);
    let sha256 = entry.sha256;
    let content = ServerContent::new(
        client_from_file(&dir, &ca, addr),
        deployment_id(),
        credential(),
        [entry],
    );

    let bytes = content.read(&content_ref("scripts/hello.ps1")).unwrap();

    assert_eq!(bytes, blob);
    let head = server.join().unwrap().unwrap();
    let request_line =
        format!("GET /api/v1/agent/deployments/{DEPLOYMENT_ID_TEXT}/blobs/{sha256} HTTP/1.1\r\n");
    assert!(head.starts_with(&request_line), "{head}");
    let authorization = format!("\r\nauthorization: bearer {}\r\n", "07".repeat(32));
    assert!(head.to_ascii_lowercase().contains(&authorization), "{head}");
}

#[test]
fn a_server_with_a_certificate_from_another_ca_is_refused() {
    let dir = TestDir::create("server-refused");
    let trusted = TestCa::new("deployarr test CA");
    let other = TestCa::new("another CA");
    let blob = b"data";
    let (addr, server) = serve_once(&other, ok(blob));
    let content = ServerContent::new(
        client_from_file(&dir, &trusted, addr),
        deployment_id(),
        credential(),
        [entry("data.bin", blob)],
    );

    let error = content.read(&content_ref("data.bin")).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::Other);
    let content_error = content_error(&error);
    assert!(
        matches!(content_error.failure, ContentFailure::Download(_)),
        "{error}"
    );
    let tls = tls_error(content_error).unwrap_or_else(|| panic!("not a TLS error: {error}"));
    assert!(matches!(tls, rustls::Error::InvalidCertificate(_)), "{tls}");
    assert!(error.to_string().contains("`data.bin`"), "{error}");
    // The server never got a request.
    assert!(server.join().unwrap().is_err());
}

/// The error text shows the PC's clock when the server's certificate is not
/// valid at that time, and not when the certificate is wrong in another way.
#[test]
fn a_certificate_outside_its_validity_period_shows_the_pcs_clock() {
    const CLOCK: &str = "The PC's clock shows 20";
    let dir = TestDir::create("server-clock");
    let ca = TestCa::new("deployarr test CA");
    let register_with = |cert| {
        let (addr, server) = serve_once_with(tls_config_with(cert), ok(b"{}"));
        let client = client_from_file(&dir, &ca, addr);
        let error = register(&client, &["00:15:5D:01:02:03".to_owned()]).unwrap_err();
        assert!(server.join().unwrap().is_err(), "the handshake succeeded");
        assert!(matches!(error, RegisterError::Send(_)), "{error}");
        error.to_string()
    };

    let early = register_with(ca.server_cert(Some((2200, 2201))));
    assert!(early.contains("not valid yet"), "{early}");
    assert!(early.contains(CLOCK), "{early}");

    let late = register_with(ca.server_cert(Some((2000, 2001))));
    assert!(late.contains("expired"), "{late}");
    assert!(late.contains(CLOCK), "{late}");

    let foreign = register_with(TestCa::new("another CA").server_cert(None));
    assert!(!foreign.contains(CLOCK), "{foreign}");
}

#[test]
fn a_blob_whose_sha256_differs_from_the_manifest_fails_the_read() {
    let dir = TestDir::create("server-hash");
    let ca = TestCa::new("deployarr test CA");
    let (addr, server) = serve_once(&ca, ok(b"evil"));
    let content = ServerContent::new(
        client_from_file(&dir, &ca, addr),
        deployment_id(),
        credential(),
        [entry("tools/setup.cmd", b"good")],
    );

    let error = content.read(&content_ref("tools/setup.cmd")).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        matches!(content_error(&error).failure, ContentFailure::Hash { .. }),
        "{error}"
    );
    assert!(error.to_string().contains("`tools/setup.cmd`"), "{error}");
    server.join().unwrap().unwrap();
}

#[test]
fn a_content_ref_that_the_manifest_lacks_fails_the_read_and_sends_nothing() {
    let dir = TestDir::create("server-missing");
    let ca = TestCa::new("deployarr test CA");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let content = ServerContent::new(
        client_from_file(&dir, &ca, addr),
        deployment_id(),
        credential(),
        [entry("present.txt", b"here")],
    );

    let error = content.read(&content_ref("absent.txt")).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        matches!(content_error(&error).failure, ContentFailure::NotInManifest),
        "{error}"
    );
    assert!(error.to_string().contains("`absent.txt`"), "{error}");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn an_error_never_holds_the_credential() {
    let dir = TestDir::create("server-secret");
    let ca = TestCa::new("deployarr test CA");
    let (addr, server) = serve_once(
        &ca,
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
    );
    let content = ServerContent::new(
        client_from_file(&dir, &ca, addr),
        deployment_id(),
        credential(),
        [entry("data.bin", b"data")],
    );

    let error = content.read(&content_ref("data.bin")).unwrap_err();

    assert!(
        matches!(content_error(&error).failure, ContentFailure::Status(401)),
        "{error}"
    );
    let text = format!("{error} {error:?}");
    assert!(!text.contains(&credential().expose()), "{text}");
    server.join().unwrap().unwrap();
}

#[test]
fn the_agent_timeouts_and_retry_are_the_values_of_the_agent_page() {
    assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(30));
    assert_eq!(RESPONSE_TIMEOUT, Duration::from_secs(60));
    assert_eq!(READ_TIMEOUT, Duration::from_secs(60));
    assert_eq!(BODY_BUDGET_BASE, Duration::from_secs(60));
    assert_eq!(BODY_BUDGET_RATE, 1024 * 1024);
    assert_eq!(CONTENT_ATTEMPTS, 4);
    assert_eq!(CONTENT_FIRST_RETRY_DELAY, Duration::from_secs(5));

    let client = Timeouts::AGENT;
    assert_eq!(client.body_budget(0), Duration::from_secs(60));
    assert_eq!(client.body_budget(1), Duration::from_secs(61));
    assert_eq!(client.body_budget(1024 * 1024), Duration::from_secs(61));
    assert_eq!(client.body_budget(1024 * 1024 + 1), Duration::from_secs(62));
    // A 4 GiB image may take 69 minutes and 16 seconds.
    assert_eq!(
        client.body_budget(4 << 30),
        Duration::from_secs(60 + 4 * 1024)
    );
    assert_eq!(
        client.body_budget(u64::MAX),
        Duration::from_secs(60 + (1 << 44))
    );

    let retry = Retry::CONTENT;
    assert_eq!(retry.delay(1), Duration::from_secs(5));
    assert_eq!(retry.delay(2), Duration::from_secs(10));
    assert_eq!(retry.delay(3), Duration::from_secs(20));
    // Four attempts of a 1 MiB blob, each with 30 + 60 + 61 seconds, and
    // 5 + 10 + 20 seconds of waits.
    assert_eq!(
        retry.worst_case(&client, 1024 * 1024),
        Duration::from_secs(4 * 151 + 35)
    );
}

#[test]
fn a_server_that_accepts_and_sends_nothing_fails_the_read_after_every_attempt() {
    let dir = TestDir::create("server-silent");
    let ca = TestCa::new("deployarr test CA");
    let (addr, stop, server) = serve_silence();
    let entry = entry("images/install.wim", b"image");
    let size = entry.size;
    let mut content = ServerContent::new(
        quick_client(&dir, &ca, addr, TEST_TIMEOUTS),
        deployment_id(),
        credential(),
        [entry],
    );
    content.retry = TEST_RETRY;

    let start = Instant::now();
    let error = content
        .read(&content_ref("images/install.wim"))
        .unwrap_err();
    let elapsed = start.elapsed();
    stop.store(true, Ordering::SeqCst);

    assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
    assert!(
        matches!(
            content_error(&error).failure,
            ContentFailure::Retries {
                attempts: 3,
                last: ureq::Error::Timeout(_),
            }
        ),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("`images/install.wim`"),
        "{error}"
    );
    assert!(error.to_string().contains("3 times"), "{error}");
    assert_eq!(server.join().unwrap(), 3);
    // Each attempt waits for the connect timeout, and the waits between
    // them add 100 and 200 ms.
    assert!(elapsed >= 3 * TEST_SECOND, "{elapsed:?}");
    assert!(
        elapsed <= TEST_RETRY.worst_case(&TEST_TIMEOUTS, size),
        "{elapsed:?}"
    );
}

/// A name lookup that gets no answer. Each call ends when the time that
/// `ureq` gives it runs out, as `ureq`'s own resolver does, and adds that time
/// to the list.
#[derive(Debug)]
struct SilentLookup(Arc<Mutex<Vec<Duration>>>);

impl Resolver for SilentLookup {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        // With no timeout, a real lookup would hang. This one fails with an
        // error that is not a timeout, so the test ends.
        if timeout.after.is_not_happening() {
            return Err(ureq::Error::HostNotFound);
        }
        self.0.lock().unwrap().push(*timeout.after);
        std::thread::sleep(*timeout.after);
        Err(ureq::Error::Timeout(timeout.reason))
    }
}

/// The lookup has no timeout of its own, so only the budget of the whole
/// attempt ends it.
#[test]
fn a_content_attempt_past_its_call_budget_times_out_and_is_retried() {
    let dir = TestDir::create("server-silent-lookup");
    let ca = TestCa::new("deployarr test CA");
    let quarter = TEST_SECOND / 4;
    let timeouts = Timeouts {
        connect: quarter,
        response: quarter,
        read: quarter,
        body_base: quarter,
        body_rate: 1,
    };
    // The one byte of the blob adds a second to the body budget.
    let entry = entry("data.bin", b"1");
    let budget = timeouts.report_budget(entry.size);
    assert_eq!(budget, 7 * quarter);
    let waits = Arc::new(Mutex::new(Vec::new()));
    // No lookup gives an address, so nothing connects to this one.
    let addr = SocketAddr::from(([127, 0, 0, 1], 9));
    let mut client = quick_client(&dir, &ca, addr, timeouts);
    client.agent = ureq::Agent::with_parts(
        client.agent.config().clone(),
        DefaultConnector::default(),
        SilentLookup(Arc::clone(&waits)),
    );
    let mut content = ServerContent::new(client, deployment_id(), credential(), [entry]);
    content.retry = Retry {
        attempts: 2,
        ..TEST_RETRY
    };

    let error = content.read(&content_ref("data.bin")).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
    assert!(
        matches!(
            content_error(&error).failure,
            ContentFailure::Retries {
                attempts: 2,
                last: ureq::Error::Timeout(ureq::Timeout::PerCall),
            }
        ),
        "{error:?}"
    );
    let waits = waits.lock().unwrap();
    assert_eq!(waits.len(), 2, "{waits:?}");
    assert!(waits.iter().all(|wait| *wait <= budget), "{waits:?}");
}

#[test]
fn a_body_that_stops_after_the_head_fails_within_the_body_budget() {
    let dir = TestDir::create("server-stalled-body");
    let ca = TestCa::new("deployarr test CA");
    let config = tls_config(&ca);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    // The head promises five bytes, and the body never comes. The server
    // holds the connection open, so only the body budget ends the wait.
    let server = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let connection = rustls::ServerConnection::new(config).unwrap();
        let mut stream = rustls::StreamOwned::new(connection, socket);
        let mut head = Vec::new();
        let mut buf = [0; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(stream.read(&mut buf).unwrap(), 1);
            head.extend_from_slice(&buf);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n")
            .unwrap();
        stream.flush().unwrap();
        while !stopped.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    // A read timeout longer than the test, so the body budget is what fails.
    let timeouts = Timeouts {
        read: Duration::from_secs(120),
        ..TEST_TIMEOUTS
    };
    let mut content = ServerContent::new(
        quick_client(&dir, &ca, addr, timeouts),
        deployment_id(),
        credential(),
        [entry("data.bin", b"12345")],
    );
    content.retry = Retry {
        attempts: 1,
        ..TEST_RETRY
    };

    let start = Instant::now();
    let error = content.read(&content_ref("data.bin")).unwrap_err();
    let elapsed = start.elapsed();
    stop.store(true, Ordering::SeqCst);

    assert!(
        matches!(
            content_error(&error).failure,
            ContentFailure::Retries {
                attempts: 1,
                last: ureq::Error::Timeout(ureq::Timeout::RecvBody),
            }
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("`data.bin`"), "{error}");
    assert!(elapsed < Duration::from_secs(60), "{elapsed:?}");
    server.join().unwrap();
}

/// The server sends the registration's answer one byte at a time, each well
/// inside the read timeout, so only the call's budget ends the wait.
#[test]
fn a_registration_whose_answer_trickles_in_fails_within_the_call_budget() {
    let dir = TestDir::create("server-slow-registration");
    let ca = TestCa::new("deployarr test CA");
    let config = tls_config(&ca);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || -> io::Result<()> {
        // 40 seconds of body, ten times the budget. A write fails once the
        // agent gives up and closes the connection.
        let (socket, _) = listener.accept()?;
        let connection = rustls::ServerConnection::new(config).map_err(io::Error::other)?;
        let mut stream = rustls::StreamOwned::new(connection, socket);
        let mut head = Vec::new();
        let mut buf = [0; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut buf)?;
            head.extend_from_slice(&buf);
        }
        stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 400\r\n\r\n")?;
        for _ in 0..400 {
            stream.write_all(b" ")?;
            stream.flush()?;
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    });
    let client = quick_client(&dir, &ca, addr, TEST_TIMEOUTS);
    // Any body that is not empty has this budget with `TEST_TIMEOUTS`.
    let budget = TEST_TIMEOUTS.report_budget(1);
    assert_eq!(budget, 4 * TEST_SECOND);

    let start = Instant::now();
    let error = register(&client, &["00:15:5D:01:02:03".to_owned()]).unwrap_err();
    let elapsed = start.elapsed();

    assert!(
        matches!(
            error,
            RegisterError::Send(ureq::Error::Timeout(ureq::Timeout::PerCall))
        ),
        "{error:?} after {elapsed:?}"
    );
    // The margin is for a slow test PC. The whole body takes ten budgets.
    assert!(elapsed < 2 * budget, "{elapsed:?}");
    assert!(
        server.join().unwrap().is_err(),
        "the agent read the whole answer"
    );
}

#[test]
fn a_read_whose_first_attempt_stalls_succeeds_on_a_later_one() {
    let dir = TestDir::create("server-retry");
    let ca = TestCa::new("deployarr test CA");
    let config = tls_config(&ca);
    let blob = b"Write-Output 'again'\r\n";
    let answer = ok(blob);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    // The first connection gets no byte. The server holds it while it
    // answers the second one, so the first attempt can only time out.
    let server = std::thread::spawn(move || {
        let (first, _) = listener.accept()?;
        let (second, _) = listener.accept()?;
        let head = answer_one(second, config, &answer);
        drop(first);
        head
    });
    let mut content = ServerContent::new(
        quick_client(&dir, &ca, addr, TEST_TIMEOUTS),
        deployment_id(),
        credential(),
        [entry("scripts/again.ps1", blob)],
    );
    content.retry = TEST_RETRY;

    let bytes = content.read(&content_ref("scripts/again.ps1")).unwrap();

    assert_eq!(bytes, blob);
    let head = server.join().unwrap().unwrap();
    assert!(head.starts_with("GET /api/v1/agent/deployments/"), "{head}");
}

#[test]
fn a_redirected_report_returns_the_redirects_status_after_one_request() {
    let dir = TestDir::create("server-redirected-report");
    let ca = TestCa::new("deployarr test CA");
    let (addr, stop, server) = serve_redirect(&ca);

    let status = client_from_file(&dir, &ca, addr)
        .report(
            ReportMethod::Post,
            "/report",
            &credential(),
            ReportBody::Json(b"{}"),
        )
        .unwrap();
    stop.store(true, Ordering::SeqCst);

    let heads = server.join().unwrap();
    assert_eq!((status, heads.len()), (302, 1), "{heads:?}");
}

#[test]
fn a_redirected_registration_fails_with_the_status_after_one_request() {
    let dir = TestDir::create("server-redirected-registration");
    let ca = TestCa::new("deployarr test CA");
    let (addr, stop, server) = serve_redirect(&ca);
    let client = client_from_file(&dir, &ca, addr);

    let error = register(&client, &["00:15:5D:01:02:03".to_owned()]).unwrap_err();
    stop.store(true, Ordering::SeqCst);

    assert!(matches!(error, RegisterError::Status(302)), "{error:?}");
    let heads = server.join().unwrap();
    assert_eq!(heads.len(), 1, "{heads:?}");
}

#[test]
fn a_redirected_content_read_fails_with_the_status_and_no_retry() {
    let dir = TestDir::create("server-redirected-read");
    let ca = TestCa::new("deployarr test CA");
    let (addr, stop, server) = serve_redirect(&ca);
    let mut content = ServerContent::new(
        client_from_file(&dir, &ca, addr),
        deployment_id(),
        credential(),
        [entry("data.bin", b"data")],
    );
    content.retry = TEST_RETRY;

    let error = content.read(&content_ref("data.bin")).unwrap_err();
    stop.store(true, Ordering::SeqCst);

    assert!(
        matches!(content_error(&error).failure, ContentFailure::Status(302)),
        "{error:?}"
    );
    let heads = server.join().unwrap();
    assert_eq!(heads.len(), 1, "{heads:?}");
}

/// An HTTPS server on loopback that gives each answer to one connection, in
/// order, and closes the connection after it. Its thread returns the head of
/// each request.
fn serve_each(ca: &TestCa, answers: Vec<Vec<u8>>) -> (SocketAddr, JoinHandle<Vec<String>>) {
    let config = tls_config(ca);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    let thread = std::thread::spawn(move || {
        answers
            .iter()
            .map(|answer| {
                let (socket, _) = listener.accept().expect("a connection");
                answer_one(socket, Arc::clone(&config), answer).expect("a request")
            })
            .collect()
    });
    (addr, thread)
}

/// The answer to a `Range` request for `blob` from byte `offset` on.
fn rest(blob: &[u8], offset: usize) -> Vec<u8> {
    let rest = &blob[offset..];
    let mut answer = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {offset}-{}/{}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        blob.len() - 1,
        blob.len(),
        rest.len()
    )
    .into_bytes();
    answer.extend_from_slice(rest);
    answer
}

/// `answer` without its last `missing` bytes. The connection closes in their
/// place.
fn cut(mut answer: Vec<u8>, missing: usize) -> Vec<u8> {
    answer.truncate(answer.len() - missing);
    answer
}

/// The `Range` header of each request.
fn ranges(heads: &[String]) -> Vec<Option<&str>> {
    heads
        .iter()
        .map(|head| {
            head.lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                .map(|(_, value)| value.trim())
        })
        .collect()
}

/// 300,000 bytes, so the blob arrives in more than one read.
fn large_blob() -> Vec<u8> {
    (0..300_000_u32).map(|n| (n % 251) as u8).collect()
}

/// A download of `blob` into `blob.bin` in a new folder.
struct TestDownload {
    dir: TestDir,
    ca: TestCa,
    blob: Vec<u8>,
    /// What the callback got.
    progress: Vec<(u64, u64)>,
}

impl TestDownload {
    fn new(label: &str, blob: Vec<u8>) -> Self {
        Self {
            dir: TestDir::create(label),
            ca: TestCa::new("deployarr test CA"),
            blob,
            progress: Vec::new(),
        }
    }

    fn file(&self) -> std::path::PathBuf {
        self.dir.file("blob.bin")
    }

    /// Downloads from the server at `addr`.
    fn run(&mut self, addr: SocketAddr) -> Result<(), DownloadError> {
        let entry = entry("blob.bin", &self.blob);
        let credential = credential();
        let progress = &mut self.progress;
        client_from_file(&self.dir, &self.ca, addr).download_with_retry(
            &Blob {
                deployment_id: deployment_id(),
                credential: &credential,
                sha256: entry.sha256,
                size: entry.size,
            },
            &self.dir.file("blob.bin"),
            &mut |received, size| progress.push((received, size)),
            TEST_RETRY,
        )
    }

    /// Downloads from a server that gives `answers`, which must use up every
    /// one of them, and returns the request heads too.
    fn run_with(&mut self, answers: Vec<Vec<u8>>) -> (Result<(), DownloadError>, Vec<String>) {
        let (addr, server) = serve_each(&self.ca, answers);
        let result = self.run(addr);
        (result, server.join().unwrap())
    }

    fn assert_whole(&self) {
        // Not `assert_eq!`, which would print both blobs.
        assert!(std::fs::read(self.file()).unwrap() == self.blob);
        let size = self.blob.len() as u64;
        assert_eq!(self.progress.last(), Some(&(size, size)));
    }
}

#[test]
fn a_download_cut_in_the_middle_asks_for_the_rest() {
    let blob = large_blob();
    let mut download = TestDownload::new("download-cut", blob.clone());

    let start = Instant::now();
    let (result, heads) = download.run_with(vec![
        cut(ok(&blob), 100_000),
        cut(rest(&blob, 200_000), 1),
        rest(&blob, 299_999),
    ]);

    result.unwrap();
    // The waits of `TEST_RETRY` before the second and the third request.
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert_eq!(
        ranges(&heads),
        [None, Some("bytes=200000-"), Some("bytes=299999-")]
    );
    download.assert_whole();
    // The callback hears of the parts as they arrive.
    let progress = &download.progress;
    assert!(progress.len() > 3, "{progress:?}");
    assert!(
        progress.iter().all(|(_, size)| *size == 300_000),
        "{progress:?}"
    );
    assert!(
        progress.is_sorted_by(|earlier, later| earlier.0 < later.0),
        "{progress:?}"
    );
}

#[test]
fn a_whole_answer_to_a_range_request_starts_the_download_over() {
    let blob = large_blob();
    let mut download = TestDownload::new("download-over", blob.clone());

    let (result, heads) = download.run_with(vec![cut(ok(&blob), 100_000), ok(&blob)]);

    result.unwrap();
    assert_eq!(ranges(&heads), [None, Some("bytes=200000-")]);
    download.assert_whole();
}

#[test]
fn a_download_that_loses_every_connection_fails_and_a_later_one_resumes_it() {
    let blob = large_blob();
    let mut download = TestDownload::new("download-lost", blob.clone());

    let (result, heads) = download.run_with(vec![
        cut(ok(&blob), 200_000),
        cut(rest(&blob, 100_000), 200_000),
        cut(rest(&blob, 100_000), 50_000),
    ]);

    assert!(
        matches!(result, Err(DownloadError::Retries { attempts: 3, .. })),
        "{result:?}"
    );
    assert_eq!(heads.len(), 3);

    let (result, heads) = download.run_with(vec![rest(&blob, 250_000)]);

    result.unwrap();
    assert_eq!(ranges(&heads), [Some("bytes=250000-")]);
    download.assert_whole();
}

#[test]
fn a_blob_with_the_wrong_hash_or_size_fails_and_leaves_no_file() {
    let blob = large_blob();
    let mut wrong = blob.clone();
    wrong[7] ^= 1;
    let mut long = blob.clone();
    long.push(0);
    let mut download = TestDownload::new("download-wrong", blob.clone());

    let (result, _) = download.run_with(vec![ok(&wrong)]);
    assert!(
        matches!(result, Err(DownloadError::Hash { .. })),
        "{result:?}"
    );
    assert!(!download.file().exists());

    let (result, _) = download.run_with(vec![ok(&long)]);
    assert!(
        matches!(result, Err(DownloadError::Size { received, .. }) if received > 300_000),
        "{result:?}"
    );
    assert!(!download.file().exists());

    let (result, _) = download.run_with(vec![ok(&blob[..1000])]);
    assert!(
        matches!(result, Err(DownloadError::Size { received: 1000, .. })),
        "{result:?}"
    );
    assert!(!download.file().exists());

    // The rest that a resumed download gets is checked the same way.
    let (result, _) = download.run_with(vec![cut(ok(&blob), 100_000), rest(&long, 200_000)]);
    assert!(
        matches!(result, Err(DownloadError::Size { .. })),
        "{result:?}"
    );
    assert!(!download.file().exists());
}

#[test]
fn a_file_that_is_already_whole_is_not_downloaded_again() {
    let blob = large_blob();
    let mut download = TestDownload::new("download-again", blob.clone());
    download.run_with(vec![ok(&blob)]).0.unwrap();
    download.progress.clear();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();

    download.run(listener.local_addr().unwrap()).unwrap();

    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(download.progress, [(300_000, 300_000)]);
    download.assert_whole();
}

#[test]
fn a_file_with_wrong_bytes_from_an_earlier_run_is_replaced() {
    let blob = large_blob();
    let mut download = TestDownload::new("download-stale", blob.clone());

    // A part whose bytes are wrong is resumed, fails the hash, and is
    // replaced.
    std::fs::write(download.file(), vec![0; 1000]).unwrap();
    let (result, heads) = download.run_with(vec![rest(&blob, 1000), ok(&blob)]);
    result.unwrap();
    assert_eq!(ranges(&heads), [Some("bytes=1000-"), None]);
    download.assert_whole();

    // A file of the right size, and one that is too long, are replaced at
    // once.
    for size in [300_000, 300_001] {
        std::fs::write(download.file(), vec![0; size]).unwrap();
        let (result, heads) = download.run_with(vec![ok(&blob)]);
        result.unwrap();
        assert_eq!(ranges(&heads), [None]);
        download.assert_whole();
    }
}

#[test]
fn a_refused_download_fails_with_the_status_and_never_shows_the_credential() {
    let mut download = TestDownload::new("download-refused", large_blob());

    let (result, _) = download.run_with(vec![
        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
    ]);

    let error = result.unwrap_err();
    assert!(matches!(error, DownloadError::Status(401)), "{error:?}");
    let text = format!("{error} {error:?}");
    assert!(!text.contains(&credential().expose()), "{text}");
}

//! Tests of the HTTPS client and of [`ServerContent`] against a test HTTPS
//! server on loopback. CI runs them on its Windows job.

use std::error::Error;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread::JoinHandle;

use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{Credential, ManifestEntry, Sha256};
use deployarr_engine::ContentSource;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::Digest;
use uuid::Uuid;

use super::{ContentError, ContentFailure, ServerClient, ServerContent, read_config};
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

    /// A certificate for `127.0.0.1` that this CA signs, and its key.
    fn server_cert(&self) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let params = CertificateParams::new(vec!["127.0.0.1".to_owned()]).expect("params");
        let key = KeyPair::generate().expect("a server key");
        let cert = params
            .signed_by(&key, &self.issuer)
            .expect("a server certificate");
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        (cert.der().clone(), key)
    }
}

/// An HTTPS server on loopback that answers one connection with `answer`,
/// the whole HTTP response. Its thread returns the request's head, or the
/// error that ended the connection, such as a refused handshake.
fn serve_once(ca: &TestCa, answer: Vec<u8>) -> (SocketAddr, JoinHandle<io::Result<String>>) {
    let (cert, key) = ca.server_cert();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("the default TLS versions")
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .expect("a server config");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    let thread = std::thread::spawn(move || {
        let (socket, _) = listener.accept()?;
        let connection =
            rustls::ServerConnection::new(Arc::new(config)).map_err(io::Error::other)?;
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
        stream.write_all(&answer)?;
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(String::from_utf8_lossy(&head).into_owned())
    });
    (addr, thread)
}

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

/// A client from an agent config file that holds `ca`'s certificate and the
/// URL of `addr`.
fn client_from_file(dir: &TestDir, ca: &TestCa, addr: SocketAddr) -> ServerClient {
    let file = dir.file("agent.toml");
    let text = format!(
        "server_url = \"https://{addr}\"\nca_certificate = \"\"\"\n{}\"\"\"\n",
        ca.pem
    );
    std::fs::write(&file, text).expect("write the agent config file");
    let config = read_config(&file).expect("read the agent config file");
    ServerClient::new(&config).expect("a client")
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

fn deployment_id() -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001)
}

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
    let request_line = format!(
        "GET /api/v1/agent/deployments/{}/blobs/{sha256} HTTP/1.1\r\n",
        deployment_id()
    );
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

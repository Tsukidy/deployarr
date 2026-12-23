//! A test HTTPS server of the agent API on loopback, for the tests that
//! install the agent from an agent config file. It answers each request with
//! the route that the test gives, records each request, and closes each
//! connection after its answer.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// A request as the test server read it.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// The `Authorization` header's value.
    pub authorization: Option<String>,
    /// The `Content-Type` header's value.
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// The status, content type, and body of an answer.
pub type Answer = (u16, &'static str, Vec<u8>);

type Route = dyn Fn(&Request) -> Answer + Send + Sync;

pub struct TestServer {
    /// `https://127.0.0.1:<port>`.
    pub url: String,
    /// The CA certificate that signed the server's certificate, in PEM form.
    pub ca_pem: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl TestServer {
    /// Starts the server on a free loopback port. Its thread runs until the
    /// test process ends.
    pub fn start(route: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Self {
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
        let requests = Arc::new(Mutex::new(Vec::new()));
        let route: Arc<Route> = Arc::new(route);
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let config = Arc::clone(&config);
                let route = Arc::clone(&route);
                let seen = Arc::clone(&seen);
                std::thread::spawn(move || {
                    if let Err(error) = serve(socket, config, &*route, &seen) {
                        println!("the test server's connection failed: {error}");
                    }
                });
            }
        });
        Self {
            url,
            ca_pem,
            requests,
        }
    }

    /// The agent config file's text for this server.
    pub fn agent_config(&self) -> String {
        format!(
            "server_url = \"{}\"\nca_certificate = \"\"\"\n{}\"\"\"\n",
            self.url, self.ca_pem
        )
    }

    /// Every request so far, in the order the server read them.
    pub fn requests(&self) -> Vec<Request> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Reads one request from `socket`, records it, and writes the route's
/// answer.
fn serve(
    socket: TcpStream,
    config: Arc<rustls::ServerConfig>,
    route: &Route,
    seen: &Mutex<Vec<Request>>,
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
    let request = Request {
        method,
        path,
        authorization,
        content_type,
        body,
    };
    let (status, kind, answer) = route(&request);
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(request);
    let mut bytes = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        answer.len()
    )
    .into_bytes();
    bytes.extend_from_slice(&answer);
    stream.write_all(&bytes)?;
    stream.conn.send_close_notify();
    stream.flush()
}

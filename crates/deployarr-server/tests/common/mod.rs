//! Helpers for the tests that run the `deployarr-server` binary.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

/// How long one read or write on a connection waits for the server, so a
/// server that stops answering fails the test instead of hanging it. An open
/// event stream sends a comment every 15 seconds, so it does not time out.
const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// A new empty folder for one test. Dropping it deletes it.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn create(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-server-{label}-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    /// Writes `server.toml` with the data folder `data` beside it and one
    /// listener on `listen`, and returns its path.
    pub fn write_config(&self, listen: &str) -> PathBuf {
        let path = self.0.join("server.toml");
        std::fs::write(
            &path,
            format!("data_dir = \"data\"\nlisten = [\"{listen}\"]\ncertificate_names = []\n"),
        )
        .expect("write the config");
        path
    }

    /// The CA certificate that the server stored in the data folder.
    pub fn ca_cert(&self) -> CertificateDer<'static> {
        CertificateDer::from_pem_file(self.0.join("data/pki/ca/cert.pem")).expect("the CA's PEM")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A TLS connection to the server.
pub type Tls = StreamOwned<ClientConnection, TcpStream>;

/// Connects to `addr` over TLS as `localhost`, trusting `ca` and nothing
/// else. A read or a write fails after [`IO_TIMEOUT`].
pub fn connect(addr: SocketAddr, ca: CertificateDer<'static>) -> io::Result<Tls> {
    let mut roots = RootCertStore::empty();
    roots.add(ca).map_err(io::Error::other)?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from("localhost").expect("a DNS name");
    let connection = ClientConnection::new(Arc::new(client), name).map_err(io::Error::other)?;
    let socket = TcpStream::connect(addr)?;
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(StreamOwned::new(connection, socket))
}

/// Reads `/health` over HTTPS from `addr` as `localhost`, trusting `ca` and
/// nothing else, and returns the whole response.
pub fn get_health(addr: SocketAddr, ca: CertificateDer<'static>) -> io::Result<String> {
    let mut tls = connect(addr, ca)?;
    tls.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut response = Vec::new();
    // The server may close the connection without a TLS close_notify after
    // the response, which reads as an unexpected end.
    match tls.read_to_end(&mut response) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && !response.is_empty() => {}
        Err(error) => return Err(error),
    }
    String::from_utf8(response).map_err(io::Error::other)
}

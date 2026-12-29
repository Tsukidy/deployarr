//! The agent's HTTPS client for the server's agent API, and
//! [`ServerContent`], the content source of M2: the server's download behind
//! the same [`ContentSource`] trait that [`crate::content::ContentFolder`]
//! fills in M1.
//!
//! `docs/architecture/agent.md#agent` holds the rules. The client uses
//! `rustls` with the `aws-lc-rs` provider, as the server does, and trusts
//! only the CA certificate of the [`AgentConfig`] file. Every request has the
//! timeouts of [`Timeouts::AGENT`], and a content read retries a download
//! that timed out or lost its connection, as [`Retry::CONTENT`] says.
//!
//! [`ServerClient::download`] writes a blob that is too large for memory,
//! such as an OS image, to a file, and resumes by the same retry rule.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{AgentConfig, CaCertificate, Credential, ManifestEntry, Sha256};
use deployarr_core::deployment::DeploymentId;
use deployarr_engine::ContentSource;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use sha2::Digest;
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};

/// The path of the agent API under the server URL.
pub const AGENT_API: &str = "/api/v1/agent";

/// The longest wait to connect to the server, from the TCP connection
/// through the TLS handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest wait for the whole head of the server's answer, from the end
/// of the request.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest wait for any one read from the connection, so a server that
/// stops sending in the middle of a body fails within this time.
pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// The part of a download's body budget that does not depend on the blob's
/// size.
pub const BODY_BUDGET_BASE: Duration = Duration::from_secs(60);

/// The slowest download rate, in bytes per second, that a download's body
/// budget allows for the blob's size from the manifest.
pub const BODY_BUDGET_RATE: u64 = 1024 * 1024;

/// How many times a content read downloads a blob, the first try included,
/// before it gives up on a server that times out or drops the connection.
pub const CONTENT_ATTEMPTS: u32 = 4;

/// The wait before the first retry of a content read. Each later wait is
/// twice the one before it.
pub const CONTENT_FIRST_RETRY_DELAY: Duration = Duration::from_secs(5);

/// The timeouts of the agent's HTTPS client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// The longest wait to connect, through the TLS handshake.
    pub connect: Duration,
    /// The longest wait for the head of an answer.
    pub response: Duration,
    /// The longest wait for any one read from the connection.
    pub read: Duration,
    /// The part of a download's body budget that does not depend on size.
    pub body_base: Duration,
    /// The slowest rate, in bytes per second, that a body budget allows.
    pub body_rate: u64,
}

impl Timeouts {
    /// The agent's timeouts, from the constants above.
    pub const AGENT: Self = Self {
        connect: CONNECT_TIMEOUT,
        response: RESPONSE_TIMEOUT,
        read: READ_TIMEOUT,
        body_base: BODY_BUDGET_BASE,
        body_rate: BODY_BUDGET_RATE,
    };

    /// The longest time to receive a body of `size` bytes, from the end of
    /// the answer's head: the base plus `size` at the slowest rate, rounded
    /// up to a whole second.
    pub fn body_budget(&self, size: u64) -> Duration {
        let rate = self.body_rate.max(1);
        self.body_base
            .saturating_add(Duration::from_secs(size.div_ceil(rate)))
    }

    /// The longest time that one call can take, from the lookup of the
    /// server's name to the end of the answer: the connect timeout, the head
    /// timeout, and the body budget of `size`. `size` is the length of the
    /// request's body for a report call or the registration, and the blob's
    /// size for one attempt of a content download. A call with a small body
    /// gets 2 minutes and 31 seconds.
    pub fn report_budget(&self, size: u64) -> Duration {
        self.connect
            .saturating_add(self.response)
            .saturating_add(self.body_budget(size))
    }
}

/// The method of a report call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportMethod {
    Post,
    Put,
}

/// The body of a report call.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ReportBody<'a> {
    Empty,
    /// JSON, sent with `Content-Type: application/json`.
    Json(&'a [u8]),
    /// Bytes, sent with `Content-Type: application/octet-stream`.
    Bytes(&'a [u8]),
}

/// How a content read retries a download that timed out or lost its
/// connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// How many times to download, the first try included.
    pub attempts: u32,
    /// The wait before the first retry. Each later wait doubles it.
    pub first_delay: Duration,
}

impl Retry {
    /// The retry of a content read, from the constants above.
    pub const CONTENT: Self = Self {
        attempts: CONTENT_ATTEMPTS,
        first_delay: CONTENT_FIRST_RETRY_DELAY,
    };

    /// The wait before retry `retry`, where the first retry is 1.
    pub fn delay(&self, retry: u32) -> Duration {
        let factor = 2_u32.saturating_pow(retry.saturating_sub(1));
        self.first_delay.saturating_mul(factor)
    }

    /// The longest time that a read of a blob of `size` bytes can take
    /// before it fails: every attempt with its whole
    /// [`Timeouts::report_budget`], and every wait between them.
    pub fn worst_case(&self, timeouts: &Timeouts, size: u64) -> Duration {
        let attempt = timeouts.report_budget(size);
        (1..self.attempts).fold(attempt.saturating_mul(self.attempts), |total, retry| {
            total.saturating_add(self.delay(retry))
        })
    }
}

/// Reads the agent config file at `path`.
///
/// # Errors
///
/// [`ConfigError`] when the file cannot be read, or when it breaks a rule of
/// [`AgentConfig`].
pub fn read_config(path: &Path) -> Result<AgentConfig, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(ConfigError::Read)?;
    toml::from_str(&text).map_err(|error| ConfigError::Parse(Box::new(error)))
}

/// An agent config file that cannot be read or does not parse.
#[derive(Debug)]
pub enum ConfigError {
    Read(io::Error),
    Parse(Box<toml::de::Error>),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the agent config file: {error}"),
            Self::Parse(error) => write!(f, "the agent config file does not parse: {error}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            Self::Parse(error) => Some(error),
        }
    }
}

/// The HTTPS client of the agent API. It trusts the CA certificate of the
/// agent config file and no other root, so a server whose certificate
/// another CA signed is refused. Each request has the timeouts of
/// [`Timeouts::AGENT`]. The client follows no redirect, so each request is
/// one exchange, and a 3xx answer comes back as its status.
#[derive(Debug, Clone)]
pub struct ServerClient {
    agent: ureq::Agent,
    server_url: String,
    timeouts: Timeouts,
}

impl ServerClient {
    /// A client for the server that `config` names, which trusts only the
    /// config's CA certificate.
    ///
    /// The client uses no proxy, so it reaches the server directly. It has
    /// the timeouts of [`Timeouts::AGENT`].
    ///
    /// # Errors
    ///
    /// [`CaError`] when the CA certificate is not an X.509 certificate that
    /// `rustls` can use as a root.
    pub fn new(config: &AgentConfig) -> Result<Self, CaError> {
        Self::with_timeouts(config, Timeouts::AGENT)
    }

    /// The client of [`Self::new`] with `timeouts`, so a test can wait less.
    pub(crate) fn with_timeouts(config: &AgentConfig, timeouts: Timeouts) -> Result<Self, CaError> {
        let ca = ca_der(&config.ca_certificate)?;
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::Specific(Arc::new(vec![
                Certificate::from_der(&ca).to_owned(),
            ])))
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .tls_config(tls)
                .proxy(None)
                .http_status_as_error(false)
                // Each redirect would start the timeouts again, and `ureq`
                // turns a redirected `POST` or `PUT` into a `GET`.
                .max_redirects(0)
                .timeout_connect(Some(timeouts.connect))
                .timeout_recv_response(Some(timeouts.response))
                .timeout_per_read(Some(timeouts.read))
                .build(),
        );
        Ok(Self {
            agent,
            server_url: config.server_url.as_str().to_owned(),
            timeouts,
        })
    }

    /// Sends `GET` for the blob of `size` bytes at `path` under the agent
    /// API, with `credential` in the `Authorization` header. An `offset`
    /// above 0 asks for the blob from that byte on, with a `Range` header.
    ///
    /// The answer's body must arrive within [`Timeouts::body_budget`] of its
    /// head. The whole call, from the lookup of the server's name to the end
    /// of the answer's body, which the caller reads, must end within
    /// [`Timeouts::report_budget`].
    fn get(
        &self,
        path: &str,
        credential: &Credential,
        size: u64,
        offset: u64,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let mut request = self
            .agent
            .get(format!("{}{AGENT_API}{path}", self.server_url))
            .config()
            .timeout_per_call(Some(self.timeouts.report_budget(size)))
            .timeout_recv_body(Some(self.timeouts.body_budget(size)))
            .build()
            .header("Authorization", format!("Bearer {}", credential.expose()));
        if offset > 0 {
            request = request.header("Range", format!("bytes={offset}-"));
        }
        request.call()
    }

    /// Downloads `blob` to the file at `path`, and returns once the file
    /// holds the whole blob with the right SHA-256. It writes and hashes the
    /// blob as it arrives, so it never holds the whole blob in memory.
    ///
    /// A file at `path` that already has the right size and SHA-256 is kept,
    /// and nothing is sent. A shorter file is taken as the start of the blob,
    /// which an earlier run left, and only the rest is downloaded. When the
    /// whole then has the wrong SHA-256, the download starts over once. Any
    /// other file is replaced.
    ///
    /// A download that times out or loses its connection asks for the rest,
    /// by the rule of [`Retry::CONTENT`]. When the server answers the whole
    /// blob in place of the rest, the download starts over.
    ///
    /// `progress` gets the bytes received so far and the blob's size, after
    /// each part that arrives and once for a file that was already whole. The
    /// first number falls when the download starts over.
    ///
    /// # Errors
    ///
    /// [`DownloadError`]. A blob with the wrong size or SHA-256 leaves no
    /// file. Every other failure leaves the part that arrived, so a later
    /// call can resume it.
    pub fn download(
        &self,
        blob: &Blob<'_>,
        path: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), DownloadError> {
        self.download_with_retry(blob, path, progress, Retry::CONTENT)
    }

    /// [`Self::download`] with `retry`, so a test can wait less.
    fn download_with_retry(
        &self,
        blob: &Blob<'_>,
        path: &Path,
        progress: &mut dyn FnMut(u64, u64),
        retry: Retry,
    ) -> Result<(), DownloadError> {
        let mut partial = Partial::open(path, blob.size).map_err(DownloadError::File)?;
        if partial.received == blob.size {
            if partial.sha256() == blob.sha256 {
                progress(blob.size, blob.size);
                return Ok(());
            }
            partial.start_over().map_err(DownloadError::File)?;
        }
        let mut attempt = 1;
        let error = loop {
            let error = match self.download_rest(blob, &mut partial, progress) {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
            match error {
                DownloadError::Download(last) if is_transient(&last) => {
                    if attempt >= retry.attempts {
                        break DownloadError::Retries {
                            attempts: attempt,
                            last,
                        };
                    }
                    std::thread::sleep(retry.delay(attempt));
                    attempt += 1;
                }
                // The bytes of an earlier run can be wrong, such as after a
                // power loss, and say nothing about the server's blob.
                DownloadError::Hash { .. } if partial.from_earlier_run => {
                    partial.start_over().map_err(DownloadError::File)?;
                }
                error => break error,
            }
        };
        if matches!(
            error,
            DownloadError::Size { .. } | DownloadError::Hash { .. }
        ) {
            // Windows deletes a file only once its last handle is closed. A
            // file that stays has the wrong SHA-256, so no later call keeps it.
            drop(partial);
            let _ = fs::remove_file(path);
        }
        Err(error)
    }

    /// Asks once for the part of `blob` that `partial` lacks, adds it, and
    /// checks the whole.
    fn download_rest(
        &self,
        blob: &Blob<'_>,
        partial: &mut Partial,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), DownloadError> {
        let mut response = self
            .get(
                &blob_path(blob.deployment_id, blob.sha256),
                blob.credential,
                blob.size,
                partial.received,
            )
            .map_err(DownloadError::Download)?;
        match response.status() {
            ureq::http::StatusCode::PARTIAL_CONTENT if partial.received > 0 => {}
            ureq::http::StatusCode::OK => partial.start_over().map_err(DownloadError::File)?,
            status => return Err(DownloadError::Status(status.as_u16())),
        }
        let mut body = response.body_mut().as_reader();
        let mut buffer = vec![0; DOWNLOAD_BUFFER];
        loop {
            let read = body
                .read(&mut buffer)
                .map_err(|error| DownloadError::Download(error.into()))?;
            let received = partial.received + read as u64;
            if received > blob.size || (read == 0 && received < blob.size) {
                return Err(DownloadError::Size {
                    expected: blob.size,
                    received,
                });
            }
            if read == 0 {
                break;
            }
            partial.add(&buffer[..read]).map_err(DownloadError::File)?;
            progress(partial.received, blob.size);
        }
        let actual = partial.sha256();
        if actual != blob.sha256 {
            return Err(DownloadError::Hash {
                expected: blob.sha256,
                actual,
            });
        }
        Ok(())
    }

    /// Sends a report: `method` for `path` under the agent API, with
    /// `credential` in the `Authorization` header and `body`, and returns
    /// the answer's status. It reads the answer's body, up to 64 KiB, and
    /// drops it.
    ///
    /// The whole call, from the lookup of the server's name to the end of
    /// the answer's body, must end within [`Timeouts::report_budget`] for the
    /// body's size, so a server that takes or sends a few bytes at a time
    /// cannot hold the call.
    pub(crate) fn report(
        &self,
        method: ReportMethod,
        path: &str,
        credential: &Credential,
        body: ReportBody<'_>,
    ) -> Result<u16, ureq::Error> {
        let url = format!("{}{AGENT_API}{path}", self.server_url);
        let request = match method {
            ReportMethod::Post => self.agent.post(url),
            ReportMethod::Put => self.agent.put(url),
        };
        let size = match body {
            ReportBody::Empty => 0,
            ReportBody::Json(bytes) | ReportBody::Bytes(bytes) => bytes.len() as u64,
        };
        let request = request
            .config()
            .timeout_per_call(Some(self.timeouts.report_budget(size)))
            .build()
            .header("Authorization", format!("Bearer {}", credential.expose()));
        let mut response = match body {
            ReportBody::Empty => request.send_empty(),
            ReportBody::Json(bytes) => request
                .header("Content-Type", "application/json")
                .send(bytes),
            ReportBody::Bytes(bytes) => request
                .header("Content-Type", "application/octet-stream")
                .send(bytes),
        }?;
        let status = response.status().as_u16();
        response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()?;
        Ok(status)
    }

    /// Sends `POST` for `path` under the agent API, with `body` as JSON and
    /// no credential.
    ///
    /// The whole call, from the lookup of the server's name to the end of
    /// the answer's body, which the caller reads, must end within
    /// [`Timeouts::report_budget`] for `body`'s size.
    pub(crate) fn post_json(
        &self,
        path: &str,
        body: &[u8],
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.agent
            .post(format!("{}{AGENT_API}{path}", self.server_url))
            .config()
            .timeout_per_call(Some(self.timeouts.report_budget(body.len() as u64)))
            .build()
            .header("Content-Type", "application/json")
            .send(body)
    }
}

/// The path of the blob with `sha256` under the agent API.
fn blob_path(deployment_id: DeploymentId, sha256: Sha256) -> String {
    format!("/deployments/{}/blobs/{sha256}", deployment_id.0)
}

/// The most bytes of a blob that [`ServerClient::download`] holds in memory
/// at a time, beside the HTTP client's own buffers.
const DOWNLOAD_BUFFER: usize = 64 * 1024;

/// A blob that [`ServerClient::download`] fetches, with the deployment whose
/// manifest holds it and that deployment's credential.
#[derive(Debug, Clone, Copy)]
pub struct Blob<'a> {
    pub deployment_id: DeploymentId,
    pub credential: &'a Credential,
    /// The SHA-256 that names the blob, which the file must have.
    pub sha256: Sha256,
    /// The size that the file must have.
    pub size: u64,
}

/// The file of a download, with the count and the SHA-256 of the bytes that
/// it holds.
struct Partial {
    file: File,
    received: u64,
    hasher: sha2::Sha256,
    /// Whether the file holds bytes that an earlier run wrote.
    from_earlier_run: bool,
}

impl Partial {
    /// Opens or creates the file at `path`. It keeps and hashes the bytes
    /// that the file holds, unless they are more than `size`.
    fn open(path: &Path, size: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let mut partial = Self {
            file,
            received: 0,
            hasher: sha2::Sha256::new(),
            from_earlier_run: false,
        };
        if partial.file.metadata()?.len() > size {
            partial.start_over()?;
            return Ok(partial);
        }
        let mut buffer = vec![0; DOWNLOAD_BUFFER];
        loop {
            let read = partial.file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            partial.hasher.update(&buffer[..read]);
            partial.received += read as u64;
        }
        partial.from_earlier_run = partial.received > 0;
        Ok(partial)
    }

    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.received += bytes.len() as u64;
        Ok(())
    }

    fn start_over(&mut self) -> io::Result<()> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        self.received = 0;
        self.hasher = sha2::Sha256::new();
        self.from_earlier_run = false;
        Ok(())
    }

    fn sha256(&self) -> Sha256 {
        Sha256::from_bytes(self.hasher.clone().finalize().into())
    }
}

/// Why [`ServerClient::download`] failed. Its text never holds the
/// credential.
#[derive(Debug)]
pub enum DownloadError {
    /// The server answered with this status, not with the blob or its rest.
    Status(u16),
    /// The connection, the TLS handshake, or the body's download failed in a
    /// way that a retry does not help.
    Download(ureq::Error),
    /// Every one of `attempts` requests timed out or lost its connection.
    /// `last` is the error of the last one.
    Retries { attempts: u32, last: ureq::Error },
    /// The blob is shorter or longer than `expected`. A longer one is not
    /// read to its end, so it can hold more than `received` bytes.
    Size { expected: u64, received: u64 },
    /// The blob's SHA-256 differs from the expected one.
    Hash { expected: Sha256, actual: Sha256 },
    /// The file cannot be opened, read, or written, such as on a full disk.
    File(io::Error),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(status) => {
                write!(f, "the server answered status {status} to the download")
            }
            Self::Download(error) => write!(f, "the download failed: {}", explain(error)),
            Self::Retries { attempts, last } => write!(
                f,
                "the download timed out or lost its connection {attempts} times, \
                 the last time with: {last}"
            ),
            Self::Size { expected, received } if received > expected => {
                write!(f, "the server sent more than the blob's {expected} bytes")
            }
            Self::Size { expected, received } => write!(
                f,
                "the server sent {received} bytes, not the blob's {expected}"
            ),
            Self::Hash { expected, actual } => write!(
                f,
                "the downloaded blob has SHA-256 {actual}, not {expected}"
            ),
            Self::File(error) => write!(f, "cannot write the download's file: {error}"),
        }
    }
}

impl std::error::Error for DownloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Download(error) | Self::Retries { last: error, .. } => Some(error),
            Self::File(error) => Some(error),
            Self::Status(_) | Self::Size { .. } | Self::Hash { .. } => None,
        }
    }
}

/// The DER bytes of `ca`, checked as a root that `rustls` accepts.
fn ca_der(ca: &CaCertificate) -> Result<Vec<u8>, CaError> {
    let der = CertificateDer::from_pem_slice(ca.pem().as_bytes())
        .map_err(|error| CaError(error.to_string()))?;
    RootCertStore::empty()
        .add(der.clone())
        .map_err(|error| CaError(error.to_string()))?;
    Ok(der.to_vec())
}

/// The agent config file's CA certificate cannot be used as a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaError(String);

impl fmt::Display for CaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the agent config file's CA certificate cannot be used: {}",
            self.0
        )
    }
}

impl std::error::Error for CaError {}

/// The content of one deployment, which the agent downloads from the
/// server.
///
/// It reads a [`ContentRef`] through the manifest that the server froze when
/// it planned the deployment, downloads the blob with the deployment's
/// credential, and checks the blob's size and SHA-256 against the manifest.
/// A download that times out or loses its connection is tried again, as
/// [`Retry::CONTENT`] says.
#[derive(Debug, Clone)]
pub struct ServerContent {
    client: ServerClient,
    deployment_id: DeploymentId,
    credential: Credential,
    manifest: HashMap<ContentRef, ManifestEntry>,
    retry: Retry,
}

impl ServerContent {
    pub fn new(
        client: ServerClient,
        deployment_id: DeploymentId,
        credential: Credential,
        manifest: impl IntoIterator<Item = ManifestEntry>,
    ) -> Self {
        let manifest = manifest
            .into_iter()
            .map(|entry| (entry.content.clone(), entry))
            .collect();
        Self {
            client,
            deployment_id,
            credential,
            manifest,
            retry: Retry::CONTENT,
        }
    }

    /// Downloads `entry`'s blob, and downloads it again after a wait when
    /// the download times out or loses its connection, up to
    /// [`Retry::attempts`] times. Every other failure ends the read at once.
    /// A download sends no change to the server, so it is safe to repeat.
    fn download_with_retry(&self, entry: &ManifestEntry) -> Result<Vec<u8>, ContentFailure> {
        let mut attempt = 1;
        loop {
            match self.download(entry) {
                Err(ContentFailure::Download(error)) if is_transient(&error) => {
                    if attempt >= self.retry.attempts {
                        return Err(ContentFailure::Retries {
                            attempts: attempt,
                            last: error,
                        });
                    }
                    std::thread::sleep(self.retry.delay(attempt));
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    fn download(&self, entry: &ManifestEntry) -> Result<Vec<u8>, ContentFailure> {
        let path = blob_path(self.deployment_id, entry.sha256);
        let mut response = self
            .client
            .get(&path, &self.credential, entry.size, 0)
            .map_err(ContentFailure::Download)?;
        let status = response.status();
        if status != ureq::http::StatusCode::OK {
            return Err(ContentFailure::Status(status.as_u16()));
        }
        // A body longer than the manifest's size fails here, before the
        // agent holds more than that many bytes.
        let bytes = response
            .body_mut()
            .with_config()
            .limit(entry.size)
            .read_to_vec()
            .map_err(ContentFailure::Download)?;
        let actual = Sha256::from_bytes(sha2::Sha256::digest(&bytes).into());
        if actual != entry.sha256 {
            return Err(ContentFailure::Hash {
                expected: entry.sha256,
                actual,
            });
        }
        Ok(bytes)
    }
}

impl ContentSource for ServerContent {
    /// Downloads the blob that the manifest holds for `content`.
    ///
    /// A `ContentRef` that the manifest does not hold fails with
    /// [`io::ErrorKind::NotFound`] and sends nothing. A blob whose SHA-256
    /// differs from the manifest fails with [`io::ErrorKind::InvalidData`].
    /// A download that times out or loses its connection on every attempt
    /// fails with [`io::ErrorKind::TimedOut`] when the last attempt timed
    /// out. Each error is a [`ContentError`] that names the `ContentRef`.
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>> {
        let failure = match self.manifest.get(content) {
            None => ContentFailure::NotInManifest,
            Some(entry) => match self.download_with_retry(entry) {
                Ok(bytes) => return Ok(bytes),
                Err(failure) => failure,
            },
        };
        let kind = match failure {
            ContentFailure::NotInManifest => io::ErrorKind::NotFound,
            ContentFailure::Hash { .. } => io::ErrorKind::InvalidData,
            ContentFailure::Retries {
                last: ureq::Error::Timeout(_),
                ..
            } => io::ErrorKind::TimedOut,
            ContentFailure::Status(_)
            | ContentFailure::Download(_)
            | ContentFailure::Retries { .. } => io::ErrorKind::Other,
        };
        Err(io::Error::new(
            kind,
            ContentError {
                content: content.clone(),
                failure,
            },
        ))
    }
}

/// A read of a `ContentRef` from the server that failed. Its text names the
/// `ContentRef` and never holds the credential.
#[derive(Debug)]
pub struct ContentError {
    pub content: ContentRef,
    pub failure: ContentFailure,
}

/// Why a read from the server failed.
#[derive(Debug)]
pub enum ContentFailure {
    /// The deployment's manifest holds no blob for the `ContentRef`.
    NotInManifest,
    /// The server answered with this status, not 200.
    Status(u16),
    /// The connection, the TLS handshake, or the body's download failed in a
    /// way that a retry does not help, such as a certificate that the CA did
    /// not sign. A body longer than the manifest's size fails here too.
    Download(ureq::Error),
    /// Every one of `attempts` downloads timed out or lost its connection.
    /// `last` is the error of the last one.
    Retries { attempts: u32, last: ureq::Error },
    /// The downloaded blob's SHA-256 differs from the manifest's.
    Hash { expected: Sha256, actual: Sha256 },
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let content = self.content.as_str();
        match &self.failure {
            ContentFailure::NotInManifest => {
                write!(f, "the deployment's manifest holds no `{content}`")
            }
            ContentFailure::Status(status) => write!(
                f,
                "the server answered status {status} to the download of `{content}`"
            ),
            ContentFailure::Download(error) => {
                write!(f, "the download of `{content}` failed: {}", explain(error))
            }
            ContentFailure::Retries { attempts, last } => write!(
                f,
                "the download of `{content}` timed out or lost its connection \
                 {attempts} times, the last time with: {last}"
            ),
            ContentFailure::Hash { expected, actual } => write!(
                f,
                "the blob downloaded for `{content}` has SHA-256 {actual}, \
                 not {expected} as the manifest says"
            ),
        }
    }
}

impl std::error::Error for ContentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.failure {
            ContentFailure::Download(error) | ContentFailure::Retries { last: error, .. } => {
                Some(error)
            }
            _ => None,
        }
    }
}

/// Whether `error` is a timeout or a lost connection, which a later
/// download can get past. A TLS failure, such as a certificate that the CA
/// did not sign, is not, because the next try meets the same certificate.
fn is_transient(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed => true,
        ureq::Error::Io(error) => matches!(
            error.kind(),
            io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::NotConnected
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::TimedOut
                | io::ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

mod clock;
pub(crate) use clock::explain;

#[cfg(test)]
mod tests;

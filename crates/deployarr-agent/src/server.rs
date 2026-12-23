//! The agent's HTTPS client for the server's agent API, and
//! [`ServerContent`], the content source of M2: the server's download behind
//! the same [`ContentSource`] trait that [`crate::content::ContentFolder`]
//! fills in M1.
//!
//! `docs/architecture/agent.md#agent` holds the rules. The client uses
//! `rustls` with the `aws-lc-rs` provider, as the server does, and trusts
//! only the CA certificate of the [`AgentConfig`] file.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::Arc;

use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{AgentConfig, CaCertificate, Credential, ManifestEntry, Sha256};
use deployarr_engine::ContentSource;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use sha2::Digest;
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};
use uuid::Uuid;

/// The path of the agent API under the server URL.
pub const AGENT_API: &str = "/api/v1/agent";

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
/// another CA signed is refused.
#[derive(Debug, Clone)]
pub struct ServerClient {
    agent: ureq::Agent,
    server_url: String,
}

impl ServerClient {
    /// A client for the server that `config` names, which trusts only the
    /// config's CA certificate.
    ///
    /// The client uses no proxy, so it reaches the server directly.
    ///
    /// # Errors
    ///
    /// [`CaError`] when the CA certificate is not an X.509 certificate that
    /// `rustls` can use as a root.
    pub fn new(config: &AgentConfig) -> Result<Self, CaError> {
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
                .build(),
        );
        Ok(Self {
            agent,
            server_url: config.server_url.as_str().to_owned(),
        })
    }

    /// Sends `GET` for `path` under the agent API, with `credential` in the
    /// `Authorization` header.
    fn get(
        &self,
        path: &str,
        credential: &Credential,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.agent
            .get(format!("{}{AGENT_API}{path}", self.server_url))
            .header("Authorization", format!("Bearer {}", credential.expose()))
            .call()
    }

    /// Sends `POST` for `path` under the agent API, with `body` as JSON and
    /// no credential.
    pub(crate) fn post_json(
        &self,
        path: &str,
        body: &[u8],
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.agent
            .post(format!("{}{AGENT_API}{path}", self.server_url))
            .header("Content-Type", "application/json")
            .send(body)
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
#[derive(Debug, Clone)]
pub struct ServerContent {
    client: ServerClient,
    deployment_id: Uuid,
    credential: Credential,
    manifest: HashMap<ContentRef, ManifestEntry>,
}

impl ServerContent {
    pub fn new(
        client: ServerClient,
        deployment_id: Uuid,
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
        }
    }

    fn download(&self, entry: &ManifestEntry) -> Result<Vec<u8>, ContentFailure> {
        let path = format!("/deployments/{}/blobs/{}", self.deployment_id, entry.sha256);
        let mut response = self
            .client
            .get(&path, &self.credential)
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
    /// Each error is a [`ContentError`] that names the `ContentRef`.
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>> {
        let failure = match self.manifest.get(content) {
            None => ContentFailure::NotInManifest,
            Some(entry) => match self.download(entry) {
                Ok(bytes) => return Ok(bytes),
                Err(failure) => failure,
            },
        };
        let kind = match failure {
            ContentFailure::NotInManifest => io::ErrorKind::NotFound,
            ContentFailure::Hash { .. } => io::ErrorKind::InvalidData,
            ContentFailure::Status(_) | ContentFailure::Download(_) => io::ErrorKind::Other,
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
    /// The connection, the TLS handshake, or the body's download failed. A
    /// body longer than the manifest's size fails here too.
    Download(ureq::Error),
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
                write!(f, "the download of `{content}` failed: {error}")
            }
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
            ContentFailure::Download(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;

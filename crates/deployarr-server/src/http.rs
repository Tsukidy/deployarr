//! The HTTPS listener and its routes.

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use axum_server::tls_rustls::RustlsConfig;
use rustls::ServerConfig;

use crate::pki::{self, Pki};

/// The routes that the server answers.
pub fn router() -> Router {
    Router::new().route("/health", get(health))
}

/// Answers `ok` while the server runs.
async fn health() -> &'static str {
    "ok"
}

/// The TLS settings that present the server certificate.
pub fn tls_config(pki: &Pki) -> anyhow::Result<RustlsConfig> {
    let config = ServerConfig::builder_with_provider(pki::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![pki.server_cert.clone()], pki.server_key.clone_key())?;
    Ok(RustlsConfig::from_config(Arc::new(config)))
}

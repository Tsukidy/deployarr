//! The HTTPS listener and its routes.
//!
//! The web UI answers every path that no other route takes. It answers only
//! a client at `127.0.0.1` or `::1`, unless the config's
//! `admin_allow_remote` is on.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum_server::tls_rustls::RustlsConfig;
use rustls::ServerConfig;
use tower_http::services::{ServeDir, ServeFile};

use crate::pki::{self, Pki};

/// What the routes share.
#[derive(Clone)]
pub struct AppState {
    /// Whether the admin API and the web UI answer a client at any address.
    /// When it is off, they answer only `127.0.0.1` and `::1`.
    pub admin_allow_remote: bool,
    /// The folder of the web UI's files.
    pub ui_dir: PathBuf,
}

/// The routes that the server answers. Serve them with
/// `into_make_service_with_connect_info::<SocketAddr>`, because the web UI
/// reads the client's address.
pub fn router(state: AppState) -> Router {
    // A path that names no file, such as `/deployments`, gets the page, so
    // a link in the UI opens the app.
    let ui = ServeDir::new(&state.ui_dir).fallback(ServeFile::new(state.ui_dir.join("index.html")));
    let ui = Router::new()
        .fallback_service(ui)
        .layer(middleware::from_fn_with_state(state, admin_from_loopback));
    Router::new().route("/health", get(health)).merge(ui)
}

/// Answers `ok` while the server runs.
async fn health() -> &'static str {
    "ok"
}

/// Whether `ip` is `127.0.0.1` or `::1`. An IPv4 client that reaches a dual
/// stack listener shows as `::ffff:127.0.0.1`, which counts as `127.0.0.1`.
pub fn is_loopback(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip == Ipv4Addr::LOCALHOST,
        IpAddr::V6(ip) => ip == Ipv6Addr::LOCALHOST,
    }
}

/// Refuses a request from an address other than `127.0.0.1` and `::1`,
/// unless `admin_allow_remote` is on.
async fn admin_from_loopback(
    State(state): State<AppState>,
    ConnectInfo(client): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    if state.admin_allow_remote || is_loopback(client.ip()) {
        next.run(request).await
    } else {
        (
            StatusCode::FORBIDDEN,
            "the admin API and the web UI answer only 127.0.0.1 and ::1",
        )
            .into_response()
    }
}

/// The TLS settings that present the server certificate.
pub fn tls_config(pki: &Pki) -> anyhow::Result<RustlsConfig> {
    let config = ServerConfig::builder_with_provider(pki::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![pki.server_cert.clone()], pki.server_key.clone_key())?;
    Ok(RustlsConfig::from_config(Arc::new(config)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    const LOOPBACK_V4: &str = "127.0.0.1:50000";
    const LOOPBACK_V6: &str = "[::1]:50000";
    const MAPPED_LOOPBACK: &str = "[::ffff:127.0.0.1]:50000";
    const REMOTE_V4: &str = "192.0.2.7:50000";
    const REMOTE_V6: &str = "[2001:db8::7]:50000";

    const INDEX: &str = "<!DOCTYPE html><title>deployarr</title>";
    const SCRIPT: &str = "export default function init() {}";

    struct Ui {
        _dir: TestDir,
        router: Router,
    }

    impl Ui {
        fn new(label: &str, admin_allow_remote: bool) -> Self {
            let dir = TestDir::create(label);
            let ui_dir = dir.path().join("ui");
            std::fs::create_dir(&ui_dir).unwrap();
            std::fs::write(ui_dir.join("index.html"), INDEX).unwrap();
            std::fs::write(ui_dir.join("deployarr_ui.js"), SCRIPT).unwrap();
            let router = router(AppState {
                admin_allow_remote,
                ui_dir,
            });
            Self { _dir: dir, router }
        }

        async fn get(&self, path: &str, from: &str) -> (StatusCode, Option<String>, String) {
            let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
            let client: SocketAddr = from.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let content_type = response
                .headers()
                .get("content-type")
                .map(|value| value.to_str().unwrap().to_owned());
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (
                status,
                content_type,
                String::from_utf8(body.to_vec()).unwrap(),
            )
        }
    }

    #[tokio::test]
    async fn a_loopback_client_reads_the_ui() {
        let ui = Ui::new("http-ui-loopback", false);
        for from in [LOOPBACK_V4, LOOPBACK_V6, MAPPED_LOOPBACK] {
            let (status, content_type, body) = ui.get("/", from).await;
            assert_eq!(status, StatusCode::OK, "{from}");
            assert_eq!(content_type.as_deref(), Some("text/html"), "{from}");
            assert_eq!(body, INDEX, "{from}");
        }
        let (status, content_type, body) = ui.get("/deployarr_ui.js", LOOPBACK_V4).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(content_type.as_deref(), Some("text/javascript"));
        assert_eq!(body, SCRIPT);
    }

    #[tokio::test]
    async fn a_path_that_names_no_file_gets_the_page() {
        let ui = Ui::new("http-ui-fallback", false);
        for path in ["/deployments", "/task-sequences"] {
            let (status, _, body) = ui.get(path, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(body, INDEX, "{path}");
        }
    }

    #[tokio::test]
    async fn the_ui_refuses_a_client_at_another_address_by_default() {
        let ui = Ui::new("http-ui-remote", false);
        for from in [REMOTE_V4, REMOTE_V6] {
            for path in ["/", "/index.html", "/deployarr_ui.js", "/deployments"] {
                let (status, _, body) = ui.get(path, from).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{path} from {from}");
                assert!(!body.contains(INDEX), "{path} from {from}");
            }
        }
        // The health route is not part of the UI.
        let (status, _, body) = ui.get("/health", REMOTE_V4).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "ok"));
    }

    #[tokio::test]
    async fn the_ui_answers_a_client_at_another_address_with_the_setting_on() {
        let ui = Ui::new("http-ui-remote-open", true);
        let (status, _, body) = ui.get("/", REMOTE_V4).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, INDEX);
    }
}

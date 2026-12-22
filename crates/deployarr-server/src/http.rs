//! The HTTPS listener and its routes.
//!
//! The admin API lives under [`ADMIN_API`]. It answers only a client at
//! `127.0.0.1` or `::1`, unless the config's `admin_allow_remote` is on.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum_server::tls_rustls::RustlsConfig;
use deployarr_core::action::ReadinessDefaults;
use deployarr_core::catalog::Catalog;
use deployarr_core::image::Images;
use deployarr_core::save::{self, Checked, SaveAnswer};
use deployarr_core::sequence::TaskSequenceId;
use rustls::ServerConfig;
use serde::Serialize;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tracing::error;

use crate::pki::{self, Pki};
use crate::sequences;

/// The prefix of every admin API route. The `v1` changes only when a route
/// changes in a way that breaks a client.
pub const ADMIN_API: &str = "/api/v1/admin";

/// What the routes share.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    /// Whether the admin API answers a client at any address. When it is
    /// off, the admin API answers only `127.0.0.1` and `::1`.
    pub admin_allow_remote: bool,
}

/// The routes that the server answers. Serve them with
/// `into_make_service_with_connect_info::<SocketAddr>`, because the admin
/// API reads the client's address.
pub fn router(state: AppState) -> Router {
    let admin = Router::new()
        .route("/task-sequences", get(list_sequences).post(save_sequence))
        .route(
            "/task-sequences/{id}/versions/{version}",
            get(get_sequence_version),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_from_loopback,
        ))
        .with_state(state);
    Router::new()
        .route("/health", get(health))
        .nest(ADMIN_API, admin)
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

/// Refuses an admin API request from an address other than `127.0.0.1` and
/// `::1`, unless `admin_allow_remote` is on.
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
            "the admin API answers only 127.0.0.1 and ::1",
        )
            .into_response()
    }
}

/// A JSON body with a status.
fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => (status, [(header::CONTENT_TYPE, "application/json")], text).into_response(),
        Err(error) => internal(&anyhow::Error::from(error)),
    }
}

fn internal(error: &anyhow::Error) -> Response {
    error!(error = format!("{error:#}"), "an admin API request failed");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// `GET /task-sequences`: each sequence with its latest version.
async fn list_sequences(State(state): State<AppState>) -> Response {
    match sequences::list(&state.pool).await {
        Ok(list) => json(StatusCode::OK, &list),
        Err(error) => internal(&error),
    }
}

/// Whether the request says that its body is `application/json`, with or
/// without parameters such as `charset`.
fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("application/json"))
}

/// `POST /task-sequences`: saves the task sequence JSON in the body as a new
/// version. Answers 201 with [`SaveAnswer::Saved`], or 422 with
/// [`SaveAnswer::Refused`] or [`SaveAnswer::Unreadable`].
///
/// A body that is not marked `application/json` gets 415. A web page on
/// another origin cannot send that content type without a CORS preflight,
/// which the server does not allow, so a page that a browser on the server
/// opens cannot save a sequence through the loopback address.
async fn save_sequence(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "a task sequence is saved with `Content-Type: application/json`",
        )
            .into_response();
    }
    // The save check reads no catalog and no images until the tickets that
    // store them, and the readiness defaults are the built-in ones.
    let checked = save::check(
        &body,
        &Catalog::default(),
        &Images::new(),
        &ReadinessDefaults::default(),
    );
    let Checked { sequence, warnings } = match checked {
        Ok(checked) => checked,
        Err(answer) => return json(StatusCode::UNPROCESSABLE_ENTITY, &answer),
    };
    let id = sequence.id.clone();
    match sequences::save(&state.pool, sequence, OffsetDateTime::now_utc()).await {
        Ok(version) => json(
            StatusCode::CREATED,
            &SaveAnswer::Saved {
                id,
                version,
                findings: warnings,
            },
        ),
        Err(error) => internal(&error),
    }
}

/// `GET /task-sequences/{id}/versions/{version}`: the JSON of one version,
/// as the server stored it.
async fn get_sequence_version(
    State(state): State<AppState>,
    Path((id, version)): Path<(String, u32)>,
) -> Response {
    let Ok(id) = id.parse::<TaskSequenceId>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match sequences::get(&state.pool, &id, version).await {
        Ok(Some(document)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            document,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal(&error),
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
    use crate::db;
    use crate::testing::{TestDir, sequence_json};
    use axum::body::{Body, to_bytes};
    use axum::http::Method;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    const LOOPBACK_V4: &str = "127.0.0.1:50000";
    const LOOPBACK_V6: &str = "[::1]:50000";
    const REMOTE: &str = "192.0.2.7:50000";

    struct Api {
        _dir: TestDir,
        router: Router,
    }

    impl Api {
        async fn new(label: &str, admin_allow_remote: bool) -> Self {
            let dir = TestDir::create(label);
            let pool = db::open(dir.path()).await.unwrap();
            let router = router(AppState {
                pool,
                admin_allow_remote,
            });
            Self { _dir: dir, router }
        }

        async fn send(
            &self,
            method: Method,
            path: &str,
            body: &str,
            from: &str,
        ) -> (StatusCode, String) {
            self.send_as(method, path, body, from, "application/json")
                .await
        }

        async fn send_as(
            &self,
            method: Method,
            path: &str,
            body: &str,
            from: &str,
            content_type: &str,
        ) -> (StatusCode, String) {
            let mut request = Request::builder()
                .method(method)
                .uri(format!("{ADMIN_API}{path}"))
                .header(header::CONTENT_TYPE, content_type)
                .body(Body::from(body.to_owned()))
                .unwrap();
            let client: SocketAddr = from.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, String::from_utf8(body.to_vec()).unwrap())
        }

        async fn get(&self, path: &str) -> (StatusCode, String) {
            self.send(Method::GET, path, "", LOOPBACK_V4).await
        }

        async fn save(&self, document: &str) -> (StatusCode, Value) {
            let (status, body) = self
                .send(Method::POST, "/task-sequences", document, LOOPBACK_V4)
                .await;
            (status, serde_json::from_str(&body).unwrap())
        }
    }

    fn with_restart_in_win_pe(document: &str) -> String {
        let mut value: Value = serde_json::from_str(document).unwrap();
        value["root"]["children"].as_array_mut().unwrap().insert(
            0,
            json!({ "step": {
                    "meta": {
                        "id": "00000000-0000-4000-8000-000000000003",
                        "name": "Restart",
                        "enabled": true,
                        "continue_on_error": false,
                    },
                    "run_in": "win_pe",
                    "action": { "restart": { "into": "installed_os" } },
                } }),
        );
        value["root"]["children"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "step": {
                "meta": {
                    "id": "00000000-0000-4000-8000-000000000004",
                    "name": "Image",
                    "enabled": true,
                    "continue_on_error": false,
                },
                "run_in": "win_pe",
                "action": { "apply_os_image": { "image": "win11-24h2-pro-x64" } },
            } }));
        value.to_string()
    }

    #[tokio::test]
    async fn a_valid_sequence_saves_as_version_one() {
        let api = Api::new("http-save", false).await;

        let (status, answer) = api.save(&sequence_json("W11", "Windows 11", 5)).await;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            answer,
            json!({ "saved": { "id": "W11", "version": 1, "findings": [] } })
        );
        let (status, stored) = api.get("/task-sequences/W11/versions/1").await;
        assert_eq!(status, StatusCode::OK);
        let stored: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored["version"], 1);
        assert_eq!(stored["name"], "Windows 11");
    }

    #[tokio::test]
    async fn a_sequence_with_an_error_is_refused_with_each_finding_and_its_path() {
        let api = Api::new("http-refused", false).await;
        let document = with_restart_in_win_pe(&sequence_json("W11", "Windows 11", 1));

        let (status, answer) = api.save(&document).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let findings = answer["refused"]["findings"].as_array().unwrap();
        let found: Vec<(&str, &str)> = findings
            .iter()
            .map(|finding| {
                (
                    finding["path"].as_str().unwrap(),
                    finding["severity"].as_str().unwrap(),
                )
            })
            .collect();
        // The restart comes before the partition, and the server holds no
        // image, so it does not hold the one that the last step names.
        assert_eq!(
            found,
            [("root.children[0]", "error"), ("root.children[2]", "error")]
        );
        assert!(
            findings[1]["message"]
                .as_str()
                .unwrap()
                .contains("win11-24h2-pro-x64"),
            "{answer}"
        );
        let (_, list) = api.get("/task-sequences").await;
        assert_eq!(list, "[]");
    }

    #[tokio::test]
    async fn json_that_does_not_parse_is_refused_with_its_path() {
        let api = Api::new("http-unreadable", false).await;
        let document = sequence_json("W11", "Windows 11", 1).replace("\"win_pe\"", "\"nowhere\"");

        let (status, answer) = api.save(&document).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["unreadable"]["path"], "root.children[0].step.run_in");
    }

    #[tokio::test]
    async fn a_save_needs_a_json_content_type() {
        let api = Api::new("http-content-type", false).await;
        let document = sequence_json("W11", "Windows 11", 1);

        for content_type in ["text/plain", "application/x-www-form-urlencoded", ""] {
            let (status, _) = api
                .send_as(
                    Method::POST,
                    "/task-sequences",
                    &document,
                    LOOPBACK_V4,
                    content_type,
                )
                .await;
            assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{content_type}");
        }
        assert_eq!(api.get("/task-sequences").await.1, "[]");

        let (status, _) = api
            .send_as(
                Method::POST,
                "/task-sequences",
                &document,
                LOOPBACK_V4,
                "Application/JSON; charset=utf-8",
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    #[tokio::test]
    async fn a_later_save_leaves_each_earlier_version_unchanged() {
        let api = Api::new("http-versions", false).await;
        api.save(&sequence_json("W11", "First", 1)).await;
        let (_, first) = api.get("/task-sequences/W11/versions/1").await;
        api.save(&sequence_json("W10", "Other", 1)).await;

        let (status, answer) = api.save(&sequence_json("W11", "Second", 1)).await;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(answer["saved"]["version"], 2);
        assert_eq!(api.get("/task-sequences/W11/versions/1").await.1, first);
        let (_, second) = api.get("/task-sequences/W11/versions/2").await;
        let second: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(
            (&second["name"], &second["version"]),
            (&json!("Second"), &json!(2))
        );
        let (status, list) = api.get("/task-sequences").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<Value>(&list).unwrap(),
            json!([
                { "id": "W10", "name": "Other", "latest_version": 1 },
                { "id": "W11", "name": "Second", "latest_version": 2 },
            ])
        );
        for missing in [
            "/task-sequences/W11/versions/3",
            "/task-sequences/W11/versions/0",
            "/task-sequences/NONE/versions/1",
            "/task-sequences/w11/versions/1",
        ] {
            assert_eq!(api.get(missing).await.0, StatusCode::NOT_FOUND, "{missing}");
        }
    }

    #[tokio::test]
    async fn the_admin_api_refuses_a_remote_client_by_default() {
        let api = Api::new("http-loopback", false).await;
        let document = sequence_json("W11", "Windows 11", 1);

        for from in [LOOPBACK_V4, LOOPBACK_V6, "[::ffff:127.0.0.1]:50000"] {
            let (status, _) = api.send(Method::GET, "/task-sequences", "", from).await;
            assert_eq!(status, StatusCode::OK, "{from}");
        }
        for from in [
            REMOTE,
            "127.0.0.2:50000",
            "[2001:db8::7]:50000",
            "10.0.0.1:1",
        ] {
            let (status, _) = api.send(Method::GET, "/task-sequences", "", from).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{from}");
            let (status, _) = api
                .send(Method::POST, "/task-sequences", &document, from)
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{from}");
        }
        assert_eq!(api.get("/task-sequences").await.1, "[]");
    }

    #[tokio::test]
    async fn the_admin_api_answers_a_remote_client_with_the_setting_on() {
        let api = Api::new("http-remote", true).await;

        let (status, _) = api
            .send(
                Method::POST,
                "/task-sequences",
                &sequence_json("W11", "Windows 11", 1),
                REMOTE,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, list) = api.send(Method::GET, "/task-sequences", "", REMOTE).await;
        assert_eq!(status, StatusCode::OK);
        assert!(list.contains("W11"), "{list}");
    }
}

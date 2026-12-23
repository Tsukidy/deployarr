//! The HTTPS listener and its routes.
//!
//! The admin API lives under [`ADMIN_API`]. The web UI answers every path
//! that no other route takes. Both answer only a client at `127.0.0.1` or
//! `::1`, unless the config's `admin_allow_remote` is on. The agent API lives
//! under [`AGENT_API`] and answers every address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use axum_server::tls_rustls::RustlsConfig;
use deployarr_core::action::{ContentRef, ReadinessDefaults};
use deployarr_core::catalog::Catalog;
use deployarr_core::image::Images;
use deployarr_core::save::{self, Checked, SaveAnswer};
use deployarr_core::sequence::TaskSequenceId;
use rustls::ServerConfig;
use serde::Serialize;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tower_http::services::{ServeDir, ServeFile};
use tracing::error;

use crate::content::{self, Sha256};
use crate::pki::{self, Pki};
use crate::pre_staged::{self, Created, MacAddress, Refusal};
use crate::sequences;

/// The prefix of every admin API route. The `v1` changes only when a route
/// changes in a way that breaks a client.
pub const ADMIN_API: &str = "/api/v1/admin";

/// The prefix of every agent API route, versioned as [`ADMIN_API`] is.
pub const AGENT_API: &str = "/api/v1/agent";

/// What the routes share.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    /// Whether the admin API and the web UI answer a client at any address.
    /// When it is off, they answer only `127.0.0.1` and `::1`.
    pub admin_allow_remote: bool,
    /// The folder of the web UI's files.
    pub ui_dir: PathBuf,
    pub content: content::Store,
}

/// The routes that the server answers. Serve them with
/// `into_make_service_with_connect_info::<SocketAddr>`, because the admin
/// API and the web UI read the client's address.
pub fn router(state: AppState) -> Router {
    let admin = Router::new()
        .route("/task-sequences", get(list_sequences).post(save_sequence))
        .route(
            "/task-sequences/{id}/versions/{version}",
            get(get_sequence_version),
        )
        .route("/content/{*name}", put(upload_content))
        .route("/pre-staged-records", get(list_records).post(create_record))
        .route("/pre-staged-records/{mac}", delete(delete_record))
        // A path under the admin API that names no route gets 404, not the
        // web UI's page.
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_from_loopback,
        ))
        .with_state(state.clone());
    let agent = Router::new()
        .route("/blobs/{sha256}", get(get_blob))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .with_state(state.clone());
    // A path that names no file, such as `/deployments`, gets the page, so
    // a link in the UI opens the app.
    let ui = ServeDir::new(&state.ui_dir).fallback(ServeFile::new(state.ui_dir.join("index.html")));
    let ui = Router::new()
        .fallback_service(ui)
        .layer(middleware::from_fn_with_state(state, admin_from_loopback));
    Router::new()
        .route("/health", get(health))
        .nest(ADMIN_API, admin)
        .nest(AGENT_API, agent)
        .merge(ui)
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

/// Refuses an admin API or web UI request from an address other than
/// `127.0.0.1` and `::1`, unless `admin_allow_remote` is on.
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

/// A JSON body with a status.
fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => (status, [(header::CONTENT_TYPE, "application/json")], text).into_response(),
        Err(error) => internal(&anyhow::Error::from(error)),
    }
}

fn internal(error: &anyhow::Error) -> Response {
    error!(error = format!("{error:#}"), "an API request failed");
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

/// The answer to an upload.
#[derive(Serialize)]
struct Uploaded {
    name: ContentRef,
    sha256: Sha256,
    size: u64,
}

/// `PUT /content/{name}`: stores the body in the content store, and names
/// it `name` in the content library. The name may hold `/`. Answers 201 with
/// [`Uploaded`].
///
/// A web page on another origin cannot send a `PUT` without a CORS
/// preflight, which the server does not allow, so a page that a browser on
/// the server opens cannot upload through the loopback address.
async fn upload_content(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Body,
) -> Response {
    let Ok(name) = name.parse::<ContentRef>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let uploaded = content::upload(
        &state.pool,
        &state.content,
        &name,
        body,
        OffsetDateTime::now_utc(),
    )
    .await;
    match uploaded {
        Ok(blob) => json(
            StatusCode::CREATED,
            &Uploaded {
                name,
                sha256: blob.sha256,
                size: blob.size,
            },
        ),
        Err(error) => internal(&error),
    }
}

/// `GET /blobs/{sha256}` on the agent API: the blob's bytes. Answers 404
/// when the store does not hold it, or when `sha256` is not 64 lowercase hex
/// digits. A `Range` header asks for part of it.
async fn get_blob(
    State(state): State<AppState>,
    Path(sha256): Path<String>,
    request: Request,
) -> Response {
    let Ok(sha256) = sha256.parse::<Sha256>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match ServeFile::new(state.content.path(&sha256))
        .try_call(request)
        .await
    {
        Ok(response) => response.into_response(),
        Err(error) => internal(&anyhow::Error::from(error).context("serve a blob")),
    }
}

/// A refusal of a pre-staged record, written as `{"refused": {"path",
/// "message"}}`.
fn refused(status: StatusCode, refusal: Refusal) -> Response {
    #[derive(Serialize)]
    struct Answer {
        refused: Refusal,
    }
    json(status, &Answer { refused: refusal })
}

/// `GET /pre-staged-records`: each record, by MAC address.
async fn list_records(State(state): State<AppState>) -> Response {
    match pre_staged::list(&state.pool).await {
        Ok(list) => json(StatusCode::OK, &list),
        Err(error) => internal(&error),
    }
}

/// `POST /pre-staged-records`: stores the record in the body. Answers 201
/// with the record as stored, 422 when it breaks a rule, or 409 when a
/// record for its MAC address exists. A body that is not marked
/// `application/json` gets 415, for the reason that [`save_sequence`] gives.
async fn create_record(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "a pre-staged record is sent with `Content-Type: application/json`",
        )
            .into_response();
    }
    let record = match pre_staged::parse(&body) {
        Ok(record) => record,
        Err(refusal) => return refused(StatusCode::UNPROCESSABLE_ENTITY, refusal),
    };
    match pre_staged::create(&state.pool, record).await {
        Ok(Created::Stored(record)) => json(StatusCode::CREATED, &record),
        Ok(Created::Refused(refusal)) => refused(StatusCode::UNPROCESSABLE_ENTITY, refusal),
        Ok(Created::Exists(mac)) => refused(
            StatusCode::CONFLICT,
            Refusal {
                path: "mac".to_owned(),
                message: format!("the server already holds a record for {mac}"),
            },
        ),
        Err(error) => internal(&error),
    }
}

/// `DELETE /pre-staged-records/{mac}`: deletes the record for the MAC
/// address, written in any form that [`MacAddress`] reads. Answers 204, or
/// 404 when the server holds no such record.
async fn delete_record(State(state): State<AppState>, Path(mac): Path<String>) -> Response {
    let Ok(mac) = mac.parse::<MacAddress>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match pre_staged::delete(&state.pool, mac).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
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
    const MAPPED_LOOPBACK: &str = "[::ffff:127.0.0.1]:50000";
    const REMOTE_V4: &str = "192.0.2.7:50000";
    const REMOTE_V6: &str = "[2001:db8::7]:50000";

    const INDEX: &str = "<!DOCTYPE html><title>deployarr</title>";
    const SCRIPT: &str = "export default function init() {}";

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
                // The folder does not exist. These tests read the admin API.
                ui_dir: dir.path().join("ui"),
                content: content::Store::open(dir.path()).unwrap(),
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

        /// Sends a request to `uri`, which holds the whole path, and returns
        /// the status and the body's bytes.
        async fn call(
            &self,
            method: Method,
            uri: &str,
            body: &[u8],
            from: &str,
        ) -> (StatusCode, Vec<u8>) {
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .body(Body::from(body.to_vec()))
                .unwrap();
            let client: SocketAddr = from.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, body.to_vec())
        }

        async fn upload(&self, name: &str, bytes: &[u8], from: &str) -> (StatusCode, Vec<u8>) {
            self.call(
                Method::PUT,
                &format!("{ADMIN_API}/content/{name}"),
                bytes,
                from,
            )
            .await
        }

        async fn blob(&self, sha256: &str, from: &str) -> (StatusCode, Vec<u8>) {
            self.call(
                Method::GET,
                &format!("{AGENT_API}/blobs/{sha256}"),
                b"",
                from,
            )
            .await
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
    async fn the_browser_and_the_server_report_the_same_findings() {
        let api = Api::new("http-same-findings", false).await;
        let mut with_warning: Value = serde_json::from_str(&with_restart_in_win_pe(
            &sequence_json("W11", "Windows 11", 1),
        ))
        .unwrap();
        // The server's catalog is empty, so an add-on step is a warning, and
        // the sample holds both severities.
        with_warning["root"]["children"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "step": {
                "meta": {
                    "id": "00000000-0000-4000-8000-000000000005",
                    "name": "Register",
                    "enabled": true,
                    "continue_on_error": false,
                },
                "run_in": "full_os",
                "action": { "add_on": {
                    "addon": "acme.autopilot",
                    "kind": "register",
                    "config_version": 1,
                    "config": {},
                } },
            } }));
        let samples = [
            with_restart_in_win_pe(&sequence_json("W11", "Windows 11", 1)),
            with_warning.to_string(),
            sequence_json("W11", "Windows 11", 1).replace("\"win_pe\"", "\"nowhere\""),
        ];

        let mut severities = Vec::new();
        for sample in samples {
            let (status, body) = api
                .send(Method::POST, "/task-sequences", &sample, LOOPBACK_V4)
                .await;
            let from_server = deployarr_ui::editor::read_save(status.as_u16(), &body).unwrap();
            let in_browser = deployarr_ui::editor::check(&sample).unwrap_err();

            assert_eq!(in_browser, from_server, "{sample}");
            assert_eq!(
                deployarr_ui::editor::check_findings(&sample),
                deployarr_ui::editor::shown(&from_server),
                "{sample}"
            );
            severities.push(
                deployarr_ui::editor::shown(&from_server)
                    .iter()
                    .map(deployarr_ui::editor::Shown::severity_text)
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(
            severities,
            [
                vec!["error", "error"],
                vec!["error", "error", "warning"],
                vec!["error"],
            ]
        );
        assert_eq!(api.get("/task-sequences").await.1, "[]");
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
            REMOTE_V4,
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
                REMOTE_V4,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, list) = api
            .send(Method::GET, "/task-sequences", "", REMOTE_V4)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert!(list.contains("W11"), "{list}");
    }

    #[tokio::test]
    async fn an_upload_names_its_blob_and_the_agent_api_serves_it_by_hash() {
        let api = Api::new("http-content", false).await;
        let script = b"Add-Content -Path $args[0] -Value 1";
        let sha256 = Sha256::of(script).to_string();

        let (status, answer) = api.upload("scripts/append.ps1", script, LOOPBACK_V4).await;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            serde_json::from_slice::<Value>(&answer).unwrap(),
            json!({ "name": "scripts/append.ps1", "sha256": sha256, "size": script.len() })
        );
        // The agent API answers every address.
        for from in [LOOPBACK_V4, REMOTE_V4, REMOTE_V6] {
            assert_eq!(
                api.blob(&sha256, from).await,
                (StatusCode::OK, script.to_vec()),
                "{from}"
            );
        }
        // A download resumes with a `Range` header.
        let mut request = Request::builder()
            .uri(format!("{AGENT_API}/blobs/{sha256}"))
            .header(header::RANGE, "bytes=4-")
            .body(Body::empty())
            .unwrap();
        let client: SocketAddr = REMOTE_V4.parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(client));
        let response = api.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body, script[4..]);
    }

    #[tokio::test]
    async fn the_agent_api_answers_not_found_for_a_hash_that_the_store_does_not_hold() {
        let api = Api::new("http-blob-missing", false).await;
        api.upload("a.txt", b"abc", LOOPBACK_V4).await;
        let held = Sha256::of(b"abc").to_string();
        let missing = Sha256::of(b"abd").to_string();

        for sha256 in [
            missing.as_str(),
            &held.to_uppercase(),
            &held[1..],
            "..",
            "%2e%2e%2fcontent%2fblobs",
        ] {
            let (status, body) = api.blob(sha256, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{sha256}");
            assert!(body.is_empty(), "{sha256}");
        }
        let (status, _) = api
            .call(Method::GET, &format!("{AGENT_API}/nothing"), b"", REMOTE_V4)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn an_upload_from_a_remote_client_is_refused_by_default() {
        let api = Api::new("http-content-remote", false).await;

        for from in [REMOTE_V4, REMOTE_V6] {
            let (status, _) = api.upload("a.txt", b"abc", from).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{from}");
        }
        let (status, _) = api.blob(&Sha256::of(b"abc").to_string(), LOOPBACK_V4).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let api = Api::new("http-content-remote-open", true).await;
        let (status, _) = api.upload("a.txt", b"abc", REMOTE_V4).await;
        assert_eq!(status, StatusCode::CREATED);
    }

    struct Ui {
        _dir: TestDir,
        router: Router,
    }

    impl Ui {
        async fn new(label: &str, admin_allow_remote: bool) -> Self {
            let dir = TestDir::create(label);
            let pool = db::open(dir.path()).await.unwrap();
            let ui_dir = dir.path().join("ui");
            std::fs::create_dir(&ui_dir).unwrap();
            std::fs::write(ui_dir.join("index.html"), INDEX).unwrap();
            std::fs::write(ui_dir.join("deployarr_ui.js"), SCRIPT).unwrap();
            let router = router(AppState {
                pool,
                admin_allow_remote,
                content: content::Store::open(dir.path()).unwrap(),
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
        let ui = Ui::new("http-ui-loopback", false).await;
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
        let ui = Ui::new("http-ui-fallback", false).await;
        for path in ["/deployments", "/task-sequences"] {
            let (status, _, body) = ui.get(path, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(body, INDEX, "{path}");
        }
    }

    #[tokio::test]
    async fn the_ui_refuses_a_client_at_another_address_by_default() {
        let ui = Ui::new("http-ui-remote", false).await;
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
        let ui = Ui::new("http-ui-remote-open", true).await;
        let (status, _, body) = ui.get("/", REMOTE_V4).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, INDEX);
    }

    #[tokio::test]
    async fn the_admin_api_keeps_its_paths_from_the_ui() {
        let ui = Ui::new("http-ui-admin-paths", false).await;
        let (status, _, body) = ui
            .get(&format!("{ADMIN_API}/task-sequences"), LOOPBACK_V4)
            .await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "[]"));
        for path in [
            format!("{ADMIN_API}/nothing"),
            format!("{ADMIN_API}/task-sequences/W11"),
        ] {
            let (status, _, body) = ui.get(&path, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert!(!body.contains(INDEX), "{path}");
            let (status, _, _) = ui.get(&path, REMOTE_V4).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
    }

    const RECORD: &str = r#"{"mac": "00-15-5d-01-02-03", "task_sequence": "W11",
        "variables": [{"name": "ComputerName", "value": {"scalar": "PC-042"}}]}"#;

    fn stored_record() -> Value {
        json!({
            "mac": "00:15:5D:01:02:03",
            "task_sequence": "W11",
            "variables": [{ "name": "ComputerName", "value": { "scalar": "PC-042" } }],
        })
    }

    impl Api {
        async fn with_sequence(label: &str) -> Self {
            let api = Self::new(label, false).await;
            let (status, _) = api.save(&sequence_json("W11", "Windows 11", 1)).await;
            assert_eq!(status, StatusCode::CREATED);
            api
        }

        async fn create_record(&self, record: &str) -> (StatusCode, Value) {
            let (status, body) = self
                .send(Method::POST, "/pre-staged-records", record, LOOPBACK_V4)
                .await;
            (status, serde_json::from_str(&body).unwrap())
        }

        async fn records(&self) -> Value {
            let (status, body) = self.get("/pre-staged-records").await;
            assert_eq!(status, StatusCode::OK);
            serde_json::from_str(&body).unwrap()
        }
    }

    #[tokio::test]
    async fn a_pre_staged_record_is_created_listed_and_deleted() {
        let api = Api::with_sequence("http-pre-staged").await;
        assert_eq!(api.records().await, json!([]));

        let (status, answer) = api.create_record(RECORD).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(answer, stored_record());
        let (status, _) = api
            .create_record(r#"{"mac": "00:15:5D:01:02:04", "task_sequence": "W11"}"#)
            .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            api.records().await,
            json!([
                stored_record(),
                { "mac": "00:15:5D:01:02:04", "task_sequence": "W11", "variables": [] },
            ])
        );

        let (status, _) = api
            .send(
                Method::DELETE,
                "/pre-staged-records/00-15-5d-01-02-04",
                "",
                LOOPBACK_V4,
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(api.records().await, json!([stored_record()]));
        for missing in ["00:15:5D:01:02:04", "not-a-mac", "00:00:00:00:00:00"] {
            let (status, _) = api
                .send(
                    Method::DELETE,
                    &format!("/pre-staged-records/{missing}"),
                    "",
                    LOOPBACK_V4,
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        }
        assert_eq!(api.records().await, json!([stored_record()]));
    }

    #[tokio::test]
    async fn a_second_record_for_one_mac_address_is_refused() {
        let api = Api::with_sequence("http-pre-staged-twice").await;
        api.create_record(RECORD).await;

        let (status, answer) = api
            .create_record(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#)
            .await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(answer["refused"]["path"], "mac");
        assert_eq!(api.records().await, json!([stored_record()]));
    }

    #[tokio::test]
    async fn a_record_whose_sequence_is_not_stored_is_refused() {
        let api = Api::with_sequence("http-pre-staged-no-sequence").await;

        let (status, answer) = api
            .create_record(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W10"}"#)
            .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["refused"]["path"], "task_sequence");
        assert!(
            answer["refused"]["message"]
                .as_str()
                .unwrap()
                .contains("W10"),
            "{answer}"
        );
        assert_eq!(api.records().await, json!([]));
    }

    #[tokio::test]
    async fn a_record_whose_mac_address_is_a_placeholder_is_refused() {
        let api = Api::with_sequence("http-pre-staged-placeholder").await;

        for mac in ["00:00:00:00:00:00", "FF-FF-FF-FF-FF-FF", " "] {
            let record = json!({ "mac": mac, "task_sequence": "W11" }).to_string();
            let (status, answer) = api.create_record(&record).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{mac:?}");
            assert_eq!(answer["refused"]["path"], "mac", "{mac:?}");
            assert!(
                answer["refused"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("placeholder"),
                "{answer}"
            );
        }
        assert_eq!(api.records().await, json!([]));
    }

    #[tokio::test]
    async fn a_record_that_does_not_parse_is_refused_with_its_path() {
        let api = Api::with_sequence("http-pre-staged-unreadable").await;

        for (record, path) in [
            (r#"{"mac": "00155D010203", "task_sequence": "W11"}"#, "mac"),
            (
                r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "w11"}"#,
                "task_sequence",
            ),
            (
                r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11",
                    "variables": [{"name": "_SMSTSInWinPE", "value": {"scalar": "x"}}]}"#,
                "variables[0].name",
            ),
            (
                r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11", "extra": 1}"#,
                "extra",
            ),
        ] {
            let (status, answer) = api.create_record(record).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{record}");
            assert_eq!(answer["refused"]["path"], path, "{record}");
        }
        assert_eq!(api.records().await, json!([]));
    }

    #[tokio::test]
    async fn a_record_needs_a_json_content_type() {
        let api = Api::with_sequence("http-pre-staged-content-type").await;

        let (status, _) = api
            .send_as(
                Method::POST,
                "/pre-staged-records",
                RECORD,
                LOOPBACK_V4,
                "text/plain",
            )
            .await;

        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(api.records().await, json!([]));
    }

    #[tokio::test]
    async fn the_pre_staged_routes_refuse_a_remote_client_by_default() {
        let api = Api::with_sequence("http-pre-staged-loopback").await;
        api.create_record(RECORD).await;

        for from in [REMOTE_V4, REMOTE_V6] {
            for (method, path, body) in [
                (Method::GET, "/pre-staged-records", ""),
                (Method::POST, "/pre-staged-records", RECORD),
                (Method::DELETE, "/pre-staged-records/00:15:5D:01:02:03", ""),
            ] {
                let (status, _) = api.send(method.clone(), path, body, from).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} from {from}");
            }
        }
        assert_eq!(api.records().await, json!([stored_record()]));
    }
}

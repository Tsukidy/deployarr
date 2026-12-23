//! The HTTPS listener and its routes.
//!
//! The admin API lives under [`ADMIN_API`]. The web UI answers every path
//! that no other route takes. Both answer only a client at `127.0.0.1` or
//! `::1`, unless the config's `admin_allow_remote` is on. The agent API lives
//! under [`AGENT_API`] and answers every address. Its routes under a
//! deployment need the deployment's credential.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, FromRequest, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum_server::tls_rustls::RustlsConfig;
use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{
    Credential, DeploymentResult, EventBatch, RegisterAnswer, Registration,
};
use deployarr_core::save::{self, CheckInputs, Checked, SaveAnswer};
use deployarr_core::sequence::TaskSequenceId;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use rustls::ServerConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tower_http::services::{ServeDir, ServeFile};
use tracing::error;

use crate::content::{self, Sha256};
use crate::deployments::{self, Outcome};
use crate::pki::{self, Pki};
use crate::pre_staged::{self, Created, MacAddress, Refusal};
use crate::reports::{self, Ended};
use crate::sequences;

/// The prefix of every admin API route. The `v1` changes only when a route
/// changes in a way that breaks a client.
pub const ADMIN_API: &str = "/api/v1/admin";

/// The prefix of every agent API route, versioned as [`ADMIN_API`] is.
pub const AGENT_API: &str = "/api/v1/agent";

/// The largest final log that the agent API takes, in bytes. A larger one
/// gets 413.
pub const LOG_LIMIT: usize = 32 * 1024 * 1024;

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
    /// The one source of the save check's inputs: the catalog, the images,
    /// and the readiness defaults. The save route, the planning of a
    /// deployment, and `GET /check-inputs` all read them here.
    pub check_inputs: Arc<CheckInputs>,
}

/// The routes that the server answers. Serve them with
/// `into_make_service_with_connect_info::<SocketAddr>`, because the admin
/// API and the web UI read the client's address.
pub fn router(state: AppState) -> Router {
    let admin = Router::new()
        .route("/task-sequences", get(list_sequences).post(save_sequence))
        .route("/check-inputs", get(get_check_inputs))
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
        .route("/registrations", post(register))
        .route("/deployments/{id}/blobs/{sha256}", get(get_blob))
        .route("/deployments/{id}/events", post(post_events))
        .route("/deployments/{id}/heartbeat", post(post_heartbeat))
        .route("/deployments/{id}/result", put(put_result))
        .route("/deployments/{id}/log", put(put_log))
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
    let inputs = &state.check_inputs;
    let checked = save::check(&body, &inputs.catalog, &inputs.images, &inputs.readiness);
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

/// `GET /check-inputs`: the catalog, the images, and the readiness defaults
/// that the save check reads, as [`CheckInputs`]. The web UI's editor checks
/// a sequence in the browser with them.
async fn get_check_inputs(State(state): State<AppState>) -> Response {
    json(StatusCode::OK, &*state.check_inputs)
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

/// `POST /registrations` on the agent API: registers the PC whose identity
/// facts the body holds, as [`deployments::register`] says. Answers 201
/// with a new deployment, 200 with the PC's running deployment and a new
/// credential while its agent has made no call, 409 with the running
/// deployment's ID and no credential after that call, 201 with a new Failed
/// deployment, 200 with the PC's latest Failed deployment when the plan
/// failed the same way from the same inputs, 404 with no match, 409 when
/// records match more than one MAC address or the PCs of more than one
/// running deployment reported the matched one, or 422 when the body
/// does not parse.
///
/// A body that is not marked `application/json` gets 415. A web page on
/// another origin cannot send that content type without a CORS preflight,
/// so a page cannot register a PC and replace its credential.
async fn register(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "a registration is sent with `Content-Type: application/json`",
        )
            .into_response();
    }
    let registration = match parse_json::<Registration>(&body) {
        Ok(registration) => registration,
        Err((path, message)) => {
            return json(
                StatusCode::UNPROCESSABLE_ENTITY,
                &RegisterAnswer::Unreadable { path, message },
            );
        }
    };
    let outcome = deployments::register(
        &state.pool,
        &state.check_inputs,
        &registration.identity,
        OffsetDateTime::now_utc(),
    )
    .await;
    let (status, answer) = match outcome {
        Ok(Outcome::Created(registered)) => {
            (StatusCode::CREATED, RegisterAnswer::Registered(registered))
        }
        Ok(Outcome::Resumed(registered)) => {
            (StatusCode::OK, RegisterAnswer::Registered(registered))
        }
        Ok(Outcome::Running(deployment_id)) => (
            StatusCode::CONFLICT,
            RegisterAnswer::Running { deployment_id },
        ),
        Ok(Outcome::Failed(failed)) => (StatusCode::CREATED, RegisterAnswer::Failed(failed)),
        Ok(Outcome::FailedAgain(failed)) => (StatusCode::OK, RegisterAnswer::Failed(failed)),
        Ok(Outcome::NoMatch) => (StatusCode::NOT_FOUND, RegisterAnswer::NoMatch),
        Ok(Outcome::Ambiguous(macs)) => (
            StatusCode::CONFLICT,
            RegisterAnswer::Ambiguous {
                macs: macs.iter().map(ToString::to_string).collect(),
            },
        ),
        Err(error) => return internal(&error),
    };
    json(status, &answer)
}

/// Parses the JSON `body` as a `T`. An error gives the path of the field
/// that does not parse, such as `identity[0].kind`, and the message.
fn parse_json<T: DeserializeOwned>(body: &str) -> Result<T, (String, String)> {
    let mut deserializer = serde_json::Deserializer::from_str(body);
    serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| (error.path().to_string(), error.inner().to_string()))
        .and_then(|value: T| {
            deserializer
                .end()
                .map(|()| value)
                .map_err(|error| (".".to_owned(), error.to_string()))
        })
}

/// The credential in an `Authorization: Bearer <credential>` header, or
/// `None` when the request has no such header.
fn bearer(headers: &HeaderMap) -> Option<Credential> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, credential) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    credential.trim().parse().ok()
}

/// The answer to a call on a deployment's route without its credential.
fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        "the call needs the deployment's credential",
    )
        .into_response()
}

/// The deployment whose ID is `id`, when the request holds its credential.
/// Otherwise the response to send: 401, whether or not the server holds the
/// deployment.
async fn authorized(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
) -> Result<uuid::Uuid, Response> {
    let (Some(credential), Ok(id)) = (bearer(headers), uuid::Uuid::try_parse(id)) else {
        return Err(unauthorized());
    };
    match deployments::authorize(&state.pool, id, &credential).await {
        Ok(true) => Ok(id),
        Ok(false) => Err(unauthorized()),
        Err(error) => Err(internal(&error)),
    }
}

/// `GET /deployments/{id}/blobs/{sha256}` on the agent API: the blob's
/// bytes. Answers 401 without the deployment's credential, whether the
/// deployment exists or not. Answers 404 when the deployment's manifest
/// holds no blob with `sha256`, or when `sha256` is not 64 lowercase hex
/// digits. A `Range` header asks for part of it.
async fn get_blob(
    State(state): State<AppState>,
    Path((id, sha256)): Path<(String, String)>,
    request: Request,
) -> Response {
    let id = match authorized(&state, request.headers(), &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Ok(sha256) = sha256.parse::<Sha256>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match deployments::holds_blob(&state.pool, id, &sha256).await {
        Ok(true) => {}
        Ok(false) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return internal(&error),
    }
    match ServeFile::new(state.content.path(&sha256))
        .try_call(request)
        .await
    {
        Ok(response) => response.into_response(),
        Err(error) => internal(&anyhow::Error::from(error).context("serve a blob")),
    }
}

/// A body that does not parse, written as `{"unreadable": {"path",
/// "message"}}`, with status 422.
fn unreadable(path: String, message: String) -> Response {
    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Answer {
        Unreadable { path: String, message: String },
    }
    json(
        StatusCode::UNPROCESSABLE_ENTITY,
        &Answer::Unreadable { path, message },
    )
}

/// The answer to a body that is not marked `application/json`.
fn not_json(what: &str) -> Response {
    (
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        format!("{what} is sent with `Content-Type: application/json`"),
    )
        .into_response()
}

/// `POST /deployments/{id}/events` on the agent API: stores each event of
/// the [`EventBatch`] in the body whose number the deployment has not
/// stored yet. Answers 204, 401 without the deployment's credential, 415
/// when the body is not marked `application/json`, or 422 when it does not
/// parse or a number is above `i64::MAX`.
async fn post_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let id = match authorized(&state, request.headers(), &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    if !is_json(request.headers()) {
        return not_json("an event batch");
    }
    let body = match String::from_request(request, &state).await {
        Ok(body) => body,
        Err(rejection) => return rejection.into_response(),
    };
    let batch = match parse_json::<EventBatch>(&body) {
        Ok(batch) => batch,
        Err((path, message)) => return unreadable(path, message),
    };
    if let Some(index) = batch
        .events
        .iter()
        .position(|event| i64::try_from(event.number).is_err())
    {
        return unreadable(
            format!("events[{index}].number"),
            format!("an event's number is at most {}", i64::MAX),
        );
    }
    match reports::record_events(&state.pool, id, &batch.events, OffsetDateTime::now_utc()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => internal(&error),
    }
}

/// `POST /deployments/{id}/heartbeat` on the agent API: records the time of
/// the deployment's last heartbeat. Answers 204, or 401 without the
/// deployment's credential.
async fn post_heartbeat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let id = match authorized(&state, &headers, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match reports::heartbeat(&state.pool, id, OffsetDateTime::now_utc()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => internal(&error),
    }
}

/// `PUT /deployments/{id}/result` on the agent API: records the
/// [`DeploymentResult`] in the body as the deployment's final state.
/// Answers 204 when the deployment was running or had already ended with
/// the same result, and 409 with the stored result when it had ended with
/// another, which stays. Answers 401 without the deployment's credential,
/// 415 when the body is not marked `application/json`, or 422 when it does
/// not parse.
async fn put_result(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let id = match authorized(&state, request.headers(), &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    if !is_json(request.headers()) {
        return not_json("a result");
    }
    let body = match String::from_request(request, &state).await {
        Ok(body) => body,
        Err(rejection) => return rejection.into_response(),
    };
    let result = match parse_json::<DeploymentResult>(&body) {
        Ok(result) => result,
        Err((path, message)) => return unreadable(path, message),
    };
    match reports::end(&state.pool, id, &result).await {
        Ok(Ended::Now | Ended::Already) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ended::Otherwise(stored)) => json(StatusCode::CONFLICT, &stored),
        Err(error) => internal(&error),
    }
}

/// `PUT /deployments/{id}/log` on the agent API: stores the body as the
/// deployment's final CMTrace log, in place of any earlier one. Answers 204,
/// 401 without the deployment's credential, or 413 when the body is larger
/// than [`LOG_LIMIT`].
///
/// It checks the credential before it reads the body, so a client without
/// the credential cannot make the server hold a log in memory.
async fn put_log(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let id = match authorized(&state, request.headers(), &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let log = match Limited::new(request.into_body(), LOG_LIMIT).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) if error.is::<LengthLimitError>() => {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        }
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    match reports::store_log(&state.pool, id, &log, OffsetDateTime::now_utc()).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => internal(&error),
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
    use crate::testing::{TestDir, script_sequence_json, sequence_json};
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
        pool: SqlitePool,
        store: content::Store,
    }

    impl Api {
        async fn new(label: &str, admin_allow_remote: bool) -> Self {
            Self::with_inputs(label, admin_allow_remote, CheckInputs::default()).await
        }

        /// An API whose save check and planning read `check_inputs`.
        async fn with_inputs(
            label: &str,
            admin_allow_remote: bool,
            check_inputs: CheckInputs,
        ) -> Self {
            let dir = TestDir::create(label);
            let pool = db::open(dir.path()).await.unwrap();
            let store = content::Store::open(dir.path()).unwrap();
            let router = router(AppState {
                pool: pool.clone(),
                admin_allow_remote,
                // The folder does not exist. These tests read the admin API.
                ui_dir: dir.path().join("ui"),
                content: store.clone(),
                check_inputs: Arc::new(check_inputs),
            });
            Self {
                _dir: dir,
                router,
                pool,
                store,
            }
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

    /// Inputs with the image that `with_restart_in_win_pe` names.
    fn inputs_with_one_image() -> CheckInputs {
        let mut inputs = CheckInputs::default();
        inputs.images.insert(
            "win11-24h2-pro-x64".parse().unwrap(),
            deployarr_core::image::ImageFacts {
                installation_type: deployarr_core::image::InstallationType::Client,
                build: 26100,
            },
        );
        inputs
    }

    #[tokio::test]
    async fn the_check_inputs_route_answers_the_server_s_inputs() {
        let api = Api::with_inputs("http-check-inputs", false, inputs_with_one_image()).await;

        let (status, body) = api.get("/check-inputs").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<CheckInputs>(&body).unwrap(),
            inputs_with_one_image()
        );
        let written: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            written["images"],
            json!({ "win11-24h2-pro-x64": { "installation_type": "client", "build": 26100 } })
        );
        for from in [REMOTE_V4, REMOTE_V6] {
            let (status, _) = api.send(Method::GET, "/check-inputs", "", from).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{from}");
        }
    }

    #[tokio::test]
    async fn the_browser_and_the_server_report_the_same_findings() {
        let api = Api::with_inputs("http-same-findings", false, inputs_with_one_image()).await;
        // The browser checks with the inputs that the route answers.
        let (status, body) = api.get("/check-inputs").await;
        let inputs = deployarr_ui::editor::read_check_inputs(status.as_u16(), &body).unwrap();
        assert_eq!(inputs, inputs_with_one_image());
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
        for sample in &samples {
            let (status, body) = api
                .send(Method::POST, "/task-sequences", sample, LOOPBACK_V4)
                .await;
            let from_server = deployarr_ui::editor::read_save(status.as_u16(), &body).unwrap();
            let in_browser = deployarr_ui::editor::check(sample, &inputs).unwrap_err();

            assert_eq!(in_browser, from_server, "{sample}");
            assert_eq!(
                deployarr_ui::editor::check_findings(sample, &inputs),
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
        // The server holds the image that the last step names, so only the
        // restart before the partition is an error.
        assert_eq!(
            severities,
            [vec!["error"], vec!["error", "warning"], vec!["error"]]
        );
        // With empty inputs, the image is unknown too, so a browser that
        // checked with empty literals would report other findings.
        assert_ne!(
            deployarr_ui::editor::check_findings(&samples[0], &CheckInputs::default()),
            deployarr_ui::editor::check_findings(&samples[0], &inputs),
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
    async fn an_upload_names_its_blob_in_the_content_library() {
        let api = Api::new("http-content", false).await;
        let script = b"Add-Content -Path $args[0] -Value 1";
        let sha256 = content::sha256_of(script);

        let (status, answer) = api.upload("scripts/append.ps1", script, LOOPBACK_V4).await;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            serde_json::from_slice::<Value>(&answer).unwrap(),
            json!({ "name": "scripts/append.ps1", "sha256": sha256.to_string(), "size": script.len() })
        );
        assert_eq!(std::fs::read(api.store.path(&sha256)).unwrap(), script);
    }

    #[tokio::test]
    async fn an_upload_from_a_remote_client_is_refused_by_default() {
        let api = Api::new("http-content-remote", false).await;

        for from in [REMOTE_V4, REMOTE_V6] {
            let (status, _) = api.upload("a.txt", b"abc", from).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{from}");
        }
        assert!(!api.store.path(&content::sha256_of(b"abc")).exists());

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
                check_inputs: Arc::new(CheckInputs::default()),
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

    const APPEND: &[u8] = b"Add-Content -Path $args[0] -Value 1";
    const PC_MAC: &str = "00:15:5D:01:02:03";
    const OTHER_MAC: &str = "00:15:5D:0A:0B:0C";

    /// A registration with these MAC addresses.
    fn registration(macs: &[&str]) -> String {
        let identity: Vec<Value> = macs
            .iter()
            .map(|mac| json!({ "kind": "mac", "value": mac }))
            .collect();
        json!({ "identity": identity }).to_string()
    }

    /// The variable `name` in an answer's `variables`, as `(value, source)`.
    fn var<'a>(registered: &'a Value, name: &str) -> (&'a Value, &'a Value) {
        let var = registered["variables"]["vars"]
            .as_array()
            .unwrap()
            .iter()
            .find(|var| var["name"] == name)
            .unwrap_or_else(|| panic!("no variable {name} in {registered}"));
        (&var["value"], &var["source"])
    }

    impl Api {
        /// Saves the sequence `W11` with one script step and these
        /// defaults, uploads its script, and stores a record for `PC_MAC`
        /// with these variables.
        async fn with_record(label: &str, default_vars: &str, variables: Value) -> Self {
            let api = Self::new(label, false).await;
            let (status, answer) = api.save(&script_sequence_json("W11", default_vars)).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            let (status, _) = api.upload("scripts/append.ps1", APPEND, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::CREATED);
            let record = json!({ "mac": PC_MAC, "task_sequence": "W11", "variables": variables });
            let (status, answer) = api.create_record(&record.to_string()).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            api
        }

        /// Sends a request from a remote address, because the agent API
        /// answers every address, and returns the status and the body.
        async fn agent(&self, request: Request) -> (StatusCode, Vec<u8>) {
            let (status, _, body) = self.agent_from(request, REMOTE_V4).await;
            (status, body)
        }

        /// Sends a request from `from` and returns the status, the headers,
        /// and the body.
        async fn agent_from(
            &self,
            mut request: Request,
            from: &str,
        ) -> (StatusCode, HeaderMap, Vec<u8>) {
            let client: SocketAddr = from.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let headers = response.headers().clone();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, headers, body.to_vec())
        }

        async fn register_body(&self, body: &str, content_type: &str) -> (StatusCode, Value) {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("{AGENT_API}/registrations"))
                .header(header::CONTENT_TYPE, content_type)
                .body(Body::from(body.to_owned()))
                .unwrap();
            let (status, body) = self.agent(request).await;
            let answer = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, answer)
        }

        async fn register(&self, macs: &[&str]) -> (StatusCode, Value) {
            self.register_body(&registration(macs), "application/json")
                .await
        }

        /// Registers, expects a new running deployment, and returns the
        /// `registered` answer.
        async fn registered(&self, macs: &[&str]) -> Value {
            let (status, answer) = self.register(macs).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            answer["registered"].clone()
        }

        async fn blob_of(
            &self,
            deployment: &Value,
            sha256: &str,
            authorization: Option<&str>,
        ) -> (StatusCode, Vec<u8>) {
            self.blob_from(deployment, sha256, authorization, REMOTE_V4)
                .await
        }

        /// Asks for a deployment's blob from the client address `from`.
        async fn blob_from(
            &self,
            deployment: &Value,
            sha256: &str,
            authorization: Option<&str>,
            from: &str,
        ) -> (StatusCode, Vec<u8>) {
            let id = deployment.as_str().unwrap();
            let mut request =
                Request::builder().uri(format!("{AGENT_API}/deployments/{id}/blobs/{sha256}"));
            if let Some(authorization) = authorization {
                request = request.header(header::AUTHORIZATION, authorization);
            }
            let (status, _, body) = self
                .agent_from(request.body(Body::empty()).unwrap(), from)
                .await;
            (status, body)
        }

        /// Each stored deployment as `(id, mac, state)`.
        async fn deployments(&self) -> Vec<(String, String, String)> {
            sqlx::query_as("SELECT id, mac, state FROM deployments ORDER BY created_at, id")
                .fetch_all(&self.pool)
                .await
                .unwrap()
        }
    }

    fn bearer_of(registered: &Value) -> String {
        format!("Bearer {}", registered["credential"].as_str().unwrap())
    }

    #[tokio::test]
    async fn a_matching_registration_creates_a_deployment_on_the_latest_version() {
        let api = Api::with_record(
            "http-register",
            r#"[{"name": "TimeZone", "value": "UTC"}]"#,
            json!([{ "name": "ComputerName", "value": { "scalar": "PC-042" } }]),
        )
        .await;
        // A second save makes version 2, which the deployment pins.
        api.save(&script_sequence_json(
            "W11",
            r#"[{"name": "TimeZone", "value": "UTC"}]"#,
        ))
        .await;

        let registered = api
            .registered(&["00:00:00:00:00:00", "00-15-5d-01-02-03"])
            .await;

        let id = registered["deployment_id"].as_str().unwrap();
        let uuid = uuid::Uuid::try_parse(id).unwrap();
        assert_eq!(uuid.get_version_num(), 4);
        assert_eq!(registered["program"]["sequence_id"], "W11");
        assert_eq!(registered["program"]["sequence_version"], 2);
        assert_eq!(
            var(&registered, "ComputerName"),
            (
                &json!({ "scalar": "PC-042" }),
                &json!({ "lookup": "pre_staged" })
            )
        );
        assert_eq!(
            var(&registered, "TimeZone"),
            (&json!({ "scalar": "UTC" }), &json!("sequence_default"))
        );
        assert_eq!(
            registered["manifest"],
            json!([{
                "content": "scripts/append.ps1",
                "sha256": content::sha256_of(APPEND).to_string(),
                "size": APPEND.len(),
            }])
        );
        let credential = registered["credential"].as_str().unwrap();
        assert!(credential.parse::<Credential>().is_ok(), "{credential}");
        // The answer parses as the type that the agent reads.
        let answer: RegisterAnswer =
            serde_json::from_value(json!({ "registered": registered })).unwrap();
        assert!(matches!(answer, RegisterAnswer::Registered(_)));

        let (mac, authority, version): (String, String, i64) =
            sqlx::query_as("SELECT mac, authority, sequence_version FROM deployments WHERE id = ?")
                .bind(id)
                .fetch_one(&api.pool)
                .await
                .unwrap();
        assert_eq!((mac.as_str(), version), (PC_MAC, 2));
        // The wipe authority holds the usable MAC addresses, and not the
        // placeholder.
        assert_eq!(
            serde_json::from_str::<Value>(&authority).unwrap(),
            json!({ "pre_staged_match": { "facts": [
                { "kind": "mac", "value": "00-15-5d-01-02-03" },
            ] } })
        );
    }

    #[tokio::test]
    async fn the_server_stores_only_the_credentials_hash() {
        let api = Api::with_record("http-register-hash", "[]", json!([])).await;

        let registered = api.registered(&[PC_MAC]).await;

        let credential = registered["credential"].as_str().unwrap();
        let stored: String = sqlx::query_scalar("SELECT credential_sha256 FROM deployments")
            .fetch_one(&api.pool)
            .await
            .unwrap();
        assert_eq!(
            stored,
            content::sha256_of(credential.as_bytes()).to_string()
        );
        // No column of any deployment holds the credential.
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT id || mac || authority || sequence_id || state || coalesce(program, '') \
             || variables || credential_sha256 FROM deployments",
        )
        .fetch_all(&api.pool)
        .await
        .unwrap();
        assert!(rows.iter().all(|row| !row.contains(credential)));
    }

    #[tokio::test]
    async fn a_registration_whose_mac_addresses_are_all_placeholders_gets_no_match() {
        let api = Api::with_record("http-register-placeholder", "[]", json!([])).await;

        let (status, answer) = api
            .register(&["00:00:00:00:00:00", "FF-FF-FF-FF-FF-FF", "  ", ""])
            .await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(answer, json!("no_match"));
        assert_eq!(api.deployments().await, []);
    }

    #[tokio::test]
    async fn a_pc_that_matches_no_record_gets_no_match() {
        let api = Api::with_record("http-register-no-match", "[]", json!([])).await;

        for macs in [&[OTHER_MAC][..], &["not a mac"], &[]] {
            let (status, answer) = api.register(macs).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{macs:?}");
            assert_eq!(answer, json!("no_match"), "{macs:?}");
        }
        // A fact of another kind does not match a pre-staged record.
        let (status, _) = api
            .register_body(
                &json!({ "identity": [{ "kind": "system_serial", "value": PC_MAC }] }).to_string(),
                "application/json",
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(api.deployments().await, []);
    }

    #[tokio::test]
    async fn a_records_variable_keeps_its_value_over_a_sequence_default() {
        let api = Api::with_record(
            "http-register-record-wins",
            r#"[{"name": "ComputerName", "value": "DEFAULT-PC"},
                {"name": "Label", "value": "%ComputerName%-x"}]"#,
            json!([{ "name": "ComputerName", "value": { "scalar": "PC-042" } }]),
        )
        .await;

        let registered = api.registered(&[PC_MAC]).await;

        assert_eq!(
            var(&registered, "ComputerName"),
            (
                &json!({ "scalar": "PC-042" }),
                &json!({ "lookup": "pre_staged" })
            )
        );
        assert_eq!(
            var(&registered, "Label"),
            (&json!({ "scalar": "PC-042-x" }), &json!("sequence_default"))
        );
    }

    #[tokio::test]
    async fn an_upload_after_registration_leaves_the_manifest_unchanged() {
        let api = Api::with_record("http-register-frozen", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let first = content::sha256_of(APPEND).to_string();

        let changed = b"Add-Content -Path $args[0] -Value 2";
        let (status, _) = api.upload("scripts/append.ps1", changed, LOOPBACK_V4).await;
        assert_eq!(status, StatusCode::CREATED);

        // The registration sent again answers the stored manifest.
        let (status, again) = api.register(&[PC_MAC]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["registered"]["manifest"], registered["manifest"]);
        assert_eq!(again["registered"]["manifest"][0]["sha256"], first);
        let bearer = bearer_of(&again["registered"]);
        let id = &registered["deployment_id"];
        assert_eq!(
            api.blob_of(id, &first, Some(&bearer)).await,
            (StatusCode::OK, APPEND.to_vec())
        );
        // The new blob is not in the deployment's manifest.
        let (status, _) = api
            .blob_of(id, &content::sha256_of(changed).to_string(), Some(&bearer))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_default_that_fails_stores_the_deployment_as_failed() {
        let api = Api::with_record(
            "http-register-failed",
            r#"[{"name": "Label", "value": "%Undefined%"}]"#,
            json!([{ "name": "ComputerName", "value": { "scalar": "PC-042" } }]),
        )
        .await;

        let (status, answer) = api.register(&[PC_MAC]).await;

        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let failed = &answer["failed"];
        let expected = "default_vars[0]: `%Undefined%` names no variable that is set at this point, and a sequence default does not read the server's environment";
        assert_eq!(failed["error"], expected);
        let id = failed["deployment_id"].as_str().unwrap();
        let (state, error, program): (String, String, Option<String>) =
            sqlx::query_as("SELECT state, error, program FROM deployments WHERE id = ?")
                .bind(id)
                .fetch_one(&api.pool)
                .await
                .unwrap();
        assert_eq!(
            (state.as_str(), error.as_str(), program),
            ("failed", expected, None)
        );
        // Registrations that fail the same way from the same inputs answer
        // that deployment and store nothing.
        for _ in 0..4 {
            let (status, again) = api.register(&[PC_MAC]).await;
            assert_eq!(status, StatusCode::OK, "{again}");
            assert_eq!(again["failed"], *failed);
        }
        assert_eq!(
            api.deployments().await,
            [(id.to_owned(), PC_MAC.to_owned(), "failed".to_owned())]
        );
    }

    /// The error of a registration whose sequence names `name`, which the
    /// content library does not hold.
    fn missing(name: &str) -> String {
        format!("the content library holds no file named `{name}`, which a step names")
    }

    impl Api {
        /// Registers, expects a new Failed deployment, and returns the
        /// `failed` answer.
        async fn failed(&self, macs: &[&str]) -> Value {
            let (status, answer) = self.register(macs).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            answer["failed"].clone()
        }

        /// Each stored deployment as `(id, sequence_id, sequence_version,
        /// state)`.
        async fn pinned(&self) -> Vec<(String, String, i64, String)> {
            sqlx::query_as(
                "SELECT id, sequence_id, sequence_version, state FROM deployments \
                 ORDER BY rowid",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }
    }

    #[tokio::test]
    async fn a_repeated_failing_registration_stores_one_failed_deployment() {
        let api = Api::new("http-register-failed-again", false).await;
        api.save(&script_sequence_json("W11", "[]")).await;
        let record = json!({ "mac": PC_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;

        let failed = api.failed(&[PC_MAC]).await;
        assert_eq!(failed["error"], missing("scripts/append.ps1"));
        for _ in 0..4 {
            let (status, again) = api.register(&[PC_MAC]).await;
            assert_eq!(status, StatusCode::OK, "{again}");
            assert_eq!(again, json!({ "failed": failed }));
        }
        let id = failed["deployment_id"].as_str().unwrap();
        assert_eq!(
            api.deployments().await,
            [(id.to_owned(), PC_MAC.to_owned(), "failed".to_owned())]
        );

        // The upload of the missing content takes effect at once.
        api.upload("scripts/append.ps1", APPEND, LOOPBACK_V4).await;
        let registered = api.registered(&[PC_MAC]).await;
        assert_ne!(registered["deployment_id"], failed["deployment_id"]);
        assert_eq!(api.deployments().await.len(), 2);
    }

    #[tokio::test]
    async fn a_new_sequence_version_that_still_fails_stores_a_new_failed_deployment() {
        let api = Api::new("http-register-failed-version", false).await;
        api.save(&script_sequence_json("W11", "[]")).await;
        let record = json!({ "mac": PC_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;
        let first = api.failed(&[PC_MAC]).await;

        api.save(&script_sequence_json("W11", "[]")).await;
        let second = api.failed(&[PC_MAC]).await;

        assert_ne!(second["deployment_id"], first["deployment_id"]);
        assert_eq!(second["error"], first["error"]);
        let pinned: Vec<(String, i64)> = api
            .pinned()
            .await
            .into_iter()
            .map(|(id, _, version, _)| (id, version))
            .collect();
        assert_eq!(
            pinned,
            [
                (first["deployment_id"].as_str().unwrap().to_owned(), 1),
                (second["deployment_id"].as_str().unwrap().to_owned(), 2),
            ]
        );
        // The next registration answers the deployment that pins version 2.
        let (status, again) = api.register(&[PC_MAC]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["failed"], second);
    }

    #[tokio::test]
    async fn a_failure_with_another_error_stores_a_new_failed_deployment() {
        let api = Api::new("http-register-failed-error", false).await;
        // The sequence names two scripts, and the content library holds
        // neither, so the error names the first.
        let mut document: Value = serde_json::from_str(&script_sequence_json("W11", "[]")).unwrap();
        let mut second = document["root"]["children"][0].clone();
        second["step"]["meta"]["id"] = json!("00000000-0000-4000-8000-000000000003");
        second["step"]["action"]["run_powershell"]["script"] = json!("scripts/second.ps1");
        document["root"]["children"]
            .as_array_mut()
            .unwrap()
            .push(second);
        let (status, answer) = api.save(&document.to_string()).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let record = json!({ "mac": PC_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;
        let first = api.failed(&[PC_MAC]).await;
        assert_eq!(first["error"], missing("scripts/append.ps1"));

        api.upload("scripts/append.ps1", APPEND, LOOPBACK_V4).await;
        let again = api.failed(&[PC_MAC]).await;

        assert_eq!(again["error"], missing("scripts/second.ps1"));
        assert_ne!(again["deployment_id"], first["deployment_id"]);
        assert_eq!(api.deployments().await.len(), 2);
    }

    #[tokio::test]
    async fn a_record_made_again_with_other_inputs_stores_a_new_failed_deployment() {
        let api = Api::new("http-register-failed-record", false).await;
        api.save(&script_sequence_json("W11", "[]")).await;
        api.save(&script_sequence_json("W10", "[]")).await;
        let record = |sequence: &str, name: &str| {
            json!({
                "mac": PC_MAC,
                "task_sequence": sequence,
                "variables": [{ "name": "ComputerName", "value": { "scalar": name } }],
            })
            .to_string()
        };
        let delete = async || {
            let (status, _) = api
                .send(
                    Method::DELETE,
                    &format!("/pre-staged-records/{PC_MAC}"),
                    "",
                    LOOPBACK_V4,
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        };
        api.create_record(&record("W11", "PC-042")).await;
        let first = api.failed(&[PC_MAC]).await;

        // A changed variable.
        delete().await;
        api.create_record(&record("W11", "PC-043")).await;
        let changed = api.failed(&[PC_MAC]).await;

        // Another task sequence that fails with the same error, at the same
        // version.
        delete().await;
        api.create_record(&record("W10", "PC-043")).await;
        let other = api.failed(&[PC_MAC]).await;

        assert_eq!(first["error"], changed["error"]);
        assert_eq!(changed["error"], other["error"]);
        let ids: std::collections::BTreeSet<&str> = [&first, &changed, &other]
            .into_iter()
            .map(|failed| failed["deployment_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 3);
        let sequences: Vec<(String, i64)> = api
            .pinned()
            .await
            .into_iter()
            .map(|(_, sequence, version, _)| (sequence, version))
            .collect();
        assert_eq!(
            sequences,
            [("W11".into(), 1), ("W11".into(), 1), ("W10".into(), 1)]
        );
    }

    #[tokio::test]
    async fn content_that_the_library_does_not_hold_stores_the_deployment_as_failed() {
        let api = Api::new("http-register-no-content", false).await;
        api.save(&script_sequence_json("W11", "[]")).await;
        let record = json!({ "mac": PC_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;

        let (status, answer) = api.register(&[PC_MAC]).await;

        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let error = answer["failed"]["error"].as_str().unwrap();
        assert!(error.contains("`scripts/append.ps1`"), "{error}");
    }

    #[tokio::test]
    async fn a_registration_sent_twice_leaves_one_running_deployment() {
        let api = Api::with_record("http-register-twice", "[]", json!([])).await;
        let first = api.registered(&[PC_MAC]).await;

        let (status, answer) = api.register(&[PC_MAC]).await;

        assert_eq!(status, StatusCode::OK);
        let second = &answer["registered"];
        assert_eq!(second["deployment_id"], first["deployment_id"]);
        assert_eq!(second["program"], first["program"]);
        assert_eq!(second["variables"], first["variables"]);
        assert_ne!(second["credential"], first["credential"]);
        let id = first["deployment_id"].as_str().unwrap();
        assert_eq!(
            api.deployments().await,
            [(id.to_owned(), PC_MAC.to_owned(), "running".to_owned())]
        );
        // The new credential replaces the old one.
        let sha256 = content::sha256_of(APPEND).to_string();
        let id = &first["deployment_id"];
        let (status, _) = api.blob_of(id, &sha256, Some(&bearer_of(&first))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = api.blob_of(id, &sha256, Some(&bearer_of(second))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_registration_after_the_agents_first_call_gets_no_credential() {
        let api = Api::with_record("http-register-after-call", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = &registered["deployment_id"];
        let sha256 = content::sha256_of(APPEND).to_string();
        let bearer = bearer_of(&registered);
        let (status, _) = api.blob_of(id, &sha256, Some(&bearer)).await;
        assert_eq!(status, StatusCode::OK);

        let (status, answer) = api.register(&[PC_MAC]).await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(answer, json!({ "running": { "deployment_id": id } }));
        // The agent's credential keeps working.
        let (status, _) = api.blob_of(id, &sha256, Some(&bearer)).await;
        assert_eq!(status, StatusCode::OK);
        let id = id.as_str().unwrap();
        assert_eq!(
            api.deployments().await,
            [(id.to_owned(), PC_MAC.to_owned(), "running".to_owned())]
        );
    }

    #[tokio::test]
    async fn records_for_two_of_the_pcs_mac_addresses_create_no_deployment() {
        let api = Api::with_record("http-register-ambiguous", "[]", json!([])).await;
        let record = json!({ "mac": OTHER_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;

        let (status, answer) = api.register(&[OTHER_MAC, PC_MAC]).await;

        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            answer,
            json!({ "ambiguous": { "macs": [PC_MAC, OTHER_MAC] } })
        );
        assert_eq!(api.deployments().await, []);
    }

    #[tokio::test]
    async fn a_registration_that_does_not_parse_or_is_not_json_is_refused() {
        let api = Api::with_record("http-register-unreadable", "[]", json!([])).await;

        let (status, answer) = api
            .register_body(
                r#"{"identity": [{"kind": "mac", "value": "00:15:5D:01:02:03", "extra": 1}]}"#,
                "application/json",
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["unreadable"]["path"], "identity[0].extra");

        let (status, _) = api
            .register_body(&registration(&[PC_MAC]), "text/plain")
            .await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(api.deployments().await, []);
    }

    #[tokio::test]
    async fn the_blob_route_needs_the_deployments_own_credential() {
        let api = Api::with_record("http-blob-credential", "[]", json!([])).await;
        let record = json!({ "mac": OTHER_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;
        let mine = api.registered(&[PC_MAC]).await;
        let other = api.registered(&[OTHER_MAC]).await;
        let id = &mine["deployment_id"];
        let sha256 = content::sha256_of(APPEND).to_string();

        let (status, body) = api.blob_of(id, &sha256, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!body.starts_with(APPEND));
        let mine_bearer = bearer_of(&mine);
        let lower_case = mine_bearer.to_lowercase();
        let wrong = format!("Basic {}", mine["credential"].as_str().unwrap());
        for refused in [
            bearer_of(&other).as_str(),
            "Bearer ",
            "Bearer not-a-credential",
            &mine_bearer.to_uppercase(),
            &wrong,
        ] {
            let (status, _) = api.blob_of(id, &sha256, Some(refused)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
        }
        // A deployment that the server does not hold is refused the same way.
        let unknown = json!(uuid::Uuid::nil().to_string());
        let (status, _) = api.blob_of(&unknown, &sha256, Some(&mine_bearer)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // The agent API answers every address.
        for from in [LOOPBACK_V4, REMOTE_V4, REMOTE_V6] {
            assert_eq!(
                api.blob_from(id, &sha256, Some(&lower_case), from).await,
                (StatusCode::OK, APPEND.to_vec()),
                "{from}"
            );
        }
        for missing in [
            content::sha256_of(b"abd").to_string(),
            sha256.to_uppercase(),
            sha256[1..].to_owned(),
            "..".to_owned(),
            "%2e%2e%2fcontent%2fblobs".to_owned(),
        ] {
            let (status, body) = api.blob_of(id, &missing, Some(&mine_bearer)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
            assert!(body.is_empty(), "{missing}");
        }
        // A download resumes with a `Range` header.
        let request = Request::builder()
            .uri(format!(
                "{AGENT_API}/deployments/{}/blobs/{sha256}",
                id.as_str().unwrap()
            ))
            .header(header::AUTHORIZATION, &mine_bearer)
            .header(header::RANGE, "bytes=4-")
            .body(Body::empty())
            .unwrap();
        let (status, headers, body) = api.agent_from(request, REMOTE_V4).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
        assert_eq!(body, APPEND[4..]);
        let (status, _) = api
            .call(Method::GET, &format!("{AGENT_API}/nothing"), b"", REMOTE_V4)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    const D_MAC: &str = "00:15:5D:0D:0D:0D";
    const E_MAC: &str = "00:15:5D:0E:0E:0E";

    impl Api {
        async fn delete_record(&self, mac: &str) {
            let (status, _) = self
                .send(
                    Method::DELETE,
                    &format!("/pre-staged-records/{mac}"),
                    "",
                    LOOPBACK_V4,
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }

        async fn create_record_for(&self, mac: &str) {
            let record = json!({ "mac": mac, "task_sequence": "W11" });
            let (status, answer) = self.create_record(&record.to_string()).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
        }

        /// Each stored deployment as `(id, state, credential_sha256,
        /// credential_used)`.
        async fn credentials(&self) -> Vec<(String, String, String, bool)> {
            sqlx::query_as(
                "SELECT id, state, credential_sha256, credential_used FROM deployments \
                 ORDER BY id",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }
    }

    #[tokio::test]
    async fn a_pc_whose_record_moved_to_its_other_mac_address_keeps_its_deployment() {
        let api = Api::with_record("http-register-moved", "[]", json!([])).await;
        let first = api.registered(&[PC_MAC, OTHER_MAC]).await;
        let id = &first["deployment_id"];
        api.delete_record(PC_MAC).await;
        api.create_record_for(OTHER_MAC).await;

        // Before the agent's first call, the registration answers the first
        // deployment with a new credential.
        let (status, answer) = api.register(&[PC_MAC, OTHER_MAC]).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let second = &answer["registered"];
        assert_eq!(second["deployment_id"], *id);
        assert_ne!(second["credential"], first["credential"]);
        let id_text = id.as_str().unwrap().to_owned();
        assert_eq!(
            api.deployments().await,
            [(id_text.clone(), PC_MAC.to_owned(), "running".to_owned())]
        );

        // After the agent's first call, it answers that the deployment runs.
        let sha256 = content::sha256_of(APPEND).to_string();
        let (status, _) = api.blob_of(id, &sha256, Some(&bearer_of(second))).await;
        assert_eq!(status, StatusCode::OK);
        let (status, answer) = api.register(&[PC_MAC, OTHER_MAC]).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(answer, json!({ "running": { "deployment_id": id } }));
        assert_eq!(
            api.deployments().await,
            [(id_text, PC_MAC.to_owned(), "running".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_stored_fact_matches_a_record_in_another_case_and_separator() {
        let api = Api::with_record("http-register-moved-case", "[]", json!([])).await;
        let reported = ["00-15-5d-01-02-03", "00-15-5d-0a-0b-0c"];
        let first = api.registered(&reported).await;
        api.delete_record(PC_MAC).await;
        // The record writes the MAC address in upper case split by `:`.
        api.create_record_for(OTHER_MAC).await;

        let (status, answer) = api.register(&reported).await;

        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["registered"]["deployment_id"],
            first["deployment_id"]
        );
        assert_eq!(api.deployments().await.len(), 1);
    }

    #[tokio::test]
    async fn a_pc_that_shares_an_adapter_gets_its_own_deployment_until_the_adapter_is_pre_staged() {
        let api = Api::with_record("http-register-shared", "[]", json!([])).await;
        api.create_record_for(E_MAC).await;
        let pc1 = api.registered(&[PC_MAC, D_MAC]).await;
        let before = api.credentials().await;

        let pc2 = api.registered(&[E_MAC, D_MAC]).await;

        assert_ne!(pc2["deployment_id"], pc1["deployment_id"]);
        let after = api.credentials().await;
        let pc1_row = |rows: &[(String, String, String, bool)]| {
            rows.iter()
                .find(|row| row.0 == pc1["deployment_id"].as_str().unwrap())
                .cloned()
                .unwrap()
        };
        assert_eq!(pc1_row(&after), pc1_row(&before));
        assert_eq!(after.len(), 2);

        // Both deploying PCs reported D, so a registration through a record
        // for D cannot tell which PC it is.
        api.create_record_for(D_MAC).await;
        let (status, answer) = api.register(&[D_MAC]).await;

        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer, json!({ "ambiguous": { "macs": [D_MAC] } }));
        assert_eq!(api.credentials().await, after);
    }

    fn log_batch(numbers: &[u64], text: &str) -> String {
        let events: Vec<Value> = numbers
            .iter()
            .map(|number| {
                json!({ "number": number, "event": { "log": {
                    "node": "00000000-0000-4000-8000-000000000002",
                    "severity": "info",
                    "text": format!("{text} {number}"),
                } } })
            })
            .collect();
        json!({ "events": events }).to_string()
    }

    impl Api {
        /// Sends `body` to the route `route` under the deployment, such as
        /// `events`, from a remote address.
        async fn report(
            &self,
            method: Method,
            deployment: &Value,
            route: &str,
            body: &[u8],
            content_type: Option<&str>,
            authorization: Option<&str>,
        ) -> (StatusCode, Vec<u8>) {
            let id = deployment.as_str().unwrap();
            let mut request = Request::builder()
                .method(method)
                .uri(format!("{AGENT_API}/deployments/{id}/{route}"));
            if let Some(content_type) = content_type {
                request = request.header(header::CONTENT_TYPE, content_type);
            }
            if let Some(authorization) = authorization {
                request = request.header(header::AUTHORIZATION, authorization);
            }
            self.agent(request.body(Body::from(body.to_vec())).unwrap())
                .await
        }

        async fn send_events(&self, registered: &Value, batch: &str) -> StatusCode {
            let (status, _) = self
                .report(
                    Method::POST,
                    &registered["deployment_id"],
                    "events",
                    batch.as_bytes(),
                    Some("application/json"),
                    Some(&bearer_of(registered)),
                )
                .await;
            status
        }

        async fn send_result(&self, registered: &Value, result: &Value) -> (StatusCode, Vec<u8>) {
            self.report(
                Method::PUT,
                &registered["deployment_id"],
                "result",
                result.to_string().as_bytes(),
                Some("application/json"),
                Some(&bearer_of(registered)),
            )
            .await
        }

        /// The stored events of a deployment as `(number, event)`.
        async fn events_of(&self, registered: &Value) -> Vec<(i64, Value)> {
            let rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT number, event FROM deployment_events WHERE deployment_id = ? \
                 ORDER BY number",
            )
            .bind(registered["deployment_id"].as_str().unwrap())
            .fetch_all(&self.pool)
            .await
            .unwrap();
            rows.into_iter()
                .map(|(number, event)| (number, serde_json::from_str(&event).unwrap()))
                .collect()
        }

        /// A deployment's state, error, last heartbeat, and final log.
        async fn reported(
            &self,
            registered: &Value,
        ) -> (String, Option<String>, Option<i64>, Option<Vec<u8>>) {
            let id = registered["deployment_id"].as_str().unwrap();
            let (state, error, heartbeat): (String, Option<String>, Option<i64>) = sqlx::query_as(
                "SELECT state, error, last_heartbeat_at FROM deployments WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            let log = sqlx::query_scalar("SELECT log FROM deployment_logs WHERE deployment_id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .unwrap();
            (state, error, heartbeat, log)
        }
    }

    #[tokio::test]
    async fn each_report_route_needs_the_deployments_own_credential() {
        let api = Api::with_record("http-report-credential", "[]", json!([])).await;
        let record = json!({ "mac": OTHER_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;
        let mine = api.registered(&[PC_MAC]).await;
        let other = api.registered(&[OTHER_MAC]).await;
        let batch = log_batch(&[0], "line");
        let result = json!("succeeded").to_string();
        let routes = [
            (Method::POST, "events", batch.as_bytes()),
            (Method::POST, "heartbeat", b"".as_slice()),
            (Method::PUT, "result", result.as_bytes()),
            (Method::PUT, "log", b"a log".as_slice()),
        ];
        let other_bearer = bearer_of(&other);
        let mine_bearer = bearer_of(&mine);
        let unknown = json!(uuid::Uuid::nil().to_string());

        for (method, route, body) in &routes {
            for (deployment, authorization) in [
                (&mine["deployment_id"], None),
                (&mine["deployment_id"], Some(other_bearer.as_str())),
                (&mine["deployment_id"], Some("Bearer not-a-credential")),
                (&unknown, Some(mine_bearer.as_str())),
            ] {
                let (status, _) = api
                    .report(
                        method.clone(),
                        deployment,
                        route,
                        body,
                        Some("application/json"),
                        authorization,
                    )
                    .await;
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {route} {authorization:?}"
                );
            }
        }
        assert_eq!(api.events_of(&mine).await, []);
        assert_eq!(
            api.reported(&mine).await,
            ("running".to_owned(), None, None, None)
        );

        // Each route takes the deployment's own credential.
        for (method, route, body) in &routes {
            let (status, _) = api
                .report(
                    method.clone(),
                    &mine["deployment_id"],
                    route,
                    body,
                    Some("application/json"),
                    Some(&mine_bearer),
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{method} {route}");
        }
        assert_eq!(api.events_of(&mine).await.len(), 1);
        let (state, error, heartbeat, log) = api.reported(&mine).await;
        assert_eq!((state.as_str(), error), ("succeeded", None));
        assert!(heartbeat.is_some());
        assert_eq!(log.as_deref(), Some(b"a log".as_slice()));
        // The other deployment got nothing.
        assert_eq!(api.events_of(&other).await, []);
        assert_eq!(
            api.reported(&other).await,
            ("running".to_owned(), None, None, None)
        );
    }

    #[tokio::test]
    async fn a_report_route_checks_the_credential_before_it_reads_the_body() {
        let api = Api::with_record("http-report-body-after-credential", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        // A body larger than any route takes gets 401 without the
        // credential, so the server did not read it first.
        let large = vec![b'x'; LOG_LIMIT + 1];
        for (method, route) in [
            (Method::POST, "events"),
            (Method::PUT, "result"),
            (Method::PUT, "log"),
        ] {
            let (status, _) = api
                .report(
                    method,
                    &registered["deployment_id"],
                    route,
                    &large,
                    Some("application/json"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
        }
    }

    #[tokio::test]
    async fn a_batch_sent_twice_stores_each_event_once() {
        let api = Api::with_record("http-report-events", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let first = log_batch(&[0, 1], "first");

        assert_eq!(
            api.send_events(&registered, &first).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            api.send_events(&registered, &first).await,
            StatusCode::NO_CONTENT
        );
        // A batch that repeats a number keeps the event stored under it.
        assert_eq!(
            api.send_events(&registered, &log_batch(&[1, 2], "second"))
                .await,
            StatusCode::NO_CONTENT
        );

        let stored = api.events_of(&registered).await;
        let texts: Vec<(i64, &str)> = stored
            .iter()
            .map(|(number, event)| (*number, event["log"]["text"].as_str().unwrap()))
            .collect();
        assert_eq!(texts, [(0, "first 0"), (1, "first 1"), (2, "second 2")]);
        // The server stores each event as the agent API writes it.
        assert_eq!(
            stored[0].1,
            json!({ "log": {
                "node": "00000000-0000-4000-8000-000000000002",
                "severity": "info",
                "text": "first 0",
            } })
        );
    }

    #[tokio::test]
    async fn a_heartbeat_records_its_time() {
        let api = Api::with_record("http-report-heartbeat", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let before = OffsetDateTime::now_utc().unix_timestamp();

        let (status, _) = api
            .report(
                Method::POST,
                &registered["deployment_id"],
                "heartbeat",
                b"",
                None,
                Some(&bearer_of(&registered)),
            )
            .await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        let (state, _, heartbeat, _) = api.reported(&registered).await;
        assert_eq!(state, "running");
        let heartbeat = heartbeat.unwrap();
        assert!(
            (before..=OffsetDateTime::now_utc().unix_timestamp()).contains(&heartbeat),
            "{heartbeat}"
        );
    }

    #[tokio::test]
    async fn a_final_state_stays_after_a_later_event_or_result() {
        let succeeded = json!("succeeded");
        let failed = json!({ "failed": { "reason": "step 2 failed" } });
        for (label, first, later, state, error) in [
            (
                "http-report-succeeded",
                &succeeded,
                &failed,
                "succeeded",
                None,
            ),
            (
                "http-report-failed",
                &failed,
                &succeeded,
                "failed",
                Some("step 2 failed"),
            ),
        ] {
            let api = Api::with_record(label, "[]", json!([])).await;
            let registered = api.registered(&[PC_MAC]).await;
            let error = error.map(str::to_owned);

            assert_eq!(
                api.send_result(&registered, first).await,
                (StatusCode::NO_CONTENT, vec![])
            );
            // The same result again changes nothing.
            assert_eq!(
                api.send_result(&registered, first).await,
                (StatusCode::NO_CONTENT, vec![])
            );
            // Another result is refused with the stored one.
            let (status, body) = api.send_result(&registered, later).await;
            assert_eq!(status, StatusCode::CONFLICT, "{label}");
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), *first);
            // A later event is stored and leaves the state.
            assert_eq!(
                api.send_events(&registered, &log_batch(&[7], "late")).await,
                StatusCode::NO_CONTENT
            );
            assert_eq!(api.events_of(&registered).await.len(), 1);
            let (stored_state, stored_error, _, _) = api.reported(&registered).await;
            assert_eq!((stored_state.as_str(), stored_error), (state, error));
            // The PC is no longer running a deployment, so its next
            // registration creates a new one.
            let next = api.registered(&[PC_MAC]).await;
            assert_ne!(next["deployment_id"], registered["deployment_id"]);
        }
    }

    #[tokio::test]
    async fn the_final_log_is_stored_and_a_later_upload_replaces_it() {
        let api = Api::with_record("http-report-log", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = &registered["deployment_id"];
        let bearer = bearer_of(&registered);
        let line = "<![LOG[step 1]LOG]!><time=\"10:00:00.000+000\" date=\"12-23-2026\" \
                    component=\"deployarr-agent\" context=\"\" type=\"1\" thread=\"1\" \
                    file=\"\">\r\n";

        let (status, _) = api
            .report(Method::PUT, id, "log", line.as_bytes(), None, Some(&bearer))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            api.reported(&registered).await.3.as_deref(),
            Some(line.as_bytes())
        );
        // The agent uploads its log after it reports its result.
        api.send_result(&registered, &json!("succeeded")).await;
        let (status, _) = api
            .report(
                Method::PUT,
                id,
                "log",
                b"the whole log",
                None,
                Some(&bearer),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            api.reported(&registered).await.3.as_deref(),
            Some(b"the whole log".as_slice())
        );
        // A log over the limit is refused, and the stored one stays.
        let large = vec![b'x'; LOG_LIMIT + 1];
        let (status, _) = api
            .report(Method::PUT, id, "log", &large, None, Some(&bearer))
            .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            api.reported(&registered).await.3.as_deref(),
            Some(b"the whole log".as_slice())
        );
    }

    #[tokio::test]
    async fn an_event_batch_or_result_that_does_not_parse_is_refused() {
        let api = Api::with_record("http-report-unreadable", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = &registered["deployment_id"];
        let bearer = bearer_of(&registered);

        let too_large = log_batch(&[0, u64::MAX], "line");
        let (status, body) = api
            .report(
                Method::POST,
                id,
                "events",
                too_large.as_bytes(),
                Some("application/json"),
                Some(&bearer),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let answer: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["unreadable"]["path"], "events[1].number");

        let (status, body) = api
            .report(
                Method::POST,
                id,
                "events",
                br#"{"events": [{"number": 0, "event": {"log": {"node": "x"}}}]}"#,
                Some("application/json"),
                Some(&bearer),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let answer: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["unreadable"]["path"], "events[0].event.log.node");

        let (status, body) = api.send_result(&registered, &json!("running")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let answer: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["unreadable"]["path"], ".");

        for (method, route, body) in [
            (Method::POST, "events", log_batch(&[0], "line")),
            (Method::PUT, "result", json!("succeeded").to_string()),
        ] {
            let (status, _) = api
                .report(
                    method,
                    id,
                    route,
                    body.as_bytes(),
                    Some("text/plain"),
                    Some(&bearer),
                )
                .await;
            assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{route}");
        }
        assert_eq!(api.events_of(&registered).await, []);
        assert_eq!(api.reported(&registered).await.0, "running");
    }
}

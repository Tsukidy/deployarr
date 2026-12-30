//! The HTTPS listener and its routes.
//!
//! The admin API lives under [`ADMIN_API`]. The web UI answers every path
//! that no other route takes. Both answer only a client at `127.0.0.1` or
//! `::1`, unless the config's `admin_allow_remote` is on. The agent API lives
//! under [`AGENT_API`] and answers every address. Its routes under a
//! deployment need the deployment's credential.
//!
//! Two admin routes stream server-sent events: changes to the deployment
//! list, and the new events of one deployment. Each agent API write that
//! they show wakes them through [`monitor::Live`], and so does an admin who
//! ends a deployment.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{self, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum_server::tls_rustls::RustlsConfig;
use deployarr_addons::AddOnHost;
use deployarr_core::action::ContentRef;
use deployarr_core::agent_api::{
    Credential, DeploymentResult, EventBatch, RegisterAnswer, Registration,
};
use deployarr_core::deployment::DeploymentId;
use deployarr_core::mac::MacAddress;
use deployarr_core::monitor::{DeploymentSummary, StoredEvent};
use deployarr_core::pxe::{PxeSettings, PxeSettingsAnswer};
use deployarr_core::save::{self, CheckInputs, Checked, SaveAnswer};
use deployarr_core::sequence::TaskSequenceId;
use futures_util::stream::{self, Stream, StreamExt};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use rustls::ServerConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::sync::watch;
use tower_http::services::{ServeDir, ServeFile};
use tracing::error;

use crate::boot_images::{self, AgentFiles};
use crate::config::LocalAdmin;
use crate::content::{self, Sha256};
use crate::deployments::{self, Caller, Outcome};
use crate::drivers::{self, DriverFolder};
use crate::isos;
use crate::monitor;
use crate::os_images;
use crate::pki::{self, Pki};
use crate::pre_staged::{self, Created, Refusal};
use crate::pxe_settings;
use crate::reports::{self, Ended, Recorded};
use crate::sequences;
use crate::winpe_bases;

mod deployment_records;

/// The prefix of every admin API route. The `v1` changes only when a route
/// changes in a way that breaks a client.
pub const ADMIN_API: &str = "/api/v1/admin";

/// The prefix of every agent API route, versioned as [`ADMIN_API`] is.
pub const AGENT_API: &str = "/api/v1/agent";

/// The largest JSON document that the admin API takes in a task sequence
/// save, a pre-staged record create, or a PXE settings change, in bytes. A
/// larger one gets 413.
pub const DOCUMENT_LIMIT: usize = 2 * 1024 * 1024;

/// The largest registration that the agent API takes, in bytes. A larger one
/// gets 413.
pub const REGISTRATION_LIMIT: usize = 2 * 1024 * 1024;

/// The largest event batch that the agent API takes, in bytes. A larger one
/// gets 413. The agent keeps its batches at or under 1 MiB.
pub const EVENTS_LIMIT: usize = 2 * 1024 * 1024;

/// The largest deployment result that the agent API takes, in bytes. A larger
/// one gets 413. The agent keeps its result at or under 1 MiB.
pub const RESULT_LIMIT: usize = 2 * 1024 * 1024;

/// The largest final log that the agent API takes, in bytes. A larger one
/// gets 413.
pub const LOG_LIMIT: usize = 32 * 1024 * 1024;

/// How many ended deployments of one MAC address stay when the server stores
/// a new deployment for it, besides the new one. The newest Succeeded one
/// stays too when it is older than these.
pub const ENDED_DEPLOYMENTS_KEPT: usize = 10;

/// The most that a registration stores in its deployment, in bytes: the
/// facts, the variables, the wipe authority, the program, and the error. A
/// registration that would store more gets 413. The stored facts can be many
/// times larger than the body, because an empty disk stores each of its
/// unknown values as `null`.
pub const DEPLOYMENT_LIMIT: usize = 8 * 1024 * 1024;

/// The most that the stored events of one deployment take, in bytes, as
/// large as its log. Each event counts as its JSON and [`EVENT_ROW_BYTES`].
/// A batch that would pass it gets 413.
pub const DEPLOYMENT_EVENTS_LIMIT: usize = 32 * 1024 * 1024;

/// What a stored event counts besides its JSON, in bytes, for its row and
/// its index entry.
pub const EVENT_ROW_BYTES: usize = 128;

/// What the routes share.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub add_ons: AddOnHost,
    /// Whether the admin API and the web UI answer a client at any address.
    /// When it is off, they answer only `127.0.0.1` and `::1`.
    pub admin_allow_remote: bool,
    /// The folder of the web UI's files.
    pub ui_dir: PathBuf,
    pub content: content::Store,
    /// The folder whose driver packages `PUT /drivers/scan` reads again.
    pub drivers: DriverFolder,
    /// The save check's inputs that stay the same while the server runs: the
    /// catalog and the readiness defaults. [`AppState::inputs`] adds the stored
    /// images, which a save check needs too.
    pub check_inputs: Arc<CheckInputs>,
    /// Wakes the admin API's streams after a write, and ends them at a
    /// stop.
    pub live: monitor::Live,
    /// Wakes the PXE services after each saved change to the PXE settings.
    pub pxe_changed: watch::Sender<()>,
    /// The `wimlib-imagex` program, from the config file.
    pub wimlib_imagex: PathBuf,
    /// The 7-Zip program, from the config file.
    pub seven_zip: PathBuf,
    /// What a boot image build takes of the agent.
    pub agent_files: AgentFiles,
    /// The local admin account from the config file.
    pub local_admin: LocalAdmin,
}

impl AppState {
    /// The one source of the save check's inputs: the catalog, the stored
    /// images, and the readiness defaults. The save route and
    /// `GET /check-inputs` read them here. The planning of a deployment takes
    /// `check_inputs` and reads the stored images itself, with their blobs.
    pub async fn inputs(&self) -> anyhow::Result<CheckInputs> {
        let mut inputs = CheckInputs::clone(&self.check_inputs);
        inputs.images = os_images::facts(&os_images::list(&self.pool).await?);
        Ok(inputs)
    }
}

/// The routes that the server answers. Serve them with
/// `into_make_service_with_connect_info::<SocketAddr>`, because the admin
/// API and the web UI read the client's address.
pub fn router(state: AppState) -> Router {
    let admin = Router::new()
        .route(
            "/task-sequences",
            get(list_sequences)
                .post(save_sequence)
                .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT)),
        )
        .route("/check-inputs", get(get_check_inputs))
        .route(
            "/task-sequences/{id}/versions/{version}",
            get(get_sequence_version),
        )
        .route("/content/{*name}", put(upload_content))
        .route("/drivers", get(list_drivers))
        .route("/drivers/scan", put(scan_drivers))
        .route(
            "/pre-staged-records",
            get(list_records)
                .post(create_record)
                .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT)),
        )
        .route("/pre-staged-records/{mac}", delete(delete_record))
        .route(
            "/pxe/settings",
            get(get_pxe_settings)
                .put(put_pxe_settings)
                .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT)),
        )
        .merge(os_images::routes::routes())
        .merge(winpe_bases::routes::routes())
        .merge(isos::routes::routes())
        .merge(boot_images::routes::routes())
        .route("/deployments", get(list_deployments))
        .route("/deployments/stream", get(stream_deployments))
        .route("/deployments/{id}/events", get(get_deployment_events))
        .route(
            "/deployments/{id}/events/stream",
            get(stream_deployment_events),
        )
        .route("/deployments/{id}/end", put(end_deployment))
        .merge(deployment_records::routes())
        // A path under the admin API that names no route gets 404, not the
        // web UI's page.
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_from_loopback,
        ))
        .with_state(state.clone());
    let agent = Router::new()
        .route(
            "/registrations",
            post(register).layer(DefaultBodyLimit::max(REGISTRATION_LIMIT)),
        )
        .route("/deployments/{id}/blobs/{sha256}", get(get_blob))
        .route(
            "/deployments/{id}/events",
            post(post_events).layer(DefaultBodyLimit::max(EVENTS_LIMIT)),
        )
        .route("/deployments/{id}/heartbeat", post(post_heartbeat))
        .route(
            "/deployments/{id}/result",
            put(put_result).layer(DefaultBodyLimit::max(RESULT_LIMIT)),
        )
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
pub(crate) fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => (status, [(header::CONTENT_TYPE, "application/json")], text).into_response(),
        Err(error) => internal(&anyhow::Error::from(error)),
    }
}

pub(crate) fn internal(error: &anyhow::Error) -> Response {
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
pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("application/json"))
}

/// `POST /task-sequences`: saves the task sequence JSON in the body as a new
/// version. Answers 201 with [`SaveAnswer::Saved`], or 422 with
/// [`SaveAnswer::Refused`] or [`SaveAnswer::Unreadable`]. A body larger than
/// [`DOCUMENT_LIMIT`] gets 413, whatever its content type.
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
    let inputs = match state.inputs().await {
        Ok(inputs) => inputs,
        Err(error) => return internal(&error),
    };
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
    match state.inputs().await {
        Ok(inputs) => json(StatusCode::OK, &inputs),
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

/// `GET /drivers`: the driver packages and the rejected INF files of the
/// latest scan, as [`drivers::Drivers`].
async fn list_drivers(State(state): State<AppState>) -> Response {
    match drivers::list(&state.pool).await {
        Ok(drivers) => json(StatusCode::OK, &drivers),
        Err(error) => internal(&error),
    }
}

/// `PUT /drivers/scan`: scans the driver folder, and answers as
/// [`list_drivers`] does. It is a `PUT` for the reason that
/// [`upload_content`] gives.
async fn scan_drivers(State(state): State<AppState>) -> Response {
    match state.drivers.scan(&state.pool, &state.content).await {
        Ok(()) => list_drivers(State(state)).await,
        Err(error) => internal(&error),
    }
}

/// `POST /registrations` on the agent API: registers the PC whose facts the
/// body holds, as [`deployments::register`] says. Answers 201
/// with a new deployment, 200 with the PC's running deployment and a new
/// credential while its agent has made no call, 409 with the running
/// deployment's ID and no credential after that call, 201 with a new Failed
/// deployment, 200 with the PC's latest Failed deployment when the plan
/// failed the same way from the same inputs, 200 with a prompt when the plan
/// needs the technician's answers, 404 with no match, 409 when records match
/// more than one MAC address or the PCs of more than one running deployment
/// reported the matched one, 422 when the body does not parse or answers a
/// field that no prompt has, or 413 when it is larger than
/// [`REGISTRATION_LIMIT`] or its deployment would store more than
/// [`DEPLOYMENT_LIMIT`].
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
        // The path and the message of a wrong answer could hold the product
        // key.
        Err((path, _)) if path.split('.').next() == Some("answers") => {
            return refused_answers("the answers are an object of a field's key and its text");
        }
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
        &state.local_admin,
        &registration,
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
        Ok(Outcome::Prompt { spec, error }) => {
            (StatusCode::OK, RegisterAnswer::Prompt { spec, error })
        }
        Ok(Outcome::UnknownAnswer) => {
            return refused_answers("an answer names a field that no prompt for this PC has");
        }
        Ok(Outcome::TooLarge) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("the deployment would store more than {DEPLOYMENT_LIMIT} bytes"),
            )
                .into_response();
        }
        Ok(Outcome::NoMatch) => (StatusCode::NOT_FOUND, RegisterAnswer::NoMatch),
        Ok(Outcome::Ambiguous(macs)) => (
            StatusCode::CONFLICT,
            RegisterAnswer::Ambiguous {
                macs: macs.iter().map(ToString::to_string).collect(),
            },
        ),
        Err(error) => return internal(&error),
    };
    state.live.mark_changed();
    json(status, &answer)
}

/// The answer to a registration whose `answers` the server cannot take.
/// `message` holds no part of them.
fn refused_answers(message: &str) -> Response {
    json(
        StatusCode::UNPROCESSABLE_ENTITY,
        &RegisterAnswer::Unreadable {
            path: "answers".to_owned(),
            message: message.to_owned(),
        },
    )
}

/// Parses the JSON `body` as a `T`. An error gives the path of the field
/// that does not parse, such as `identity[0].kind`, and the message.
pub(crate) fn parse_json<T: DeserializeOwned>(body: &str) -> Result<T, (String, String)> {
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

/// The call on the deployment whose ID is `id`, when the request holds its
/// credential. Otherwise the response to send: 401, whether or not the
/// server holds the deployment.
async fn authorized(state: &AppState, headers: &HeaderMap, id: &str) -> Result<Caller, Response> {
    let (Some(credential), Ok(id)) = (bearer(headers), uuid::Uuid::try_parse(id)) else {
        return Err(unauthorized());
    };
    match deployments::authorize(&state.pool, id, &credential).await {
        Ok(Some(caller)) => Ok(caller),
        Ok(None) => Err(unauthorized()),
        Err(error) => Err(internal(&error)),
    }
}

/// `GET /deployments/{id}/blobs/{sha256}` on the agent API: the blob's
/// bytes. Answers 401 without the deployment's credential, whether the
/// deployment exists or not. Answers 404 when none of the deployment's
/// manifest, driver packages, and OS images hold a blob with `sha256`, or when
/// `sha256` is not 64 lowercase hex digits. A `Range` header asks for part of it.
async fn get_blob(
    State(state): State<AppState>,
    Path((id, sha256)): Path<(String, String)>,
    request: Request,
) -> Response {
    let caller = match authorized(&state, request.headers(), &id).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let Ok(sha256) = sha256.parse::<Sha256>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match deployments::holds_blob(&state.pool, caller.id, &sha256).await {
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
pub(crate) fn unreadable(path: String, message: String) -> Response {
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
pub(crate) fn not_json(what: &str) -> Response {
    (
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        format!("{what} is sent with `Content-Type: application/json`"),
    )
        .into_response()
}

/// `POST /deployments/{id}/events` on the agent API: stores each event of
/// the [`EventBatch`] in the body whose number the deployment has not
/// stored yet. Answers 204, 401 without the deployment's credential, 413
/// when the body is larger than [`EVENTS_LIMIT`] or the deployment's events
/// would take more than [`DEPLOYMENT_EVENTS_LIMIT`], 415 when the body is not
/// marked `application/json`, or 422 when it does not parse or a number is
/// above `i64::MAX`.
async fn post_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let caller = match authorized(&state, request.headers(), &id).await {
        Ok(caller) => caller,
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
    match reports::record_events(
        &state.pool,
        caller,
        &batch.events,
        OffsetDateTime::now_utc(),
    )
    .await
    {
        Ok(Recorded::Stored) => {
            state.live.mark_changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Recorded::Full) => (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("the deployment's events would take more than {DEPLOYMENT_EVENTS_LIMIT} bytes"),
        )
            .into_response(),
        Ok(Recorded::Unauthorized) => unauthorized(),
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
    let caller = match authorized(&state, &headers, &id).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match reports::heartbeat(&state.pool, caller, OffsetDateTime::now_utc()).await {
        Ok(true) => {
            state.live.mark_changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => unauthorized(),
        Err(error) => internal(&error),
    }
}

/// `PUT /deployments/{id}/result` on the agent API: records the
/// [`DeploymentResult`] in the body as the deployment's final state.
/// Answers 204 when the deployment was running or had already ended with
/// the same result, and 409 with the stored result when it had ended with
/// another, which stays. Answers 401 without the deployment's credential, 413
/// when the body is larger than [`RESULT_LIMIT`], 415 when the body is not
/// marked `application/json`, or 422 when it does not parse.
async fn put_result(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let caller = match authorized(&state, request.headers(), &id).await {
        Ok(caller) => caller,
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
    match reports::end(&state.pool, caller, &result).await {
        Ok(Ended::Now) => {
            state.live.mark_changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Ended::Already) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ended::Otherwise(stored)) => json(StatusCode::CONFLICT, &stored),
        Ok(Ended::Unauthorized) => unauthorized(),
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
    let caller = match authorized(&state, request.headers(), &id).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let log = match Limited::new(request.into_body(), LOG_LIMIT).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) if error.is::<LengthLimitError>() => {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        }
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    match reports::store_log(&state.pool, caller, &log, OffsetDateTime::now_utc()).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => unauthorized(),
        Err(error) => internal(&error),
    }
}

/// `GET /deployments`: each deployment as a [`DeploymentSummary`], newest
/// first.
async fn list_deployments(State(state): State<AppState>) -> Response {
    match monitor::list(&state.pool).await {
        Ok(list) => json(StatusCode::OK, &list),
        Err(error) => internal(&error),
    }
}

/// The deployment whose ID is `id`, when the server holds it. Otherwise the
/// response to send: 404.
async fn known_deployment(state: &AppState, id: &str) -> Result<uuid::Uuid, Response> {
    let Ok(id) = uuid::Uuid::try_parse(id) else {
        return Err(StatusCode::NOT_FOUND.into_response());
    };
    match monitor::exists(&state.pool, id).await {
        Ok(true) => Ok(id),
        Ok(false) => Err(StatusCode::NOT_FOUND.into_response()),
        Err(error) => Err(internal(&error)),
    }
}

/// `GET /deployments/{id}/events`: the deployment's stored events, each as
/// a [`StoredEvent`], in the order that the server stored them. 404 when the
/// server holds no such deployment.
async fn get_deployment_events(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match monitor::events(&state.pool, id, None).await {
        Ok(events) => json(StatusCode::OK, &events),
        Err(error) => internal(&error),
    }
}

/// Waits for the next change. `false` when the server stops.
async fn next_change(
    changes: &mut watch::Receiver<()>,
    stopping: &mut watch::Receiver<bool>,
) -> bool {
    let stop = async {
        // An error means that the sender is gone, which a stop also means.
        let _ = stopping.wait_for(|stopping| *stopping).await;
    };
    tokio::select! {
        changed = changes.changed() => changed.is_ok(),
        () = stop => false,
    }
}

/// A server-sent event whose data is the JSON of `value`.
fn sse_event<T: Serialize>(value: &T) -> Option<sse::Event> {
    match serde_json::to_string(value) {
        Ok(data) => Some(sse::Event::default().data(data)),
        Err(error) => {
            error!(error = %error, "a stream could not write an event");
            None
        }
    }
}

/// An event stream that sends the events of each batch in `batches`, and
/// ends when `batches` ends. It sends a comment every 15 seconds while it
/// has nothing else to send, so a proxy keeps the connection open.
fn event_stream<S>(batches: S) -> Response
where
    S: Stream<Item = Vec<sse::Event>> + Send + 'static,
{
    let events = batches.flat_map(|batch| stream::iter(batch.into_iter().map(Ok::<_, Infallible>)));
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// `GET /deployments/stream`: a server-sent event stream of the deployment
/// list. It first sends each deployment, newest first. Then after each
/// change it sends each deployment whose [`DeploymentSummary`] changed, and
/// each new one. Each event's data is a [`DeploymentSummary`], and the events
/// carry no ID: a client that reconnects gets the whole list again.
async fn stream_deployments(State(state): State<AppState>) -> Response {
    struct Cursor {
        pool: SqlitePool,
        changes: watch::Receiver<()>,
        stopping: watch::Receiver<bool>,
        sent: BTreeMap<DeploymentId, DeploymentSummary>,
        first: bool,
    }
    let cursor = Cursor {
        pool: state.pool.clone(),
        changes: state.live.changes(),
        stopping: state.live.stopping(),
        sent: BTreeMap::new(),
        first: true,
    };
    event_stream(stream::unfold(cursor, |mut cursor| async move {
        loop {
            if !cursor.first && !next_change(&mut cursor.changes, &mut cursor.stopping).await {
                return None;
            }
            cursor.first = false;
            cursor.changes.borrow_and_update();
            let list = match monitor::list(&cursor.pool).await {
                Ok(list) => list,
                Err(error) => {
                    // The stream ends, and the client reconnects.
                    error!(
                        error = format!("{error:#}"),
                        "the deployment list stream failed"
                    );
                    return None;
                }
            };
            let mut batch = Vec::new();
            // Only what the list holds now, so an open stream does not keep
            // each deployment that the server deleted.
            let mut sent = BTreeMap::new();
            for summary in list {
                if cursor.sent.get(&summary.id) != Some(&summary) {
                    batch.push(sse_event(&summary)?);
                }
                sent.insert(summary.id, summary);
            }
            cursor.sent = sent;
            if !batch.is_empty() {
                return Some((batch, cursor));
            }
        }
    }))
}

/// `GET /deployments/{id}/events/stream`: a server-sent event stream of the
/// deployment's events. It sends each stored event, then each new one, in
/// the order that the server stored them. Each event's data is a
/// [`StoredEvent`], and its ID is the event's `seq`.
///
/// A client that reconnects with `Last-Event-ID` gets only the events after
/// that `seq`, so it gets each missed event once. 400 when the header is not
/// a whole number, and 404 when the server holds no such deployment.
async fn stream_deployment_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let id = match known_deployment(&state, &id).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let after = match headers.get("last-event-id") {
        None => None,
        Some(value) => match value
            .to_str()
            .ok()
            .and_then(|value| value.trim().parse::<i64>().ok())
        {
            Some(after) => Some(after),
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    "`Last-Event-ID` is not an event's ID",
                )
                    .into_response();
            }
        },
    };
    struct Cursor {
        pool: SqlitePool,
        id: uuid::Uuid,
        changes: watch::Receiver<()>,
        stopping: watch::Receiver<bool>,
        after: Option<i64>,
        first: bool,
    }
    let cursor = Cursor {
        pool: state.pool.clone(),
        id,
        changes: state.live.changes(),
        stopping: state.live.stopping(),
        after,
        first: true,
    };
    event_stream(stream::unfold(cursor, |mut cursor| async move {
        loop {
            if !cursor.first && !next_change(&mut cursor.changes, &mut cursor.stopping).await {
                return None;
            }
            cursor.first = false;
            cursor.changes.borrow_and_update();
            let events = match monitor::events(&cursor.pool, cursor.id, cursor.after).await {
                Ok(events) => events,
                Err(error) => {
                    // The stream ends, and the client reconnects with the
                    // last ID that it got.
                    error!(
                        error = format!("{error:#}"),
                        "a deployment's event stream failed"
                    );
                    return None;
                }
            };
            let mut batch = Vec::with_capacity(events.len());
            for event in &events {
                batch.push(sse_event::<StoredEvent>(event)?.id(event.seq.to_string()));
                cursor.after = Some(event.seq);
            }
            if !batch.is_empty() {
                return Some((batch, cursor));
            }
        }
    }))
}

/// `PUT /deployments/{id}/end`: ends a running deployment as Failed, as
/// [`deployments::end_by_admin`] says. Answers 200 with how the deployment
/// ended, as a [`DeploymentResult`]. A deployment that had already ended
/// does not change, and the answer holds its result. 404 when the server
/// holds no such deployment. The request needs no body.
///
/// It is a `PUT` for the reason that [`upload_content`] gives.
async fn end_deployment(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let Ok(id) = uuid::Uuid::try_parse(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match deployments::end_by_admin(&state.pool, id).await {
        Ok(Some(result)) => {
            state.live.mark_changed();
            json(StatusCode::OK, &result)
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => internal(&error),
    }
}

/// A refusal of what an admin sent, written as `{"refused": {"path",
/// "message"}}`.
pub(crate) fn refused(status: StatusCode, refusal: Refusal) -> Response {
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
/// A body larger than [`DOCUMENT_LIMIT`] gets 413, whatever its content type.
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

/// `GET /pxe/settings`: the PXE settings, as [`PxeSettings`].
async fn get_pxe_settings(State(state): State<AppState>) -> Response {
    match pxe_settings::read(&state.pool).await {
        Ok(settings) => json(StatusCode::OK, &settings),
        Err(error) => internal(&error),
    }
}

/// `PUT /pxe/settings`: replaces every PXE setting with the ones in the
/// body, and wakes the receivers of `pxe_changed`. Answers 200 with
/// [`PxeSettingsAnswer::Saved`], or 422 with [`PxeSettingsAnswer::Refused`]
/// when a value does not parse or is out of its range. A body that is not
/// marked `application/json` gets 415, and one larger than
/// [`DOCUMENT_LIMIT`] gets 413.
async fn put_pxe_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !is_json(&headers) {
        return not_json("a PXE settings change");
    }
    let settings = match parse_json::<PxeSettings>(&body) {
        Ok(settings) => settings,
        Err((path, message)) => {
            return json(
                StatusCode::UNPROCESSABLE_ENTITY,
                &PxeSettingsAnswer::Refused { path, message },
            );
        }
    };
    match pxe_settings::replace(&state.pool, &settings).await {
        Ok(()) => {
            state.pxe_changed.send_replace(());
            json(StatusCode::OK, &PxeSettingsAnswer::Saved(settings))
        }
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
    use crate::open_add_ons;
    use crate::testing::{self, TestDir, script_sequence_json, sequence_json};
    use axum::body::{Body, to_bytes};
    use axum::http::Method;
    use deployarr_core::action::{
        BuiltinAction, CheckMode, DiskCheck, ReadinessChecks, ReadinessDefaults,
    };
    use deployarr_core::program::{Instr, Program};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    mod deployment_limits;
    mod deployment_records;

    const LOOPBACK_V4: &str = "127.0.0.1:50000";
    const LOOPBACK_V6: &str = "[::1]:50000";
    const MAPPED_LOOPBACK: &str = "[::ffff:127.0.0.1]:50000";
    const REMOTE_V4: &str = "192.0.2.7:50000";
    const REMOTE_V6: &str = "[2001:db8::7]:50000";

    const INDEX: &str = "<!DOCTYPE html><title>deployarr</title>";
    const SCRIPT: &str = "export default function init() {}";

    mod deployment_drivers;
    mod deployment_images;
    mod deployment_vars;
    mod local_admin;
    mod product_key;

    struct Api {
        _dir: TestDir,
        router: Router,
        state: AppState,
        pool: SqlitePool,
        store: content::Store,
        live: monitor::Live,
        pxe_changed: watch::Sender<()>,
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
            for (name, facts) in &check_inputs.images {
                os_images::store_facts(&pool, name, *facts).await;
            }
            let live = monitor::Live::default();
            let pxe_changed = watch::Sender::default();
            let state = AppState {
                pool: pool.clone(),
                add_ons: open_add_ons(dir.path(), &pool, &store).await.unwrap(),
                admin_allow_remote,
                // The folder does not exist. These tests read the admin API.
                ui_dir: dir.path().join("ui"),
                content: store.clone(),
                drivers: DriverFolder::default(),
                check_inputs: Arc::new(check_inputs),
                live: live.clone(),
                pxe_changed: pxe_changed.clone(),
                wimlib_imagex: "wimlib-imagex".into(),
                seven_zip: "7z".into(),
                agent_files: AgentFiles::default(),
                local_admin: LocalAdmin::default(),
            };
            Self {
                _dir: dir,
                router: router(state.clone()),
                state,
                pool,
                store,
                live,
                pxe_changed,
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

    /// A sequence whose `check_readiness` step leaves every check unset,
    /// and whose steps apply a Windows 10 and a Server image.
    fn readiness_sequence_json() -> String {
        let mut value: Value =
            serde_json::from_str(&sequence_json("OS", "Windows 10 or Server", 1)).unwrap();
        let children = value["root"]["children"].as_array_mut().unwrap();
        let step = |id: u32, action: Value| {
            json!({ "step": {
                "meta": {
                    "id": format!("00000000-0000-4000-8000-{id:012}"),
                    "name": "Step",
                    "enabled": true,
                    "continue_on_error": false,
                },
                "run_in": "win_pe",
                "action": action,
            } })
        };
        children.insert(0, step(3, json!({ "check_readiness": {} })));
        children.push(step(4, json!({ "apply_os_image": { "image": "win10" } })));
        children.push(step(5, json!({ "apply_os_image": { "image": "ws2022" } })));
        value.to_string()
    }

    /// The inputs of a server whose config file holds the readiness tables
    /// `readiness`, with the images of [`readiness_sequence_json`].
    fn inputs_with_readiness(readiness: &str) -> CheckInputs {
        let config = crate::Config::parse(
            &format!(
                "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = []\n{readiness}"
            ),
            std::path::Path::new(""),
        )
        .unwrap();
        let mut inputs = crate::check_inputs(&config);
        for (image, installation_type, build) in [
            (
                "win10",
                deployarr_core::image::InstallationType::Client,
                19045,
            ),
            (
                "ws2022",
                deployarr_core::image::InstallationType::Server,
                20348,
            ),
        ] {
            inputs.images.insert(
                image.parse().unwrap(),
                deployarr_core::image::ImageFacts {
                    installation_type,
                    build,
                },
            );
        }
        inputs
    }

    #[tokio::test]
    async fn the_config_s_readiness_defaults_change_the_findings_of_a_save() {
        let document = readiness_sequence_json();
        // The two kinds ship the same defaults, so the step may leave each
        // check unset.
        let shipped =
            Api::with_inputs("http-readiness-shipped", false, inputs_with_readiness("")).await;
        let (status, answer) = shipped.save(&document).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        assert_eq!(answer["saved"]["findings"], json!([]));

        let changed = Api::with_inputs(
            "http-readiness-changed",
            false,
            inputs_with_readiness("[readiness.server]\ndisk = { min_gb = 60, mode = \"fail\" }\n"),
        )
        .await;
        let (status, answer) = changed.save(&document).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        let findings = answer["refused"]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{answer}");
        assert_eq!(findings[0]["path"], "root.children[0]");
        assert!(
            findings[0]["message"].as_str().unwrap().contains("`disk`"),
            "{answer}"
        );
    }

    #[tokio::test]
    async fn a_planned_program_holds_the_config_s_readiness_defaults() {
        let both = "disk = { min_gb = 60, mode = \"warn\" }\n";
        let inputs = inputs_with_readiness(&format!(
            "[readiness.windows_10]\n{both}[readiness.server]\n{both}"
        ));
        let api = Api::with_inputs("http-readiness-plan", false, inputs).await;
        let (status, answer) = api.save(&readiness_sequence_json()).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let record =
            pre_staged::parse(&format!(r#"{{"mac": "{PC_MAC}", "task_sequence": "OS"}}"#)).unwrap();
        pre_staged::create(&api.pool, record).await.unwrap();

        let (status, answer) = api.register(&[PC_MAC]).await;

        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let program: Program =
            serde_json::from_value(answer["registered"]["program"].clone()).unwrap();
        let checks = program
            .instrs()
            .iter()
            .find_map(|instr| match instr {
                Instr::Exec {
                    action: BuiltinAction::CheckReadiness { checks },
                    ..
                } => Some(checks),
                Instr::Enter { .. } | Instr::Exec { .. } => None,
            })
            .unwrap();
        let shipped = ReadinessDefaults::default().server;
        assert_eq!(
            *checks,
            ReadinessChecks {
                memory: Some(shipped.memory),
                disk: Some(DiskCheck {
                    min_gb: 60,
                    mode: CheckMode::Warn,
                }),
                processor: Some(shipped.processor),
                uefi: Some(shipped.uefi),
                tpm_2_0: Some(shipped.tpm_2_0),
                secure_boot: Some(shipped.secure_boot),
            }
        );
    }

    /// `document` with spaces after it, `bytes` long in all.
    fn padded(document: &str, bytes: usize) -> String {
        document.to_owned() + &" ".repeat(bytes - document.len())
    }

    /// Sends `document` to `path` one byte over [`DOCUMENT_LIMIT`], and
    /// checks that it gets 413 with any content type, and 403 from a client
    /// at another address.
    async fn assert_too_large(api: &Api, path: &str, document: &str) {
        let over = padded(document, DOCUMENT_LIMIT + 1);
        assert_eq!(over.len(), DOCUMENT_LIMIT + 1);
        for (from, content_type, expected) in [
            (
                LOOPBACK_V4,
                "application/json",
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            (LOOPBACK_V4, "text/plain", StatusCode::PAYLOAD_TOO_LARGE),
            (REMOTE_V4, "application/json", StatusCode::FORBIDDEN),
        ] {
            let (status, _) = api
                .send_as(Method::POST, path, &over, from, content_type)
                .await;
            assert_eq!(status, expected, "{content_type} from {from}");
        }
    }

    #[tokio::test]
    async fn a_sequence_over_2_mib_is_refused_and_one_of_2_mib_is_stored() {
        assert_eq!(DOCUMENT_LIMIT, 2 * 1024 * 1024);
        let api = Api::new("http-save-limit", false).await;
        let document = sequence_json("W11", "Windows 11", 1);

        assert_too_large(&api, "/task-sequences", &document).await;
        let (status, list) = api.get("/task-sequences").await;
        assert_eq!((status, list.as_str()), (StatusCode::OK, "[]"));

        let largest = padded(&document, DOCUMENT_LIMIT);
        assert_eq!(largest.len(), DOCUMENT_LIMIT);
        let (status, _) = api.save(&largest).await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, _) = api.get("/task-sequences/W11/versions/1").await;
        assert_eq!(status, StatusCode::OK);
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
            let content = content::Store::open(dir.path()).unwrap();
            let router = router(AppState {
                add_ons: open_add_ons(dir.path(), &pool, &content).await.unwrap(),
                pool,
                admin_allow_remote,
                content,
                drivers: DriverFolder::default(),
                ui_dir,
                check_inputs: Arc::new(CheckInputs::default()),
                live: monitor::Live::default(),
                pxe_changed: watch::Sender::default(),
                wimlib_imagex: "wimlib-imagex".into(),
                seven_zip: "7z".into(),
                agent_files: AgentFiles::default(),
                local_admin: LocalAdmin::default(),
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
        "variables": [{"name": "OSDComputerName", "value": {"scalar": "PC-042"}}]}"#;

    fn stored_record() -> Value {
        json!({
            "mac": "00:15:5D:01:02:03",
            "task_sequence": "W11",
            "variables": [{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }],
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
    async fn a_record_over_2_mib_is_refused_and_one_of_2_mib_is_stored() {
        assert_eq!(DOCUMENT_LIMIT, 2 * 1024 * 1024);
        let api = Api::with_sequence("http-pre-staged-limit").await;

        assert_too_large(&api, "/pre-staged-records", RECORD).await;
        assert_eq!(api.records().await, json!([]));

        let largest = padded(RECORD, DOCUMENT_LIMIT);
        assert_eq!(largest.len(), DOCUMENT_LIMIT);
        let (status, _) = api.create_record(&largest).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(api.records().await, json!([stored_record()]));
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
            json!([{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }]),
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
            var(&registered, "OSDComputerName"),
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
            r#"[{"name": "OSDComputerName", "value": "DEFAULT-PC"},
                {"name": "Label", "value": "%OSDComputerName%-x"}]"#,
            json!([{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }]),
        )
        .await;

        let registered = api.registered(&[PC_MAC]).await;

        assert_eq!(
            var(&registered, "OSDComputerName"),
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
            json!([{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }]),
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
                "variables": [{ "name": "OSDComputerName", "value": { "scalar": name } }],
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

    /// A registration of [`PC_MAC`] from a running Windows with `facts`.
    fn registration_with(facts: &Value) -> Value {
        let mut value: Value = serde_json::from_str(&registration(&[PC_MAC])).unwrap();
        value["facts"] = facts.clone();
        value["environment"] = json!("full_os");
        value
    }

    /// Every fact, each with a value.
    fn every_fact() -> Value {
        json!({
            "make": "Contoso",
            "model": "Latitude 7440",
            "sku": "0C0A",
            "baseboard_manufacturer": "Contoso Boards",
            "baseboard_product": "0X9XYZ",
            "chassis_type": { "type": 10 },
            "is_laptop": true,
            "is_desktop": false,
            "is_server": false,
            "is_vm": false,
            "hypervisor_vendor": "",
            "firmware_type": "uefi",
            "secure_boot": true,
            "tpm_version": "2.0",
            "memory_mib": 16384,
            "processor_cores": 10,
            "adapters": [{ "description": "Contoso Gigabit", "mac": PC_MAC }],
            "disks": [{ "number": 0, "size_bytes": 512_110_190_592_u64, "bus_type": 17, "removable": false }],
            "devices": [
                { "hardware_ids": ["PCI\\VEN_8086&DEV_15F9"], "compatible_ids": ["PCI\\CC_0200"] },
                { "hardware_ids": ["ACPI\\MSFT0101"], "compatible_ids": [] },
            ],
        })
    }

    impl Api {
        async fn registered_with(&self, facts: &Value) -> Value {
            let body = registration_with(facts).to_string();
            let (status, answer) = self.register_body(&body, "application/json").await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            answer["registered"].clone()
        }

        /// The stored facts and environment of the one deployment.
        async fn stored_facts(&self) -> (Option<Value>, Option<String>) {
            let (facts, environment): (Option<String>, Option<String>) =
                sqlx::query_as("SELECT facts, environment FROM deployments")
                    .fetch_one(&self.pool)
                    .await
                    .unwrap();
            let facts = facts.map(|facts| serde_json::from_str(&facts).unwrap());
            (facts, environment)
        }
    }

    /// Each variable of the answer as `(name, value, source)`.
    fn all_vars(registered: &Value) -> Vec<(String, Value, Value)> {
        registered["variables"]["vars"]
            .as_array()
            .unwrap()
            .iter()
            .map(|var| {
                (
                    var["name"].as_str().unwrap().to_owned(),
                    var["value"].clone(),
                    var["source"].clone(),
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn each_fact_that_is_one_value_sets_a_variable() {
        let api = Api::with_record("http-facts-all", "[]", json!([])).await;

        let registered = api.registered_with(&every_fact()).await;

        // The adapters, the disks, and the device IDs set none.
        let expected: Vec<(String, Value, Value)> = [
            ("BaseboardManufacturer", "Contoso Boards"),
            ("ChassisType", "10"),
            ("HypervisorVendor", ""),
            ("IsDesktop", "false"),
            ("IsLaptop", "true"),
            ("IsServer", "false"),
            ("IsUEFI", "true"),
            ("IsVM", "false"),
            ("Make", "Contoso"),
            ("Memory", "16384"),
            ("Model", "Latitude 7440"),
            ("ProcessorCores", "10"),
            ("Product", "0X9XYZ"),
            ("SecureBoot", "true"),
            ("SKU", "0C0A"),
            ("TpmVersion", "2.0"),
        ]
        .map(|(name, value)| (name.to_owned(), json!({ "scalar": value }), json!("fact")))
        .into();
        assert_eq!(all_vars(&registered), expected);
        // The deployment holds every fact, the device IDs too.
        assert_eq!(
            api.stored_facts().await,
            (Some(every_fact()), Some("full_os".to_owned()))
        );
    }

    #[tokio::test]
    async fn an_unknown_fact_sets_no_variable() {
        let api = Api::with_record("http-facts-unknown", "[]", json!([])).await;
        // An absent chassis type is known, and an unknown fact is `null` or
        // left out.
        let registered = api
            .registered_with(&json!({
                "make": "Contoso",
                "chassis_type": "absent",
                "tpm_version": null,
            }))
            .await;
        assert_eq!(
            all_vars(&registered),
            [
                (
                    "ChassisType".to_owned(),
                    json!({ "scalar": "" }),
                    json!("fact")
                ),
                (
                    "Make".to_owned(),
                    json!({ "scalar": "Contoso" }),
                    json!("fact")
                ),
            ]
        );
        let (stored, _) = api.stored_facts().await;
        assert_eq!(stored.unwrap()["tpm_version"], Value::Null);
    }

    #[tokio::test]
    async fn a_registration_with_no_facts_sets_no_fact_variable() {
        let api = Api::with_record("http-facts-none", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        assert_eq!(all_vars(&registered), []);
        assert_eq!(api.stored_facts().await, (None, None));
    }

    #[tokio::test]
    async fn a_record_and_a_default_never_replace_a_facts_variable() {
        let api = Api::with_record(
            "http-facts-kept",
            r#"[{"name": "Model", "value": "Default"},
                {"name": "HypervisorVendor", "value": "Default"},
                {"name": "TpmVersion", "value": "2.0"},
                {"name": "OSDComputerName", "value": "%Make%-%IsLaptop%"}]"#,
            json!([
                { "name": "make", "value": { "scalar": "Record" } },
                { "name": "IsVM", "value": { "list": ["Record"] } },
                { "name": "SKU", "value": { "scalar": "Record" } },
            ]),
        )
        .await;
        let mut facts = every_fact();
        facts["tpm_version"] = Value::Null;
        facts["sku"] = Value::Null;

        let registered = api.registered_with(&facts).await;

        let fact = json!("fact");
        for (name, value) in [
            ("Make", "Contoso"),
            ("IsVM", "false"),
            ("Model", "Latitude 7440"),
            // An empty fact is known, so a default does not fill it.
            ("HypervisorVendor", ""),
        ] {
            assert_eq!(
                var(&registered, name),
                (&json!({ "scalar": value }), &fact),
                "{name}"
            );
        }
        // An unknown fact has no variable, so a record or a default sets it.
        assert_eq!(
            var(&registered, "SKU"),
            (
                &json!({ "scalar": "Record" }),
                &json!({ "lookup": "pre_staged" })
            )
        );
        let default = json!("sequence_default");
        assert_eq!(
            var(&registered, "TpmVersion"),
            (&json!({ "scalar": "2.0" }), &default)
        );
        assert_eq!(
            var(&registered, "OSDComputerName"),
            (&json!({ "scalar": "Contoso-true" }), &default)
        );
    }

    #[tokio::test]
    async fn a_wrong_fact_or_a_body_over_2_mib_creates_no_deployment() {
        assert_eq!(REGISTRATION_LIMIT, 2 * 1024 * 1024);
        let api = Api::with_record("http-facts-refused", "[]", json!([])).await;
        for (pointer, value, path) in [
            ("/facts/is_vm", json!("false"), "facts.is_vm"),
            ("/facts/memory_mib", json!(1.5), "facts.memory_mib"),
            ("/facts/tpm_version", json!("3.0"), "facts.tpm_version"),
            ("/facts/adapters/0/mac", json!("x"), "facts.adapters[0].mac"),
            (
                "/facts/disks/0/size_bytes",
                json!("big"),
                "facts.disks[0].size_bytes",
            ),
            (
                "/facts/devices/1/hardware_ids",
                json!([7]),
                "facts.devices[1].hardware_ids[0]",
            ),
            ("/environment", json!("dos"), "environment"),
        ] {
            let mut body = registration_with(&every_fact());
            *body.pointer_mut(pointer).unwrap() = value;
            let (status, answer) = api
                .register_body(&body.to_string(), "application/json")
                .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{pointer}");
            assert_eq!(answer["unreadable"]["path"], path, "{answer}");
        }
        let body = registration_with(&every_fact()).to_string();
        let (status, _) = api
            .register_body(&padded(&body, REGISTRATION_LIMIT + 1), "application/json")
            .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(api.deployments().await, []);

        let (status, _) = api
            .register_body(&padded(&body, REGISTRATION_LIMIT), "application/json")
            .await;
        assert_eq!(status, StatusCode::CREATED);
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
    async fn an_event_batch_over_2_mib_is_refused_and_one_of_2_mib_is_stored() {
        assert_eq!(EVENTS_LIMIT, 2 * 1024 * 1024);
        let api = Api::with_record("http-report-events-limit", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let batch = |number: u64, bytes: usize| {
            let frame = log_batch(&[number], "").len();
            log_batch(&[number], &"x".repeat(bytes - frame))
        };

        let over = batch(1, EVENTS_LIMIT + 1);
        assert_eq!(over.len(), EVENTS_LIMIT + 1);
        assert_eq!(
            api.send_events(&registered, &over).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert!(api.events_of(&registered).await.is_empty());

        let largest = batch(2, EVENTS_LIMIT);
        assert_eq!(largest.len(), EVENTS_LIMIT);
        assert_eq!(
            api.send_events(&registered, &largest).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(api.events_of(&registered).await.len(), 1);
    }

    #[tokio::test]
    async fn a_result_over_2_mib_is_refused_and_one_of_2_mib_is_recorded() {
        assert_eq!(RESULT_LIMIT, 2 * 1024 * 1024);
        let api = Api::with_record("http-report-result-limit", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let failed = |reason: &str| json!({ "failed": { "reason": reason } });
        let frame = failed("").to_string().len();

        let over = failed(&"x".repeat(RESULT_LIMIT + 1 - frame));
        assert_eq!(over.to_string().len(), RESULT_LIMIT + 1);
        let (status, _) = api.send_result(&registered, &over).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let (state, error, _, _) = api.reported(&registered).await;
        assert_eq!((state.as_str(), error), ("running", None));

        let reason = "x".repeat(RESULT_LIMIT - frame);
        let largest = failed(&reason);
        assert_eq!(largest.to_string().len(), RESULT_LIMIT);
        let (status, _) = api.send_result(&registered, &largest).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (state, error, _, _) = api.reported(&registered).await;
        assert_eq!(state, "failed");
        assert!(error == Some(reason), "the stored reason differs");
    }

    #[tokio::test]
    async fn a_shortened_event_is_stored_with_its_mark() {
        let api = Api::with_record("http-report-truncated", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let event = json!({ "log": {
            "node": "00000000-0000-4000-8000-000000000002",
            "severity": "info",
            "text": "the start",
            "truncated": true,
        } });
        let batch = json!({ "events": [{ "number": 1, "event": event }] }).to_string();

        assert_eq!(
            api.send_events(&registered, &batch).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(api.events_of(&registered).await, [(1, event)]);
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

    const STEP: &str = "00000000-0000-4000-8000-000000000002";

    /// A batch with events under these numbers: the step's start, a log
    /// line, or the step's end.
    fn step_batch(events: &[(u64, &str)]) -> String {
        let events: Vec<Value> = events
            .iter()
            .map(|(number, what)| {
                let event = match *what {
                    "start" => json!({ "step_start": {
                        "node": STEP, "kind": "run_powershell", "templates": [],
                    } }),
                    "end" => json!({ "step_end": { "node": STEP, "end": "succeeded" } }),
                    text => json!({ "log": { "node": STEP, "severity": "info", "text": text } }),
                };
                json!({ "number": number, "event": event })
            })
            .collect();
        json!({ "events": events }).to_string()
    }

    /// An open server-sent event stream on the admin API.
    struct Events {
        body: Body,
        buffer: String,
    }

    /// How long a test waits for an event that it expects.
    const EXPECT: std::time::Duration = std::time::Duration::from_secs(10);
    /// How long a test waits to see that no event comes.
    const QUIET: std::time::Duration = std::time::Duration::from_millis(300);

    impl Events {
        /// The next event as `(id, data)`. `None` when the stream ends or
        /// `wait` passes first. Comments are skipped.
        async fn within(&mut self, wait: std::time::Duration) -> Option<(Option<String>, Value)> {
            loop {
                if let Some(end) = self.buffer.find("\n\n") {
                    let block: String = self.buffer.drain(..end + 2).collect();
                    let mut id = None;
                    let mut data = None;
                    for line in block.lines() {
                        if let Some(value) = line.strip_prefix("id: ") {
                            id = Some(value.to_owned());
                        } else if let Some(value) = line.strip_prefix("data: ") {
                            data = Some(serde_json::from_str(value).unwrap());
                        }
                    }
                    match data {
                        Some(data) => return Some((id, data)),
                        None => continue,
                    }
                }
                let frame = tokio::time::timeout(wait, self.body.frame()).await.ok()??;
                let bytes = frame.unwrap().into_data().unwrap();
                self.buffer.push_str(std::str::from_utf8(&bytes).unwrap());
            }
        }

        async fn next(&mut self) -> (Option<String>, Value) {
            self.within(EXPECT).await.expect("an event")
        }

        /// The data of the next `count` events.
        async fn take(&mut self, count: usize) -> Vec<Value> {
            let mut taken = Vec::new();
            for _ in 0..count {
                taken.push(self.next().await.1);
            }
            taken
        }

        async fn assert_quiet(&mut self) {
            if let Some(event) = self.within(QUIET).await {
                panic!("an event came: {event:?}");
            }
        }
    }

    impl Api {
        /// Opens the stream at `path` under the admin API from a loopback
        /// address.
        async fn stream(&self, path: &str, last_event_id: Option<&str>) -> Events {
            let (status, events) = self.try_stream(path, last_event_id, LOOPBACK_V4).await;
            assert_eq!(status, StatusCode::OK);
            events
        }

        async fn try_stream(
            &self,
            path: &str,
            last_event_id: Option<&str>,
            from: &str,
        ) -> (StatusCode, Events) {
            let mut request = Request::builder()
                .uri(format!("{ADMIN_API}{path}"))
                .header(header::ACCEPT, "text/event-stream");
            if let Some(id) = last_event_id {
                request = request.header("last-event-id", id);
            }
            let mut request = request.body(Body::empty()).unwrap();
            let client: SocketAddr = from.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(client));
            let response = self.router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            if status == StatusCode::OK {
                assert_eq!(
                    response.headers()[header::CONTENT_TYPE],
                    "text/event-stream"
                );
            }
            let events = Events {
                body: response.into_body(),
                buffer: String::new(),
            };
            (status, events)
        }

        async fn heartbeat(&self, registered: &Value) {
            let (status, _) = self
                .report(
                    Method::POST,
                    &registered["deployment_id"],
                    "heartbeat",
                    b"",
                    None,
                    Some(&bearer_of(registered)),
                )
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
    }

    #[tokio::test]
    async fn the_deployment_list_shows_each_deployment_and_its_current_step() {
        let api = Api::with_record("http-admin-deployments", "[]", json!([])).await;
        let (status, body) = api.get("/deployments").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "[]"));
        let first = api.registered(&[PC_MAC]).await;
        api.send_result(&first, &json!({ "failed": { "reason": "disk" } }))
            .await;
        let second = api.registered(&[PC_MAC]).await;
        assert_eq!(
            api.send_events(&second, &step_batch(&[(0, "start"), (1, "running")]))
                .await,
            StatusCode::NO_CONTENT
        );
        api.heartbeat(&second).await;

        let (status, body) = api.get("/deployments").await;

        assert_eq!(status, StatusCode::OK);
        let list: Value = serde_json::from_str(&body).unwrap();
        let heartbeat = list[0]["last_heartbeat_at"].as_i64().unwrap();
        let created = list[0]["created_at"].as_i64().unwrap();
        assert_eq!(
            list,
            json!([
                {
                    "id": second["deployment_id"],
                    "mac": PC_MAC,
                    "state": "running",
                    "error": null,
                    "task_sequence": "W11",
                    "version": 1,
                    "current_step": { "node": STEP, "kind": "run_powershell" },
                    "last_heartbeat_at": heartbeat,
                    "created_at": created,
                },
                {
                    "id": first["deployment_id"],
                    "mac": PC_MAC,
                    "state": "failed",
                    "error": "disk",
                    "task_sequence": "W11",
                    "version": 1,
                    "current_step": null,
                    "last_heartbeat_at": null,
                    "created_at": list[1]["created_at"],
                },
            ])
        );
        // The step ends, so no step runs until the next one starts.
        api.send_events(&second, &step_batch(&[(2, "end")])).await;
        let (_, body) = api.get("/deployments").await;
        let list: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(list[0]["current_step"], Value::Null);
    }

    #[tokio::test]
    async fn the_list_stream_sends_each_change_while_the_agent_reports() {
        let api = Api::with_record("http-admin-list-stream", "[]", json!([])).await;
        let first = api.registered(&[PC_MAC]).await;
        let mut list = api.stream("/deployments/stream", None).await;
        let (id, sent) = list.next().await;
        assert_eq!(id, None);
        assert_eq!(sent["id"], first["deployment_id"]);
        assert_eq!(sent["state"], "running");
        list.assert_quiet().await;

        api.send_events(&first, &step_batch(&[(0, "start")])).await;
        let sent = list.next().await.1;
        assert_eq!(sent["id"], first["deployment_id"]);
        assert_eq!(sent["current_step"]["node"], STEP);
        // A log line changes nothing in the list.
        api.send_events(&first, &step_batch(&[(1, "running")]))
            .await;
        list.assert_quiet().await;
        api.heartbeat(&first).await;
        assert!(list.next().await.1["last_heartbeat_at"].is_i64());
        api.send_result(&first, &json!("succeeded")).await;
        let sent = list.next().await.1;
        assert_eq!(sent["state"], "succeeded");
        // A result sent again changes nothing.
        api.send_result(&first, &json!("succeeded")).await;
        list.assert_quiet().await;

        let second = api.registered(&[PC_MAC]).await;
        let sent = list.next().await.1;
        assert_eq!(sent["id"], second["deployment_id"]);
        assert_eq!(sent["state"], "running");
        list.assert_quiet().await;
    }

    #[tokio::test]
    async fn a_deployments_events_are_returned_and_streamed_once_each() {
        let api = Api::with_record("http-admin-events", "[]", json!([])).await;
        let other = api.registered(&[PC_MAC]).await;
        let record = json!({ "mac": OTHER_MAC, "task_sequence": "W11" });
        api.create_record(&record.to_string()).await;
        let mine = api.registered(&[OTHER_MAC]).await;
        let id = mine["deployment_id"].as_str().unwrap();
        let events = format!("/deployments/{id}/events");
        api.send_events(&mine, &step_batch(&[(0, "start"), (1, "one")]))
            .await;
        let mut stream = api.stream(&format!("{events}/stream"), None).await;
        let stored = stream.take(2).await;
        assert_eq!(
            stored
                .iter()
                .map(|event| &event["number"])
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(stored[1]["event"]["log"]["text"], "one");

        // A batch sent twice, and another deployment's events, add nothing.
        api.send_events(&mine, &step_batch(&[(1, "one"), (2, "two")]))
            .await;
        api.send_events(&mine, &step_batch(&[(1, "one"), (2, "two")]))
            .await;
        api.send_events(&other, &step_batch(&[(0, "start")])).await;
        let (seq, sent) = stream.next().await;
        assert_eq!(sent["number"], 2);
        assert_eq!(seq.unwrap(), sent["seq"].to_string());
        stream.assert_quiet().await;

        let (status, body) = api.get(&events).await;
        assert_eq!(status, StatusCode::OK);
        let listed: Value = serde_json::from_str(&body).unwrap();
        let mut expected = stored;
        expected.push(sent);
        assert_eq!(listed, Value::Array(expected));
    }

    #[tokio::test]
    async fn a_stream_that_reconnects_with_last_event_id_gets_each_missed_event_once() {
        let api = Api::with_record("http-admin-events-resume", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = registered["deployment_id"].as_str().unwrap();
        let path = format!("/deployments/{id}/events/stream");
        api.send_events(&registered, &step_batch(&[(0, "start"), (1, "one")]))
            .await;
        let mut stream = api.stream(&path, None).await;
        stream.take(1).await;
        let (last, _) = stream.next().await;
        drop(stream);

        // The client is gone while the agent sends more, and sends one again.
        api.send_events(&registered, &step_batch(&[(2, "two")]))
            .await;
        api.send_events(&registered, &step_batch(&[(1, "one"), (3, "three")]))
            .await;
        let mut stream = api.stream(&path, last.as_deref()).await;

        let missed = stream.take(2).await;
        assert_eq!(
            missed
                .iter()
                .map(|event| &event["number"])
                .collect::<Vec<_>>(),
            [2, 3]
        );
        stream.assert_quiet().await;
        api.send_events(&registered, &step_batch(&[(4, "end")]))
            .await;
        assert_eq!(stream.next().await.1["number"], 4);
    }

    #[tokio::test]
    async fn the_deployment_routes_refuse_an_unknown_deployment_or_event_id() {
        let api = Api::with_record("http-admin-events-refused", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = registered["deployment_id"].as_str().unwrap();
        let unknown = "00000000-0000-4000-8000-0000000000ff";
        for path in [
            format!("/deployments/{unknown}/events"),
            "/deployments/not-an-id/events".to_owned(),
        ] {
            assert_eq!(api.get(&path).await.0, StatusCode::NOT_FOUND, "{path}");
            let (status, _) = api
                .try_stream(&format!("{path}/stream"), None, LOOPBACK_V4)
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        }
        let path = format!("/deployments/{id}/events/stream");
        let (status, _) = api.try_stream(&path, Some("seven"), LOOPBACK_V4).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn the_deployment_routes_refuse_a_remote_client_by_default() {
        let api = Api::with_record("http-admin-deployments-remote", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = registered["deployment_id"].as_str().unwrap();
        for path in [
            "/deployments".to_owned(),
            "/deployments/stream".to_owned(),
            format!("/deployments/{id}/events"),
            format!("/deployments/{id}/events/stream"),
        ] {
            let (status, _) = api.try_stream(&path, None, REMOTE_V4).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
    }

    #[tokio::test]
    async fn a_stop_ends_each_stream() {
        let api = Api::with_record("http-admin-stream-stop", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = registered["deployment_id"].as_str().unwrap();
        let mut list = api.stream("/deployments/stream", None).await;
        list.next().await;
        let mut events = api
            .stream(&format!("/deployments/{id}/events/stream"), None)
            .await;

        api.live.stop();

        for stream in [&mut list, &mut events] {
            let end = tokio::time::timeout(EXPECT, stream.body.frame())
                .await
                .unwrap();
            assert!(end.is_none(), "{end:?}");
        }
    }

    /// PXE settings that differ from the default in every field.
    fn pxe_settings_json() -> Value {
        json!({
            "interfaces": ["00:15:5D:0A:0B:0C", "00:15:5D:0A:0B:0D"],
            "skip_port_67": true,
            "uefi_boot_manager": "signed_2011",
            "bcd_block_size": 1024,
            "bcd_window_size": 16,
            "tftp_retransmit_secs": 3,
            "tftp_retries": 7,
        })
    }

    impl Api {
        async fn put_pxe_settings(&self, settings: &Value) -> (StatusCode, Value) {
            let (status, body) = self
                .send(
                    Method::PUT,
                    "/pxe/settings",
                    &settings.to_string(),
                    LOOPBACK_V4,
                )
                .await;
            (status, serde_json::from_str(&body).unwrap())
        }

        async fn pxe_settings(&self) -> Value {
            let (status, body) = self.get("/pxe/settings").await;
            assert_eq!(status, StatusCode::OK);
            serde_json::from_str(&body).unwrap()
        }
    }

    #[tokio::test]
    async fn the_pxe_settings_are_the_defaults_until_a_change_replaces_them_all() {
        let api = Api::new("http-pxe", false).await;
        assert_eq!(
            api.pxe_settings().await,
            json!({
                "interfaces": [],
                "skip_port_67": false,
                "uefi_boot_manager": "signed_2023",
                "bcd_block_size": 1456,
                "bcd_window_size": 8,
                "tftp_retransmit_secs": 5,
                "tftp_retries": 5,
            })
        );

        let (status, answer) = api.put_pxe_settings(&pxe_settings_json()).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer, json!({ "saved": pxe_settings_json() }));
        assert_eq!(api.pxe_settings().await, pxe_settings_json());
        // A later change replaces every setting again, the interfaces too.
        let mut fewer = pxe_settings_json();
        fewer["interfaces"] = json!([]);
        fewer["bcd_block_size"] = json!(1456);
        assert_eq!(api.put_pxe_settings(&fewer).await.0, StatusCode::OK);
        assert_eq!(api.pxe_settings().await, fewer);
    }

    #[tokio::test]
    async fn a_wrong_pxe_setting_is_refused_with_its_name_and_changes_nothing() {
        let api = Api::new("http-pxe-refused", false).await;
        api.put_pxe_settings(&pxe_settings_json()).await;
        let changes = api.pxe_changed.subscribe();

        for (field, value, path) in [
            ("interfaces", json!("00:15:5D:0A:0B:0C"), "interfaces"),
            (
                "interfaces",
                json!(["00:15:5D:0A:0B:0C", "eth0"]),
                "interfaces[1]",
            ),
            ("interfaces", json!(["00:00:00:00:00:00"]), "interfaces[0]"),
            ("skip_port_67", json!("yes"), "skip_port_67"),
            (
                "uefi_boot_manager",
                json!("signed_2019"),
                "uefi_boot_manager",
            ),
            ("bcd_block_size", json!("1456"), "bcd_block_size"),
            ("bcd_block_size", json!(511), "bcd_block_size"),
            ("bcd_block_size", json!(32769), "bcd_block_size"),
            ("bcd_window_size", json!(1.5), "bcd_window_size"),
            ("bcd_window_size", json!(0), "bcd_window_size"),
            ("bcd_window_size", json!(33), "bcd_window_size"),
            ("tftp_retransmit_secs", json!(null), "tftp_retransmit_secs"),
            ("tftp_retransmit_secs", json!(0), "tftp_retransmit_secs"),
            ("tftp_retransmit_secs", json!(61), "tftp_retransmit_secs"),
            ("tftp_retries", json!(true), "tftp_retries"),
            ("tftp_retries", json!(0), "tftp_retries"),
            ("tftp_retries", json!(21), "tftp_retries"),
            ("tftp_retries", json!(-1), "tftp_retries"),
        ] {
            let mut settings = pxe_settings_json();
            settings[field] = value;
            let (status, answer) = api.put_pxe_settings(&settings).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{settings}");
            assert_eq!(answer["refused"]["path"], path, "{settings}: {answer}");
        }
        // A change gives every setting, and the message names one that it
        // leaves out.
        let mut without = pxe_settings_json();
        without.as_object_mut().unwrap().remove("tftp_retries");
        let (status, answer) = api.put_pxe_settings(&without).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let message = answer["refused"]["message"].as_str().unwrap();
        assert!(message.contains("`tftp_retries`"), "{answer}");
        // A change that is not marked as JSON is refused too.
        let (status, _) = api
            .send_as(
                Method::PUT,
                "/pxe/settings",
                &without.to_string(),
                LOOPBACK_V4,
                "text/plain",
            )
            .await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let (status, _) = api
            .send(
                Method::PUT,
                "/pxe/settings",
                &padded(&pxe_settings_json().to_string(), DOCUMENT_LIMIT + 1),
                LOOPBACK_V4,
            )
            .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

        assert_eq!(api.pxe_settings().await, pxe_settings_json());
        assert!(!changes.has_changed().unwrap());
    }

    #[tokio::test]
    async fn a_saved_pxe_settings_change_wakes_the_channel() {
        let api = Api::new("http-pxe-wake", false).await;
        let mut changes = api.pxe_changed.subscribe();
        assert!(!changes.has_changed().unwrap());

        api.put_pxe_settings(&pxe_settings_json()).await;

        assert!(changes.has_changed().unwrap());
        // The woken receiver reads the settings that the change stored.
        changes.changed().await.unwrap();
        let stored = pxe_settings::read(&api.pool).await.unwrap();
        assert_eq!(serde_json::to_value(stored).unwrap(), pxe_settings_json());
    }

    #[tokio::test]
    async fn the_pxe_settings_routes_refuse_a_remote_client_by_default() {
        let api = Api::new("http-pxe-remote", false).await;
        let before = api.pxe_settings().await;
        for from in [REMOTE_V4, REMOTE_V6] {
            for method in [Method::GET, Method::PUT] {
                let (status, _) = api
                    .send(
                        method.clone(),
                        "/pxe/settings",
                        &pxe_settings_json().to_string(),
                        from,
                    )
                    .await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} from {from}");
            }
        }
        assert_eq!(api.pxe_settings().await, before);
    }

    impl Api {
        /// Ends the deployment `id` from the admin API.
        async fn end(&self, id: &Value) -> (StatusCode, Value) {
            let path = format!("/deployments/{}/end", id.as_str().unwrap());
            let (status, body) = self.send(Method::PUT, &path, "", LOOPBACK_V4).await;
            (status, serde_json::from_str(&body).unwrap_or(Value::Null))
        }
    }

    /// The answer of the end route for a deployment that it ended.
    fn ended_by_admin() -> Value {
        json!({ "failed": { "reason": "an admin ended the deployment" } })
    }

    #[tokio::test]
    async fn an_admin_ends_a_deployment_before_or_after_its_agents_first_call() {
        for (label, called) in [("http-end-unused", false), ("http-end-used", true)] {
            let api = Api::with_record(label, "[]", json!([])).await;
            let first = api.registered(&[PC_MAC]).await;
            if called {
                api.heartbeat(&first).await;
                let (status, _) = api.register(&[PC_MAC]).await;
                assert_eq!(status, StatusCode::CONFLICT);
            }

            let answer = api.end(&first["deployment_id"]).await;

            assert_eq!(answer, (StatusCode::OK, ended_by_admin()), "{label}");
            let (state, error, _, _) = api.reported(&first).await;
            assert_eq!(state, "failed", "{label}");
            assert_eq!(error.as_deref(), Some("an admin ended the deployment"));
            // The PC's next registration plans a new deployment, whose
            // credential works.
            let (status, answer) = api.register(&[PC_MAC]).await;
            assert_eq!(status, StatusCode::CREATED, "{label}: {answer}");
            let next = &answer["registered"];
            assert_ne!(next["deployment_id"], first["deployment_id"]);
            assert_ne!(next["credential"], first["credential"]);
            api.heartbeat(next).await;
            // The end of the first deployment, sent again, leaves the new
            // one running.
            let again = api.end(&first["deployment_id"]).await;
            assert_eq!(again, (StatusCode::OK, ended_by_admin()));
            assert_eq!(api.reported(next).await.0, "running");
        }
    }

    #[tokio::test]
    async fn a_late_report_on_a_deployment_that_an_admin_ended_gets_401() {
        let api = Api::with_record("http-end-late", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        let id = &registered["deployment_id"];
        let bearer = bearer_of(&registered);
        api.send_events(&registered, &step_batch(&[(0, "start")]))
            .await;
        // A time that no later heartbeat could write.
        sqlx::query("UPDATE deployments SET last_heartbeat_at = 7")
            .execute(&api.pool)
            .await
            .unwrap();
        api.end(id).await;
        let events = api.events_of(&registered).await;
        let batch = step_batch(&[(1, "end")]);
        let succeeded = json!("succeeded").to_string();
        let same = ended_by_admin().to_string();

        for (method, route, body) in [
            (Method::POST, "events", batch.as_bytes()),
            (Method::POST, "heartbeat", b"".as_slice()),
            (Method::PUT, "result", succeeded.as_bytes()),
            (Method::PUT, "result", same.as_bytes()),
            (Method::PUT, "log", b"a log".as_slice()),
        ] {
            let (status, _) = api
                .report(
                    method,
                    id,
                    route,
                    body,
                    Some("application/json"),
                    Some(&bearer),
                )
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
        }

        assert_eq!(api.events_of(&registered).await, events);
        assert_eq!(
            api.reported(&registered).await,
            (
                "failed".to_owned(),
                Some("an admin ended the deployment".to_owned()),
                Some(7),
                None
            )
        );
    }

    #[tokio::test]
    async fn a_report_whose_body_arrives_after_an_admins_end_gets_401() {
        let api = Api::with_record("http-end-during-report", "[]", json!([])).await;
        let batch = step_batch(&[(1, "end")]);
        for (method, route, body) in [
            (Method::POST, "events", batch),
            (Method::PUT, "result", json!("succeeded").to_string()),
            (Method::PUT, "log", "a log".to_owned()),
        ] {
            let registered = api.registered(&[PC_MAC]).await;
            let id: uuid::Uuid = registered["deployment_id"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            let pool = api.pool.clone();
            // The route checks the credential before it reads the body, so
            // the admin ends the deployment between the two.
            let body = Body::from_stream(stream::once(async move {
                deployments::end_by_admin(&pool, id).await.unwrap();
                Ok::<_, Infallible>(body)
            }));
            let request = Request::builder()
                .method(method)
                .uri(format!("{AGENT_API}/deployments/{id}/{route}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, bearer_of(&registered))
                .body(body)
                .unwrap();

            let (status, _) = api.agent(request).await;

            assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
            assert_eq!(api.events_of(&registered).await, [], "{route}");
            assert_eq!(
                api.reported(&registered).await,
                (
                    "failed".to_owned(),
                    Some("an admin ended the deployment".to_owned()),
                    None,
                    None
                ),
                "{route}"
            );
        }
    }

    #[tokio::test]
    async fn ending_a_deployment_that_has_ended_changes_nothing() {
        for (label, result, state, error) in [
            ("http-end-succeeded", json!("succeeded"), "succeeded", None),
            (
                "http-end-failed",
                json!({ "failed": { "reason": "step 2 failed" } }),
                "failed",
                Some("step 2 failed"),
            ),
        ] {
            let api = Api::with_record(label, "[]", json!([])).await;
            let registered = api.registered(&[PC_MAC]).await;
            let id = &registered["deployment_id"];
            api.send_result(&registered, &result).await;
            let credentials = api.credentials().await;

            assert_eq!(api.end(id).await, (StatusCode::OK, result), "{label}");

            let error = error.map(str::to_owned);
            let stored = api.reported(&registered).await;
            assert_eq!(stored, (state.to_owned(), error, None, None));
            assert_eq!(api.credentials().await, credentials);
            // The agent uploads its log after it reports its result.
            let bearer = bearer_of(&registered);
            let (status, _) = api
                .report(Method::PUT, id, "log", b"a log", None, Some(&bearer))
                .await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{label}");
        }
    }

    #[tokio::test]
    async fn the_end_route_refuses_an_unknown_deployment_and_a_remote_client() {
        let api = Api::with_record("http-end-refused", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        for unknown in ["00000000-0000-4000-8000-0000000000ff", "not-an-id"] {
            let (status, _) = api.end(&json!(unknown)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
        }
        let id = registered["deployment_id"].as_str().unwrap();
        let path = format!("/deployments/{id}/end");
        let (status, _) = api.send(Method::PUT, &path, "", REMOTE_V4).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(api.reported(&registered).await.0, "running");
    }

    #[tokio::test]
    async fn the_list_stream_sends_a_deployment_that_an_admin_ended() {
        let api = Api::with_record("http-end-stream", "[]", json!([])).await;
        let registered = api.registered(&[PC_MAC]).await;
        api.send_events(&registered, &step_batch(&[(0, "start")]))
            .await;
        let mut list = api.stream("/deployments/stream", None).await;
        assert_eq!(list.next().await.1["current_step"]["node"], STEP);

        api.end(&registered["deployment_id"]).await;

        let sent = list.next().await.1;
        assert_eq!(sent["id"], registered["deployment_id"]);
        assert_eq!(sent["state"], "failed");
        assert_eq!(sent["error"], "an admin ended the deployment");
        // The step never ended, but a deployment that ended runs none.
        assert_eq!(sent["current_step"], Value::Null);
        // Ending it again changes nothing.
        api.end(&registered["deployment_id"]).await;
        list.assert_quiet().await;
    }
}

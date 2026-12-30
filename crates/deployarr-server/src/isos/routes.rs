//! The admin API's routes for Windows ISOs.

use std::path::PathBuf;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::IsoImporter;
use crate::http::{AppState, DOCUMENT_LIMIT, internal, json};
use crate::os_images::routes::{failed, read_body};
use crate::os_images::{Choice, SourceEdition};

/// What the answer to a body of another type calls a request.
const WHAT: &str = "an ISO request";

/// The routes, for the admin API's router, which gives them its loopback
/// rule.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/isos", get(list_isos))
        .route("/isos/editions", post(list_editions))
        .route("/isos/import", post(import))
        .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT))
}

impl AppState {
    fn iso_importer(&self) -> IsoImporter<'_> {
        IsoImporter {
            importer: self.importer(),
            seven_zip: &self.seven_zip,
        }
    }
}

/// `GET /isos`: each imported ISO as a [`super::Iso`], by name.
async fn list_isos(State(state): State<AppState>) -> Response {
    match super::list(&state.pool).await {
        Ok(isos) => json(StatusCode::OK, &isos),
        Err(error) => internal(&error),
    }
}

/// The body of [`list_editions`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    path: PathBuf,
}

/// The body of [`import`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    path: PathBuf,
    name: String,
    editions: Vec<Choice>,
}

/// `POST /isos/editions`: the editions of the ISO at the absolute `path` on
/// the server host, as `{"editions": [...]}`, each a [`SourceEdition`].
/// Answers 422 when the body does not parse or the file is no readable
/// Windows ISO, and 500 with `{"failed": {"message"}}` when the server cannot
/// run a tool or cannot extract the ISO's image.
async fn list_editions(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    #[derive(Serialize)]
    struct Answer {
        editions: Vec<SourceEdition>,
    }
    let source: Source = match read_body(&headers, &body, WHAT) {
        Ok(source) => source,
        Err(response) => return *response,
    };
    match state.iso_importer().editions(&source.path).await {
        Ok(editions) => json(StatusCode::OK, &Answer { editions }),
        Err(error) => failed(error),
    }
}

/// `POST /isos/import`: imports the ISO at `path` under `name`, as
/// [`IsoImporter::import`] says. Answers 200 with a [`super::IsoImport`].
/// Answers 422 and 500 as [`list_editions`] does, and then it stored nothing.
///
/// The answer comes when the import ends. A client that closes the
/// connection stops the import.
async fn import(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    let import: Import = match read_body(&headers, &body, WHAT) {
        Ok(import) => import,
        Err(response) => return *response,
    };
    let now = OffsetDateTime::now_utc();
    match state
        .iso_importer()
        .import(&import.path, &import.name, &import.editions, now)
        .await
    {
        Ok(imported) => json(StatusCode::OK, &imported),
        Err(error) => failed(error),
    }
}

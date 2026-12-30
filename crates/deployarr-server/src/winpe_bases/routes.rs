//! The admin API's routes for WinPE bases.

use std::path::PathBuf;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::Deserialize;
use time::OffsetDateTime;

use crate::http::{AppState, DOCUMENT_LIMIT, internal, json};
use crate::os_images::routes::{failed, read_body};

/// The routes, for the admin API's router, which gives them its loopback
/// rule.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/winpe-bases", get(list_bases))
        .route("/winpe-bases/import", post(import))
        .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT))
}

/// `GET /winpe-bases`: each stored base as a [`super::WinPeBase`], by name.
async fn list_bases(State(state): State<AppState>) -> Response {
    match super::list(&state.pool).await {
        Ok(bases) => json(StatusCode::OK, &bases),
        Err(error) => internal(&error),
    }
}

/// The body of [`import`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    path: PathBuf,
    name: String,
}

/// `POST /winpe-bases/import`: imports the file at the absolute `path` on the
/// server host as the base `name`, as [`super::import`] says. Answers 200 with
/// the base as the list writes it. Answers 422 when the body does not parse
/// or the server refuses the file, and 500 with `{"failed": {"message"}}` when
/// the server cannot run `wimlib-imagex` or cannot store the file. With a 422
/// or a 500 it stored nothing.
///
/// The answer comes when the import ends. A client that closes the
/// connection stops the import.
async fn import(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    let import: Import = match read_body(&headers, &body, "a WinPE base request") {
        Ok(import) => import,
        Err(response) => return *response,
    };
    let now = OffsetDateTime::now_utc();
    match super::import(&state.importer(), &import.path, &import.name, now).await {
        Ok(base) => json(StatusCode::OK, &base),
        Err(error) => failed(error),
    }
}

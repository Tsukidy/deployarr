//! The admin API's routes for OS images.

use std::path::PathBuf;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tracing::error;

use super::{Choice, ImportError, Imported, Importer, SourceEdition};
use crate::http::{
    AppState, DOCUMENT_LIMIT, internal, is_json, json, not_json, parse_json, refused, unreadable,
};

/// What the answer to a body of another type calls a request.
const WHAT: &str = "an OS image request";

/// The routes, for the admin API's router, which gives them its loopback
/// rule.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/os-images", get(list_images))
        .route("/os-images/editions", post(list_editions))
        .route("/os-images/import", post(import))
        .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT))
}

impl AppState {
    pub(crate) fn importer(&self) -> Importer<'_> {
        Importer {
            pool: &self.pool,
            store: &self.content,
            wimlib_imagex: &self.wimlib_imagex,
        }
    }
}

/// `GET /os-images`: each stored image as an [`super::OsImage`], by name.
async fn list_images(State(state): State<AppState>) -> Response {
    match super::list(&state.pool).await {
        Ok(images) => json(StatusCode::OK, &images),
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
    editions: Vec<Choice>,
}

/// `POST /os-images/editions`: the editions of the WIM or ESD file at the
/// absolute `path` on the server host, as `{"editions": [...]}`, each a
/// [`SourceEdition`]. Answers 422 when the body does not parse or the file is
/// no readable image, and 500 with `{"failed": {"message"}}` when the server
/// cannot run `wimlib-imagex` or its run does not reach its end.
///
/// It is a `POST` with a JSON body, for the reason that `save_sequence`
/// gives, so a web page on another origin cannot make the server open a file.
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
    match state.importer().editions(&source.path).await {
        Ok(editions) => json(StatusCode::OK, &Answer { editions }),
        Err(error) => failed(error),
    }
}

/// `POST /os-images/import`: imports the chosen editions of the file at
/// `path`, as [`Importer::import`] says. Answers 200 with `{"editions":
/// [...]}`, each an [`Imported`], in the order of the request. Answers 422
/// and 500 as [`list_editions`] does, and then it stored nothing.
///
/// The answer comes when the import ends. A client that closes the
/// connection stops the import.
async fn import(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    #[derive(Serialize)]
    struct Answer {
        editions: Vec<Imported>,
    }
    let import: Import = match read_body(&headers, &body, WHAT) {
        Ok(import) => import,
        Err(response) => return *response,
    };
    let imported = state
        .importer()
        .import(&import.path, &import.editions, OffsetDateTime::now_utc())
        .await;
    match imported {
        Ok(editions) => json(StatusCode::OK, &Answer { editions }),
        Err(error) => failed(error),
    }
}

/// Reads the JSON body of an import. `what` names the request in the answer to
/// a body of another type.
pub(crate) fn read_body<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: &str,
    what: &str,
) -> Result<T, Box<Response>> {
    if !is_json(headers) {
        return Err(Box::new(not_json(what)));
    }
    parse_json(body).map_err(|(path, message)| Box::new(unreadable(path, message)))
}

/// The answer to an import that stored nothing.
pub(crate) fn failed(error: ImportError) -> Response {
    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Answer {
        Failed { message: String },
    }
    match error {
        ImportError::Refused(refusal) => refused(StatusCode::UNPROCESSABLE_ENTITY, refusal),
        // The admin can fix this one, such as by installing wimlib, so the
        // answer holds the message.
        ImportError::Failed(error) => {
            let message = format!("{error:#}");
            error!(error = message, "an image import or build failed");
            json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &Answer::Failed { message },
            )
        }
    }
}

//! The admin API's routes for boot images.

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use time::OffsetDateTime;

use super::BuildRequest;
use crate::http::{AppState, DOCUMENT_LIMIT, internal, json};
use crate::os_images::routes::{failed, read_body};

/// The routes, for the admin API's router, which gives them its loopback
/// rule.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/boot-images", get(list_images).post(build))
        .layer(DefaultBodyLimit::max(DOCUMENT_LIMIT))
}

/// `GET /boot-images`: each stored boot image as a [`super::BootImage`],
/// newest first.
async fn list_images(State(state): State<AppState>) -> Response {
    match super::list(&state.pool).await {
        Ok(images) => json(StatusCode::OK, &images),
        Err(error) => internal(&error),
    }
}

/// `POST /boot-images`: builds a boot image, as [`super::build`] says.
/// Answers 200 with the image as the list writes it, also when the server
/// held it. Answers 422 when the body does not parse or the server cannot use
/// the base, and 500 with `{"failed": {"message"}}` when a step of the build
/// fails. With a 422 or a 500 it stored nothing.
///
/// The answer comes when the build ends. A client that closes the connection
/// stops the build.
async fn build(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    let request: BuildRequest = match read_body(&headers, &body, "a boot image request") {
        Ok(request) => request,
        Err(response) => return *response,
    };
    let now = OffsetDateTime::now_utc();
    match super::build(&state.importer(), &state.agent_files, &request, now).await {
        Ok(image) => json(StatusCode::OK, &image),
        Err(error) => failed(error),
    }
}

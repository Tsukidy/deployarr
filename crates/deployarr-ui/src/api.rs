//! Calls to the admin API. In the browser they use `fetch`. On any other
//! target the UI only renders for tests, so each call fails, and the
//! crate's tests answer calls from a fake server instead. There [`spawn`]
//! polls the task once and drops it if it has not finished.
//!
//! Each call reads the answer into typed values with the functions in
//! [`crate::editor`].

use core::future::Future;

use deployarr_core::save::{CheckInputs, SaveAnswer, SequenceSummary};
use deployarr_core::sequence::TaskSequenceId;

use crate::editor::{self, ApiError, CHECK_INPUTS_URL, SEQUENCES_URL};

/// Lists each stored sequence with its latest version.
pub async fn list() -> Result<Vec<SequenceSummary>, ApiError> {
    let (status, body) = imp::get(SEQUENCES_URL).await?;
    editor::read_list(status, &body)
}

/// The catalog, images, and readiness defaults that the server's save check
/// reads.
pub async fn check_inputs() -> Result<CheckInputs, ApiError> {
    let (status, body) = imp::get(CHECK_INPUTS_URL).await?;
    editor::read_check_inputs(status, &body)
}

/// The JSON of one version, indented for the editor.
pub async fn version(id: &TaskSequenceId, version: u32) -> Result<String, ApiError> {
    let (status, body) = imp::get(&editor::version_url(id, version)).await?;
    editor::read_version(status, &body)
}

/// Saves `json` as the next version of its sequence.
pub async fn save(json: String) -> Result<SaveAnswer, ApiError> {
    let (status, body) = imp::post_json(SEQUENCES_URL, json).await?;
    editor::read_save(status, &body)
}

/// Runs `task` in the browser's event loop.
pub fn spawn(task: impl Future<Output = ()> + 'static) {
    imp::spawn(task);
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use core::future::Future;

    use gloo_net::http::{Request, Response};

    use crate::editor::ApiError;

    fn failed(error: &gloo_net::Error) -> ApiError {
        ApiError::new(format!("the request to the server failed: {error}"))
    }

    async fn read(response: Response) -> Result<(u16, String), ApiError> {
        let status = response.status();
        let body = response.text().await.map_err(|error| failed(&error))?;
        Ok((status, body))
    }

    pub async fn get(url: &str) -> Result<(u16, String), ApiError> {
        let response = Request::get(url)
            .send()
            .await
            .map_err(|error| failed(&error))?;
        read(response).await
    }

    /// The server takes a save only with this content type, which a page on
    /// another origin cannot send without a CORS preflight.
    pub async fn post_json(url: &str, body: String) -> Result<(u16, String), ApiError> {
        let response = Request::post(url)
            .header("Content-Type", "application/json")
            .body(body)
            .map_err(|error| failed(&error))?
            .send()
            .await
            .map_err(|error| failed(&error))?;
        read(response).await
    }

    pub fn spawn(task: impl Future<Output = ()> + 'static) {
        leptos::task::spawn_local(task);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Waker};

    use crate::editor::ApiError;

    fn no_browser() -> ApiError {
        ApiError::new("the UI calls the admin API only in a browser")
    }

    #[cfg(not(test))]
    fn answer(_method: &str, _url: &str, _body: Option<String>) -> Result<(u16, String), ApiError> {
        Err(no_browser())
    }

    #[cfg(test)]
    fn answer(method: &str, url: &str, body: Option<String>) -> Result<(u16, String), ApiError> {
        super::fake::take(method, url, body).ok_or_else(no_browser)
    }

    pub async fn get(url: &str) -> Result<(u16, String), ApiError> {
        answer("GET", url, None)
    }

    pub async fn post_json(url: &str, body: String) -> Result<(u16, String), ApiError> {
        answer("POST", url, Some(body))
    }

    /// Each call above answers at once, so one poll finishes a task that
    /// makes only those calls.
    pub fn spawn(task: impl Future<Output = ()> + 'static) {
        let task = pin!(task);
        let _ = task.poll(&mut Context::from_waker(Waker::noop()));
    }
}

/// A fake admin API for the crate's tests. Each test runs on its own
/// thread, so each has its own answers.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod fake {
    use std::cell::RefCell;

    struct Answer {
        method: &'static str,
        url: String,
        status: u16,
        body: String,
    }

    std::thread_local! {
        static ANSWERS: RefCell<Vec<Answer>> = const { RefCell::new(Vec::new()) };
        static POSTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// Answers the next `method` request to `url` with `status` and `body`.
    pub fn answer(method: &'static str, url: &str, status: u16, body: &str) {
        ANSWERS.with_borrow_mut(|answers| {
            answers.push(Answer {
                method,
                url: url.to_owned(),
                status,
                body: body.to_owned(),
            });
        });
    }

    /// The body of each `POST`, in the order the UI sent them.
    pub fn posted() -> Vec<String> {
        POSTED.with_borrow(Clone::clone)
    }

    pub(super) fn take(method: &str, url: &str, body: Option<String>) -> Option<(u16, String)> {
        if let Some(body) = body {
            POSTED.with_borrow_mut(|posted| posted.push(body));
        }
        ANSWERS.with_borrow_mut(|answers| {
            let at = answers
                .iter()
                .position(|answer| answer.method == method && answer.url == url)?;
            let answer = answers.remove(at);
            Some((answer.status, answer.body))
        })
    }
}

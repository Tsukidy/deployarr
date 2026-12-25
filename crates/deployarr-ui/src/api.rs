//! Calls to the admin API. In the browser they use `fetch`. On any other
//! target the UI only renders for tests, so each call fails, and the
//! crate's tests answer calls from a fake server instead. There [`spawn`]
//! polls the task once and drops it if it has not finished.
//!
//! Each call reads the answer into typed values with the functions in
//! [`crate::editor`].
//!
//! [`subscribe`] opens a server-sent event stream with the browser's
//! `EventSource`, which reconnects by itself after a dropped connection. On
//! any other target the crate's tests feed recorded events through it.

use core::future::Future;

use deployarr_core::save::{CheckInputs, SaveAnswer, SequenceSummary};
use deployarr_core::sequence::{AuthoredSequence, TaskSequenceId};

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

/// One version, read into the core types.
pub async fn sequence(id: &TaskSequenceId, version: u32) -> Result<AuthoredSequence, ApiError> {
    let (status, body) = imp::get(&editor::version_url(id, version)).await?;
    editor::read_sequence(status, &body)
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

/// What a server-sent event stream delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed {
    /// The stream opened, or opened again after it dropped.
    Open,
    /// The data of one event.
    Message(String),
    /// The connection dropped, and the browser reconnects.
    Reconnecting,
    /// The stream closed for good, such as when the server answered 404.
    Closed,
}

/// Opens the server-sent event stream at `url` and hands each [`Feed`] to
/// `on_feed`. The stream closes when the reactive owner that opened it is
/// cleaned up, such as when its screen goes.
pub fn subscribe(url: &str, on_feed: impl Fn(Feed) + 'static) {
    imp::subscribe(url, on_feed);
}

/// The time in the browser, in whole seconds since the Unix epoch.
pub fn now() -> i64 {
    imp::now()
}

/// Runs `tick` every `secs` seconds until the reactive owner that called
/// this is cleaned up. Outside a browser it never runs.
pub fn every(secs: u64, tick: impl Fn() + 'static) {
    imp::every(secs, tick);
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

    pub fn subscribe(url: &str, on_feed: impl Fn(super::Feed) + 'static) {
        use std::rc::Rc;

        use leptos::prelude::{StoredValue, WithValue, on_cleanup};
        use wasm_bindgen::JsCast;
        use wasm_bindgen::closure::Closure;
        use web_sys::{EventSource, MessageEvent};

        use super::Feed;

        let source = match EventSource::new(url) {
            Ok(source) => source,
            Err(_) => {
                on_feed(Feed::Closed);
                return;
            }
        };
        let on_feed = Rc::new(on_feed);
        let feed = Rc::clone(&on_feed);
        let on_open = Closure::<dyn Fn()>::new(move || feed(Feed::Open));
        let feed = Rc::clone(&on_feed);
        let on_message = Closure::<dyn Fn(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(data) = event.data().as_string() {
                feed(Feed::Message(data));
            }
        });
        let feed = on_feed;
        let errored = source.clone();
        let on_error = Closure::<dyn Fn()>::new(move || {
            feed(if errored.ready_state() == EventSource::CLOSED {
                Feed::Closed
            } else {
                Feed::Reconnecting
            });
        });
        source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        source.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        source.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        // The closures live as long as the stream.
        let open = StoredValue::new_local((source, on_open, on_message, on_error));
        on_cleanup(move || {
            open.try_with_value(|(source, ..)| {
                source.set_onopen(None);
                source.set_onmessage(None);
                source.set_onerror(None);
                source.close();
            });
        });
    }

    pub fn now() -> i64 {
        // `Date.now()` counts milliseconds, well inside an `f64`'s exact
        // integers, and `as` drops the fraction of a second.
        (web_sys::js_sys::Date::now() / 1000.0) as i64
    }

    pub fn every(secs: u64, tick: impl Fn() + 'static) {
        use leptos::prelude::{on_cleanup, set_interval_with_handle};

        if let Ok(handle) = set_interval_with_handle(tick, core::time::Duration::from_secs(secs)) {
            on_cleanup(move || handle.clear());
        }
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

    /// Outside a browser no stream opens, so the stream closes at once.
    #[cfg(not(test))]
    pub fn subscribe(_url: &str, on_feed: impl Fn(super::Feed) + 'static) {
        on_feed(super::Feed::Closed);
    }

    /// In the tests, the fake hands over the stream's recorded feed at once.
    #[cfg(test)]
    pub fn subscribe(url: &str, on_feed: impl Fn(super::Feed) + 'static) {
        for feed in super::fake::take_stream(url) {
            on_feed(feed);
        }
    }

    pub fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            })
    }

    pub fn every(_secs: u64, _tick: impl Fn() + 'static) {}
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
        static FETCHED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static POSTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static STREAMS: RefCell<Vec<(String, Vec<Feed>)>> = const { RefCell::new(Vec::new()) };
    }

    use super::Feed;

    /// Feeds the next stream that opens `url`: [`Feed::Open`], then each
    /// event's `data`, in order.
    pub fn stream(url: &str, data: &[&str]) {
        let mut feed = vec![Feed::Open];
        feed.extend(data.iter().map(|data| Feed::Message((*data).to_owned())));
        STREAMS.with_borrow_mut(|streams| streams.push((url.to_owned(), feed)));
    }

    /// The recorded feed of the next stream that opens `url`. With none,
    /// the stream closes at once, as a 404 closes it in a browser.
    pub(super) fn take_stream(url: &str) -> Vec<Feed> {
        STREAMS.with_borrow_mut(|streams| {
            match streams.iter().position(|(stream, _)| stream == url) {
                Some(at) => streams.remove(at).1,
                None => vec![Feed::Closed],
            }
        })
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

    /// The URL of each `GET`, in the order the UI sent them.
    pub fn fetched() -> Vec<String> {
        FETCHED.with_borrow(Clone::clone)
    }

    pub(super) fn take(method: &str, url: &str, body: Option<String>) -> Option<(u16, String)> {
        if method == "GET" {
            FETCHED.with_borrow_mut(|fetched| fetched.push(url.to_owned()));
        }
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

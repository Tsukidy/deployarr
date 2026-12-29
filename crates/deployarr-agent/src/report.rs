//! The agent's reports to the server: the events of a run, a heartbeat on a
//! timer, and at the end the deployment's result and the CMTrace log.
//!
//! [`ServerEvents`] is the [`EventSink`] of a deployment that the server
//! sent. It numbers each event, which the engine has already redacted,
//! appends it to the event queue file in the state folder, and queues it for
//! the [`Reporter`]'s thread. That thread sends the queue in batches, with
//! retries, and a heartbeat on a timer. A step never waits for the server.
//! An event too large for a batch goes with only the start of its text,
//! marked as truncated. A failed result with a reason that is too large goes
//! with only the start of it and a note.
//!
//! The queue file outlives a restart of Windows and a crash, so the next run
//! sends the events that the server has neither accepted nor refused, under
//! their numbers. When the server refuses a batch for what it holds, the agent
//! leaves out only the refused events, with a warning.
//! `docs/architecture/agent.md#agent` holds the rules.

use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use deployarr_core::agent_api::{
    self as api, Credential, DeploymentResult, EventBatch, HEARTBEAT_INTERVAL_SECS, NumberedEvent,
};
use deployarr_engine::{DeploymentId, Event, EventSink, Severity, StepEnd};
use serde::Serialize;

use crate::registration::write_replacing;
use crate::server::{ReportBody, ReportMethod, Retry, ServerClient, explain};

#[cfg(test)]
mod tests;

/// The event queue file in the state folder. Each record is one
/// [`NumberedEvent`] as JSON, after a newline, so a record that a crash tore
/// does not take the next one with it, and the reader skips it.
pub const EVENTS_FILE: &str = "events.jsonl";

/// The file in the state folder that holds the highest event number that the
/// server accepted or refused for good, as decimal text. Every lower number
/// was accepted or left out before it, so the next run sends none of them.
pub const SENT_FILE: &str = "events-sent";

/// The most events in one batch.
pub const BATCH_EVENTS: usize = 256;

/// The most bytes of one batch, as JSON. The server refuses a batch over
/// 2 MiB.
pub const BATCH_BYTES: usize = 1024 * 1024;

/// The JSON of a batch around its events.
const BATCH_FRAME: usize = br#"{"events":[]}"#.len();

/// The most bytes of one event, as JSON: what fits in a batch of its own. A
/// longer event is shortened before it is queued.
const EVENT_BYTES: usize = BATCH_BYTES - BATCH_FRAME;

/// The most bytes of the deployment's result, as JSON. A longer failed result
/// is shortened before it is sent. The server refuses a result over 2 MiB.
pub const RESULT_BYTES: usize = BATCH_BYTES;

/// The end of a reason that the agent shortened.
const SHORTENED_NOTE: &str =
    " [The agent shortened this reason. The CMTrace log holds the whole reason.]";

/// The most bytes of the CMTrace log that the agent uploads, the server's
/// limit. A deployment's longer part of the log is sent as its last this many
/// bytes.
pub const LOG_LIMIT: u64 = 32 * 1024 * 1024;

/// The wait before the thread sends a batch again after a failed send. Each
/// later wait doubles it, up to [`SEND_MAX_RETRY_DELAY`].
pub const SEND_FIRST_RETRY_DELAY: Duration = Duration::from_secs(5);

/// The longest wait between two tries of a batch.
pub const SEND_MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

/// How many times the agent tries each report at the end of a run, the first
/// try included.
pub const END_ATTEMPTS: u32 = 4;

/// The wait before the second try of a report at the end of a run. Each
/// later wait doubles it.
pub const END_FIRST_RETRY_DELAY: Duration = Duration::from_secs(5);

/// The timing of the reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// The time between two heartbeats.
    pub heartbeat: Duration,
    /// The wait after the first failed send of a batch.
    pub first_delay: Duration,
    /// The longest wait between two tries of a batch.
    pub max_delay: Duration,
    /// How the agent tries each report at the end of a run.
    pub end: Retry,
}

impl Settings {
    /// The agent's timing, from the constants above.
    pub const AGENT: Self = Self {
        heartbeat: Duration::from_secs(HEARTBEAT_INTERVAL_SECS),
        first_delay: SEND_FIRST_RETRY_DELAY,
        max_delay: SEND_MAX_RETRY_DELAY,
        end: Retry {
            attempts: END_ATTEMPTS,
            first_delay: END_FIRST_RETRY_DELAY,
        },
    };
}

/// The wire form of an engine event.
pub fn wire(event: &Event) -> api::Event {
    match event {
        Event::StepStart {
            node,
            kind,
            templates,
        } => api::Event::StepStart {
            node: *node,
            kind: *kind,
            templates: templates.clone(),
            truncated: false,
        },
        Event::StepEnd { node, end } => api::Event::StepEnd {
            node: *node,
            end: match end {
                StepEnd::Succeeded => api::StepEnd::Succeeded,
                StepEnd::Failed { reason } => api::StepEnd::Failed {
                    reason: reason.clone(),
                    truncated: false,
                },
                StepEnd::Reboot { rerun } => api::StepEnd::Reboot { rerun: *rerun },
            },
        },
        Event::Log {
            node,
            severity,
            text,
        } => api::Event::Log {
            node: *node,
            severity: match severity {
                Severity::Info => api::Severity::Info,
                Severity::Warning => api::Severity::Warning,
                Severity::Error => api::Severity::Error,
            },
            text: text.clone(),
            truncated: false,
        },
    }
}

/// A report that the server did not accept. Its text holds no credential.
#[derive(Debug)]
pub enum ReportError {
    /// The server answered with this status.
    Status(u16),
    /// The call failed before an answer, such as a server that is down or a
    /// call that timed out.
    Send(ureq::Error),
    /// The event queue file could not be flushed to disk, so the agent did
    /// not send its events.
    Queue(io::Error),
}

impl ReportError {
    /// Whether a later try can succeed: a failed call, a timeout, or a
    /// status that says the server could not take the report now.
    fn is_transient(&self) -> bool {
        match self {
            Self::Status(status) => *status >= 500 || matches!(status, 408 | 429),
            Self::Send(_) | Self::Queue(_) => true,
        }
    }

    /// The status, when it says that the server refuses the batch for what
    /// it holds: 413, or 422. Any other status, such as 401, does not depend
    /// on the batch, so no event is left out for it.
    fn refused_content(&self) -> Option<u16> {
        match self {
            Self::Status(status @ (413 | 422)) => Some(*status),
            _ => None,
        }
    }
}

impl fmt::Display for ReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(status) => write!(f, "the server answered status {status}"),
            Self::Send(error) => f.write_str(&explain(error)),
            Self::Queue(error) => write!(f, "cannot flush the event queue file: {error}"),
        }
    }
}

impl std::error::Error for ReportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Status(_) => None,
            Self::Send(error) => Some(error),
            Self::Queue(error) => Some(error),
        }
    }
}

/// What the reports at the end of a run did.
#[derive(Debug)]
pub struct EndReports {
    /// The events that were still queued.
    pub events: Result<(), ReportError>,
    /// A warning for each event that the server refused and the agent left
    /// out, for the CMTrace log, when [`ServerEvents::take_warnings`] did
    /// not give it. It holds none of the event's text.
    pub left_out: Vec<String>,
    pub result: Result<(), ReportError>,
    /// The CMTrace log. `None` when the agent had no log to send.
    pub log: Option<Result<(), ReportError>>,
}

/// The events that the queue holds and the server has not accepted, and the
/// lock that guards them.
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

struct Queue {
    events: VecDeque<NumberedEvent>,
    /// The parts of a refused batch that are still to send, each as its
    /// number of events. The last one is at the front of `events`, and the
    /// others follow it, from last to first.
    parts: Vec<usize>,
    /// The warnings about the events that the server refused.
    warnings: Vec<String>,
    /// Set when the [`Reporter`] stops its thread.
    stop: bool,
    /// Set when the [`Reporter`] is dropped. Nobody may read a later
    /// warning, so the thread then leaves out no event, and the next run
    /// sends it again.
    dropped: bool,
}

impl Queue {
    /// The next events to send: the next part of a refused batch, or a new
    /// batch.
    fn next_batch(&self) -> Vec<NumberedEvent> {
        match self.parts.last() {
            Some(&part) => self.events.iter().take(part).cloned().collect(),
            None => take_batch(&self.events),
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The calls of the reports, with what each needs.
#[derive(Debug, Clone)]
struct Calls {
    client: ServerClient,
    deployment: DeploymentId,
    credential: Credential,
    /// The event queue file, flushed to disk before each batch is sent.
    queue_file: Arc<File>,
    /// The [`SENT_FILE`].
    sent_file: PathBuf,
}

impl Calls {
    fn path(&self, route: &str) -> String {
        format!("/deployments/{}/{route}", self.deployment.0)
    }

    fn call(
        &self,
        method: ReportMethod,
        route: &str,
        body: ReportBody<'_>,
    ) -> Result<(), ReportError> {
        match self
            .client
            .report(method, &self.path(route), &self.credential, body)
        {
            Ok(204) => Ok(()),
            Ok(status) => Err(ReportError::Status(status)),
            Err(error) => Err(ReportError::Send(error)),
        }
    }

    /// Sends `batch`. The queue file is flushed to disk first, so a number
    /// reaches the server only after the event that holds it is on disk,
    /// and the next run never gives the number to another event. After the
    /// server accepts it, the batch's last number goes to the sent file.
    fn send_batch(&self, batch: &[NumberedEvent]) -> Result<(), ReportError> {
        let Some(last) = batch.last() else {
            return Ok(());
        };
        self.queue_file.sync_all().map_err(ReportError::Queue)?;
        let body = serde_json::to_vec(&EventBatch {
            events: batch.to_vec(),
        })
        .expect("an event batch serializes");
        self.call(ReportMethod::Post, "events", ReportBody::Json(&body))?;
        self.write_sent(last.number);
        Ok(())
    }

    /// Writes `number` to the sent file. When the write fails, the next run
    /// sends the events again, and the server stores each event once.
    fn write_sent(&self, number: u64) {
        let _ = write_replacing(&self.sent_file, number.to_string().as_bytes());
    }

    /// Sends `batch`, which is [`Queue::next_batch`], and takes the events
    /// that the server accepted off the queue.
    ///
    /// When the server refuses a batch for what it holds, this queues its two
    /// halves as the next batches, so the agent narrows it down to the
    /// refused events. It leaves out an event that is refused alone, with a
    /// warning. Both give `Ok`. An error leaves the queue as it is.
    fn send_queued(&self, shared: &Shared, batch: &[NumberedEvent]) -> Result<(), ReportError> {
        let refused = match self.send_batch(batch) {
            Ok(()) => None,
            Err(error) => Some(error.refused_content().ok_or(error)?),
        };
        // Only one thread at a time sends and removes events, and the sink
        // adds them at the back, so the batch is still at the front.
        let mut queue = shared.lock();
        match (refused, batch) {
            (Some(status), [event]) => {
                if queue.dropped {
                    return Ok(());
                }
                queue.warnings.push(format!(
                    "the server refused {} with status {status}, so the server does not get it. This log holds it.",
                    describe(event)
                ));
                queue.events.pop_front();
                queue.parts.pop();
                drop(queue);
                self.write_sent(event.number);
            }
            (Some(_), _) => {
                let half = batch.len() / 2;
                queue.parts.pop();
                queue.parts.extend([batch.len() - half, half]);
            }
            (None, _) => {
                queue.events.drain(..batch.len());
                queue.parts.pop();
            }
        }
        Ok(())
    }

    fn heartbeat(&self) -> Result<(), ReportError> {
        self.call(ReportMethod::Post, "heartbeat", ReportBody::Empty)
    }

    fn result(&self, result: &DeploymentResult) -> Result<(), ReportError> {
        let body = serde_json::to_vec(result).expect("a result serializes");
        self.call(ReportMethod::Put, "result", ReportBody::Json(&body))
    }

    fn log(&self, log: &[u8]) -> Result<(), ReportError> {
        self.call(ReportMethod::Put, "log", ReportBody::Bytes(log))
    }
}

/// The first events of `queue` that fit in one batch: at most
/// [`BATCH_EVENTS`], and at most [`BATCH_BYTES`] of JSON. It holds at least
/// one event, because [`admit`] lets no event into the queue that does not
/// fit in a batch of its own.
fn take_batch(queue: &VecDeque<NumberedEvent>) -> Vec<NumberedEvent> {
    let mut batch = Vec::new();
    let mut bytes = BATCH_FRAME;
    for event in queue.iter().take(BATCH_EVENTS) {
        // Each event but the first has a comma before it.
        let size = json_size(event) + usize::from(!batch.is_empty());
        if !batch.is_empty() && bytes + size > BATCH_BYTES {
            break;
        }
        bytes += size;
        batch.push(event.clone());
    }
    batch
}

/// The bytes of `value` as JSON.
fn json_size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |json| json.len())
}

/// `event` as the agent queues and sends it, at most `limit` bytes of JSON.
///
/// An event that fits is returned as it is. A longer one keeps as much of
/// the start of its text as fits, marked as truncated. One that does not fit
/// even with no text gives `None`, so it never blocks the events behind it.
/// Both of the last two add a warning for the CMTrace log to `warnings`,
/// with the event's kind and size and none of its text.
fn admit(event: NumberedEvent, limit: usize, warnings: &mut Vec<String>) -> Option<NumberedEvent> {
    let size = json_size(&event);
    if size <= limit {
        return Some(event);
    }
    let shortened = |kept| NumberedEvent {
        number: event.number,
        event: shorten(&event.event, kept),
    };
    let fits = |kept| json_size(&shortened(kept)) <= limit;
    let what = format!(
        "{}, is {size} bytes of JSON, and the agent sends at most {limit}",
        describe(&event)
    );
    if !fits(0) {
        warnings.push(format!(
            "{what}, so the server does not get it. This log holds it."
        ));
        return None;
    }
    let fitting = most_fitting(limit, fits);
    warnings.push(format!(
        "{what}, so the server gets only the start of its text, marked as truncated. This log holds the whole text."
    ));
    Some(shortened(fitting))
}

/// The most bytes of text for which `fits` holds, when the JSON of the text
/// and what is around it has at most `limit` bytes. It is 0 when no text fits.
fn most_fitting(limit: usize, fits: impl Fn(usize) -> bool) -> usize {
    // JSON writes each byte of text as at least one byte, so more than
    // `limit` never fits.
    let (mut fitting, mut too_many) = (0, limit + 1);
    while too_many - fitting > 1 {
        let middle = fitting + (too_many - fitting) / 2;
        if fits(middle) {
            fitting = middle;
        } else {
            too_many = middle;
        }
    }
    fitting
}

/// `result` as the agent sends it, at most `limit` bytes of JSON, and a
/// warning for the CMTrace log when the agent shortened it.
///
/// A result that fits is returned as it is. A longer one keeps as much of the
/// start of its reason as fits, cut between two characters, and ends with a
/// note that the agent shortened it. The warning holds the reason's size and
/// none of its text. `limit` must leave room for the note.
pub fn fit_result(result: DeploymentResult, limit: usize) -> (DeploymentResult, Option<String>) {
    let size = json_size(&result);
    let reason = match &result {
        DeploymentResult::Failed { reason } if size > limit => reason,
        _ => return (result, None),
    };
    let shortened = |kept| DeploymentResult::Failed {
        reason: format!(
            "{}{SHORTENED_NOTE}",
            &reason[..reason.floor_char_boundary(kept)]
        ),
    };
    let fitting = most_fitting(limit, |kept| json_size(&shortened(kept)) <= limit);
    let warning = format!(
        "the reason of the deployment's failure is {} bytes, which makes a result of {size} bytes of JSON, and the agent sends at most {limit}, so the server gets only the start of the reason, with a note at its end. This log holds the whole reason.",
        reason.len()
    );
    (shortened(fitting), Some(warning))
}

/// The number, the kind, and the node of `event`, for a warning. It holds none
/// of the event's text.
fn describe(event: &NumberedEvent) -> String {
    let (kind, node) = match &event.event {
        api::Event::StepStart { node, .. } => ("step start", node),
        api::Event::StepEnd { node, .. } => ("step end", node),
        api::Event::Log { node, .. } => ("log line", node),
    };
    format!("event {}, a {kind} of node {}", event.number, node.0)
}

/// `event` with at most the first `kept` bytes of its text, cut between two
/// characters and marked as truncated. A step start's templates count as one
/// text, in order, so the ones past the cut are left out. An event with no
/// text stays as it is.
fn shorten(event: &api::Event, kept: usize) -> api::Event {
    let start = |text: &str, kept: usize| text[..text.floor_char_boundary(kept)].to_owned();
    match event {
        api::Event::StepStart {
            node,
            kind,
            templates,
            ..
        } => {
            let mut left = kept;
            let mut short = Vec::new();
            for template in templates {
                if left == 0 {
                    break;
                }
                short.push(start(template, left));
                left = left.saturating_sub(template.len());
            }
            api::Event::StepStart {
                node: *node,
                kind: *kind,
                templates: short,
                truncated: true,
            }
        }
        api::Event::StepEnd {
            node,
            end: api::StepEnd::Failed { reason, .. },
        } => api::Event::StepEnd {
            node: *node,
            end: api::StepEnd::Failed {
                reason: start(reason, kept),
                truncated: true,
            },
        },
        api::Event::StepEnd { .. } => event.clone(),
        api::Event::Log {
            node,
            severity,
            text,
            ..
        } => api::Event::Log {
            node: *node,
            severity: *severity,
            text: start(text, kept),
            truncated: true,
        },
    }
}

/// The [`EventSink`] of a deployment that the server sent.
///
/// It gives each event the next number, appends it to the event queue file,
/// and queues it for the [`Reporter`]'s thread. Neither waits for the
/// server. An event too large for a batch is shortened first.
pub struct ServerEvents {
    file: File,
    next: u64,
    shared: Arc<Shared>,
    error: Option<io::Error>,
    warnings: Vec<String>,
}

impl ServerEvents {
    /// The first error of an append to the event queue file, if any. The
    /// event was still queued, so the server gets it, but a crash before
    /// the end of the run can lose it.
    pub fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }

    /// The warnings since the last call about events that were too large to
    /// send whole, and about events that the server refused, for the CMTrace
    /// log. They hold none of an event's text.
    pub fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = std::mem::take(&mut self.warnings);
        warnings.append(&mut self.shared.lock().warnings);
        warnings
    }

    fn append(&self, event: &NumberedEvent) -> io::Result<()> {
        let mut record = b"\n".to_vec();
        serde_json::to_writer(&mut record, event).map_err(io::Error::other)?;
        (&self.file).write_all(&record)
    }
}

impl EventSink for ServerEvents {
    fn event(&mut self, event: &Event) {
        let numbered = NumberedEvent {
            number: self.next,
            event: wire(event),
        };
        let Some(numbered) = admit(numbered, EVENT_BYTES, &mut self.warnings) else {
            return;
        };
        self.next += 1;
        if let Err(error) = self.append(&numbered) {
            self.error.get_or_insert(error);
        }
        self.shared.lock().events.push_back(numbered);
        self.shared.wake.notify_one();
    }
}

/// The thread that sends a deployment's events and heartbeats while it
/// runs, and the reports at the end of the run.
///
/// Dropping it stops the thread after the call that it is making, if any,
/// and does not wait for it. The events that it did not send stay in the
/// event queue file for the next run.
pub struct Reporter {
    shared: Arc<Shared>,
    calls: Calls,
    settings: Settings,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for Reporter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reporter")
            .field("deployment", &self.calls.deployment)
            .finish_non_exhaustive()
    }
}

impl Reporter {
    /// Starts the reports of `deployment`, whose state folder is `state`.
    ///
    /// It reads the event queue file and the sent file there, queues every
    /// event above the number in the sent file, and gives the next event the
    /// number after the highest one that either file holds. It shortens an
    /// event too large for a batch, which an earlier version of the agent may
    /// have queued. Then it starts the thread, which sends a heartbeat at
    /// once.
    ///
    /// # Errors
    ///
    /// An error that names the file when a file cannot be read, or the event
    /// queue file cannot be opened.
    pub fn start(
        client: ServerClient,
        deployment: DeploymentId,
        credential: Credential,
        state: &Path,
        settings: Settings,
    ) -> io::Result<(Self, ServerEvents)> {
        let queue_path = state.join(EVENTS_FILE);
        let sent_file = state.join(SENT_FILE);
        let sent = read_sent(&sent_file)?;
        let queued = read_queue(&queue_path)?;
        let highest = queued.iter().map(|event| event.number).max().unwrap_or(0);
        let next = highest.max(sent) + 1;
        let mut warnings = Vec::new();
        let unsent: VecDeque<NumberedEvent> = queued
            .into_iter()
            .filter(|event| event.number > sent)
            .filter_map(|event| admit(event, EVENT_BYTES, &mut warnings))
            .collect();
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&queue_path)
            .map_err(|error| at(&queue_path, error))?;
        // `FlushFileBuffers` asks for a handle with `GENERIC_WRITE`, and std
        // opens an append handle without `FILE_WRITE_DATA`, so the flush
        // uses a write handle of its own. It flushes the file's buffered
        // data, whichever handle wrote it.
        let flush = Arc::new(
            OpenOptions::new()
                .write(true)
                .open(&queue_path)
                .map_err(|error| at(&queue_path, error))?,
        );
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                events: unsent,
                parts: Vec::new(),
                warnings: Vec::new(),
                stop: false,
                dropped: false,
            }),
            wake: Condvar::new(),
        });
        let calls = Calls {
            client,
            deployment,
            credential,
            queue_file: flush,
            sent_file,
        };
        let thread = {
            let shared = Arc::clone(&shared);
            let calls = calls.clone();
            std::thread::spawn(move || send_while_running(&calls, &shared, settings))
        };
        let reporter = Self {
            shared: Arc::clone(&shared),
            calls,
            settings,
            thread: Some(thread),
        };
        let events = ServerEvents {
            file,
            next,
            shared,
            error: None,
            warnings,
        };
        Ok((reporter, events))
    }

    /// Sends the reports at the end of a run, after the run's last event:
    /// every event that is still queued, then `result`, then `log`, the
    /// CMTrace log. It first stops the thread, and waits for the call that
    /// the thread is making, if any.
    ///
    /// It tries each report as [`Settings::end`] says, and stops trying a
    /// report when the server answers a status that a later try cannot
    /// change. A report that fails does not keep the next one from being
    /// sent. An event that the server refuses is left out, as during the run.
    pub fn finish(mut self, result: &DeploymentResult, log: Option<&[u8]>) -> EndReports {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let end = self.settings.end;
        let events = loop {
            let batch = self.shared.lock().next_batch();
            if batch.is_empty() {
                break Ok(());
            }
            if let Err(error) = with_retry(&end, || self.calls.send_queued(&self.shared, &batch)) {
                break Err(error);
            }
        };
        let left_out = std::mem::take(&mut self.shared.lock().warnings);
        let result = with_retry(&end, || self.calls.result(result));
        let log = log.map(|log| with_retry(&end, || self.calls.log(log)));
        EndReports {
            events,
            left_out,
            result,
            log,
        }
    }

    fn stop(&self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.shared.lock().dropped = true;
        self.stop();
    }
}

/// Tries `call` up to `retry.attempts` times, with `retry`'s waits between
/// the tries, while its error is one that a later try can get past.
fn with_retry(
    retry: &Retry,
    mut call: impl FnMut() -> Result<(), ReportError>,
) -> Result<(), ReportError> {
    let mut attempt = 1;
    loop {
        match call() {
            Err(error) if error.is_transient() && attempt < retry.attempts => {
                std::thread::sleep(retry.delay(attempt));
                attempt += 1;
            }
            result => return result,
        }
    }
}

/// The thread's loop: sends a heartbeat every `settings.heartbeat`, the
/// first one at once, and each batch of queued events. After a failed send
/// it waits before it sends the batch again, `settings.first_delay` at
/// first and twice as long after each later failure, up to
/// `settings.max_delay`. A batch that the server refuses for what it holds
/// goes on at once, as [`Calls::send_queued`] says. It ends when the
/// [`Reporter`] stops it.
fn send_while_running(calls: &Calls, shared: &Shared, settings: Settings) {
    let mut next_heartbeat = Instant::now();
    let mut next_send = Instant::now();
    let mut delay = settings.first_delay;
    loop {
        let batch = {
            let mut queue = shared.lock();
            loop {
                if queue.stop {
                    return;
                }
                let now = Instant::now();
                if !queue.events.is_empty() && now >= next_send {
                    break Some(queue.next_batch());
                }
                if now >= next_heartbeat {
                    break None;
                }
                let until = if queue.events.is_empty() {
                    next_heartbeat
                } else {
                    next_send.min(next_heartbeat)
                };
                queue = shared
                    .wake
                    .wait_timeout(queue, until - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        };
        match batch {
            Some(batch) => match calls.send_queued(shared, &batch) {
                Ok(()) => {
                    delay = settings.first_delay;
                    next_send = Instant::now();
                }
                Err(_) => {
                    next_send = Instant::now() + delay;
                    delay = delay.saturating_mul(2).min(settings.max_delay);
                }
            },
            None => {
                // A failed heartbeat waits for the next one.
                let _ = calls.heartbeat();
                next_heartbeat = Instant::now() + settings.heartbeat;
            }
        }
    }
}

/// The events in the event queue file at `path`, in the file's order. A
/// record that does not parse, such as one that a crash tore, is skipped. A
/// missing file holds none.
fn read_queue(path: &Path) -> io::Result<Vec<NumberedEvent>> {
    let text = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(at(path, error)),
    };
    Ok(text
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

/// The highest number that the sent file at `path` holds, or 0 when it is
/// missing or holds no number, so every queued event is sent again.
fn read_sent(path: &Path) -> io::Result<u64> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.trim().parse().unwrap_or(0)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(at(path, error)),
    }
}

/// `error` with `path` in its text. A path holds no secret.
fn at(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// The part of the CMTrace log at `path` to upload: from the byte `start`,
/// where the deployment's lines start, to the end, or the last [`LOG_LIMIT`]
/// bytes of that part when it is longer.
///
/// With no `start`, or with a file that is shorter than `start`, the part is
/// the whole file, so no line of the deployment is lost.
///
/// # Errors
///
/// An error that names the file when it cannot be read.
pub fn read_log(path: &Path, start: Option<u64>) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = File::open(path).map_err(|error| at(path, error))?;
    let length = file.metadata().map_err(|error| at(path, error))?.len();
    let start = start
        .filter(|start| *start <= length)
        .unwrap_or(0)
        .max(length.saturating_sub(LOG_LIMIT));
    file.seek(SeekFrom::Start(start))
        .map_err(|error| at(path, error))?;
    let mut bytes = Vec::new();
    file.take(LOG_LIMIT)
        .read_to_end(&mut bytes)
        .map_err(|error| at(path, error))?;
    Ok(bytes)
}

//! Tests of [`ServerEvents`] and [`Reporter`] against a test HTTPS server
//! on loopback. CI runs them on its Windows job.

use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use deployarr_core::action::ActionKind;
use deployarr_core::agent_api::{
    self as api, Credential, DeploymentResult, EventBatch, NumberedEvent,
};
use deployarr_engine::{DeploymentId, Event, EventSink, Severity, StepEnd};
use uuid::Uuid;

use super::{
    BATCH_BYTES, BATCH_EVENTS, EVENT_BYTES, EVENTS_FILE, Reporter, SENT_FILE, SHORTENED_NOTE,
    Settings, admit, fit_result, json_size, read_log, take_batch, wire,
};
use super::{ReportError, ServerEvents};
use crate::server::Retry;
use crate::testing::{Request, TestDir, TestServer, id, id_text};

/// Short waits, so a test of a server that is down ends in seconds.
const QUICK: Settings = Settings {
    heartbeat: Duration::from_millis(200),
    first_delay: Duration::from_millis(50),
    max_delay: Duration::from_millis(200),
    end: Retry {
        attempts: 3,
        first_delay: Duration::from_millis(50),
    },
};

fn deployment() -> DeploymentId {
    DeploymentId(Uuid::from_u128(0x6a4c_2f7e_0b1d_4e3a_9c58_d0e1_f2a3_b649))
}

fn credential() -> Credential {
    Credential::from_random_bytes([7; 32])
}

fn route(name: &str) -> String {
    format!("/api/v1/agent/deployments/6a4c2f7e-0b1d-4e3a-9c58-d0e1f2a3b649/{name}")
}

fn log_event(n: u32) -> Event {
    Event::Log {
        node: id(2),
        severity: Severity::Info,
        text: format!("line {n}"),
    }
}

/// The events of every batch that the server got, in the order it got
/// them.
fn received(requests: &[Request]) -> Vec<NumberedEvent> {
    requests
        .iter()
        .filter(|request| request.path == route("events"))
        .flat_map(|request| {
            serde_json::from_slice::<EventBatch>(&request.body)
                .expect("an event batch")
                .events
        })
        .collect()
}

fn numbers(requests: &[Request]) -> Vec<u64> {
    received(requests)
        .iter()
        .map(|event| event.number)
        .collect()
}

#[test]
fn each_engine_event_has_its_wire_form() {
    let node = id(3);
    let cases = [
        (
            Event::StepStart {
                node,
                kind: ActionKind::RunCommand,
                templates: vec!["cmd.exe".to_owned()],
            },
            api::Event::StepStart {
                node,
                kind: ActionKind::RunCommand,
                templates: vec!["cmd.exe".to_owned()],
                truncated: false,
            },
        ),
        (
            Event::StepEnd {
                node,
                end: StepEnd::Failed {
                    reason: "no".to_owned(),
                },
            },
            api::Event::StepEnd {
                node,
                end: api::StepEnd::Failed {
                    reason: "no".to_owned(),
                    truncated: false,
                },
            },
        ),
        (
            Event::StepEnd {
                node,
                end: StepEnd::Reboot { rerun: true },
            },
            api::Event::StepEnd {
                node,
                end: api::StepEnd::Reboot { rerun: true },
            },
        ),
        (
            Event::Log {
                node,
                severity: Severity::Warning,
                text: "careful".to_owned(),
            },
            api::Event::Log {
                node,
                severity: api::Severity::Warning,
                text: "careful".to_owned(),
                truncated: false,
            },
        ),
    ];
    for (event, expected) in cases {
        assert_eq!(wire(&event), expected);
    }
}

#[test]
fn events_go_in_numbered_batches_with_a_heartbeat_and_the_end_reports_follow() {
    let dir = TestDir::create("report-sends");
    let server = TestServer::start();
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    for n in 1..=3 {
        events.event(&log_event(n));
    }
    server.wait_for("events 1 to 3", |requests| numbers(requests) == [1, 2, 3]);
    server.wait_for("two heartbeats", |requests| {
        requests
            .iter()
            .filter(|request| request.path == route("heartbeat"))
            .count()
            >= 2
    });
    events.event(&log_event(4));
    let end = reporter.finish(&DeploymentResult::Succeeded, Some(b"the log"));
    assert!(end.events.is_ok(), "{end:?}");
    assert!(end.result.is_ok(), "{end:?}");
    assert!(matches!(end.log, Some(Ok(()))), "{end:?}");

    let requests = server.requests();
    assert_eq!(numbers(&requests), [1, 2, 3, 4]);
    let texts: Vec<_> = received(&requests)
        .into_iter()
        .map(|event| match event.event {
            api::Event::Log { text, .. } => text,
            other => panic!("not a log line: {other:?}"),
        })
        .collect();
    assert_eq!(texts, ["line 1", "line 2", "line 3", "line 4"]);
    for request in &requests {
        let method = if request.path == route("events") || request.path == route("heartbeat") {
            "POST"
        } else {
            "PUT"
        };
        assert_eq!(request.method, method, "{request:?}");
        if request.path == route("events") {
            assert_eq!(request.content_type.as_deref(), Some("application/json"));
        }
        assert_eq!(
            request.authorization.as_deref(),
            Some(format!("Bearer {}", "07".repeat(32)).as_str()),
            "{request:?}"
        );
    }
    // The last batch goes before the result, and the result before the log.
    let place = |path: String| {
        requests
            .iter()
            .rposition(|request| request.path == path)
            .expect("the request was sent")
    };
    assert!(place(route("events")) < place(route("result")));
    assert!(place(route("result")) < place(route("log")));
    let result = &requests[place(route("result"))];
    assert_eq!(result.content_type.as_deref(), Some("application/json"));
    assert_eq!(result.body, b"\"succeeded\"");
    let log = &requests[place(route("log"))];
    assert_eq!(
        log.content_type.as_deref(),
        Some("application/octet-stream")
    );
    assert_eq!(log.body, b"the log");
    // The server accepted every event, so the sent file holds the last
    // number.
    assert_eq!(
        std::fs::read_to_string(dir.file(SENT_FILE)).expect("read the sent file"),
        "4"
    );
}

#[test]
fn events_while_the_server_is_down_wait_for_nothing_and_reach_it_once_when_it_is_back() {
    let dir = TestDir::create("report-down");
    let server = TestServer::start();
    server.set_down(true);
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    let start = Instant::now();
    for n in 1..=50 {
        events.event(&log_event(n));
    }
    // Queuing an event writes one line to a local file and nothing else.
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "the events took {:?}",
        start.elapsed()
    );
    let tried = Instant::now();
    while server.refused() < 3 {
        assert!(
            tried.elapsed() < Duration::from_secs(30),
            "no call reached the server"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(server.requests().is_empty());
    server.set_down(false);
    server.wait_for("the 50 events", |requests| numbers(requests).len() >= 50);
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(
        end.events.is_ok() && end.result.is_ok() && end.log.is_none(),
        "{end:?}"
    );
    assert_eq!(numbers(&server.requests()), (1..=50).collect::<Vec<_>>());
}

#[test]
fn queued_events_outlive_a_restart_and_keep_their_numbers() {
    let dir = TestDir::create("report-restart");
    let server = TestServer::start();
    server.set_down(true);
    let (mut reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    for n in 1..=3 {
        events.event(&log_event(n));
    }
    assert!(events.take_error().is_none());
    // Windows restarts: the agent's process ends with the events unsent.
    drop(events);
    // The process ends its thread too. Dropping a `Reporter` does not wait for
    // the thread, whose last call could then reach the server once it is up.
    reporter.stop();
    let thread = reporter.thread.take().expect("the thread's handle");
    thread.join().expect("the thread ends");
    drop(reporter);
    let queue = std::fs::read_to_string(dir.file(EVENTS_FILE)).expect("read the queue file");
    assert_eq!(queue.matches("\"number\"").count(), 3, "{queue}");

    server.set_down(false);
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports again");
    events.event(&log_event(4));
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(end.events.is_ok(), "{end:?}");
    assert_eq!(numbers(&server.requests()), [1, 2, 3, 4]);

    // A third run sends nothing again, and numbers on from 5.
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports a third time");
    events.event(&log_event(5));
    reporter.finish(&DeploymentResult::Succeeded, None);
    assert_eq!(numbers(&server.requests()), [1, 2, 3, 4, 5]);
}

#[test]
fn a_torn_record_is_skipped_and_its_number_is_not_given_again() {
    let dir = TestDir::create("report-torn");
    let event = NumberedEvent {
        number: 7,
        event: wire(&log_event(7)),
    };
    let text = format!(
        "\n{}\n{{\"number\":8,\"ev",
        serde_json::to_string(&event).expect("serialize")
    );
    std::fs::write(dir.file(EVENTS_FILE), text).expect("write the queue file");
    std::fs::write(dir.file(SENT_FILE), "6").expect("write the sent file");
    let server = TestServer::start();
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    events.event(&log_event(8));
    reporter.finish(&DeploymentResult::Succeeded, None);
    // The torn record never reached the server, because a number goes out
    // only after its record is on disk, so its number can be given again.
    assert_eq!(numbers(&server.requests()), [7, 8]);
}

#[test]
fn the_end_reports_give_up_after_their_tries_when_the_server_stays_down() {
    let dir = TestDir::create("report-give-up");
    let server = TestServer::start();
    server.set_down(true);
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    events.event(&log_event(1));
    let start = Instant::now();
    let end = reporter.finish(
        &DeploymentResult::Failed {
            reason: "it broke".to_owned(),
        },
        Some(b"log"),
    );
    assert!(end.events.is_err(), "{end:?}");
    assert!(end.result.is_err(), "{end:?}");
    assert!(matches!(end.log, Some(Err(_))), "{end:?}");
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "the end reports took {:?}",
        start.elapsed()
    );
    // The event stays in the queue file for a later run.
    let queue = std::fs::read_to_string(dir.file(EVENTS_FILE)).expect("read the queue file");
    assert!(queue.contains("line 1"), "{queue}");
}

#[test]
fn a_log_event_over_the_batch_cap_is_sent_shortened_and_marked_in_one_batch() {
    let dir = TestDir::create("report-large");
    let server = TestServer::start();
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    let long = "0123456789".repeat(300_000);
    events.event(&Event::Log {
        node: id(2),
        severity: Severity::Info,
        text: long.clone(),
    });
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(end.events.is_ok(), "{end:?}");

    let requests = server.requests();
    let batches: Vec<_> = requests
        .iter()
        .filter(|request| request.path == route("events"))
        .collect();
    assert_eq!(batches.len(), 1);
    let sent = batches[0].body.len();
    assert!(sent <= BATCH_BYTES, "the batch is {sent} bytes");
    let received = received(&requests);
    assert_eq!(received.len(), 1);
    let api::Event::Log {
        text, truncated, ..
    } = &received[0].event
    else {
        panic!("not a log line");
    };
    assert!(*truncated);
    assert!(long.starts_with(text.as_str()));
    assert_eq!(sent, BATCH_BYTES, "the text fills the batch");
    let warnings = events.take_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("event 1, a log line of node") && warnings[0].contains("is 3000"),
        "{}",
        warnings[0]
    );
    assert!(!warnings[0].contains("0123456789"), "{}", warnings[0]);
}

#[test]
fn an_event_that_an_earlier_agent_queued_over_the_batch_cap_does_not_block_the_queue() {
    let dir = TestDir::create("report-large-queued");
    let node = "00000000-0000-4000-8000-000000000002";
    let text = "x".repeat(3_000_000);
    std::fs::write(
        dir.file(EVENTS_FILE),
        format!(
            r#"
{{"number":1,"event":{{"log":{{"node":"{node}","severity":"info","text":"{text}"}}}}}}
{{"number":2,"event":{{"step_end":{{"node":"{node}","end":{{"failed":{{"reason":"no"}}}}}}}}}}"#
        ),
    )
    .expect("write the queue file");
    let server = TestServer::start();
    let (reporter, mut events) = Reporter::start(
        server.client(&dir),
        deployment(),
        credential(),
        dir.path(),
        QUICK,
    )
    .expect("start the reports");
    assert_eq!(events.take_warnings().len(), 1);
    events.event(&log_event(3));
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(end.events.is_ok(), "{end:?}");

    let requests = server.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.body.len() <= BATCH_BYTES)
    );
    let marks: Vec<_> = received(&requests)
        .into_iter()
        .map(|event| {
            let truncated = matches!(
                event.event,
                api::Event::Log {
                    truncated: true,
                    ..
                }
            );
            (event.number, truncated)
        })
        .collect();
    assert_eq!(marks, [(1, true), (2, false), (3, false)]);
}

/// The text that marks an event for a test server to refuse.
const REFUSE: &str = "refuse-me";

/// The timing of a run whose first failed send is also its last, so events
/// stay in the queue until the end of the run.
const ONE_TRY: Settings = Settings {
    heartbeat: Duration::from_secs(600),
    first_delay: Duration::from_secs(600),
    max_delay: Duration::from_secs(600),
    end: QUICK.end,
};

fn start(server: &TestServer, dir: &TestDir, settings: Settings) -> (Reporter, ServerEvents) {
    Reporter::start(
        server.client(dir),
        deployment(),
        credential(),
        dir.path(),
        settings,
    )
    .expect("start the reports")
}

/// Queues the events `numbers`, whose text holds [`REFUSE`] when `refused`
/// holds the event's number.
fn queue(events: &mut ServerEvents, numbers: RangeInclusive<u32>, refused: &[u32]) {
    for n in numbers {
        events.event(&if refused.contains(&n) {
            Event::Log {
                node: id(2),
                severity: Severity::Info,
                text: format!("line {n} {REFUSE}"),
            }
        } else {
            log_event(n)
        });
    }
}

/// Makes `server` answer `status` to each batch that holds a marked event.
fn refuse_marked(server: &TestServer, status: u16) {
    server.set_answer(move |_, body| if marked(body) { status } else { 204 });
}

fn marked(body: &[u8]) -> bool {
    String::from_utf8_lossy(body).contains(REFUSE)
}

/// The requests that `server` answered with `status`.
fn answered(server: &TestServer, status: u16) -> Vec<Request> {
    let mut requests = server.requests();
    requests.retain(|request| request.status == status);
    requests
}

/// Waits until `server` accepts a batch whose last event is `number`.
fn wait_until_accepted(server: &TestServer, number: u64) {
    server.wait_for(&format!("event {number} to accept"), |requests| {
        requests.iter().any(|request| {
            request.status == 204 && numbers(slice::from_ref(request)).last() == Some(&number)
        })
    });
}

fn accepted(server: &TestServer) -> Vec<u64> {
    numbers(&answered(server, 204))
}

fn sent_file(dir: &TestDir) -> String {
    std::fs::read_to_string(dir.file(SENT_FILE)).expect("read the sent file")
}

/// Checks that `warnings` names the events `numbers`, one in each, with
/// their kind, node, and status, and holds none of their text.
fn assert_left_out(warnings: &[String], numbers: &[u32], status: u16) {
    assert_eq!(warnings.len(), numbers.len(), "{warnings:?}");
    for (warning, number) in warnings.iter().zip(numbers) {
        let what = format!("event {number}, a log line of node {}", id_text(2));
        assert!(warning.contains(&what), "{warning}");
        assert!(warning.contains(&format!("status {status}")), "{warning}");
        assert!(!warning.contains(REFUSE), "{warning}");
        assert!(!warning.contains("line 1"), "{warning}");
    }
}

/// Queues more than two batches with the events `refused` marked, against a
/// server that refuses them with `status`, and checks that the server
/// accepts every other event once, in order, while the run goes on.
fn a_run_leaves_out_only(refused: &[u32], status: u16) {
    const EVENTS: u32 = 600;
    let dir = TestDir::create("report-refused");
    let server = TestServer::start();
    refuse_marked(&server, status);
    // The events queue up while the server is down, so they go in full
    // batches.
    server.set_down(true);
    let (reporter, mut events) = start(&server, &dir, QUICK);
    queue(&mut events, 1..=EVENTS, refused);
    server.set_down(false);
    let expected: Vec<u64> = (1..=EVENTS)
        .filter(|n| !refused.contains(n))
        .map(u64::from)
        .collect();
    wait_until_accepted(&server, EVENTS.into());
    assert_eq!(accepted(&server), expected);
    assert_left_out(&events.take_warnings(), refused, status);

    // No batch went twice, and the refused ones shrank to one event.
    let batches = answered(&server, status);
    let bodies: HashSet<_> = batches.iter().map(|request| &request.body).collect();
    assert_eq!(bodies.len(), batches.len());
    let alone = batches
        .iter()
        .filter(|request| numbers(slice::from_ref(request)).len() == 1)
        .count();
    assert_eq!(alone, refused.len());

    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(end.events.is_ok() && end.left_out.is_empty(), "{end:?}");
    assert_eq!(accepted(&server), expected);
    assert_eq!(sent_file(&dir), EVENTS.to_string());
}

#[test]
fn a_run_leaves_out_only_the_event_that_the_server_refuses_with_422() {
    a_run_leaves_out_only(&[100], 422);
}

#[test]
fn a_run_leaves_out_only_the_event_that_the_server_refuses_with_413() {
    a_run_leaves_out_only(&[100], 413);
}

#[test]
fn a_run_leaves_out_each_of_two_refused_events_in_one_batch() {
    a_run_leaves_out_only(&[7, 130], 422);
}

#[test]
fn the_end_of_a_run_leaves_out_a_refused_event_and_sends_what_is_behind_it() {
    let dir = TestDir::create("report-refused-end");
    let server = TestServer::start();
    server.set_down(true);
    let (reporter, mut events) = start(&server, &dir, ONE_TRY);
    queue(&mut events, 1..=600, &[100]);
    // The thread makes one heartbeat and one send, and then waits.
    let tried = Instant::now();
    while server.refused() < 2 {
        assert!(tried.elapsed() < Duration::from_secs(30), "no send");
        std::thread::sleep(Duration::from_millis(20));
    }
    refuse_marked(&server, 422);
    server.set_down(false);
    let end = reporter.finish(&DeploymentResult::Succeeded, Some(b"the log"));
    assert!(end.events.is_ok() && end.result.is_ok(), "{end:?}");
    assert!(matches!(end.log, Some(Ok(()))), "{end:?}");
    assert_left_out(&end.left_out, &[100], 422);
    let expected: Vec<u64> = (1..=600).filter(|n| *n != 100).collect();
    assert_eq!(accepted(&server), expected);
    let paths: Vec<_> = answered(&server, 204)
        .into_iter()
        .map(|request| request.path)
        .collect();
    assert!(paths.ends_with(&[route("result"), route("log")]));
}

#[test]
fn the_next_run_does_not_send_a_left_out_event_and_gives_its_number_to_no_other() {
    let dir = TestDir::create("report-refused-restart");
    let server = TestServer::start();
    refuse_marked(&server, 422);
    let (reporter, mut events) = start(&server, &dir, QUICK);
    queue(&mut events, 1..=3, &[3]);
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert_left_out(&end.left_out, &[3], 422);
    assert_eq!(accepted(&server), [1, 2]);
    assert_eq!(sent_file(&dir), "3");
    let refused = answered(&server, 422).len();

    let (reporter, mut events) = start(&server, &dir, QUICK);
    events.event(&log_event(4));
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(end.events.is_ok() && end.left_out.is_empty(), "{end:?}");
    assert_eq!(accepted(&server), [1, 2, 4]);
    assert_eq!(answered(&server, 422).len(), refused);
}

#[test]
fn a_part_of_a_refused_batch_is_tried_again_after_a_transient_status() {
    let dir = TestDir::create("report-refused-busy");
    let server = TestServer::start();
    server.set_down(true);
    // The server is busy for the first two tries of the event alone.
    let busy = AtomicU32::new(0);
    server.set_answer(move |_, body| match marked(body) {
        true if String::from_utf8_lossy(body).matches("number").count() > 1 => 422,
        true if busy.fetch_add(1, Ordering::SeqCst) < 2 => 503,
        true => 422,
        false => 204,
    });
    let (reporter, mut events) = start(&server, &dir, QUICK);
    queue(&mut events, 1..=8, &[4]);
    server.set_down(false);
    wait_until_accepted(&server, 8);
    assert_eq!(numbers(&answered(&server, 503)), [4, 4]);
    assert_eq!(accepted(&server), [1, 2, 3, 5, 6, 7, 8]);
    assert_left_out(&events.take_warnings(), &[4], 422);
    drop(reporter);
}

#[test]
fn a_401_leaves_out_no_event() {
    let dir = TestDir::create("report-unauthorized");
    let server = TestServer::start();
    server.set_answer(|_, _| 401);
    let (reporter, mut events) = start(&server, &dir, QUICK);
    queue(&mut events, 1..=3, &[]);
    server.wait_for("three tries of all the events", |requests| {
        requests
            .iter()
            .filter(|request| numbers(slice::from_ref(request)) == [1, 2, 3])
            .count()
            >= 3
    });
    server.set_answer(|_, _| 204);
    wait_until_accepted(&server, 3);
    assert_eq!(accepted(&server), [1, 2, 3]);

    // The end of a run leaves out none either, and the next run sends them.
    server.set_answer(|_, _| 401);
    events.event(&log_event(4));
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert!(
        matches!(end.events, Err(ReportError::Status(401))),
        "{end:?}"
    );
    assert!(end.left_out.is_empty(), "{end:?}");
    assert!(events.take_warnings().is_empty());
    server.set_answer(|_, _| 204);
    let (reporter, _events) = start(&server, &dir, QUICK);
    reporter.finish(&DeploymentResult::Succeeded, None);
    assert_eq!(accepted(&server), [1, 2, 3, 4]);
}

#[test]
fn a_thread_whose_reporter_is_dropped_leaves_a_refused_event_to_the_next_run() {
    let dir = TestDir::create("report-refused-dropped");
    let server = TestServer::start();
    server.set_down(true);
    let (reporter, mut events) = start(&server, &dir, ONE_TRY);
    queue(&mut events, 1..=1, &[1]);
    let tried = Instant::now();
    while server.refused() < 2 {
        assert!(tried.elapsed() < Duration::from_secs(30), "no send");
        std::thread::sleep(Duration::from_millis(20));
    }
    refuse_marked(&server, 422);
    server.set_down(false);
    // What the thread does when the reporter is dropped during its call.
    let (calls, shared) = (reporter.calls.clone(), Arc::clone(&reporter.shared));
    drop(reporter);
    let batch = shared.lock().next_batch();
    calls
        .send_queued(&shared, &batch)
        .expect("the server answers");
    assert_eq!(numbers(&answered(&server, 422)), [1]);
    assert!(events.take_warnings().is_empty());
    assert!(!dir.file(SENT_FILE).exists());

    let (reporter, _events) = start(&server, &dir, QUICK);
    let end = reporter.finish(&DeploymentResult::Succeeded, None);
    assert_left_out(&end.left_out, &[1], 422);
    assert_eq!(sent_file(&dir), "1");
}

/// The event, as [`admit`] shortens it to at most `limit` bytes, and the
/// size of its JSON.
fn admitted(event: api::Event, limit: usize) -> (api::Event, usize) {
    let mut warnings = Vec::new();
    let event = admit(NumberedEvent { number: 1, event }, limit, &mut warnings)
        .expect("the event can be shortened");
    let size = json_size(&event);
    assert!(size <= limit, "{size} bytes, over {limit}");
    assert_eq!(warnings.len(), 1);
    (event.event, size)
}

#[test]
fn a_text_is_cut_between_two_characters_at_every_limit() {
    // JSON writes these characters as 1 to 6 bytes: some are 2, 3, or 4
    // bytes of UTF-8, and the quote and the control characters are escaped.
    let text = "aé€😀\"\n\u{1}z".repeat(8);
    let log = |text: &str, truncated| api::Event::Log {
        node: id(2),
        severity: api::Severity::Info,
        text: text.to_owned(),
        truncated,
    };
    let size = |event| json_size(&NumberedEvent { number: 1, event });
    let whole = size(log(&text, false));
    let mut warnings = Vec::new();
    assert_eq!(
        admit(
            NumberedEvent {
                number: 1,
                event: log(&text, false)
            },
            whole,
            &mut warnings
        )
        .map(|event| event.event),
        Some(log(&text, false))
    );
    assert!(warnings.is_empty());

    for limit in size(log("", true))..whole {
        let (event, _) = admitted(log(&text, false), limit);
        let api::Event::Log {
            text: cut,
            truncated: true,
            ..
        } = &event
        else {
            panic!("not a truncated log line: {event:?}");
        };
        // The text is the longest start that fits: one more character does
        // not.
        let rest = text.strip_prefix(cut.as_str()).expect("a start of it");
        if let Some(next) = rest.chars().next() {
            assert!(size(log(&format!("{cut}{next}"), true)) > limit);
        }
    }
}

#[test]
fn a_reason_is_cut_between_two_characters_and_ends_with_the_note_at_every_limit() {
    // The characters of the test above, enough of them for limits that leave
    // room for the note.
    let text = "aé€😀\"\n\u{1}z".repeat(8);
    let failed = |reason: &str| DeploymentResult::Failed {
        reason: reason.to_owned(),
    };
    let whole = json_size(&failed(&text));
    assert_eq!(
        fit_result(failed(&text), whole),
        (failed(&text), None),
        "a reason that just fits is not changed"
    );
    assert_eq!(
        fit_result(DeploymentResult::Succeeded, 0),
        (DeploymentResult::Succeeded, None)
    );

    for limit in json_size(&failed(SHORTENED_NOTE))..whole {
        let (result, warning) = fit_result(failed(&text), limit);
        let size = json_size(&result);
        assert!(size <= limit, "{size} bytes, over {limit}");
        let DeploymentResult::Failed { reason } = &result else {
            panic!("not a failed result: {result:?}");
        };
        let cut = reason.strip_suffix(SHORTENED_NOTE).expect("the note");
        // The reason keeps the longest start that fits: one more character
        // does not.
        let rest = text.strip_prefix(cut).expect("a start of it");
        let next = rest.chars().next().expect("the reason was cut");
        assert!(json_size(&failed(&format!("{cut}{next}{SHORTENED_NOTE}"))) > limit);
        let warning = warning.expect("a warning");
        assert!(
            warning.contains(&format!("is {} bytes", text.len())),
            "{warning}"
        );
        assert!(!warning.contains('é'), "{warning}");
    }
}

#[test]
fn a_step_start_keeps_its_first_templates_and_a_step_end_the_start_of_its_reason() {
    let start = |templates: &[&str], truncated| api::Event::StepStart {
        node: id(2),
        kind: ActionKind::RunCommand,
        templates: templates.iter().map(|&text| text.to_owned()).collect(),
        truncated,
    };
    let size = |event| json_size(&NumberedEvent { number: 1, event });
    let whole = start(&["first", "second", "a third that is much longer"], false);
    let limit = size(start(&["first", "sec"], true));
    assert_eq!(
        admitted(whole.clone(), limit).0,
        start(&["first", "sec"], true)
    );
    let limit = size(start(&[], true));
    assert_eq!(admitted(whole, limit).0, start(&[], true));

    let failed = |reason: &str, truncated| api::Event::StepEnd {
        node: id(2),
        end: api::StepEnd::Failed {
            reason: reason.to_owned(),
            truncated,
        },
    };
    let whole = failed(&"the step failed ".repeat(4), false);
    let limit = size(failed("the step", true));
    assert_eq!(admitted(whole, limit).0, failed("the step", true));
}

#[test]
fn an_event_that_cannot_be_shortened_enough_is_left_out_with_a_warning() {
    for end in [
        api::StepEnd::Succeeded,
        api::StepEnd::Failed {
            reason: "it broke".to_owned(),
            truncated: false,
        },
    ] {
        let event = NumberedEvent {
            number: 4,
            event: api::Event::StepEnd { node: id(2), end },
        };
        let mut warnings = Vec::new();
        assert_eq!(admit(event, 20, &mut warnings), None);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("event 4, a step end of node"),
            "{}",
            warnings[0]
        );
        assert!(!warnings[0].contains("it broke"), "{}", warnings[0]);
    }
}

#[test]
fn a_batch_of_several_events_stays_within_the_batch_cap() {
    let event = |number, bytes: usize| NumberedEvent {
        number,
        event: api::Event::Log {
            node: id(2),
            severity: api::Severity::Info,
            text: "x".repeat(bytes),
            truncated: false,
        },
    };
    let empty = json_size(&event(1, 0));
    // Two events that fill a batch to the byte, with the comma between them.
    let first = 1000;
    let second = EVENT_BYTES - 2 * empty - first - 1;
    let size = |queue: &Vec<NumberedEvent>| {
        serde_json::to_vec(&EventBatch {
            events: queue.clone(),
        })
        .expect("serialize")
        .len()
    };
    let batch = take_batch(&[event(1, first), event(2, second)].into());
    assert_eq!((batch.len(), size(&batch)), (2, BATCH_BYTES));
    let batch = take_batch(&[event(1, first), event(2, second + 1)].into());
    assert_eq!(batch.len(), 1);
    let small = (0..300).map(|_| event(1, 0)).collect();
    assert_eq!(take_batch(&small).len(), BATCH_EVENTS);
}

#[test]
fn a_long_log_is_sent_as_its_last_bytes() {
    let dir = TestDir::create("report-log");
    let file = dir.file("deployarr-agent.log");
    std::fs::write(&file, b"short").expect("write the log");
    assert_eq!(read_log(&file, None).expect("read the log"), b"short");
    let mut long = vec![b'a'; 10];
    long.resize(usize::try_from(super::LOG_LIMIT).expect("fits") + 10, b'b');
    std::fs::write(&file, &long).expect("write the log");
    let read = read_log(&file, None).expect("read the log");
    assert_eq!(read.len() as u64, super::LOG_LIMIT);
    assert!(read.iter().all(|byte| *byte == b'b'));
}

#[test]
fn a_log_is_sent_from_the_deployments_start() {
    let dir = TestDir::create("report-log");
    let file = dir.file("deployarr-agent.log");
    std::fs::write(&file, b"earlier|this one").expect("write the log");
    for (start, sent) in [
        (0, &b"earlier|this one"[..]),
        (8, b"this one"),
        (16, b""),
        // The file is shorter than the start, so it is another file.
        (17, b"earlier|this one"),
    ] {
        assert_eq!(
            read_log(&file, Some(start)).expect("read the log"),
            sent,
            "from {start}"
        );
    }
}

/// The limit counts the deployment's part of the log, and not the file.
#[test]
fn a_long_part_of_a_log_is_sent_as_its_last_bytes_and_a_short_part_whole() {
    let dir = TestDir::create("report-log");
    let file = dir.file("deployarr-agent.log");
    let limit = usize::try_from(super::LOG_LIMIT).expect("fits");
    let mut log = vec![b'a'; 10];
    log.resize(limit + 20, b'b');
    log.extend(b"end");
    std::fs::write(&file, &log).expect("write the log");
    let read = |start: usize| {
        read_log(&file, Some(u64::try_from(start).expect("fits"))).expect("read the log")
    };
    // A failed `assert_eq` would print 32 MiB.
    assert!(read(10) == log[log.len() - limit..], "a long part");
    assert!(
        read(log.len() - limit) == log[log.len() - limit..],
        "a part at the limit"
    );
    assert_eq!(read(limit + 18), b"bbend");
}

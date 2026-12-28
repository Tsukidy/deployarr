//! Tests of [`ServerEvents`] and [`Reporter`] against a test HTTPS server
//! on loopback. CI runs them on its Windows job.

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
use crate::server::Retry;
use crate::testing::{Request, TestDir, TestServer, id};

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
    assert_eq!(read_log(&file).expect("read the log"), b"short");
    let mut long = vec![b'a'; 10];
    long.resize(usize::try_from(super::LOG_LIMIT).expect("fits") + 10, b'b');
    std::fs::write(&file, &long).expect("write the log");
    let read = read_log(&file).expect("read the log");
    assert_eq!(read.len() as u64, super::LOG_LIMIT);
    assert!(read.iter().all(|byte| *byte == b'b'));
}

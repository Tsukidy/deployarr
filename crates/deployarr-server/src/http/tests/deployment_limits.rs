//! What one MAC address and one deployment can store.

use super::*;

/// How many deployments a MAC address with no Succeeded one has after many
/// tries: the ended ones that the server keeps, and the new one.
const HELD: usize = ENDED_DEPLOYMENTS_KEPT + 1;

/// The result that a failed run reports.
fn failed_result() -> Value {
    json!({ "failed": { "reason": "a step failed" } })
}

/// A batch of new events, each `(number, bytes)`, where the event counts
/// `bytes` toward the limit of its deployment's events.
fn counted_batch(events: &[(u64, usize)]) -> String {
    let log = |text: &str| {
        json!({ "log": {
            "node": "00000000-0000-4000-8000-000000000002",
            "severity": "info",
            "text": text,
        } })
    };
    let frame = log("").to_string().len() + EVENT_ROW_BYTES;
    let events: Vec<Value> = events
        .iter()
        .map(
            |(number, bytes)| json!({ "number": number, "event": log(&"x".repeat(bytes - frame)) }),
        )
        .collect();
    json!({ "events": events }).to_string()
}

impl Api {
    async fn log_status(&self, registered: &Value, log: &[u8]) -> StatusCode {
        let bearer = bearer_of(registered);
        let id = &registered["deployment_id"];
        self.report(Method::PUT, id, "log", log, None, Some(&bearer))
            .await
            .0
    }

    /// Registers the PC, stores an event and `log`, and reports `result`.
    async fn round(&self, mac: &str, result: &Value, log: &[u8]) -> Value {
        let registered = self.registered(&[mac]).await;
        let events = log_batch(&[1], "event");
        assert_eq!(
            self.send_events(&registered, &events).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            self.log_status(&registered, log).await,
            StatusCode::NO_CONTENT
        );
        let (status, _) = self.send_result(&registered, result).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        registered
    }

    /// The ID and the log of each stored deployment of `mac`, oldest first.
    async fn logs_of(&self, mac: &str) -> Vec<(String, Option<Vec<u8>>)> {
        sqlx::query_as(
            "SELECT id, log FROM deployments LEFT JOIN deployment_logs ON deployment_id = id \
             WHERE mac = ? ORDER BY deployments.rowid",
        )
        .bind(mac)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn send_facts(&self, facts: &Value) -> (StatusCode, Value) {
        let body = registration_with(facts).to_string();
        assert!(body.len() <= REGISTRATION_LIMIT);
        self.register_body(&body, "application/json").await
    }
}

#[tokio::test]
async fn repeated_runs_leave_the_newest_deployments_and_their_logs() {
    assert_eq!(ENDED_DEPLOYMENTS_KEPT, 10);
    let api = Api::with_record("http-limits-rounds", "[]", json!([])).await;
    let mut rounds = Vec::new();
    for round in 0..15 {
        let log = format!("the log of round {round}").into_bytes();
        // `round` expects 201 and a credential each time.
        let registered = api.round(PC_MAC, &failed_result(), &log).await;
        rounds.push((
            registered["deployment_id"].as_str().unwrap().to_owned(),
            Some(log),
        ));
    }

    assert_eq!(api.logs_of(PC_MAC).await, rounds[15 - HELD..]);
}

#[tokio::test]
async fn repeated_plan_failures_with_a_changed_fact_leave_the_newest_deployments() {
    let defaults = r#"[{"name": "Label", "value": "%Undefined%"}]"#;
    let api = Api::with_record("http-limits-failures", defaults, json!([])).await;
    let mut failed = Vec::new();
    for round in 0..15 {
        let (status, answer) = api.send_facts(&json!({ "memory_mib": 1024 + round })).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        failed.push((
            answer["failed"]["deployment_id"]
                .as_str()
                .unwrap()
                .to_owned(),
            None,
        ));
    }
    let kept = &failed[15 - HELD..];
    assert_eq!(api.logs_of(PC_MAC).await, kept);

    // The same facts again answer the latest deployment and store nothing.
    let (status, again) = api.send_facts(&json!({ "memory_mib": 1024 + 14 })).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["failed"]["deployment_id"], json!(failed[14].0));
    assert_eq!(api.logs_of(PC_MAC).await, kept);
}

#[tokio::test]
async fn the_newest_succeeded_deployment_stays_with_its_events_and_log() {
    let api = Api::with_record("http-limits-succeeded", "[]", json!([])).await;
    let earlier = api.round(PC_MAC, &json!("succeeded"), b"earlier").await;
    let succeeded = api.round(PC_MAC, &json!("succeeded"), b"succeeded").await;
    let events = api.events_of(&succeeded).await;
    assert_eq!(events.len(), 1);
    for _ in 0..15 {
        api.round(PC_MAC, &failed_result(), b"failed").await;
    }

    let stored = api.logs_of(PC_MAC).await;
    assert_eq!(stored.len(), HELD + 1);
    let id = succeeded["deployment_id"].as_str().unwrap().to_owned();
    assert_eq!(stored[0], (id, Some(b"succeeded".to_vec())));
    assert_eq!(api.events_of(&succeeded).await, events);
    assert_eq!(api.reported(&succeeded).await.0, "succeeded");
    assert!(api.events_of(&earlier).await.is_empty());
}

#[tokio::test]
async fn a_delete_leaves_other_mac_addresses_and_every_blob() {
    let api = Api::with_record("http-limits-others", "[]", json!([])).await;
    let record = json!({ "mac": OTHER_MAC, "task_sequence": "W11" });
    api.create_record(&record.to_string()).await;
    let ended = api.round(OTHER_MAC, &failed_result(), b"ended").await;
    let running = api.registered(&[OTHER_MAC]).await;
    let others = api.logs_of(OTHER_MAC).await;
    assert_eq!(others.len(), 2);
    let events = api.events_of(&ended).await;

    for _ in 0..15 {
        api.round(PC_MAC, &failed_result(), b"failed").await;
    }

    assert_eq!(api.logs_of(PC_MAC).await.len(), HELD);
    assert_eq!(api.logs_of(OTHER_MAC).await, others);
    assert_eq!(api.events_of(&ended).await, events);
    assert_eq!(api.reported(&running).await.0, "running");
    let sha256 = running["manifest"][0]["sha256"].as_str().unwrap();
    let id = &running["deployment_id"];
    let blob = api.blob_of(id, sha256, Some(&bearer_of(&running))).await;
    assert_eq!(blob, (StatusCode::OK, APPEND.to_vec()));
}

#[tokio::test]
async fn a_late_call_on_a_deleted_deployment_gets_401() {
    let api = Api::with_record("http-limits-late", "[]", json!([])).await;
    let deleted = api.round(PC_MAC, &failed_result(), b"deleted").await;
    for _ in 0..HELD {
        api.round(PC_MAC, &failed_result(), b"failed").await;
    }

    let id = &deleted["deployment_id"];
    let bearer = bearer_of(&deleted);
    for (method, route, body) in [
        (Method::POST, "events", log_batch(&[2], "late")),
        (Method::POST, "heartbeat", String::new()),
        (Method::PUT, "result", failed_result().to_string()),
        (Method::PUT, "log", "late".to_owned()),
    ] {
        let json = Some("application/json");
        let (status, _) = api
            .report(method, id, route, body.as_bytes(), json, Some(&bearer))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
    }
    let sha256 = deleted["manifest"][0]["sha256"].as_str().unwrap();
    let (status, _) = api.blob_of(id, sha256, Some(&bearer)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(api.events_of(&deleted).await.is_empty());
    assert_eq!(api.logs_of(PC_MAC).await.len(), HELD);
}

#[tokio::test]
async fn a_registration_that_would_store_over_8_mib_is_refused() {
    assert_eq!(DEPLOYMENT_LIMIT, 8 * 1024 * 1024);
    let api = Api::with_record("http-limits-registration", "[]", json!([])).await;
    // The server stores each empty disk as three unknown values.
    let empty_disks = |count: usize| {
        let mut facts = every_fact();
        facts["disks"] = json!(vec![json!({}); count]);
        facts
    };
    let (status, _) = api.send_facts(&empty_disks(600_000)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(api.deployments().await.is_empty());

    let (status, answer) = api.send_facts(&every_fact()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let registered = &answer["registered"];
    api.send_result(registered, &json!("succeeded")).await;
    let (status, answer) = api.send_facts(&empty_disks(100_000)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
}

const MIB: usize = 1024 * 1024;

#[tokio::test]
async fn events_past_the_limit_are_refused_and_the_other_reports_still_work() {
    assert_eq!(DEPLOYMENT_EVENTS_LIMIT, 32 * MIB);
    assert_eq!(EVENT_ROW_BYTES, 128);
    let api = Api::with_record("http-limits-events", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    for number in 1..32 {
        let batch = counted_batch(&[(number, MIB)]);
        let status = api.send_events(&registered, &batch).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "event {number}");
    }
    // One byte too many, and then exactly the limit.
    let over = counted_batch(&[(32, MIB - 300), (33, 301)]);
    let last = counted_batch(&[(32, MIB - 300), (33, 300)]);
    assert_eq!(
        api.send_events(&registered, &over).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(api.events_of(&registered).await.len(), 31);
    assert_eq!(
        api.send_events(&registered, &last).await,
        StatusCode::NO_CONTENT
    );
    let stored = api.events_of(&registered).await;
    assert_eq!(stored.len(), 33);

    // A new event is refused, alone and beside one that the server holds.
    for batch in [log_batch(&[34], "new"), log_batch(&[33, 34], "new")] {
        assert_eq!(
            api.send_events(&registered, &batch).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
    assert_eq!(
        api.send_events(&registered, &last).await,
        StatusCode::NO_CONTENT
    );
    assert!(api.events_of(&registered).await == stored);

    let id = &registered["deployment_id"];
    let bearer = bearer_of(&registered);
    let (status, _) = api
        .report(Method::POST, id, "heartbeat", b"", None, Some(&bearer))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = api.send_result(&registered, &json!("succeeded")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        api.log_status(&registered, b"log").await,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn events_after_the_result_count_toward_the_limit() {
    let api = Api::with_record("http-limits-late-events", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    for number in 1..=32 {
        if number == 17 {
            api.send_result(&registered, &json!("succeeded")).await;
        }
        let batch = counted_batch(&[(number, MIB)]);
        let status = api.send_events(&registered, &batch).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "event {number}");
    }

    let status = api
        .send_events(&registered, &log_batch(&[33], "late"))
        .await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(api.events_of(&registered).await.len(), 32);
}

/// Characters of more than one byte count by their bytes.
#[tokio::test]
async fn an_event_counts_its_bytes_and_not_its_characters() {
    let api = Api::with_record("http-limits-characters", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    let text = "\u{20ac}".repeat(400_000);
    for number in 1..=27 {
        let status = api
            .send_events(&registered, &log_batch(&[number], &text))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "event {number}");
    }

    let status = api.send_events(&registered, &log_batch(&[28], &text)).await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_database_file_stops_growing() {
    let api = Api::with_record("http-limits-file", "[]", json!([])).await;
    let log = vec![b'x'; MIB / 4];
    let mut pages = Vec::new();
    for _ in 0..30 {
        api.round(PC_MAC, &failed_result(), &log).await;
        let count: i64 = sqlx::query_scalar("PRAGMA page_count")
            .fetch_one(&api.pool)
            .await
            .unwrap();
        pages.push(count);
    }

    // A log fills over 60 pages, so each of the first rounds grows the file.
    assert!(
        pages[..11].windows(2).all(|two| two[1] - two[0] > 60),
        "{pages:?}"
    );
    // The small rows can split a page of their table once more. None of the
    // later rounds needs a page for its log.
    assert!(pages[29] - pages[11] < 8, "{pages:?}");
}

//! The serde forms of `DeploymentSummary` and `StoredEvent`, and the rule
//! for a deployment that is not heard from.

use deployarr_core::agent_api::{Event, HEARTBEAT_INTERVAL_SECS};
use deployarr_core::monitor::{
    DeploymentState, DeploymentSummary, NOT_HEARD_FROM_SECS, StoredEvent,
};
use serde_json::{Value, json};

const ID: &str = "6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60";
const STEP: &str = "00000000-0000-4000-8000-000000000002";

fn summary_json() -> Value {
    json!({
        "id": ID,
        "mac": "00:15:5D:01:02:03",
        "state": "running",
        "error": null,
        "task_sequence": "W11-PRO-STD",
        "version": 3,
        "current_step": { "node": STEP, "kind": "run_powershell" },
        "last_heartbeat_at": 1_000_060,
        "created_at": 1_000_000,
    })
}

fn summary() -> DeploymentSummary {
    serde_json::from_value(summary_json()).unwrap()
}

#[test]
fn a_summary_reads_and_writes_the_list_s_json() {
    let summary = summary();

    assert_eq!(summary.state, DeploymentState::Running);
    assert_eq!(summary.task_sequence.as_str(), "W11-PRO-STD");
    assert_eq!(summary.version, 3);
    assert_eq!(serde_json::to_value(&summary).unwrap(), summary_json());
}

#[test]
fn a_summary_refuses_an_unknown_state_or_field() {
    let mut unknown_state = summary_json();
    unknown_state["state"] = json!("paused");
    assert!(serde_json::from_value::<DeploymentSummary>(unknown_state).is_err());

    let mut extra = summary_json();
    extra["name"] = json!("x");
    assert!(serde_json::from_value::<DeploymentSummary>(extra).is_err());
}

#[test]
fn each_state_reads_back_from_its_name() {
    for state in [
        DeploymentState::Running,
        DeploymentState::Succeeded,
        DeploymentState::Failed,
    ] {
        assert_eq!(DeploymentState::from_name(state.as_str()), Some(state));
        assert_eq!(serde_json::to_value(state).unwrap(), json!(state.as_str()));
    }
    assert_eq!(DeploymentState::from_name("Running"), None);
}

#[test]
fn a_stored_event_reads_and_writes_the_events_route_s_json() {
    let json = json!({
        "seq": 12,
        "number": 4,
        "received_at": 1_000_030,
        "event": { "step_end": { "node": STEP, "end": "succeeded" } },
    });

    let stored: StoredEvent = serde_json::from_value(json.clone()).unwrap();

    assert_eq!((stored.seq, stored.number), (12, 4));
    assert!(matches!(stored.event, Event::StepEnd { .. }));
    assert_eq!(serde_json::to_value(&stored).unwrap(), json);
}

#[test]
fn a_running_deployment_is_not_heard_from_after_three_heartbeat_intervals() {
    assert_eq!(NOT_HEARD_FROM_SECS, 3 * HEARTBEAT_INTERVAL_SECS);
    let summary = summary();
    let heard = summary.last_heartbeat_at.unwrap();
    let limit = i64::try_from(NOT_HEARD_FROM_SECS).unwrap();

    assert_eq!(summary.silence(heard), None);
    assert_eq!(summary.silence(heard + limit), None);
    assert_eq!(
        summary.silence(heard + limit + 1),
        Some(NOT_HEARD_FROM_SECS + 1)
    );
    // A browser clock behind the server's is not a silence.
    assert_eq!(summary.silence(heard - 600), None);
}

#[test]
fn with_no_heartbeat_the_creation_counts_as_the_last_contact() {
    let mut summary = summary();
    summary.last_heartbeat_at = None;
    let limit = i64::try_from(NOT_HEARD_FROM_SECS).unwrap();

    assert_eq!(summary.silence(summary.created_at + limit), None);
    assert_eq!(
        summary.silence(summary.created_at + limit + 5),
        Some(NOT_HEARD_FROM_SECS + 5)
    );
}

#[test]
fn a_deployment_that_ended_is_never_not_heard_from() {
    let mut summary = summary();
    for state in [DeploymentState::Succeeded, DeploymentState::Failed] {
        summary.state = state;
        assert_eq!(summary.silence(summary.created_at + 86_400), None);
    }
}

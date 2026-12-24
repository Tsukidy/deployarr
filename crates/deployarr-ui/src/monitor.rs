//! The logic of the Deployments screen and a deployment's page, apart from
//! the page: the list that the list stream keeps current, the step timeline
//! and log that a deployment's event stream builds, and the text that the
//! screens show.
//!
//! The functions here are pure, so the tests run them on the host.

use std::collections::BTreeMap;

use deployarr_core::action::ActionKind;
use deployarr_core::agent_api::{Event, Severity, StepEnd};
use deployarr_core::deployment::DeploymentId;
use deployarr_core::monitor::{DeploymentState, DeploymentSummary, StoredEvent};
use deployarr_core::sequence::NodeId;

use crate::editor::ApiError;

/// The path of the Deployments screen. A deployment's page is under it.
pub const DEPLOYMENTS: &str = "/deployments";

/// The admin API's stream of the deployment list.
pub const LIST_STREAM_URL: &str = "/api/v1/admin/deployments/stream";

/// The admin API's stream of the events of deployment `id`.
pub fn events_stream_url(id: &DeploymentId) -> String {
    format!("/api/v1/admin/deployments/{}/events/stream", id.0)
}

/// The path of the page of deployment `id`.
pub fn page_path(id: &DeploymentId) -> String {
    format!("{DEPLOYMENTS}/{}", id.0)
}

/// Reads the deployment that a page's path names, such as
/// `/deployments/6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60`. `None` when the path
/// is not under the Deployments screen. `Some(Err)` holds the text that is
/// not a deployment ID.
pub fn page_deployment(path: &str) -> Option<Result<DeploymentId, String>> {
    let rest = path.trim_end_matches('/').strip_prefix(DEPLOYMENTS)?;
    let text = rest.strip_prefix('/')?;
    Some(
        serde_json::from_value(serde_json::Value::String(text.to_owned()))
            .map_err(|_| text.to_owned()),
    )
}

/// Reads the data of one event of the list stream.
///
/// # Errors
///
/// The data is not a deployment as the admin API writes it.
pub fn read_summary(data: &str) -> Result<DeploymentSummary, ApiError> {
    serde_json::from_str(data).map_err(|error| {
        ApiError::new(format!(
            "the server sent a deployment that does not read: {error}"
        ))
    })
}

/// Reads the data of one event of a deployment's event stream.
///
/// # Errors
///
/// The data is not an event as the admin API writes it.
pub fn read_event(data: &str) -> Result<StoredEvent, ApiError> {
    serde_json::from_str(data).map_err(|error| {
        ApiError::new(format!(
            "the server sent an event that does not read: {error}"
        ))
    })
}

/// The deployment list, as the list stream keeps it current.
///
/// The stream first sends each deployment, newest first, and then each new
/// deployment and each one that changed. A client that reconnects gets the
/// whole list again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeploymentList {
    entries: Vec<DeploymentSummary>,
}

impl DeploymentList {
    /// Takes one deployment from the stream. A deployment that the list
    /// holds is replaced in its place. A new one goes before each one that
    /// the server created earlier, so the list stays newest first, and after
    /// each one created in the same second, as the stream sent them.
    pub fn apply(&mut self, summary: DeploymentSummary) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == summary.id) {
            *entry = summary;
            return;
        }
        let at = self
            .entries
            .iter()
            .position(|entry| entry.created_at < summary.created_at)
            .unwrap_or(self.entries.len());
        self.entries.insert(at, summary);
    }

    /// Each deployment, newest first.
    pub fn entries(&self) -> &[DeploymentSummary] {
        &self.entries
    }

    /// The deployment `id`, when the stream has sent it.
    pub fn get(&self, id: &DeploymentId) -> Option<&DeploymentSummary> {
        self.entries.iter().find(|entry| entry.id == *id)
    }
}

/// One run of a step: a step start, its step end, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Whether a step start began the run. A step end with no open run, such
    /// as for a step whose condition failed to evaluate, makes a run with no
    /// start.
    pub started: bool,
    /// How the run ended. `None` while the step runs, or when the step
    /// started again with no end, such as after a crash.
    pub end: Option<StepEnd>,
}

/// A step in the timeline, with each of its runs in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub node: NodeId,
    /// The step's action, from its latest step start. `None` when the
    /// record holds no step start for the step.
    pub kind: Option<ActionKind>,
    pub runs: Vec<Run>,
}

/// A log line that the agent sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// The step or group that the line is about.
    pub node: NodeId,
    pub severity: Severity,
    /// The line's text, with ` (truncated)` after a text that the agent
    /// shortened.
    pub text: String,
}

/// A deployment's step timeline and log, as its event stream builds them.
///
/// The timeline pairs a step's events by node, across the agent's runs, in
/// the order of the agent's numbers. A step start opens a run of its step.
/// A step end closes the step's open run, which an earlier run of the agent
/// may have opened, or makes a run with no start when no run is open. So a
/// second step start for a node shows as the same step starting again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    /// Each event that the stream sent, by the agent's number.
    events: BTreeMap<i64, Event>,
    steps: Vec<Step>,
    log: Vec<LogLine>,
}

impl Timeline {
    /// Takes one event from the stream. An event whose number the timeline
    /// holds changes nothing. An event whose number is below another's
    /// builds the timeline again in the order of the numbers.
    pub fn apply(&mut self, stored: StoredEvent) {
        let last = self.events.last_key_value().map(|(number, _)| *number);
        if self.events.contains_key(&stored.number) {
            return;
        }
        if last.is_none_or(|last| stored.number > last) {
            add(&mut self.steps, &mut self.log, &stored.event);
            self.events.insert(stored.number, stored.event);
            return;
        }
        self.events.insert(stored.number, stored.event);
        self.steps.clear();
        self.log.clear();
        for event in self.events.values() {
            add(&mut self.steps, &mut self.log, event);
        }
    }

    /// Each step, in the order of its first event.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Each log line, in the order of the agent's numbers.
    pub fn log(&self) -> &[LogLine] {
        &self.log
    }
}

fn add(steps: &mut Vec<Step>, log: &mut Vec<LogLine>, event: &Event) {
    let step = |steps: &mut Vec<Step>, node: NodeId| -> usize {
        if let Some(at) = steps.iter().position(|step| step.node == node) {
            return at;
        }
        steps.push(Step {
            node,
            kind: None,
            runs: Vec::new(),
        });
        steps.len() - 1
    };
    match event {
        Event::StepStart { node, kind, .. } => {
            let at = step(steps, *node);
            steps[at].kind = Some(*kind);
            steps[at].runs.push(Run {
                started: true,
                end: None,
            });
        }
        Event::StepEnd { node, end } => {
            let at = step(steps, *node);
            match steps[at].runs.last_mut() {
                Some(run) if run.end.is_none() => run.end = Some(end.clone()),
                _ => steps[at].runs.push(Run {
                    started: false,
                    end: Some(end.clone()),
                }),
            }
        }
        Event::Log {
            node,
            severity,
            text,
            truncated,
        } => log.push(LogLine {
            node: *node,
            severity: *severity,
            text: event_text(text, *truncated),
        }),
    }
}

/// An event's text as the page shows it. A text that the agent shortened
/// ends with ` (truncated)`.
fn event_text(text: &str, truncated: bool) -> String {
    let mark = if truncated { " (truncated)" } else { "" };
    format!("{text}{mark}")
}

/// The action as the task sequence JSON tags it, such as `run_powershell`.
pub fn kind_text(kind: ActionKind) -> String {
    match serde_json::to_value(kind) {
        Ok(serde_json::Value::String(tag)) => tag,
        _ => format!("{kind:?}"),
    }
}

/// A node's ID as the task sequence JSON writes it.
pub fn node_text(node: &NodeId) -> String {
    node.0.to_string()
}

/// A step as the screens name it: its action and its node.
pub fn step_text(kind: Option<ActionKind>, node: &NodeId) -> String {
    match kind {
        Some(kind) => format!("{} {}", kind_text(kind), node_text(node)),
        None => format!("step {}", node_text(node)),
    }
}

/// A span of time in whole seconds, minutes, or hours, such as `3 minutes`.
pub fn span_text(secs: u64) -> String {
    let (count, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        _ => (secs / 3600, "hour"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

/// The deployment's state at `now`, in seconds since the Unix epoch. A
/// running deployment that [`DeploymentSummary::silence`] marks shows how
/// long it has not been heard from. A failed one shows its error.
pub fn state_text(summary: &DeploymentSummary, now: i64) -> String {
    match summary.state {
        DeploymentState::Running => match summary.silence(now) {
            Some(silent) => format!("running, not heard from for {}", span_text(silent)),
            None => "running".to_owned(),
        },
        DeploymentState::Succeeded => "succeeded".to_owned(),
        DeploymentState::Failed => match &summary.error {
            Some(error) => format!("failed: {error}"),
            None => "failed".to_owned(),
        },
    }
}

/// The time of the last heartbeat, as its age at `now`.
pub fn heartbeat_text(summary: &DeploymentSummary, now: i64) -> String {
    match summary.last_heartbeat_at {
        None => "none yet".to_owned(),
        Some(at) => {
            let age = u64::try_from(now.saturating_sub(at)).unwrap_or(0);
            format!("{} ago", span_text(age))
        }
    }
}

/// The step that the deployment runs, or `none`.
pub fn current_step_text(summary: &DeploymentSummary) -> String {
    match &summary.current_step {
        Some(step) => step_text(Some(step.kind), &step.node),
        None => "none".to_owned(),
    }
}

/// One run of a step, such as `Started again: succeeded.`. `again` says
/// whether an earlier run of the step started, and `last` whether the run is
/// the step's latest.
pub fn run_text(run: &Run, again: bool, last: bool) -> String {
    let start = match (run.started, again) {
        (true, false) => "Started",
        (true, true) => "Started again",
        (false, _) => "Ended with no start",
    };
    let end = match &run.end {
        Some(StepEnd::Succeeded) => "succeeded".to_owned(),
        Some(StepEnd::Failed { reason, truncated }) => {
            format!("failed: {}", event_text(reason, *truncated))
        }
        Some(StepEnd::Reboot { rerun: false }) => "succeeded, and asked for a reboot".to_owned(),
        Some(StepEnd::Reboot { rerun: true }) => {
            "asked for a reboot, and runs again after it".to_owned()
        }
        None if last => "has not ended".to_owned(),
        None => "did not end".to_owned(),
    };
    format!("{start}: {end}.")
}

/// Each run of `step` as [`run_text`] writes it, in order.
pub fn run_texts(step: &Step) -> Vec<String> {
    let mut started = false;
    let count = step.runs.len();
    step.runs
        .iter()
        .enumerate()
        .map(|(at, run)| {
            let text = run_text(run, started && run.started, at + 1 == count);
            started |= run.started;
            text
        })
        .collect()
}

/// A log line's severity as the page writes it.
pub fn severity_text(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const STEP_A: &str = "00000000-0000-4000-8000-000000000002";
    const STEP_B: &str = "00000000-0000-4000-8000-000000000003";

    fn stored(seq: i64, number: i64, event: serde_json::Value) -> StoredEvent {
        serde_json::from_value(json!({
            "seq": seq, "number": number, "received_at": 0, "event": event,
        }))
        .unwrap()
    }

    fn start(node: &str) -> serde_json::Value {
        json!({ "step_start": { "node": node, "kind": "run_powershell", "templates": [] } })
    }

    fn end(node: &str) -> serde_json::Value {
        json!({ "step_end": { "node": node, "end": "succeeded" } })
    }

    fn summary(id: u128, created_at: i64) -> DeploymentSummary {
        serde_json::from_value(json!({
            "id": format!("00000000-0000-4000-8000-{id:012x}"),
            "mac": "00:15:5D:01:02:03",
            "state": "running",
            "error": null,
            "task_sequence": "W11",
            "version": 1,
            "current_step": null,
            "last_heartbeat_at": null,
            "created_at": created_at,
        }))
        .unwrap()
    }

    #[test]
    fn a_second_step_start_is_the_same_step_starting_again() {
        let mut timeline = Timeline::default();
        timeline.apply(stored(1, 1, start(STEP_A)));
        timeline.apply(stored(2, 2, start(STEP_A)));
        timeline.apply(stored(3, 3, end(STEP_A)));

        let steps = timeline.steps();
        assert_eq!(steps.len(), 1);
        assert_eq!(
            run_texts(&steps[0]),
            ["Started: did not end.", "Started again: succeeded."]
        );
    }

    #[test]
    fn a_step_end_closes_a_run_that_an_earlier_agent_run_opened() {
        let mut timeline = Timeline::default();
        timeline.apply(stored(1, 1, start(STEP_A)));
        timeline.apply(stored(
            2,
            2,
            json!({ "step_end": {
            "node": STEP_A, "end": { "failed": { "reason": "interrupted" } },
        } }),
        ));
        timeline.apply(stored(3, 3, end(STEP_B)));

        assert_eq!(
            run_texts(&timeline.steps()[0]),
            ["Started: failed: interrupted."]
        );
        assert_eq!(timeline.steps()[1].kind, None);
        assert_eq!(
            run_texts(&timeline.steps()[1]),
            ["Ended with no start: succeeded."]
        );
    }

    #[test]
    fn a_text_that_the_agent_shortened_shows_as_truncated() {
        let mut timeline = Timeline::default();
        timeline.apply(stored(
            1,
            1,
            json!({ "log": {
                "node": STEP_A, "severity": "info", "text": "the start", "truncated": true,
            } }),
        ));
        timeline.apply(stored(
            2,
            2,
            json!({ "step_end": {
                "node": STEP_A, "end": { "failed": { "reason": "it", "truncated": true } },
            } }),
        ));

        assert_eq!(timeline.log()[0].text, "the start (truncated)");
        assert_eq!(
            run_texts(&timeline.steps()[0]),
            ["Ended with no start: failed: it (truncated)."]
        );
    }

    #[test]
    fn events_follow_the_agent_s_numbers_and_count_once() {
        let mut timeline = Timeline::default();
        timeline.apply(stored(1, 2, end(STEP_A)));
        timeline.apply(stored(2, 1, start(STEP_A)));
        timeline.apply(stored(3, 2, end(STEP_A)));

        assert_eq!(run_texts(&timeline.steps()[0]), ["Started: succeeded."]);
    }

    #[test]
    fn a_reboot_that_reruns_the_step_leaves_it_to_start_again() {
        let mut timeline = Timeline::default();
        timeline.apply(stored(1, 1, start(STEP_A)));
        timeline.apply(stored(
            2,
            2,
            json!({ "step_end": {
            "node": STEP_A, "end": { "reboot": { "rerun": true } },
        } }),
        ));
        timeline.apply(stored(3, 3, start(STEP_A)));

        assert_eq!(
            run_texts(&timeline.steps()[0]),
            [
                "Started: asked for a reboot, and runs again after it.",
                "Started again: has not ended."
            ]
        );
    }

    #[test]
    fn the_list_replaces_a_deployment_in_place_and_puts_a_new_one_first() {
        let mut list = DeploymentList::default();
        list.apply(summary(2, 200));
        list.apply(summary(1, 100));
        let mut changed = summary(2, 200);
        changed.last_heartbeat_at = Some(260);
        list.apply(changed.clone());
        list.apply(summary(3, 300));

        let ids: Vec<i64> = list
            .entries()
            .iter()
            .map(|entry| entry.created_at)
            .collect();
        assert_eq!(ids, [300, 200, 100]);
        assert_eq!(list.get(&changed.id), Some(&changed));
    }

    #[test]
    fn a_page_path_names_its_deployment() {
        let id = summary(7, 0).id;
        assert_eq!(page_deployment(&page_path(&id)), Some(Ok(id)));
        assert_eq!(page_deployment("/deployments/"), None);
        assert_eq!(page_deployment("/deployments"), None);
        assert_eq!(page_deployment("/task-sequences"), None);
        assert_eq!(
            page_deployment("/deployments/nope"),
            Some(Err("nope".to_owned()))
        );
    }

    #[test]
    fn spans_and_states_read_as_text() {
        assert_eq!(span_text(1), "1 second");
        assert_eq!(span_text(181), "3 minutes");
        assert_eq!(span_text(7200), "2 hours");

        let mut running = summary(1, 1000);
        assert_eq!(state_text(&running, 1000), "running");
        assert_eq!(
            state_text(&running, 1000 + 240),
            "running, not heard from for 4 minutes"
        );
        assert_eq!(heartbeat_text(&running, 1000), "none yet");
        running.last_heartbeat_at = Some(1180);
        assert_eq!(heartbeat_text(&running, 1240), "1 minute ago");

        running.state = DeploymentState::Failed;
        running.error = Some("no image".to_owned());
        assert_eq!(state_text(&running, 99_999), "failed: no image");
    }
}

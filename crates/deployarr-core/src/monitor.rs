//! The serde forms of what the admin API shows of deployments: each
//! deployment in the list, and each event that its agent sent, as the server
//! stored it. The server writes them, and the web UI reads them, so both
//! share these types.
//!
//! A [`DeploymentSummary`] gives a deployment's state, task sequence, pinned
//! version, current step, and last heartbeat. [`DeploymentSummary::silence`]
//! says when the web UI shows a running deployment as not heard from. A
//! [`StoredEvent`] is an event that the agent sent, with its place in the
//! server's store.

use alloc::string::String;

use serde::{Deserialize, Serialize};

use crate::action::ActionKind;
use crate::agent_api::{Event, HEARTBEAT_INTERVAL_SECS};
use crate::deployment::DeploymentId;
use crate::sequence::{NodeId, TaskSequenceId};

/// A deployment's state. It is written as `"running"`, `"succeeded"`, or
/// `"failed"`. Succeeded and Failed are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentState {
    Running,
    Succeeded,
    Failed,
}

impl DeploymentState {
    /// The state as the admin API and the database write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    /// Reads the state that [`Self::as_str`] writes. `None` for any other
    /// text.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "running" => Some(Self::Running),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// How long a running deployment goes without a heartbeat before the web UI
/// shows it as not heard from, in seconds: three heartbeat intervals, so
/// three heartbeats in a row are late.
pub const NOT_HEARD_FROM_SECS: u64 = 3 * HEARTBEAT_INTERVAL_SECS;

/// One deployment in the admin API's list.
///
/// ```json
/// {
///   "id": "6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60",
///   "mac": "00:15:5D:01:02:03",
///   "state": "running",
///   "error": null,
///   "task_sequence": "W11-PRO-STD",
///   "version": 3,
///   "current_step": {"node": "00000000-0000-4000-8000-000000000002", "kind": "run_powershell"},
///   "last_heartbeat_at": 1766584860,
///   "created_at": 1766584800
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentSummary {
    pub id: DeploymentId,
    /// The MAC address of the pre-staged record that matched.
    pub mac: String,
    pub state: DeploymentState,
    /// Why a failed deployment failed. `None` in another state.
    pub error: Option<String>,
    /// The ID of the task sequence.
    pub task_sequence: TaskSequenceId,
    /// The version of the task sequence that the deployment pins.
    pub version: u32,
    /// The step that runs, when the agent's latest step event is a step
    /// start. `None` before the first step starts, and after a step ends
    /// until the next one starts.
    pub current_step: Option<CurrentStep>,
    /// The time of the agent's last heartbeat, in seconds since the Unix
    /// epoch. `None` until the first one.
    pub last_heartbeat_at: Option<i64>,
    /// When the server created the deployment, in seconds since the Unix
    /// epoch.
    pub created_at: i64,
}

impl DeploymentSummary {
    /// How long the deployment has gone without a heartbeat at `now`, in
    /// seconds since the Unix epoch, when the web UI shows it as not heard
    /// from. Otherwise `None`.
    ///
    /// A running deployment is not heard from when its last heartbeat, or
    /// its creation when the agent has sent none, is more than
    /// [`NOT_HEARD_FROM_SECS`] before `now`. A deployment that ended is
    /// never not heard from, because its agent stops sending heartbeats.
    pub fn silence(&self, now: i64) -> Option<u64> {
        if self.state != DeploymentState::Running {
            return None;
        }
        let heard = self.last_heartbeat_at.unwrap_or(self.created_at);
        let silent = u64::try_from(now.saturating_sub(heard)).ok()?;
        (silent > NOT_HEARD_FROM_SECS).then_some(silent)
    }
}

/// The step that a deployment runs, as its step start event names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentStep {
    /// The step's node in the task sequence.
    pub node: NodeId,
    /// The step's action, such as `run_powershell`.
    pub kind: ActionKind,
}

/// An event that a deployment's agent sent, as the server stored it.
///
/// ```json
/// {
///   "seq": 12,
///   "number": 4,
///   "received_at": 1766584830,
///   "event": {"step_end": {"node": "00000000-0000-4000-8000-000000000002", "end": "succeeded"}}
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredEvent {
    /// The event's place in the server's store. It grows with each event
    /// that the server stores, for every deployment, and the streams send it
    /// as the event's ID.
    pub seq: i64,
    /// The number that the agent gave the event.
    pub number: i64,
    /// When the server stored the event, in seconds since the Unix epoch.
    pub received_at: i64,
    pub event: Event,
}

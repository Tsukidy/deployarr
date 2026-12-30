//! The trait that an add-on implements, and the types of its signatures that
//! `deployarr-core` does not have.

use deployarr_core::action::Action;
use deployarr_core::addon::KindId;
use deployarr_core::condition::Timestamp;
use deployarr_core::deployment::DeploymentId;
use deployarr_core::lookup::{IdentityKind, LookupInput};
use deployarr_core::manifest::EventKind;
use deployarr_core::sequence::{AuthoredSequence, NodeId, RunIn, Step, TaskSequenceId};
use deployarr_core::store::{Sensitivity, Value as VarValue};
use deployarr_core::variable::{SettableVarName, VarName};
use serde_json::Value;

/// An add-on's code, one function for each export of the component.
///
/// Every function has a default body that fails, so an add-on writes only the
/// functions that its manifest needs, and a new function never breaks it at
/// compile time. The functions take no `self`, because every call gets a new
/// instance. An add-on's state is its settings, its store, and its jobs.
///
/// `wit/addon.wit` gives the contract of each export and the host functions
/// that it may call.
#[expect(unused_variables, reason = "a default body only fails")]
pub trait AddOn {
    /// Decides which task sequence a PC gets.
    fn resolve(resolver: &KindId, input: &LookupInput) -> Result<Outcome, Error> {
        Err(not_implemented("resolve"))
    }

    /// Turns one stored add-on step, or one join slot, into built-in steps.
    fn expand(
        kind: &KindId,
        config: &Value,
        context: &ExpandContext,
    ) -> Result<Vec<Step<Action>>, Error> {
        Err(not_implemented("expand"))
    }

    /// Answers a `ServerCall` step. It must be safe to repeat after it fails.
    fn call(
        kind: &KindId,
        config: &Value,
        inputs: &[Assignment],
        context: &CallContext,
    ) -> Result<Vec<MarkedAssignment>, Error> {
        Err(not_implemented("call"))
    }

    /// Handles a deployment event, which arrives at least once.
    fn handle(event: &Event) -> Result<(), Error> {
        Err(not_implemented("handle"))
    }

    /// Runs a job that the add-on enqueued.
    fn run_job(job: &KindId, payload: &Value, attempt: u32) -> Result<(), JobFailure> {
        Err(JobFailure::GiveUp(not_implemented_text("run_job")))
    }

    /// Runs an admin action. `by` is the admin's account name.
    fn run_action(action: &KindId, input: &Value, by: &str) -> Result<ActionOutput, Error> {
        Err(not_implemented("run_action"))
    }

    /// Turns an uploaded file into a task sequence.
    fn import(importer: &KindId, filename: &str, data: &[u8]) -> Result<Draft, Error> {
        Err(not_implemented("import"))
    }

    /// Converts one document from version `from` to `from + 1`.
    fn migrate_config(scope: &ConfigScope, from: u32, document: Value) -> Result<Value, Error> {
        Err(not_implemented("migrate_config"))
    }

    /// Converts the add-on's store from data version `from` to `from + 1`. The
    /// error is the reason.
    fn migrate_data(from: u32) -> Result<(), String> {
        Err(not_implemented_text("migrate_data"))
    }
}

fn not_implemented(function: &str) -> Error {
    Error::Failed(not_implemented_text(function))
}

fn not_implemented_text(function: &str) -> String {
    format!("the add-on does not implement `{function}`")
}

/// Why a function did not do its work. The SDK itself answers a call for a
/// kind that the manifest does not declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Failed(String),
    /// What is wrong with the document that the function was given.
    Rejected(Vec<Diagnostic>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// A JSON pointer into the document that the message is about.
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// What a resolver found.
#[derive(Clone, PartialEq, Eq)]
pub enum Outcome {
    Matched(Match),
    /// Why nothing matched, for the trace.
    NoMatch(String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Match {
    pub task_sequence: TaskSequenceId,
    pub variables: Vec<MarkedAssignment>,
    /// The kind of the identity fact that the match rests on, or none from a
    /// prompt resolver.
    pub matched_on: Option<IdentityKind>,
}

/// A variable that the host sends. The host sends no secret one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub name: VarName,
    pub value: VarValue,
}

/// A variable that the add-on returns. It has no `Debug`, because its value can
/// be secret.
#[derive(Clone, PartialEq, Eq)]
pub struct MarkedAssignment {
    pub name: SettableVarName,
    pub value: VarValue,
    pub sensitivity: Sensitivity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandContext {
    /// Where the step or the join slot runs. A join slot is never `Either`.
    pub run_in: RunIn,
    /// The deployment's variables when the plan is made, without the secret
    /// ones.
    pub variables: Vec<Assignment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallContext {
    pub deployment: DeploymentId,
    pub node: NodeId,
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub kind: EventKind,
    /// The version of the payload's schema.
    pub schema_version: u32,
    pub at: Timestamp,
    pub deployment: Option<DeploymentId>,
    pub payload: Value,
}

/// Why a job did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobFailure {
    /// The host runs the job again with backoff.
    Retry(String),
    /// The host marks the job failed.
    GiveUp(String),
}

/// What an admin action shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutput {
    Message(String),
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Trace(Vec<String>),
    File {
        name: String,
        media_type: String,
        body: Vec<u8>,
    },
}

/// What an importer returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub task_sequence: AuthoredSequence,
    pub notes: Vec<Note>,
}

/// What an importer says about one step or group of its draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub node: NodeId,
    pub text: String,
}

/// What a document to migrate holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigScope {
    Settings,
    /// The config of a step of this kind.
    Step(KindId),
    /// The profile of a join kind.
    Join(KindId),
}

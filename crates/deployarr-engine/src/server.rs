use std::fmt;
use std::num::NonZeroU32;

use deployarr_core::sequence::NodeId;
use deployarr_core::store::{Sensitivity, Value};
use deployarr_core::variable::{SettableVarName, VarName};
use serde::{Deserialize, Serialize};

use crate::state::DeploymentId;

/// The server's side of a `ServerCall` step.
///
/// The engine runs a `ServerCall` itself and sends it through this trait. The
/// agent implements it over the agent API, which M2 adds. Tests use
/// [`crate::fake::FakeServer`].
///
/// The server finds the add-on and its config from the deployment and the
/// node, so no config or credential travels to the PC. It stores only a
/// successful result for each deployment and node, and replays it, so a rerun
/// after a crash assigns the same variables. A failed call is not stored, a
/// [`ServerError::Failed`] from the add-on included, so a rerun after a crash
/// calls the add-on again. An add-on's `steps.call` must therefore be safe to
/// repeat after it fails.
///
/// The engine fails the step when [`Server::call`] returns an error, and does
/// not retry it. The retry belongs to the implementation. See
/// `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume`.
pub trait Server {
    /// Sends one `ServerCall` and returns the variables to assign, in the
    /// order to assign them, each with its value and its [`Sensitivity`].
    ///
    /// A returned name never starts with `_`, because such a name belongs to
    /// the agent. The implementation parses the server's answer into
    /// [`SettableVarName`]s, and fails the call when one does not parse.
    ///
    /// The add-on marks each variable plain or secret, so the redactor masks
    /// a value that the add-on knows is sensitive, such as a token. A
    /// variable that is already secret stays secret, whatever the answer
    /// says. The server stores the marks with the successful result and
    /// replays them.
    ///
    /// The agent's implementation retries [`ServerError::Unreachable`] with
    /// backoff until the request's `max_runtime_secs` passes, and keeps
    /// retrying when it has none. It does not retry
    /// [`ServerError::Failed`], because that is the server's answer.
    ///
    /// # Errors
    ///
    /// [`ServerError`] when the call does not get a successful answer.
    fn call(&mut self, request: &ServerRequest) -> Result<Vec<Assignment>, ServerError>;
}

/// One variable that a `ServerCall` answer assigns: its name, its value, and
/// whether the add-on marks it plain or secret.
pub type Assignment = (SettableVarName, Value, Sensitivity);

/// What a `ServerCall` step sends.
///
/// It holds no secret value. The engine fails a step that names a variable
/// marked secret, and sends nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRequest {
    pub deployment: DeploymentId,
    /// The `ServerCall` step.
    pub node: NodeId,
    /// Each variable that the step's `send` names, in that order, with its
    /// value, or `None` when it is not set.
    pub values: Vec<(VarName, Option<Value>)>,
    /// The step's `max_runtime_secs`: how long the call may take, retries of
    /// an unreachable server included. `None` sets no limit.
    pub max_runtime_secs: Option<NonZeroU32>,
}

/// Why a `ServerCall` got no answer.
///
/// It holds no text from the server, because the add-on on the server holds
/// secrets that a message could echo. It is written in serde's externally
/// tagged form, such as `"unreachable"`, `"no_server"`, or
/// `{"failed": {"code": 503}}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerError {
    /// The agent could not reach the server, or lost the connection before
    /// the answer. The agent's implementation returns it only after its
    /// retries run out at the step's `max_runtime_secs`.
    Unreachable,
    /// The server failed the call with this code. It is an answer, so the
    /// implementation does not retry it, and the server does not store it.
    Failed { code: i32 },
    /// The agent has no server to send the call to, so it sent nothing. The
    /// M1 agent, which runs a task sequence from a local file, returns it for
    /// every call. It is not [`Self::Unreachable`], so a rule that retries an
    /// unreachable server never waits on a server that does not exist.
    NoServer,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => write!(f, "the server could not be reached"),
            Self::Failed { code } => write!(f, "the server failed the call with code {code}"),
            Self::NoServer => write!(f, "the agent has no server to send the call to"),
        }
    }
}

impl std::error::Error for ServerError {}

use std::fmt;

use deployarr_core::action::{ContentRef, SecretRef, SecretSource};
use deployarr_core::evaluate::ConditionError;
use deployarr_core::program::{Pc, Program};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::Vars;
use deployarr_core::substitution::SubstituteError;
use deployarr_core::template::Template;
use deployarr_core::variable::VarName;
use serde::{Deserialize, Serialize};

use crate::run::Failure;
use crate::server::ServerError;

pub use deployarr_core::deployment::DeploymentId;

/// Everything a run needs to go on from where it is.
///
/// [`crate::advance`] moves it one instruction at a time. Two runs of the same
/// program with the same variables, executor, and probe end in equal states.
///
/// The engine saves it to the state file after each instruction, and before a
/// step that the executor runs, with [`crate::save`]. It is written as a JSON
/// object with the fields below. `program` and `vars` take the saved forms
/// that `deployarr-core` gives them. The state file therefore holds secret
/// values as they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunState {
    pub deployment: DeploymentId,
    /// The program, frozen when the deployment starts.
    pub program: Program,
    /// The next instruction to run. [`Program::end`] when the run is done.
    pub pc: Pc,
    pub vars: Vars,
    /// The step that the executor is running. The engine sets it and saves
    /// the state before it hands a step to the executor, and clears it when it
    /// records what the executor returned. A saved state with it set means the
    /// step was interrupted.
    pub in_flight: Option<InFlight>,
    /// The step at `pc` that has started and has no final result yet. The
    /// engine sets it with `in_flight`, keeps it across a
    /// `Reboot { rerun: true }`, and clears it when it records the step's
    /// final result. A step that has started runs again without its
    /// condition being evaluated, so its condition is evaluated only before
    /// its first run.
    pub started: Option<Started>,
    /// The result of the last step that ran, like MDT's
    /// `_SMSTSLastActionSucceeded`. A skipped step and a group whose condition
    /// fails to evaluate leave it unchanged.
    pub last: Option<StepResult>,
    /// An action's own progress across its reruns. The step reads, sets, and
    /// saves it through its [`crate::StepVars`]. The engine keeps it across
    /// a `Reboot { rerun: true }` and clears it when it records a step's final
    /// result or skips a step that has not started.
    pub progress: Option<StepProgress>,
    /// The failure that ended the deployment. The engine sets it in the same
    /// save that leaves `pc` at the group or step that failed. A run from a
    /// state that holds it returns [`crate::Stop::Failed`] with it at once,
    /// and runs nothing.
    pub failed: Option<Failure>,
}

impl RunState {
    /// A run that starts at the program's first instruction.
    pub fn new(deployment: DeploymentId, program: Program, vars: Vars) -> Self {
        Self {
            deployment,
            program,
            pc: Pc(0),
            vars,
            in_flight: None,
            started: None,
            last: None,
            progress: None,
            failed: None,
        }
    }

    /// Whether the run has reached [`Program::end`].
    pub fn is_done(&self) -> bool {
        self.pc >= self.program.end()
    }
}

/// The step that the executor is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InFlight {
    pub node: NodeId,
}

/// The step that has started and has no final result yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Started {
    pub node: NodeId,
}

/// An action's own progress across its reruns, such as the pass count of
/// `InstallUpdates`. The action chooses what the bytes hold.
///
/// It is written as an array of the bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StepProgress(pub Vec<u8>);

/// The result of a step that ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepResult {
    pub node: NodeId,
    pub outcome: StepOutcome,
}

/// It is written as `"succeeded"` or `{"failed": ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    /// The step succeeded. A `Reboot { rerun: false }` counts as success.
    Succeeded,
    Failed(StepFailure),
}

/// Why a step failed.
///
/// No variant holds substituted text or a variable's value, and a
/// [`StepFailure::Reason`] is redacted, so an error message cannot leak a
/// secret. It is written in serde's externally tagged
/// form, such as `{"code": 5}` or `"interrupted"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StepFailure {
    /// The step's condition failed to evaluate. An error is never false.
    Condition(ConditionError),
    /// One of the step's templates could not be substituted.
    Substitute {
        template: Template,
        error: SubstituteError,
    },
    /// The executor failed the step with this code.
    Code(i32),
    /// The executor failed the step with this code and reason, through
    /// [`StepVars::fail`](crate::StepVars::fail), which redacted the reason.
    Reason { code: i32, reason: String },
    /// A `RunCommand` or `RunPowerShell` step was interrupted by a crash or a
    /// power loss, and its `rerun_if_interrupted` is not set. The engine does
    /// not assume that the command is safe to run again.
    Interrupted,
    /// A `ServerCall` step names a variable marked secret, so the engine sent
    /// nothing.
    SecretSend { name: VarName },
    /// A `ServerCall` got no answer from the server.
    Server(ServerError),
    /// The content source could not give the content of a step file, so the
    /// step did not run.
    Content { content: ContentRef },
    /// The secret source could not give the package of an
    /// `AddProvisioningPackage` step, so the step did not run.
    Secret { secret: SecretRef },
    /// The engine could not create the step's private folder, write a file
    /// into it, or delete it. A log line of the step says why.
    StepFolder,
}

impl fmt::Display for StepFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Condition(error) => write!(f, "the step's condition failed to evaluate: {error}"),
            Self::Substitute { template, error } => {
                write!(f, "cannot substitute `{}`: {error}", template.as_str())
            }
            Self::Code(code) => write!(f, "the step failed with code {code}"),
            Self::Reason { code, reason } => {
                write!(f, "the step failed with code {code}: {reason}")
            }
            Self::Interrupted => write!(
                f,
                "the step was interrupted, and it does not set `rerun_if_interrupted`"
            ),
            Self::SecretSend { name } => write!(
                f,
                "the step sends `{name}`, which is marked secret, so nothing was sent"
            ),
            Self::Server(error) => write!(f, "the server call failed: {error}"),
            Self::Content { content } => {
                write!(f, "cannot read the content `{content}` of a step file")
            }
            Self::Secret { secret } => {
                let source = match secret.source {
                    SecretSource::StepConfig => "step_config",
                    SecretSource::JoinProfile => "join_profile",
                    SecretSource::AddOnSettings => "addon_settings",
                };
                write!(
                    f,
                    "cannot read the secret `{}` of `{source}`",
                    secret.field.as_str()
                )
            }
            Self::StepFolder => write!(
                f,
                "the engine could not prepare or delete the step's private folder"
            ),
        }
    }
}

impl std::error::Error for StepFailure {}

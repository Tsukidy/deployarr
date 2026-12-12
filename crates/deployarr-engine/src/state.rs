use std::fmt;

use deployarr_core::evaluate::ConditionError;
use deployarr_core::program::{Pc, Program};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::Vars;
use deployarr_core::substitution::SubstituteError;
use deployarr_core::template::Template;
use uuid::Uuid;

/// A deployment's stable ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeploymentId(pub Uuid);

/// Everything a run needs to go on from where it is.
///
/// [`crate::advance`] moves it one instruction at a time. Two runs of the same
/// program with the same variables, executor, and probe end in equal states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunState {
    pub deployment: DeploymentId,
    /// The program, frozen when the deployment starts.
    pub program: Program,
    /// The next instruction to run. [`Program::end`] when the run is done.
    pub pc: Pc,
    pub vars: Vars,
    /// The step that the executor is running. The engine sets it before it
    /// hands a step to the executor and clears it when the executor returns.
    pub in_flight: Option<InFlight>,
    /// The result of the last step that ran, like MDT's
    /// `_SMSTSLastActionSucceeded`. A skipped step and a group whose condition
    /// fails to evaluate leave it unchanged.
    pub last: Option<StepResult>,
    /// An action's own progress across its reruns. The engine keeps it across
    /// a `Reboot { rerun: true }` and clears it when it records a step's final
    /// result.
    pub progress: Option<StepProgress>,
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
            last: None,
            progress: None,
        }
    }

    /// Whether the run has reached [`Program::end`].
    pub fn is_done(&self) -> bool {
        self.pc >= self.program.end()
    }
}

/// The step that the executor is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InFlight {
    pub node: NodeId,
}

/// An action's own progress across its reruns, such as the pass count of
/// `InstallUpdates`. The action chooses what the bytes hold.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StepProgress(pub Vec<u8>);

/// The result of a step that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepResult {
    pub node: NodeId,
    pub outcome: StepOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    /// The step succeeded. A `Reboot { rerun: false }` counts as success.
    Succeeded,
    Failed(StepFailure),
}

/// Why a step failed.
///
/// No variant holds substituted text, so an error message cannot leak a
/// secret.
#[derive(Debug, Clone, PartialEq, Eq)]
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
}

impl fmt::Display for StepFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Condition(error) => write!(f, "the step's condition failed to evaluate: {error}"),
            Self::Substitute { template, error } => {
                write!(f, "cannot substitute `{}`: {error}", template.as_str())
            }
            Self::Code(code) => write!(f, "the step failed with code {code}"),
        }
    }
}

impl std::error::Error for StepFailure {}

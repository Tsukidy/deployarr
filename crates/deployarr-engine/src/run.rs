use std::fmt;

use deployarr_core::action::BuiltinAction;
use deployarr_core::condition::Condition;
use deployarr_core::evaluate::{ConditionError, Probe, evaluate};
use deployarr_core::program::{Instr, OnError, Pc};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::{Sensitivity, SetSource, Vars};
use deployarr_core::template::Template;

use crate::executor::{ExecAction, ExecOutcome, Executor, StepVars};
use crate::state::{InFlight, RunState, StepFailure, StepOutcome, StepResult};

/// Why the run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The run reached [`Program::end`](deployarr_core::program::Program::end).
    Finished,
    /// The deployment failed, because no enclosing group has
    /// `continue_on_error`. The program counter stays at the instruction that
    /// failed, and the run is over.
    Failed(Failure),
    /// A step asked for a reboot. The state already points at the instruction
    /// to run after it: the next one with `rerun` false, the same one with
    /// `rerun` true. The caller reboots and calls [`run`] again.
    Reboot { rerun: bool },
}

/// The group or step that failed the deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub node: NodeId,
    pub cause: FailureCause,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureCause {
    /// The group's condition failed to evaluate.
    Group(ConditionError),
    /// The step failed.
    Step(StepFailure),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let node = self.node.0;
        match &self.cause {
            FailureCause::Group(error) => write!(
                f,
                "the condition of group {node} failed to evaluate: {error}"
            ),
            FailureCause::Step(failure) => write!(f, "step {node} failed: {failure}"),
        }
    }
}

impl std::error::Error for Failure {}

/// Runs instructions until the run finishes, fails, or must reboot.
pub fn run(state: &mut RunState, executor: &mut dyn Executor, probe: &dyn Probe) -> Stop {
    loop {
        if let Some(stop) = advance(state, executor, probe) {
            return stop;
        }
    }
}

/// Runs the instruction at `state.pc`.
///
/// Returns `None` when the run goes on with the instruction that `state.pc`
/// now names, and the reason when the run stops. At [`Program::end`] it
/// returns [`Stop::Finished`] and changes nothing.
///
/// [`Program::end`]: deployarr_core::program::Program::end
pub fn advance(
    state: &mut RunState,
    executor: &mut dyn Executor,
    probe: &dyn Probe,
) -> Option<Stop> {
    let RunState {
        program,
        pc,
        vars,
        in_flight,
        last,
        progress,
        ..
    } = state;
    let Some(instr) = program.instrs().get(pc.0) else {
        return Some(Stop::Finished);
    };
    let next = Pc(pc.0 + 1);
    match instr {
        Instr::Enter {
            node,
            condition,
            skip_to,
            on_error,
        } => match holds(condition.as_ref(), vars, probe) {
            Ok(true) => {
                *pc = next;
                None
            }
            Ok(false) => {
                *pc = *skip_to;
                None
            }
            // A group is not a step, so its error leaves `last` unchanged.
            Err(error) => follow(
                pc,
                *on_error,
                Failure {
                    node: *node,
                    cause: FailureCause::Group(error),
                },
            ),
        },
        Instr::Exec {
            node,
            condition,
            action,
            on_error,
            ..
        } => {
            let node = *node;
            let outcome = match holds(condition.as_ref(), vars, probe) {
                Ok(true) => step(node, action, vars, in_flight, executor, probe),
                Ok(false) => {
                    *pc = next;
                    return None;
                }
                Err(error) => Err(StepFailure::Condition(error)),
            };
            let reboot = match outcome {
                // The step runs again after the reboot, so it has no result yet.
                Ok(Some(ExecOutcome::Reboot { rerun: true })) => {
                    return Some(Stop::Reboot { rerun: true });
                }
                Ok(Some(ExecOutcome::Reboot { rerun: false })) => true,
                Ok(Some(ExecOutcome::Succeeded) | None) => false,
                Ok(Some(ExecOutcome::Failed { code })) => {
                    return fail_step(pc, last, progress, node, *on_error, StepFailure::Code(code));
                }
                Err(failure) => return fail_step(pc, last, progress, node, *on_error, failure),
            };
            *last = Some(StepResult {
                node,
                outcome: StepOutcome::Succeeded,
            });
            *progress = None;
            *pc = next;
            reboot.then_some(Stop::Reboot { rerun: false })
        }
    }
}

/// Whether a condition holds. No condition always holds.
fn holds(
    condition: Option<&Condition>,
    vars: &Vars,
    probe: &dyn Probe,
) -> Result<bool, ConditionError> {
    condition.map_or(Ok(true), |condition| evaluate(condition, vars, probe))
}

/// Runs a step whose condition holds. `None` means the engine ran it itself.
fn step(
    node: NodeId,
    action: &BuiltinAction,
    vars: &mut Vars,
    in_flight: &mut Option<InFlight>,
    executor: &mut dyn Executor,
    probe: &dyn Probe,
) -> Result<Option<ExecOutcome>, StepFailure> {
    let substitute = |template: &Template, vars: &Vars| {
        template
            .substitute(vars, |name| probe.env_var(name))
            .map_err(|error| StepFailure::Substitute {
                template: template.clone(),
                error,
            })
    };
    let exec = match action {
        BuiltinAction::SetVariable { name, value } => {
            let value = substitute(value, vars)?;
            vars.set(
                name.as_var_name().clone(),
                value,
                Sensitivity::Plain,
                SetSource::Step(node),
            )
            .expect("a `SettableVarName` never starts with `_`");
            return Ok(None);
        }
        BuiltinAction::RunCommand {
            command,
            working_dir,
            exit,
            limits,
            files,
        } => ExecAction::RunCommand {
            command: substitute(command, vars)?,
            working_dir: working_dir
                .as_ref()
                .map(|dir| substitute(dir, vars))
                .transpose()?,
            exit,
            limits,
            files,
        },
        BuiltinAction::RunPowerShell {
            script,
            args,
            exit,
            limits,
            files,
        } => ExecAction::RunPowerShell {
            script,
            args: args
                .iter()
                .map(|arg| substitute(arg, vars))
                .collect::<Result<_, _>>()?,
            exit,
            limits,
            files,
        },
        BuiltinAction::Restart { into } => ExecAction::Restart { into: *into },
        BuiltinAction::PartitionDisk { layout, disk } => ExecAction::PartitionDisk { layout, disk },
        BuiltinAction::ApplyOsImage { image } => ExecAction::ApplyOsImage { image },
        BuiltinAction::ApplyDrivers { selection } => ExecAction::ApplyDrivers { selection },
        BuiltinAction::ApplyUnattend { template } => ExecAction::ApplyUnattend { template },
        BuiltinAction::InstallApplications { apps } => ExecAction::InstallApplications { apps },
        BuiltinAction::InstallUpdates {
            source,
            missing,
            max_passes,
            exclude,
            timeouts,
        } => ExecAction::InstallUpdates {
            source,
            missing,
            max_passes: *max_passes,
            exclude,
            timeouts,
        },
        BuiltinAction::VerifyDrivers { policy } => ExecAction::VerifyDrivers { policy },
        BuiltinAction::EnableBitLocker {
            method,
            full_disk,
            wait_secs,
            tpm_failure,
        } => ExecAction::EnableBitLocker {
            method,
            full_disk: *full_disk,
            wait_secs: *wait_secs,
            tpm_failure,
        },
        BuiltinAction::SuspendBitLocker { restarts } => ExecAction::SuspendBitLocker { restarts },
        BuiltinAction::CheckReadiness { checks } => ExecAction::CheckReadiness { checks },
        BuiltinAction::ActivateWindows { online } => {
            ExecAction::ActivateWindows { online: *online }
        }
        BuiltinAction::ServerCall { send, limits } => ExecAction::ServerCall { send, limits },
        BuiltinAction::AddProvisioningPackage { package, limits } => {
            ExecAction::AddProvisioningPackage { package, limits }
        }
    };
    *in_flight = Some(InFlight { node });
    let outcome = executor.execute(node, exec, &mut StepVars::new(vars, node));
    *in_flight = None;
    Ok(Some(outcome))
}

/// Records a step's failure and follows its `on_error`.
fn fail_step(
    pc: &mut Pc,
    last: &mut Option<StepResult>,
    progress: &mut Option<crate::state::StepProgress>,
    node: NodeId,
    on_error: OnError,
    failure: StepFailure,
) -> Option<Stop> {
    *last = Some(StepResult {
        node,
        outcome: StepOutcome::Failed(failure.clone()),
    });
    *progress = None;
    follow(
        pc,
        on_error,
        Failure {
            node,
            cause: FailureCause::Step(failure),
        },
    )
}

/// Moves the program counter where `on_error` says, or fails the deployment.
fn follow(pc: &mut Pc, on_error: OnError, failure: Failure) -> Option<Stop> {
    match on_error {
        OnError::Continue => {
            *pc = Pc(pc.0 + 1);
            None
        }
        OnError::JumpTo(target) => {
            *pc = target;
            None
        }
        OnError::FailDeployment => Some(Stop::Failed(failure)),
    }
}

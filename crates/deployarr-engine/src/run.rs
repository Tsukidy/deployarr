use std::fmt;
use std::num::NonZeroU32;
use std::path::Path;

use deployarr_core::action::BuiltinAction;
use deployarr_core::condition::Condition;
use deployarr_core::evaluate::{ConditionError, Probe, evaluate};
use deployarr_core::program::{Author, Instr, OnError, Pc};
use deployarr_core::sequence::{NodeId, RunIn};
use deployarr_core::store::{Sensitivity, SetSource, Value, Vars};
use deployarr_core::template::Template;
use deployarr_core::variable::VarName;
use serde::{Deserialize, Serialize};

use crate::event::{Event, EventSink, Severity, StepEnd, emit};
use crate::executor::{ExecAction, ExecOutcome, Executor, StepVars};
use crate::folder::{FolderError, StepFolders};
use crate::save::{JournalEntry, SaveError, append, save};
use crate::server::{Server, ServerRequest};
use crate::state::{InFlight, RunState, Started, StepFailure, StepOutcome, StepResult};
use crate::storage::Storage;

/// Why the run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The run reached [`Program::end`](deployarr_core::program::Program::end).
    Finished,
    /// The deployment failed, because no enclosing group has
    /// `continue_on_error`. The program counter stays at the instruction that
    /// failed, and the run is over. The state file records the failure in
    /// [`RunState::failed`], so a run from it returns the same failure.
    Failed(Failure),
    /// A step asked for a reboot. The state already points at the instruction
    /// to run after it: the next one with `rerun` false, the same one with
    /// `rerun` true. The state file already holds that state. The caller
    /// reboots, loads the state, and calls [`run`] again.
    Reboot { rerun: bool },
    /// A save failed, so the run stops before the next step and before any
    /// reboot. The state file holds the state of the last save that
    /// succeeded.
    ///
    /// A save or a journal append can fail after a step's
    /// [`Event::StepStart`] and before its result. That step then has no
    /// [`Event::StepEnd`] in this run. The next run starts it again, or ends
    /// it as an interrupted step, as [`Event::StepStart`] says.
    SaveFailed(SaveError),
}

/// The group or step that failed the deployment.
///
/// It holds no secret value and no text from the server. The state file holds
/// it in [`RunState::failed`], written as an object with `node` and `cause`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub node: NodeId,
    pub cause: FailureCause,
}

/// It is written in serde's externally tagged form, such as
/// `{"step": {"code": 5}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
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

/// Runs instructions until the run finishes, fails, must reboot, or cannot
/// save.
///
/// To start a run, the caller passes the state that [`crate::load`] returns,
/// or a new [`RunState`] when there is no state file. After a reboot, the
/// caller loads the state again and calls `run`. A run from a state that
/// records a failure returns [`Stop::Failed`] with that failure at once, as
/// [`advance`] does.
///
/// The run sends each `ServerCall` step to `server`. It puts each step's files
/// and each provisioning package in a private folder of `folders`. It reports
/// each step's start and end, and each log line, to `sink`, redacted with the
/// redactor that the run's variables give.
pub fn run(
    state: &mut RunState,
    executor: &mut dyn Executor,
    server: &mut dyn Server,
    folders: &mut StepFolders<'_>,
    probe: &dyn Probe,
    storage: &mut dyn Storage,
    sink: &mut dyn EventSink,
) -> Stop {
    loop {
        if let Some(stop) = advance(state, executor, server, folders, probe, storage, sink) {
            return stop;
        }
    }
}

/// Runs the instruction at `state.pc`, and saves the state.
///
/// Returns `None` when the run goes on with the instruction that `state.pc`
/// now names, and the reason when the run stops. At [`Program::end`] it
/// returns [`Stop::Finished`] and changes nothing. When `state.failed` holds
/// a failure, it returns [`Stop::Failed`] with it and does nothing else: it
/// evaluates no condition, calls neither the executor nor the server,
/// reports no event, and saves nothing. It sends a `ServerCall`
/// to `server`, uses `folders`, and reports events to `sink` as [`run`] does.
///
/// Before a `RunCommand` or `RunPowerShell` step, it sets `_StepDir` to the
/// step's private folder, before it substitutes the step's templates. After
/// it saves `in_flight`, it writes the step's files or package into that
/// folder, and after the executor returns, it deletes the folder. A step
/// whose folder cannot be prepared or deleted fails.
///
/// Before a step that the executor runs, and before a `ServerCall` sends
/// anything, it sets `in_flight` and saves the state. A step that the
/// executor runs can save the state again through its [`StepVars`]. When
/// that save fails, the run stops with [`Stop::SaveFailed`] after the step
/// returns, and records no result for it. After the instruction, it saves
/// the state again, so a reboot always follows a save. When `in_flight` is already set, a crash or a power loss
/// interrupted that step. A `RunCommand` or `RunPowerShell` step then fails
/// unless its `rerun_if_interrupted` is set. Any other step runs again.
/// Either way, the engine first deletes the folder that the interrupted step
/// left behind.
///
/// It evaluates a step's condition only before the step's first run. A step
/// that has started, as [`RunState::started`] records, runs again after a
/// `Reboot { rerun: true }` or a crash without its condition being
/// evaluated.
///
/// After [`Stop::SaveFailed`], the state in memory can be ahead of the state
/// file. The caller stops, and the next start loads the state file.
///
/// [`Program::end`]: deployarr_core::program::Program::end
pub fn advance(
    state: &mut RunState,
    executor: &mut dyn Executor,
    server: &mut dyn Server,
    folders: &mut StepFolders<'_>,
    probe: &dyn Probe,
    storage: &mut dyn Storage,
    sink: &mut dyn EventSink,
) -> Option<Stop> {
    if let Some(failure) = &state.failed {
        return Some(Stop::Failed(failure.clone()));
    }
    let Some(instr) = state.program.instrs().get(state.pc.0) else {
        return Some(Stop::Finished);
    };
    let next = Pc(state.pc.0 + 1);
    // The result of a step that this instruction records, for the journal.
    let mut recorded = None;
    let stop = match instr {
        Instr::Enter {
            node,
            condition,
            skip_to,
            on_error,
        } => match holds(condition.as_ref(), &state.vars, GROUP_AUTHOR, probe) {
            Ok(true) => {
                state.pc = next;
                None
            }
            Ok(false) => {
                log_skipped(sink, &state.vars, *node, "Group");
                state.pc = *skip_to;
                None
            }
            // A group is not a step, so its error leaves `last` unchanged.
            Err(error) => {
                let failure = Failure {
                    node: *node,
                    cause: FailureCause::Group(error),
                };
                emit(
                    sink,
                    &state.vars,
                    Event::Log {
                        node: *node,
                        severity: Severity::Error,
                        text: failure.to_string(),
                    },
                );
                follow(&mut state.pc, *on_error, failure)
            }
        },
        Instr::Exec {
            node,
            condition,
            run_in,
            action,
            on_error,
            author,
        } => {
            let node = *node;
            let run_in = *run_in;
            let on_error = *on_error;
            let author = *author;
            // The step's handle borrows the whole run state, so the action
            // cannot borrow the program in it.
            let action = &action.clone();
            let interrupted = state.in_flight.take().is_some();
            // A step that has started runs again after a reboot or a crash
            // without its condition being evaluated, so it reaches its final
            // result. An interrupted step has started too.
            let rerun = interrupted || state.started.is_some();
            let leftover = if interrupted {
                folders.remove(node)
            } else {
                Ok(())
            };
            let outcome = if let Err(error) = leftover {
                Err(error.log(sink, &state.vars, node))
            } else if interrupted && !reruns(action) {
                Err(StepFailure::Interrupted)
            } else {
                let runs = if rerun {
                    Ok(true)
                } else {
                    holds(condition.as_ref(), &state.vars, author, probe)
                };
                match runs {
                    Ok(true) => match start(
                        (node, author),
                        action,
                        folders,
                        &mut state.vars,
                        probe,
                        sink,
                    ) {
                        Ok(Prepared::SetVariable { name, value }) => {
                            if let Err(error) = append(storage, &JournalEntry::StepStarted { node })
                            {
                                return Some(Stop::SaveFailed(error));
                            }
                            state
                                .vars
                                .set(name, value, Sensitivity::Plain, SetSource::Step(node))
                                .expect("a `SettableVarName` never starts with `_`");
                            Ok(ExecOutcome::Succeeded)
                        }
                        Ok(Prepared::Exec(exec)) => {
                            state.in_flight = Some(InFlight { node });
                            state.started = Some(Started { node });
                            if let Err(error) = begin(state, storage, node) {
                                return Some(Stop::SaveFailed(error));
                            }
                            let step = (node, author, run_in, action);
                            let outcome = match execute(
                                step, exec, executor, folders, state, storage, sink,
                            ) {
                                Ok(outcome) => outcome,
                                // The step saved through its handle, and the
                                // save failed, so it has no result.
                                Err(error) => return Some(Stop::SaveFailed(error)),
                            };
                            state.in_flight = None;
                            outcome
                        }
                        Ok(Prepared::ServerCall {
                            values,
                            max_runtime_secs,
                        }) => {
                            state.in_flight = Some(InFlight { node });
                            state.started = Some(Started { node });
                            if let Err(error) = begin(state, storage, node) {
                                return Some(Stop::SaveFailed(error));
                            }
                            let answer = server.call(&ServerRequest {
                                deployment: state.deployment,
                                node,
                                values,
                                max_runtime_secs,
                            });
                            state.in_flight = None;
                            answer.map_err(StepFailure::Server).map(|assigned| {
                                for (name, value, sensitivity) in assigned {
                                    state
                                        .vars
                                        .set(name.into(), value, sensitivity, SetSource::Step(node))
                                        .expect("a `SettableVarName` never starts with `_`");
                                }
                                ExecOutcome::Succeeded
                            })
                        }
                        Err(failure) => Err(failure),
                    },
                    Ok(false) => {
                        log_skipped(sink, &state.vars, node, "Step");
                        // Only a step that has not started gets here. It has
                        // no result to record, and stale progress must not
                        // reach the next step.
                        state.progress = None;
                        state.pc = next;
                        return finish(state, storage, None, None);
                    }
                    Err(error) => Err(StepFailure::Condition(error)),
                }
            };
            let end = match &outcome {
                Ok(ExecOutcome::Succeeded) => StepEnd::Succeeded,
                Ok(ExecOutcome::Reboot { rerun }) => StepEnd::Reboot { rerun: *rerun },
                Ok(ExecOutcome::Failed { code }) => StepEnd::Failed {
                    reason: StepFailure::Code(*code).to_string(),
                },
                Err(failure) => StepEnd::Failed {
                    reason: failure.to_string(),
                },
            };
            emit(sink, &state.vars, Event::StepEnd { node, end });
            let reboot = matches!(outcome, Ok(ExecOutcome::Reboot { rerun: false }));
            let failure = match outcome {
                // The step runs again after the reboot, so it has no result
                // yet, and it keeps its progress.
                Ok(ExecOutcome::Reboot { rerun: true }) => {
                    return finish(state, storage, None, Some(Stop::Reboot { rerun: true }));
                }
                Ok(ExecOutcome::Succeeded | ExecOutcome::Reboot { rerun: false }) => None,
                Ok(ExecOutcome::Failed { code }) => Some(StepFailure::Code(code)),
                Err(failure) => Some(failure),
            };
            let result = StepResult {
                node,
                outcome: failure
                    .clone()
                    .map_or(StepOutcome::Succeeded, StepOutcome::Failed),
            };
            state.last = Some(result.clone());
            state.progress = None;
            state.started = None;
            recorded = Some(result);
            match failure {
                None => {
                    state.pc = next;
                    reboot.then_some(Stop::Reboot { rerun: false })
                }
                Some(failure) => follow(
                    &mut state.pc,
                    on_error,
                    Failure {
                        node,
                        cause: FailureCause::Step(failure),
                    },
                ),
            }
        }
    };
    // The deployment is over, so the same save that leaves `pc` at the group
    // or step that failed records the failure.
    if let Some(Stop::Failed(failure)) = &stop {
        state.failed = Some(failure.clone());
    }
    finish(state, storage, recorded, stop)
}

/// Saves the state before a step that reaches outside the engine, with
/// `in_flight` set, and journals the step's start.
fn begin(state: &RunState, storage: &mut dyn Storage, node: NodeId) -> Result<(), SaveError> {
    save(storage, state).and_then(|()| append(storage, &JournalEntry::StepStarted { node }))
}

/// Saves the state after an instruction, and journals the step result it
/// recorded. A save that fails replaces the reason the run stops, so the run
/// stops before the next step and before a reboot.
fn finish(
    state: &RunState,
    storage: &mut dyn Storage,
    recorded: Option<StepResult>,
    stop: Option<Stop>,
) -> Option<Stop> {
    let saved = save(storage, state).and_then(|()| match recorded {
        Some(result) => append(storage, &JournalEntry::StepResult(result)),
        None => Ok(()),
    });
    match saved {
        Ok(()) => stop,
        Err(error) => Some(Stop::SaveFailed(error)),
    }
}

/// Whether a step that a crash interrupted runs again. A `RunCommand` or
/// `RunPowerShell` step runs again only with `rerun_if_interrupted`, because
/// a command is not assumed to be safe to repeat. A typed action converges
/// when it runs again.
fn reruns(action: &BuiltinAction) -> bool {
    match action {
        BuiltinAction::RunCommand { limits, .. } | BuiltinAction::RunPowerShell { limits, .. } => {
            limits.rerun_if_interrupted
        }
        _ => true,
    }
}

/// The author of every group's condition. The admin wrote it, also for the
/// group that holds an add-on's expansion, which is the add-on step or join
/// slot itself.
const GROUP_AUTHOR: Author = Author::Admin;

/// Whether a condition of a group or a step that `author` wrote holds. No
/// condition always holds.
fn holds(
    condition: Option<&Condition>,
    vars: &Vars,
    author: Author,
    probe: &dyn Probe,
) -> Result<bool, ConditionError> {
    condition.map_or(Ok(true), |condition| {
        evaluate(condition, vars, author, probe)
    })
}

/// Logs that a group or a step is skipped.
fn log_skipped(sink: &mut dyn EventSink, vars: &Vars, node: NodeId, what: &str) {
    emit(
        sink,
        vars,
        Event::Log {
            node,
            severity: Severity::Info,
            text: format!("{what} skipped, because its condition is false"),
        },
    );
}

/// Reports the start of a step whose condition holds, with its templates
/// before substitution, sets `_StepDir` for a command, and then [`prepare`]s
/// the step.
fn start<'a>(
    (node, author): (NodeId, Author),
    action: &'a BuiltinAction,
    folders: &StepFolders<'_>,
    vars: &mut Vars,
    probe: &dyn Probe,
    sink: &mut dyn EventSink,
) -> Result<Prepared<'a>, StepFailure> {
    emit(
        sink,
        vars,
        Event::StepStart {
            node,
            kind: action.kind(),
            templates: templates(action)
                .map(|template| template.as_str().to_owned())
                .collect(),
        },
    );
    let dir = folders.dir(node);
    if matches!(
        action,
        BuiltinAction::RunCommand { .. } | BuiltinAction::RunPowerShell { .. }
    ) {
        let Some(text) = dir.to_str() else {
            let line = "the path of the step's folder is not valid Unicode".to_owned();
            return Err(FolderError::new(line).log(sink, vars, node));
        };
        vars.set_by_agent(step_dir_name(), text, Sensitivity::Plain);
    }
    prepare(action, vars, author, probe, &dir)
}

/// `_StepDir`, which names the folder of the step that runs.
fn step_dir_name() -> VarName {
    "_StepDir"
        .parse()
        .expect("`_StepDir` is a valid variable name")
}

/// Writes a step's files or package into its folder, hands the step to the
/// executor, and deletes the folder, success or failure.
///
/// # Errors
///
/// The first save that the step made through its handle and that failed.
/// The step then has no result.
fn execute(
    (node, author, run_in, action): (NodeId, Author, RunIn, &BuiltinAction),
    exec: ExecAction<'_>,
    executor: &mut dyn Executor,
    folders: &mut StepFolders<'_>,
    state: &mut RunState,
    storage: &mut dyn Storage,
    sink: &mut dyn EventSink,
) -> Result<Result<ExecOutcome, StepFailure>, SaveError> {
    let mut save_failed = None;
    let outcome = match folders.fill(state.deployment, node, action) {
        Ok(()) => {
            let mut vars = StepVars::new(state, storage, (node, author, run_in), sink);
            let outcome = executor.execute(node, exec, &mut vars);
            save_failed = vars.save_failed();
            match (outcome, vars.fail_reason()) {
                (ExecOutcome::Failed { code }, Some(reason)) => {
                    Err(StepFailure::Reason { code, reason })
                }
                (outcome, _) => Ok(outcome),
            }
        }
        Err(error) => Err(error.log(sink, &state.vars, node)),
    };
    let outcome = match folders.remove(node) {
        Ok(()) => outcome,
        Err(error) => Err(error.log(sink, &state.vars, node)),
    };
    save_failed.map_or(Ok(outcome), Err)
}

/// A step's templates, in the order the action declares them and the
/// executor receives them substituted.
fn templates(action: &BuiltinAction) -> Box<dyn Iterator<Item = &Template> + '_> {
    match action {
        BuiltinAction::SetVariable { value, .. } => Box::new(std::iter::once(value)),
        BuiltinAction::RunCommand {
            command,
            working_dir,
            ..
        } => Box::new(std::iter::once(command).chain(working_dir)),
        BuiltinAction::RunPowerShell { args, .. } => Box::new(args.iter()),
        _ => Box::new(std::iter::empty()),
    }
}

/// A step whose condition holds, with its templates substituted.
enum Prepared<'a> {
    /// The engine runs it itself.
    SetVariable { name: VarName, value: String },
    /// The executor runs it.
    Exec(ExecAction<'a>),
    /// The engine sends it to the server.
    ServerCall {
        values: Vec<(VarName, Option<Value>)>,
        max_runtime_secs: Option<NonZeroU32>,
    },
}

/// Substitutes a step's templates, or reads the values that a `ServerCall`
/// sends. A `ServerCall` that names a variable marked secret fails here, so
/// nothing reaches the server. A template of a step that an add-on wrote
/// that names a secret that the host holds fails here too, so nothing
/// reaches the executor, and a `SetVariable` sets nothing.
fn prepare<'a>(
    action: &'a BuiltinAction,
    vars: &Vars,
    author: Author,
    probe: &dyn Probe,
    dir: &Path,
) -> Result<Prepared<'a>, StepFailure> {
    let substitute = |template: &Template| {
        template
            .substitute(vars, author, |name| probe.env_var(name))
            .map_err(|error| StepFailure::Substitute {
                template: template.clone(),
                error,
            })
    };
    let exec = match action {
        BuiltinAction::SetVariable { name, value } => {
            return Ok(Prepared::SetVariable {
                name: name.as_var_name().clone(),
                value: substitute(value)?,
            });
        }
        BuiltinAction::RunCommand {
            command,
            working_dir,
            exit,
            limits,
            files,
        } => ExecAction::RunCommand {
            command: substitute(command)?,
            working_dir: working_dir.as_ref().map(substitute).transpose()?,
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
            args: args.iter().map(substitute).collect::<Result<_, _>>()?,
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
        BuiltinAction::ServerCall { send, limits } => {
            let values = send
                .iter()
                .map(|name| match vars.get(name) {
                    Some(var) if var.is_secret() => {
                        Err(StepFailure::SecretSend { name: name.clone() })
                    }
                    var => Ok((name.clone(), var.map(|var| var.value().clone()))),
                })
                .collect::<Result<_, _>>()?;
            return Ok(Prepared::ServerCall {
                values,
                max_runtime_secs: limits.max_runtime_secs,
            });
        }
        BuiltinAction::AddProvisioningPackage { limits, .. } => {
            ExecAction::AddProvisioningPackage {
                package: dir.join(StepFolders::PACKAGE),
                limits,
            }
        }
    };
    Ok(Prepared::Exec(exec))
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

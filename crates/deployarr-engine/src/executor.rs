use std::num::{NonZeroU8, NonZeroU32};
use std::path::PathBuf;

use deployarr_core::action::{
    ActionKind, AppSelection, ContentRef, DiskLayoutId, DiskSelector, DriverSelection,
    EncryptionMethod, ExitCodes, MissingDriverPolicy, MissingUpdatePolicy, OsImageRef,
    ReadinessChecks, RestartTarget, StepFiles, StepLimits, SuspendRestarts, TpmFailure,
    UnattendTemplateId, UpdateExclusion, UpdateSource, UpdateTimeouts,
};
use deployarr_core::program::Author;
use deployarr_core::sequence::{NodeId, RunIn};
use deployarr_core::store::{HostSecretError, ReadOnlyError, Sensitivity, SetSource, Value, Var};
use deployarr_core::variable::VarName;

use crate::event::{Event, EventSink, Severity, emit};
use crate::save::{SaveError, save};
use crate::state::{RunState, StepProgress};
use crate::storage::Storage;

/// Runs the steps that the engine does not run itself.
///
/// The engine runs `SetVariable` and `ServerCall` steps and hands every
/// other step to the executor, after its condition holds and its templates are substituted.
/// The agent implements it on Windows. Tests use
/// [`crate::fake::FakeExecutor`].
pub trait Executor {
    /// Runs the step `node`.
    ///
    /// `vars` reads and sets the run's variables, writes the step's log
    /// lines, and reads, sets, and saves the step's own progress. A variable
    /// records the step as its source when [`StepVars::set`] sets it, and the
    /// agent when [`StepVars::set_by_agent`] does.
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome;
}

/// How a step that the executor ran ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecOutcome {
    Succeeded,
    /// The step failed with this code, such as a process's exit code.
    Failed {
        code: i32,
    },
    /// The PC must reboot. With `rerun` false the step succeeded and the run
    /// goes on with the next instruction. With `rerun` true the same step
    /// runs again after the reboot. These map to MDT's
    /// `SMSTSRebootRequested` and `SMSTSRetryRequested`.
    Reboot {
        rerun: bool,
    },
}

/// A step's action as the executor receives it: every `Template` already
/// substituted, from the run's variables first and then from the process
/// environment.
///
/// It mirrors [`deployarr_core::action::BuiltinAction`] without
/// `SetVariable` and `ServerCall`, which the engine runs itself. The substituted text can hold
/// a secret, so the executor must not write it to a log line or an error.
///
/// Before a `RunCommand` or `RunPowerShell` step, the engine sets `_StepDir`
/// to the step's private folder. When the step lists files, the engine has
/// written them there. See [`crate::StepFolders`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecAction<'a> {
    RunCommand {
        command: String,
        working_dir: Option<String>,
        exit: &'a ExitCodes,
        limits: &'a StepLimits,
        files: &'a StepFiles,
    },
    RunPowerShell {
        script: &'a ContentRef,
        args: Vec<String>,
        exit: &'a ExitCodes,
        limits: &'a StepLimits,
        files: &'a StepFiles,
    },
    Restart {
        into: RestartTarget,
    },
    PartitionDisk {
        layout: &'a DiskLayoutId,
        disk: &'a DiskSelector,
    },
    ApplyOsImage {
        image: &'a OsImageRef,
    },
    ApplyDrivers {
        selection: &'a DriverSelection,
    },
    ApplyUnattend {
        template: &'a UnattendTemplateId,
    },
    InstallApplications {
        apps: &'a AppSelection,
    },
    InstallUpdates {
        source: &'a UpdateSource,
        missing: &'a MissingUpdatePolicy,
        max_passes: NonZeroU8,
        exclude: &'a [UpdateExclusion],
        timeouts: &'a UpdateTimeouts,
    },
    VerifyDrivers {
        policy: &'a MissingDriverPolicy,
    },
    EnableBitLocker {
        method: &'a EncryptionMethod,
        full_disk: bool,
        wait_secs: Option<NonZeroU32>,
        tpm_failure: &'a TpmFailure,
    },
    SuspendBitLocker {
        restarts: &'a SuspendRestarts,
    },
    CheckReadiness {
        checks: &'a ReadinessChecks,
    },
    ActivateWindows {
        online: bool,
    },
    /// The engine has written the package to `package`, a file in the
    /// step's private folder, and deletes the folder after the step.
    AddProvisioningPackage {
        package: PathBuf,
        limits: &'a StepLimits,
    },
}

impl ExecAction<'_> {
    /// The action's kind. It is never [`ActionKind::SetVariable`] or
    /// [`ActionKind::ServerCall`].
    pub fn kind(&self) -> ActionKind {
        match self {
            Self::RunCommand { .. } => ActionKind::RunCommand,
            Self::RunPowerShell { .. } => ActionKind::RunPowerShell,
            Self::Restart { .. } => ActionKind::Restart,
            Self::PartitionDisk { .. } => ActionKind::PartitionDisk,
            Self::ApplyOsImage { .. } => ActionKind::ApplyOsImage,
            Self::ApplyDrivers { .. } => ActionKind::ApplyDrivers,
            Self::ApplyUnattend { .. } => ActionKind::ApplyUnattend,
            Self::InstallApplications { .. } => ActionKind::InstallApplications,
            Self::InstallUpdates { .. } => ActionKind::InstallUpdates,
            Self::VerifyDrivers { .. } => ActionKind::VerifyDrivers,
            Self::EnableBitLocker { .. } => ActionKind::EnableBitLocker,
            Self::SuspendBitLocker { .. } => ActionKind::SuspendBitLocker,
            Self::CheckReadiness { .. } => ActionKind::CheckReadiness,
            Self::ActivateWindows { .. } => ActionKind::ActivateWindows,
            Self::AddProvisioningPackage { .. } => ActionKind::AddProvisioningPackage,
        }
    }
}

/// The step's handle on the run: the run's variables, as one step reads and
/// sets them, the run's log, as the step writes to it, and the step's own
/// progress, which the step reads, sets, and saves.
pub struct StepVars<'a> {
    state: &'a mut RunState,
    storage: &'a mut dyn Storage,
    node: NodeId,
    author: Author,
    run_in: RunIn,
    sink: &'a mut dyn EventSink,
    save_failed: Option<SaveError>,
    fail_reason: Option<String>,
}

impl<'a> StepVars<'a> {
    /// A handle for step `node`, which `author` wrote and which has
    /// `run_in`, and whose `in_flight` the engine has set and saved in
    /// `state`.
    pub(crate) fn new(
        state: &'a mut RunState,
        storage: &'a mut dyn Storage,
        (node, author, run_in): (NodeId, Author, RunIn),
        sink: &'a mut dyn EventSink,
    ) -> Self {
        Self {
            state,
            storage,
            node,
            author,
            run_in,
            sink,
            save_failed: None,
            fail_reason: None,
        }
    }

    /// The first save through [`StepVars::save`] that failed, if any. The
    /// run then stops with [`crate::Stop::SaveFailed`] after the step returns.
    pub(crate) fn save_failed(&self) -> Option<SaveError> {
        self.save_failed
    }

    /// The step's `run_in`. The engine does not know which environment it runs
    /// in, so the executor refuses a step that belongs in the other one.
    pub fn run_in(&self) -> RunIn {
        self.run_in
    }

    /// The variable `name`, whatever it holds, for the executor's own code.
    /// A request from the step's process, such as `deployarr-agent var get`,
    /// reads through [`StepVars::read`] instead.
    pub fn get(&self, name: &VarName) -> Option<&Var> {
        self.state.vars.get(name)
    }

    /// The variable `name`, as the step's process reads it with
    /// `deployarr-agent var get`.
    ///
    /// # Errors
    ///
    /// A [`HostSecretError`] when an add-on wrote the step and the variable
    /// is a secret that the host holds. The step's log then gets a warning
    /// that names the variable and holds no part of its value. A step that
    /// the admin wrote reads every variable.
    pub fn read(&mut self, name: &VarName) -> Result<Option<&Var>, HostSecretError> {
        let refused = self.state.vars.read(name, self.author).err();
        if let Some(error) = refused {
            self.log(Severity::Warning, format!("`var get` refused: {error}"));
            return Err(error);
        }
        Ok(self.state.vars.get(name))
    }

    /// Sets a variable, with this step as its source. A secret variable stays
    /// secret, whatever `sensitivity` says.
    ///
    /// # Errors
    ///
    /// A name that starts with `_` belongs to the agent. The store refuses it
    /// and keeps the old value.
    pub fn set(
        &mut self,
        name: VarName,
        value: impl Into<Value>,
        sensitivity: Sensitivity,
    ) -> Result<(), ReadOnlyError> {
        self.state
            .vars
            .set(name, value, sensitivity, SetSource::Step(self.node))
    }

    /// Sets a plain variable for the agent itself, such as the result of a
    /// check. This is the only way for the executor to set a name that starts
    /// with `_`, which no step can change. The value's source is
    /// [`Source::Agent`](deployarr_core::store::Source::Agent). A request
    /// from the step's process goes through [`StepVars::set`] instead.
    pub fn set_by_agent(&mut self, name: VarName, value: impl Into<Value>) {
        self.state
            .vars
            .set_by_agent(name, value, Sensitivity::Plain);
    }

    /// Writes a line to the run's log, as an [`Event::Log`] for this step,
    /// such as a line of a process's output.
    ///
    /// The line is redacted with the secrets that the run's variables hold
    /// and have held so far. A secret that the step sets after it logs a line
    /// is not masked in that line.
    pub fn log(&mut self, severity: Severity, text: impl Into<String>) {
        emit(
            self.sink,
            &self.state.vars,
            Event::Log {
                node: self.node,
                severity,
                text: text.into(),
            },
        );
    }

    /// The outcome of a step that fails with `code`, and with a reason that
    /// the step's result, its end event, and the deployment's failure hold,
    /// such as what a program printed. The reason is redacted now, as
    /// [`StepVars::log`] redacts a line.
    #[must_use]
    pub fn fail(&mut self, code: i32, reason: impl AsRef<str>) -> ExecOutcome {
        let redactor = self.state.vars.redactor();
        self.fail_reason = Some(redactor.redact(reason.as_ref()).into_owned());
        ExecOutcome::Failed { code }
    }

    /// The reason that [`StepVars::fail`] gave.
    pub(crate) fn fail_reason(self) -> Option<String> {
        self.fail_reason
    }

    /// The step's own progress, as an earlier run of the step or this run
    /// left it. `None` when the step has set none since its last final
    /// result. The engine does not interpret it.
    pub fn progress(&self) -> Option<&StepProgress> {
        self.state.progress.as_ref()
    }

    /// Replaces the step's own progress. The next save writes it: a call of
    /// [`StepVars::save`], or the engine's save after the step returns.
    pub fn set_progress(&mut self, progress: Option<StepProgress>) {
        self.state.progress = progress;
    }

    /// Saves the whole run state now, with the progress and the variables as
    /// the step has set them, and with `in_flight` naming this step. It
    /// writes the temporary file, flushes it, and renames it over the state
    /// file, as every save does. A crash after it returns `Ok` resumes the
    /// step with this state.
    ///
    /// # Errors
    ///
    /// The write that failed. The step should stop before the change that the
    /// save guards. After the step returns, whatever it returns, the run
    /// stops with [`crate::Stop::SaveFailed`] and this error, before it
    /// records a result for the step, before the next step, and before any
    /// reboot. The state file holds the state of the last save that
    /// succeeded.
    pub fn save(&mut self) -> Result<(), SaveError> {
        save(self.storage, self.state).inspect_err(|error| {
            self.save_failed.get_or_insert(*error);
        })
    }
}

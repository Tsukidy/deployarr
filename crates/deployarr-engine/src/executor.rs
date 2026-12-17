use std::num::{NonZeroU8, NonZeroU32};
use std::path::PathBuf;

use deployarr_core::action::{
    ActionKind, AppSelection, ContentRef, DiskLayoutId, DiskSelector, DriverSelection,
    EncryptionMethod, ExitCodes, MissingDriverPolicy, MissingUpdatePolicy, OsImageRef,
    ReadinessChecks, RestartTarget, StepFiles, StepLimits, SuspendRestarts, TpmFailure,
    UnattendTemplateId, UpdateExclusion, UpdateSource, UpdateTimeouts,
};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::{ReadOnlyError, Sensitivity, SetSource, Value, Var, Vars};
use deployarr_core::variable::VarName;

use crate::event::{Event, EventSink, Severity, emit};

/// Runs the steps that the engine does not run itself.
///
/// The engine runs `SetVariable` and `ServerCall` steps and hands every
/// other step to the executor, after its condition holds and its templates are substituted.
/// The agent implements it on Windows. Tests use
/// [`crate::fake::FakeExecutor`].
pub trait Executor {
    /// Runs the step `node`.
    ///
    /// `vars` reads and sets the run's variables, and writes the step's log
    /// lines. A variable that the executor sets records the step as its
    /// source.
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

/// The run's variables, as one step reads and sets them, and the run's log,
/// as the step writes to it.
pub struct StepVars<'a> {
    vars: &'a mut Vars,
    node: NodeId,
    sink: &'a mut dyn EventSink,
}

impl<'a> StepVars<'a> {
    pub(crate) fn new(vars: &'a mut Vars, node: NodeId, sink: &'a mut dyn EventSink) -> Self {
        Self { vars, node, sink }
    }

    pub fn get(&self, name: &VarName) -> Option<&Var> {
        self.vars.get(name)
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
        self.vars
            .set(name, value, sensitivity, SetSource::Step(self.node))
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
            self.vars,
            Event::Log {
                node: self.node,
                severity,
                text: text.into(),
            },
        );
    }
}

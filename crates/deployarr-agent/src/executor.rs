//! [`WindowsExecutor`], which runs the engine's steps on the running Windows,
//! and [`WinPeExecutor`], which runs them in WinPE.
//!
//! Both run `RunCommand` and `RunPowerShell` steps with the process runner,
//! through [`Commands`]. On the running Windows, a `Restart` into the
//! installed OS asks the agent to restart Windows, and an `ActivateWindows`
//! step runs `slmgr.vbs`. In WinPE, a `CheckReadiness` step compares the facts
//! of the PC with its checks. Each `RunCommand` and `RunPowerShell` step gets
//! a variable channel, which [`var::serve`] opens before the step's process
//! starts and closes when it exits, so the step's processes can run
//! `deployarr-agent var get` and `var set`. Every other
//! step fails with `ERROR_NOT_SUPPORTED` as an HRESULT, and so does a
//! `Restart` into WinPE. A step whose `run_in` does not allow the executor's
//! environment fails with the same code and does not run. Each failure
//! writes a log line that says why.
//!
//! A `RunCommand` or `RunPowerShell` step that lists step files runs like any
//! other. The engine has already written the files to the step's folder,
//! which the step's templates read as `%_StepDir%`, and it deletes the folder
//! after the step. The executor does not touch the files.
//!
//! No log line holds a substituted command line or argument, because that
//! text can hold a secret.

use std::io;
use std::iter;
use std::path::PathBuf;

use deployarr_core::action::{ExitCodes, ReadinessChecks, RestartTarget, SecretRef};
use deployarr_core::sequence::{NodeId, RunIn};
use deployarr_engine::{
    Assignment, ContentSource, DeploymentId, ExecAction, ExecOutcome, Executor, Secrets, Server,
    ServerError, ServerRequest, Severity, StepVars,
};
use windows::Win32::Foundation::{E_FAIL, ERROR_FILE_NOT_FOUND, ERROR_NOT_SUPPORTED};
use windows::core::WIN32_ERROR;

use crate::gather::{self, Gathered};
use crate::process::{self, AgentDir, Exit, RunError};
use crate::readiness::{self, CheckResult};
use crate::var::{self, Address, ChannelError};

use self::activation::Slmgr;

mod activation;
#[cfg(test)]
mod tests;

/// The code that a step the agent cannot run yet, or a step that belongs in
/// the other environment, fails with: `ERROR_NOT_SUPPORTED` as an HRESULT,
/// `0x80070032`.
pub const NOT_SUPPORTED: i32 = ERROR_NOT_SUPPORTED.to_hresult().0;

/// The log line of a `Restart` into WinPE, which fails its step. M3 adds
/// those restarts.
pub const WIN_PE_RESTART: &str = "WinPE restarts are not supported yet";

/// The [`Executor`] that runs steps on the running Windows.
#[derive(Debug)]
pub struct WindowsExecutor<C> {
    commands: Commands<C>,
    /// What `ActivateWindows` runs, or the error that kept the agent from
    /// finding it. Tests put a stand-in here.
    slmgr: Result<Slmgr, RunError>,
}

impl<C: ContentSource> WindowsExecutor<C> {
    /// An executor that reads a `RunPowerShell` step's script from `content`,
    /// and writes it to a file in `scripts` before the step runs. The
    /// executor creates `scripts` when it needs it. It gives the process
    /// runner the folder of the running exe as the agent's folder.
    pub fn new(content: C, scripts: impl Into<PathBuf>) -> Self {
        Self {
            commands: Commands::new(content, scripts),
            slmgr: Slmgr::system(),
        }
    }
}

/// Gathers the PC's facts, as [`gather::gather`] does.
type Gather = fn(&mut dyn FnMut(&str)) -> Gathered;

/// The [`Executor`] that runs steps in WinPE.
#[derive(Debug)]
pub struct WinPeExecutor<C> {
    commands: Commands<C>,
    /// What reads the facts for a `CheckReadiness` step. Tests put a
    /// stand-in here.
    gather: Gather,
}

impl<C: ContentSource> WinPeExecutor<C> {
    /// An executor that uses `content` and `scripts` as
    /// [`WindowsExecutor::new`] says.
    pub fn new(content: C, scripts: impl Into<PathBuf>) -> Self {
        Self {
            commands: Commands::new(content, scripts),
            gather: gather::gather,
        }
    }
}

/// The environment that an executor runs steps in.
#[derive(Debug, Clone, Copy)]
enum Environment {
    WinPe,
    FullOs,
}

/// Fails a step whose `run_in` does not allow `environment`, with a log line
/// that names both. Returns `None` for a step that may run.
fn wrong_environment(environment: Environment, vars: &mut StepVars<'_>) -> Option<ExecOutcome> {
    let run_in = match (vars.run_in(), environment) {
        (RunIn::WinPe, Environment::FullOs) => "win_pe",
        (RunIn::FullOs, Environment::WinPe) => "full_os",
        (RunIn::Either, _)
        | (RunIn::WinPe, Environment::WinPe)
        | (RunIn::FullOs, Environment::FullOs) => return None,
    };
    let environment = match environment {
        Environment::WinPe => "WinPE",
        Environment::FullOs => "the full OS",
    };
    vars.log(
        Severity::Error,
        format!("the step has `run_in` `{run_in}`, and the agent runs in {environment}"),
    );
    Some(ExecOutcome::Failed {
        code: NOT_SUPPORTED,
    })
}

/// Runs the `RunCommand` and `RunPowerShell` steps of both executors.
#[derive(Debug)]
struct Commands<C> {
    content: C,
    scripts: PathBuf,
    /// The running agent's folder, which the `PATH` of a step with a
    /// variable channel starts with.
    agent: AgentDir,
}

impl<C: ContentSource> Commands<C> {
    fn new(content: C, scripts: impl Into<PathBuf>) -> Self {
        Self {
            content,
            scripts: scripts.into(),
            agent: AgentDir::current(),
        }
    }

    /// Runs a `RunCommand` or `RunPowerShell` step, and fails any other step
    /// with [`NOT_SUPPORTED`].
    fn execute(
        &self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        match action {
            ExecAction::RunCommand {
                command,
                working_dir,
                exit,
                limits,
                files: _,
            } => {
                let agent = &self.agent;
                let ran = with_channel(vars, |channel| {
                    process::run_command(
                        &command,
                        working_dir.as_deref(),
                        limits,
                        Some(channel),
                        agent,
                    )
                });
                outcome(ran, exit, vars)
            }
            ExecAction::RunPowerShell {
                script,
                args,
                exit,
                limits,
                files: _,
            } => {
                let step = PowerShellStep {
                    script,
                    args: &args,
                    exit,
                    limits,
                };
                self.run_powershell(node, &step, vars)
            }
            other => {
                vars.log(
                    Severity::Error,
                    format!("the agent cannot run {:?} steps yet", other.kind()),
                );
                ExecOutcome::Failed {
                    code: NOT_SUPPORTED,
                }
            }
        }
    }

    /// Runs a `RunPowerShell` step: reads its script from the content source,
    /// writes it to `<scripts>\<node>.ps1`, runs it, and deletes the file.
    /// The file sits beside the engine's step folder `<scripts>\<node>`, not
    /// in it, so no step file can replace the script.
    fn run_powershell(
        &self,
        node: NodeId,
        action: &PowerShellStep<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let script = action.script;
        let bytes = match self.content.read(script) {
            Ok(bytes) => bytes,
            Err(error) => {
                vars.log(
                    Severity::Error,
                    format!("cannot read the script `{script}` from the content folder: {error}"),
                );
                return ExecOutcome::Failed {
                    code: io_code(&error),
                };
            }
        };
        let path = self.scripts.join(format!("{}.ps1", node.0));
        if let Err(error) =
            std::fs::create_dir_all(&self.scripts).and_then(|()| std::fs::write(&path, bytes))
        {
            vars.log(
                Severity::Error,
                format!("cannot write the script `{script}` to a file: {error}"),
            );
            return ExecOutcome::Failed {
                code: io_code(&error),
            };
        }
        let agent = &self.agent;
        let ran = with_channel(vars, |channel| {
            process::run_powershell(&path, action.args, action.limits, Some(channel), agent)
        });
        if let Err(error) = std::fs::remove_file(&path) {
            vars.log(
                Severity::Warning,
                format!("cannot delete the file of the script `{script}`: {error}"),
            );
        }
        outcome(ran, action.exit, vars)
    }
}

/// The [`Server`] that the agent uses until it can reach the server. It fails
/// every `ServerCall` step with [`ServerError::NoServer`], whose text says
/// that the agent has no server to send the call to.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoServer;

impl Server for NoServer {
    fn call(&mut self, _request: &ServerRequest) -> Result<Vec<Assignment>, ServerError> {
        Err(ServerError::NoServer)
    }
}

/// The [`Secrets`] that the agent uses until the server can deliver a
/// secret. It gives no secret, so an `AddProvisioningPackage` step fails
/// before the engine writes anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSecrets;

impl Secrets for NoSecrets {
    fn read(
        &mut self,
        _deployment: DeploymentId,
        _node: NodeId,
        _secret: &SecretRef,
    ) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The parts of a `RunPowerShell` step that the executor reads.
struct PowerShellStep<'a> {
    script: &'a deployarr_core::action::ContentRef,
    args: &'a [String],
    exit: &'a ExitCodes,
    limits: &'a deployarr_core::action::StepLimits,
}

impl<C: ContentSource> Executor for WindowsExecutor<C> {
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        if let Some(failed) = wrong_environment(Environment::FullOs, vars) {
            return failed;
        }
        match action {
            ExecAction::Restart {
                into: RestartTarget::InstalledOs,
            } => {
                vars.log(
                    Severity::Info,
                    "the step restarts Windows, and the run goes on with the next step after the restart",
                );
                ExecOutcome::Reboot { rerun: false }
            }
            ExecAction::Restart {
                into: RestartTarget::WinPe,
            } => {
                vars.log(Severity::Error, WIN_PE_RESTART);
                ExecOutcome::Failed {
                    code: NOT_SUPPORTED,
                }
            }
            ExecAction::ActivateWindows { online } => match &self.slmgr {
                Ok(slmgr) => slmgr.activate(online, vars),
                Err(error) => vars.fail(error.code(), error.to_string()),
            },
            other => self.commands.execute(node, other, vars),
        }
    }
}

impl<C: ContentSource> Executor for WinPeExecutor<C> {
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        if let Some(failed) = wrong_environment(Environment::WinPe, vars) {
            return failed;
        }
        match action {
            ExecAction::CheckReadiness { checks } => {
                let gathered = (self.gather)(&mut |line| vars.log(Severity::Info, line));
                check_readiness(checks, &gathered, vars)
            }
            other => self.commands.execute(node, other, vars),
        }
    }
}

/// Compares the PC's facts with the checks of a `CheckReadiness` step, logs
/// each check, and sets its variables. When the disk check found several
/// possible targets, a line for each one follows. The step runs every check
/// before it fails, so its log shows all that is wrong with the PC.
fn check_readiness(
    checks: &ReadinessChecks,
    gathered: &Gathered,
    vars: &mut StepVars<'_>,
) -> ExecOutcome {
    let checked = match readiness::compare(checks, &gathered.facts) {
        Ok(checked) => checked,
        Err(unset) => {
            let reason = format!("the program does not set the `{}` check", unset.name());
            vars.log(Severity::Error, &*reason);
            return vars.fail(E_FAIL.0, reason);
        }
    };
    let mut failed = Vec::new();
    for check in &checked {
        let severity = match check.result {
            CheckResult::Passed | CheckResult::Off => Severity::Info,
            CheckResult::Warned => Severity::Warning,
            CheckResult::Failed => Severity::Error,
        };
        for line in iter::once(check.line()).chain(check.targets.iter().cloned()) {
            vars.log(severity, &*line);
            if check.result == CheckResult::Failed {
                failed.push(line);
            }
        }
        for (name, value) in check.variables() {
            vars.set_by_agent(name, value);
        }
    }
    if failed.is_empty() {
        ExecOutcome::Succeeded
    } else {
        vars.fail(E_FAIL.0, failed.join(". "))
    }
}

/// What [`with_channel`] gives back.
struct Ran {
    /// The channel's error, if it did not open or stopped answering.
    channel: Result<(), ChannelError>,
    /// How the step's process ended. `None` when the channel did not open,
    /// so the process did not start.
    ended: Option<Result<Exit, RunError>>,
}

/// Opens a variable channel to `vars`, runs `run` with its address, and
/// closes the channel when `run` returns.
///
/// [`var::serve`] drops the step's result when the channel fails while the
/// step runs, so `run`'s result is kept here instead.
fn with_channel(
    vars: &mut StepVars<'_>,
    run: impl FnOnce(&Address) -> Result<Exit, RunError> + Send,
) -> Ran {
    let mut ended = None;
    let channel = var::serve(vars, |address| ended = Some(run(address)));
    Ran { channel, ended }
}

/// The outcome of a step that ran with a variable channel.
///
/// A step whose channel did not open fails with the channel's code. When the
/// channel stops answering while the step runs, the step's process still
/// decides the outcome, and a warning says that the channel failed.
fn outcome(ran: Ran, exit: &ExitCodes, vars: &mut StepVars<'_>) -> ExecOutcome {
    match ran {
        Ran {
            channel: Ok(()),
            ended: Some(result),
        } => finish(result, exit, vars),
        Ran {
            channel: Err(error),
            ended: Some(result),
        } => {
            vars.log(
                Severity::Warning,
                format!("{error}. A `var get` or `var set` of the step may have failed."),
            );
            finish(result, exit, vars)
        }
        Ran {
            channel: Err(error),
            ended: None,
        } => {
            vars.log(
                Severity::Error,
                format!("{error}. The step's process did not start."),
            );
            ExecOutcome::Failed { code: error.code() }
        }
        Ran {
            channel: Ok(()),
            ended: None,
        } => unreachable!("`var::serve` runs the step whenever the channel opens"),
    }
}

/// The step's outcome from how its process ended, with a log line about it.
fn finish(
    result: Result<Exit, RunError>,
    exit: &ExitCodes,
    vars: &mut StepVars<'_>,
) -> ExecOutcome {
    match result {
        Ok(Exit::Code(code)) => {
            vars.log(
                Severity::Info,
                format!("the step's process exited with code {code}"),
            );
            Exit::Code(code).outcome(exit)
        }
        Ok(Exit::TimedOut) => {
            vars.log(
                Severity::Error,
                "the step's `max_runtime_secs` passed, so the agent ended its processes",
            );
            Exit::TimedOut.outcome(exit)
        }
        Err(error) => {
            vars.log(Severity::Error, error.to_string());
            ExecOutcome::Failed { code: error.code() }
        }
    }
}

/// The HRESULT that a step fails with for an I/O error. A missing file, and a
/// `ContentRef` outside the content folder, give `ERROR_FILE_NOT_FOUND`.
fn io_code(error: &io::Error) -> i32 {
    match (error.raw_os_error(), error.kind()) {
        (Some(code), _) if code != 0 => WIN32_ERROR(code.cast_unsigned()).to_hresult().0,
        (_, io::ErrorKind::NotFound) => ERROR_FILE_NOT_FOUND.to_hresult().0,
        _ => E_FAIL.0,
    }
}

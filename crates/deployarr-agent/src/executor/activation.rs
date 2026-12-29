//! Runs an `ActivateWindows` step with Windows' own `slmgr.vbs`.
//!
//! The key is on the command line of `cscript.exe` while `slmgr /ipk` runs.
//! `docs/architecture/activation.md` says who can read it there. This module
//! masks the key in everything that `slmgr` printed before the text goes to
//! the step's log or its failure reason, whether or not the variable is
//! marked secret.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

use deployarr_core::end_state::EndState;
use deployarr_core::store::{Redactor, Value};
use deployarr_engine::{ExecOutcome, Severity, StepVars};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};

use super::io_code;
use crate::process::{RunError, system_directory};

/// The script host and the script that it runs.
#[derive(Debug, Clone)]
pub(super) struct Slmgr {
    pub(super) host: PathBuf,
    pub(super) script: PathBuf,
}

impl Slmgr {
    /// `cscript.exe` and `slmgr.vbs` in the system folder.
    pub(super) fn system() -> Result<Self, RunError> {
        let folder = PathBuf::from(system_directory()?);
        Ok(Self {
            host: folder.join("cscript.exe"),
            script: folder.join("slmgr.vbs"),
        })
    }

    /// Installs the key in `ProductKey`, activates Windows with `online` set,
    /// and in `ReadyToUse` removes the key from the registry. The first
    /// command that fails fails the step.
    pub(super) fn activate(&self, online: bool, vars: &mut StepVars<'_>) -> ExecOutcome {
        self.try_activate(online, vars)
            .map_or_else(|failed| failed, |()| ExecOutcome::Succeeded)
    }

    fn try_activate(&self, online: bool, vars: &mut StepVars<'_>) -> Result<(), ExecOutcome> {
        let Some(key) = scalar(vars, "ProductKey") else {
            return Err(vars.fail(
                E_INVALIDARG.0,
                "the variable `ProductKey` holds no product key",
            ));
        };
        // Read before the first command, so a step that cannot tell whether
        // to remove the key does not install it.
        let end_state = match scalar(vars, "EndState").as_deref() {
            Some("ReadyToUse") => EndState::ReadyToUse,
            Some("CustomerOobe") => EndState::CustomerOobe,
            _ => {
                return Err(vars.fail(
                    E_INVALIDARG.0,
                    "the variable `EndState` is not `ReadyToUse` or `CustomerOobe`",
                ));
            }
        };
        let redactor = Redactor::new([key.as_str()]);
        self.run("/ipk", Some(&key), &redactor, vars)?;
        if online {
            self.run("/ato", None, &redactor, vars)?;
        }
        if end_state == EndState::ReadyToUse {
            self.run("/cpky", None, &redactor, vars)?;
        }
        Ok(())
    }

    /// Runs `slmgr <option>`, and logs what it printed. An exit code other
    /// than 0 fails the step with that code. Text on standard error fails it
    /// with `E_FAIL`, because `cscript.exe` exits with 0 after a script's
    /// runtime error.
    fn run(
        &self,
        option: &str,
        key: Option<&str>,
        redactor: &Redactor,
        vars: &mut StepVars<'_>,
    ) -> Result<(), ExecOutcome> {
        // Do not add `//U`. With it and a pipe, `cscript.exe` prints nothing,
        // and a rejected key exits with 0.
        let output = Command::new(&self.host)
            .arg("//NoLogo")
            .arg(&self.script)
            .arg(option)
            .args(key.map(OsStr::new))
            .output()
            .map_err(|error| {
                vars.fail(
                    io_code(&error),
                    format!("cannot run `slmgr {option}`: {error}"),
                )
            })?;
        let printed = [text(&output.stdout), text(&output.stderr)].join(" ");
        let printed = redactor.redact(printed.trim());
        if output.status.success() && output.stderr.is_empty() {
            vars.log(Severity::Info, format!("`slmgr {option}`: {printed}"));
            return Ok(());
        }
        let code = match output.status.code() {
            None | Some(0) => E_FAIL.0,
            Some(code) => code,
        };
        Err(vars.fail(code, format!("`slmgr {option}` failed: {printed}")))
    }
}

/// The variable `name`, unless it is unset, empty, or a list.
fn scalar(vars: &StepVars<'_>, name: &str) -> Option<String> {
    let name = name.parse().expect("a valid variable name");
    match vars.get(&name)?.value() {
        Value::Scalar(value) if !value.is_empty() => Some(value.clone()),
        _ => None,
    }
}

/// Output as one line, with the lines joined by spaces. `cscript.exe` writes
/// a code page, so a character outside ASCII can be lost. The key and the
/// error code are ASCII.
fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

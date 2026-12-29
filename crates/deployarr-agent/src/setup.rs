//! The wait for Windows Setup in a newly deployed Windows.
//!
//! The agent's service starts at boot, while Setup may still run. A
//! deployment that came through the handoff from WinPE runs no step before
//! Setup has reached the point that its end state needs.
//! `docs/architecture/agent.md#handoff-from-winpe-to-the-new-os` holds the
//! rules.

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use deployarr_core::end_state::EndState;
use deployarr_core::evaluate::{ProbeError, RegKey, RegValue};
use deployarr_core::store::{Value, Vars};
use windows::Win32::Foundation::ERROR_INVALID_DATA;

use crate::probe::registry;

#[cfg(test)]
mod tests;

/// The `ImageState` that ends the wait in each end state, with
/// `SystemSetupInProgress` at 0. The value for `CustomerOobe`, whose Windows
/// is in audit mode, is inferred.
const FINISHED: [(EndState, &str); 2] = [
    (EndState::ReadyToUse, "IMAGE_STATE_COMPLETE"),
    (
        EndState::CustomerOobe,
        "IMAGE_STATE_SPECIALIZE_RESEAL_TO_AUDIT",
    ),
];

/// What the registry says about Windows Setup. A value that is missing is
/// `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupValues {
    /// `ImageState`, such as `IMAGE_STATE_COMPLETE`.
    pub image_state: Option<String>,
    /// `SystemSetupInProgress`, which is 0 when Setup does not run.
    pub in_progress: Option<u32>,
}

impl SetupValues {
    /// Whether Setup has reached the point at which a deployment with this
    /// end state goes on.
    pub fn finished(&self, end_state: EndState) -> bool {
        self.in_progress == Some(0)
            && FINISHED.iter().any(|(state, image)| {
                *state == end_state && self.image_state.as_deref() == Some(image)
            })
    }
}

impl fmt::Display for SetupValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let image_state = self.image_state.as_deref().unwrap_or("missing");
        write!(
            f,
            "ImageState is {image_state}, and SystemSetupInProgress is "
        )?;
        match self.in_progress {
            Some(value) => write!(f, "{value}"),
            None => f.write_str("missing"),
        }
    }
}

/// Reads the [`SetupValues`].
///
/// [`WindowsSetup`] is the real one. Tests use a stand-in.
pub trait SetupState {
    /// # Errors
    ///
    /// Any error from reading a value. A value that is missing is not one.
    fn read(&mut self) -> io::Result<SetupValues>;
}

/// The [`SetupState`] of the running Windows, from its registry.
#[derive(Debug, Default)]
pub struct WindowsSetup;

impl SetupState for WindowsSetup {
    fn read(&mut self) -> io::Result<SetupValues> {
        let image_state = match value(
            r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Setup\State",
            "ImageState",
        )? {
            None => None,
            Some(RegValue::Sz(text)) => Some(text),
            Some(_) => return Err(wrong_type("ImageState")),
        };
        let in_progress = match value(r"HKEY_LOCAL_MACHINE\SYSTEM\Setup", "SystemSetupInProgress")?
        {
            None => None,
            Some(RegValue::Dword(number)) => Some(number),
            Some(_) => return Err(wrong_type("SystemSetupInProgress")),
        };
        Ok(SetupValues {
            image_state,
            in_progress,
        })
    }
}

fn value(key: &str, name: &str) -> io::Result<Option<RegValue>> {
    let key = RegKey::parse(key).expect("the key starts with a hive");
    registry::value(&key, name).map_err(|error| named(name, error))
}

fn wrong_type(name: &str) -> io::Error {
    named(name, ProbeError::new(ERROR_INVALID_DATA.to_hresult().0))
}

fn named(name: &str, error: ProbeError) -> io::Error {
    io::Error::other(format!("{name}: {error}"))
}

/// How the agent waits for Windows Setup.
pub struct SetupWait<'a> {
    pub setup: &'a mut dyn SetupState,
    /// The time between two reads of the values.
    pub interval: Duration,
    /// The longest wait after one start of the service.
    pub limit: Duration,
}

impl<'a> SetupWait<'a> {
    /// The agent's time between two reads.
    pub const INTERVAL: Duration = Duration::from_secs(5);

    /// The agent's time limit. It is long because an unattend file can leave
    /// the license terms page on, and then Setup waits for a person.
    pub const LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

    /// The agent's wait, on `setup`.
    pub fn agent(setup: &'a mut dyn SetupState) -> Self {
        Self {
            setup,
            interval: Self::INTERVAL,
            limit: Self::LIMIT,
        }
    }

    /// Waits until Windows Setup has reached the point at which the
    /// deployment with the variables `vars` goes on. `log` gets the values at
    /// the start and at each change.
    ///
    /// # Errors
    ///
    /// A [`SetupError`] when `vars` holds no end state, when a value cannot be
    /// read, or at the time limit.
    pub fn wait(&mut self, vars: &Vars, log: &mut dyn FnMut(&str)) -> Result<(), SetupError> {
        let end_state = end_state(vars).ok_or(SetupError::NoEndState)?;
        let start = Instant::now();
        let mut last = None;
        loop {
            let values = self.setup.read().map_err(SetupError::Read)?;
            if last.as_ref() != Some(&values) {
                log(&format!("Windows Setup: {values}"));
            }
            if values.finished(end_state) {
                return Ok(());
            }
            if start.elapsed() >= self.limit {
                return Err(SetupError::TimeLimit {
                    limit: self.limit,
                    last: values,
                });
            }
            last = Some(values);
            std::thread::sleep(self.interval);
        }
    }
}

/// The end state in the `EndState` variable, or `None` when the variable is
/// unset or holds another value.
fn end_state(vars: &Vars) -> Option<EndState> {
    let name = "EndState".parse().ok()?;
    match vars.get(&name)?.value() {
        Value::Scalar(text) if text == "ReadyToUse" => Some(EndState::ReadyToUse),
        Value::Scalar(text) if text == "CustomerOobe" => Some(EndState::CustomerOobe),
        _ => None,
    }
}

/// Why the wait for Windows Setup failed.
#[derive(Debug)]
pub enum SetupError {
    /// The deployment's `EndState` variable is unset, or it is neither
    /// `ReadyToUse` nor `CustomerOobe`.
    NoEndState,
    /// A value could not be read.
    Read(io::Error),
    /// Setup did not finish within `limit`. `last` holds the last values.
    TimeLimit { limit: Duration, last: SetupValues },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEndState => f.write_str(
                "the EndState variable is neither ReadyToUse nor CustomerOobe, so the agent does not know when Windows Setup is finished",
            ),
            Self::Read(error) => write!(f, "cannot read the state of Windows Setup: {error}"),
            Self::TimeLimit { limit, last } => write!(
                f,
                "Windows Setup did not finish within {} seconds. {last}.",
                limit.as_secs()
            ),
        }
    }
}

impl std::error::Error for SetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            Self::NoEndState | Self::TimeLimit { .. } => None,
        }
    }
}

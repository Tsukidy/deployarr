//! The agent's registration with the server, and the file in which it keeps
//! the deployment's credential and content manifest beside the state file.
//!
//! `docs/architecture/agent.md#agent` holds the rules. The agent tells the
//! server which PC it is by its MAC addresses, and the server answers with
//! the deployment that the PC's pre-staged record names
//! ([Owner input on #7, Q1](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)).
//!
//! No error holds the answer's text or the credential.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use deployarr_core::agent_api::{
    Credential, ManifestEntry, RegisterAnswer, Registered, Registration,
};
use deployarr_core::lookup::{IdentityFact, IdentityKind};
use deployarr_core::prompt::Answers;
use deployarr_engine::DeploymentId;
use serde::{Deserialize, Serialize};

use crate::server::{CaError, ServerClient, explain};

#[cfg(test)]
mod tests;

/// The route of the registration under the agent API.
const REGISTRATIONS: &str = "/registrations";

/// The most bytes of the answer that the agent reads: 32 MiB. The answer
/// holds the deployment's program and variables.
const ANSWER_LIMIT: u64 = 32 * 1024 * 1024;

/// Registers the PC with the server that `client` reaches, by the MAC
/// addresses `macs`, and returns the deployment that the server sent.
///
/// # Errors
///
/// A [`RegisterError`] when the request fails, when the answer does not
/// parse, or when the server sent no deployment to run, such as
/// [`RegisterError::NoMatch`], which names `macs`.
pub fn register(client: &ServerClient, macs: &[String]) -> Result<Registered, RegisterError> {
    if macs.is_empty() {
        return Err(RegisterError::NoAdapter);
    }
    let registration = Registration {
        identity: macs
            .iter()
            .map(|mac| IdentityFact {
                kind: IdentityKind::Mac,
                value: mac.clone(),
            })
            .collect(),
        facts: None,
        environment: None,
        answers: Answers::default(),
    };
    let body = serde_json::to_vec(&registration).map_err(|_| RegisterError::Encode)?;
    let mut response = client
        .post_json(REGISTRATIONS, &body)
        .map_err(RegisterError::Send)?;
    let status = response.status().as_u16();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(ANSWER_LIMIT)
        .read_to_vec()
        .map_err(RegisterError::Send)?;
    answer(status, &bytes, macs)
}

/// Reads the server's answer, with `status` and `body`, to a registration
/// that sent `macs`.
fn answer(status: u16, body: &[u8], macs: &[String]) -> Result<Registered, RegisterError> {
    let answer = match serde_json::from_slice::<RegisterAnswer>(body) {
        Ok(answer) => answer,
        // The error's text could quote the body, which can hold the
        // credential, so only its place is kept.
        Err(error) if (200..300).contains(&status) => {
            return Err(RegisterError::Unparsable {
                status,
                line: error.line(),
                column: error.column(),
            });
        }
        Err(_) => return Err(RegisterError::Status(status)),
    };
    match answer {
        RegisterAnswer::Registered(registered) => Ok(registered),
        RegisterAnswer::NoMatch => Err(RegisterError::NoMatch {
            macs: macs.to_vec(),
        }),
        RegisterAnswer::Ambiguous { macs } => Err(RegisterError::Ambiguous { macs }),
        RegisterAnswer::Running { deployment_id } => Err(RegisterError::Running(deployment_id)),
        RegisterAnswer::Prompt { spec, .. } => Err(RegisterError::Prompt {
            title: spec.title().to_owned(),
        }),
        RegisterAnswer::Failed(failed) => Err(RegisterError::Failed {
            deployment: failed.deployment_id,
            error: failed.error,
        }),
        RegisterAnswer::Unreadable { path, message } => {
            Err(RegisterError::Unreadable { path, message })
        }
    }
}

/// Why the agent got no deployment to run from the server.
#[derive(Debug)]
pub enum RegisterError {
    /// The agent config file's CA certificate cannot be used as a root.
    Ca(CaError),
    /// `GetAdaptersAddresses` failed.
    Adapters(io::Error),
    /// No network adapter has a MAC address, so the agent has nothing to
    /// register with.
    NoAdapter,
    /// The registration could not be written as JSON.
    Encode,
    /// The connection, the TLS handshake, or the answer's download failed.
    Send(ureq::Error),
    /// The server answered with this status and a body that is not an
    /// answer to a registration.
    Status(u16),
    /// The server answered with this success status and a body that does not
    /// parse at this line and column.
    Unparsable {
        status: u16,
        line: usize,
        column: usize,
    },
    /// No pre-staged record matches any of `macs`, the MAC addresses that the
    /// agent sent.
    NoMatch { macs: Vec<String> },
    /// Records match more than one of the PC's MAC addresses, or more than
    /// one running deployment's PC reported the matched one.
    Ambiguous { macs: Vec<String> },
    /// The PC has a running deployment whose agent has already made a call
    /// with its credential, so the server sent no credential.
    Running(DeploymentId),
    /// The server stored the deployment as Failed when it planned it.
    Failed {
        deployment: DeploymentId,
        error: String,
    },
    /// The server asks for typed input at the prompt `title`, and this agent
    /// has no screen for it.
    Prompt { title: String },
    /// The server could not read the registration.
    Unreadable { path: String, message: String },
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ca(error) => write!(f, "{error}"),
            Self::Adapters(error) => {
                write!(
                    f,
                    "cannot read the network adapters' MAC addresses: {error}"
                )
            }
            Self::NoAdapter => f.write_str(
                "no network adapter has a MAC address, so the agent has nothing to register with",
            ),
            Self::Encode => f.write_str("cannot write the registration as JSON"),
            Self::Send(error) => write!(
                f,
                "the registration with the server failed: {}",
                explain(error)
            ),
            Self::Status(status) => write!(
                f,
                "the server answered the registration with status {status} and no answer that the agent reads"
            ),
            Self::Unparsable {
                status,
                line,
                column,
            } => write!(
                f,
                "the server answered the registration with status {status}, and the answer does not parse at line {line}, column {column}"
            ),
            Self::NoMatch { macs } => write!(
                f,
                "the server has no pre-staged record for the MAC addresses that the agent sent, {}, so it sent no deployment. Pre-stage one of them on the server, and run install again.",
                macs.join(", ")
            ),
            Self::Ambiguous { macs } => write!(
                f,
                "the server cannot tell which record or running deployment is this PC's, because more than one matches the MAC addresses {}, so it sent no deployment",
                macs.join(", ")
            ),
            Self::Running(deployment) => write!(
                f,
                "the server has deployment {} running for this PC, and its agent has already called the server, so the server sends no new credential and the agent cannot take it over",
                deployment.0
            ),
            Self::Failed { deployment, error } => write!(
                f,
                "the server stored deployment {} as failed when it planned it: {error}",
                deployment.0
            ),
            Self::Prompt { title } => write!(
                f,
                "the server asks for typed input, `{title}`, and the agent cannot ask for it here, so it got no deployment"
            ),
            Self::Unreadable { path, message } => write!(
                f,
                "the server cannot read the registration at `{path}`: {message}"
            ),
        }
    }
}

impl std::error::Error for RegisterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Ca(error) => Some(error),
            Self::Adapters(error) => Some(error),
            Self::Send(error) => Some(error),
            _ => None,
        }
    }
}

/// What a deployment that the server sent needs beside its state file: its
/// credential, its content manifest, and where its lines start in the CMTrace
/// log.
///
/// It is written as JSON, `{"credential", "manifest", "log_start"}`, in
/// [`ServerFile::NAME`] in the state folder. The state folder's protected
/// DACL guards the credential, as it guards the secret values in the state
/// file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerFile {
    pub credential: Credential,
    pub manifest: Vec<ManifestEntry>,
    /// The CMTrace log's length in bytes when `install --config` created the
    /// deployment, so its lines start there. `None`, and no field in the
    /// file, when the length could not be read, or when an agent from before
    /// this field wrote the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_start: Option<u64>,
}

impl ServerFile {
    /// The file's name in the state folder.
    pub const NAME: &str = "server.json";

    /// Reads the file at `path`.
    ///
    /// # Errors
    ///
    /// A [`ServerFileError`] when the file cannot be read or does not parse.
    /// Its text holds no part of the file.
    pub fn read(path: &Path) -> Result<Self, ServerFileError> {
        let bytes = fs::read(path).map_err(|error| ServerFileError::Read(path.into(), error))?;
        serde_json::from_slice(&bytes).map_err(|error| ServerFileError::Parse {
            path: path.into(),
            line: error.line(),
            column: error.column(),
        })
    }

    /// Writes the file to `path`. It writes a temporary file beside it,
    /// flushes it, and renames it over `path`, so a crash leaves the old file
    /// or the whole new one.
    ///
    /// # Errors
    ///
    /// A [`ServerFileError::Write`] when a write fails.
    pub fn write(&self, path: &Path) -> Result<(), ServerFileError> {
        // The error's text could quote a value, so it is left out.
        let bytes = serde_json::to_vec(self).map_err(|_| {
            ServerFileError::Write(path.into(), io::Error::other("cannot write it as JSON"))
        })?;
        write_replacing(path, &bytes).map_err(|error| ServerFileError::Write(path.into(), error))
    }
}

/// The temporary file beside `path` that [`write_replacing`] writes. A crash
/// can leave it.
pub fn temporary_file(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".new");
    PathBuf::from(name)
}

/// Writes `bytes` to [`temporary_file`], flushes it, and renames it over
/// `path`. A crash leaves the old file or the whole new one.
///
/// # Errors
///
/// Any error from the writes or the rename.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = temporary_file(path);
    let mut file = File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// The file beside the state file cannot be read, does not parse, or cannot
/// be written. Its text names the file and holds no part of it.
#[derive(Debug)]
pub enum ServerFileError {
    Read(PathBuf, io::Error),
    Parse {
        path: PathBuf,
        line: usize,
        column: usize,
    },
    Write(PathBuf, io::Error),
}

impl fmt::Display for ServerFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Self::Parse { path, line, column } => write!(
                f,
                "{} does not parse at line {line}, column {column}",
                path.display()
            ),
            Self::Write(path, error) => write!(f, "cannot write {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for ServerFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(_, error) | Self::Write(_, error) => Some(error),
            Self::Parse { .. } => None,
        }
    }
}

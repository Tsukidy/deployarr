use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use deployarr_core::action::{BuiltinAction, ContentRef, SecretRef};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::Vars;

use crate::content::ContentSource;
use crate::event::{Event, EventSink, Severity, emit};
use crate::state::{DeploymentId, StepFailure};

/// Gives the bytes of the secret that a [`SecretRef`] names.
///
/// An `AddProvisioningPackage` step names its package with a `SecretRef`.
/// The server finds the add-on and the field from the deployment and the
/// node, as it does for a `ServerCall`. M2 adds how the server delivers the
/// secret. Tests use [`crate::fake::FakeSecrets`].
pub trait Secrets {
    /// The bytes of the secret that `secret` names for the step `node` of
    /// `deployment`.
    ///
    /// # Errors
    ///
    /// An error of kind [`io::ErrorKind::NotFound`] when there is no such
    /// secret, and any other error when it cannot be read. The engine logs
    /// only the error's kind, and the error must not hold the secret's bytes.
    fn read(
        &mut self,
        deployment: DeploymentId,
        node: NodeId,
        secret: &SecretRef,
    ) -> io::Result<Vec<u8>>;
}

/// The private folders where the engine puts a step's files and an
/// `AddProvisioningPackage` step's package.
///
/// Each step gets the folder `<root>\<node ID>`. Before a `RunCommand` or
/// `RunPowerShell` step that lists step files, the engine creates the folder
/// and writes each file into it, with the bytes that the [`ContentSource`]
/// gives. Before an `AddProvisioningPackage` step, it writes the package that
/// the [`Secrets`] give to the file [`StepFolders::PACKAGE`] in the folder.
/// After the step, success or failure, it deletes the folder. A run that
/// resumes an interrupted step deletes the folder that the crash left behind.
///
/// The caller gives a root that only the agent and its steps can read. The
/// folder code uses only `std`.
pub struct StepFolders<'a> {
    root: PathBuf,
    content: &'a dyn ContentSource,
    secrets: &'a mut dyn Secrets,
}

/// Why the engine could not prepare or delete a step's folder: the step's
/// failure, and a log line that says more. The line holds no secret.
pub(crate) struct FolderError {
    failure: StepFailure,
    line: String,
}

impl FolderError {
    /// A [`StepFailure::StepFolder`] with this log line.
    pub(crate) fn new(line: String) -> Self {
        Self {
            failure: StepFailure::StepFolder,
            line,
        }
    }

    /// Writes the log line as an error of the step `node`, and returns the
    /// step's failure.
    pub(crate) fn log(self, sink: &mut dyn EventSink, vars: &Vars, node: NodeId) -> StepFailure {
        emit(
            sink,
            vars,
            Event::Log {
                node,
                severity: Severity::Error,
                text: self.line,
            },
        );
        self.failure
    }
}

impl<'a> StepFolders<'a> {
    /// The name of the package file in an `AddProvisioningPackage` step's
    /// folder.
    pub const PACKAGE: &'static str = "package.ppkg";

    pub fn new(
        root: impl Into<PathBuf>,
        content: &'a dyn ContentSource,
        secrets: &'a mut dyn Secrets,
    ) -> Self {
        Self {
            root: root.into(),
            content,
            secrets,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The private folder of the step `node`.
    pub fn dir(&self, node: NodeId) -> PathBuf {
        self.root.join(node.0.to_string())
    }

    /// Creates the step's folder and writes its files or its package into
    /// it. A step with no files and no package gets no folder.
    pub(crate) fn fill(
        &mut self,
        deployment: DeploymentId,
        node: NodeId,
        action: &BuiltinAction,
    ) -> Result<(), FolderError> {
        match action {
            BuiltinAction::RunCommand { files, .. }
            | BuiltinAction::RunPowerShell { files, .. }
                if !files.as_slice().is_empty() =>
            {
                let dir = self.create(node)?;
                for file in files {
                    let bytes = self.read_content(&file.content)?;
                    fs::write(dir.join(file.name.as_str()), bytes).map_err(|error| {
                        FolderError::new(format!(
                            "cannot write the step file `{}`: {error}",
                            file.name
                        ))
                    })?;
                }
            }
            BuiltinAction::AddProvisioningPackage { package, .. } => {
                let dir = self.create(node)?;
                let bytes = self
                    .secrets
                    .read(deployment, node, package)
                    .map_err(|error| FolderError {
                        failure: StepFailure::Secret {
                            secret: package.clone(),
                        },
                        // The kind alone, because the source's text could
                        // hold some of the secret.
                        line: format!("cannot read the package: {}", error.kind()),
                    })?;
                fs::write(dir.join(Self::PACKAGE), bytes).map_err(|error| {
                    FolderError::new(format!("cannot write the package to its folder: {error}"))
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Deletes the step's folder, if there is one.
    pub(crate) fn remove(&self, node: NodeId) -> Result<(), FolderError> {
        match fs::remove_dir_all(self.dir(node)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(FolderError::new(format!(
                "cannot delete the step's folder: {error}"
            ))),
        }
    }

    /// Creates the step's folder empty, and deletes any folder that an
    /// earlier run of the step left behind.
    fn create(&self, node: NodeId) -> Result<PathBuf, FolderError> {
        self.remove(node)?;
        let dir = self.dir(node);
        fs::create_dir_all(&self.root)
            .and_then(|()| fs::create_dir(&dir))
            .map_err(|error| {
                FolderError::new(format!("cannot create the step's folder: {error}"))
            })?;
        Ok(dir)
    }

    fn read_content(&self, content: &ContentRef) -> Result<Vec<u8>, FolderError> {
        self.content.read(content).map_err(|error| FolderError {
            failure: StepFailure::Content {
                content: content.clone(),
            },
            line: format!("cannot read the content `{content}`: {error}"),
        })
    }
}

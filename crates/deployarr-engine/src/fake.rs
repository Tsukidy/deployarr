//! Fakes of the engine's traits, scripted by tests.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::Path;

use deployarr_core::action::{ActionKind, ContentRef, SecretRef};
use deployarr_core::condition::{FileVersion, MsiProduct};
use deployarr_core::evaluate::{Probe, ProbeError, RegKey, RegValue, WmiError};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::{Sensitivity, Value};
use deployarr_core::variable::VarName;
use time::OffsetDateTime;

use crate::content::ContentSource;
use crate::event::Severity;
use crate::executor::{ExecAction, ExecOutcome, Executor, StepVars};
use crate::folder::Secrets;
use crate::save::SaveError;
use crate::server::{Assignment, Server, ServerError, ServerRequest};
use crate::state::{DeploymentId, StepProgress};
use crate::storage::Storage;

/// The HRESULT of a missing file, which [`FakeProbe::modified`] returns.
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();

/// What the fake executor does for one run of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// The variables that the step sets before it returns, in order.
    pub set: Vec<(VarName, Value, Sensitivity)>,
    /// The progress that the step sets after its variables. `None` leaves
    /// the progress as it is.
    pub progress: Option<StepProgress>,
    /// Whether the step saves the run state through its handle after it sets
    /// its variables and its progress.
    pub save: bool,
    pub outcome: ExecOutcome,
}

impl Script {
    /// A run that sets nothing and ends with `outcome`.
    pub fn outcome(outcome: ExecOutcome) -> Self {
        Self {
            set: Vec::new(),
            progress: None,
            save: false,
            outcome,
        }
    }

    /// The same run, which also sets `progress` and then saves the run state
    /// through its handle.
    #[must_use]
    pub fn saving(self, progress: StepProgress) -> Self {
        Self {
            progress: Some(progress),
            save: true,
            ..self
        }
    }
}

/// One step that the fake executor ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub node: NodeId,
    pub kind: ActionKind,
    /// The step's substituted templates, in the order the action declares
    /// them: a `RunCommand`'s command and working folder, or a
    /// `RunPowerShell`'s arguments.
    pub texts: Vec<String>,
    /// The files in the step's folder when the step ran, by name, with their
    /// bytes: the folder that `_StepDir` names for a `RunCommand` or a
    /// `RunPowerShell`, and the package's folder for an
    /// `AddProvisioningPackage`. Empty when there is no folder.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The step's own progress when the step started.
    pub progress: Option<StepProgress>,
    /// What the step's save through its handle returned, or `None` when the
    /// script does not save.
    pub save: Option<Result<(), SaveError>>,
    /// What each read that [`FakeExecutor::get`] gave the step returned, in
    /// order: the value, or the refusal's message.
    pub got: Vec<(VarName, Result<Option<Value>, String>)>,
}

/// An [`Executor`] scripted per node.
///
/// Each run of a node takes the next [`Script`] queued for it. A node with no
/// script left succeeds and sets nothing. Each run of a node also logs the
/// lines that [`FakeExecutor::log`] gave it, after it sets its variables and
/// its progress and saves. Before it sets anything, it reads the variables
/// that [`FakeExecutor::get`] gave it, as `deployarr-agent var get` does.
/// The executor records every call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeExecutor {
    scripts: BTreeMap<NodeId, VecDeque<Script>>,
    logs: BTreeMap<NodeId, Vec<(Severity, String)>>,
    gets: BTreeMap<NodeId, Vec<VarName>>,
    calls: Vec<Call>,
}

impl FakeExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `script` for the next run of `node` that has none yet.
    pub fn script(&mut self, node: NodeId, script: Script) -> &mut Self {
        self.scripts.entry(node).or_default().push_back(script);
        self
    }

    /// Adds a line that each run of `node` logs.
    pub fn log(&mut self, node: NodeId, severity: Severity, text: &str) -> &mut Self {
        self.logs
            .entry(node)
            .or_default()
            .push((severity, text.to_owned()));
        self
    }

    /// Adds a variable that each run of `node` reads through
    /// [`StepVars::read`], as the step's process does with
    /// `deployarr-agent var get`.
    pub fn get(&mut self, node: NodeId, name: VarName) -> &mut Self {
        self.gets.entry(node).or_default().push(name);
        self
    }

    /// Every step that the executor ran, in order.
    pub fn calls(&self) -> &[Call] {
        &self.calls
    }
}

impl Executor for FakeExecutor {
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let texts = match &action {
            ExecAction::RunCommand {
                command,
                working_dir,
                ..
            } => std::iter::once(command.clone())
                .chain(working_dir.clone())
                .collect(),
            ExecAction::RunPowerShell { args, .. } => args.clone(),
            _ => Vec::new(),
        };
        let dir = match &action {
            ExecAction::RunCommand { .. } | ExecAction::RunPowerShell { .. } => vars
                .get(&"_StepDir".parse().expect("a valid variable name"))
                .map(|var| match var.value() {
                    Value::Scalar(dir) => Path::new(dir).to_owned(),
                    Value::List(_) => panic!("`_StepDir` is a list"),
                }),
            ExecAction::AddProvisioningPackage { package, .. } => {
                package.parent().map(Path::to_owned)
            }
            _ => None,
        };
        let script = self
            .scripts
            .get_mut(&node)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Script::outcome(ExecOutcome::Succeeded));
        let progress = vars.progress().cloned();
        let got = self
            .gets
            .get(&node)
            .into_iter()
            .flatten()
            .map(|name| {
                let read = vars
                    .read(name)
                    .map(|var| var.map(|var| var.value().clone()))
                    .map_err(|error| error.to_string());
                (name.clone(), read)
            })
            .collect();
        for (name, value, sensitivity) in script.set {
            // A name that starts with `_` is refused, as the agent refuses it.
            let _ = vars.set(name, value, sensitivity);
        }
        if let Some(progress) = script.progress {
            vars.set_progress(Some(progress));
        }
        let save = script.save.then(|| vars.save());
        self.calls.push(Call {
            node,
            kind: action.kind(),
            texts,
            files: dir.map_or_else(BTreeMap::new, |dir| read_folder(&dir)),
            progress,
            save,
            got,
        });
        for (severity, text) in self.logs.get(&node).into_iter().flatten() {
            vars.log(*severity, text.as_str());
        }
        script.outcome
    }
}

/// The files in `dir` by name, with their bytes. Empty when `dir` does not
/// exist.
fn read_folder(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return BTreeMap::new();
    };
    entries
        .map(|entry| {
            let entry = entry.expect("the folder lists");
            let name = entry.file_name().into_string().expect("a Unicode name");
            let bytes = std::fs::read(entry.path()).expect("the file reads");
            (name, bytes)
        })
        .collect()
}

/// What [`FakeServer`] answers to a call.
pub type Answer = Result<Vec<Assignment>, ServerError>;

/// A [`Server`] scripted per node, which stores only a successful result for
/// each deployment and node and replays it, as the real server will. The rule
/// is in `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume`.
///
/// The first call for a deployment and node takes the next [`Answer`] queued
/// for the node. A node with no answer left gets an empty answer. When the
/// answer is a success, the server stores it, and every later call for that
/// deployment and node gets it again and takes no new answer. An error is not
/// stored, [`ServerError::Failed`] included, so the next call takes the next
/// answer, as a rerun after a crash calls the add-on again. The fake does not
/// retry, so an [`Answer`] of [`ServerError::Unreachable`] stands for the
/// error that the agent's implementation returns after its retries run out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeServer {
    answers: BTreeMap<NodeId, VecDeque<Answer>>,
    stored: BTreeMap<(DeploymentId, NodeId), Vec<Assignment>>,
    received: Vec<ServerRequest>,
    effective: Vec<ServerRequest>,
}

impl FakeServer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `answer` for the next call for `node` that takes a new answer.
    pub fn answer(&mut self, node: NodeId, answer: Answer) -> &mut Self {
        self.answers.entry(node).or_default().push_back(answer);
        self
    }

    /// Every request that the server received, in order, replays included.
    pub fn received(&self) -> &[ServerRequest] {
        &self.received
    }

    /// The requests that took effect, in order: each one that the server
    /// stored a result for. It holds at most one request for each deployment
    /// and node.
    pub fn effective(&self) -> &[ServerRequest] {
        &self.effective
    }
}

impl Server for FakeServer {
    fn call(&mut self, request: &ServerRequest) -> Answer {
        self.received.push(request.clone());
        let key = (request.deployment, request.node);
        if let Some(stored) = self.stored.get(&key) {
            return Ok(stored.clone());
        }
        let answer = self
            .answers
            .get_mut(&request.node)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Ok(Vec::new()))?;
        self.stored.insert(key, answer.clone());
        self.effective.push(request.clone());
        Ok(answer)
    }
}

/// A [`Probe`] that answers from tables.
///
/// Tests script it per node by giving each node's condition a path of its
/// own. A path, key, or product that no table holds is missing, which is an
/// answer and not an error. A path that the tables map to an error fails to
/// answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeProbe {
    env: BTreeMap<String, String>,
    files: BTreeMap<String, Result<bool, ProbeError>>,
    folders: BTreeMap<String, Result<bool, ProbeError>>,
}

impl FakeProbe {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a process environment variable.
    pub fn env(&mut self, name: &str, value: &str) -> &mut Self {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    /// Sets the answer for whether a file exists at `path`.
    pub fn file(&mut self, path: &str, answer: Result<bool, ProbeError>) -> &mut Self {
        self.files.insert(path.to_owned(), answer);
        self
    }

    /// Sets the answer for whether a folder exists at `path`.
    pub fn folder(&mut self, path: &str, answer: Result<bool, ProbeError>) -> &mut Self {
        self.folders.insert(path.to_owned(), answer);
        self
    }
}

impl Probe for FakeProbe {
    fn env_var(&self, name: &str) -> Option<String> {
        self.env.get(name).cloned()
    }

    fn registry_key_exists(&self, _key: &RegKey) -> Result<bool, ProbeError> {
        Ok(false)
    }

    fn registry_value(&self, _key: &RegKey, _name: &str) -> Result<Option<RegValue>, ProbeError> {
        Ok(None)
    }

    fn file_exists(&self, path: &str) -> Result<bool, ProbeError> {
        self.files.get(path).copied().unwrap_or(Ok(false))
    }

    fn folder_exists(&self, path: &str) -> Result<bool, ProbeError> {
        self.folders.get(path).copied().unwrap_or(Ok(false))
    }

    fn file_version(&self, _path: &str) -> Result<Option<FileVersion>, ProbeError> {
        Ok(None)
    }

    fn modified(&self, _path: &str) -> Result<OffsetDateTime, ProbeError> {
        Err(ProbeError::new(FILE_NOT_FOUND))
    }

    fn installed_msi(&self, _product: &MsiProduct) -> Result<bool, ProbeError> {
        Ok(false)
    }

    fn wmi_has_rows(&self, _namespace: &str, _query: &str) -> Result<bool, WmiError> {
        Ok(false)
    }
}

/// A [`ContentSource`] that answers from a table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeContent {
    content: HashMap<ContentRef, Vec<u8>>,
}

impl FakeContent {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the bytes that `content` names.
    pub fn insert(&mut self, content: ContentRef, bytes: Vec<u8>) -> &mut Self {
        self.content.insert(content, bytes);
        self
    }
}

impl ContentSource for FakeContent {
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>> {
        self.content.get(content).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no content named `{}`", content.as_str()),
            )
        })
    }
}

/// A [`Storage`] in memory that a test can stop at any write.
///
/// Every call that changes a file counts as one write: each
/// [`Storage::write_temp`], [`Storage::flush_temp`],
/// [`Storage::replace_state`], and [`Storage::append_journal`]. After
/// [`FakeStorage::stop_after`], the storage stops at the next write past the
/// limit, as a crash or a power loss would. That write and every later one
/// fail. A write of bytes that stops keeps the first half of them, as a write
/// that a crash cuts short can.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeStorage {
    state: Option<Vec<u8>>,
    temp: Option<Vec<u8>>,
    journal: Vec<u8>,
    /// Every state file that a rename put in place, in order.
    saved: Vec<Vec<u8>>,
    writes: usize,
    limit: Option<usize>,
}

impl FakeStorage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets the next `writes` writes succeed, and stops at the one after.
    pub fn stop_after(&mut self, writes: usize) -> &mut Self {
        self.limit = Some(self.writes + writes);
        self
    }

    /// The storage as the next start finds it: the same files, with no stop.
    #[must_use]
    pub fn restart(&self) -> Self {
        Self {
            limit: None,
            ..self.clone()
        }
    }

    /// The writes that succeeded.
    pub fn writes(&self) -> usize {
        self.writes
    }

    /// Whether the storage stopped.
    pub fn stopped(&self) -> bool {
        self.limit.is_some_and(|limit| self.writes >= limit)
    }

    pub fn state(&self) -> Option<&[u8]> {
        self.state.as_deref()
    }

    pub fn temp(&self) -> Option<&[u8]> {
        self.temp.as_deref()
    }

    pub fn journal(&self) -> &[u8] {
        &self.journal
    }

    /// Every state file that a save put in place, in order.
    pub fn saved(&self) -> &[Vec<u8>] {
        &self.saved
    }

    /// Counts a write. `Err` when the storage stops at it.
    fn write(&mut self) -> io::Result<()> {
        if self.stopped() {
            return Err(io::Error::other("the fake storage stopped"));
        }
        self.writes += 1;
        Ok(())
    }

    /// The first half of `bytes`, which a write that stops keeps.
    fn torn(bytes: &[u8]) -> &[u8] {
        &bytes[..bytes.len() / 2]
    }
}

impl Storage for FakeStorage {
    fn read_state(&mut self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.state.clone())
    }

    fn write_temp(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Err(error) = self.write() {
            self.temp = Some(Self::torn(bytes).to_vec());
            return Err(error);
        }
        self.temp = Some(bytes.to_vec());
        Ok(())
    }

    fn flush_temp(&mut self) -> io::Result<()> {
        self.write()
    }

    fn replace_state(&mut self) -> io::Result<()> {
        self.write()?;
        let temp = self
            .temp
            .take()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.saved.push(temp.clone());
        self.state = Some(temp);
        Ok(())
    }

    fn append_journal(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Err(error) = self.write() {
            self.journal.extend_from_slice(Self::torn(bytes));
            return Err(error);
        }
        self.journal.extend_from_slice(bytes);
        Ok(())
    }

    fn read_journal(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.journal.clone())
    }
}

/// A [`Secrets`] that answers from a table, and records each read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeSecrets {
    secrets: HashMap<SecretRef, Vec<u8>>,
    reads: Vec<(DeploymentId, NodeId, SecretRef)>,
}

impl FakeSecrets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the bytes that `secret` names.
    pub fn insert(&mut self, secret: SecretRef, bytes: Vec<u8>) -> &mut Self {
        self.secrets.insert(secret, bytes);
        self
    }

    /// Every secret that the engine read, in order.
    pub fn reads(&self) -> &[(DeploymentId, NodeId, SecretRef)] {
        &self.reads
    }
}

impl Secrets for FakeSecrets {
    fn read(
        &mut self,
        deployment: DeploymentId,
        node: NodeId,
        secret: &SecretRef,
    ) -> io::Result<Vec<u8>> {
        self.reads.push((deployment, node, secret.clone()));
        self.secrets
            .get(secret)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

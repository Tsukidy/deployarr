//! Fakes of the engine's traits, scripted by tests.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;

use deployarr_core::action::{ActionKind, ContentRef};
use deployarr_core::condition::{FileVersion, MsiProduct};
use deployarr_core::evaluate::{Probe, ProbeError, RegKey, RegValue, WmiError};
use deployarr_core::sequence::NodeId;
use deployarr_core::store::{Sensitivity, Value};
use deployarr_core::variable::VarName;
use time::OffsetDateTime;

use crate::content::ContentSource;
use crate::event::Severity;
use crate::executor::{ExecAction, ExecOutcome, Executor, StepVars};

/// The HRESULT of a missing file, which [`FakeProbe::modified`] returns.
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();

/// What the fake executor does for one run of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// The variables that the step sets before it returns, in order.
    pub set: Vec<(VarName, Value, Sensitivity)>,
    pub outcome: ExecOutcome,
}

impl Script {
    /// A run that sets nothing and ends with `outcome`.
    pub fn outcome(outcome: ExecOutcome) -> Self {
        Self {
            set: Vec::new(),
            outcome,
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
}

/// An [`Executor`] scripted per node.
///
/// Each run of a node takes the next [`Script`] queued for it. A node with no
/// script left succeeds and sets nothing. Each run of a node also logs the
/// lines that [`FakeExecutor::log`] gave it, after it sets its variables. The
/// executor records every call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeExecutor {
    scripts: BTreeMap<NodeId, VecDeque<Script>>,
    logs: BTreeMap<NodeId, Vec<(Severity, String)>>,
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
        self.calls.push(Call {
            node,
            kind: action.kind(),
            texts,
        });
        let script = self
            .scripts
            .get_mut(&node)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Script::outcome(ExecOutcome::Succeeded));
        for (name, value, sensitivity) in script.set {
            // A name that starts with `_` is refused, as the agent refuses it.
            let _ = vars.set(name, value, sensitivity);
        }
        for (severity, text) in self.logs.get(&node).into_iter().flatten() {
            vars.log(*severity, text.as_str());
        }
        script.outcome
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

//! The serde forms of a save: each finding of [`validate`], the answer that
//! the admin API gives to a save, and each sequence in its list. The server
//! writes them, and the web UI reads them, so both share these types.
//!
//! [`check`] runs the save check that the server runs: it parses the JSON
//! with [`AuthoredSequence::from_json`], checks it with [`validate`], and
//! refuses it when a finding is an error.
//!
//! [`CheckInputs`] holds what the check reads besides the JSON: the catalog,
//! the images, and the readiness defaults. The server serves the ones it
//! uses, and the web UI checks with them.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde::{Deserialize, Serialize};

use crate::action::ReadinessDefaults;
use crate::catalog::Catalog;
use crate::image::Images;
use crate::plan::{SaveIssue, Severity, validate};
use crate::sequence::{AuthoredSequence, NodeId, ParseError, TaskSequenceId};

/// The serde form of a [`SaveIssue`]: the node, its path as text, the
/// severity, and the message.
///
/// A [`SaveIssue`] serializes to this form. The form keeps the check as its
/// message, so a client shows it without the types of every rule.
///
/// ```json
/// {
///   "node": "00000000-0000-4000-8000-000000000003",
///   "path": "root.children[1]",
///   "severity": "error",
///   "message": "`apply_os_image` runs only with `run_in` `win_pe`, and this step has `full_os`"
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveFinding {
    pub node: NodeId,
    /// The node's path, written as [`crate::plan::NodePath`] writes it, such
    /// as `root.children[1].group.children[0]`.
    pub path: String,
    pub severity: Severity,
    /// The check's message, as [`crate::plan::SaveCheck`] writes it.
    pub message: String,
}

impl From<&SaveIssue> for SaveFinding {
    fn from(issue: &SaveIssue) -> Self {
        Self {
            node: issue.node,
            path: issue.path.to_string(),
            severity: issue.severity(),
            message: issue.check.to_string(),
        }
    }
}

/// The admin API's answer to a save.
///
/// It is externally tagged, like the task sequence JSON:
///
/// - `{"saved": {"id": "W11-PRO-STD", "version": 3, "findings": [...]}}`
/// - `{"refused": {"findings": [...]}}`
/// - `{"unreadable": {"path": "root.children[0].step.run_in", "message": "..."}}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SaveAnswer {
    /// The server stored the sequence as this new version. `findings` holds
    /// the warnings, in document order.
    Saved {
        id: TaskSequenceId,
        version: u32,
        findings: Vec<SaveFinding>,
    },
    /// At least one finding is an error, so the server stored nothing.
    /// `findings` holds every finding, warnings included, in document order.
    Refused { findings: Vec<SaveFinding> },
    /// The JSON does not parse as a task sequence, so the server stored
    /// nothing.
    Unreadable(ParseError),
}

/// A sequence in the list that the admin API gives.
///
/// ```json
/// {"id": "W11-PRO-STD", "name": "Windows 11 Pro", "latest_version": 3}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceSummary {
    pub id: TaskSequenceId,
    /// The name in the latest version.
    pub name: String,
    /// The latest version. Every version from 1 to this one is stored.
    pub latest_version: u32,
}

/// What the save check reads besides the JSON: the add-on catalog, the
/// images, and the readiness defaults. The server's save check takes them from
/// one source, the admin API serves them, and the web UI's editor checks with
/// the ones it reads. Planning takes the same readiness defaults.
///
/// It is written as `{"catalog": {...}, "images": {"<image>": {...}},
/// "readiness": {...}}`. `Default` gives an empty catalog, no images, and
/// [`ReadinessDefaults::default`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckInputs {
    pub catalog: Catalog,
    pub images: Images,
    pub readiness: ReadinessDefaults,
}

/// A sequence that passed [`check`], with its warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub sequence: AuthoredSequence,
    /// The warnings, in document order.
    pub warnings: Vec<SaveFinding>,
}

/// Parses `json` and checks it with [`validate`]. Pure.
///
/// # Errors
///
/// [`SaveAnswer::Unreadable`] when the JSON does not parse, and
/// [`SaveAnswer::Refused`] with every finding when one is an error.
pub fn check(
    json: &str,
    catalog: &Catalog,
    images: &Images,
    readiness: &ReadinessDefaults,
) -> Result<Checked, SaveAnswer> {
    let sequence = AuthoredSequence::from_json(json).map_err(SaveAnswer::Unreadable)?;
    let issues = validate(&sequence, catalog, images, readiness);
    let findings: Vec<SaveFinding> = issues.iter().map(SaveFinding::from).collect();
    if issues
        .iter()
        .any(|issue| issue.severity() == Severity::Error)
    {
        return Err(SaveAnswer::Refused { findings });
    }
    Ok(Checked {
        sequence,
        warnings: findings,
    })
}

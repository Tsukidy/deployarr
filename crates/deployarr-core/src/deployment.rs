//! A deployment's ID, which the server, the agent API, and the engine's state
//! file share.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A deployment's stable ID.
///
/// It is written as the UUID's hyphenated text in lower case. It reads only
/// the GUID forms of a task sequence: 32 hex digits in groups of 8-4-4-4-12,
/// in any letter case, with or without one pair of braces. See
/// `docs/architecture/core-data-shapes.md#json-format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeploymentId(#[serde(deserialize_with = "crate::guid::deserialize")] pub Uuid);

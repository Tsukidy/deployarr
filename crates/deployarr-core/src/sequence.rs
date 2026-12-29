use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, DeserializeOwned, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::action::Action;
use crate::condition::Condition;
use crate::program::Author;
use crate::store::Vars;
use crate::substitution::SubstituteError;
use crate::validated_string::validated_string;
use crate::variable::{SettableVarName, VarAssignment, VarName};

pub const SCHEMA_VERSION: u32 = 1;

/// A task sequence whose steps hold actions of type `A`.
///
/// An admin edits an [`AuthoredSequence`], and the server stores it.
/// [`crate::plan::plan`] turns it into the program that the agent runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSequence<A> {
    pub id: TaskSequenceId,
    pub version: u32,
    pub name: String,
    pub default_vars: DefaultVars,
    pub root: Group<A>,
}

/// What an admin edits and the server stores. A step can hold a step from an
/// add-on or a join slot.
pub type AuthoredSequence = TaskSequence<Action>;

impl<A: DeserializeOwned> TaskSequence<A> {
    pub fn from_json(json: &str) -> Result<Self, ParseError> {
        let mut deserializer = serde_json::Deserializer::from_str(json);
        let sequence =
            serde_path_to_error::deserialize(&mut deserializer).map_err(|error| ParseError {
                path: error.path().to_string(),
                message: error.inner().to_string(),
            })?;
        deserializer.end().map_err(|error| ParseError {
            path: ".".to_owned(),
            message: error.to_string(),
        })?;
        Ok(sequence)
    }
}

/// Why a task sequence's JSON does not parse. It is written as
/// `{"path": "...", "message": "..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParseError {
    path: String,
    message: String,
}

impl ParseError {
    /// The field that failed, such as `root.children[2].step.action.run_command.exit`.
    /// It is `.` when the document itself is at fault.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Why the field failed.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { path, message } = self;
        write!(f, "{path}: {message}")
    }
}

impl core::error::Error for ParseError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<A> {
    schema_version: SchemaVersion,
    id: TaskSequenceId,
    version: u32,
    name: String,
    default_vars: DefaultVars,
    root: Group<A>,
}

/// A task sequence's variable defaults. No two entries name the same
/// variable, in any case.
///
/// It is written as a JSON array of entries. When two entries name one
/// variable, the parse error path names the second entry's name, such as
/// `default_vars[1].name`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultVars(Vec<VarAssignment>);

impl DefaultVars {
    /// Fails at the first entry whose name an earlier entry already holds.
    pub fn new(defaults: Vec<VarAssignment>) -> Result<Self, DefaultVarsError> {
        let mut seen = SeenNames::default();
        for (index, default) in defaults.iter().enumerate() {
            if let Some(first) = seen.find(&default.name) {
                return Err(DefaultVarsError {
                    first,
                    second: index,
                    name: defaults[first].name.clone(),
                });
            }
            seen.insert(&default.name, index);
        }
        Ok(Self(defaults))
    }

    pub fn as_slice(&self) -> &[VarAssignment] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<VarAssignment> {
        self.0
    }

    /// Applies the defaults to `vars` as the server does, after the facts,
    /// rules, lookup matches, and prompt answers have filled them.
    ///
    /// It takes the entries in list order. For each one it substitutes the
    /// template against `vars` as they stand at that point, so a template
    /// reads a variable that an earlier entry filled. Then it calls
    /// [`Vars::apply_default`], which fills the variable only when it is unset
    /// or empty and not a gathered fact, and records [`Source::SequenceDefault`](crate::store::Source::SequenceDefault)
    /// as its source.
    ///
    /// No name falls back to a process environment, because the server's
    /// environment is not the PC's and can hold server settings. A name that
    /// `vars` does not hold is undefined, and so is a name that is not a valid
    /// variable name, such as `ProgramFiles(x86)`.
    ///
    /// # Errors
    ///
    /// An entry whose template names an undefined variable, has a `%` with no
    /// closing `%`, or names a list fails the whole call, also when its
    /// variable is already set. The call then leaves `vars` as it found them.
    /// The error names the entry's index and the kind of error, and holds no
    /// variable's value.
    pub fn apply(&self, vars: &mut Vars) -> Result<(), ApplyDefaultError> {
        let mut applied = vars.clone();
        for (index, default) in self.0.iter().enumerate() {
            let value = default
                .value
                .substitute(&applied, Author::Admin, |_| None)
                .map_err(|error| ApplyDefaultError {
                    index,
                    kind: ApplyDefaultErrorKind::of(error),
                })?;
            applied
                .apply_default(default.name.clone().into(), value)
                .expect("a `SettableVarName` does not start with `_`");
        }
        *vars = applied;
        Ok(())
    }
}

/// An entry of `default_vars` whose template could not be substituted.
///
/// No field holds a variable's value, so the error cannot leak a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyDefaultError {
    /// The entry's index in `default_vars`.
    pub index: usize,
    pub kind: ApplyDefaultErrorKind,
}

impl fmt::Display for ApplyDefaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { index, kind } = self;
        write!(f, "default_vars[{index}]: {kind}")
    }
}

impl core::error::Error for ApplyDefaultError {}

/// Why the template of an entry of `default_vars` could not be substituted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyDefaultErrorKind {
    /// The `%` at this byte offset of the template has no closing `%`.
    Unterminated { offset: usize },
    /// No variable defines this name at this point. The text is the name as
    /// the template writes it.
    Undefined { name: String },
    /// This variable holds a list.
    List { name: VarName },
}

impl ApplyDefaultErrorKind {
    fn of(error: SubstituteError) -> Self {
        match error {
            SubstituteError::Unterminated { offset } => Self::Unterminated { offset },
            SubstituteError::Undefined { name } => Self::Undefined { name },
            SubstituteError::List { name } => Self::List { name },
            SubstituteError::HostSecret { .. } => {
                unreachable!("a template that the admin wrote reads every variable")
            }
        }
    }
}

impl fmt::Display for ApplyDefaultErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unterminated { offset } => write!(
                f,
                "the `%` at byte {offset} has no closing `%`. Write `%%` for a literal `%`"
            ),
            Self::Undefined { name } => write!(
                f,
                "`%{name}%` names no variable that is set at this point, and a sequence default does not read the server's environment"
            ),
            Self::List { name } => write!(
                f,
                "`%{name}%` names a list, and a list cannot be substituted into text"
            ),
        }
    }
}

impl TryFrom<Vec<VarAssignment>> for DefaultVars {
    type Error = DefaultVarsError;

    fn try_from(defaults: Vec<VarAssignment>) -> Result<Self, Self::Error> {
        Self::new(defaults)
    }
}

impl<'a> IntoIterator for &'a DefaultVars {
    type Item = &'a VarAssignment;
    type IntoIter = core::slice::Iter<'a, VarAssignment>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Two entries of `default_vars` name the same variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultVarsError {
    /// The index of the earlier entry.
    pub first: usize,
    /// The index of the later entry. A parse error path names this entry.
    pub second: usize,
    /// The earlier entry's name, as its author wrote it.
    pub name: SettableVarName,
}

impl fmt::Display for DefaultVarsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { first, name, .. } = self;
        write!(
            f,
            "default_vars[{first}] already names this variable, as `{name}`, and variable names ignore case"
        )
    }
}

impl core::error::Error for DefaultVarsError {}

/// The names of the defaults read so far, each with its index. The key is the
/// name in lower case. A `VarName` holds only ASCII, so two names are equal
/// exactly when their keys are. A lookup is a tree search, so a long list
/// cannot make the check quadratic.
#[derive(Default)]
struct SeenNames(BTreeMap<String, usize>);

impl SeenNames {
    /// The index of the earlier default that holds `name`, if one does.
    fn find(&self, name: &SettableVarName) -> Option<usize> {
        self.0.get(&Self::key(name)).copied()
    }

    fn insert(&mut self, name: &SettableVarName, index: usize) {
        self.0.insert(Self::key(name), index);
    }

    fn key(name: &SettableVarName) -> String {
        name.as_str().to_ascii_lowercase()
    }
}

impl Serialize for DefaultVars {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DefaultVars {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(DefaultVarsVisitor).map(Self)
    }
}

struct DefaultVarsVisitor;

impl<'de> Visitor<'de> for DefaultVarsVisitor {
    type Value = Vec<VarAssignment>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of variable defaults")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut defaults = Vec::new();
        let mut seen = SeenNames::default();
        while let Some(default) = seq.next_element_seed(DefaultVar {
            earlier: &defaults,
            seen: &seen,
        })? {
            seen.insert(&default.name, defaults.len());
            defaults.push(default);
        }
        Ok(defaults)
    }
}

/// One entry of `default_vars`, read with the entries before it. `seen` holds
/// the names in `earlier`.
struct DefaultVar<'a> {
    earlier: &'a [VarAssignment],
    seen: &'a SeenNames,
}

const DEFAULT_VAR_FIELDS: &[&str] = &["name", "value"];

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum DefaultVarField {
    Name,
    Value,
}

impl<'de> DeserializeSeed<'de> for DefaultVar<'_> {
    type Value = VarAssignment;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_struct("VarAssignment", DEFAULT_VAR_FIELDS, self)
    }
}

impl<'de> Visitor<'de> for DefaultVar<'_> {
    type Value = VarAssignment;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a variable default, an object with `name` and `value`")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut name = None;
        let mut value = None;
        while let Some(field) = map.next_key()? {
            match field {
                DefaultVarField::Name => {
                    if name.is_some() {
                        return Err(de::Error::duplicate_field("name"));
                    }
                    name = Some(map.next_value_seed(UniqueName {
                        earlier: self.earlier,
                        seen: self.seen,
                    })?);
                }
                DefaultVarField::Value => {
                    if value.is_some() {
                        return Err(de::Error::duplicate_field("value"));
                    }
                    value = Some(map.next_value()?);
                }
            }
        }
        Ok(VarAssignment {
            name: name.ok_or_else(|| de::Error::missing_field("name"))?,
            value: value.ok_or_else(|| de::Error::missing_field("value"))?,
        })
    }
}

/// A default's name, which must differ from every earlier default's name.
struct UniqueName<'a> {
    earlier: &'a [VarAssignment],
    seen: &'a SeenNames,
}

impl<'de> DeserializeSeed<'de> for UniqueName<'_> {
    type Value = SettableVarName;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        let name = SettableVarName::deserialize(deserializer)?;
        match self.seen.find(&name) {
            Some(first) => Err(de::Error::custom(DefaultVarsError {
                first,
                second: self.earlier.len(),
                name: self.earlier[first].name.clone(),
            })),
            None => Ok(name),
        }
    }
}

#[derive(Serialize)]
struct DocumentRef<'a, A> {
    schema_version: SchemaVersion,
    id: &'a TaskSequenceId,
    version: u32,
    name: &'a str,
    default_vars: &'a DefaultVars,
    root: &'a Group<A>,
}

impl<'de, A: Deserialize<'de>> Deserialize<'de> for TaskSequence<A> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Document {
            schema_version: SchemaVersion,
            id,
            version,
            name,
            default_vars,
            root,
        } = Document::<A>::deserialize(deserializer)?;
        Ok(Self {
            id,
            version,
            name,
            default_vars,
            root,
        })
    }
}

impl<A: Serialize> Serialize for TaskSequence<A> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            id,
            version,
            name,
            default_vars,
            root,
        } = self;
        DocumentRef {
            schema_version: SchemaVersion,
            id,
            version: *version,
            name,
            default_vars,
            root,
        }
        .serialize(serializer)
    }
}

struct SchemaVersion;

impl<'de> Deserialize<'de> for SchemaVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let found = u32::deserialize(deserializer)?;
        if found == SCHEMA_VERSION {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom(format_args!(
                "this build reads schema version {SCHEMA_VERSION}, and the document has {found}"
            )))
        }
    }
}

impl Serialize for SchemaVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(SCHEMA_VERSION)
    }
}

validated_string! {
    /// A task sequence ID, such as `W11-PRO-STD`: one or more of `A` to `Z`,
    /// digits, `_`, or `-`.
    #[derive(PartialEq, Eq, Hash)]
    TaskSequenceId, TaskSequenceIdError, check_task_sequence_id
}

fn check_task_sequence_id(text: &str) -> Result<(), TaskSequenceIdError> {
    if text.is_empty() {
        return Err(TaskSequenceIdError::Empty);
    }
    match text
        .chars()
        .find(|c| !(c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '-')))
    {
        Some(found) => Err(TaskSequenceIdError::InvalidChar { found }),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskSequenceIdError {
    Empty,
    InvalidChar { found: char },
}

impl fmt::Display for TaskSequenceIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a task sequence ID must not be empty"),
            Self::InvalidChar { found } => write!(
                f,
                "a task sequence ID holds only upper-case ASCII letters, digits, `_`, and `-`, not {found:?}"
            ),
        }
    }
}

impl core::error::Error for TaskSequenceIdError {}

/// A node's stable ID. It survives a rename or a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(#[serde(deserialize_with = "crate::guid::deserialize")] pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node<A> {
    Group(Group<A>),
    Step(Step<A>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeMeta {
    pub id: NodeId,
    pub name: String,
    pub enabled: bool,
    pub continue_on_error: bool,
    pub condition: Option<Condition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group<A> {
    pub meta: NodeMeta,
    pub children: Vec<Node<A>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step<A> {
    pub meta: NodeMeta,
    pub run_in: RunIn,
    pub action: A,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunIn {
    WinPe,
    FullOs,
    Either,
}

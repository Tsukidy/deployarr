//! The variable store that a deployment's steps read and set.
//!
//! The store holds each variable's value, whether it is secret, and where the
//! value came from. It does not persist itself. The engine saves it with the
//! rest of the run state, through `Serialize` and `Deserialize`. See
//! [`Vars`].

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::lookup::Resolver;
use crate::program::Author;
use crate::sequence::NodeId;
use crate::variable::VarName;

mod redaction;

pub use redaction::Redactor;

/// A variable's value.
///
/// It is written as `{"scalar": "text"}` or `{"list": ["a", "b"]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    Scalar(String),
    /// A real list, where MDT numbers variables such as `Applications001`.
    List(Vec<String>),
}

impl Value {
    /// Whether the value is an empty scalar or a list with no items.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Scalar(text) => text.is_empty(),
            Self::List(items) => items.is_empty(),
        }
    }

    /// The scalar as a one-item slice, or the list's items.
    fn texts(&self) -> &[String] {
        match self {
            Self::Scalar(text) => core::slice::from_ref(text),
            Self::List(items) => items,
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Scalar(text.into())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Scalar(text)
    }
}

impl From<Vec<String>> for Value {
    fn from(items: Vec<String>) -> Self {
        Self::List(items)
    }
}

/// Whether a value must stay out of logs and events.
///
/// It is written as `"plain"` or `"secret"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensitivity {
    Plain,
    /// The value never reaches a log line or an event. See [`Vars::redactor`].
    Secret,
}

/// Where a variable's value came from. The UI shows it as a trace for each
/// deployment.
///
/// It is written in serde's externally tagged form, such as `"rule"`,
/// `{"lookup": "pre_staged"}`, or `{"step": "<node ID>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A fact the agent gathered from the machine, such as its serial number.
    Fact,
    /// A rule.
    Rule,
    /// A lookup chain match: a pre-staged record, or a row that a resolver
    /// returned.
    ///
    /// It names the resolver that supplied the value. For an add-on resolver,
    /// the [`AddOnRef`](crate::addon::AddOnRef) names the add-on and the
    /// resolver's kind within it.
    Lookup(Resolver),
    /// A technician's answer to a prompt.
    Prompt,
    /// A step, through `SetVariable` or `deployarr-agent var set`.
    Step(NodeId),
    /// The task sequence's `default_vars`, through [`Vars::apply_default`].
    SequenceDefault,
    /// The agent's own bookkeeping, through [`Vars::set_by_agent`].
    Agent,
    /// The server itself, such as the local admin account of a `ReadyToUse`
    /// deployment.
    Server,
}

/// A [`Source`] that [`Vars::set`] accepts.
///
/// It leaves out [`Source::SequenceDefault`] and [`Source::Agent`]. A sequence
/// default goes through [`Vars::apply_default`], which keeps a value that is
/// already set. The agent writes through [`Vars::set_by_agent`]. So the trace
/// cannot record a default that replaced a set value, or an agent write that
/// the agent did not make.
///
/// ```
/// use deployarr_core::store::{Sensitivity, SetSource, Vars};
///
/// let mut vars = Vars::new();
/// vars.set("TimeZone".parse()?, "UTC", Sensitivity::Plain, SetSource::Rule)?;
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
///
/// The compiler rejects the two other sources:
///
/// ```compile_fail,E0308
/// use deployarr_core::store::{Sensitivity, Source, Vars};
///
/// let mut vars = Vars::new();
/// vars.set("TimeZone".parse()?, "UTC", Sensitivity::Plain, Source::SequenceDefault)?;
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
///
/// ```compile_fail,E0308
/// use deployarr_core::store::{Sensitivity, Source, Vars};
///
/// let mut vars = Vars::new();
/// vars.set("TimeZone".parse()?, "UTC", Sensitivity::Plain, Source::Agent)?;
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SetSource {
    /// See [`Source::Fact`].
    Fact,
    /// See [`Source::Rule`].
    Rule,
    /// See [`Source::Lookup`].
    Lookup(Resolver),
    /// See [`Source::Prompt`].
    Prompt,
    /// See [`Source::Step`].
    Step(NodeId),
    /// See [`Source::Server`].
    Server,
}

impl From<SetSource> for Source {
    fn from(source: SetSource) -> Self {
        match source {
            SetSource::Fact => Self::Fact,
            SetSource::Rule => Self::Rule,
            SetSource::Lookup(resolver) => Self::Lookup(resolver),
            SetSource::Prompt => Self::Prompt,
            SetSource::Step(node) => Self::Step(node),
            SetSource::Server => Self::Server,
        }
    }
}

/// One variable in the store.
///
/// Its `Debug` output leaves out a secret value. Its saved form, an object
/// with the fields below, holds a secret value as it is, so that a loaded
/// store still knows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Var {
    name: VarName,
    value: Value,
    sensitivity: Sensitivity,
    source: Source,
}

impl Var {
    /// The name as the latest write spelled it.
    pub fn name(&self) -> &VarName {
        &self.name
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn is_secret(&self) -> bool {
        self.sensitivity == Sensitivity::Secret
    }

    /// Whether the variable is a secret that the host holds: a secret whose
    /// latest write did not come from a step.
    ///
    /// A secret from a fact, a rule, a lookup match, a prompt, a sequence
    /// default, the agent, or the server is host-held, whatever resolver or
    /// add-on gave it. A secret that a step set, as a `ServerCall` answer or with
    /// `deployarr-agent var set --secret`, is not, because add-on code or the
    /// step's process made the value and already holds it. A step that sets a
    /// host-held secret again leaves a secret that holds the step's own
    /// value, so it is no longer host-held.
    ///
    /// The answer reads only the sensitivity and the source, which a saved
    /// store keeps, so a loaded store gives the same answer. See
    /// [`Vars::read`].
    pub fn is_host_held(&self) -> bool {
        self.is_secret() && !matches!(self.source, Source::Step(_))
    }

    /// Where the latest write came from.
    pub fn source(&self) -> &Source {
        &self.source
    }
}

impl fmt::Debug for Var {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Var");
        debug.field("name", &self.name);
        match self.sensitivity {
            Sensitivity::Plain => debug.field("value", &self.value),
            Sensitivity::Secret => debug.field("value", &format_args!("<secret>")),
        };
        debug
            .field("sensitivity", &self.sensitivity)
            .field("source", &self.source)
            .finish()
    }
}

/// A deployment's task sequence variables.
///
/// Names are case-insensitive, by the same rule as [`VarName`]'s equality.
/// Names that start with `_` belong to the agent. Facts, rules, lookups,
/// prompts, steps, and sequence defaults can read them but not set them. Only
/// [`Vars::set_by_agent`] can.
///
/// The store also keeps every value that a secret variable has held, so its
/// [`Redactor`] still masks a secret after a write replaces it.
///
/// The engine saves the store with the rest of the run state, through
/// `Serialize` and `Deserialize`. It is written as an object with two fields.
/// `vars` lists every variable in name order, each with its value, whether it
/// is secret, and its source. `retired_secrets` lists the values that secret
/// variables held before. Both hold secret values as they are, so a loaded
/// store's [`Redactor`] masks the same text as the saved store's. Loading
/// fails when two variables have the same name in any case, or when a retired
/// secret is empty, because the store never holds either.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars {
    vars: BTreeMap<Key, Var>,
    retired: RetiredSecrets,
}

/// The saved form of [`Vars`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedVars {
    vars: Vec<Var>,
    retired_secrets: Vec<String>,
}

#[derive(Serialize)]
struct SavedVarsRef<'a> {
    vars: Vec<&'a Var>,
    retired_secrets: &'a BTreeSet<String>,
}

impl Serialize for Vars {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SavedVarsRef {
            vars: self.vars.values().collect(),
            retired_secrets: &self.retired.0,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Vars {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        let SavedVars {
            vars: saved,
            retired_secrets,
        } = SavedVars::deserialize(deserializer)?;
        let mut vars = BTreeMap::new();
        for var in saved {
            let name = var.name.clone();
            if vars.insert(Key::of(&name), var).is_some() {
                return Err(D::Error::custom(format_args!(
                    "the store holds two variables named `{name}`, in any case"
                )));
            }
        }
        let mut retired = BTreeSet::new();
        for (index, secret) in retired_secrets.into_iter().enumerate() {
            if secret.is_empty() {
                return Err(D::Error::custom(format_args!(
                    "retired secret {index} is empty, and the store keeps only non-empty ones"
                )));
            }
            retired.insert(secret);
        }
        Ok(Self {
            vars,
            retired: RetiredSecrets(retired),
        })
    }
}

impl Vars {
    pub fn new() -> Self {
        Self::default()
    }

    /// The variable `name`, whatever it holds. A step reads through
    /// [`Vars::read`] instead.
    pub fn get(&self, name: &VarName) -> Option<&Var> {
        self.vars.get(&Key::of(name))
    }

    /// The variable `name`, as a step that `author` wrote reads it.
    ///
    /// # Errors
    ///
    /// A [`HostSecretError`] when an add-on wrote the step and the variable
    /// is a secret that the host holds. See [`Var::is_host_held`]. A step
    /// that the admin wrote reads every variable.
    pub fn read(&self, name: &VarName, author: Author) -> Result<Option<&Var>, HostSecretError> {
        match self.get(name) {
            Some(var) if author == Author::AddOn && var.is_host_held() => Err(HostSecretError {
                name: var.name.clone(),
            }),
            var => Ok(var),
        }
    }

    /// Every variable, in name order without regard to case.
    pub fn iter(&self) -> impl Iterator<Item = &Var> {
        self.vars.values()
    }

    /// Sets a variable, replacing any value it had.
    ///
    /// A secret variable stays secret, whatever `sensitivity` says.
    /// `source` cannot be a sequence default or the agent. See
    /// [`SetSource`].
    ///
    /// # Errors
    ///
    /// A name that starts with `_` belongs to the agent. The store refuses it
    /// and keeps the old value.
    pub fn set(
        &mut self,
        name: VarName,
        value: impl Into<Value>,
        sensitivity: Sensitivity,
        source: SetSource,
    ) -> Result<(), ReadOnlyError> {
        refuse_agent_name(&name)?;
        self.write(name, value.into(), sensitivity, source.into());
        Ok(())
    }

    /// Sets a variable for the agent. This is the only way to set a name that
    /// starts with `_`. The value's source is [`Source::Agent`].
    pub fn set_by_agent(
        &mut self,
        name: VarName,
        value: impl Into<Value>,
        sensitivity: Sensitivity,
    ) {
        self.write(name, value.into(), sensitivity, Source::Agent);
    }

    /// Applies one of the task sequence's `default_vars`.
    ///
    /// A value that is already set beats the default. An empty value counts as
    /// not set, so the default fills it, unless the value is a gathered fact.
    /// An empty fact says something about the PC, such as that it has no
    /// hypervisor. Returns whether the default filled the variable.
    ///
    /// # Errors
    ///
    /// A name that starts with `_` belongs to the agent, so a default cannot
    /// set it.
    pub fn apply_default(
        &mut self,
        name: VarName,
        value: impl Into<Value>,
    ) -> Result<bool, ReadOnlyError> {
        refuse_agent_name(&name)?;
        if self
            .get(&name)
            .is_some_and(|var| !var.value.is_empty() || var.source == Source::Fact)
        {
            return Ok(false);
        }
        self.write(
            name,
            value.into(),
            Sensitivity::Plain,
            Source::SequenceDefault,
        );
        Ok(true)
    }

    /// A [`Redactor`] that masks the value of every secret variable, and each
    /// item of a secret list.
    ///
    /// It also masks every value that a secret variable held before a later
    /// write replaced or emptied it. A step can copy a secret into a plain
    /// variable through `%Name%`, and that copy outlives the secret's change.
    pub fn redactor(&self) -> Redactor {
        Redactor::new(
            self.vars
                .values()
                .filter(|var| var.is_secret())
                .flat_map(|var| var.value.texts())
                .chain(&self.retired.0)
                .map(String::as_str),
        )
    }

    fn write(&mut self, name: VarName, value: Value, sensitivity: Sensitivity, source: Source) {
        let key = Key::of(&name);
        let sensitivity = match self.vars.get(&key) {
            Some(old) if old.is_secret() => Sensitivity::Secret,
            _ => sensitivity,
        };
        let replaced = self.vars.insert(
            key,
            Var {
                name,
                value,
                sensitivity,
                source,
            },
        );
        if let Some(old) = replaced.filter(Var::is_secret) {
            self.retired.keep(&old.value);
        }
    }
}

/// Every non-empty value that a secret variable held before a write replaced
/// it. Its `Debug` output shows how many it holds, not what they are.
#[derive(Clone, Default, PartialEq, Eq)]
struct RetiredSecrets(BTreeSet<String>);

impl RetiredSecrets {
    fn keep(&mut self, value: &Value) {
        let texts = value.texts().iter().filter(|text| !text.is_empty());
        self.0.extend(texts.cloned());
    }
}

impl fmt::Debug for RetiredSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RetiredSecrets")
            .field("count", &self.0.len())
            .finish()
    }
}

/// A variable name folded to lower case.
///
/// [`VarName`] holds only ASCII and compares with `eq_ignore_ascii_case`, so
/// two names are equal exactly when their keys are.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key(String);

impl Key {
    fn of(name: &VarName) -> Self {
        Self(name.as_str().to_ascii_lowercase())
    }
}

fn refuse_agent_name(name: &VarName) -> Result<(), ReadOnlyError> {
    if name.as_str().starts_with('_') {
        Err(ReadOnlyError { name: name.clone() })
    } else {
        Ok(())
    }
}

/// A step that an add-on wrote tried to read a secret that the host holds.
///
/// It names the variable and holds no part of its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSecretError {
    name: VarName,
}

impl HostSecretError {
    pub fn name(&self) -> &VarName {
        &self.name
    }
}

impl fmt::Display for HostSecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is a secret that the host holds, and a step from an add-on's expansion cannot read it",
            self.name
        )
    }
}

impl core::error::Error for HostSecretError {}

/// A write to a name that starts with `_` from anything but the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyError {
    name: VarName,
}

impl ReadOnlyError {
    pub fn name(&self) -> &VarName {
        &self.name
    }
}

impl fmt::Display for ReadOnlyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "only the agent can set `{}`, because a name that starts with `_` belongs to the agent",
            self.name
        )
    }
}

impl core::error::Error for ReadOnlyError {}

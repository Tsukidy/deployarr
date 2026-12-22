//! `%Name%` substitution in a [`Template`].

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::program::Author;
use crate::store::{Value, Var, Vars};
use crate::template::Template;
use crate::variable::VarName;

impl Template {
    /// Replaces each `%Name%` with a value, and each `%%` with `%`.
    ///
    /// One pass reads the text from left to right. It never scans a value it
    /// inserted, so a value that holds `%Name%` or `%%` comes out exactly as
    /// stored, and no value can make substitution loop.
    ///
    /// A name is everything between one `%` and the next. A variable in
    /// `vars` answers for it first. A name that `vars` does not hold goes to
    /// `env`, which answers for the process environment, as MDT does. A name
    /// that is not a valid [`VarName`], such as `ProgramFiles(x86)`, goes
    /// straight to `env`. It can hold any character but `%`, including `=`
    /// and NUL, so `env` must answer `None` for a name it cannot look up.
    ///
    /// An empty variable is defined, so it substitutes as empty text and does
    /// not fall back to `env`.
    ///
    /// `author` wrote the step that the template belongs to. For
    /// [`Author::AddOn`], a name that `vars` holds as a secret that the host
    /// holds fails, and does not fall back to `env`. See
    /// [`Vars::read`].
    ///
    /// # Errors
    ///
    /// - [`SubstituteError::Unterminated`] when a `%` has no closing `%`.
    /// - [`SubstituteError::Undefined`] when neither `vars` nor `env` defines
    ///   a name.
    /// - [`SubstituteError::List`] when a name holds a list, which has no one
    ///   text form.
    /// - [`SubstituteError::HostSecret`] when an add-on wrote the step and a
    ///   name holds a secret that the host holds.
    pub fn substitute<F>(
        &self,
        vars: &Vars,
        author: Author,
        mut env: F,
    ) -> Result<String, SubstituteError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let text = self.as_str();
        let mut substituted = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('%') {
            substituted.push_str(&rest[..open]);
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('%') else {
                return Err(SubstituteError::Unterminated {
                    offset: text.len() - rest.len() + open,
                });
            };
            let name = &after_open[..close];
            if name.is_empty() {
                substituted.push('%');
            } else if let Some(var) = read(vars, name, author)? {
                match var.value() {
                    Value::Scalar(value) => substituted.push_str(value),
                    Value::List(_) => {
                        return Err(SubstituteError::List {
                            name: var.name().clone(),
                        });
                    }
                }
            } else if let Some(value) = env(name) {
                substituted.push_str(&value);
            } else {
                return Err(SubstituteError::Undefined {
                    name: name.to_owned(),
                });
            }
            rest = &after_open[close + 1..];
        }
        substituted.push_str(rest);
        Ok(substituted)
    }
}

/// The variable that `name` names, as a step that `author` wrote reads it.
/// `None` when `name` is not a valid [`VarName`] or `vars` does not hold it.
fn read<'v>(
    vars: &'v Vars,
    name: &str,
    author: Author,
) -> Result<Option<&'v Var>, SubstituteError> {
    let Ok(name) = name.parse::<VarName>() else {
        return Ok(None);
    };
    vars.read(&name, author)
        .map_err(|error| SubstituteError::HostSecret {
            name: error.name().clone(),
        })
}

/// Why a [`Template`] could not be substituted.
///
/// No variant holds a value, so an error message cannot leak a secret.
///
/// The engine saves it in the run state, as the result of the step that it
/// failed. It is written in serde's externally tagged form, such as
/// `{"undefined": {"name": "OSDComputerName"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SubstituteError {
    /// The `%` at this byte offset has no closing `%`.
    Unterminated { offset: usize },
    /// Neither the variables nor the process environment define this name.
    Undefined { name: String },
    /// This variable holds a list.
    List { name: VarName },
    /// This variable is a secret that the host holds, and an add-on wrote
    /// the step.
    HostSecret { name: VarName },
}

impl fmt::Display for SubstituteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unterminated { offset } => write!(
                f,
                "the `%` at byte {offset} has no closing `%`. Write `%%` for a literal `%`"
            ),
            Self::Undefined { name } => write!(
                f,
                "`%{name}%` names neither a task sequence variable nor an environment variable"
            ),
            Self::List { name } => write!(
                f,
                "`%{name}%` names a list, and a list cannot be substituted into text"
            ),
            Self::HostSecret { name } => write!(
                f,
                "`%{name}%` names a secret that the host holds, and a step from an add-on's expansion cannot read it"
            ),
        }
    }
}

impl core::error::Error for SubstituteError {}

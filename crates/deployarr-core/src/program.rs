//! The flat program that the agent runs. Only [`crate::plan::plan`] builds
//! one, from an authored task sequence and the expansions of its add-on steps
//! and join slots. A program saved with the run state loads again only when
//! it passes the checks that [`Program`] describes.

use alloc::vec::Vec;
use core::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::action::BuiltinAction;
use crate::condition::Condition;
use crate::sequence::{NodeId, RunIn, TaskSequenceId};

/// A task sequence compiled into a flat list of instructions.
///
/// Only [`crate::plan::plan`] builds one. Every jump in it lands after the
/// instruction that holds it and no later than [`Program::end`], so a run only
/// moves forward and cannot loop.
///
/// The engine saves a program with the rest of the run state, through
/// `Serialize` and `Deserialize`. It is written as an object with the fields
/// `sequence_id`, `sequence_version`, and `instrs`. Loading checks the jumps,
/// and a saved program with a jump that breaks the rule above fails to load.
/// Loading also fails when an [`Instr::Enter`] has [`OnError::Continue`],
/// which `plan` never builds. Each error names the instruction that breaks
/// the rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    source: (TaskSequenceId, u32),
    instrs: Vec<Instr>,
}

impl Program {
    pub(crate) fn new(source: (TaskSequenceId, u32), instrs: Vec<Instr>) -> Self {
        Self { source, instrs }
    }

    /// The ID and version of the task sequence that the program comes from.
    pub fn source(&self) -> &(TaskSequenceId, u32) {
        &self.source
    }

    pub fn instrs(&self) -> &[Instr] {
        &self.instrs
    }

    /// The program counter just past the last instruction. A run that reaches
    /// it is done.
    pub fn end(&self) -> Pc {
        Pc(self.instrs.len())
    }
}

/// The saved form of a [`Program`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedProgram {
    sequence_id: TaskSequenceId,
    sequence_version: u32,
    instrs: Vec<Instr>,
}

#[derive(Serialize)]
struct SavedProgramRef<'a> {
    sequence_id: &'a TaskSequenceId,
    sequence_version: u32,
    instrs: &'a [Instr],
}

impl Serialize for Program {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            source: (id, version),
            instrs,
        } = self;
        SavedProgramRef {
            sequence_id: id,
            sequence_version: *version,
            instrs,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Program {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let SavedProgram {
            sequence_id,
            sequence_version,
            instrs,
        } = SavedProgram::deserialize(deserializer)?;
        let program = Self::new((sequence_id, sequence_version), instrs);
        program.check().map_err(serde::de::Error::custom)?;
        Ok(program)
    }
}

impl Program {
    /// Checks the rules in the type's doc comment: every jump lands after the
    /// instruction that holds it and no later than [`Program::end`], and no
    /// [`Instr::Enter`] has [`OnError::Continue`].
    fn check(&self) -> Result<(), BadProgram> {
        let end = self.end();
        for (at, instr) in self.instrs.iter().enumerate() {
            let at = Pc(at);
            let (skip_to, on_error) = match instr {
                Instr::Enter {
                    on_error: OnError::Continue,
                    ..
                } => return Err(BadProgram::EnterContinues { at }),
                Instr::Enter {
                    skip_to, on_error, ..
                } => (Some(*skip_to), on_error),
                Instr::Exec { on_error, .. } => (None, on_error),
            };
            let on_error = match on_error {
                OnError::JumpTo(to) => Some(*to),
                OnError::Continue | OnError::FailDeployment => None,
            };
            for to in skip_to.into_iter().chain(on_error) {
                if to <= at || to > end {
                    return Err(BadProgram::Jump { at, to, end });
                }
            }
        }
        Ok(())
    }
}

/// Why a saved program fails to load.
enum BadProgram {
    /// A jump that does not land after its instruction, or lands past the end.
    Jump { at: Pc, to: Pc, end: Pc },
    /// An [`Instr::Enter`] with [`OnError::Continue`].
    EnterContinues { at: Pc },
}

impl fmt::Display for BadProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Jump {
                at: Pc(at),
                to: Pc(to),
                end: Pc(end),
            } => write!(
                f,
                "instruction {at} jumps to {to}, and a jump must land after the instruction that holds it and no later than the end of the program, {end}"
            ),
            Self::EnterContinues { at: Pc(at) } => write!(
                f,
                "instruction {at} starts a group whose on_error is continue, and a group's on_error is never continue, which would run the group's children as if its condition were true"
            ),
        }
    }
}

/// A program counter: the index of an instruction in [`Program::instrs`].
/// [`Program::end`] is one past the last instruction.
///
/// It is written as the index, a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pc(pub usize);

/// One instruction of a [`Program`].
///
/// It is written in serde's externally tagged form, as `{"enter": {...}}` or
/// `{"exec": {...}}`, with the field names below.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Instr {
    /// The start of a group. If the condition is false, the run jumps to
    /// `skip_to`, past the group's last child. If the condition fails to
    /// evaluate, the group fails, and the run follows `on_error`. It is the
    /// `on_error` of a step without `continue_on_error` directly inside the
    /// group, and never [`OnError::Continue`].
    ///
    /// An add-on step or a join slot becomes a group that keeps the step's
    /// node ID and holds its expansion.
    Enter {
        node: NodeId,
        condition: Option<Condition>,
        skip_to: Pc,
        on_error: OnError,
    },
    /// A step. If the condition is false, the run skips the step.
    ///
    /// A step of an expansion has a node ID derived from the add-on step or
    /// join slot that it replaces, and [`Author::AddOn`]. See
    /// [`crate::plan::plan`].
    Exec {
        node: NodeId,
        condition: Option<Condition>,
        run_in: RunIn,
        action: BuiltinAction,
        on_error: OnError,
        author: Author,
    },
}

/// Who wrote a step: the admin in the task sequence, or an add-on in an
/// expansion.
///
/// A step that an add-on wrote cannot read a secret that the host holds: not
/// through `%Name%` in any of its templates, not through its condition, and
/// not through `deployarr-agent var get`. See [`crate::store::Var::is_host_held`].
/// The condition of the [`Instr::Enter`] that holds an expansion is the
/// admin's, so only the steps inside it carry [`Author::AddOn`].
///
/// It is written as `"admin"` or `"add_on"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    /// The admin wrote the step in the task sequence.
    Admin,
    /// The step comes from the expansion of an add-on step, or of the join
    /// slot of an add-on's join kind.
    AddOn,
}

/// Where the run goes when a step fails, or when a group's condition fails to
/// evaluate.
///
/// It is written as `"continue"`, `{"jump_to": 12}`, or `"fail_deployment"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    /// The next instruction. The step has `continue_on_error`. Only a step
    /// takes it, never an [`Instr::Enter`].
    Continue,
    /// The end of the nearest enclosing group with `continue_on_error`. For an
    /// [`Instr::Enter`], that group can be the group itself.
    JumpTo(Pc),
    /// Nowhere. The deployment fails, because no enclosing group has
    /// `continue_on_error`. For an [`Instr::Enter`], the group itself has none
    /// either.
    FailDeployment,
}

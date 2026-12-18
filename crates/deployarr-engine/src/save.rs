use std::fmt;
use std::io;

use deployarr_core::program::{Instr, Pc};
use deployarr_core::sequence::NodeId;
use serde::{Deserialize, Serialize};
use serde_json::error::Category;

use crate::state::{RunState, StepResult};
use crate::storage::Storage;

/// Saves `state` to the state file: writes the temporary file, flushes it, and
/// renames it over the state file.
///
/// # Errors
///
/// The write that failed. The state file then holds the state of the last save
/// that succeeded.
pub fn save(storage: &mut dyn Storage, state: &RunState) -> Result<(), SaveError> {
    let bytes = serde_json::to_vec(state).expect("a run state always converts to JSON");
    storage
        .write_temp(&bytes)
        .map_err(|error| SaveError::new(SaveWrite::Temp, &error))?;
    storage
        .flush_temp()
        .map_err(|error| SaveError::new(SaveWrite::Flush, &error))?;
    storage
        .replace_state()
        .map_err(|error| SaveError::new(SaveWrite::Rename, &error))
}

/// Loads the run state that the last save that succeeded wrote, or `None` when
/// there is no state file.
///
/// # Errors
///
/// The state file cannot be read or does not hold a run state. The error holds
/// no text from the file, because the file holds secret values.
pub fn load(storage: &mut dyn Storage) -> Result<Option<RunState>, LoadError> {
    let Some(bytes) = storage
        .read_state()
        .map_err(|error| LoadError::read(StoredFile::State, &error))?
    else {
        return Ok(None);
    };
    let state: RunState =
        serde_json::from_slice(&bytes).map_err(|error| LoadError::decode(&error))?;
    let end = state.program.end();
    if state.pc > end {
        return Err(LoadError::PcPastEnd { pc: state.pc, end });
    }
    let at_pc = |step: NodeId| {
        let at = state.program.instrs().get(state.pc.0);
        matches!(at, Some(Instr::Exec { node, .. }) if *node == step)
    };
    if let Some(in_flight) = state.in_flight
        && !at_pc(in_flight.node)
    {
        return Err(LoadError::InFlight {
            node: in_flight.node,
            pc: state.pc,
        });
    }
    if let Some(started) = state.started
        && !at_pc(started.node)
    {
        return Err(LoadError::Started {
            node: started.node,
            pc: state.pc,
        });
    }
    Ok(Some(state))
}

/// One record of the journal.
///
/// The journal records what the run did, in order, and never changes a record
/// it holds. Resume reads only the state file. A step that runs again after a
/// crash has a second `StepStarted` record. It is written as one line of JSON
/// in serde's externally tagged form, such as `{"step_started":{"node":"..."}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum JournalEntry {
    /// A step whose condition holds starts.
    StepStarted { node: NodeId },
    /// A step recorded its final result.
    StepResult(StepResult),
}

/// Appends `entry` to the journal.
///
/// Each record starts with a newline. A crash in the middle of an append
/// leaves a torn record, and the next record still starts on a line of its
/// own.
///
/// # Errors
///
/// The append failed.
pub fn append(storage: &mut dyn Storage, entry: &JournalEntry) -> Result<(), SaveError> {
    let mut bytes = vec![b'\n'];
    serde_json::to_writer(&mut bytes, entry).expect("a journal entry always converts to JSON");
    storage
        .append_journal(&bytes)
        .map_err(|error| SaveError::new(SaveWrite::Journal, &error))
}

/// Reads every record in the journal, in order.
///
/// It skips empty lines and a line that does not hold a record, which a crash
/// in the middle of an append leaves.
///
/// # Errors
///
/// The journal cannot be read.
pub fn read_journal(storage: &mut dyn Storage) -> Result<Vec<JournalEntry>, LoadError> {
    let bytes = storage
        .read_journal()
        .map_err(|error| LoadError::read(StoredFile::Journal, &error))?;
    Ok(bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

/// One write of a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SaveWrite {
    /// The write of the temporary state file.
    Temp,
    /// The flush of the temporary state file.
    Flush,
    /// The rename of the temporary file over the state file.
    Rename,
    /// An append to the journal.
    Journal,
}

/// A save that failed. The run stops before the next step and before any
/// reboot.
///
/// It holds the kind of the I/O error and its OS error code, and no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SaveError {
    pub write: SaveWrite,
    pub kind: io::ErrorKind,
    pub os_code: Option<i32>,
}

impl SaveError {
    fn new(write: SaveWrite, error: &io::Error) -> Self {
        Self {
            write,
            kind: error.kind(),
            os_code: error.raw_os_error(),
        }
    }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let write = match self.write {
            SaveWrite::Temp => "cannot write the temporary state file",
            SaveWrite::Flush => "cannot flush the temporary state file",
            SaveWrite::Rename => "cannot rename the temporary file over the state file",
            SaveWrite::Journal => "cannot append to the journal",
        };
        write!(f, "{write}: {}", self.kind)?;
        if let Some(code) = self.os_code {
            write!(f, " (OS error {code})")?;
        }
        Ok(())
    }
}

impl std::error::Error for SaveError {}

/// A file that [`Storage`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredFile {
    State,
    Journal,
}

impl fmt::Display for StoredFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::State => "the state file",
            Self::Journal => "the journal",
        })
    }
}

/// Why a saved file cannot be loaded.
///
/// No variant holds text from the file, so an error message cannot leak a
/// secret that the state file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// The file cannot be read.
    Read {
        file: StoredFile,
        kind: io::ErrorKind,
        os_code: Option<i32>,
    },
    /// The state file is not valid JSON, or does not hold a run state.
    /// `line` and `column` count from 1.
    Decode {
        category: Category,
        line: usize,
        column: usize,
    },
    /// The program counter is past the end of the program.
    PcPastEnd { pc: Pc, end: Pc },
    /// `in_flight` names a step that is not the instruction at `pc`.
    InFlight { node: NodeId, pc: Pc },
    /// `started` names a step that is not the instruction at `pc`.
    Started { node: NodeId, pc: Pc },
}

impl LoadError {
    fn read(file: StoredFile, error: &io::Error) -> Self {
        Self::Read {
            file,
            kind: error.kind(),
            os_code: error.raw_os_error(),
        }
    }

    /// Keeps only where the error is, because serde's message can quote a
    /// value from the file.
    fn decode(error: &serde_json::Error) -> Self {
        Self::Decode {
            category: error.classify(),
            line: error.line(),
            column: error.column(),
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read {
                file,
                kind,
                os_code,
            } => {
                write!(f, "cannot read {file}: {kind}")?;
                if let Some(code) = os_code {
                    write!(f, " (OS error {code})")?;
                }
                Ok(())
            }
            Self::Decode {
                category,
                line,
                column,
            } => {
                let what = match category {
                    Category::Io => "cannot be read",
                    Category::Syntax => "is not valid JSON",
                    Category::Data => "holds a value that a run state cannot hold",
                    Category::Eof => "ends too early",
                };
                write!(f, "the state file {what}, at line {line}, column {column}")
            }
            Self::PcPastEnd {
                pc: Pc(pc),
                end: Pc(end),
            } => write!(
                f,
                "the state file's program counter is {pc}, past the end of the program, {end}"
            ),
            Self::InFlight { node, pc: Pc(pc) } => write!(
                f,
                "the state file's `in_flight` names step {}, which is not the step at instruction {pc}",
                node.0
            ),
            Self::Started { node, pc: Pc(pc) } => write!(
                f,
                "the state file's `started` names step {}, which is not the step at instruction {pc}",
                node.0
            ),
        }
    }
}

impl std::error::Error for LoadError {}

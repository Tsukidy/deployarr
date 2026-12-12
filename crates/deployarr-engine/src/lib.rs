//! The interpreter that runs a compiled [`Program`] on a PC.
//!
//! The engine is a state machine over an [`Executor`] trait. It evaluates each
//! condition, runs `SetVariable` steps itself, follows each instruction's
//! [`OnError`], and hands every other step to the executor. The run's state is
//! a [`RunState`]. The engine saves it to a state file through a [`Storage`],
//! and appends each step's start and result to a journal. [`load`] reads the
//! state again after a crash or a reboot, and [`run`] resumes from it.
//!
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` and
//! `docs/architecture/task-sequence-engine.md#conditions` hold the rules.
//!
//! [`Program`]: deployarr_core::program::Program
//! [`OnError`]: deployarr_core::program::OnError

#![forbid(unsafe_code)]

mod content;
mod executor;
pub mod fake;
mod run;
mod save;
mod state;
mod storage;

pub use content::ContentSource;
pub use executor::{ExecAction, ExecOutcome, Executor, StepVars};
pub use run::{Failure, FailureCause, Stop, advance, run};
pub use save::{
    JournalEntry, LoadError, SaveError, SaveWrite, StoredFile, append, load, read_journal, save,
};
pub use state::{
    DeploymentId, InFlight, RunState, StepFailure, StepOutcome, StepProgress, StepResult,
};
pub use storage::{FileStorage, Storage};

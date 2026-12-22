//! The interpreter that runs a compiled [`Program`] on a PC.
//!
//! The engine is a state machine over an [`Executor`] trait. It evaluates each
//! condition, runs `SetVariable` steps itself, sends `ServerCall` steps to a
//! [`Server`], follows each instruction's [`OnError`], and hands every other
//! step to the executor. It puts a step's files and a provisioning package in
//! a private folder of [`StepFolders`] for the step, and deletes it after. The run's state is
//! a [`RunState`]. The engine saves it to a state file through a [`Storage`],
//! and appends each step's start and result to a journal. [`load`] reads the
//! state again after a crash or a reboot, and [`run`] resumes from it. The
//! engine reports each step's start and end, and each log line, as an
//! [`Event`] to an [`EventSink`], with every secret redacted. [`CmTrace`]
//! writes them as CMTrace log lines.
//!
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` and
//! `docs/architecture/task-sequence-engine.md#conditions` hold the rules.
//!
//! [`Program`]: deployarr_core::program::Program
//! [`OnError`]: deployarr_core::program::OnError

#![forbid(unsafe_code)]

mod cmtrace;
mod content;
mod event;
mod executor;
pub mod fake;
mod folder;
mod run;
mod save;
mod server;
mod state;
mod storage;

pub use cmtrace::CmTrace;
pub use content::ContentSource;
pub use event::{Event, EventSink, Severity, StepEnd};
pub use executor::{ExecAction, ExecOutcome, Executor, StepVars};
pub use folder::{Secrets, StepFolders};
pub use run::{Failure, FailureCause, Stop, advance, run};
pub use save::{
    JournalEntry, LoadError, SaveError, SaveWrite, StoredFile, append, load, read_journal, save,
};
pub use server::{Assignment, Server, ServerError, ServerRequest};
pub use state::{
    DeploymentId, InFlight, RunState, Started, StepFailure, StepOutcome, StepProgress, StepResult,
};
pub use storage::{FileStorage, Storage};

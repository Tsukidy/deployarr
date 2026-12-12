//! The interpreter that runs a compiled [`Program`] on a PC.
//!
//! The engine is a state machine over an [`Executor`] trait. It evaluates each
//! condition, runs `SetVariable` steps itself, follows each instruction's
//! [`OnError`], and hands every other step to the executor. The run's state is
//! a [`RunState`], which the engine holds in memory.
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
mod state;

pub use content::ContentSource;
pub use executor::{ExecAction, ExecOutcome, Executor, StepVars};
pub use run::{Failure, FailureCause, Stop, advance, run};
pub use state::{
    DeploymentId, InFlight, RunState, StepFailure, StepOutcome, StepProgress, StepResult,
};

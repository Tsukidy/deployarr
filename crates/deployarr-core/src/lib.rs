//! The task sequence model that the server, the agent, and the web UI share.
//!
//! The crate does no I/O. It is `no_std` with `alloc`, so library code that
//! names `std` fails to compile, and it forbids unsafe code, so it cannot reach
//! the operating system through `extern` blocks. Unit tests get `std` from the
//! `cfg_attr` below. Never add `extern crate std`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod action;
pub mod addon;
pub mod agent_api;
pub mod catalog;
pub mod condition;
pub mod deployment;
pub mod end_state;
pub mod evaluate;
pub mod form;
pub mod image;
pub mod join;
pub mod lifecycle;
pub mod lookup;
pub mod mac;
pub mod manifest;
pub mod monitor;
pub mod non_empty;
pub mod plan;
pub mod program;
pub mod prompt;
pub mod pxe;
pub mod relative_path;
pub mod save;
pub mod sequence;
pub mod store;
pub mod substitution;
pub mod template;
pub mod unattend;
pub mod variable;

mod guid;
mod rfc3339;
mod validated_string;

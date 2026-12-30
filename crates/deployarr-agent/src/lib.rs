//! The deployarr agent's code, which the `deployarr-agent` binary runs.
//!
//! The agent runs only on `x86_64-pc-windows-msvc`. On every other target this
//! library holds only the model of the console screen, the text work of
//! [`winpe`], the choice of [`disk`], the compare of [`readiness`], and the
//! part of [`gather`] that calls no Windows function, and the binary is a stub
//! that exits with code 1, so `cargo build --workspace` works on Linux.

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod administrator;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod answer_files;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod content;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod deployment;
pub mod disk;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod executor;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod folder;
pub mod gather;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod mac;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod privilege;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod probe;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod process;
pub mod readiness;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod reboot;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod registration;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod report;
pub mod screen;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod server;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod service;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod setup;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "windows",
    target_env = "msvc"
))]
mod testing;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod var;
pub mod winpe;

//! The add-on host. [`AddOnHost`] is all that the server uses. [`Deps`] is
//! what the server hands it, and the other public items are the types that
//! `Deps` needs.
//!
//! No `wasmtime`, WIT, or package type is public, and every module is
//! private, so the server cannot depend on how an add-on runs.

use std::future::Future;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Context;
use deployarr_core::agent_api::Sha256;
use deployarr_core::lifecycle::PublicKey;
use sqlx::SqlitePool;

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the server makes no call yet. The level 0 bindings of #998 make the first one"
    )
)]
mod runtime;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the ticket of M-A that adds `stage` makes the first call"
    )
)]
mod trust;

use runtime::Runtime;

/// What the host needs from the server.
pub struct Deps {
    /// The server's own database, which the server has migrated.
    pub db: SqlitePool,
    /// The server's content store. Packages and assets live in it.
    pub content: Arc<dyn ContentStore>,
    /// The server's data folder.
    pub data_dir: PathBuf,
    /// The keys that sign the trust bundle.
    pub root_keys: RootKeys,
}

/// The server's content store, which keeps each file once under its SHA-256.
/// The server depends on this crate, so this crate cannot name the server's
/// type. The server implements this trait for it.
pub trait ContentStore: Send + Sync {
    /// Stores `bytes`, and returns their hash.
    fn put(
        &self,
        bytes: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Sha256>> + Send + '_>>;

    /// The path of the file with `sha256`, whether or not the store holds
    /// it.
    fn path(&self, sha256: &Sha256) -> PathBuf;
}

/// The root public keys, and how many of them must sign a trust bundle.
#[derive(Debug, Clone)]
pub struct RootKeys {
    pub keys: Vec<PublicKey>,
    /// It is never zero, because a bundle with no signature would then pass.
    pub threshold: NonZeroUsize,
}

/// The add-on host. A clone is the same host.
#[derive(Clone)]
pub struct AddOnHost {
    inner: Arc<Inner>,
}

struct Inner {
    #[expect(
        dead_code,
        reason = "the tickets that store packages, trust, and add-on data read them"
    )]
    deps: Deps,
    runtime: Runtime,
}

impl AddOnHost {
    /// Opens the host and starts the threads that add-on calls run on.
    pub async fn open(deps: Deps) -> anyhow::Result<Self> {
        let runtime = Runtime::start().context("start the add-on runtime")?;
        Ok(Self {
            inner: Arc::new(Inner { deps, runtime }),
        })
    }

    /// Ends every call in flight and stops the host's threads. A later call
    /// fails. Driver work that still blocks its thread gets one second to
    /// end, and then runs on until it ends or the process does.
    ///
    /// Stop the host before the database closes, because a call can hold a
    /// connection of the pool.
    pub async fn stop(&self) {
        self.inner.runtime.stop().await;
    }
}

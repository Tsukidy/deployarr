//! Runs a component inside fixed limits.
//!
//! Calls run on their own `tokio` runtime, so they share no thread with PXE,
//! TFTP, or the agent API. Each call gets a new store and a new instance.
//! The Runtime section of `docs/architecture/add-ons.md` has the reasons.

use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};
use wasmtime::component::{Component, Instance, InstancePre, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, Trap, UpdateDeadline};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use budget::Budget;

mod budget;
#[cfg(test)]
mod tests;

/// The threads that poll add-on calls.
const WORKERS: usize = 4;
/// How often a running guest gives its thread back.
const EPOCH_TICK: Duration = Duration::from_millis(10);
/// How many calls one add-on has in flight at most.
const CALLS_IN_FLIGHT: usize = 8;
/// How many entries a call's `ResourceTable` holds at most. One timer takes
/// two.
const TABLE_ENTRIES: usize = 10_000;
/// How many bytes one copy from the guest into the host holds at most. An
/// export's result is such a copy.
const COPY_BYTES: usize = 16 << 20;
/// How long a stop waits for driver work that blocks its thread.
const STOP_GRACE: Duration = Duration::from_secs(1);

pub struct Runtime {
    engine: Engine,
    linker: Linker<CallState>,
    handle: Handle,
    /// `None` after a stop.
    tokio: Mutex<Option<tokio::runtime::Runtime>>,
}

impl Runtime {
    /// Starts the threads that calls run on, and the thread that ticks the
    /// epoch.
    pub fn start() -> anyhow::Result<Self> {
        let engine = Engine::new(&config())?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;

        // The ticks need a thread of their own, because looping guests can
        // hold every worker. The thread ends when the last store is gone.
        let ticks = engine.weak();
        std::thread::Builder::new()
            .name("add-on epoch".to_owned())
            .spawn(move || {
                while let Some(engine) = ticks.upgrade() {
                    engine.increment_epoch();
                    drop(engine);
                    std::thread::sleep(EPOCH_TICK);
                }
            })?;

        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .thread_name("add-on")
            .enable_all()
            .build()?;
        Ok(Self {
            engine,
            linker,
            handle: tokio.handle().clone(),
            tokio: Mutex::new(Some(tokio)),
        })
    }

    /// Calls into `add_on` and returns what `run` returns. `run` gets the
    /// store and the instance of this call alone. `limit` covers the whole
    /// call, from this function's start, and the start functions of the
    /// component too.
    ///
    /// A failed call changes nothing but its own result. When the caller
    /// drops the future, the call still runs until it ends or `limit` is
    /// over.
    pub async fn call<T, F>(
        &self,
        add_on: &LoadedAddOn,
        limit: Duration,
        run: F,
    ) -> Result<T, CallError>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&'a mut Store<CallState>, &'a Instance) -> Run<'a, T> + Send + 'static,
    {
        let deadline = Instant::now() + limit;
        let slot = Arc::clone(&add_on.slots)
            .try_acquire_owned()
            .map_err(|_| CallError::Busy)?;
        let mut store = self.store(deadline, slot);
        let component = add_on.component.clone();
        let call = self.handle.spawn(timeout_at(deadline, async move {
            let instance = component.instantiate_async(&mut store).await?;
            run(&mut store, &instance).await
        }));
        match call.await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(error))) => Err(match error.downcast_ref() {
                Some(Trap::Interrupt) => CallError::Timeout,
                _ => CallError::Trapped(error.root_cause().to_string()),
            }),
            Ok(Err(_)) => Err(CallError::Timeout),
            Err(error) if error.is_cancelled() => Err(CallError::Stopped),
            Err(_) => Err(CallError::Trapped("the host panicked".to_owned())),
        }
    }

    /// A new store with every limit of a call set. At each tick the guest
    /// gives its thread back to `tokio`, and past the deadline it traps.
    fn store(&self, deadline: Instant, slot: OwnedSemaphorePermit) -> Store<CallState> {
        let mut resources = ResourceTable::new();
        resources.set_max_capacity(TABLE_ENTRIES);
        let mut store = Store::new(
            &self.engine,
            CallState {
                slot: Arc::new(slot),
                driver: Arc::new(Semaphore::new(1)),
                budget: Budget::default(),
                wasi: wasi_context(),
                resources,
            },
        );
        store.limiter(|state| &mut state.budget);
        store.set_hostcall_fuel(COPY_BYTES);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            Ok(if Instant::now() >= deadline {
                UpdateDeadline::Interrupt
            } else {
                // With `UpdateDeadline::Yield`, looping calls can make the
                // runtime's timers fire late, and so every call's timeout.
                UpdateDeadline::YieldCustom(1, Box::pin(tokio::task::yield_now()))
            })
        });
        store
    }

    /// See [`crate::AddOnHost::stop`].
    pub async fn stop(&self) {
        if let Some(tokio) = self.take() {
            // The wait blocks its thread.
            let wait = tokio::task::spawn_blocking(move || tokio.shutdown_timeout(STOP_GRACE));
            let _ = wait.await;
        }
    }

    fn take(&self) -> Option<tokio::runtime::Runtime> {
        self.tokio
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // The drop of a `tokio` runtime waits for its threads, and panics in
        // an async context.
        if let Some(tokio) = self.take() {
            tokio.shutdown_background();
        }
    }
}

fn config() -> Config {
    let mut config = Config::new();
    config.epoch_interruption(true);
    // A block that takes and returns 1000 values lets a component of 15 KB
    // use more than 7 GiB in the compiler.
    config.wasm_multi_value(false);
    config
}

/// An empty context: no folder, no environment, no socket, and no name
/// lookup.
fn wasi_context() -> WasiCtx {
    WasiCtxBuilder::new()
        // The host makes these bytes before it copies them into the guest's
        // memory, and the default is 64 MiB.
        .max_random_size(COPY_BYTES as u64)
        .build()
}

/// The future that a caller of [`Runtime::call`] runs in the instance.
pub type Run<'a, T> = Pin<Box<dyn Future<Output = wasmtime::Result<T>> + Send + 'a>>;

/// A compiled component that is linked to the host, and the slots for the
/// calls into it.
pub struct LoadedAddOn {
    component: InstancePre<CallState>,
    slots: Arc<Semaphore>,
}

impl LoadedAddOn {
    pub fn new(linker: &Linker<CallState>, component: &Component) -> wasmtime::Result<Self> {
        Ok(Self {
            component: linker.instantiate_pre(component)?,
            slots: Arc::new(Semaphore::new(CALLS_IN_FLIGHT)),
        })
    }
}

/// Why a call gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The add-on has as many calls in flight as it may.
    Busy,
    /// The call reached its deadline.
    Timeout,
    /// The guest or a host function trapped, and this is the reason.
    Trapped(String),
    /// The host stopped.
    Stopped,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("the add-on has too many calls in flight"),
            Self::Timeout => f.write_str("the call into the add-on reached its deadline"),
            Self::Trapped(reason) => write!(f, "the call into the add-on trapped: {reason}"),
            Self::Stopped => f.write_str("the add-on host stopped"),
        }
    }
}

impl std::error::Error for CallError {}

/// What the store of one call holds.
pub struct CallState {
    /// The call's slot. Driver work holds a clone.
    slot: Arc<OwnedSemaphorePermit>,
    /// Holds one permit, for the driver work that runs now.
    driver: Arc<Semaphore>,
    budget: Budget,
    wasi: WasiCtx,
    resources: ResourceTable,
}

impl CallState {
    /// The one wrapper for driver work that can block its thread. A host
    /// function awaits it. The wait ends after `limit`, or when the call
    /// ends at its deadline.
    ///
    /// `tokio` cannot stop work that has started, so the work can outlive
    /// the call. It holds the call's slot until it ends, and one call runs one
    /// piece of work at a time. So a guest that keeps timing out cannot pile
    /// up threads. The wait for the call's earlier work counts against
    /// `limit`. Work that has not started when the wait ends never starts.
    pub fn blocking_driver<T, F>(
        &self,
        limit: Duration,
        work: F,
    ) -> impl Future<Output = wasmtime::Result<Result<T, DriverTimeout>>> + Send + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let slot = Arc::clone(&self.slot);
        let driver = Arc::clone(&self.driver);
        async move {
            // The set aborts its task when this future ends or is dropped.
            let mut task = JoinSet::new();
            let done = timeout(limit, async {
                let turn = driver.acquire_owned().await?;
                task.spawn_blocking(move || {
                    let _held = (slot, turn);
                    work()
                });
                let done = task.join_next().await.expect("the set holds one task");
                Ok(done?)
            });
            match done.await {
                Ok(done) => done.map(Ok),
                Err(_) => Ok(Err(DriverTimeout)),
            }
        }
    }
}

/// Driver work did not end in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverTimeout;

impl WasiView for CallState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.resources,
        }
    }
}

//! The add-on runtime: `wasmtime` on its own `tokio` runtime, with a new store for each call.

use crate::budget::Budget;
use crate::caps::{self, Refusal};
use rand::SeedableRng;
use rand::rngs::StdRng;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::time::Instant;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Result, Store, Trap, UpdateDeadline, bail};
use wasmtime_wasi::{
    HostMonotonicClock, HostWallClock, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView,
};

mod bindings {
    wasmtime::component::bindgen!({
        world: "spike",
        path: "../wit",
        imports: { default: async | trappable },
        exports: { default: async },
    });
}

pub use bindings::deployarr::spike::clocks::Reading;
use bindings::deployarr::spike::sql;
pub use bindings::deployarr::spike::sql::Error as SqlError;

const WORKERS: usize = 4;
const EPOCH: Duration = Duration::from_millis(10);

/// What `permit` allows in a call. The host sets it from the export that it calls.
#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    Pure,
    Granted,
}

/// One call into the component: an export and its arguments.
#[derive(Clone)]
pub enum Call {
    PureRead,
    PureQuery,
    Hello(String),
    GrantedRead,
    GrantedQuery {
        block_ms: u32,
    },
    Spin,
    TouchAndAbort {
        bytes: u32,
    },
    Reach {
        file: String,
        folder: String,
        address: String,
    },
}

impl Call {
    fn scope(&self) -> Scope {
        match self {
            Call::PureRead | Call::PureQuery => Scope::Pure,
            Call::Hello(_)
            | Call::GrantedRead
            | Call::GrantedQuery { .. }
            | Call::Spin
            | Call::TouchAndAbort { .. }
            | Call::Reach { .. } => Scope::Granted,
        }
    }
}

#[derive(Debug)]
pub enum Reply {
    Reading(Reading),
    Query(Result<u32, SqlError>),
    Text(String),
    Lines(Vec<String>),
    Nothing,
}

/// How a call ended.
#[derive(Debug)]
pub enum Ended {
    Returned(Reply),
    /// The `tokio` timeout around the whole call fired.
    TimedOut,
    /// The epoch callback trapped the guest at the deadline.
    Interrupted,
    Trapped(String),
}

pub struct CallState {
    scope: Scope,
    deadline: Instant,
    pub budget: Budget,
    wasi: WasiCtx,
    resources: ResourceTable,
}

impl WasiView for CallState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.resources,
        }
    }
}

/// The one check that each host function starts with.
fn permit_sql(scope: Scope) -> Result<(), SqlError> {
    match scope {
        Scope::Granted => Ok(()),
        Scope::Pure => Err(SqlError::Denied),
    }
}

/// The wrapper for driver work that blocks its thread. The work runs on the blocking pool of the
/// add-on runtime, and the wrapper stops waiting at the call's deadline.
async fn blocking_driver<T: Send + 'static>(
    deadline: Instant,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<Result<T, SqlError>> {
    match tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(work)).await {
        Ok(done) => Ok(Ok(done?)),
        Err(_) => Ok(Err(SqlError::Timeout)),
    }
}

impl sql::Host for CallState {
    async fn query(&mut self, block_ms: u32) -> Result<Result<u32, SqlError>> {
        if let Err(denied) = permit_sql(self.scope) {
            return Ok(Err(denied));
        }
        blocking_driver(self.deadline, move || {
            std::thread::sleep(Duration::from_millis(block_ms.into()));
            block_ms
        })
        .await
    }
}

struct FixedClock;

impl HostWallClock for FixedClock {
    fn resolution(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn now(&self) -> Duration {
        Duration::from_secs(1_000_000_000)
    }
}

impl HostMonotonicClock for FixedClock {
    fn resolution(&self) -> u64 {
        1
    }

    fn now(&self) -> u64 {
        0
    }
}

/// An empty context: no folder, no environment, no socket, and no name lookup. A `Pure` call
/// also gets fixed clocks and seeded generators.
fn wasi_context(scope: Scope) -> WasiCtx {
    let mut context = WasiCtxBuilder::new();
    if scope == Scope::Pure {
        context
            .wall_clock(FixedClock)
            .monotonic_clock(FixedClock)
            .secure_random(StdRng::seed_from_u64(1))
            .insecure_random(StdRng::seed_from_u64(2))
            .insecure_random_seed(3);
    }
    context.build()
}

pub struct Loaded {
    pre: bindings::SpikePre<CallState>,
}

#[derive(Debug)]
pub enum LoadError {
    Refused(Refusal),
    Compile(wasmtime::Error),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Refused(refusal) => write!(f, "refused before any compile: {refusal}"),
            LoadError::Compile(e) => write!(f, "{e:#}"),
        }
    }
}

pub struct AddOnRuntime {
    engine: Engine,
    linker: Linker<CallState>,
    compiles: AtomicU32,
    tokio: tokio::runtime::Runtime,
}

impl AddOnRuntime {
    pub fn new() -> Result<Self> {
        let engine = Engine::new(&config())?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        sql::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)?;

        let ticker = engine.weak();
        std::thread::spawn(move || {
            while let Some(engine) = ticker.upgrade() {
                engine.increment_epoch();
                drop(engine);
                std::thread::sleep(EPOCH);
            }
        });

        Ok(Self {
            engine,
            linker,
            compiles: AtomicU32::new(0),
            tokio: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(WORKERS)
                .thread_name("add-on")
                .enable_all()
                .build()?,
        })
    }

    /// The handle of the runtime that every call runs on.
    pub fn handle(&self) -> &tokio::runtime::Handle {
        self.tokio.handle()
    }

    /// How many compiles `compile` has started.
    pub fn compiles(&self) -> u32 {
        self.compiles.load(Ordering::Relaxed)
    }

    /// Checks the caps, and compiles only a component that passes them.
    pub fn compile(&self, component: &[u8]) -> Result<Component, LoadError> {
        caps::check(component).map_err(LoadError::Refused)?;
        self.compiles.fetch_add(1, Ordering::Relaxed);
        Component::from_binary(&self.engine, component).map_err(LoadError::Compile)
    }

    pub fn load(&self, component: &[u8]) -> Result<Loaded, LoadError> {
        let component = self.compile(component)?;
        let pre = self.linker.instantiate_pre(&component);
        let pre = pre.and_then(bindings::SpikePre::new);
        Ok(Loaded {
            pre: pre.map_err(LoadError::Compile)?,
        })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn linker(&self) -> &Linker<CallState> {
        &self.linker
    }

    /// A new store with its own budget and WASI context. At each epoch tick the callback gives
    /// the worker thread back to `tokio`, and past the deadline it traps.
    pub fn store(&self, scope: Scope, deadline: Instant) -> Store<CallState> {
        let mut store = Store::new(
            &self.engine,
            CallState {
                scope,
                deadline,
                budget: Budget::default(),
                wasi: wasi_context(scope),
                resources: ResourceTable::new(),
            },
        );
        store.limiter(|state| &mut state.budget);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            Ok(if Instant::now() >= deadline {
                UpdateDeadline::Interrupt
            } else {
                UpdateDeadline::YieldCustom(1, Box::pin(tokio::task::yield_now()))
            })
        });
        store
    }

    /// Runs one call in a new store. `timeout` bounds the whole call, and `epoch_deadline` bounds
    /// the guest's own code. The server passes the same time for both.
    pub async fn call_with(
        &self,
        loaded: &Loaded,
        call: Call,
        epoch_deadline: Instant,
        timeout: Instant,
    ) -> Ended {
        let mut store = self.store(call.scope(), epoch_deadline);
        let run = async {
            let addon = loaded.pre.instantiate_async(&mut store).await?;
            invoke(&addon, &mut store, call).await
        };
        match tokio::time::timeout_at(timeout, run).await {
            Err(_) => Ended::TimedOut,
            Ok(Ok(reply)) => Ended::Returned(reply),
            Ok(Err(e)) => match e.downcast_ref::<Trap>() {
                Some(Trap::Interrupt) => Ended::Interrupted,
                _ => Ended::Trapped(e.root_cause().to_string()),
            },
        }
    }

    pub async fn call(&self, loaded: &Loaded, call: Call, deadline: Instant) -> Ended {
        self.call_with(loaded, call, deadline, deadline).await
    }

    /// Makes an instance and keeps its store, so that a measurement can hold it.
    pub async fn instantiate(&self, loaded: &Loaded) -> Result<Held> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut store = self.store(Scope::Granted, deadline);
        let addon = loaded.pre.instantiate_async(&mut store).await?;
        Ok(Held { store, addon })
    }
}

pub struct Held {
    store: Store<CallState>,
    addon: bindings::Spike,
}

impl Held {
    pub async fn call(&mut self, call: Call) -> Result<Reply> {
        invoke(&self.addon, &mut self.store, call).await
    }

    /// Bytes of memories and tables that the budget has granted.
    pub fn budget_used(&self) -> usize {
        self.store.data().budget.used
    }
}

pub fn config() -> Config {
    let mut config = Config::new();
    config.epoch_interruption(true);
    // A block that takes and returns 1000 values lets a component of 15,057 bytes use more than
    // 7 GiB in the compiler, and no cap sees it. LLVM's output for add-ons does not need it.
    config.wasm_multi_value(false);
    config
}

async fn invoke(
    addon: &bindings::Spike,
    store: &mut Store<CallState>,
    call: Call,
) -> Result<Reply> {
    let pure = addon.deployarr_spike_pure_calls();
    let granted = addon.deployarr_spike_granted_calls();
    Ok(match call {
        Call::PureRead => Reply::Reading(pure.call_read(store).await?),
        Call::PureQuery => Reply::Query(pure.call_query(store).await?),
        Call::Hello(name) => Reply::Text(granted.call_hello(store, &name).await?),
        Call::GrantedRead => Reply::Reading(granted.call_read(store).await?),
        Call::GrantedQuery { block_ms } => Reply::Query(granted.call_query(store, block_ms).await?),
        Call::Spin => {
            granted.call_spin(store).await?;
            Reply::Nothing
        }
        Call::TouchAndAbort { bytes } => {
            granted.call_touch_and_abort(store, bytes).await?;
            bail!("the guest returned from an abort")
        }
        Call::Reach {
            file,
            folder,
            address,
        } => Reply::Lines(granted.call_reach(store, &file, &folder, &address).await?),
    })
}

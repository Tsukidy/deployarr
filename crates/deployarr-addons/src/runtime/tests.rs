use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use tokio::sync::RwLock;
use wasmtime::StoreContextMut;
use wasmtime::component::{ComponentNamedList, Lift, Lower};

use super::*;

/// The timing test takes this lock alone and every other test shares it, so
/// that no test of this crate loads the machine during the timing test.
static MACHINE: RwLock<()> = RwLock::const_new(());

/// A time that no call of a test that uses it should reach.
const LONG: Duration = Duration::from_secs(60);

/// The component of most tests. It imports two WASI interfaces and the test's
/// own host functions, which [`Guest::start`] links.
const GUEST: &str = r#"
(component
  (import "wasi:io/poll@0.2.0" (instance $poll
    (export "pollable" (type (sub resource)))))
  (alias export $poll "pollable" (type $pollable))
  (import "wasi:clocks/monotonic-clock@0.2.0" (instance $clock
    (alias outer 1 $pollable (type $outer))
    (export "pollable" (type $pollable (eq $outer)))
    (export "subscribe-duration" (func (param "when" u64) (result (own $pollable))))))
  (import "wasi:random/random@0.2.0" (instance $random
    (export "get-random-bytes" (func (param "len" u64) (result (list u8))))))
  (import "test:host/driver" (instance $driver
    (export "block" (func (param "work-ms" u32) (param "limit-ms" u32) (result u32)))
    (export "gate" (func (result u32)))
    (export "take" (func (param "bytes" (list u8)) (result u32)))))

  (core module $heap
    (memory (export "memory") 512)
    ;; The host gives nothing to this guest but the random bytes, which start
    ;; at the first page.
    (func (export "realloc") (param i32 i32 i32 i32) (result i32) (i32.const 65536)))
  (core instance $heap (instantiate $heap))
  (alias core export $heap "memory" (core memory $memory))
  (alias core export $heap "realloc" (core func $realloc))

  (core func $subscribe (canon lower (func $clock "subscribe-duration")))
  (core func $random (canon lower (func $random "get-random-bytes")
    (memory $memory) (realloc $realloc)))
  (core func $block (canon lower (func $driver "block")))
  (core func $gate (canon lower (func $driver "gate")))
  (core func $take (canon lower (func $driver "take") (memory $memory)))

  (core module $code
    (import "host" "memory" (memory 1))
    (import "host" "subscribe" (func $subscribe (param i64) (result i32)))
    (import "host" "random" (func $random (param i64 i32)))
    (import "host" "block" (func $block (param i32 i32) (result i32)))
    (import "host" "gate" (func $gate (result i32)))
    (import "host" "take" (func $take (param i32 i32) (result i32)))
    (func (export "answer") (result i32) (i32.const 42))
    (func (export "trap") (result i32) unreachable)
    (func (export "spin") (result i32) (loop $again (br $again)) (i32.const 0))
    (func (export "leak-timers") (param $count i32) (result i32)
      (loop $again
        (drop (call $subscribe (i64.const 3600000000000)))
        (local.set $count (i32.sub (local.get $count) (i32.const 1)))
        (br_if $again (local.get $count)))
      (i32.const 0))
    (func (export "random") (param $len i64) (result i32)
      (call $random (local.get $len) (i32.const 0))
      (i32.load (i32.const 4)))
    (func (export "block") (param i32 i32) (result i32)
      (call $block (local.get 0) (local.get 1)))
    (func (export "gate") (result i32) (call $gate))
    (func (export "pass") (param $len i32) (result i32)
      (call $take (i32.const 0) (local.get $len)))
    (func (export "return") (param $len i32) (result i32)
      (i32.store (i32.const 0) (i32.const 8))
      (i32.store (i32.const 4) (local.get $len))
      (i32.const 0)))
  (core instance $code (instantiate $code (with "host" (instance
    (export "memory" (memory $memory))
    (export "subscribe" (func $subscribe))
    (export "random" (func $random))
    (export "block" (func $block))
    (export "gate" (func $gate))
    (export "take" (func $take))))))

  (func (export "answer") (result u32) (canon lift (core func $code "answer")))
  (func (export "trap") (result u32) (canon lift (core func $code "trap")))
  (func (export "spin") (result u32) (canon lift (core func $code "spin")))
  (func (export "leak-timers") (param "count" u32) (result u32)
    (canon lift (core func $code "leak-timers")))
  (func (export "random") (param "len" u64) (result u32)
    (canon lift (core func $code "random")))
  (func (export "block") (param "work-ms" u32) (param "limit-ms" u32) (result u32)
    (canon lift (core func $code "block")))
  (func (export "gate") (result u32) (canon lift (core func $code "gate")))
  (func (export "pass") (param "len" u32) (result u32)
    (canon lift (core func $code "pass")))
  (func (export "return") (param "len" u32) (result (list u8))
    (canon lift (core func $code "return") (memory $memory))))
"#;

/// What the guest's `block` and `gate` return when the wrapper stopped
/// waiting. Otherwise they return [`DONE`].
const TIMED_OUT: u32 = 0;
const DONE: u32 = 1;

/// The driver work of the guest's `gate`. It blocks its thread until the test
/// opens the gate, or for twice [`LONG`], so that a broken wrapper fails a
/// test and does not hang it.
#[derive(Default)]
struct Gate {
    entered: AtomicUsize,
    open: std::sync::Mutex<bool>,
    opened: std::sync::Condvar,
}

impl Gate {
    fn pass(&self) {
        self.entered.fetch_add(1, Ordering::SeqCst);
        let open = self.open.lock().unwrap();
        let closed = |open: &mut bool| !*open;
        let _open = self.opened.wait_timeout_while(open, 2 * LONG, closed);
    }

    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }

    /// Waits until `count` calls block their threads.
    async fn blocks(&self, count: usize) {
        let end = Instant::now() + LONG;
        while self.entered.load(Ordering::SeqCst) < count {
            assert!(Instant::now() < end, "too few calls reach the gate");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// A runtime and [`GUEST`], loaded.
struct Guest {
    runtime: Arc<Runtime>,
    linker: Linker<CallState>,
    component: Component,
    add_on: Arc<LoadedAddOn>,
    gate: Arc<Gate>,
}

impl Guest {
    fn start() -> Self {
        let runtime = Runtime::start().unwrap();
        let mut linker = runtime.linker.clone();
        let gate = Arc::new(Gate::default());
        let mut driver = linker.instance("test:host/driver").unwrap();
        driver
            .func_wrap_async(
                "block",
                |store: StoreContextMut<'_, CallState>, (work_ms, limit_ms): (u32, u32)| {
                    let done = store
                        .data()
                        .blocking_driver(Duration::from_millis(limit_ms.into()), move || {
                            std::thread::sleep(Duration::from_millis(work_ms.into()))
                        });
                    Box::new(async move { Ok((done.await?.map_or(TIMED_OUT, |()| DONE),)) })
                },
            )
            .unwrap();
        let passed = Arc::clone(&gate);
        driver
            .func_wrap_async(
                "gate",
                move |store: StoreContextMut<'_, CallState>, (): ()| {
                    let gate = Arc::clone(&passed);
                    let done = store.data().blocking_driver(LONG, move || gate.pass());
                    Box::new(async move { Ok((done.await?.map_or(TIMED_OUT, |()| DONE),)) })
                },
            )
            .unwrap();
        driver
            .func_wrap("take", |_, (bytes,): (Vec<u8>,)| {
                Ok((u32::try_from(bytes.len())?,))
            })
            .unwrap();
        let component = component(&runtime, GUEST);
        Self {
            add_on: Arc::new(LoadedAddOn::new(&linker, &component).unwrap()),
            runtime: Arc::new(runtime),
            linker,
            component,
            gate,
        }
    }

    /// The same component as another add-on, with its own slots.
    fn another_add_on(&self) -> Arc<LoadedAddOn> {
        Arc::new(LoadedAddOn::new(&self.linker, &self.component).unwrap())
    }

    async fn call<P, R>(
        &self,
        limit: Duration,
        export: &'static str,
        params: P,
    ) -> Result<R, CallError>
    where
        P: ComponentNamedList + Lower + Send + Sync + 'static,
        R: Send + Sync + 'static,
        (R,): ComponentNamedList + Lift,
    {
        call(&self.runtime, &self.add_on, limit, export, params).await
    }

    /// Starts `count` calls at once, and returns what they end with.
    fn calls(
        &self,
        count: usize,
        limit: Duration,
        export: &'static str,
    ) -> JoinSet<Result<u32, CallError>> {
        (0..count)
            .map(|_| {
                let (runtime, add_on) = (Arc::clone(&self.runtime), Arc::clone(&self.add_on));
                async move { call(&runtime, &add_on, limit, export, ()).await }
            })
            .collect()
    }

    async fn answers(&self) {
        assert_eq!(self.call(LONG, "answer", ()).await, Ok(42_u32));
    }
}

fn component(runtime: &Runtime, text: &str) -> Component {
    Component::from_binary(&runtime.engine, &wat::parse_str(text).unwrap()).unwrap()
}

/// Calls `export` of `add_on` with `params`. A call that outlives its limit by
/// far fails the test, so that a broken runtime does not hang it.
async fn call<P, R>(
    runtime: &Runtime,
    add_on: &LoadedAddOn,
    limit: Duration,
    export: &'static str,
    params: P,
) -> Result<R, CallError>
where
    P: ComponentNamedList + Lower + Send + Sync + 'static,
    R: Send + Sync + 'static,
    (R,): ComponentNamedList + Lift,
{
    let call = runtime.call(add_on, limit, move |store, instance| {
        Box::pin(async move {
            let export = instance.get_typed_func::<P, (R,)>(&mut *store, export)?;
            Ok(export.call_async(store, params).await?.0)
        })
    });
    timeout(limit + LONG, call).await.expect("the call hangs")
}

fn trapped<T: std::fmt::Debug>(ended: Result<T, CallError>) -> String {
    match ended {
        Err(CallError::Trapped(reason)) => reason,
        ended => panic!("no trap: {ended:?}"),
    }
}

#[tokio::test]
async fn a_looping_guest_ends_at_its_deadline_and_the_next_call_works() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let limit = Duration::from_millis(200);
    let start = Instant::now();
    assert_eq!(
        guest.call::<_, u32>(limit, "spin", ()).await,
        Err(CallError::Timeout)
    );
    assert!(start.elapsed() >= limit, "{:?}", start.elapsed());
    guest.answers().await;
}

#[tokio::test]
async fn a_start_function_that_loops_ends_at_the_deadline_too() {
    let _machine = MACHINE.read().await;
    let runtime = Runtime::start().unwrap();
    let component = component(
        &runtime,
        "(component
           (core module $m (func $loop (loop $again (br $again))) (start $loop))
           (core instance (instantiate $m)))",
    );
    let add_on = LoadedAddOn::new(&runtime.linker, &component).unwrap();
    let call = runtime.call(&add_on, Duration::from_millis(100), |_, _| {
        Box::pin(async { Ok(()) })
    });
    let ended = timeout(LONG, call).await.expect("the call hangs");
    assert_eq!(ended, Err(CallError::Timeout));
}

/// The epoch alone ends a looping guest, with no `tokio` timeout around it.
#[tokio::test]
async fn the_epoch_traps_a_looping_guest_past_its_deadline() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let slot = Arc::clone(&guest.add_on.slots).try_acquire_owned().unwrap();
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut store = guest.runtime.store(deadline, slot);
    let component = guest.add_on.component.clone();
    let looping = guest.runtime.handle.spawn(async move {
        let instance = component.instantiate_async(&mut store).await?;
        let spin = instance.get_typed_func::<(), (u32,)>(&mut store, "spin")?;
        spin.call_async(&mut store, ()).await
    });
    let ended = timeout(LONG, looping).await.expect("the guest loops on");
    let error = ended.unwrap().unwrap_err();
    assert_eq!(error.downcast_ref(), Some(&Trap::Interrupt));
}

/// The timing test passes when calls share the server's threads, because
/// looping guests yield. The attack run in the Runtime section of
/// `docs/architecture/add-ons.md` shows why they must not.
#[tokio::test]
async fn a_call_and_its_driver_work_run_on_the_hosts_own_threads() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let name = || std::thread::current().name().map(str::to_owned);
    let names = guest.runtime.call(&guest.add_on, LONG, move |store, _| {
        Box::pin(async move { Ok((name(), store.data().blocking_driver(LONG, name).await?)) })
    });
    let own = Some("add-on".to_owned());
    assert_eq!(names.await, Ok((own.clone(), Ok(own))));
}

/// More failed calls than there are slots, of each kind.
#[tokio::test]
async fn no_failed_call_disables_an_add_on() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    for _ in 0..2 * CALLS_IN_FLIGHT {
        let ended = guest.call::<_, u32>(LONG, "trap", ()).await;
        assert!(trapped(ended).contains("unreachable"));
        guest.answers().await;
        let ended = guest.call::<_, u32>(Duration::from_millis(20), "spin", ());
        assert_eq!(ended.await, Err(CallError::Timeout));
        guest.answers().await;
    }
}

/// Each instance has a memory of one page and grows it by 100 pages.
#[tokio::test]
async fn sixteen_growing_memories_stop_at_the_budget() {
    let _machine = MACHINE.read().await;
    let runtime = Runtime::start().unwrap();
    let mut text = "(component (core module $m
        (memory 1)
        (func (export \"grow\") (result i32) (memory.grow (i32.const 100))))"
        .to_owned();
    for n in 0..16 {
        text += &format!(
            "(core instance $i{n} (instantiate $m))
             (func (export \"grow-{n}\") (result s32) (canon lift (core func $i{n} \"grow\")))"
        );
    }
    let component = component(&runtime, &(text + ")"));
    let add_on = LoadedAddOn::new(&runtime.linker, &component).unwrap();

    let (grown, bytes) = runtime
        .call(&add_on, LONG, |store, instance| {
            Box::pin(async move {
                let mut grown = 0;
                for n in 0..16 {
                    let grow =
                        instance.get_typed_func::<(), (i32,)>(&mut *store, &format!("grow-{n}"))?;
                    let (pages_before,) = grow.call_async(&mut *store, ()).await?;
                    grown += usize::from(pages_before == 1);
                }
                Ok((grown, store.data().budget.bytes()))
            })
        })
        .await
        .unwrap();

    // The 16 first pages leave 1008 of the budget's 1024 pages.
    assert_eq!(grown, 10);
    assert_eq!(bytes, (16 + 10 * 100) * 65536);
    assert!(bytes <= budget::CALL_BYTES);
}

#[tokio::test]
async fn eight_tables_of_30_million_elements_stop_at_the_budget() {
    let _machine = MACHINE.read().await;
    let runtime = Runtime::start().unwrap();
    let instantiate = async |text: &str| {
        let component = component(&runtime, text);
        let add_on = LoadedAddOn::new(&runtime.linker, &component).unwrap();
        runtime
            .call(&add_on, LONG, |store, _| {
                Box::pin(std::future::ready(Ok(store.data().budget.bytes())))
            })
            .await
    };

    let tables = "(table 30000000 funcref)".repeat(8);
    let text = format!("(component (core module $m {tables}) (core instance (instantiate $m)))");
    let reason = trapped(instantiate(&text).await);
    assert!(reason.contains("table"), "{reason}");

    // No table is over the budget alone here. A memory of 20 MiB leaves room
    // for 4 of the 8 tables of 10,000,000 bytes.
    let tables = "(table 0 funcref)".repeat(8);
    let grow: String = (0..8)
        .map(|n| format!("(drop (table.grow {n} (ref.null func) (i32.const 1250000)))"))
        .collect();
    let text = format!(
        "(component
           (core module $m (memory 320) {tables} (func $start {grow}) (start $start))
           (core instance (instantiate $m)))"
    );
    assert_eq!(instantiate(&text).await, Ok((20 << 20) + 4 * 10_000_000));
}

#[tokio::test]
async fn a_component_over_the_cap_on_instances_memories_or_tables_does_not_start() {
    let _machine = MACHINE.read().await;
    let runtime = Runtime::start().unwrap();
    for (item, cap) in [("", 32), ("(memory 0)", 32), ("(table 0 funcref)", 32)] {
        for count in [cap, cap + 1] {
            let instances = "(core instance (instantiate $m))".repeat(count);
            let text = format!("(component (core module $m {item}) {instances})");
            let add_on = LoadedAddOn::new(&runtime.linker, &component(&runtime, &text)).unwrap();
            let ended = runtime
                .call(&add_on, LONG, |_, _| Box::pin(async { Ok(()) }))
                .await;
            assert_eq!(
                ended.is_ok(),
                count == cap,
                "{count} of {item:?}: {ended:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_guest_that_leaks_timers_traps_at_the_resource_table_cap() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    // One timer takes two entries.
    let most = u32::try_from(TABLE_ENTRIES / 2).unwrap();
    assert_eq!(guest.call(LONG, "leak-timers", (most,)).await, Ok(0_u32));
    let ended = guest.call::<_, u32>(LONG, "leak-timers", (most + 1,)).await;
    let reason = trapped(ended);
    assert!(reason.contains("resource table"), "{reason}");
    guest.answers().await;
}

#[tokio::test]
async fn a_copy_over_the_limit_traps_in_each_direction() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let most = u32::try_from(COPY_BYTES).unwrap();

    assert_eq!(guest.call(LONG, "pass", (most,)).await, Ok(most));
    let reason = trapped(guest.call::<_, u32>(LONG, "pass", (most + 1,)).await);
    assert!(reason.contains("fuel"), "{reason}");
    guest.answers().await;

    let returned: Vec<u8> = guest.call(LONG, "return", (most,)).await.unwrap();
    assert_eq!(returned.len(), COPY_BYTES);
    let reason = trapped(guest.call::<_, Vec<u8>>(LONG, "return", (most + 1,)).await);
    assert!(reason.contains("fuel"), "{reason}");
    guest.answers().await;
}

#[tokio::test]
async fn the_host_makes_no_more_random_bytes_than_the_copy_limit() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let most = COPY_BYTES as u64;
    assert_eq!(
        guest.call(LONG, "random", (most,)).await,
        Ok(u32::try_from(most).unwrap())
    );
    let reason = trapped(guest.call::<_, u32>(LONG, "random", (most + 1,)).await);
    assert!(reason.contains("exceeds limit"), "{reason}");
    guest.answers().await;
}

#[tokio::test]
async fn a_ninth_call_at_once_is_busy_and_another_add_on_is_not() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let eight = guest.calls(CALLS_IN_FLIGHT, LONG, "gate");
    guest.gate.blocks(CALLS_IN_FLIGHT).await;

    let ninth = guest.call::<_, u32>(LONG, "answer", ()).await;
    assert_eq!(ninth, Err(CallError::Busy));
    let other = guest.another_add_on();
    let answer = call(&guest.runtime, &other, LONG, "answer", ()).await;
    assert_eq!(answer, Ok(42_u32));

    guest.gate.open();
    assert_eq!(eight.join_all().await, vec![Ok(DONE); CALLS_IN_FLIGHT]);
    guest.answers().await;
}

#[tokio::test]
async fn a_timed_out_call_holds_its_slot_until_its_driver_work_ends() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let eight = guest.calls(CALLS_IN_FLIGHT, Duration::from_secs(2), "gate");
    let ended = eight.join_all().await;
    assert_eq!(ended, vec![Err(CallError::Timeout); CALLS_IN_FLIGHT]);
    assert_eq!(guest.gate.entered.load(Ordering::SeqCst), CALLS_IN_FLIGHT);

    for _ in 0..10 {
        let ninth = guest.call::<_, u32>(LONG, "answer", ()).await;
        assert_eq!(ninth, Err(CallError::Busy));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    guest.gate.open();
    // The work ends a moment after the gate opens.
    let end = Instant::now() + LONG;
    while guest.call::<_, u32>(LONG, "answer", ()).await == Err(CallError::Busy) {
        assert!(Instant::now() < end, "the slots stay taken");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    guest.answers().await;
}

#[tokio::test]
async fn the_wrapper_stops_waiting_at_its_own_limit() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let ended = guest.call(LONG, "block", (30_000_u32, 50_u32)).await;
    assert_eq!(ended, Ok(TIMED_OUT));
    let ended = guest.call(LONG, "block", (1_u32, 60_000_u32)).await;
    assert_eq!(ended, Ok(DONE));
}

/// A slot bounds the calls. This bounds what one call can leave running.
#[tokio::test]
async fn a_call_starts_no_driver_work_while_its_earlier_work_blocks() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let gate = Arc::clone(&guest.gate);
    let ended = guest.runtime.call(&guest.add_on, LONG, |store, _| {
        Box::pin(async move {
            let mut ended = Vec::new();
            for limit in [Duration::from_secs(2), Duration::from_millis(50)] {
                let passed = Arc::clone(&gate);
                let work = store.data().blocking_driver(limit, move || passed.pass());
                ended.push(work.await?);
            }
            gate.open();
            let passed = Arc::clone(&gate);
            let work = store.data().blocking_driver(LONG, move || passed.pass());
            ended.push(work.await?);
            Ok(ended)
        })
    });
    let ended = timeout(2 * LONG, ended).await.expect("the call hangs");
    assert_eq!(
        ended,
        Ok(vec![Err(DriverTimeout), Err(DriverTimeout), Ok(())])
    );
    // The second never started.
    assert_eq!(guest.gate.entered.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_stop_ends_the_calls_in_flight_and_does_not_wait_for_blocked_work() {
    let _machine = MACHINE.read().await;
    let guest = Guest::start();
    let looping = guest.calls(CALLS_IN_FLIGHT - 1, LONG, "spin");
    // Its gate never opens.
    let blocked = guest.calls(1, LONG, "gate");
    guest.gate.blocks(1).await;

    let stopped = timeout(LONG / 2, guest.runtime.stop()).await;

    assert!(stopped.is_ok(), "the stop hangs");
    let ended = looping.join_all().await;
    assert_eq!(ended, vec![Err(CallError::Stopped); CALLS_IN_FLIGHT - 1]);
    assert_eq!(blocked.join_all().await, [Err(CallError::Stopped)]);
    let other = guest.another_add_on();
    let late = call::<_, u32>(&guest.runtime, &other, LONG, "answer", ()).await;
    assert_eq!(late, Err(CallError::Stopped));
    // A second stop has nothing to do.
    guest.runtime.stop().await;
}

/// The server closes its database after it stops the host.
#[tokio::test]
async fn a_stop_returns_the_connection_that_a_call_holds() {
    let _machine = MACHINE.read().await;
    let runtime = Arc::new(Runtime::start().unwrap());
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    let component = component(&runtime, "(component)");
    let add_on = LoadedAddOn::new(&runtime.linker, &component).unwrap();
    let (held, holds) = tokio::sync::oneshot::channel();
    let call = tokio::spawn({
        let (runtime, pool) = (Arc::clone(&runtime), pool.clone());
        async move {
            let hold = async move {
                let _connection = pool.acquire().await?;
                let _ = held.send(());
                std::future::pending::<wasmtime::Result<()>>().await
            };
            runtime.call(&add_on, LONG, |_, _| Box::pin(hold)).await
        }
    });
    holds.await.unwrap();

    runtime.stop().await;

    assert_eq!(call.await.unwrap(), Err(CallError::Stopped));
    let closed = timeout(LONG / 2, pool.close()).await;
    assert!(closed.is_ok(), "the call still holds its connection");
}

/// How late things were in one run of the timing test.
#[derive(Debug)]
struct Late {
    /// The call that ended the longest after its deadline.
    call: Duration,
    /// The heartbeat on the server's runtime.
    heartbeat: Duration,
    /// A thread that shares nothing with the host.
    machine: Duration,
}

/// Makes 8 looping calls and then 2 calls that block their threads for
/// 3000 ms, all from the server's runtime.
async fn loop_and_block(guest: &Guest) -> Late {
    let done = Arc::new(AtomicBool::new(false));
    let machine = std::thread::spawn({
        let done = Arc::clone(&done);
        move || {
            let sleep = Duration::from_millis(10);
            let mut worst = Duration::ZERO;
            while !done.load(Ordering::Relaxed) {
                let start = Instant::now();
                std::thread::sleep(sleep);
                worst = worst.max(start.elapsed().saturating_sub(sleep));
            }
            worst
        }
    });
    let (beats, heartbeat) = mpsc::channel();
    let heart = tokio::spawn(async move {
        let sleep = Duration::from_millis(50);
        loop {
            let start = Instant::now();
            tokio::time::sleep(sleep).await;
            let _ = beats.send(start.elapsed().saturating_sub(sleep));
        }
    });

    // The driver work of an earlier run can still hold slots.
    let add_on = guest.another_add_on();
    let timed = |export, params: (u32, u32), limit| {
        let (runtime, add_on) = (Arc::clone(&guest.runtime), Arc::clone(&add_on));
        async move {
            let deadline = Instant::now() + limit;
            let ended: Result<u32, _> = match params {
                (0, 0) => call(&runtime, &add_on, limit, export, ()).await,
                params => call(&runtime, &add_on, limit, export, params).await,
            };
            let late = deadline.elapsed();
            assert_eq!(ended, Err(CallError::Timeout));
            late
        }
    };
    let mut worst = Duration::ZERO;
    for (count, export, params, limit) in [
        (8, "spin", (0, 0), Duration::from_millis(500)),
        (2, "block", (3000, 3000), Duration::from_millis(100)),
    ] {
        let calls: JoinSet<Duration> = (0..count).map(|_| timed(export, params, limit)).collect();
        worst = calls
            .join_all()
            .await
            .into_iter()
            .fold(worst, Duration::max);
    }

    heart.abort();
    let _ = heart.await;
    done.store(true, Ordering::Relaxed);
    Late {
        call: worst,
        heartbeat: heartbeat.iter().max().expect("a beat"),
        machine: machine.join().unwrap(),
    }
}

/// A run counts against the host only when the machine was quiet. The
/// `machine` thread shows that: other programs that hold every CPU make it
/// late too, and nothing in the host can.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_end_on_time_and_leave_the_servers_runtime_alone() {
    const BOUND: Duration = Duration::from_millis(250);
    const QUIET: Duration = Duration::from_millis(50);
    let _machine = MACHINE.write().await;
    let guest = Guest::start();
    for _ in 0..20 {
        let late = loop_and_block(&guest).await;
        println!("{late:?}");
        if late.call <= BOUND && late.heartbeat <= BOUND {
            return;
        }
        assert!(late.machine > QUIET, "{late:?}");
    }
    panic!("the machine was busy in every run");
}

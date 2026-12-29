//! The spike's checks and measurements. The limits here come from the check of milestone M-A.

use crate::budget::CALL_BYTES;
use crate::caps;
use crate::hostile;
use crate::process::{memory, mib};
use crate::runtime::{
    AddOnRuntime, Call, Ended, LoadError, Loaded, Reply, Scope, SqlError, config,
};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::time::Instant;
use wasmtime::Engine;
use wasmtime::component::{Component, Linker};

/// How far from its deadline a call may end, and how late the server's heartbeat may be.
const LATE: Duration = Duration::from_millis(250);
const HEARTBEAT: Duration = Duration::from_millis(50);
const SERVER_WORKERS: usize = 4;
/// What a store may hold beside its budget: the fiber stack and `wasmtime`'s own data.
const BESIDE_BUDGET: usize = 8 << 20;

type Check = fn(&mut Report, Vec<u8>);

pub const ALL: &[(&str, Check)] = &[
    ("diag-store", |_, c| diag(c, 0)),
    ("diag-instance", |_, c| diag(c, 1)),
    ("diag-hello", |_, c| diag(c, 2)),
    ("diag-trap", |_, c| diag(c, 3)),
    ("hello-and-permit", hello_and_permit),
    ("budget-growing-memories", |r, _| {
        budget(r, &hostile::memories(1, 999), true)
    }),
    ("budget-declared-memories", |r, _| {
        budget(r, &hostile::memories(1000, 0), false)
    }),
    ("budget-filled-tables", |r, _| {
        budget(r, &hostile::filled_tables(), false)
    }),
    ("budget-memory-and-tables", |r, _| {
        budget(r, &hostile::memory_and_growing_tables(), true)
    }),
    ("server-runtime", server_runtime),
    ("loop-deadline", loop_deadline),
    ("memory-after-traps", memory_after_traps),
    ("older-minor-version", |r, _| older_minor_version(r)),
    ("empty-context", empty_context),
    ("pure-call", pure_call),
    ("caps-refuse-item-12", |r, _| caps_refuse(r)),
    ("measure-hello", measure_hello),
    ("compile-at-body-cap", |r, _| {
        compile(r, &hostile::blocks_and_locals(4676, 16, 1))
    }),
    ("compile-at-locals-cap", |r, _| {
        compile(r, &hostile::blocks_and_locals(1000, 1000, 1))
    }),
    ("compile-at-body-and-locals-caps", |r, _| {
        compile(r, &hostile::blocks_and_locals(3600, 1000, 1))
    }),
    ("compile-at-every-cap", |r, _| {
        compile(r, &hostile::blocks_and_locals(3600, 1000, 63))
    }),
    ("compile-branch-tables", |r, _| {
        compile(r, &hostile::branch_tables(400, 1000, 60))
    }),
    ("wide-blocks", |r, _| wide_blocks(r)),
];

#[derive(Default)]
pub struct Report {
    pub failed: bool,
}

impl Report {
    fn check(&mut self, passed: bool, what: String) {
        println!("{} {what}", if passed { "pass" } else { "FAIL" });
        self.failed |= !passed;
    }
}

fn runtime() -> AddOnRuntime {
    AddOnRuntime::new().expect("the runtime starts")
}

fn load(runtime: &AddOnRuntime, component: &[u8]) -> Loaded {
    runtime
        .load(component)
        .unwrap_or_else(|e| panic!("the hello component loads: {e}"))
}

fn binary(text: &str) -> Vec<u8> {
    wat::parse_str(text).expect("the text format parses")
}

fn after(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms)
}

fn hello_and_permit(report: &mut Report, component: Vec<u8>) {
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    let run = |call| {
        runtime
            .handle()
            .block_on(runtime.call(&loaded, call, after(1000)))
    };

    let hello = run(Call::Hello("deployarr".to_string()));
    report.check(
        matches!(&hello, Ended::Returned(Reply::Text(t)) if t == "hello, deployarr"),
        format!("the hello component answers: {hello:?}"),
    );
    let granted = run(Call::GrantedQuery { block_ms: 10 });
    report.check(
        matches!(granted, Ended::Returned(Reply::Query(Ok(10)))),
        format!("permit allows the host import in a Granted call: {granted:?}"),
    );
    let pure = run(Call::PureQuery);
    report.check(
        matches!(pure, Ended::Returned(Reply::Query(Err(SqlError::Denied)))),
        format!("permit denies the host import in a Pure call: {pure:?}"),
    );
}

/// Instantiates an attack on the memory budget. `instantiates` says whether the attack asks for
/// memory with an instruction that can fail, or with a declaration that the instance needs.
fn budget(report: &mut Report, attack: &str, instantiates: bool) {
    let runtime = runtime();
    let component = runtime.compile(&binary(attack));
    let component = component.unwrap_or_else(|e| panic!("the attack compiles: {e}"));
    let before = memory().resident;
    let mut store = runtime.store(Scope::Granted, after(30_000));
    let instance = runtime
        .handle()
        .block_on(runtime.linker().instantiate_async(&mut store, &component));
    let held = memory().resident.saturating_sub(before);
    let outcome = match &instance {
        Ok(_) => "instantiated".to_string(),
        Err(e) => format!("refused the instance: {}", e.root_cause()),
    };
    let budget = &store.data().budget;
    report.check(
        instance.is_ok() == instantiates && budget.refusals > 0,
        format!("the host {outcome}, with {} refusals", budget.refusals),
    );
    report.check(
        budget.used <= CALL_BYTES,
        format!(
            "the budget granted {} of {}",
            mib(budget.used),
            mib(CALL_BYTES)
        ),
    );
    report.check(
        held <= CALL_BYTES + BESIDE_BUDGET,
        format!("the store holds {} of resident memory", mib(held)),
    );
}

/// Runs `calls` at once on the add-on runtime and prints when each one ended, as its caller on
/// the server's runtime sees it.
async fn end_near_deadline(
    report: &mut Report,
    runtime: &Arc<AddOnRuntime>,
    loaded: &Arc<Loaded>,
    calls: Vec<Call>,
    deadline_ms: u64,
) {
    let callers: Vec<_> = calls
        .into_iter()
        .map(|call| {
            let (addons, loaded) = (runtime.clone(), loaded.clone());
            let handle = runtime.handle().clone();
            tokio::spawn(async move {
                let deadline = after(deadline_ms);
                let call = async move { addons.call(&loaded, call, deadline).await };
                let ended = handle.spawn(call).await.expect("the call does not panic");
                let now = Instant::now();
                let away = (now - deadline).max(deadline - now);
                (ended, away, now >= deadline)
            })
        })
        .collect();
    for caller in callers {
        let (ended, away, late) = caller.await.expect("the caller does not panic");
        report.check(
            away <= LATE && !matches!(ended, Ended::Returned(Reply::Query(Ok(_)))),
            format!(
                "a call with a deadline of {deadline_ms} ms ended {:.1} ms {} it: {ended:?}",
                away.as_secs_f64() * 1e3,
                if late { "after" } else { "before" },
            ),
        );
    }
}

fn server_runtime(report: &mut Report, component: Vec<u8>) {
    let addons = Arc::new(runtime());
    let loaded = Arc::new(load(&addons, &component));
    let server = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(SERVER_WORKERS)
        .enable_all()
        .build()
        .expect("the server's runtime starts");

    let done = Arc::new(AtomicBool::new(false));
    let heartbeat = server.spawn({
        let done = done.clone();
        async move {
            let (mut beats, mut latest) = (0, Duration::ZERO);
            while !done.load(Ordering::Relaxed) {
                let due = Instant::now() + HEARTBEAT;
                tokio::time::sleep_until(due).await;
                latest = latest.max(due.elapsed());
                beats += 1;
            }
            (beats, latest)
        }
    });
    let (beats, latest) = server.block_on(async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let looping = vec![Call::Spin; 8];
        end_near_deadline(report, &addons, &loaded, looping, 3000).await;
        let blocking = vec![Call::GrantedQuery { block_ms: 3000 }; 2];
        end_near_deadline(report, &addons, &loaded, blocking, 100).await;
        // The two driver threads still block here, so the heartbeat runs beside them.
        tokio::time::sleep(Duration::from_millis(3000)).await;
        done.store(true, Ordering::Relaxed);
        heartbeat.await.expect("the heartbeat does not panic")
    });
    report.check(
        latest <= LATE,
        format!(
            "the latest of {beats} heartbeats was {:.1} ms late",
            latest.as_secs_f64() * 1e3
        ),
    );
}

fn loop_deadline(report: &mut Report, component: Vec<u8>) {
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    // The server passes one deadline for both. Here one of them is far away, so only the other
    // can end the call.
    for (epoch_ms, timeout_ms) in [(1000, 20_000), (20_000, 1000)] {
        let (epoch, timeout) = (after(epoch_ms), after(timeout_ms));
        let call = runtime.call_with(&loaded, Call::Spin, epoch, timeout);
        let ended = runtime.handle().block_on(call);
        let late = epoch.min(timeout).elapsed();
        report.check(
            matches!(
                (&ended, epoch < timeout),
                (Ended::Interrupted, true) | (Ended::TimedOut, false)
            ) && late <= LATE,
            format!(
                "an epoch deadline of {epoch_ms} ms and a timeout of {timeout_ms} ms ended an endless loop {:.1} ms late: {ended:?}",
                late.as_secs_f64() * 1e3
            ),
        );
    }
}

fn memory_after_traps(report: &mut Report, component: Vec<u8>) {
    const BYTES: u32 = 8 << 20;
    const ROUNDS: usize = 10;
    /// How much the calls after the first 1000 may add. A leak of 256 bytes a call adds more.
    const GROWTH: usize = 2 << 20;
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    let mut trapped = 0;
    let mut resident = vec![memory().resident];
    for _ in 0..ROUNDS {
        runtime.handle().block_on(async {
            for _ in 0..1000 {
                let call = Call::TouchAndAbort { bytes: BYTES };
                let ended = runtime.call(&loaded, call, after(5000)).await;
                // `abort` compiles to an `unreachable` instruction.
                if matches!(ended, Ended::Trapped(e) if e.contains("unreachable")) {
                    trapped += 1;
                }
            }
        });
        resident.push(memory().resident);
    }
    let line: Vec<_> = resident.iter().map(|bytes| mib(*bytes)).collect();
    report.check(
        trapped == ROUNDS * 1000 && resident[ROUNDS].saturating_sub(resident[1]) <= GROWTH,
        format!(
            "{trapped} of {} calls wrote to {} and trapped. Resident memory at the start and after each 1000 calls, in MiB: {}",
            ROUNDS * 1000,
            mib(BYTES as usize),
            line.join(", ").replace(" MiB", "")
        ),
    );
}

fn older_minor_version(report: &mut Report) {
    let runtime = runtime();
    for (built, asked, links) in [
        ("1.0.0", "1.1.0", true),
        ("1.2.0", "1.0.0", true),
        ("1.0.0", "2.0.0", false),
    ] {
        let result = runtime
            .handle()
            .block_on(call_export(&runtime, built, asked));
        report.check(
            matches!(result, Ok(Some(7))) == links && matches!(result, Ok(None)) != links,
            format!("export built at {built}, host asks for {asked}: {result:?}"),
        );
    }
    for (built, served, links) in [
        ("1.0.0", "1.3.0", true),
        ("1.3.0", "1.0.0", true),
        ("2.0.0", "1.3.0", false),
    ] {
        let result = runtime
            .handle()
            .block_on(call_import(&runtime, built, served));
        let result = result.map_err(|e| e.to_string());
        report.check(
            if links {
                result == Ok(41)
            } else {
                result.is_err()
            },
            format!("import built at {built}, host serves {served}: {result:?}"),
        );
    }
}

/// Finds an export by another version than the component's, and calls the function in it.
async fn call_export(
    runtime: &AddOnRuntime,
    built: &str,
    asked: &str,
) -> wasmtime::Result<Option<u32>> {
    let text = format!(
        r#"(component
             (core module $m (func (export "f") (result i32) (i32.const 7)))
             (core instance $i (instantiate $m))
             (func $f (result u32) (canon lift (core func $i "f")))
             (instance $r (export "resolve" (func $f)))
             (export "deployarr:addon/resolver@{built}" (instance $r)))"#
    );
    let component = Component::from_binary(runtime.engine(), &binary(&text))?;
    let name = format!("deployarr:addon/resolver@{asked}");
    let Some(interface) = component.get_export_index(None, &name) else {
        return Ok(None);
    };
    let mut store = runtime.store(Scope::Granted, after(5000));
    let instance = runtime
        .linker()
        .instantiate_async(&mut store, &component)
        .await?;
    let function = instance
        .get_export_index(&mut store, Some(&interface), "resolve")
        .expect("the interface exports resolve");
    let resolve = instance.get_typed_func::<(), (u32,)>(&mut store, function)?;
    Ok(Some(resolve.call_async(&mut store, ()).await?.0))
}

/// Links an import against a host that serves another version, with one more function.
async fn call_import(runtime: &AddOnRuntime, built: &str, served: &str) -> wasmtime::Result<u32> {
    let text = format!(
        r#"(component
             (import "deployarr:sql/sql@{built}" (instance $sql (export "query" (func (result u32)))))
             (core func $q (canon lower (func $sql "query")))
             (core module $m
               (import "sql" "query" (func $q (result i32)))
               (func (export "run") (result i32) (call $q)))
             (core instance $qi (export "query" (func $q)))
             (core instance $i (instantiate $m (with "sql" (instance $qi))))
             (func (export "run") (result u32) (canon lift (core func $i "run"))))"#
    );
    let component = Component::from_binary(runtime.engine(), &binary(&text))?;
    let mut linker = Linker::new(runtime.engine());
    let mut sql = linker.instance(&format!("deployarr:sql/sql@{served}"))?;
    sql.func_wrap("query", |_, (): ()| Ok((41u32,)))?;
    sql.func_wrap("query-extra", |_, (): ()| Ok((0u32,)))?;
    let mut store = runtime.store(Scope::Granted, after(5000));
    let instance = linker.instantiate_async(&mut store, &component).await?;
    let run = instance.get_typed_func::<(), (u32,)>(&mut store, "run")?;
    Ok(run.call_async(&mut store, ()).await?.0)
}

fn empty_context(report: &mut Report, component: Vec<u8>) {
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    // The file, the folder, and the listener all exist on the host.
    let file = std::env::current_exe().expect("the path of this program");
    let folder = file.parent().expect("the program is in a folder");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port is free");
    listener
        .set_nonblocking(true)
        .expect("the listener does not block");
    let call = Call::Reach {
        file: file.display().to_string(),
        folder: folder.display().to_string(),
        address: listener
            .local_addr()
            .expect("the listener has a port")
            .to_string(),
    };
    let ended = runtime
        .handle()
        .block_on(runtime.call(&loaded, call, after(5000)));
    let Ended::Returned(Reply::Lines(lines)) = ended else {
        return report.check(false, format!("the guest did not answer: {ended:?}"));
    };
    report.check(
        lines.len() == 5,
        format!("the guest tried {} things", lines.len()),
    );
    for line in lines {
        report.check(line.starts_with("refused: "), line);
    }
    let accepted = listener.accept();
    report.check(
        accepted.is_err(),
        format!(
            "the host's listener got no connection: {:?}",
            accepted.err()
        ),
    );
}

fn pure_call(report: &mut Report, component: Vec<u8>) {
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    let mut read = |call: Call| {
        let mut runs = Vec::new();
        for _ in 0..2 {
            let call = runtime.call(&loaded, call.clone(), after(1000));
            match runtime.handle().block_on(call) {
                Ended::Returned(Reply::Reading(reading)) => runs.push(format!("{reading:?}")),
                ended => report.check(false, format!("the guest did not answer: {ended:?}")),
            }
        }
        println!("     {}", runs.join("\n     "));
        runs[0] == runs[1]
    };
    let pure = read(Call::PureRead);
    let granted = read(Call::GrantedRead);
    report.check(pure, "two Pure calls read the same values".to_string());
    report.check(
        !granted,
        "two Granted calls read different values, so the guest reads what the host gives it"
            .to_string(),
    );
}

fn caps_refuse(report: &mut Report) {
    let runtime = runtime();
    let component = binary(&hostile::blocks_and_locals(20_000, 20_000, 1));
    report.check(
        component.len() == 485_757,
        format!("the component of item 12 has {} bytes", component.len()),
    );
    println!("     {:?}", caps::largest(&component));
    let start = Instant::now();
    let refusal = match runtime.compile(&component) {
        Err(LoadError::Refused(refusal)) => Some(refusal.to_string()),
        _ => None,
    };
    let took = start.elapsed();
    report.check(
        refusal.is_some() && runtime.compiles() == 0,
        format!(
            "refused after {:.1} ms and {} compiles: {}",
            took.as_secs_f64() * 1e3,
            runtime.compiles(),
            refusal.unwrap_or_default()
        ),
    );
}

fn measure_hello(report: &mut Report, component: Vec<u8>) {
    const CALLS: usize = 2000;
    const HELD: usize = 64;
    let runtime = runtime();
    println!(
        "     {} bytes, {:?}",
        component.len(),
        caps::largest(&component)
    );

    let mut compiles = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        load(&runtime, &component);
        compiles.push(start.elapsed());
    }
    compiles.sort();
    println!(
        "     compile, 5 times: median {:.0} ms, longest {:.0} ms",
        compiles[2].as_secs_f64() * 1e3,
        compiles[4].as_secs_f64() * 1e3
    );

    let loaded = load(&runtime, &component);
    let result: wasmtime::Result<()> = runtime.handle().block_on(async {
        let mut times = Vec::with_capacity(CALLS);
        for _ in 0..CALLS {
            let start = Instant::now();
            let held = runtime.instantiate(&loaded).await?;
            times.push(start.elapsed());
            drop(held);
        }
        times.sort();
        let micros = |at: usize| times[at].as_secs_f64() * 1e6;
        println!(
            "     new store, WASI context, and instance, {CALLS} times: median {:.0} us, 99th percentile {:.0} us, longest {:.0} us",
            micros(CALLS / 2),
            micros(CALLS * 99 / 100),
            micros(CALLS - 1)
        );

        let before = memory().resident;
        let mut held = Vec::with_capacity(HELD);
        for _ in 0..HELD {
            let mut one = runtime.instantiate(&loaded).await?;
            one.call(Call::Hello("deployarr".to_string())).await?;
            held.push(one);
        }
        println!(
            "     memory per call: {} KiB resident, from {HELD} instances held after a call. The budget counts {} KiB.",
            memory().resident.saturating_sub(before) / HELD / 1024,
            held[0].budget_used() / 1024
        );
        Ok(())
    });
    report.check(result.is_ok(), format!("the measurement ran: {result:?}"));
}

/// Compiles a component that passes the caps in a process of its own, because the text format
/// of a large component takes more memory than some compiles.
fn compile(report: &mut Report, attack: &str) {
    let file = std::env::temp_dir().join(format!("spike-{}.wasm", std::process::id()));
    std::fs::write(&file, binary(attack)).expect("the component writes");
    let host = std::env::current_exe().expect("the path of this program");
    let status = Command::new(host).arg("compile").arg(&file).status();
    std::fs::remove_file(&file).expect("the component deletes");
    report.failed |= !status.expect("the compile starts").success();
}

/// Compiles one component and prints what it cost.
pub fn compile_one(report: &mut Report, component: &[u8]) {
    let runtime = runtime();
    println!(
        "     {} bytes, {:?}",
        component.len(),
        caps::largest(component)
    );
    let start = Instant::now();
    let result = runtime.compile(component);
    let took = start.elapsed();
    report.check(
        result.is_ok(),
        format!(
            "compiled in {:.2} s, with a peak of {} resident: {}",
            took.as_secs_f64(),
            mib(memory().peak),
            result.map_or_else(|e| e.to_string(), |_| "ok".to_string())
        ),
    );
}

/// Blocks that take and return many values cost the compiler a lot, and the caps do not see
/// them, so the runtime turns them off.
fn wide_blocks(report: &mut Report) {
    let small = binary(&hostile::wide_blocks(100));
    let engine = Engine::new(config().wasm_multi_value(true)).expect("the settings are valid");
    let start = Instant::now();
    let result = Component::from_binary(&engine, &small);
    println!(
        "     with multi-value on, {} bytes with 100 values per block compile in {:.2} s, with a peak of {} resident: {}",
        small.len(),
        start.elapsed().as_secs_f64(),
        mib(memory().peak),
        if result.is_ok() { "ok" } else { "refused" }
    );

    let large = binary(&hostile::wide_blocks(1000));
    println!(
        "     the caps on {} bytes with 1000 values per block: {:?}",
        large.len(),
        caps::check(&large)
    );
    let refusal = runtime().compile(&large).err().map(|e| e.to_string());
    report.check(
        refusal.is_some(),
        format!("the runtime refuses it: {}", refusal.unwrap_or_default()),
    );
}

fn diag(component: Vec<u8>, kind: u32) {
    let runtime = runtime();
    let loaded = load(&runtime, &component);
    let mut line = String::new();
    for _ in 0..=10 {
        let m = memory();
        line += &format!(
            " {:.2}/{:.2}",
            m.resident as f64 / 1048576.0,
            m.private as f64 / 1048576.0
        );
        runtime.handle().block_on(async {
            for _ in 0..20_000 {
                match kind {
                    0 => drop(runtime.store(Scope::Granted, after(5000))),
                    1 => drop(runtime.instantiate(&loaded).await),
                    2 => drop(
                        runtime
                            .call(&loaded, Call::Hello("x".into()), after(5000))
                            .await,
                    ),
                    _ => drop(
                        runtime
                            .call(&loaded, Call::TouchAndAbort { bytes: 65536 }, after(5000))
                            .await,
                    ),
                }
            }
        });
    }
    println!("resident/private MiB every 20000: {line}");
}

# Wasmtime 52.0.1 add-on runtime spike

This page records whether `wasmtime` holds the limits of the [add-on runtime](../architecture/add-ons.md#runtime) on Linux and on Windows. It covers the checks marked "Spike" in [M-A](../roadmap.md#m-a-add-on-host). Every check passed on both systems with `wasmtime` 52.0.1. Three results need a change in the design:

- `wasmtime` 50.0.5 leaks memory on every call on Windows. So does 48.0.12, the long-term support release, by its source. See [Memory after traps](#memory-after-traps).
- The three compile caps refuse the component of item 12. They do not bound a compile. See [What the caps do not bound](#what-the-caps-do-not-bound).
- The memory budget does not see the handles that a guest makes the host keep. See [Memory outside the budget](#memory-outside-the-budget).

## Sources

| Label | Source | Version | How it was obtained |
| --- | --- | --- | --- |
| lever | [`tools/addon-runtime-spike/`](../../tools/addon-runtime-spike/README.md) | on this page's branch | written for this page |
| ci | [Run 52566429187](https://github.com/Tsukidy/deployarr/actions/runs/52566429187) of the lever's workflow | 2026-12-29 | one component, built on Linux, then run on both systems |
| ci50 | [Run 52562318608](https://github.com/Tsukidy/deployarr/actions/runs/52562318608), the same host on `wasmtime` 50.0.5 with a temporary probe of memory growth | 2026-12-29 | the same workflow |
| manual | single runs on a 4-CPU Linux VM that other agents shared | 2026-12-29 | commands in the text |
| crates | crate sources under `~/.cargo/registry/src/` | the versions named in each citation | downloaded by Cargo |
| attacks | [Add-on design attacks on wasmtime 50.0.1](addon-design-attacks-wasmtime-50.0.1.md) | 2026-11-13 | the earlier page |

GitHub deletes a run's log after its retention period, so this page holds every figure it uses.

| Item | Version |
| --- | --- |
| `wasmtime`, `wasmtime-wasi` | 52.0.1 |
| `wasmparser` | 0.264.0, which is the version that `wasmtime` 52.0.1 reads components with |
| `tokio` | 1.55.1 |
| `wit-bindgen`, in the component | 0.64.1 |
| `rustc` | 1.99.1 |
| Linux in ci | GitHub's `ubuntu-26.04` image |
| Windows in ci | GitHub's `windows-2025-vs2026` image, Windows Server 2025, build 26100 |

### Why version 52.0.1

- The earlier pages name `wasmtime` 50.0.1, and so did [Add-ons](../architecture/add-ons.md#runtime) before this spike. They named no version of `wasmparser` for the caps.
- The spike first ran on 50.0.5, the newest patch of that release. It leaked on Windows, as [Memory after traps](#memory-after-traps) shows.
- 52.0.1 was the newest release on 2026-12-29. A release is supported for 2 months, and one whose number is a multiple of 12 for 24 months ([Wasmtime's release process](https://docs.wasmtime.dev/stability-release.html)). 50.0.0 came out in October 2026, so its support ends with 2026.

## How the spike runs a call

One call makes a new store, WASI context, and instance, and then drops them (lever `host/src/runtime.rs`).

- Calls run on a `tokio` runtime with 4 workers of its own.
- An engine thread ticks the epoch every 10 ms. At each tick the epoch callback yields with `tokio::task::yield_now`, and past the call's deadline it traps.
- A `tokio` timeout with the same deadline wraps the whole call.
- A `ResourceLimiter` grants bytes to memories and tables from one budget of 64 MiB. A table element counts as 8 bytes (lever `host/src/budget.rs`).
- The one host import checks `permit` first. Its work blocks a thread, so it runs under `spawn_blocking`, and the wrapper stops waiting at the deadline.
- `wasmtime` is built without its `gc`, `threads`, and `parallel-compilation` features, and with multi-value turned off.

## Results of the checks

Each row held on both systems (ci).

| Check | Linux | Windows |
| --- | --- | --- |
| The same `.wasm` file runs. Its SHA-256 starts with `7e8679ca71b9e2b7`. | yes | yes |
| 16 core instances that each grow a 1-page memory by 999 pages | 63.4 MiB granted, 15 refusals, 65.3 MiB resident | 63.4 MiB granted, 15 refusals, 63.7 MiB resident |
| 16 core instances that each declare 1000 pages | second instance refused, 64.5 MiB resident | second instance refused, 62.8 MiB resident |
| 8 tables of 30,000,000 elements that a start function fills | first table refused, 0.2 MiB resident | first table refused, 0.2 MiB resident |
| A 20 MiB memory, and 8 tables that a start function grows by 1,250,000 elements each and fills | 58.1 MiB granted, 4 refusals, 59.9 MiB resident | 58.1 MiB granted, 4 refusals, 58.4 MiB resident |
| 8 looping calls with a deadline of 3000 ms | end 9.1 to 19.9 ms late | end 30.6 to 31.5 ms late |
| 2 calls into a host function that blocks its thread for 3000 ms, with a deadline of 100 ms | end 1.6 and 1.9 ms late | both end 1.9 ms late |
| The latest 50 ms heartbeat on the server's runtime of 4 workers, during those 10 calls and for 3 s after | 4.5 ms | 26.0 ms |
| An endless loop, with only the epoch deadline near | trap 1.6 ms late | trap 2.4 ms late |
| An endless loop, with only the `tokio` timeout near | timeout 8.9 ms late | timeout 11.5 ms late |
| 3000 calls that write to 8 MiB and trap. Resident memory after 1000 and after 3000 calls | 24.8 and 24.8 MiB | 13.5 and 13.5 MiB |
| 120,000 calls that write to 64 KiB and trap. Resident memory after 40,000 and after 120,000 calls | 24.7 and 24.7 MiB | 13.7 and 13.7 MiB |
| An export built at 1.0.0 links for a host that asks for 1.1.0, and 1.2.0 for 1.0.0. An export at 1.0.0 is not found for 2.0.0. | yes | yes |
| An import built at 1.0.0 links to a host that serves 1.3.0, and 1.3.0 to 1.0.0. An import of 2.0.0 is refused by 1.3.0. | yes | yes |
| The empty context refuses to open the host's own program file, list its folder, connect to a listener on the host, and resolve `localhost`. It holds no environment variable. | yes | yes |
| Two `Pure` calls read the same wall clock, monotonic clock, and 32 random bytes | yes | yes |
| `permit` denies the host import to a `Pure` call and allows it to a `Granted` call | yes | yes |
| The component of item 12 is refused before any compile | yes | yes |

- A late call or heartbeat fails its check at 250 ms.
- Resident memory of a store over the budget by more than 8 MiB fails its check. The extra covers the call's own stack and `wasmtime`'s data, which the budget does not count.
- The two `Pure` calls also read the same 32 bytes on Linux as on Windows. The host seeds `StdRng` of `rand` 0.10.5. Its docs do not promise the same output from another version of the crate.
- As a control, two `Granted` calls read different values from the same export code.
- `UpdateDeadline::YieldCustom` with a tick of 10 ms ended every looping call close to its deadline. The earlier run ticked every 100 ms, and its calls ended up to 0.4 s late ([attacks, item 8](addon-design-attacks-wasmtime-50.0.1.md#item-8-add-on-calls-can-starve-the-servers-runtime)). The two runs differ in more than the tick, so the cause is inferred.

### Memory after traps

On `wasmtime` 50.0.5, each call on Windows left memory behind (ci50, job `Spike (Windows)`). Each row ran 200,000 times. The figures are resident memory after the first 20,000 and after the last.

| What ran | Windows | Growth for each run |
| --- | --- | --- |
| A new store, with no instance | 13.89 to 13.89 MiB | none |
| A new store and instance | 14.70 to 25.83 MiB | 65 bytes |
| A call that returns | 15.46 to 34.76 MiB | 112 bytes |
| A call that writes to 64 KiB and traps | 15.45 to 34.74 MiB | 112 bytes |

- The trap is not the cause, because a call that returns leaks as much.
- On Linux the same probe stayed at 22.1 to 22.3 MiB in all four rows (manual).
- `wasmtime` runs each async entry into a guest on a fiber. A call makes two entries, one to instantiate and one to call. On Windows, 50.0.5 keeps the fiber's boxed closure in a variable of a function that never returns, so the box is never freed (crates `wasmtime-internal-fiber-50.0.5/src/windows.rs:90-101`). Version 52 moves the closure out of its box first, and its comment says that the box "would leak" otherwise (crates `wasmtime-internal-fiber-52.0.1/src/windows.rs:164-167`).
- `wasmtime-internal-fiber` 48.0.12 and 51.0.2 have the same line as 50.0.5, and 52.0.0 has the fix (read from the crates). None of the three ran here.
- The spike's own check first allowed 2 MiB of growth over 9000 calls, and 50.0.5 passed it. The check now makes 120,000 calls and allows 13 bytes for each call after the first 40,000. 52.0.1 passes it with no growth.

## Compile caps

The host counts with `wasmparser` before any compile. It looks at every module in the component, nested ones included (lever `host/src/caps.rs`).

| Cap | Value | Largest in the components of the [SQL prototype](wasmtime-50.0.1.md) | In the hello component |
| --- | --- | --- | --- |
| Size of the component | 4 MiB, 4,194,304 bytes | 4,140,585 bytes, `mysql-async` | 194,281 bytes |
| One function body | 64 KiB, 65,536 bytes | 48,764 bytes, `tiberius` without TLS | 5,788 bytes |
| Locals of one function | 1000 | 270, `mysql-async` and `sqlx` for PostgreSQL | 16 |

- The caps are round numbers over the largest values that the prototype's components reach (manual, `spike-host compile <file>` on `mysql-async`, `sqlx-postgres`, and `tiberius-notls`). Those components hold a whole SQL client, which the design keeps out of an add-on. M-A measures the in-tree add-ons, and the caps can move then.
- The component of item 12 has 485,757 bytes, 20,000 blocks, and 20,000 locals. The design session's generator is lost, so the lever's generator makes a component of the same size and counts (lever `host/src/hostile.rs`, `blocks_and_locals`). The host refuses it for its body of 485,710 bytes.
- Without the caps, the same generator with 12,000 blocks and locals compiled in 7.2 s with a peak of 1997 MiB. With 20,000, `wasmtime` asked for one allocation of 13,153,337,360 bytes and aborted under a 12.5 GB address-space limit (manual).

This is the compile time and the peak resident memory of the whole process at each cap (ci). The functions have the shape of item 12.

| Component | Linux | Windows |
| --- | --- | --- |
| Body cap: one body of 65,532 bytes, with 16 locals | 0.06 s, 41.3 MiB | 0.09 s, 34.7 MiB |
| Locals cap: 1000 locals, with a body of 22,433 bytes | 0.04 s, 36.0 MiB | 0.06 s, 30.9 MiB |
| Body and locals caps: one body of 65,490 bytes, with 1000 locals | 0.40 s, 116.4 MiB | 0.74 s, 101.8 MiB |
| Every cap: 63 such functions, 4,126,478 bytes | 24.24 s, 191.5 MiB | 48.03 s, 177.3 MiB |

One thread compiles one function at a time, so memory follows the most expensive function and time follows the sum.

### What the caps do not bound

Two other shapes cost far more than the shape of item 12.

| Component | Size | Largest body, locals | Compile time | Peak memory |
| --- | --- | --- | --- | --- |
| 1000 blocks that each take and return 100 values | 10,558 bytes | 10,301 bytes, 0 | 0.28 s on Linux, 0.51 s on Windows (ci) | 717.6 MiB, 729.5 MiB |
| The same with 1000 values | 15,057 bytes | 13,001 bytes, 0 | 4.7 s (manual) | 7262 MiB |
| 60 branch tables over 400 blocks, with 1000 locals | 58,616 bytes | 58,576 bytes, 1000 | 11.49 s on Linux, 12.01 s on Windows (ci) | 706.1 MiB, 646.5 MiB |
| 20 branch tables over 1000 blocks, with 1000 locals | 62,256 bytes | 62,216 bytes, 1000 | 107.6 s (manual) | 1802 MiB |

- The first two need the multi-value feature. The spike turns it off with `Config::wasm_multi_value(false)`, and `wasmtime` then refuses them before it compiles a function. The hello component and the three prototype components still compile.
- The branch tables need no optional feature, and they pass every cap. A component within the size cap has room for 67 functions of the last shape. At 107.6 s each, that is 2 hours on one thread (inferred from the one function).
- Smaller caps move the cost and do not remove it. A body of 31,910 bytes with 200 locals and 10 branch tables over 1000 blocks took 13.5 s and 513 MiB (manual, on 50.0.5).
- This is the case that [Known limits](../architecture/add-ons.md#known-limits) names. The design's next step for it is a compile in a short-lived child process under a memory limit.

## Measurements

From ci. The hello component has 194,281 bytes. The runners share their hardware, so these are not benchmarks.

| Measurement | Linux | Windows |
| --- | --- | --- |
| Compile the hello component, 5 times | median 154 ms, longest 157 ms | median 262 ms, longest 274 ms |
| New store, WASI context, and instance, 2000 times | median 20 us, 99th percentile 51 us, longest 192 us | median 65 us, 99th percentile 123 us, longest 279 us |
| Resident memory of one call, from 64 instances held after a call | 28 KiB | 45 KiB |
| What the budget counts for that call | 1089 KiB | 1089 KiB |

- The budget counts what the guest declares. Most of it is stack and heap that the call never touches.
- The prototype's components compiled in 4.02 s (`mysql-async`), 3.02 s (`sqlx-postgres`), and 1.26 s (`tiberius-notls`), each on one thread (manual). The earlier page measured 1.04 s for `mysql-async` with TLS and about 0.6 to 0.7 s for `sqlx-postgres` ([sizes and times](wasmtime-50.0.1.md#sizes-and-times)). That host used `wasmtime`'s default features, which include `parallel-compilation`, so the difference is probably the number of threads (inferred).

### Memory outside the budget

`ResourceLimiter` "does not limit 100% of memory" that a store uses (crates `wasmtime-52.0.1/src/runtime/limits.rs:21`).

- A guest that leaks handles makes the host's `ResourceTable` grow. A hello component changed to leak 100,000 timer handles held 25,713 KiB in the host for each call, and the budget still counted 1089 KiB (manual). A store allows at most 100,000 component handles by default (crates `wasmtime-52.0.1/src/runtime/component/store.rs:37`), so that run was at the cap. A guest that leaks more timer handles traps. A later run on Linux, in a debug build, kept leaking timer handles. It trapped at that cap with 200,002 table entries and about 18 MiB in the host ([triage comment on #1386](https://github.com/Tsukidy/deployarr/issues/1386#issuecomment-8200644616)). The table has its own default cap of 1,000,000 entries (crates `wasmtime-52.0.1/src/runtime/component/resource_table.rs:93`), which leaked timer handles do not reach. `ResourceTable::set_max_capacity` lowers the table's cap.
- One call from the guest to the host may copy 128 MiB into host memory by default (crates `wasmtime-52.0.1/src/runtime/component/store.rs:31`). `Store::set_hostcall_fuel` lowers that.

## Not tested

- The two versions with the leak, 48.0.12 and 51.0.2.
- A compile in a child process.
- Components that hold nested components. The caps look into them, but no attack uses the adapters that `wasmtime` compiles between them.
- Other shapes that are expensive to compile. The page lists what a short search found, not a worst case.
- More than 10 calls at once, and more than one add-on.
- SQL Server and every other real driver. A thread that sleeps stands in for the driver.

## What changes in deployarr

1. Pin `wasmtime` 52 or later. Do not use the 48 release on Windows until a patch of it frees the closure. Run this spike's workflow on each new version before the server takes it ([Memory after traps](#memory-after-traps)).
2. Set the compile caps to 4 MiB for the component, 64 KiB for one function body, and 1000 locals for one function. Measure the in-tree add-ons against them ([Compile caps](#compile-caps)).
3. Turn multi-value off with `Config::wasm_multi_value(false)` ([What the caps do not bound](#what-the-caps-do-not-bound)).
4. Do not rely on the caps to bound a compile. Compile in a short-lived child process with a memory limit and a time limit, or accept that an approved package can stop the server ([What the caps do not bound](#what-the-caps-do-not-bound)).
5. Build `wasmtime` without `gc`, `threads`, and `parallel-compilation`. Add-ons need neither of the first two, and `wasmtime` does not ask the budget about a shared memory (crates `wasmtime-52.0.1/src/runtime/limits.rs:45-47`). Without the third, one compile uses one thread.
6. Cap the entries of each call's `ResourceTable`, and lower the hostcall limit, beside the memory budget ([Memory outside the budget](#memory-outside-the-budget)).
7. Tick the epoch every 10 ms ([Results of the checks](#results-of-the-checks)).
8. Hold an add-on's concurrency slot until its driver work ends, not until its call ends. The two blocked threads outlive their calls by 2.9 s here, because `tokio` cannot stop a `spawn_blocking` task that has started (crates `tokio-1.55.1/src/task/blocking.rs:108-110`). Otherwise a guest that keeps timing out in a slow driver piles up threads (inferred).
9. Keep the `Pure` scope and its promise. `wasmtime-wasi` supplies the fixed clocks and the seeded randomness ([Results of the checks](#results-of-the-checks)).

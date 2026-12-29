# Run the add-on runtime spike

This spike checks whether `wasmtime` holds the limits that the [add-on design](../../docs/architecture/add-ons.md#runtime) sets, on Linux and on Windows. [Add-on runtime spike on wasmtime 50.0.5](../../docs/research/wasmtime-50.0.5-runtime-spike.md) records the results. The spike is throwaway, and deployarr shares no code with it.

## What it contains

| Path | Holds |
| --- | --- |
| `wit/spike.wit` | The contract between the host and the component |
| `guest/` | The "hello" component, for `wasm32-wasip2` |
| `host/src/runtime.rs` | The embedding: its own `tokio` runtime, a new store for each call, the epoch callback, the empty WASI context, `permit`, and the wrapper for blocking driver work |
| `host/src/budget.rs` | The `ResourceLimiter` that sums every memory and table |
| `host/src/caps.rs` | The `wasmparser` caps and their values |
| `host/src/hostile.rs` | The attack components, as text |
| `host/src/checks.rs` | The checks and the measurements |

The folder is a Cargo workspace of its own, so it adds no dependency to the deployarr workspace. The `Add-on runtime spike` workflow runs it on a pull request that changes this folder. The workflow builds the component once, on Linux, and runs that one file on Linux and on Windows.

## Run the spike

Requirements:

- Rust through `rustup`. The repository's `rust-toolchain.toml` picks the version.
- A C compiler, which `wasmtime` needs.
- 2 GB of free memory.

From this folder, set `CARGO_TARGET_DIR` to a folder outside the repository. Then build the component and the host:

```bash
rustup target add wasm32-wasip2
cargo build --release --locked -p spike-guest --target wasm32-wasip2
cargo build --release --locked -p spike-host
```

Run every check and measurement:

```bash
"$CARGO_TARGET_DIR/release/spike-host" "$CARGO_TARGET_DIR/wasm32-wasip2/release/spike_guest.wasm"
```

The build took 6 minutes and the run took 2 minutes on a 4-CPU cloud VM that other agents shared.

Each check runs in its own process and prints lines that start with `pass` or `FAIL`. The last section, `### result`, names each check that failed. The program exits with code 1 when any check failed.

To run one check, add its name:

```bash
"$CARGO_TARGET_DIR/release/spike-host" "$CARGO_TARGET_DIR/wasm32-wasip2/release/spike_guest.wasm" server-runtime
```

To measure another component against the caps, and compile it when it passes them:

```bash
"$CARGO_TARGET_DIR/release/spike-host" compile other.wasm
```

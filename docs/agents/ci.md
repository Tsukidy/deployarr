# CI checks

This page lists each check that a pull request runs, the command that runs it locally, and what the command needs first. The [Rust](../../.github/workflows/rust.yml), [Tools](../../.github/workflows/tools.yml), and [Docs](../../.github/workflows/docs.yml) workflows run on every pull request, drafts included, and on every push to `main`. A change to one of these workflows updates this page in the same pull request. [Check CI on `main`](issue-tracker.md#check-ci-on-main) says how to read their result after a merge.

Run each command from the repository root unless its row says otherwise. `rustup` installs the toolchain that `rust-toolchain.toml` pins. Every build of the server or the agent also needs a C compiler, for `aws-lc-sys` and the bundled SQLite. "Nothing more" in the last column means that these, or Python 3, are enough. A cloud session runs Linux, so it reads the result of a Windows check from the pull request's CI run.

| Check | Local command | OS | Install first |
| --- | --- | --- | --- |
| Rust: formatting | `cargo fmt --check` | Linux, Windows | Nothing more |
| Rust: lint | `cargo clippy --workspace --all-targets -- -D warnings` | Linux, Windows | Nothing more |
| Rust: tests | `cargo test --workspace` | Linux, Windows | On Linux, the packages `wimtools`, `7zip`, `xorriso`, and `genisoimage`, because the server's OS image and ISO tests run `wimlib-imagex` and 7-Zip on files that they build |
| Rust: doc links | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` | Linux | Nothing more |
| Rust: `deployarr-core` for wasm32 | `cargo build -p deployarr-core --target wasm32-unknown-unknown` | Linux | `rustup target add wasm32-unknown-unknown` |
| Rust: `deployarr-core` without `std` | `cargo build -p deployarr-core --target x86_64-unknown-none` | Linux | `rustup target add x86_64-unknown-none`. The target ships no `std`, so the build fails when `deployarr-core` or a dependency needs `std`. |
| Rust: web UI build | `cargo xtask ui` | Linux | `rustup target add wasm32-unknown-unknown` |
| Rust: `deployarr-ui` lint for wasm32 | `cargo clippy -p deployarr-ui --target wasm32-unknown-unknown -- -D warnings` | Linux | `rustup target add wasm32-unknown-unknown`. The workspace lint skips the code that only the wasm32 build has. |
| Rust: proxyDHCP in network namespaces | `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=sudo cargo test -p deployarr-pxe namespaces -- --ignored` | Linux | Root through `sudo`, and the `ip` command from the package `iproute2` |
| Rust: server as a systemd unit | The step "Run the server as a systemd unit" in `rust.yml` | Linux | `cargo test --workspace` and `cargo xtask ui` first, and a throwaway machine with systemd and `sudo`. The step installs and removes the unit. |
| Rust: server release build | `cargo build --release -p deployarr-server` | Linux | Nothing more |
| Rust: agent release build | `cargo build --release -p deployarr-agent` | Windows | Nothing more |
| Rust: agent manifest | `cargo xtask agent-manifest target/release/deployarr-agent.exe` | Windows | The agent release build. The check fails when the exe embeds no manifest that declares Windows 10. |
| Rust: agent imports | `cargo xtask agent-imports target/release/deployarr-agent.exe` | Windows | The agent release build. The check fails when the agent imports a module that base WinPE or the full OS of the oldest releases lacks. See [Import check](../architecture/agent.md#import-check). |
| Rust: agent service | `cargo test -p deployarr-agent --test service -- --ignored` | Windows | `cargo test --workspace` first, an administrator, and a throwaway machine with no deployment at the agent's fixed paths. The tests install the `DeployarrAgent` service and run deployments at those paths. |
| Rust: server service | `cargo test -p deployarr-server --test windows_service -- --ignored` | Windows | An administrator, and a throwaway machine with no `DeployarrServer` or `DeployarrServerBadConfig` service and no `DeployarrServer` event source. The tests install and delete both services. |
| Rust: proxyDHCP on the machine's adapters | `cargo test -p deployarr-pxe windows -- --ignored --nocapture` | Windows | A network adapter that can broadcast |
| Tools: repository tools | `python3 -m unittest discover -s tools -p 'test_*.py'` | Linux | Nothing more |
| Tools: PXE prototype | `python3 -m unittest` in `tools/pxe-prototype`. CI also runs it on Python 3.10. | Linux | Nothing more |
| Tools: PXE prototype on a lab-like network | `sudo python3 -m unittest -v test_lab` in `tools/pxe-prototype` | Linux | Python 3.12 or later, root, and the `ip` command from the package `iproute2`. Without them the tests skip. |
| Tools: lab script lint | `shellcheck -x tools/lab/*.sh` | Linux | The package `shellcheck` |
| Tools: lab check summary and run harness | `python3 -m unittest` in `tools/lab` | Linux | Nothing more |
| Docs: links, anchors, dashes, quotes, and agent file size | `python3 tools/check_docs.py` | Linux | Nothing more |

## Check that CI does not run

`cargo xtask agent-clippy` lints `deployarr-agent` for `x86_64-pc-windows-msvc` on any host. Run it before you push agent changes from Linux, because the workspace lint on Linux skips the Windows code. It needs `rustup target add x86_64-pc-windows-msvc`. It does not link or run tests, so a pass is not a Windows build.

## Workflows with a path filter

These run only when a pull request changes their paths, or when someone starts them by hand.

| Workflow | Runs when a pull request changes | What it checks |
| --- | --- | --- |
| [BCD](../../.github/workflows/bcd.yml) | `tools/bcd/`, `crates/deployarr-pxe/bcd/`, or the workflow | On Windows, `tools/bcd/New-BcdStores.ps1` creates the BCD stores with the expected elements, and the committed templates match fresh ones |
| [Add-on runtime spike](../../.github/workflows/addon-runtime-spike.yml) | `tools/addon-runtime-spike/` or the workflow | The spike's code is formatted, its component builds on Linux, and its host's checks pass on Linux and Windows |

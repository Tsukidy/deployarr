# Crate layout

```
crates/
	deployarr-core     task sequence model, compiler, conditions, variables, templates,
	                   identity rules, the form language, the add-on lifecycle planner,
	                   API types. No I/O. no_std with alloc. Builds for
	                   Linux, Windows, wasm32, and x86_64-unknown-none.
	deployarr-engine   interpreter, state file, journal, and resume logic over an Executor trait
	deployarr-inf      INF parser and hardware ID index
	deployarr-smbios   SMBIOS table parser
	deployarr-pxe      proxyDHCP and TFTP
	deployarr-server   server binary, which also builds the boot images
	deployarr-agent    Windows agent binary
	deployarr-ui       Leptos web UI
	deployarr-addons   the add-on host. Its public items are `AddOnHost`, and the `Deps`
	                   that it opens with
	deployarr-addon-sdk  what an add-on author builds against: one trait with default
	                   bodies, the generated WIT bindings, and deployarr-core's types
	deployarr-addon-sdk-macros  the SDK's `export!` macro
	deployarr-addon-fixtures  test only: the fixture add-ons, and the helper that
	                   builds them
wit/                 the add-on API: one WIT package per capability, levels.toml,
                     and PENDING_CHANGES.md
addons/              the in-tree add-ons, each a crate built for wasm32-wasip2.
                     Not built yet
xtask/               build tooling. Packaging, and the
                     `addon new`, `addon pack`, and `addon sign` commands
                     are not built yet
```

[#995](https://github.com/Tsukidy/deployarr/issues/995) adds `addon new` and `addon pack`, and [#996](https://github.com/Tsukidy/deployarr/issues/996) adds `addon sign`. [#1030](https://github.com/Tsukidy/deployarr/issues/1030) is the first in-tree add-on.

`cargo xtask` has these commands today:

- `agent-clippy` runs clippy on `deployarr-agent` for `x86_64-pc-windows-msvc` on any host. It does not link or run tests, so a pass is not a Windows build.
- `agent-imports <exe>` runs the [import check](agent.md#import-check).
- `agent-manifest <exe>` checks the manifest that [Executable and manifest](agent.md#executable-and-manifest) describes.
- `ui [--out <dir>]` builds the web UI, as [Build and serve](web-ui.md#build-and-serve) says.

`deployarr-core` is `no_std` with `alloc`, so library code that names `std` does not compile. That rules out files, sockets, processes, environment variables, standard input and output, threads, and the clock. It also forbids unsafe code, so it cannot call the operating system through an `extern` block. Its unit tests may use `std`, which the crate root grants them with `cfg_attr(not(test), no_std)`. Every dependency must build without `std`, so the manifest turns off default features that pull it in. CI builds the crate for `x86_64-unknown-none`, a target that ships no `std`. That build fails when library code or a dependency needs `std`, when a file adds `extern crate std`, and when the crate root loses its `no_std` attribute. The `wasm32-unknown-unknown` build does not replace it. That target ships `std`, so it accepts `extern crate std`, a crate root without `no_std`, and a dependency that needs `std`.

`deployarr-inf` and `deployarr-smbios` are separate crates because they are pure parsers tested against real files on Linux. The agent targets `x86_64-pc-windows-msvc` with the static C runtime. On other targets it builds a stub that exits with an error, so `cargo build --workspace` works on Linux.

`deployarr-smbios` returns its own `Smbios` type, not `deployarr-core`'s `IdentityFact`. `IdentityFact` holds only the values that a resolver can match on, so it has no place for the manufacturer, product, SKU, chassis type, form factor flags, or VM bit. The agent makes an `IdentityFact` from each serial and from the UUID. The parser then does not depend on `deployarr-core`.

`deployarr-addons` hides these from the server:

- the add-on runtime and the bindings for every API level
- the package envelope and trust
- the operation journal, grants, and limits
- the store of each add-on, connections, both egress paths, and the job queue

Every module except `lib.rs` is private, so `deployarr-server` never sees a `wasmtime`, WIT, or package type.

`AddOnHost::open` takes a `Deps` value, which holds the server's SQLite pool, the content store, the data folder, and the root keys. The server depends on `deployarr-addons`, so two parts of the host cannot use the server's own code (design decision):

- **The content store.** `deployarr-addons` declares the trait `ContentStore`, which stores bytes and gives the path of a stored hash. The server implements it for its own store, and `Deps` holds it as an `Arc<dyn ContentStore>`. A crate for the store alone would also break the cycle, but the host needs only these two operations.
- **The host's migrations.** They live in `crates/deployarr-addons/migrations/`, and `AddOnHost::open` runs them on the server's pool, after the server ran its own. `sqlx` records them in the table `_addons_migrations`, apart from the server's `_sqlx_migrations`, because each migrator refuses a table that holds a version it does not know. So the two folders number their files on their own, and the tests of `deployarr-addons` need no server. The host has no table yet. The first ticket that adds one adds the folder.

An add-on author sees one trait with default bodies and the `deployarr-core` types. go-plugin's research asks for default bodies, so a new host function never breaks add-on code at compile time ([HashiCorp go-plugin 1.8.0 reference](../research/go-plugin-1.8.0.md#what-changes-in-deployarr) item 9). The SDK lives in this repository, the in-tree add-ons will too, and both build in CI against the current API, because Jellyfin's plugin template lagged a major release behind its server ([Jellyfin plugins 12.4 reference](../research/jellyfin-plugins-12.4.md#what-changes-in-deployarr) item 16).

`deployarr_addon_sdk::export!` makes the author's type a component. It is a procedural macro, so it has its own crate. It reads `addon.toml` beside the add-on's `Cargo.toml` when the add-on compiles, so a manifest that does not parse is a compile error, and an add-on needs no build script (design decision). The SDK's module `host` holds the generated bindings of the host functions. No generated type is in the trait.

Every add-on under `addons/` is a workspace member (design decision). It then shares the workspace's `Cargo.lock`, and the workspace's lint and test commands cover it. On the host target the macro leaves out the component's exports, so an add-on builds there as an ordinary library and its unit tests run. No add-on is in the folder yet. The first ticket that adds one adds `addons/*` to the workspace's `members`.

The fixture add-ons are workspace members too. They live in `crates/deployarr-addon-fixtures/addons/`, apart from the add-ons that ship. A test in any crate builds one with `deployarr_addon_fixtures::component`, which takes the package's name and returns the component's bytes. No other code builds a fixture (design decision):

- It runs `cargo build --release --target wasm32-wasip2` for that package, so `cargo test --workspace` needs the target. CI adds it before the test step on Linux and on Windows.
- It builds in release mode, because a debug build of the "hello" fixture is over the host's [component size cap](add-ons.md#package-and-signing) of 4 MiB.
- The build has its own target folder, inside the `OUT_DIR` of `deployarr-addon-fixtures`. It therefore never waits for a lock that the `cargo test` around it holds on the workspace's target folder. A second call finds the first one's build.

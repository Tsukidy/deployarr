//! Embeds `deployarr-agent.manifest` in the `deployarr-agent` executable on
//! `x86_64-pc-windows-msvc`. On every other target it does nothing.
//!
//! The manifest declares Windows 10 in `supportedOS`, so Windows reports its
//! real version to the agent, not 6.2. `docs/architecture/agent.md#agent`
//! gives the rule.
//!
//! MSVC's `link.exe` embeds the manifest itself, so the build needs no
//! resource compiler and no dependency. `/MANIFESTUAC:NO` keeps the linker
//! from adding a UAC `trustInfo` section, so the manifest holds only what the
//! file declares. The arguments go to the binary only. The library's unit
//! tests and the integration tests link without them, so a test can run the
//! same calls with and without the manifest.

use std::env;
use std::path::PathBuf;

const MANIFEST: &str = "deployarr-agent.manifest";

fn main() {
    println!("cargo::rerun-if-changed={MANIFEST}");
    let cfg = |name: &str| env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
    if cfg("ARCH") != "x86_64" || cfg("OS") != "windows" || cfg("ENV") != "msvc" {
        return;
    }
    let manifest =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo sets it")).join(MANIFEST);
    let manifest = manifest.to_str().expect("the crate path is valid UTF-8");
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo::rustc-link-arg-bins=/MANIFESTINPUT:{manifest}");
    println!("cargo::rustc-link-arg-bins=/MANIFESTUAC:NO");
}

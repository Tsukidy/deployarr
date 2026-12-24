//! `cargo xtask ui`: builds `deployarr-ui` for `wasm32-unknown-unknown`,
//! runs wasm-bindgen on it, and writes the files that the server serves.
//! `docs/architecture/web-ui.md` gives the build.

use std::path::{Path, PathBuf};
use std::process::Command;

use wasm_bindgen_cli_support::Bindgen;

/// The target that the UI builds for.
pub const TARGET: &str = "wasm32-unknown-unknown";

/// The name of the module that wasm-bindgen writes. `index.html` loads
/// `<OUT_NAME>.js`, which loads `<OUT_NAME>_bg.wasm`.
pub const OUT_NAME: &str = "deployarr_ui";

/// The page that loads the module.
pub const INDEX_HTML: &str = include_str!("../../crates/deployarr-ui/index.html");

/// The workspace's root folder.
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}

/// The folder that cargo builds into: `CARGO_TARGET_DIR` when it is set,
/// otherwise `target` in the workspace.
pub fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => workspace_root().join(dir),
        None => workspace_root().join("target"),
    }
}

/// Builds the UI into `out`, which it empties first.
pub fn run(out: &Path) -> Result<(), String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // Naming the target folder keeps the build where the wasm-bindgen step
    // looks, even when a cargo config file sets `build.target-dir`.
    let status = Command::new(cargo)
        .current_dir(workspace_root())
        .args([
            "build",
            "--package",
            "deployarr-ui",
            "--lib",
            "--release",
            "--target",
            TARGET,
            "--target-dir",
        ])
        .arg(target_dir())
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!(
            "cargo could not build deployarr-ui for {TARGET}. \
             If the target is missing, run `rustup target add {TARGET}`."
        ));
    }
    let wasm = target_dir()
        .join(TARGET)
        .join("release")
        .join(format!("{OUT_NAME}.wasm"));

    if out.exists() {
        std::fs::remove_dir_all(out).map_err(|e| format!("cannot empty {}: {e}", out.display()))?;
    }
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    Bindgen::new()
        .input_path(&wasm)
        .web(true)
        .map_err(|e| format!("wasm-bindgen: {e:#}"))?
        // The library leaves out the module's default path unless told to,
        // and the page's `init()` passes none.
        .omit_default_module_path(false)
        .out_name(OUT_NAME)
        .generate(out)
        .map_err(|e| format!("wasm-bindgen on {}: {e:#}", wasm.display()))?;
    let index = out.join("index.html");
    std::fs::write(&index, INDEX_HTML)
        .map_err(|e| format!("cannot write {}: {e}", index.display()))?;
    println!("wrote the web UI to {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_loads_the_module_that_wasm_bindgen_writes() {
        assert!(
            INDEX_HTML.contains(&format!("from \"/{OUT_NAME}.js\"")),
            "{INDEX_HTML}"
        );
    }
}

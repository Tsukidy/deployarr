//! Builds the fixture add-ons under `addons/` for the tests of any crate.
//!
//! A crate that tests with a fixture add-on takes this crate as a
//! dev-dependency and calls [`component`].

use std::path::Path;
use std::process::Command;

const TARGET: &str = "wasm32-wasip2";

/// The bytes of the component that the package `package` under `addons/`
/// builds, such as `fixture-hello`.
///
/// It runs `cargo build` for `wasm32-wasip2` in this workspace, in release mode
/// as an add-on ships. A debug build is over the host's cap of 4 MiB for a
/// component. The build has
/// its own target folder, so it never waits for a lock that the `cargo test`
/// around it holds. A second call finds the first one's build.
///
/// # Panics
///
/// It panics when the build fails, for example because the target is not
/// installed.
pub fn component(package: &str) -> Vec<u8> {
    let target_dir = Path::new(env!("OUT_DIR")).join("target");
    // `cargo test` sets `CARGO` to its own path.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["build", "--release", "--locked", "--package", package])
        .args(["--target", TARGET, "--target-dir"])
        .arg(&target_dir)
        .output()
        .expect("cargo starts");
    assert!(
        output.status.success(),
        "`{package}` does not build for {TARGET}. If the target is missing, run \
         `rustup target add {TARGET}`.\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let file = format!("{}.wasm", package.replace('-', "_"));
    let path = target_dir.join(TARGET).join("release").join(file);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

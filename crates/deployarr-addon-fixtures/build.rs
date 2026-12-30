//! Cargo sets `OUT_DIR` only for a package with a build script. `component`
//! builds the fixtures there.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
}

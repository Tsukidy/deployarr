#[cfg(all(
    target_arch = "x86_64",
    target_os = "windows",
    target_env = "msvc",
    not(target_feature = "crt-static")
))]
compile_error!(
    "deployarr-agent must link the static C runtime. A RUSTFLAGS environment variable replaces the flags in .cargo/config.toml, so add -C target-feature=+crt-static to it."
);

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
fn main() -> std::process::ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.split_first() {
        // `deployarr-agent var get` and `var set`, which a step's process runs.
        Some((command, rest)) if command == "var" => deployarr_agent::var::run_cli(rest),
        _ => std::process::ExitCode::SUCCESS,
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc")))]
fn main() {
    eprintln!("deployarr-agent runs only on x86_64-pc-windows-msvc");
    std::process::exit(1);
}

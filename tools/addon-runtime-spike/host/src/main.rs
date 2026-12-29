//! Runs the checks of the add-on runtime spike. Each check runs in its own process, so that one
//! check's memory does not count in the next.
//!
//!   spike-host <hello.wasm>            run every check and every measurement
//!   spike-host <hello.wasm> <check>    run one
//!   spike-host compile <file.wasm>     check the caps on one component, compile it, and print the cost

mod budget;
mod caps;
mod checks;
mod hostile;
mod process;
mod runtime;

use sha2::{Digest, Sha256};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let read = |file| std::fs::read(file).expect("the component reads");
    let mut report = checks::Report::default();
    match args[..] {
        [guest] => return run_all(guest),
        ["compile", file] => checks::compile_one(&mut report, &read(file)),
        [guest, name] => match checks::ALL.iter().find(|(n, _)| *n == name) {
            Some((_, check)) => check(&mut report, read(guest)),
            None => {
                eprintln!("no check is named {name}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("usage: spike-host <hello.wasm> [check] | spike-host compile <file.wasm>");
            return ExitCode::from(2);
        }
    }
    if report.failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn run_all(guest: &str) -> ExitCode {
    let component = std::fs::read(guest).expect("the component reads");
    println!(
        "{} {}, component of {} bytes, SHA-256 {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        component.len(),
        Sha256::digest(&component)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    );
    let host = std::env::current_exe().expect("the path of this program");
    let mut failed = Vec::new();
    for (name, _) in checks::ALL {
        println!("\n### {name}");
        let status = Command::new(&host).args([guest, name]).status();
        if !status.expect("the check starts").success() {
            failed.push(*name);
        }
    }
    println!("\n### result");
    if failed.is_empty() {
        println!("every check passed");
        ExitCode::SUCCESS
    } else {
        println!("failed: {}", failed.join(", "));
        ExitCode::FAILURE
    }
}

//! Runs the xtask binary to check its command names.

use std::process::Command;

fn xtask(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .output()
        .expect("the xtask binary runs")
}

#[test]
fn help_lists_agent_clippy_and_its_limits() {
    let out = xtask(&["help"]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("  agent-clippy  "), "{stdout}");
    assert!(stdout.contains("does not link or run tests"), "{stdout}");
}

#[test]
fn agent_clippy_with_an_argument_exits_with_code_2() {
    let out = xtask(&["agent-clippy", "extra"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with("agent-clippy takes no argument"),
        "{stderr}"
    );
}

#[test]
fn help_lists_agent_imports() {
    let out = xtask(&["help"]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("  agent-imports <exe>  "), "{stdout}");
}

#[test]
fn agent_imports_without_an_argument_exits_with_code_2() {
    let out = xtask(&["agent-imports"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with("agent-imports takes one argument, the executable"),
        "{stderr}"
    );
}

#[test]
fn help_lists_agent_manifest() {
    let out = xtask(&["help"]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("  agent-manifest <exe> "), "{stdout}");
}

#[test]
fn agent_manifest_without_an_argument_exits_with_code_2() {
    let out = xtask(&["agent-manifest"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with("agent-manifest takes one argument, the executable"),
        "{stderr}"
    );
}

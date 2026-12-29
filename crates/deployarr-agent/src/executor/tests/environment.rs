//! Tests of [`WinPeExecutor`], and of the rule that each executor fails a
//! step whose `run_in` does not allow its environment. CI runs them on its
//! Windows job.

use deployarr_engine::{Event, RunState, StepFailure, StepOutcome, StepResult, Stop};
use serde_json::{Value as Json, json};

use super::{errors, folder, run_steps, run_with};
use crate::content::ContentFolder;
use crate::executor::{NOT_SUPPORTED, WinPeExecutor};
use crate::testing::{TestDir, command, id, powershell, step};

/// Runs the steps with [`WinPeExecutor`], as [`run_steps`] runs them with
/// `WindowsExecutor`.
fn run_in_win_pe(dir: &TestDir, children: Vec<Json>) -> (Stop, RunState, Vec<Event>) {
    let content = ContentFolder::new(dir.file(ContentFolder::NAME));
    let mut executor = WinPeExecutor::new(content, dir.file("scripts"));
    run_with(dir, children, &mut executor)
}

/// `step` with this `run_in`.
fn with_run_in(run_in: &str, mut step: Json) -> Json {
    step["step"]["run_in"] = json!(run_in);
    step
}

/// A `RunCommand` step, node 2, that writes `ran.txt` in `dir`.
fn write_marker(dir: &TestDir) -> Json {
    let marker = dir.file("ran.txt");
    let marker = marker.to_str().expect("the temp folder is valid UTF-8");
    command(2, &format!(r#"cmd.exe /d /c echo ran> "{marker}""#))
}

/// Checks that node 2 failed with [`NOT_SUPPORTED`], and that `line` is the
/// run's one error line.
fn assert_refused((stop, state, events): &(Stop, RunState, Vec<Event>), line: &str) {
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Failed(StepFailure::Code(NOT_SUPPORTED)),
        })
    );
    assert_eq!(errors(events), [line]);
}

#[test]
fn the_win_pe_executor_runs_a_command_step_and_a_powershell_step() {
    let dir = folder();
    std::fs::write(
        dir.file(ContentFolder::NAME).join("write.ps1"),
        "param($Out)\r\nSet-Content -LiteralPath $Out -Value ran\r\n",
    )
    .expect("write the script");
    let out = dir.file("out.txt");
    let out = out.to_str().expect("the temp folder is valid UTF-8");
    let (stop, _, events) = run_in_win_pe(
        &dir,
        vec![
            with_run_in("win_pe", write_marker(&dir)),
            with_run_in("win_pe", powershell(3, "write.ps1", &[out])),
        ],
    );
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert!(dir.file("ran.txt").exists(), "{events:#?}");
    assert!(dir.file("out.txt").exists(), "{events:#?}");
}

#[test]
fn the_win_pe_executor_fails_an_action_that_it_cannot_run() {
    let dir = folder();
    let partition = step(2, json!({ "partition_disk": { "layout": "uefi-gpt" } }));
    assert_refused(
        &run_in_win_pe(&dir, vec![with_run_in("win_pe", partition)]),
        "the agent cannot run PartitionDisk steps yet",
    );
}

#[test]
fn a_full_os_step_fails_in_win_pe_and_does_not_run() {
    let dir = folder();
    let step = with_run_in("full_os", write_marker(&dir));
    assert_refused(
        &run_in_win_pe(&dir, vec![step]),
        "the step has `run_in` `full_os`, and the agent runs in WinPE",
    );
    assert!(!dir.file("ran.txt").exists());
}

#[test]
fn a_win_pe_step_fails_in_the_full_os_and_does_not_run() {
    let dir = folder();
    let step = with_run_in("win_pe", write_marker(&dir));
    assert_refused(
        &run_steps(&dir, vec![step]),
        "the step has `run_in` `win_pe`, and the agent runs in the full OS",
    );
    assert!(!dir.file("ran.txt").exists());
}

#[test]
fn an_either_step_runs_in_both_environments() {
    for run in [run_steps, run_in_win_pe] {
        let dir = folder();
        let step = with_run_in("either", write_marker(&dir));
        let (stop, _, events) = run(&dir, vec![step]);
        assert_eq!(stop, Stop::Finished, "{events:#?}");
        assert!(dir.file("ran.txt").exists(), "{events:#?}");
    }
}

//! Tests that run steps through the engine with [`WindowsExecutor`] on the
//! Windows that runs them. CI runs them on its Windows job.

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::AuthoredSequence;
use deployarr_core::sequence::NodeId;
use deployarr_core::store::Vars;
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{FakeProbe, FakeServer, FakeStorage};
use deployarr_engine::{
    DeploymentId, Event, ExecAction, ExecOutcome, Executor, RunState, Server, ServerError,
    ServerRequest, Severity, StepFailure, StepFolders, StepOutcome, StepResult, StepVars, Stop,
    run,
};
use serde_json::Value as Json;
use uuid::Uuid;
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, ERROR_FILE_NOT_FOUND};

use super::{NOT_SUPPORTED, NoSecrets, NoServer, Ran, WIN_PE_RESTART, WindowsExecutor, outcome};
use crate::content::ContentFolder;
use crate::process::Exit;
use crate::testing::{TestDir, command, id, powershell, restart, sequence, set_variable};
use crate::var::{ChannelError, Stage};

mod activation;
mod environment;
mod readiness;

/// The code of a step whose `ContentRef` names no file in the content folder.
const NOT_FOUND: i32 = ERROR_FILE_NOT_FOUND.to_hresult().0;

/// A test folder with a `content` folder in it.
fn folder() -> TestDir {
    let dir = TestDir::create("executor");
    std::fs::create_dir(dir.file(ContentFolder::NAME)).expect("create the content folder");
    dir
}

/// Runs the steps with the content in `dir`'s `content` folder, and returns
/// how the run stopped, its final state, and its events.
fn run_steps(dir: &TestDir, children: Vec<Json>) -> (Stop, RunState, Vec<Event>) {
    let content = ContentFolder::new(dir.file(ContentFolder::NAME));
    let mut executor = WindowsExecutor::new(content, dir.file("scripts"));
    run_with(dir, children, &mut executor)
}

/// Runs the steps with `executor`, as [`run_steps`] does.
fn run_with(
    dir: &TestDir,
    children: Vec<Json>,
    executor: &mut impl Executor,
) -> (Stop, RunState, Vec<Event>) {
    run_with_vars(dir, Vars::new(), children, executor)
}

/// Runs the steps with `executor`, in a run that starts with `vars`.
fn run_with_vars(
    dir: &TestDir,
    vars: Vars,
    children: Vec<Json>,
    executor: &mut impl Executor,
) -> (Stop, RunState, Vec<Event>) {
    let sequence = AuthoredSequence::from_json(&sequence(children)).expect("the sequence parses");
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans");
    let mut state = RunState::new(DeploymentId(Uuid::nil()), program, vars);
    let content = ContentFolder::new(dir.file(ContentFolder::NAME));
    let mut secrets = NoSecrets;
    let mut events = Vec::new();
    let stop = run(
        &mut state,
        executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(dir.file("scripts"), &content, &mut secrets),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    (stop, state, events)
}

/// The error lines that the run logged.
fn errors(events: &[Event]) -> Vec<&str> {
    lines(events, Severity::Error)
}

/// The lines of `severity` that the run logged.
fn lines(events: &[Event], severity: Severity) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Log {
                severity: logged,
                text,
                ..
            } if *logged == severity => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// An executor that gives [`outcome`] a channel error that the test makes,
/// in place of a channel and a process. A real channel's open cannot be
/// made to fail, because its pipe name is new for each step.
struct Channel(Option<Ran>);

impl Executor for Channel {
    fn execute(
        &mut self,
        _node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let ExecAction::RunCommand { exit, .. } = action else {
            panic!("these tests run only `RunCommand` steps");
        };
        outcome(self.0.take().expect("one step runs"), exit, vars)
    }
}

/// Runs one `RunCommand` step, node 2, with the [`Channel`] executor.
fn run_ran(ran: Ran) -> (Stop, RunState, Vec<Event>) {
    let dir = folder();
    run_with(
        &dir,
        vec![command(2, "unused.exe")],
        &mut Channel(Some(ran)),
    )
}

#[test]
fn a_powershell_step_runs_its_script_from_the_content_folder() {
    let dir = folder();
    std::fs::write(
        dir.file("content").join("write.ps1"),
        "param($Text, $Out)\r\nSet-Content -LiteralPath $Out -Value $Text -NoNewline\r\n",
    )
    .expect("write the script");
    let out = dir.file("out.txt");
    let out = out.to_str().expect("the temp folder is valid UTF-8");
    let (stop, state, events) = run_steps(
        &dir,
        vec![
            set_variable(2, "Greeting", "hello"),
            powershell(3, "write.ps1", &["%Greeting% world", out]),
        ],
    );
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(
        std::fs::read_to_string(out).expect("the script wrote its file"),
        "hello world"
    );
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(3),
            outcome: StepOutcome::Succeeded,
        })
    );
    // The agent deletes the script's file after the step.
    let left: Vec<_> = std::fs::read_dir(dir.file("scripts"))
        .expect("the scripts folder exists")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The text of the step file `data.txt` that the step-file tests write to
/// the content folder.
const DATA: &str = "from the step file";

/// A test folder whose content folder holds `data.txt`.
fn folder_with_data() -> TestDir {
    let dir = folder();
    std::fs::write(dir.file(ContentFolder::NAME).join("data.txt"), DATA)
        .expect("write the step file's content");
    dir
}

/// The step files of the step-file tests: `data.txt`, from `data.txt` in the
/// content folder.
fn data_file() -> Json {
    serde_json::json!([{ "name": "data.txt", "content": "data.txt" }])
}

/// Checks that the run finished with node 2's success, that the step copied
/// `data.txt` to `out`, and that no script file or step folder is left.
fn assert_copied_data(dir: &TestDir, out: &str, run: (Stop, RunState, Vec<Event>)) {
    let (stop, state, events) = run;
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Succeeded,
        })
    );
    assert_eq!(
        std::fs::read_to_string(out).expect("the step copied its file"),
        DATA
    );
    // The engine deletes the step's folder, and the agent the script's file.
    let left: Vec<_> = std::fs::read_dir(dir.file("scripts"))
        .expect("the scripts folder exists")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_command_step_reads_its_step_file_through_step_dir() {
    let dir = folder_with_data();
    let out = dir.file("out.txt");
    let out = out.to_str().expect("the temp folder is valid UTF-8");
    let step = crate::testing::step(
        2,
        serde_json::json!({ "run_command": {
            "command": format!(r#"cmd.exe /d /c copy /y /b "%_StepDir%\data.txt" "{out}""#),
            "working_dir": null,
            "files": data_file(),
        } }),
    );
    assert_copied_data(&dir, out, run_steps(&dir, vec![step]));
}

#[test]
fn a_powershell_step_reads_its_step_file_through_step_dir_in_an_argument() {
    let dir = folder_with_data();
    std::fs::write(
        dir.file(ContentFolder::NAME).join("copy.ps1"),
        "param($From, $To)\r\nCopy-Item -LiteralPath $From -Destination $To\r\n",
    )
    .expect("write the script");
    let out = dir.file("out.txt");
    let out = out.to_str().expect("the temp folder is valid UTF-8");
    let step = crate::testing::step(
        2,
        serde_json::json!({ "run_powershell": {
            "script": "copy.ps1",
            "args": [r"%_StepDir%\data.txt", out],
            "files": data_file(),
        } }),
    );
    assert_copied_data(&dir, out, run_steps(&dir, vec![step]));
}

#[test]
fn a_content_ref_that_names_no_file_fails_its_step_and_the_error_names_it() {
    let dir = folder();
    let (stop, state, events) = run_steps(&dir, vec![powershell(2, "missing.ps1", &[])]);
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Failed(StepFailure::Code(NOT_FOUND)),
        })
    );
    let errors = errors(&events);
    assert!(
        errors.iter().any(|text| text.contains("`missing.ps1`")),
        "{errors:?}"
    );
}

/// A `ContentRef` that leaves the content folder fails as one that names no
/// file does, even though the file it names exists, and the script never
/// runs.
#[test]
fn a_content_ref_with_dot_dot_or_an_absolute_path_fails_the_same_way() {
    let dir = folder();
    let marker = dir.file("ran.txt");
    std::fs::write(
        dir.file("outside.ps1"),
        format!(
            "Set-Content -LiteralPath {} -Value ran\r\n",
            dir.quoted("ran.txt")
        ),
    )
    .expect("write the script outside the content folder");
    std::fs::create_dir(dir.file("content").join("sub")).expect("create a subfolder");
    let absolute = dir.file("outside.ps1");
    let absolute = absolute.to_str().expect("the temp folder is valid UTF-8");
    for script in [
        r"..\outside.ps1",
        "../outside.ps1",
        r"sub\..\..\outside.ps1",
        absolute,
        &absolute[2..],
    ] {
        let (stop, state, events) = run_steps(&dir, vec![powershell(2, script, &[])]);
        assert!(matches!(stop, Stop::Failed(_)), "{script}: {stop:?}");
        assert_eq!(
            state.last,
            Some(StepResult {
                node: id(2),
                outcome: StepOutcome::Failed(StepFailure::Code(NOT_FOUND)),
            }),
            "{script}"
        );
        let errors = errors(&events);
        assert!(
            errors
                .iter()
                .any(|text| text.contains(&format!("`{script}`"))),
            "{script}: {errors:?}"
        );
        assert!(!marker.exists(), "{script} ran");
    }
}

#[test]
fn a_restart_into_the_installed_os_asks_for_a_reboot_and_goes_on_with_the_next_step() {
    let dir = folder();
    let (stop, state, _) = run_steps(
        &dir,
        vec![restart(2, "installed_os"), set_variable(3, "After", "yes")],
    );
    assert_eq!(stop, Stop::Reboot { rerun: false });
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Succeeded,
        })
    );
    let after: VarName = "After".parse().expect("a valid name");
    assert!(state.vars.get(&after).is_none());
}

#[test]
fn a_restart_into_win_pe_fails_its_step_and_says_that_it_is_not_supported_yet() {
    let dir = folder();
    let (stop, state, events) = run_steps(&dir, vec![restart(2, "win_pe")]);
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Failed(StepFailure::Code(NOT_SUPPORTED)),
        })
    );
    assert_eq!(errors(&events), [WIN_PE_RESTART]);
}

#[test]
fn no_server_fails_every_server_call_because_it_has_no_server() {
    let request = ServerRequest {
        deployment: DeploymentId(Uuid::nil()),
        node: NodeId(Uuid::nil()),
        values: Vec::new(),
        max_runtime_secs: None,
    };
    assert_eq!(NoServer.call(&request), Err(ServerError::NoServer));
}

#[test]
fn a_step_whose_channel_does_not_open_fails_with_the_channels_code() {
    let (stop, state, events) = run_ran(Ran {
        channel: Err(ChannelError {
            stage: Stage::Open,
            error: E_ACCESSDENIED.into(),
        }),
        ended: None,
    });
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Failed(StepFailure::Code(E_ACCESSDENIED.0)),
        })
    );
    let errors = errors(&events);
    assert!(
        errors.iter().any(|text| {
            text.starts_with("could not open the step's variable channel")
                && text.ends_with("The step's process did not start.")
        }),
        "{errors:?}"
    );
}

#[test]
fn a_channel_that_fails_while_the_step_runs_leaves_the_outcome_to_the_exit_code() {
    let (stop, state, events) = run_ran(Ran {
        channel: Err(ChannelError {
            stage: Stage::Serve,
            error: E_FAIL.into(),
        }),
        ended: Some(Ok(Exit::Code(0))),
    });
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(
        state.last,
        Some(StepResult {
            node: id(2),
            outcome: StepOutcome::Succeeded,
        })
    );
    let warnings = lines(&events, Severity::Warning);
    assert!(
        warnings
            .iter()
            .any(|text| text.starts_with("could not serve the step's variable channel")),
        "{warnings:?}"
    );
}

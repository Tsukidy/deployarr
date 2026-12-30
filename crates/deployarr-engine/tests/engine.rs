//! The engine runs programs that `plan::plan` builds, over the fake executor,
//! the fake server, the fake probe, and the fake storage.
//!
//! `docs/architecture/task-sequence-engine.md#conditions`,
//! `docs/architecture/task-sequence-engine.md#compile-the-tree-into-a-flat-program`, and
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` hold the rules that
//! these tests cover.

use deployarr_core::action::{Action, ActionKind, BuiltinAction, ContentRef, ReadinessDefaults};
use deployarr_core::condition::{FileVersion, MsiProduct};
use deployarr_core::evaluate::{
    ConditionError, Probe, ProbeError, ProbeKind, RegKey, RegValue, WmiError,
};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Instr, Pc, Program};
use deployarr_core::sequence::{AuthoredSequence, NodeId, RunIn, Step};
use deployarr_core::store::{Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::substitution::SubstituteError;
use deployarr_core::template::Template;
use deployarr_core::variable::{SettableVarName, VarName};
use deployarr_engine::fake::{
    Call, FakeContent, FakeExecutor, FakeProbe, FakeSecrets, FakeServer, FakeStorage, Script,
};
use deployarr_engine::{
    DeploymentId, Event, EventSink, ExecAction, ExecOutcome, Executor, Failure, FailureCause,
    FileStorage, InFlight, JournalEntry, LoadError, RunState, SaveWrite, ServerError,
    ServerRequest, Severity, Started, StepEnd, StepFailure, StepFolders, StepOutcome, StepProgress,
    StepResult, StepVars, Stop, Storage, advance, load, read_journal, save,
};
use serde_json::{Value as Json, json};
use time::OffsetDateTime;
use uuid::Uuid;

const ACCESS_DENIED: i32 = 0x8007_0005_u32.cast_signed();

/// Step folders under a root that no step of the test writes to, with no
/// content and no secrets.
macro_rules! no_files {
    () => {
        &mut StepFolders::new(
            std::env::temp_dir().join("deployarr-engine-no-files"),
            &FakeContent::new(),
            &mut FakeSecrets::new(),
        )
    };
}

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn id(n: u32) -> NodeId {
    serde_json::from_value(json!(id_text(n))).expect("a valid node ID")
}

fn name(text: &str) -> VarName {
    text.parse().expect("a valid variable name")
}

fn meta(n: u32) -> Json {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

fn node_key(node: &Json) -> &'static str {
    if node.get("step").is_some() {
        "step"
    } else {
        "group"
    }
}

fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "either", "action": action } })
}

/// A step that the executor runs.
fn command(n: u32) -> Json {
    step(n, run_command(&format!("cmd /c step {n}")))
}

fn run_command(command: &str) -> Json {
    json!({ "run_command": { "command": command, "working_dir": null } })
}

/// A command with one step file, `step-<n>.ps1`, whose content
/// [`script`] names.
fn command_with_file(n: u32) -> Json {
    step(
        n,
        json!({ "run_command": {
            "command": format!(r"powershell -File %_StepDir%\step-{n}.ps1"),
            "working_dir": null,
            "files": [{ "name": format!("step-{n}.ps1"), "content": script(n).as_str() }],
        } }),
    )
}

/// The content of step `n`'s file.
fn script(n: u32) -> ContentRef {
    format!("scripts/step-{n}.ps1")
        .parse()
        .expect("a valid content reference")
}

/// A content source that holds the file of step `n`.
fn content_for(n: u32) -> FakeContent {
    let mut content = FakeContent::new();
    content.insert(script(n), format!("Write-Output {n}").into_bytes());
    content
}

/// The files in `root`. Empty when `root` does not exist.
fn left_in(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    match std::fs::read_dir(root) {
        Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot list {}: {error}", root.display()),
    }
}

fn set_variable(n: u32, name: &str, value: &str) -> Json {
    step(
        n,
        json!({ "set_variable": { "name": name, "value": value } }),
    )
}

fn group(n: u32, children: Vec<Json>) -> Json {
    json!({ "group": { "meta": meta(n), "children": children } })
}

fn continue_on_error(mut node: Json) -> Json {
    let key = node_key(&node);
    node[key]["meta"]["continue_on_error"] = json!(true);
    node
}

/// Gives the node a condition that asks the probe whether `C:\node-<n>`
/// exists, so each test scripts the probe per node.
fn when(mut node: Json, n: u32) -> Json {
    let key = node_key(&node);
    node[key]["meta"]["condition"] =
        json!({ "file": { "path": path(n), "version": null, "modified": null } });
    node
}

fn path(n: u32) -> String {
    format!(r"C:\node-{n}")
}

fn program(children: Vec<Json>) -> Program {
    program_with(children, &Expansions::new())
}

/// An add-on step. `plan` replaces it with its expansion.
fn add_on(n: u32) -> Json {
    step(
        n,
        json!({ "add_on": {
            "addon": "acme.autopilot",
            "kind": "register",
            "config_version": 1,
            "config": {},
        } }),
    )
}

/// An expansion of one `ServerCall` step that sends `send`.
fn server_call(send: &[&str]) -> Vec<Step<Action>> {
    let child = json!({
        "meta": meta(0x100),
        "run_in": "either",
        "action": { "server_call": { "send": send } },
    });
    vec![serde_json::from_value(child).expect("the step parses")]
}

/// The nodes of the program's `ServerCall` steps, in program order. `plan`
/// derives each one from its add-on step's node.
fn server_call_nodes(program: &Program) -> Vec<NodeId> {
    program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Exec {
                node,
                action: BuiltinAction::ServerCall { .. },
                ..
            } => Some(*node),
            _ => None,
        })
        .collect()
}

/// The node of the program's one `ServerCall` step.
fn server_call_node(program: &Program) -> NodeId {
    let nodes = server_call_nodes(program);
    let [node] = nodes.as_slice() else {
        panic!("expected one `ServerCall`, found {nodes:?}");
    };
    *node
}

fn settable(text: &str) -> SettableVarName {
    text.parse().expect("a settable variable name")
}

fn program_with(children: Vec<Json>, expansions: &Expansions) -> Program {
    let document = json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": children },
    });
    let sequence = AuthoredSequence::from_json(&document.to_string()).expect("the document parses");
    plan(
        &sequence,
        expansions,
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans")
}

fn start(program: Program) -> RunState {
    RunState::new(DeploymentId(Uuid::nil()), program, Vars::new())
}

/// Runs until the run stops, with a storage that the test does not read.
fn run(
    state: &mut RunState,
    executor: &mut impl Executor,
    probe: &FakeProbe,
    sink: &mut dyn EventSink,
) -> Stop {
    deployarr_engine::run(
        state,
        executor,
        &mut FakeServer::new(),
        no_files!(),
        probe,
        &mut FakeStorage::new(),
        sink,
    )
}

/// Runs to the end, to a failure, or to a save that fails, through every
/// reboot. After each reboot it loads the state file, as the agent does.
fn run_through_reboots(
    state: &mut RunState,
    executor: &mut FakeExecutor,
    server: &mut FakeServer,
    folders: &mut StepFolders<'_>,
    probe: &FakeProbe,
    storage: &mut FakeStorage,
) -> Stop {
    loop {
        match deployarr_engine::run(
            state,
            executor,
            server,
            folders,
            probe,
            storage,
            &mut Vec::new(),
        ) {
            Stop::Reboot { .. } => {
                let saved = load(storage)
                    .expect("the state file loads")
                    .expect("the run saved before the reboot");
                assert_eq!(&saved, state, "the run saves its state before a reboot");
                *state = saved;
            }
            stop => return stop,
        }
    }
}

/// Starts again after a crash: loads the state file, or starts over when
/// there is none.
fn resume(storage: &mut FakeStorage, program: &Program) -> RunState {
    load(storage)
        .expect("the state file loads")
        .unwrap_or_else(|| start(program.clone()))
}

fn called(executor: &FakeExecutor) -> Vec<NodeId> {
    executor.calls().iter().map(|call| call.node).collect()
}

fn succeeded(n: u32) -> Option<StepResult> {
    Some(StepResult {
        node: id(n),
        outcome: StepOutcome::Succeeded,
    })
}

fn failed(n: u32, failure: StepFailure) -> Option<StepResult> {
    Some(StepResult {
        node: id(n),
        outcome: StepOutcome::Failed(failure),
    })
}

fn probe_error() -> ConditionError {
    ConditionError::Probe {
        kind: ProbeKind::File,
        error: ProbeError::new(ACCESS_DENIED),
    }
}

fn fails_with_code(executor: &mut FakeExecutor, n: u32) {
    executor.script(id(n), Script::outcome(ExecOutcome::Failed { code: 5 }));
}

struct Case {
    name: &'static str,
    children: Vec<Json>,
    /// The nodes whose condition fails to evaluate. Every other condition is
    /// false.
    errors: &'static [u32],
    /// The nodes that the executor fails with code 5.
    failing: &'static [u32],
    stop: Stop,
    called: Vec<u32>,
    last: Option<StepResult>,
}

/// Each case runs one program and checks where the run stops, which steps
/// the executor ran, and the last step's result.
#[test]
fn conditions_and_on_error_decide_which_steps_run() {
    let cases = [
        Case {
            name: "a false group condition skips the group's children",
            children: vec![command(2), when(group(3, vec![command(4)]), 3), command(5)],
            errors: &[],
            failing: &[],
            stop: Stop::Finished,
            called: vec![2, 5],
            last: succeeded(5),
        },
        Case {
            name: "a false step condition skips the step and leaves `last` unchanged",
            children: vec![command(2), when(command(3), 3)],
            errors: &[],
            failing: &[],
            stop: Stop::Finished,
            called: vec![2],
            last: succeeded(2),
        },
        Case {
            name: "a group condition error with `continue_on_error` on the group jumps past it",
            children: vec![
                command(2),
                continue_on_error(when(group(3, vec![command(4)]), 3)),
                command(5),
            ],
            errors: &[3],
            failing: &[],
            stop: Stop::Finished,
            called: vec![2, 5],
            last: succeeded(5),
        },
        Case {
            name: "a group condition error goes to the end of the enclosing group with `continue_on_error`",
            children: vec![
                continue_on_error(group(
                    6,
                    vec![when(group(3, vec![command(4)]), 3), command(7)],
                )),
                command(5),
            ],
            errors: &[3],
            failing: &[],
            stop: Stop::Finished,
            called: vec![5],
            last: succeeded(5),
        },
        Case {
            name: "a group condition error with no `continue_on_error` fails the deployment and leaves `last` unchanged",
            children: vec![command(2), when(group(3, vec![command(4)]), 3), command(5)],
            errors: &[3],
            failing: &[],
            stop: Stop::Failed(Failure {
                node: id(3),
                cause: FailureCause::Group(probe_error()),
            }),
            called: vec![2],
            last: succeeded(2),
        },
        Case {
            // Step 3's condition is false, so `last` still holds step 2's failure.
            name: "a step condition error with `continue_on_error` fails the step and goes on",
            children: vec![continue_on_error(when(command(2), 2)), when(command(3), 3)],
            errors: &[2],
            failing: &[],
            stop: Stop::Finished,
            called: vec![],
            last: failed(2, StepFailure::Condition(probe_error())),
        },
        Case {
            name: "a step condition error with no `continue_on_error` fails the deployment",
            children: vec![when(command(2), 2), command(3)],
            errors: &[2],
            failing: &[],
            stop: Stop::Failed(Failure {
                node: id(2),
                cause: FailureCause::Step(StepFailure::Condition(probe_error())),
            }),
            called: vec![],
            last: failed(2, StepFailure::Condition(probe_error())),
        },
        Case {
            name: "`OnError::Continue` runs the next step",
            children: vec![continue_on_error(command(2)), command(3)],
            errors: &[],
            failing: &[2],
            stop: Stop::Finished,
            called: vec![2, 3],
            last: succeeded(3),
        },
        Case {
            name: "`OnError::JumpTo` resumes after the group with `continue_on_error`",
            children: vec![
                continue_on_error(group(6, vec![command(2), command(3)])),
                command(4),
            ],
            errors: &[],
            failing: &[2],
            stop: Stop::Finished,
            called: vec![2, 4],
            last: succeeded(4),
        },
        Case {
            name: "`OnError::FailDeployment` stops the run",
            children: vec![command(2), command(3)],
            errors: &[],
            failing: &[2],
            stop: Stop::Failed(Failure {
                node: id(2),
                cause: FailureCause::Step(StepFailure::Code(5)),
            }),
            called: vec![2],
            last: failed(2, StepFailure::Code(5)),
        },
    ];
    for case in cases {
        let mut probe = FakeProbe::new();
        for &n in case.errors {
            probe.file(&path(n), Err(ProbeError::new(ACCESS_DENIED)));
        }
        let mut executor = FakeExecutor::new();
        for &n in case.failing {
            fails_with_code(&mut executor, n);
        }
        let mut state = start(program(case.children));
        let stop = run(&mut state, &mut executor, &probe, &mut Vec::new());
        assert_eq!(stop, case.stop, "{}", case.name);
        let expected: Vec<NodeId> = case.called.into_iter().map(id).collect();
        assert_eq!(called(&executor), expected, "{}", case.name);
        assert_eq!(state.last, case.last, "{}", case.name);
        assert_eq!(state.in_flight, None, "{}", case.name);
        // Only a failure that fails the deployment is recorded. One that a
        // group's `continue_on_error` absorbs is not.
        let recorded = match &stop {
            Stop::Failed(failure) => Some(failure.clone()),
            _ => None,
        };
        assert_eq!(state.failed, recorded, "{}", case.name);
        if stop == Stop::Finished {
            assert_eq!(state.pc, state.program.end(), "{}", case.name);
        }
    }
}

/// A true condition runs the group or the step.
#[test]
fn a_true_condition_runs_the_node() {
    let mut probe = FakeProbe::new();
    probe.file(&path(2), Ok(true)).file(&path(3), Ok(true));
    let mut executor = FakeExecutor::new();
    let mut state = start(program(vec![when(group(2, vec![when(command(3), 3)]), 2)]));
    assert_eq!(
        run(&mut state, &mut executor, &probe, &mut Vec::new()),
        Stop::Finished
    );
    assert_eq!(called(&executor), vec![id(3)]);
}

/// A failure inside nested groups goes to the end of the nearest enclosing
/// group with `continue_on_error`, past a group without it.
#[test]
fn a_failed_step_resumes_after_the_nearest_group_with_continue_on_error() {
    let children = vec![
        continue_on_error(group(
            2,
            vec![group(3, vec![command(4), command(5)]), command(6)],
        )),
        command(7),
    ];
    let mut executor = FakeExecutor::new();
    fails_with_code(&mut executor, 4);
    let mut state = start(program(children.clone()));
    assert_eq!(
        run(
            &mut state,
            &mut executor,
            &FakeProbe::new(),
            &mut Vec::new()
        ),
        Stop::Finished
    );
    assert_eq!(called(&executor), vec![id(4), id(7)]);

    // Without `continue_on_error` on the outer group, the deployment fails.
    let children = vec![
        group(2, vec![group(3, vec![command(4), command(5)])]),
        command(7),
    ];
    let mut executor = FakeExecutor::new();
    fails_with_code(&mut executor, 4);
    let mut state = start(program(children));
    let stop = run(
        &mut state,
        &mut executor,
        &FakeProbe::new(),
        &mut Vec::new(),
    );
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: id(4),
            cause: FailureCause::Step(StepFailure::Code(5)),
        })
    );
    assert_eq!(called(&executor), vec![id(4)]);
    // The program counter stays at the step that failed. Instructions 0 to 2
    // enter the root and groups 2 and 3.
    assert_eq!(state.pc, Pc(3));
}

/// Runs `program` until the deployment fails, with `first` as the probe, and
/// checks that the state file records the failure. Then it starts again from
/// the state file with `second` as the probe, and checks that the run returns
/// the same failure and does nothing else. Returns the failure and the
/// executor, which both runs share.
fn fail_then_resume(
    program: &Program,
    executor: &mut FakeExecutor,
    first: &FakeProbe,
    second: &FakeProbe,
) -> Failure {
    let mut storage = FakeStorage::new();
    let mut state = start(program.clone());
    let stop = deployarr_engine::run(
        &mut state,
        executor,
        &mut FakeServer::new(),
        no_files!(),
        first,
        &mut storage,
        &mut Vec::new(),
    );
    let Stop::Failed(failure) = stop else {
        panic!("the deployment did not fail: {stop:?}");
    };
    assert_eq!(state.failed.as_ref(), Some(&failure));

    let mut storage = storage.restart();
    let mut resumed = resume(&mut storage, program);
    assert_eq!(resumed, state, "the saved failure loads back equal");
    let before = storage.clone();
    let calls = executor.calls().to_vec();
    let mut server = FakeServer::new();
    let mut events = Vec::new();
    let stop = deployarr_engine::run(
        &mut resumed,
        executor,
        &mut server,
        no_files!(),
        second,
        &mut storage,
        &mut events,
    );
    assert_eq!(stop, Stop::Failed(failure.clone()));
    assert_eq!(resumed, state, "the run changes nothing in the state");
    assert_eq!(storage, before, "the run writes no state and no journal");
    assert_eq!(executor.calls(), calls, "the executor sees no step");
    assert_eq!(server.received(), [], "the server gets no call");
    assert_eq!(events, Vec::<Event>::new(), "the sink gets no event");
    failure
}

/// A run from a state whose step failed the deployment returns the same
/// failure, and does not run the step again.
#[test]
fn a_run_from_a_failed_step_returns_the_failure_and_runs_nothing() {
    let program = program(vec![command(2), command(3)]);
    let mut executor = FakeExecutor::new();
    executor.script(id(2), Script::outcome(ExecOutcome::Failed { code: 1 }));
    let probe = FakeProbe::new();
    let failure = fail_then_resume(&program, &mut executor, &probe, &probe);
    assert_eq!(
        failure,
        Failure {
            node: id(2),
            cause: FailureCause::Step(StepFailure::Code(1)),
        }
    );
    assert_eq!(called(&executor), vec![id(2)]);
}

/// A run from a state whose group condition failed to evaluate returns the
/// same failure, and does not evaluate the condition again, even when the
/// probe now answers.
#[test]
fn a_run_from_a_failed_group_condition_returns_the_failure_and_evaluates_nothing() {
    let program = program(vec![
        command(2),
        when(group(3, vec![command(4)]), 3),
        command(5),
    ]);
    let mut executor = FakeExecutor::new();
    let mut first = FakeProbe::new();
    first.file(&path(3), Err(ProbeError::new(ACCESS_DENIED)));
    let mut second = FakeProbe::new();
    second.file(&path(3), Ok(true));
    let failure = fail_then_resume(&program, &mut executor, &first, &second);
    assert_eq!(
        failure,
        Failure {
            node: id(3),
            cause: FailureCause::Group(probe_error()),
        }
    );
    assert_eq!(called(&executor), vec![id(2)]);
}

#[test]
fn set_variable_substitutes_from_variables_then_the_environment() {
    let mut probe = FakeProbe::new();
    probe.env("SystemDrive", "C:");
    let mut state = start(program(vec![
        set_variable(2, "Folder", "%SystemDrive%\\Apps"),
        set_variable(3, "Log", "%Folder%\\log.txt, 100%%"),
    ]));
    let stop = run(
        &mut state,
        &mut FakeExecutor::new(),
        &probe,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    let log = state.vars.get(&name("Log")).expect("the step set `Log`");
    assert_eq!(log.value(), &Value::from("C:\\Apps\\log.txt, 100%"));
    assert_eq!(log.source(), &Source::Step(id(3)));
    assert!(!log.is_secret());
    assert_eq!(state.last, succeeded(3));
}

#[test]
fn a_set_variable_whose_template_names_nothing_fails_its_step() {
    let mut state = start(program(vec![
        set_variable(2, "Folder", "%Nowhere%\\Apps"),
        command(3),
    ]));
    let mut executor = FakeExecutor::new();
    let stop = run(
        &mut state,
        &mut executor,
        &FakeProbe::new(),
        &mut Vec::new(),
    );
    let failure = StepFailure::Substitute {
        template: Template::new("%Nowhere%\\Apps"),
        error: SubstituteError::Undefined {
            name: "Nowhere".to_owned(),
        },
    };
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: id(2),
            cause: FailureCause::Step(failure.clone()),
        })
    );
    assert_eq!(state.last, failed(2, failure));
    assert_eq!(state.vars.get(&name("Folder")), None);
    assert!(executor.calls().is_empty());
}

/// The executor receives the templates substituted, and a variable that it
/// sets records the step as its source.
#[test]
fn the_executor_gets_substituted_templates_and_sets_variables_as_the_step() {
    let mut probe = FakeProbe::new();
    probe.env("windir", r"C:\Windows");
    let mut vars = Vars::new();
    vars.set(
        name("App"),
        "setup.exe",
        Sensitivity::Plain,
        SetSource::Rule,
    )
    .expect("a settable name");
    let mut state = RunState::new(
        DeploymentId(Uuid::nil()),
        program(vec![step(
            2,
            run_command(r"%windir%\system32\cmd.exe /c %App%"),
        )]),
        vars,
    );
    let mut executor = FakeExecutor::new();
    executor.script(
        id(2),
        Script {
            set: vec![
                (name("Result"), Value::from("ok"), Sensitivity::Plain),
                (
                    name("_SMSTSReserved"),
                    Value::from("no"),
                    Sensitivity::Plain,
                ),
            ],
            progress: None,
            save: false,
            outcome: ExecOutcome::Succeeded,
        },
    );
    assert_eq!(
        run(&mut state, &mut executor, &probe, &mut Vec::new()),
        Stop::Finished
    );
    let call = &executor.calls()[0];
    assert_eq!(call.kind, ActionKind::RunCommand);
    assert_eq!(
        call.texts,
        vec![r"C:\Windows\system32\cmd.exe /c setup.exe"]
    );
    let result = state
        .vars
        .get(&name("Result"))
        .expect("the step set `Result`");
    assert_eq!(result.source(), &Source::Step(id(2)));
    assert_eq!(state.vars.get(&name("_SMSTSReserved")), None);
}

/// The executor's own code can set a name that starts with `_`, which a step's
/// process cannot.
#[test]
fn the_executor_sets_an_agent_variable_with_the_agent_as_its_source() {
    struct Reserved;
    impl Executor for Reserved {
        fn execute(
            &mut self,
            _node: NodeId,
            _action: ExecAction<'_>,
            vars: &mut StepVars<'_>,
        ) -> ExecOutcome {
            vars.set_by_agent(name("_Checked"), "passed");
            let refused = vars.set(name("_Checked"), "no", Sensitivity::Plain);
            assert!(refused.is_err());
            ExecOutcome::Succeeded
        }
    }
    let mut state = start(program(vec![command(2)]));
    assert_eq!(
        run(
            &mut state,
            &mut Reserved,
            &FakeProbe::new(),
            &mut Vec::new()
        ),
        Stop::Finished
    );
    let var = state.vars.get(&name("_Checked")).expect("the agent set it");
    assert_eq!(var.value(), &Value::from("passed"));
    assert_eq!(var.source(), &Source::Agent);
}

/// A template that cannot be substituted fails the step before the executor
/// sees it.
#[test]
fn an_executor_step_with_an_undefined_template_fails_before_it_runs() {
    let mut state = start(program(vec![
        continue_on_error(step(2, run_command("%Missing%"))),
        command(3),
    ]));
    let mut executor = FakeExecutor::new();
    assert_eq!(
        run(
            &mut state,
            &mut executor,
            &FakeProbe::new(),
            &mut Vec::new()
        ),
        Stop::Finished
    );
    assert_eq!(called(&executor), vec![id(3)]);
}

#[test]
fn reboots_go_to_the_next_step_or_run_the_same_step_again() {
    let mut executor = FakeExecutor::new();
    executor
        .script(id(2), Script::outcome(ExecOutcome::Reboot { rerun: false }))
        .script(id(3), Script::outcome(ExecOutcome::Reboot { rerun: true }));
    let probe = FakeProbe::new();
    let mut storage = FakeStorage::new();
    let mut state = start(program(vec![command(2), command(3), command(4)]));

    assert_eq!(
        deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            no_files!(),
            &probe,
            &mut storage,
            &mut Vec::new()
        ),
        Stop::Reboot { rerun: false }
    );
    // The reboot loses the state in memory, so the run goes on from the state
    // file.
    let mut state = load(&mut storage).unwrap().expect("a saved state");
    // The program's root is instruction 0, so step 3 is instruction 2.
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.last, succeeded(2));

    // An action keeps its own progress, and the engine saves it with the
    // state before the step runs.
    state.progress = Some(StepProgress(vec![1]));
    assert_eq!(
        deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            no_files!(),
            &probe,
            &mut storage,
            &mut Vec::new()
        ),
        Stop::Reboot { rerun: true }
    );
    let mut state = load(&mut storage).unwrap().expect("a saved state");
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.last, succeeded(2));
    assert_eq!(state.in_flight, None);
    assert_eq!(state.progress, Some(StepProgress(vec![1])));

    assert_eq!(
        deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            no_files!(),
            &probe,
            &mut storage,
            &mut Vec::new()
        ),
        Stop::Finished
    );
    assert_eq!(called(&executor), vec![id(2), id(3), id(3), id(4)]);
    assert_eq!(state.progress, None);
    assert_eq!(state.last, succeeded(4));
}

/// A 20-step sequence with groups, conditions, variables, failures,
/// reboots, a step with files, and a `ServerCall` in an add-on step's
/// expansion. The content source holds the step file.
fn twenty_steps() -> (Program, FakeExecutor, FakeServer, FakeProbe, FakeContent) {
    let children = vec![
        set_variable(2, "Stage", "start"),
        command(3),
        group(
            4,
            vec![
                set_variable(5, "Stage", "%Stage%-group"),
                when(command(6), 6),
                command(7),
                continue_on_error(command(8)),
            ],
        ),
        when(group(9, vec![command(10), command(11)]), 9),
        continue_on_error(group(12, vec![command(13), command(14), command(15)])),
        step(16, json!({ "restart": { "into": "installed_os" } })),
        set_variable(17, "Done", "%Stage%-%Result%"),
        when(command(18), 18),
        group(
            19,
            vec![
                command_with_file(20),
                command(21),
                set_variable(22, "Drive", "%SystemDrive%"),
            ],
        ),
        command(23),
        add_on(24),
        command(25),
    ];
    let expansions = Expansions::from([(id(24), server_call(&["Done"]))]);
    let program = program_with(children, &expansions);
    // The answer marks `Token` secret. A call that took effect a second time
    // would assign `again` and mark `Token` plain.
    let mut server = FakeServer::new();
    server
        .answer(
            server_call_node(&program),
            Ok(vec![
                (
                    settable("Registered"),
                    Value::from("yes"),
                    Sensitivity::Plain,
                ),
                (
                    settable("Token"),
                    Value::from("token-1"),
                    Sensitivity::Secret,
                ),
            ]),
        )
        .answer(
            server_call_node(&program),
            Ok(vec![
                (
                    settable("Registered"),
                    Value::from("again"),
                    Sensitivity::Plain,
                ),
                (
                    settable("Token"),
                    Value::from("token-2"),
                    Sensitivity::Plain,
                ),
            ]),
        );
    let mut executor = FakeExecutor::new();
    executor
        .script(
            id(3),
            Script {
                set: vec![(name("Result"), Value::from("ok"), Sensitivity::Plain)],
                progress: None,
                save: false,
                outcome: ExecOutcome::Succeeded,
            },
        )
        .script(id(7), Script::outcome(ExecOutcome::Reboot { rerun: true }))
        .script(id(8), Script::outcome(ExecOutcome::Failed { code: 1 }))
        .script(id(14), Script::outcome(ExecOutcome::Failed { code: 2 }))
        .script(
            id(16),
            Script::outcome(ExecOutcome::Reboot { rerun: false }),
        );
    let mut probe = FakeProbe::new();
    probe
        .env("SystemDrive", "C:")
        .file(&path(6), Ok(true))
        .file(&path(18), Ok(true));
    (program, executor, server, probe, content_for(20))
}

#[test]
fn a_twenty_step_sequence_runs_to_the_end_and_two_runs_end_equal() {
    let (program, executor, server, probe, content) = twenty_steps();
    let root = temp_dir("twenty-steps");
    let steps = program
        .instrs()
        .iter()
        .filter(|instr| matches!(instr, deployarr_core::program::Instr::Exec { .. }))
        .count();
    assert_eq!(steps, 20);

    let mut ends = Vec::new();
    for _ in 0..2 {
        let mut executor = executor.clone();
        let mut server = server.clone();
        let mut state = start(program.clone());
        let stop = run_through_reboots(
            &mut state,
            &mut executor,
            &mut server,
            &mut StepFolders::new(&root, &content, &mut FakeSecrets::new()),
            &probe,
            &mut FakeStorage::new(),
        );
        assert_eq!(stop, Stop::Finished);
        assert_eq!(state.pc, state.program.end());
        assert_eq!(left_in(&root), Vec::<std::path::PathBuf>::new());
        ends.push((state, executor, server));
    }
    assert_eq!(ends[0], ends[1]);

    let (state, executor, server) = &ends[0];
    let done = state.vars.get(&name("Done")).expect("step 17 set `Done`");
    assert_eq!(done.value(), &Value::from("start-group-ok"));
    let drive = state.vars.get(&name("Drive")).expect("step 22 set `Drive`");
    assert_eq!(drive.value(), &Value::from("C:"));
    let registered = state
        .vars
        .get(&name("Registered"))
        .expect("the server call set `Registered`");
    assert_eq!(registered.value(), &Value::from("yes"));
    assert!(!registered.is_secret());
    let token = state
        .vars
        .get(&name("Token"))
        .expect("the server call set `Token`");
    assert_eq!(token.value(), &Value::from("token-1"));
    assert!(token.is_secret());
    let node = server_call_node(&state.program);
    assert_eq!(
        server.received(),
        [ServerRequest {
            deployment: state.deployment,
            node,
            values: vec![(name("Done"), Some(Value::from("start-group-ok")))],
            max_runtime_secs: None,
        }]
    );
    // Group 9's condition is false. Step 14 fails and skips step 15. The
    // engine sends the `ServerCall` that replaces step 24 to the server.
    let expected: Vec<NodeId> = [3, 6, 7, 7, 8, 13, 14, 16, 18, 20, 21, 23, 25]
        .into_iter()
        .map(id)
        .collect();
    assert_eq!(called(executor), expected);
    assert_eq!(state.last, succeeded(25));
    // Step 20 found its file in its folder, and the steps without files
    // found no folder.
    for call in executor.calls() {
        let files: Vec<(&str, &[u8])> = call
            .files
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        if call.node == id(20) {
            assert_eq!(files, [("step-20.ps1", b"Write-Output 20".as_slice())]);
            let dir = root.join(id_text(20));
            assert_eq!(
                call.texts,
                [format!(r"powershell -File {}\step-20.ps1", dir.display())]
            );
        } else {
            assert_eq!(files, [], "step {:?}", call.node);
        }
    }
    std::fs::remove_dir_all(&root).ok();
}

/// The end of a run with no crash: its state, the steps the executor ran,
/// the server calls that took effect, and the storage.
fn run_without_crash(
    program: &Program,
    executor: &FakeExecutor,
    server: &FakeServer,
    folders: &mut StepFolders<'_>,
    probe: &FakeProbe,
) -> (RunState, Vec<Call>, Vec<ServerRequest>, FakeStorage) {
    let mut executor = executor.clone();
    let mut server = server.clone();
    let mut storage = FakeStorage::new();
    let mut state = start(program.clone());
    let stop = run_through_reboots(
        &mut state,
        &mut executor,
        &mut server,
        folders,
        probe,
        &mut storage,
    );
    assert_eq!(stop, Stop::Finished);
    (
        state,
        executor.calls().to_vec(),
        server.effective().to_vec(),
        storage,
    )
}

fn decode(bytes: &[u8]) -> RunState {
    serde_json::from_slice(bytes).expect("a saved state decodes")
}

/// The crash loses everything in memory. The executor and the server stand
/// for the world outside the agent, so they carry on.
#[test]
fn a_crash_at_every_step_boundary_resumes_to_the_same_end() {
    let (program, executor, server, probe, content) = twenty_steps();
    let root = temp_dir("crash-at-every-boundary");
    let mut secrets = FakeSecrets::new();
    let (expected, expected_calls, expected_effective, mut expected_storage) = run_without_crash(
        &program,
        &executor,
        &server,
        &mut StepFolders::new(&root, &content, &mut secrets),
        &probe,
    );
    assert!(
        expected_calls
            .iter()
            .any(|call| call.node == id(20) && call.files.len() == 1),
        "step 20 ran with its file"
    );
    assert_eq!(
        expected_effective
            .iter()
            .map(|request| request.node)
            .collect::<Vec<_>>(),
        [server_call_node(&program)]
    );
    let expected_journal = read_journal(&mut expected_storage).unwrap();
    assert!(expected_journal.contains(&JournalEntry::StepResult(succeeded(25).unwrap())));

    let mut crashes = 0;
    for boundary in 0.. {
        let mut executor = executor.clone();
        let mut server = server.clone();
        let mut storage = FakeStorage::new();
        let mut state = start(program.clone());
        let mut folders = StepFolders::new(&root, &content, &mut secrets);
        // Run `boundary` instructions. Each one ends at a step boundary, or
        // inside a group's or a skipped step's instruction.
        let mut finished = false;
        for _ in 0..boundary {
            match advance(
                &mut state,
                &mut executor,
                &mut server,
                &mut folders,
                &probe,
                &mut storage,
                &mut Vec::new(),
            ) {
                None | Some(Stop::Reboot { .. }) => {}
                Some(Stop::Finished) => {
                    finished = true;
                    break;
                }
                Some(stop) => panic!("the run stopped at {boundary}: {stop:?}"),
            }
        }
        if finished {
            break;
        }

        let mut storage = storage.restart();
        let mut resumed = resume(&mut storage, &program);
        assert_eq!(
            resumed, state,
            "the state file holds the state at {boundary}"
        );
        let stop = run_through_reboots(
            &mut resumed,
            &mut executor,
            &mut server,
            &mut folders,
            &probe,
            &mut storage,
        );
        assert_eq!(stop, Stop::Finished, "crash at {boundary}");
        assert_eq!(resumed, expected, "crash at {boundary}");
        assert_eq!(executor.calls(), expected_calls, "crash at {boundary}");
        assert_eq!(
            left_in(&root),
            Vec::<std::path::PathBuf>::new(),
            "crash at {boundary}"
        );
        assert_eq!(
            server.effective(),
            expected_effective,
            "crash at {boundary}"
        );
        assert_eq!(
            read_journal(&mut storage).unwrap(),
            expected_journal,
            "crash at {boundary}"
        );
        crashes += 1;
    }
    // Every instruction of the program runs once, except step 7, which
    // reboots and runs again, and the instructions that group 9's false
    // condition skips.
    assert!(crashes > 20, "{crashes} crashes");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_save_stopped_at_any_write_leaves_the_old_or_the_new_state() {
    let (program, executor, server, probe, content) = twenty_steps();
    let root = temp_dir("save-stopped-at-any-write");
    let mut secrets = FakeSecrets::new();
    let mut folders = StepFolders::new(&root, &content, &mut secrets);
    let (_, _, _, full) = run_without_crash(&program, &executor, &server, &mut folders, &probe);
    let saves = full.saved();

    for writes in 0..full.writes() {
        let mut executor = executor.clone();
        let mut server = server.clone();
        let mut storage = FakeStorage::new();
        storage.stop_after(writes);
        let mut state = start(program.clone());
        let stop = run_through_reboots(
            &mut state,
            &mut executor,
            &mut server,
            &mut folders,
            &probe,
            &mut storage,
        );
        let Stop::SaveFailed(error) = stop else {
            panic!("the run stopped at write {writes} with {stop:?}");
        };
        assert!(storage.stopped());

        // The saves before the stop are the first saves of the run with no
        // crash. The stopped save, or the save before the stopped journal
        // append, is the next one.
        let done = storage.saved().len();
        assert_eq!(storage.saved(), &saves[..done]);
        let old = done.checked_sub(1).map(|at| decode(&saves[at]));
        let new = saves.get(done).map(|bytes| decode(bytes));
        let mut next = storage.restart();
        let loaded = load(&mut next).expect("the next start reads a whole state file");
        assert!(
            loaded == old || loaded == new,
            "write {writes} stopped at {:?}",
            error.write
        );
        if error.write == SaveWrite::Temp {
            // The torn temporary file is not a whole state, and the start
            // above did not read it.
            let temp = next.temp().expect("a torn temporary file");
            assert!(serde_json::from_slice::<RunState>(temp).is_err());
        }

        // The run goes on from what the next start read. A command that the
        // stop interrupted fails.
        let mut resumed = loaded.unwrap_or_else(|| start(program.clone()));
        let stop = run_through_reboots(
            &mut resumed,
            &mut executor,
            &mut server,
            &mut folders,
            &probe,
            &mut next,
        );
        assert!(
            matches!(
                &stop,
                Stop::Finished
                    | Stop::Failed(Failure {
                        cause: FailureCause::Step(StepFailure::Interrupted),
                        ..
                    })
            ),
            "write {writes}: {stop:?}"
        );
        read_journal(&mut next).expect("the journal reads past a torn record");
        assert_eq!(
            left_in(&root),
            Vec::<std::path::PathBuf>::new(),
            "write {writes}"
        );
    }
    std::fs::remove_dir_all(&root).ok();
}

/// A crash at any write of a run with a `ServerCall`. The server took the
/// call before the crash, or it did not. Either way the resumed run ends as a
/// run with no crash, because the server replays the first result.
#[test]
fn a_crash_inside_a_server_call_replays_its_first_result() {
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    // Step 3 copies the answer, and the engine runs it itself, so no command
    // that a crash interrupts fails the run.
    let program = program_with(
        vec![add_on(2), set_variable(3, "Copy", "%Registered%")],
        &expansions,
    );
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    // The answer marks `Token` secret. A call that took effect a second time
    // would assign `second` and mark `Token` plain.
    server
        .answer(
            node,
            Ok(vec![
                (
                    settable("Registered"),
                    Value::from("first"),
                    Sensitivity::Plain,
                ),
                (
                    settable("Token"),
                    Value::from("token-1"),
                    Sensitivity::Secret,
                ),
            ]),
        )
        .answer(
            node,
            Ok(vec![
                (
                    settable("Registered"),
                    Value::from("second"),
                    Sensitivity::Plain,
                ),
                (
                    settable("Token"),
                    Value::from("token-2"),
                    Sensitivity::Plain,
                ),
            ]),
        );
    let executor = FakeExecutor::new();
    let probe = FakeProbe::new();
    let (expected, expected_calls, expected_effective, full) =
        run_without_crash(&program, &executor, &server, no_files!(), &probe);
    let copy = expected.vars.get(&name("Copy")).expect("step 3 set it");
    assert_eq!(copy.value(), &Value::from("first"));
    let token = expected.vars.get(&name("Token")).expect("the call set it");
    assert!(token.is_secret());

    let mut replays = 0;
    for writes in 0..full.writes() {
        let mut executor = executor.clone();
        let mut server = server.clone();
        let mut storage = FakeStorage::new();
        storage.stop_after(writes);
        let mut state = start(program.clone());
        let stop = run_through_reboots(
            &mut state,
            &mut executor,
            &mut server,
            no_files!(),
            &probe,
            &mut storage,
        );
        assert!(
            matches!(stop, Stop::SaveFailed(_)),
            "write {writes}: {stop:?}"
        );

        let mut storage = storage.restart();
        let mut resumed = resume(&mut storage, &program);
        let stop = run_through_reboots(
            &mut resumed,
            &mut executor,
            &mut server,
            no_files!(),
            &probe,
            &mut storage,
        );
        assert_eq!(stop, Stop::Finished, "write {writes}");
        assert_eq!(resumed, expected, "write {writes}");
        assert_eq!(executor.calls(), expected_calls, "write {writes}");
        assert_eq!(server.effective(), expected_effective, "write {writes}");
        replays += server.received().len() - server.effective().len();
    }
    assert!(
        replays > 0,
        "no crash fell between a call and its result's save"
    );
}

/// A run of a `ServerCall` at step 2, whose answer step 3 copies to `Copy`,
/// that crashes after the server took the call and before the step's result
/// was saved, so the state file holds `in_flight`. It returns, for each such
/// crash, how the resumed run stopped, its state, and the server.
fn resume_after_a_crash_inside_the_call(
    program: &Program,
    server: &FakeServer,
) -> Vec<(Stop, RunState, FakeServer)> {
    let node = server_call_node(program);
    let probe = FakeProbe::new();
    let mut resumed_runs = Vec::new();
    for writes in 0.. {
        let mut executor = FakeExecutor::new();
        let mut server = server.clone();
        let mut storage = FakeStorage::new();
        storage.stop_after(writes);
        let mut state = start(program.clone());
        let stop = run_through_reboots(
            &mut state,
            &mut executor,
            &mut server,
            no_files!(),
            &probe,
            &mut storage,
        );
        if !matches!(stop, Stop::SaveFailed(_)) {
            break;
        }
        let mut storage = storage.restart();
        let mut resumed = resume(&mut storage, program);
        if server.received().len() != 1 || resumed.in_flight != Some(InFlight { node }) {
            continue;
        }
        let stop = run_through_reboots(
            &mut resumed,
            &mut executor,
            &mut server,
            no_files!(),
            &probe,
            &mut storage,
        );
        resumed_runs.push((stop, resumed, server));
    }
    assert!(
        !resumed_runs.is_empty(),
        "no crash fell between the call and its result's save"
    );
    resumed_runs
}

fn copy_after_a_server_call(expansions: &Expansions) -> Program {
    program_with(
        vec![add_on(2), set_variable(3, "Copy", "%Registered%")],
        expansions,
    )
}

/// The server does not store a failed call, so a `ServerCall` that failed
/// before a crash is sent again on resume and takes a new answer.
#[test]
fn a_server_call_that_failed_before_a_crash_is_sent_again_on_resume() {
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = copy_after_a_server_call(&expansions);
    let node = server_call_node(&program);
    for first in [ServerError::Unreachable, ServerError::Failed { code: 503 }] {
        let mut server = FakeServer::new();
        server.answer(node, Err(first)).answer(
            node,
            Ok(vec![(
                settable("Registered"),
                Value::from("second"),
                Sensitivity::Plain,
            )]),
        );
        for (stop, resumed, server) in resume_after_a_crash_inside_the_call(&program, &server) {
            assert_eq!(stop, Stop::Finished, "{first:?}");
            assert_eq!(server.received().len(), 2, "{first:?}");
            assert_eq!(server.effective(), &server.received()[1..], "{first:?}");
            let registered = resumed
                .vars
                .get(&name("Registered"))
                .expect("the second call set it");
            assert_eq!(registered.value(), &Value::from("second"));
            assert_eq!(registered.source(), &Source::Step(node));
            let copy = resumed.vars.get(&name("Copy")).expect("step 3 set it");
            assert_eq!(copy.value(), &Value::from("second"));
            assert_eq!(resumed.last, succeeded(3));
        }
    }
}

/// The server stores a successful call, so a `ServerCall` that succeeded
/// before a crash gets the same answer on resume and takes no new one.
#[test]
fn a_server_call_that_succeeded_before_a_crash_is_replayed_on_resume() {
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = copy_after_a_server_call(&expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    // A call that took a new answer would assign `second`.
    server
        .answer(
            node,
            Ok(vec![(
                settable("Registered"),
                Value::from("first"),
                Sensitivity::Plain,
            )]),
        )
        .answer(
            node,
            Ok(vec![(
                settable("Registered"),
                Value::from("second"),
                Sensitivity::Plain,
            )]),
        );
    for (stop, resumed, server) in resume_after_a_crash_inside_the_call(&program, &server) {
        assert_eq!(stop, Stop::Finished);
        assert_eq!(server.received().len(), 2);
        assert_eq!(server.effective(), &server.received()[..1]);
        let copy = resumed.vars.get(&name("Copy")).expect("step 3 set it");
        assert_eq!(copy.value(), &Value::from("first"));
        assert_eq!(resumed.last, succeeded(3));
    }
}

#[test]
fn a_server_call_sends_its_values_and_assigns_the_answer_as_the_step() {
    let expansions = Expansions::from([(id(2), server_call(&["Stage", "Missing"]))]);
    let program = program_with(vec![add_on(2)], &expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    server.answer(
        node,
        Ok(vec![
            (
                settable("Registered"),
                Value::from("yes"),
                Sensitivity::Plain,
            ),
            (
                settable("Stage"),
                Value::from("registered"),
                Sensitivity::Plain,
            ),
        ]),
    );
    let mut vars = Vars::new();
    vars.set(
        name("Stage"),
        "start",
        Sensitivity::Plain,
        SetSource::Prompt,
    )
    .unwrap();
    let deployment = DeploymentId(Uuid::from_u128(7));
    let mut state = RunState::new(deployment, program, vars);

    let stop = deployarr_engine::run(
        &mut state,
        &mut FakeExecutor::new(),
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    // A variable that is not set goes as `None`.
    assert_eq!(
        server.received(),
        [ServerRequest {
            deployment,
            node,
            values: vec![
                (name("Stage"), Some(Value::from("start"))),
                (name("Missing"), None),
            ],
            max_runtime_secs: None,
        }]
    );
    for (var, value) in [("Registered", "yes"), ("Stage", "registered")] {
        let var = state.vars.get(&name(var)).expect("the call set it");
        assert_eq!(var.value(), &Value::from(value));
        assert_eq!(var.source(), &Source::Step(node));
        assert!(!var.is_secret());
    }
    assert_eq!(
        state.last,
        Some(StepResult {
            node,
            outcome: StepOutcome::Succeeded,
        })
    );
}

/// Item 9 of the add-on design attacks: a step's command sets a secret, and
/// a `ServerCall` tries to send it to the add-on.
#[test]
fn a_server_call_that_names_a_secret_fails_its_step_and_sends_nothing() {
    let secret = "BULK-ENROLLMENT-TOKEN-7f3a91c2";
    let expansions = Expansions::from([(id(3), server_call(&["HardwareHash", "Token"]))]);
    let program = program_with(vec![command(2), add_on(3), command(4)], &expansions);
    let node = server_call_node(&program);
    let mut executor = FakeExecutor::new();
    executor.script(
        id(2),
        Script {
            set: vec![
                (
                    name("HardwareHash"),
                    Value::from("hash"),
                    Sensitivity::Plain,
                ),
                (name("Token"), Value::from(secret), Sensitivity::Secret),
            ],
            progress: None,
            save: false,
            outcome: ExecOutcome::Succeeded,
        },
    );
    let mut server = FakeServer::new();
    let mut events = Vec::new();
    let mut state = start(program);

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    let failure = StepFailure::SecretSend {
        name: name("Token"),
    };
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node,
            cause: FailureCause::Step(failure.clone()),
        })
    );
    assert_eq!(
        state.last,
        Some(StepResult {
            node,
            outcome: StepOutcome::Failed(failure.clone()),
        })
    );
    assert_eq!(server.received(), []);
    assert_eq!(called(&executor), [id(2)]);
    // The failure names the variable and holds no value.
    let end = Event::StepEnd {
        node,
        end: StepEnd::Failed {
            reason: failure.to_string(),
        },
    };
    assert!(events.contains(&end), "{events:?}");
    assert!(failure.to_string().contains("`Token`"));
    assert!(!format!("{events:?}").contains(secret));
}

/// The text of each log line that `node` wrote.
fn logged(events: &[Event], node: NodeId) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Log {
                node: logged, text, ..
            } if *logged == node => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// A server-side add-on returns a token for a later step. The answer marks
/// it secret, so the redactor masks it. A variable that the answer marks
/// plain stays plain and unmasked.
#[test]
fn a_server_call_answer_marks_each_variable_plain_or_secret() {
    let token = "ENROLLMENT-TOKEN-5d2e8b17";
    let device = "DEVICE-ID-0042";
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = program_with(vec![add_on(2), command(3)], &expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    server.answer(
        node,
        Ok(vec![
            (settable("Token"), Value::from(token), Sensitivity::Secret),
            (
                settable("DeviceId"),
                Value::from(device),
                Sensitivity::Plain,
            ),
        ]),
    );
    let mut executor = FakeExecutor::new();
    executor.log(
        id(3),
        Severity::Info,
        &format!("token {token} for device {device}"),
    );
    let mut events = Vec::new();
    let mut state = start(program);

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    assert_eq!(stop, Stop::Finished);
    let secret = state.vars.get(&name("Token")).expect("the call set it");
    assert_eq!(secret.value(), &Value::from(token));
    assert_eq!(secret.source(), &Source::Step(node));
    assert!(secret.is_secret());
    let plain = state.vars.get(&name("DeviceId")).expect("the call set it");
    assert_eq!(plain.source(), &Source::Step(node));
    assert!(!plain.is_secret());
    // Step 3's line holds both values. The redactor masks the token and
    // leaves the device ID.
    let lines = logged(&events, id(3));
    let [line] = lines.as_slice() else {
        panic!("expected one line from step 3, found {events:?}");
    };
    assert!(!line.contains(token), "{line}");
    assert!(line.contains(device), "{line}");
    assert!(!format!("{events:?}").contains(token));
}

/// A token that one add-on's answer marks secret cannot go back to the
/// server through a later `ServerCall`.
#[test]
fn a_server_call_cannot_send_a_secret_that_an_answer_marked() {
    let token = "ENROLLMENT-TOKEN-5d2e8b17";
    let expansions =
        Expansions::from([(id(2), server_call(&[])), (id(3), server_call(&["Token"]))]);
    let program = program_with(vec![add_on(2), add_on(3), command(4)], &expansions);
    let [first, second] = server_call_nodes(&program)[..] else {
        panic!("expected two `ServerCall` steps");
    };
    let mut server = FakeServer::new();
    server.answer(
        first,
        Ok(vec![(
            settable("Token"),
            Value::from(token),
            Sensitivity::Secret,
        )]),
    );
    let mut executor = FakeExecutor::new();
    let mut events = Vec::new();
    let mut state = start(program);

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    let failure = StepFailure::SecretSend {
        name: name("Token"),
    };
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: second,
            cause: FailureCause::Step(failure),
        })
    );
    // The server got only the first call.
    assert_eq!(
        server
            .received()
            .iter()
            .map(|request| request.node)
            .collect::<Vec<_>>(),
        [first]
    );
    assert_eq!(called(&executor), []);
    assert!(!format!("{events:?}").contains(token));
}

/// An answer that marks an already secret variable plain changes its value
/// and leaves it secret, so the redactor masks the new value too.
#[test]
fn an_answer_that_marks_a_secret_variable_plain_leaves_it_secret() {
    let old = "OLD-TOKEN-91c4";
    let new = "NEW-TOKEN-7e0a";
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = program_with(vec![add_on(2), command(3)], &expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    server.answer(
        node,
        Ok(vec![(
            settable("Token"),
            Value::from(new),
            Sensitivity::Plain,
        )]),
    );
    let mut executor = FakeExecutor::new();
    executor.log(id(3), Severity::Info, &format!("token {new}"));
    let mut vars = Vars::new();
    vars.set(name("Token"), old, Sensitivity::Secret, SetSource::Prompt)
        .unwrap();
    let mut state = RunState::new(DeploymentId(Uuid::nil()), program, vars);
    let mut events = Vec::new();

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    assert_eq!(stop, Stop::Finished);
    let var = state.vars.get(&name("Token")).expect("the call set it");
    assert_eq!(var.value(), &Value::from(new));
    assert_eq!(var.source(), &Source::Step(node));
    assert!(var.is_secret());
    let lines = logged(&events, id(3));
    let [line] = lines.as_slice() else {
        panic!("expected one line from step 3, found {events:?}");
    };
    assert!(!line.contains(new), "{line}");
}

#[test]
fn a_server_call_without_an_answer_fails_its_step() {
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = program_with(vec![add_on(2), command(3)], &expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    server.answer(node, Err(ServerError::Unreachable));
    let mut executor = FakeExecutor::new();
    let mut state = start(program);

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Vec::new(),
    );
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node,
            cause: FailureCause::Step(StepFailure::Server(ServerError::Unreachable)),
        })
    );
    assert_eq!(server.received().len(), 1);
    assert_eq!(server.effective(), []);
    assert_eq!(called(&executor), []);
}

#[test]
fn a_server_call_with_no_server_says_that_the_agent_has_no_server() {
    let expansions = Expansions::from([(id(2), server_call(&[]))]);
    let program = program_with(vec![add_on(2), command(3)], &expansions);
    let node = server_call_node(&program);
    let mut server = FakeServer::new();
    server.answer(node, Err(ServerError::NoServer));
    let mut executor = FakeExecutor::new();
    let mut state = start(program);
    let mut events = Vec::new();

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    let failure = StepFailure::Server(ServerError::NoServer);
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node,
            cause: FailureCause::Step(failure.clone()),
        })
    );
    assert_eq!(called(&executor), []);
    let reason = events
        .iter()
        .find_map(|event| match event {
            Event::StepEnd {
                node: ended,
                end: StepEnd::Failed { reason },
            } if *ended == node => Some(reason.clone()),
            _ => None,
        })
        .expect("the step ends with a failure");
    assert_eq!(reason, failure.to_string());
    assert!(
        reason.contains("the agent has no server to send the call to"),
        "{reason}"
    );
    assert!(!reason.contains("failed the call with code"), "{reason}");
}

#[test]
fn a_server_error_keeps_its_serde_form() {
    for (error, form) in [
        (ServerError::NoServer, json!("no_server")),
        (ServerError::Unreachable, json!("unreachable")),
        (
            ServerError::Failed { code: 503 },
            json!({"failed": {"code": 503}}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(error).expect("a server error converts"),
            form
        );
        assert_eq!(
            serde_json::from_value::<ServerError>(form).expect("the form parses"),
            error
        );
    }
}

/// The root's instruction saves with 3 writes. Step 2 saves `in_flight` with
/// 3 more and journals its start with a fourth. Its result's save starts at
/// write 8.
const STEP_2_RESULT_SAVE: usize = 7;
const STEP_2_IN_FLIGHT_SAVE: usize = 3;

#[test]
fn a_failed_save_stops_the_run_before_the_next_step_and_before_a_reboot() {
    let probe = FakeProbe::new();
    let children = vec![command(2), command(3)];

    let mut executor = FakeExecutor::new();
    executor.script(id(2), Script::outcome(ExecOutcome::Reboot { rerun: false }));
    let mut storage = FakeStorage::new();
    storage.stop_after(STEP_2_RESULT_SAVE);
    let mut state = start(program(children.clone()));
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &probe,
        &mut storage,
        &mut Vec::new(),
    );
    let Stop::SaveFailed(error) = stop else {
        panic!("the run did not stop: {stop:?}");
    };
    assert_eq!(error.write, SaveWrite::Temp);
    assert_eq!(called(&executor), vec![id(2)]);

    let mut executor = FakeExecutor::new();
    let mut storage = FakeStorage::new();
    storage.stop_after(STEP_2_IN_FLIGHT_SAVE);
    let mut state = start(program(children));
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &probe,
        &mut storage,
        &mut Vec::new(),
    );
    assert!(matches!(stop, Stop::SaveFailed(_)), "{stop:?}");
    assert_eq!(called(&executor), vec![]);
}

/// Runs `step` as node 2, followed by step 3, and stops the storage while
/// step 2 runs. Then it starts again from the state file.
fn interrupt(step: Json) -> (Stop, RunState, FakeExecutor) {
    let program = program(vec![step, command(3)]);
    let mut executor = FakeExecutor::new();
    let mut storage = FakeStorage::new();
    storage.stop_after(STEP_2_RESULT_SAVE);
    let mut state = start(program.clone());
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert!(matches!(stop, Stop::SaveFailed(_)), "{stop:?}");
    assert_eq!(called(&executor), vec![id(2)]);

    let mut storage = storage.restart();
    let mut state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    let mut executor = FakeExecutor::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(state.in_flight, None);
    (stop, state, executor)
}

fn limits(rerun: bool) -> Json {
    json!({ "max_runtime_secs": null, "rerun_if_interrupted": rerun })
}

#[test]
fn an_interrupted_command_fails_unless_it_may_run_again() {
    let commands = |rerun: bool| {
        [
            step(
                2,
                json!({ "run_command": {
                    "command": "cmd /c step 2",
                    "working_dir": null,
                    "limits": limits(rerun),
                } }),
            ),
            step(
                2,
                json!({ "run_powershell": {
                    "script": "step-2.ps1",
                    "args": [],
                    "limits": limits(rerun),
                } }),
            ),
        ]
    };
    for command in commands(false) {
        let (stop, state, executor) = interrupt(command.clone());
        let failure = Failure {
            node: id(2),
            cause: FailureCause::Step(StepFailure::Interrupted),
        };
        assert_eq!(stop, Stop::Failed(failure), "{command}");
        assert_eq!(state.last, failed(2, StepFailure::Interrupted), "{command}");
        assert_eq!(called(&executor), vec![], "{command}");
    }
    for command in commands(true) {
        let (stop, state, executor) = interrupt(command.clone());
        assert_eq!(stop, Stop::Finished, "{command}");
        assert_eq!(state.last, succeeded(3), "{command}");
        assert_eq!(called(&executor), vec![id(2), id(3)], "{command}");
    }
}

/// The `StepStart` and `StepEnd` events of node `n`, in order.
fn step_events(events: &[Event], n: u32) -> Vec<Event> {
    events
        .iter()
        .filter(|event| match event {
            Event::StepStart { node, .. } | Event::StepEnd { node, .. } => *node == id(n),
            Event::Log { .. } => false,
        })
        .cloned()
        .collect()
}

fn step_start(n: u32) -> Event {
    Event::StepStart {
        node: id(n),
        kind: ActionKind::RunCommand,
        templates: vec![format!("cmd /c step {n}")],
    }
}

#[test]
fn an_interrupted_command_ends_in_the_next_run_with_no_start_in_it() {
    let program = program(vec![command(2), command(3)]);
    let mut storage = FakeStorage::new();
    storage.stop_after(STEP_2_RESULT_SAVE);
    let mut state = start(program.clone());
    let mut first = Vec::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut FakeExecutor::new(),
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut first,
    );
    assert!(matches!(stop, Stop::SaveFailed(_)), "{stop:?}");
    let ended = Event::StepEnd {
        node: id(2),
        end: StepEnd::Succeeded,
    };
    assert_eq!(step_events(&first, 2), vec![step_start(2), ended]);

    let mut storage = storage.restart();
    let mut state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    let mut next = Vec::new();
    let mut executor = FakeExecutor::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut next,
    );
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(called(&executor), vec![]);
    let failed = Event::StepEnd {
        node: id(2),
        end: StepEnd::Failed {
            reason: StepFailure::Interrupted.to_string(),
        },
    };
    assert_eq!(step_events(&next, 2), vec![failed]);
}

#[test]
fn a_failed_in_flight_save_leaves_a_start_with_no_end_until_the_next_run() {
    let program = program(vec![command(2), command(3)]);
    // The save of step 2's `in_flight` stops at its temporary file, its
    // flush, or its rename.
    for writes in STEP_2_IN_FLIGHT_SAVE..STEP_2_IN_FLIGHT_SAVE + 3 {
        let mut storage = FakeStorage::new();
        storage.stop_after(writes);
        let mut state = start(program.clone());
        let mut first = Vec::new();
        let stop = deployarr_engine::run(
            &mut state,
            &mut FakeExecutor::new(),
            &mut FakeServer::new(),
            no_files!(),
            &FakeProbe::new(),
            &mut storage,
            &mut first,
        );
        assert!(matches!(stop, Stop::SaveFailed(_)), "{writes}: {stop:?}");
        assert_eq!(step_events(&first, 2), vec![step_start(2)], "{writes}");

        let mut storage = storage.restart();
        let mut state = resume(&mut storage, &program);
        assert_eq!(state.in_flight, None, "{writes}");
        let mut next = Vec::new();
        let mut executor = FakeExecutor::new();
        let stop = deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            no_files!(),
            &FakeProbe::new(),
            &mut storage,
            &mut next,
        );
        assert_eq!(stop, Stop::Finished, "{writes}");
        assert_eq!(called(&executor), vec![id(2), id(3)], "{writes}");
        let ended = Event::StepEnd {
            node: id(2),
            end: StepEnd::Succeeded,
        };
        assert_eq!(
            step_events(&next, 2),
            vec![step_start(2), ended],
            "{writes}"
        );
    }
}

#[test]
fn an_interrupted_typed_action_runs_again() {
    let restart = step(2, json!({ "restart": { "into": "installed_os" } }));
    let (stop, state, executor) = interrupt(restart);
    assert_eq!(stop, Stop::Finished);
    assert_eq!(state.last, succeeded(3));
    assert_eq!(called(&executor), vec![id(2), id(3)]);
}

#[test]
fn an_interrupted_step_keeps_its_progress_until_its_result() {
    let program = program(vec![step(
        2,
        json!({ "restart": { "into": "installed_os" } }),
    )]);
    let mut storage = FakeStorage::new();
    let mut state = start(program.clone());
    state.progress = Some(StepProgress(vec![7]));
    // The root's save is 3 writes, and the save of `in_flight` 3 more.
    storage.stop_after(6);
    let stop = deployarr_engine::run(
        &mut state,
        &mut FakeExecutor::new(),
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert!(matches!(stop, Stop::SaveFailed(_)), "{stop:?}");

    let mut storage = storage.restart();
    let mut state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    assert_eq!(state.progress, Some(StepProgress(vec![7])));
    let stop = deployarr_engine::run(
        &mut state,
        &mut FakeExecutor::new(),
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(state.progress, None);
}

/// An executor that records each step's `run_in`.
struct RunIns(Vec<RunIn>);

impl Executor for RunIns {
    fn execute(
        &mut self,
        _node: NodeId,
        _action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        self.0.push(vars.run_in());
        ExecOutcome::Succeeded
    }
}

#[test]
fn the_executor_reads_each_steps_run_in() {
    let steps = ["win_pe", "full_os", "either"].into_iter().zip(2..);
    let program = program(
        steps
            .map(|(run_in, n)| {
                let mut step = command(n);
                step["step"]["run_in"] = json!(run_in);
                step
            })
            .collect(),
    );
    let mut executor = RunIns(Vec::new());
    let stop = deployarr_engine::run(
        &mut start(program),
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(executor.0, [RunIn::WinPe, RunIn::FullOs, RunIn::Either]);
}

/// An executor that fails each step with code 5 and this reason.
struct Fails(&'static str);

impl Executor for Fails {
    fn execute(
        &mut self,
        _node: NodeId,
        _action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        vars.fail(5, self.0)
    }
}

#[test]
fn a_reason_that_the_executor_gives_is_redacted_in_the_result_the_event_and_the_journal() {
    let mut state = start(program(vec![command(2)]));
    state
        .vars
        .set(
            name("ProductKey"),
            "AAAAA-BBBBB",
            Sensitivity::Secret,
            SetSource::Prompt,
        )
        .expect("a name that a step can set");
    let mut storage = FakeStorage::new();
    let mut events: Vec<Event> = Vec::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut Fails("the key AAAAA-BBBBB is not valid"),
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut events,
    );
    let failure = StepFailure::Reason {
        code: 5,
        reason: "the key ████████ is not valid".to_owned(),
    };
    let text = "the step failed with code 5: the key ████████ is not valid";
    assert_eq!(failure.to_string(), text);
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: id(2),
            cause: FailureCause::Step(failure.clone()),
        })
    );
    assert_eq!(state.last, failed(2, failure.clone()));
    assert_eq!(
        events.last(),
        Some(&Event::StepEnd {
            node: id(2),
            end: StepEnd::Failed {
                reason: text.to_owned(),
            },
        })
    );
    let journal = read_journal(&mut storage).expect("the journal reads");
    assert_eq!(
        journal.last(),
        Some(&JournalEntry::StepResult(StepResult {
            node: id(2),
            outcome: StepOutcome::Failed(failure),
        }))
    );
}

/// A typed action as node 2, followed by step 3, that starts with progress
/// 1.
fn progress_program() -> (Program, RunState) {
    let program = program(vec![
        step(2, json!({ "restart": { "into": "installed_os" } })),
        command(3),
    ]);
    let mut state = start(program.clone());
    state.progress = Some(StepProgress(vec![1]));
    (program, state)
}

/// The writes before step 2's own save: the root's save, and the save of
/// `in_flight` and its journal record.
const STEP_2_OWN_SAVE: usize = STEP_2_RESULT_SAVE;

#[test]
fn a_step_saves_its_progress_with_in_flight_set() {
    let (program, mut state) = progress_program();
    let mut executor = FakeExecutor::new();
    executor.script(
        id(2),
        Script::outcome(ExecOutcome::Succeeded).saving(StepProgress(vec![2])),
    );
    let mut storage = FakeStorage::new();
    // The step's own save is 3 writes. The crash comes at the next write,
    // the engine's save of the step's result.
    storage.stop_after(STEP_2_OWN_SAVE + 3);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    let Stop::SaveFailed(error) = stop else {
        panic!("the run did not stop: {stop:?}");
    };
    assert_eq!(error.write, SaveWrite::Temp);
    let call = &executor.calls()[0];
    assert_eq!(call.progress, Some(StepProgress(vec![1])));
    assert_eq!(call.save, Some(Ok(())));

    let mut storage = storage.restart();
    let mut state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    assert_eq!(state.progress, Some(StepProgress(vec![2])));
    assert_eq!(state.last, None);

    // The typed action runs again and reads the progress it saved.
    let mut executor = FakeExecutor::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(called(&executor), vec![id(2), id(3)]);
    assert_eq!(executor.calls()[0].progress, Some(StepProgress(vec![2])));
    assert_eq!(state.progress, None);
    assert_eq!(state.last, succeeded(3));
}

#[test]
fn a_failed_save_through_the_handle_stops_the_run_with_no_result() {
    let (program, mut state) = progress_program();
    let mut executor = FakeExecutor::new();
    executor.script(
        id(2),
        Script::outcome(ExecOutcome::Succeeded).saving(StepProgress(vec![2])),
    );
    let mut storage = FakeStorage::new();
    // The step's own save stops at its first write.
    storage.stop_after(STEP_2_OWN_SAVE);
    let mut events = Vec::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut events,
    );
    let Stop::SaveFailed(error) = stop else {
        panic!("the run did not stop: {stop:?}");
    };
    assert_eq!(error.write, SaveWrite::Temp);
    // The step got the error, and the run stopped with it before step 3,
    // although the step returned success.
    assert_eq!(executor.calls()[0].save, Some(Err(error)));
    assert_eq!(called(&executor), vec![id(2)]);
    assert_eq!(state.last, None);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::StepEnd { .. })),
        "{events:?}"
    );

    let mut storage = storage.restart();
    assert!(
        !read_journal(&mut storage)
            .unwrap()
            .iter()
            .any(|entry| matches!(entry, JournalEntry::StepResult(_))),
        "the journal holds no step result"
    );
    let state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, Some(InFlight { node: id(2) }));
    assert_eq!(state.progress, Some(StepProgress(vec![1])));
    assert_eq!(state.last, None);
}

#[test]
fn progress_set_before_a_rerun_reboot_reaches_the_rerun() {
    let (program, mut state) = progress_program();
    let mut executor = FakeExecutor::new();
    executor.script(
        id(2),
        Script {
            progress: Some(StepProgress(vec![5])),
            ..Script::outcome(ExecOutcome::Reboot { rerun: true })
        },
    );
    let mut storage = FakeStorage::new();
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Reboot { rerun: true });
    assert_eq!(executor.calls()[0].save, None);

    // The engine's save after the step wrote the progress that the step set.
    let mut state = resume(&mut storage, &program);
    assert_eq!(state.in_flight, None);
    assert_eq!(state.progress, Some(StepProgress(vec![5])));
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(called(&executor), vec![id(2), id(2), id(3)]);
    assert_eq!(executor.calls()[1].progress, Some(StepProgress(vec![5])));
    assert_eq!(state.progress, None);
}

/// Step 2, then `step_3` with a condition that asks whether `C:\node-3`
/// exists, then step 4 with a condition that asks whether `C:\node-4`
/// exists. Step 3 is instruction 2.
fn rerun_program(step_3: Json) -> Program {
    program(vec![command(2), when(step_3, 3), when(command(4), 4)])
}

/// A probe for which step 3's condition holds.
fn step_3_holds() -> FakeProbe {
    let mut probe = FakeProbe::new();
    probe.file(&path(3), Ok(true));
    probe
}

/// Runs one instruction with a fresh server, no step files, and no events
/// that the test reads.
fn advance_one(
    state: &mut RunState,
    executor: &mut FakeExecutor,
    probe: &dyn Probe,
    storage: &mut FakeStorage,
) -> Option<Stop> {
    advance(
        state,
        executor,
        &mut FakeServer::new(),
        no_files!(),
        probe,
        storage,
        &mut Vec::new(),
    )
}

/// Runs [`rerun_program`] with a command as step 3, whose condition holds,
/// until step 3 sets `progress` and returns `Reboot { rerun: true }`. Then it
/// loads the state that the reboot leaves.
fn reboot_in_step_3(
    executor: &mut FakeExecutor,
    progress: Option<StepProgress>,
    storage: &mut FakeStorage,
) -> RunState {
    executor.script(
        id(3),
        Script {
            progress,
            ..Script::outcome(ExecOutcome::Reboot { rerun: true })
        },
    );
    let mut state = start(rerun_program(command(3)));
    let stop = deployarr_engine::run(
        &mut state,
        executor,
        &mut FakeServer::new(),
        no_files!(),
        &step_3_holds(),
        storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Reboot { rerun: true });
    let state = load(storage).unwrap().expect("a saved state");
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.in_flight, None);
    assert_eq!(state.started, Some(Started { node: id(3) }));
    state
}

#[test]
fn a_step_runs_again_after_a_rerun_reboot_when_its_condition_is_now_false() {
    for progress in [Some(StepProgress(vec![9])), None] {
        let mut executor = FakeExecutor::new();
        let mut storage = FakeStorage::new();
        let mut state = reboot_in_step_3(&mut executor, progress.clone(), &mut storage);
        assert_eq!(state.progress, progress);

        // After the reboot, step 3's condition is false. The step has
        // started, so it runs again with its progress. Step 4's condition is
        // evaluated as usual, and it is false, so the run skips step 4.
        let fails = FakeProbe::new();
        let stop = deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            no_files!(),
            &fails,
            &mut storage,
            &mut Vec::new(),
        );
        assert_eq!(stop, Stop::Finished, "{progress:?}");
        assert_eq!(called(&executor), vec![id(2), id(3), id(3)]);
        assert_eq!(executor.calls()[2].progress, progress);
        assert_eq!(state.started, None);
        assert_eq!(state.progress, None);
        assert_eq!(state.last, succeeded(3));
        assert_eq!(load(&mut storage).unwrap(), Some(state));
    }
}

/// A probe that fails the test when the engine asks it about a condition.
struct Unasked;

impl Probe for Unasked {
    fn env_var(&self, _name: &str) -> Option<String> {
        None
    }

    fn registry_key_exists(&self, _key: &RegKey) -> Result<bool, ProbeError> {
        panic!("the engine asked about a registry key")
    }

    fn registry_value(&self, _key: &RegKey, _name: &str) -> Result<Option<RegValue>, ProbeError> {
        panic!("the engine asked about a registry value")
    }

    fn file_exists(&self, path: &str) -> Result<bool, ProbeError> {
        panic!("the engine asked whether {path} exists")
    }

    fn folder_exists(&self, path: &str) -> Result<bool, ProbeError> {
        panic!("the engine asked whether {path} exists")
    }

    fn file_version(&self, path: &str) -> Result<Option<FileVersion>, ProbeError> {
        panic!("the engine asked for the version of {path}")
    }

    fn modified(&self, path: &str) -> Result<OffsetDateTime, ProbeError> {
        panic!("the engine asked when {path} changed")
    }

    fn installed_msi(&self, _product: &MsiProduct) -> Result<bool, ProbeError> {
        panic!("the engine asked about an MSI product")
    }

    fn wmi_has_rows(&self, _namespace: &str, _query: &str) -> Result<bool, WmiError> {
        panic!("the engine ran a WMI query")
    }
}

#[test]
fn a_rerun_does_not_evaluate_the_condition_so_it_cannot_fail_to_evaluate() {
    let mut executor = FakeExecutor::new();
    let mut storage = FakeStorage::new();
    let mut state = reboot_in_step_3(&mut executor, None, &mut storage);
    assert_eq!(
        advance_one(&mut state, &mut executor, &Unasked, &mut storage),
        None
    );
    assert_eq!(state.pc, Pc(3));
    assert_eq!(state.last, succeeded(3));
    assert_eq!(called(&executor), vec![id(2), id(3), id(3)]);
}

#[test]
fn a_rerun_that_fails_the_deployment_clears_its_started_record() {
    let mut executor = FakeExecutor::new();
    let mut storage = FakeStorage::new();
    let mut state = reboot_in_step_3(&mut executor, Some(StepProgress(vec![9])), &mut storage);
    fails_with_code(&mut executor, 3);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    let failure = Failure {
        node: id(3),
        cause: FailureCause::Step(StepFailure::Code(5)),
    };
    assert_eq!(stop, Stop::Failed(failure));
    assert_eq!(state.last, failed(3, StepFailure::Code(5)));
    assert_eq!(state.started, None);
    assert_eq!(state.progress, None);
    assert_eq!(load(&mut storage).unwrap(), Some(state));
}

#[test]
fn an_interrupted_step_runs_again_after_a_crash_when_its_condition_is_now_false() {
    // A typed action runs again after a crash.
    let restart = step(3, json!({ "restart": { "into": "installed_os" } }));
    let mut executor = FakeExecutor::new();
    let holds = step_3_holds();
    let mut storage = FakeStorage::new();
    let mut state = start(rerun_program(restart));
    // The root, then step 2.
    for _ in 0..2 {
        assert_eq!(
            advance_one(&mut state, &mut executor, &holds, &mut storage),
            None
        );
    }
    state.progress = Some(StepProgress(vec![9]));
    // Step 3 saves `in_flight` with 3 writes, and the storage stops at the
    // journal's record of its start.
    storage.stop_after(3);
    let stop = advance_one(&mut state, &mut executor, &holds, &mut storage);
    assert!(matches!(stop, Some(Stop::SaveFailed(_))), "{stop:?}");

    let mut storage = storage.restart();
    let mut state = load(&mut storage).unwrap().expect("a saved state");
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.in_flight, Some(InFlight { node: id(3) }));
    assert_eq!(state.started, Some(Started { node: id(3) }));
    assert_eq!(state.progress, Some(StepProgress(vec![9])));

    // After the crash, step 3's condition is false. The step has started,
    // so it runs again with its progress.
    let fails = FakeProbe::new();
    assert_eq!(
        advance_one(&mut state, &mut executor, &fails, &mut storage),
        None
    );
    let saved = load(&mut storage).unwrap().expect("a saved state");
    assert_eq!(saved, state);
    assert_eq!(saved.pc, Pc(3));
    assert_eq!(saved.in_flight, None);
    assert_eq!(saved.started, None);
    assert_eq!(saved.progress, None);
    assert_eq!(saved.last, succeeded(3));
    assert_eq!(called(&executor), vec![id(2), id(3)]);
    assert_eq!(executor.calls()[1].progress, Some(StepProgress(vec![9])));
}

#[test]
fn a_step_whose_condition_is_false_when_the_run_first_reaches_it_is_skipped() {
    let mut executor = FakeExecutor::new();
    let mut state = start(rerun_program(command(3)));
    let mut events = Vec::new();
    let stop = run(&mut state, &mut executor, &FakeProbe::new(), &mut events);
    assert_eq!(stop, Stop::Finished);
    assert_eq!(called(&executor), vec![id(2)]);
    assert_eq!(state.last, succeeded(2));
    assert_eq!(state.started, None);
    assert_eq!(
        logged(&events, id(3)),
        ["Step skipped, because its condition is false"]
    );
}

#[test]
fn a_saved_started_record_loads_only_when_it_names_the_step_at_pc() {
    let mut vars = Vars::new();
    vars.set(
        name("Password"),
        "hunter2-secret",
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .unwrap();
    let program = program(vec![command(2), command(3)]);
    let mut state = RunState::new(DeploymentId(Uuid::nil()), program, vars);
    state.pc = Pc(1);
    state.started = Some(Started { node: id(2) });
    let mut storage = FakeStorage::new();
    save(&mut storage, &state).unwrap();
    assert_eq!(load(&mut storage), Ok(Some(state.clone())));

    state.started = Some(Started { node: id(3) });
    save(&mut storage, &state).unwrap();
    let error = load(&mut storage).expect_err("step 3 is not at `pc`");
    assert_eq!(
        error,
        LoadError::Started {
            node: id(3),
            pc: Pc(1)
        }
    );
    assert!(!error.to_string().contains("hunter2"), "{error}");
}

#[test]
fn a_state_whose_in_flight_step_is_not_at_its_pc_fails_to_load() {
    let mut state = start(program(vec![command(2), command(3)]));
    state.pc = Pc(1);
    state.in_flight = Some(InFlight { node: id(3) });
    let mut storage = FakeStorage::new();
    save(&mut storage, &state).unwrap();
    assert_eq!(
        load(&mut storage),
        Err(LoadError::InFlight {
            node: id(3),
            pc: Pc(1)
        })
    );
}

#[test]
fn a_load_error_holds_no_text_from_the_state_file() {
    let mut vars = Vars::new();
    vars.set(
        name("Password"),
        "hunter2-secret",
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .unwrap();
    let state = RunState::new(DeploymentId(Uuid::nil()), program(vec![command(2)]), vars);
    let mut storage = FakeStorage::new();
    save(&mut storage, &state).unwrap();
    let text = String::from_utf8(storage.state().unwrap().to_vec()).unwrap();
    assert!(text.contains("hunter2-secret"));

    // A value of the wrong type, so serde's own message would quote it.
    let broken = text.replace(r#"{"scalar":"hunter2-secret"}"#, r#""hunter2-secret""#);
    assert_ne!(broken, text);
    let mut storage = FakeStorage::new();
    storage.write_temp(broken.as_bytes()).unwrap();
    storage.replace_state().unwrap();
    let error = load(&mut storage).expect_err("the state file is broken");
    assert!(matches!(error, LoadError::Decode { .. }), "{error:?}");
    assert!(!error.to_string().contains("hunter2"), "{error}");
}

#[test]
fn a_state_file_reads_the_deployment_id_only_in_the_guid_forms_of_a_task_sequence() {
    let id = Uuid::from_u128(0xe2b6a5f1_4c3d_4b2a_9f8e_7d6c5b4a3f21);
    let state = RunState::new(DeploymentId(id), program(vec![command(2)]), Vars::new());
    // The text that `uuid`'s own serializer wrote before `DeploymentId`
    // moved into `deployarr-core`.
    let old = format!(r#""deployment":{}"#, serde_json::to_string(&id).unwrap());
    assert_eq!(
        old,
        r#""deployment":"e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21""#
    );
    let mut storage = FakeStorage::new();
    save(&mut storage, &state).unwrap();
    let text = String::from_utf8(storage.state().unwrap().to_vec()).unwrap();
    assert!(text.contains(&old), "{text}");

    for (written, reads) in [
        ("e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21", true),
        ("E2B6A5F1-4C3D-4B2A-9F8E-7D6C5B4A3F21", true),
        ("{e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21}", true),
        ("urn:uuid:e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21", false),
        ("e2b6a5f14c3d4b2a9f8e7d6c5b4a3f21", false),
    ] {
        let changed = text.replace(&old, &format!(r#""deployment":"{written}""#));
        let mut storage = FakeStorage::new();
        storage.write_temp(changed.as_bytes()).unwrap();
        storage.replace_state().unwrap();
        let loaded = load(&mut storage);
        if reads {
            assert_eq!(loaded, Ok(Some(state.clone())), "{written}");
        } else {
            assert!(
                matches!(loaded, Err(LoadError::Decode { .. })),
                "{written}: {loaded:?}"
            );
        }
    }
}

/// A folder of its own under the system's temporary folder.
fn temp_dir(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("deployarr-engine-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn file_storage_saves_loads_and_journals() {
    let dir = temp_dir("file-storage");
    let mut storage = FileStorage::new(&dir);
    assert_eq!(load(&mut storage), Ok(None));
    assert_eq!(read_journal(&mut storage), Ok(vec![]));

    let mut executor = FakeExecutor::new();
    executor.script(id(2), Script::outcome(ExecOutcome::Reboot { rerun: false }));
    let mut state = start(program(vec![command(2), command(3)]));
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Reboot { rerun: false });
    assert_eq!(load(&mut storage), Ok(Some(state.clone())));
    assert!(!dir.join(FileStorage::TEMP).exists());

    // A crash in the middle of a save leaves a torn temporary file, which a
    // load does not read.
    std::fs::write(dir.join(FileStorage::TEMP), b"{\"deploym").unwrap();
    let mut storage = FileStorage::new(&dir);
    let mut state = load(&mut storage).unwrap().expect("a saved state");
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(load(&mut storage), Ok(Some(state)));

    let journal = read_journal(&mut storage).unwrap();
    assert_eq!(
        journal,
        vec![
            JournalEntry::StepStarted { node: id(2) },
            JournalEntry::StepResult(succeeded(2).unwrap()),
            JournalEntry::StepStarted { node: id(3) },
            JournalEntry::StepResult(succeeded(3).unwrap()),
        ]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_journal_keeps_the_record_after_a_torn_one() {
    let mut storage = FakeStorage::new();
    storage.append_journal(b"\n{\"step_sta").unwrap();
    deployarr_engine::append(&mut storage, &JournalEntry::StepStarted { node: id(2) }).unwrap();
    assert_eq!(
        read_journal(&mut storage),
        Ok(vec![JournalEntry::StepStarted { node: id(2) }])
    );
}

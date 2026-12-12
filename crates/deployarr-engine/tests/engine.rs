//! The engine runs programs that `plan::plan` builds, over the fake executor
//! and the fake probe.
//!
//! `docs/architecture/task-sequence-engine.md#conditions` and
//! `docs/architecture/task-sequence-engine.md#compile-the-tree-into-a-flat-program` hold the rules
//! that these tests cover.

use deployarr_core::action::{ActionKind, ReadinessDefaults};
use deployarr_core::evaluate::{ConditionError, ProbeError, ProbeKind};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Pc, Program};
use deployarr_core::sequence::{AuthoredSequence, NodeId};
use deployarr_core::store::{Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::substitution::SubstituteError;
use deployarr_core::template::Template;
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{FakeExecutor, FakeProbe, Script};
use deployarr_engine::{
    DeploymentId, ExecOutcome, Failure, FailureCause, RunState, StepFailure, StepOutcome,
    StepProgress, StepResult, Stop, run,
};
use serde_json::{Value as Json, json};
use uuid::Uuid;

const ACCESS_DENIED: i32 = 0x8007_0005_u32.cast_signed();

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
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans")
}

fn start(program: Program) -> RunState {
    RunState::new(DeploymentId(Uuid::nil()), program, Vars::new())
}

/// Runs to the end or to a failure, through every reboot.
fn run_through_reboots(
    state: &mut RunState,
    executor: &mut FakeExecutor,
    probe: &FakeProbe,
) -> Stop {
    loop {
        match run(state, executor, probe, &mut Vec::new()) {
            Stop::Reboot { .. } => {}
            stop => return stop,
        }
    }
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
    let mut state = start(program(vec![command(2), command(3), command(4)]));

    assert_eq!(
        run(&mut state, &mut executor, &probe, &mut Vec::new()),
        Stop::Reboot { rerun: false }
    );
    // The program's root is instruction 0, so step 3 is instruction 2.
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.last, succeeded(2));

    state.progress = Some(StepProgress(vec![1]));
    assert_eq!(
        run(&mut state, &mut executor, &probe, &mut Vec::new()),
        Stop::Reboot { rerun: true }
    );
    assert_eq!(state.pc, Pc(2));
    assert_eq!(state.last, succeeded(2));
    assert_eq!(state.in_flight, None);
    assert_eq!(state.progress, Some(StepProgress(vec![1])));

    assert_eq!(
        run(&mut state, &mut executor, &probe, &mut Vec::new()),
        Stop::Finished
    );
    assert_eq!(called(&executor), vec![id(2), id(3), id(3), id(4)]);
    assert_eq!(state.progress, None);
    assert_eq!(state.last, succeeded(4));
}

/// A 20-step sequence with groups, conditions, variables, failures, and
/// reboots.
fn twenty_steps() -> (Program, FakeExecutor, FakeProbe) {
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
                command(20),
                command(21),
                set_variable(22, "Drive", "%SystemDrive%"),
            ],
        ),
        command(23),
        command(24),
        command(25),
    ];
    let program = program(children);
    let mut executor = FakeExecutor::new();
    executor
        .script(
            id(3),
            Script {
                set: vec![(name("Result"), Value::from("ok"), Sensitivity::Plain)],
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
    (program, executor, probe)
}

#[test]
fn a_twenty_step_sequence_runs_to_the_end_and_two_runs_end_equal() {
    let (program, executor, probe) = twenty_steps();
    let steps = program
        .instrs()
        .iter()
        .filter(|instr| matches!(instr, deployarr_core::program::Instr::Exec { .. }))
        .count();
    assert_eq!(steps, 20);

    let mut ends = Vec::new();
    for _ in 0..2 {
        let mut executor = executor.clone();
        let mut state = start(program.clone());
        let stop = run_through_reboots(&mut state, &mut executor, &probe);
        assert_eq!(stop, Stop::Finished);
        assert_eq!(state.pc, state.program.end());
        ends.push((state, executor));
    }
    assert_eq!(ends[0], ends[1]);

    let (state, executor) = &ends[0];
    let done = state.vars.get(&name("Done")).expect("step 17 set `Done`");
    assert_eq!(done.value(), &Value::from("start-group-ok"));
    let drive = state.vars.get(&name("Drive")).expect("step 22 set `Drive`");
    assert_eq!(drive.value(), &Value::from("C:"));
    // Group 9's condition is false. Step 14 fails and skips step 15.
    let expected: Vec<NodeId> = [3, 6, 7, 7, 8, 13, 14, 16, 18, 20, 21, 23, 24, 25]
        .into_iter()
        .map(id)
        .collect();
    assert_eq!(called(executor), expected);
    assert_eq!(state.last, succeeded(25));
}

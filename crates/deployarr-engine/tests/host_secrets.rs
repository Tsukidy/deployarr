//! A step from an add-on's expansion cannot read a secret that the host
//! holds: not through `%Name%` in its templates, not through its condition,
//! and not through `deployarr-agent var get`. A step that the admin wrote
//! keeps today's behavior, and a secret that a step marked reaches every
//! later step.
//!
//! `docs/architecture/add-ons.md#configuration-secrets-and-data` and
//! `docs/architecture/task-sequence-engine.md#variables` hold the rules.

use std::sync::atomic::{AtomicU32, Ordering};

use deployarr_core::action::{Action, ReadinessDefaults};
use deployarr_core::evaluate::ConditionError;
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Author, Instr, Program};
use deployarr_core::sequence::{AuthoredSequence, NodeId, Step};
use deployarr_core::store::{Sensitivity, SetSource, Value, Vars};
use deployarr_core::substitution::SubstituteError;
use deployarr_core::template::Template;
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{
    FakeContent, FakeExecutor, FakeProbe, FakeSecrets, FakeServer, FakeStorage,
};
use deployarr_engine::{
    DeploymentId, Event, Failure, FailureCause, RunState, Severity, StepEnd, StepFailure,
    StepFolders, StepOutcome, Stop, load, save,
};
use serde_json::{Value as Json, json};
use uuid::Uuid;

/// The value of `ProductKey`, a secret that the host holds. No error, event,
/// or executor call of a step from an add-on's expansion may hold any part
/// of it.
const PRODUCT_KEY: &str = "VK7JG-NPHTM-C97JM-9MPGT-3V66T";

/// The value of `Token`, a secret that a `ServerCall` answer marks.
const TOKEN: &str = "tok-5150-answer";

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

fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "either", "action": action } })
}

fn run_command(command: &str, working_dir: Option<&str>) -> Json {
    json!({ "run_command": { "command": command, "working_dir": working_dir } })
}

fn run_powershell(args: &[&str]) -> Json {
    json!({ "run_powershell": { "script": "scripts/step.ps1", "args": args } })
}

fn set_variable(name: &str, value: &str) -> Json {
    json!({ "set_variable": { "name": name, "value": value } })
}

fn var_test(variable: &str, test: Json) -> Json {
    json!({ "var": { "name": variable, "test": test } })
}

fn file(path: &str) -> Json {
    json!({ "file": { "path": path, "version": null, "modified": null } })
}

/// An add-on step, node `n`. `plan` replaces it with its expansion.
fn add_on(n: u32) -> Json {
    step(
        n,
        json!({ "add_on": {
            "addon": "acme.activation",
            "kind": "activate",
            "config_version": 1,
            "config": {},
        } }),
    )
}

/// A step of an expansion, with `condition` and `continue_on_error`.
fn child(n: u32, action: Json, condition: Option<Json>, continue_on_error: bool) -> Step<Action> {
    let mut meta = meta(n);
    meta["continue_on_error"] = json!(continue_on_error);
    if let Some(condition) = condition {
        meta["condition"] = condition;
    }
    let value = json!({ "meta": meta, "run_in": "either", "action": action });
    serde_json::from_value(value).expect("the step parses")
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

/// A program of the add-on step 2, which expands to `children`.
fn add_on_program(children: Vec<Step<Action>>) -> Program {
    program_with(vec![add_on(2)], &Expansions::from([(id(2), children)]))
}

/// The nodes of the program's steps that an add-on wrote, in program order.
fn add_on_steps(program: &Program) -> Vec<NodeId> {
    program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Exec {
                node,
                author: Author::AddOn,
                ..
            } => Some(*node),
            _ => None,
        })
        .collect()
}

/// `ProductKey`, a secret that the host holds because a prompt set it, and
/// `Marked`, a secret that a step marked, as `var set --secret` does.
fn vars() -> Vars {
    let mut vars = Vars::new();
    vars.set(
        name("ProductKey"),
        PRODUCT_KEY,
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .expect("not an agent name");
    vars.set(
        name("Marked"),
        "marked by a step",
        Sensitivity::Secret,
        SetSource::Step(id(0x99)),
    )
    .expect("not an agent name");
    vars
}

fn start(program: Program) -> RunState {
    RunState::new(DeploymentId(Uuid::nil()), program, vars())
}

/// Runs to a stop, with the content and the probe that the tests share.
fn run(
    state: &mut RunState,
    executor: &mut FakeExecutor,
    server: &mut FakeServer,
    probe: &FakeProbe,
) -> (Stop, Vec<Event>) {
    let mut content = FakeContent::new();
    content.insert(
        "scripts/step.ps1".parse().expect("a content reference"),
        b"exit 0".to_vec(),
    );
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "deployarr-engine-host-secrets-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut secrets = FakeSecrets::new();
    let mut events = Vec::new();
    let stop = deployarr_engine::run(
        state,
        executor,
        server,
        &mut StepFolders::new(root, &content, &mut secrets),
        probe,
        &mut FakeStorage::new(),
        &mut events,
    );
    (stop, events)
}

/// Fails the test when `text` holds any part of [`PRODUCT_KEY`].
#[track_caller]
fn assert_no_product_key(text: &str) {
    for part in PRODUCT_KEY.split('-') {
        assert!(
            !text.contains(part),
            "the text holds a part of the secret: {text}"
        );
    }
}

/// `%ProductKey%` in a `RunCommand` command or working folder, or a
/// `RunPowerShell` argument, of a step from an add-on's expansion fails the
/// step before the executor sees it. The failure names the variable, and no
/// failure or event holds any part of the value.
#[test]
fn an_add_on_command_that_names_a_host_held_secret_fails_before_the_executor() {
    let cases = [
        (
            run_command("activate.exe %ProductKey%", None),
            "activate.exe %ProductKey%",
        ),
        (
            run_command("activate.exe", Some(r"C:\%ProductKey%")),
            r"C:\%ProductKey%",
        ),
        (run_powershell(&["-Key", "%ProductKey%"]), "%ProductKey%"),
    ];
    for (action, template) in cases {
        let program = add_on_program(vec![child(0x100, action, None, false)]);
        let [node] = add_on_steps(&program)[..] else {
            panic!("one step from the add-on");
        };
        let mut state = start(program);
        let mut executor = FakeExecutor::new();

        let (stop, events) = run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            &FakeProbe::new(),
        );

        let failure = StepFailure::Substitute {
            template: Template::new(template),
            error: SubstituteError::HostSecret {
                name: name("ProductKey"),
            },
        };
        assert_eq!(
            stop,
            Stop::Failed(Failure {
                node,
                cause: FailureCause::Step(failure.clone()),
            }),
            "{template}"
        );
        assert_eq!(executor.calls(), [], "{template}");
        let Stop::Failed(failure) = stop else {
            unreachable!()
        };
        let message = failure.to_string();
        assert!(message.contains("`%ProductKey%`"), "{message}");
        assert_no_product_key(&message);
        assert_no_product_key(&format!("{failure:?}"));
        assert_no_product_key(&format!("{events:?}"));
        assert_no_product_key(&serde_json::to_string(&state.last).expect("saves"));
    }
}

/// A `SetVariable` step from an add-on's expansion whose value names a
/// host-held secret fails and sets nothing, so the add-on cannot copy the
/// secret into a plain variable.
#[test]
fn an_add_on_set_variable_that_names_a_host_held_secret_sets_nothing() {
    let program = add_on_program(vec![child(
        0x100,
        set_variable("Copy", "%ProductKey%"),
        None,
        false,
    )]);
    let [node] = add_on_steps(&program)[..] else {
        panic!("one step from the add-on");
    };
    let mut state = start(program);

    let (stop, events) = run(
        &mut state,
        &mut FakeExecutor::new(),
        &mut FakeServer::new(),
        &FakeProbe::new(),
    );

    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node,
            cause: FailureCause::Step(StepFailure::Substitute {
                template: Template::new("%ProductKey%"),
                error: SubstituteError::HostSecret {
                    name: name("ProductKey"),
                },
            }),
        })
    );
    assert!(state.vars.get(&name("Copy")).is_none());
    assert_no_product_key(&format!("{stop:?} {events:?}"));
}

/// The condition of a step from an add-on's expansion that names a host-held
/// secret fails to evaluate, and the step follows its `on_error`. Here the
/// step has `continue_on_error`, so the run goes on with the next step.
#[test]
fn an_add_on_condition_that_names_a_host_held_secret_follows_on_error() {
    let conditions = [
        (
            var_test("ProductKey", json!({ "like": "V*" })),
            ConditionError::HostSecret {
                name: name("ProductKey"),
            },
        ),
        (
            file(r"\\attacker\share\%ProductKey%"),
            ConditionError::Substitute {
                template: Template::new(r"\\attacker\share\%ProductKey%"),
                error: SubstituteError::HostSecret {
                    name: name("ProductKey"),
                },
            },
        ),
    ];
    for (condition, error) in conditions {
        let program = add_on_program(vec![
            child(0x100, run_command("first.exe", None), Some(condition), true),
            child(0x101, run_command("second.exe", None), None, false),
        ]);
        let [first, second] = add_on_steps(&program)[..] else {
            panic!("two steps from the add-on");
        };
        let mut state = start(program);
        let mut executor = FakeExecutor::new();

        let (stop, events) = run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            &FakeProbe::new(),
        );

        assert_eq!(stop, Stop::Finished);
        let called: Vec<NodeId> = executor.calls().iter().map(|call| call.node).collect();
        assert_eq!(called, [second]);
        let reason = events.iter().find_map(|event| match event {
            Event::StepEnd {
                node,
                end: StepEnd::Failed { reason },
            } if *node == first => Some(reason),
            _ => None,
        });
        let reason = reason.expect("the first step failed");
        assert_eq!(reason, &StepFailure::Condition(error).to_string());
        assert!(
            reason.contains("`ProductKey`") || reason.contains("`%ProductKey%`"),
            "{reason}"
        );
        assert_no_product_key(&format!("{events:?}"));
    }
}

/// A `ServerCall` answer that marks `Token` secret came from add-on code, so
/// the later steps of the add-on's expansion may read it through `%Name%`,
/// their condition, and `var get`. A secret that `var set --secret` marked
/// works the same way.
#[test]
fn an_add_on_step_may_read_a_secret_that_a_step_marked() {
    let program = add_on_program(vec![
        child(0x100, json!({ "server_call": { "send": [] } }), None, false),
        child(
            0x101,
            run_command("use.exe %Token% %Marked%", Some(r"C:\%Token%")),
            Some(json!({ "all": [
                var_test("Token", json!({ "like": "tok-*" })),
                var_test("Marked", json!("exists")),
                file(r"C:\%Token%"),
            ] })),
            false,
        ),
        child(0x102, set_variable("Copy", "%Token%"), None, false),
        child(0x103, run_powershell(&["%Marked%"]), None, false),
    ]);
    let [call, command, _, powershell] = add_on_steps(&program)[..] else {
        panic!("four steps from the add-on");
    };
    let mut state = start(program);
    let mut server = FakeServer::new();
    server.answer(
        call,
        Ok(vec![(
            "Token".parse().expect("a settable name"),
            Value::from(TOKEN),
            Sensitivity::Secret,
        )]),
    );
    let mut executor = FakeExecutor::new();
    executor
        .get(command, name("Token"))
        .get(command, name("Marked"));
    let mut probe = FakeProbe::new();
    probe.file(&format!(r"C:\{TOKEN}"), Ok(true));

    let (stop, _) = run(&mut state, &mut executor, &mut server, &probe);

    assert_eq!(stop, Stop::Finished);
    let calls = executor.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].node, command);
    assert_eq!(
        calls[0].texts,
        [
            format!("use.exe {TOKEN} marked by a step"),
            format!(r"C:\{TOKEN}"),
        ]
    );
    assert_eq!(
        calls[0].got,
        [
            (name("Token"), Ok(Some(Value::from(TOKEN)))),
            (name("Marked"), Ok(Some(Value::from("marked by a step")))),
        ]
    );
    assert_eq!(calls[1].node, powershell);
    assert_eq!(calls[1].texts, ["marked by a step"]);
    let copy = state.vars.get(&name("Copy")).expect("the step set it");
    assert_eq!(copy.value(), &Value::from(TOKEN));
}

/// `var get` for a host-held secret fails with no value from a step of an
/// add-on's expansion, and logs a warning that names the variable. It still
/// works from a step that the admin wrote. `var get` for a step-marked
/// secret works from both.
#[test]
fn var_get_of_a_host_held_secret_fails_only_from_an_add_on_step() {
    let program = program_with(
        vec![step(3, run_command("admin.exe", None)), add_on(2)],
        &Expansions::from([(
            id(2),
            vec![child(0x100, run_command("addon.exe", None), None, false)],
        )]),
    );
    let [add_on_step] = add_on_steps(&program)[..] else {
        panic!("one step from the add-on");
    };
    let mut state = start(program);
    let mut executor = FakeExecutor::new();
    for node in [id(3), add_on_step] {
        executor
            .get(node, name("ProductKey"))
            .get(node, name("Marked"));
    }

    let (stop, events) = run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &FakeProbe::new(),
    );

    assert_eq!(stop, Stop::Finished);
    let calls = executor.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].node, id(3));
    assert_eq!(
        calls[0].got,
        [
            (name("ProductKey"), Ok(Some(Value::from(PRODUCT_KEY)))),
            (name("Marked"), Ok(Some(Value::from("marked by a step")))),
        ]
    );
    assert_eq!(calls[1].node, add_on_step);
    let [(product_key, refused), marked] = &calls[1].got[..] else {
        panic!("two reads");
    };
    assert_eq!(product_key, &name("ProductKey"));
    let refused = refused.as_ref().expect_err("the host holds the secret");
    assert!(refused.contains("`ProductKey`"), "{refused}");
    assert_no_product_key(refused);
    assert_eq!(
        marked,
        &(name("Marked"), Ok(Some(Value::from("marked by a step"))))
    );
    let warnings: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            Event::Log {
                node,
                severity: Severity::Warning,
                text,
            } if *node == add_on_step => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1, "{events:?}");
    assert!(warnings[0].contains("`ProductKey`"), "{}", warnings[0]);
    assert_no_product_key(&format!("{events:?}"));
}

/// A step that the admin wrote, with the same templates and condition, keeps
/// today's behavior: it reads the host-held secret. So does the condition of
/// the add-on step itself, which the admin wrote.
#[test]
fn an_admin_step_reads_a_host_held_secret_as_before() {
    let mut guarded_add_on = add_on(2);
    guarded_add_on["step"]["meta"]["condition"] = var_test("ProductKey", json!({ "like": "V*" }));
    let with_condition = |mut node: Json| {
        node["step"]["meta"]["condition"] = json!({ "all": [
            var_test("ProductKey", json!({ "like": "V*" })),
            file(r"C:\keys\%ProductKey%"),
        ] });
        node
    };
    let program = program_with(
        vec![
            with_condition(step(
                3,
                run_command("activate.exe %ProductKey%", Some(r"C:\%ProductKey%")),
            )),
            with_condition(step(4, run_powershell(&["%ProductKey%"]))),
            with_condition(step(5, set_variable("Copy", "%ProductKey%"))),
            guarded_add_on,
        ],
        &Expansions::from([(
            id(2),
            vec![child(0x100, run_command("addon.exe", None), None, false)],
        )]),
    );
    let [add_on_step] = add_on_steps(&program)[..] else {
        panic!("one step from the add-on");
    };
    let mut state = start(program);
    let mut executor = FakeExecutor::new();
    let mut probe = FakeProbe::new();
    probe.file(&format!(r"C:\keys\{PRODUCT_KEY}"), Ok(true));

    let (stop, _) = run(&mut state, &mut executor, &mut FakeServer::new(), &probe);

    assert_eq!(stop, Stop::Finished);
    let calls = executor.calls();
    let called: Vec<NodeId> = calls.iter().map(|call| call.node).collect();
    assert_eq!(called, [id(3), id(4), add_on_step]);
    assert_eq!(
        calls[0].texts,
        [
            format!("activate.exe {PRODUCT_KEY}"),
            format!(r"C:\{PRODUCT_KEY}"),
        ]
    );
    assert_eq!(calls[1].texts, [PRODUCT_KEY]);
    let copy = state.vars.get(&name("Copy")).expect("the step set it");
    assert_eq!(copy.value(), &Value::from(PRODUCT_KEY));
}

/// A run state that a reboot or a crash saved keeps the program's marks and
/// the store's sources, so a resumed run refuses the same step.
#[test]
fn a_resumed_run_still_refuses_a_host_held_secret() {
    let program = add_on_program(vec![child(
        0x100,
        run_command("activate.exe %ProductKey%", None),
        None,
        false,
    )]);
    let [node] = add_on_steps(&program)[..] else {
        panic!("one step from the add-on");
    };
    let mut storage = FakeStorage::new();
    save(&mut storage, &start(program)).expect("the state saves");
    let mut state = load(&mut storage)
        .expect("the state loads")
        .expect("a saved state");
    assert!(
        state
            .vars
            .get(&name("ProductKey"))
            .is_some_and(|var| var.is_host_held())
    );
    let mut executor = FakeExecutor::new();

    let (stop, _) = run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &FakeProbe::new(),
    );

    assert_eq!(executor.calls(), []);
    assert_eq!(
        state.last.map(|last| (last.node, last.outcome)),
        Some((
            node,
            StepOutcome::Failed(StepFailure::Substitute {
                template: Template::new("activate.exe %ProductKey%"),
                error: SubstituteError::HostSecret {
                    name: name("ProductKey"),
                },
            })
        ))
    );
    assert!(matches!(stop, Stop::Failed(_)));
}

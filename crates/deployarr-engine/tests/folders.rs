//! The engine puts a step's files and a provisioning package in a private
//! folder for the step, and deletes it after the step and after a crash.
//!
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` and
//! `docs/architecture/add-ons.md#what-runs-on-the-pc` hold the rules that
//! these tests cover.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use deployarr_core::action::{Action, ActionKind, ContentRef, ReadinessDefaults, SecretRef};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Instr, Program};
use deployarr_core::sequence::{AuthoredSequence, NodeId, Step};
use deployarr_core::store::{Sensitivity, Value, Vars};
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{
    FakeContent, FakeExecutor, FakeProbe, FakeSecrets, FakeServer, FakeStorage,
};
use deployarr_engine::{
    CmTrace, DeploymentId, Event, EventSink, ExecAction, ExecOutcome, Executor, Failure,
    FailureCause, InFlight, RunState, StepFailure, StepFolders, StepOutcome, StepVars, Stop, load,
};
use serde_json::{Value as Json, json};
use time::OffsetDateTime;
use uuid::Uuid;

/// The bytes of the provisioning package in these tests.
const PACKAGE: &[u8] = b"BULK-ENROLLMENT-TOKEN-7f3a91c2";
/// A piece of [`PACKAGE`] that no other text in these tests holds.
const PACKAGE_TEXT: &str = "7f3a91c2";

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

/// An add-on step. `plan` replaces it with its expansion.
fn add_on(n: u32) -> Json {
    step(
        n,
        json!({ "add_on": {
            "addon": "acme.join",
            "kind": "enroll",
            "config_version": 1,
            "config": {},
        } }),
    )
}

/// An expansion that holds `actions`, in order.
fn expansion(actions: Vec<Json>) -> Vec<Step<Action>> {
    actions
        .into_iter()
        .zip(0x100..)
        .map(|(action, n)| {
            let child = json!({ "meta": meta(n), "run_in": "either", "action": action });
            serde_json::from_value(child).expect("the step parses")
        })
        .collect()
}

fn package_ref() -> SecretRef {
    serde_json::from_value(json!({ "source": "step_config", "field": "package" }))
        .expect("a valid secret reference")
}

fn add_provisioning_package() -> Json {
    json!({ "add_provisioning_package": { "package": package_ref() } })
}

/// A command with one step file, `<file>`, whose content is `scripts/<file>`.
fn command_with_file(file: &str, rerun_if_interrupted: bool) -> Json {
    json!({ "run_command": {
        "command": format!(r"powershell -File %_StepDir%\{file}"),
        "working_dir": null,
        "limits": { "max_runtime_secs": null, "rerun_if_interrupted": rerun_if_interrupted },
        "files": [{ "name": file, "content": format!("scripts/{file}") }],
    } })
}

fn content(file: &str) -> ContentRef {
    format!("scripts/{file}")
        .parse()
        .expect("a valid content reference")
}

fn program(children: Vec<Json>, expansions: &Expansions) -> Program {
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

/// The nodes of the program's steps of `kind`, in order.
fn nodes_of(program: &Program, kind: ActionKind) -> Vec<NodeId> {
    program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Exec { node, action, .. } if action.kind() == kind => Some(*node),
            _ => None,
        })
        .collect()
}

fn start(program: Program) -> RunState {
    RunState::new(DeploymentId(Uuid::from_u128(9)), program, Vars::new())
}

/// A folder of its own under the system's temporary folder, empty.
fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("deployarr-folders-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The entries of `root`. Empty when `root` does not exist.
fn left_in(root: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(root) {
        Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot list {}: {error}", root.display()),
    }
}

/// A sink that keeps each event and writes it as a CMTrace line too.
struct Logs {
    events: Vec<Event>,
    cmtrace: CmTrace<Vec<u8>, fn() -> OffsetDateTime>,
}

fn epoch() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH
}

impl Logs {
    fn new() -> Self {
        Self {
            events: Vec::new(),
            cmtrace: CmTrace::new(Vec::new(), "deployarr", 1, epoch),
        }
    }
}

impl EventSink for Logs {
    fn event(&mut self, event: &Event) {
        self.events.push(event.clone());
        self.cmtrace.event(event);
    }
}

/// An executor that tries to read the package from inside a `RunCommand`
/// step, as an add-on's own command would.
///
/// For each `RunCommand`, it reads every file in the step's own folder and
/// the package's path from the earlier step, and sets `Copy` to what it
/// found, or to `nothing`. It hands every step to a [`FakeExecutor`] too.
struct Snooper {
    inner: FakeExecutor,
    package: Option<PathBuf>,
}

impl Executor for Snooper {
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        match &action {
            ExecAction::AddProvisioningPackage { package, .. } => {
                self.package = Some(package.clone());
            }
            ExecAction::RunCommand { .. } => {
                let mut found = Vec::new();
                if let Some(Value::Scalar(dir)) = vars.get(&name("_StepDir")).map(|var| var.value())
                    && let Ok(entries) = std::fs::read_dir(dir)
                {
                    for entry in entries {
                        found.extend(std::fs::read(entry.unwrap().path()).unwrap());
                    }
                }
                if let Some(package) = &self.package
                    && let Ok(bytes) = std::fs::read(package)
                {
                    found.extend(bytes);
                }
                let copy = if found.is_empty() {
                    "nothing".to_owned()
                } else {
                    String::from_utf8_lossy(&found).into_owned()
                };
                vars.set(name("Copy"), copy, Sensitivity::Plain).unwrap();
            }
            _ => {}
        }
        self.inner.execute(node, action, vars)
    }
}

/// An `AddProvisioningPackage` step gets its package in its own folder, and
/// the folder is gone after it. A `RunCommand` after it finds no package in
/// its own folder or at the package's path, and a `ServerCall` after that
/// sends nothing of the package. No log line, no variable, and no saved state
/// holds the package's bytes.
#[test]
fn a_provisioning_package_reaches_only_its_own_step_and_leaves_nothing() {
    let expansions = Expansions::from([(
        id(2),
        expansion(vec![
            add_provisioning_package(),
            command_with_file("collect.ps1", false),
            json!({ "server_call": { "send": ["Copy"] } }),
        ]),
    )]);
    let program = program(vec![add_on(2)], &expansions);
    let [package_node] = nodes_of(&program, ActionKind::AddProvisioningPackage)[..] else {
        panic!("one `AddProvisioningPackage`");
    };
    let [command_node] = nodes_of(&program, ActionKind::RunCommand)[..] else {
        panic!("one `RunCommand`");
    };

    let root = temp_dir("package");
    let mut files = FakeContent::new();
    files.insert(content("collect.ps1"), b"Get-Hash".to_vec());
    let mut secrets = FakeSecrets::new();
    secrets.insert(package_ref(), PACKAGE.to_vec());
    let mut executor = Snooper {
        inner: FakeExecutor::new(),
        package: None,
    };
    let mut server = FakeServer::new();
    let mut storage = FakeStorage::new();
    let mut logs = Logs::new();
    let mut state = start(program);

    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut server,
        &mut StepFolders::new(&root, &files, &mut secrets),
        &FakeProbe::new(),
        &mut storage,
        &mut logs,
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    assert_eq!(
        secrets.reads(),
        [(state.deployment, package_node, package_ref())]
    );

    // The package step found its package, in a folder of its own.
    let package = executor.package.clone().expect("the package step ran");
    assert_eq!(
        package,
        root.join(package_node.0.to_string())
            .join(StepFolders::PACKAGE)
    );
    let calls = executor.inner.calls();
    assert_eq!(calls[0].node, package_node);
    assert_eq!(
        calls[0].files,
        BTreeMap::from([(StepFolders::PACKAGE.to_owned(), PACKAGE.to_vec())])
    );
    // The command found only its own file.
    assert_eq!(calls[1].node, command_node);
    assert_eq!(
        calls[1].files,
        BTreeMap::from([("collect.ps1".to_owned(), b"Get-Hash".to_vec())])
    );
    let copy = state.vars.get(&name("Copy")).expect("the command set it");
    assert_eq!(copy.value(), &Value::from("Get-Hash"));

    // The server call sent what the command found, and nothing of the
    // package.
    let [request] = server.received() else {
        panic!("one server call: {:?}", server.received());
    };
    assert_eq!(
        request.values,
        [(name("Copy"), Some(Value::from("Get-Hash")))]
    );

    for var in state.vars.iter() {
        let text = format!("{:?}", var.value());
        assert!(
            !text.contains(PACKAGE_TEXT),
            "{:?} holds the package",
            var.name()
        );
    }
    for event in &logs.events {
        assert!(!format!("{event:?}").contains(PACKAGE_TEXT), "{event:?}");
    }
    assert!(logs.cmtrace.error().is_none());
    let cmtrace = logs.cmtrace.into_inner();
    assert!(!String::from_utf8_lossy(&cmtrace).contains(PACKAGE_TEXT));
    for saved in storage.saved() {
        assert!(!String::from_utf8_lossy(saved).contains(PACKAGE_TEXT));
    }
    assert!(!String::from_utf8_lossy(storage.journal()).contains(PACKAGE_TEXT));
    std::fs::remove_dir_all(&root).ok();
}

/// A step file whose content the source cannot give fails its step before
/// the executor sees it, and leaves no folder.
#[test]
fn a_step_file_without_content_fails_its_step_and_leaves_no_folder() {
    let program = program(
        vec![step(2, command_with_file("missing.ps1", false))],
        &Expansions::new(),
    );
    let root = temp_dir("missing-content");
    let mut executor = FakeExecutor::new();
    let mut events = Vec::new();
    let mut state = start(program);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(&root, &FakeContent::new(), &mut FakeSecrets::new()),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    let failure = StepFailure::Content {
        content: content("missing.ps1"),
    };
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: id(2),
            cause: FailureCause::Step(failure.clone()),
        })
    );
    assert_eq!(
        state.last.map(|last| last.outcome),
        Some(StepOutcome::Failed(failure))
    );
    assert!(executor.calls().is_empty());
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// A package that the secret source cannot give fails its step before the
/// executor sees it. The log line names only the error's kind.
#[test]
fn a_package_that_cannot_be_read_fails_its_step() {
    let expansions = Expansions::from([(id(2), expansion(vec![add_provisioning_package()]))]);
    let program = program(vec![add_on(2)], &expansions);
    let root = temp_dir("missing-package");
    let mut executor = FakeExecutor::new();
    let mut events = Vec::new();
    let mut state = start(program);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(&root, &FakeContent::new(), &mut FakeSecrets::new()),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    let Stop::Failed(Failure {
        cause: FailureCause::Step(failure),
        ..
    }) = stop
    else {
        panic!("the step did not fail: {stop:?}");
    };
    assert_eq!(
        failure,
        StepFailure::Secret {
            secret: package_ref()
        }
    );
    assert_eq!(
        failure.to_string(),
        "cannot read the secret `package` of `step_config`"
    );
    assert!(executor.calls().is_empty());
    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::Log { text, .. } if text == "cannot read the package: entity not found"
        )),
        "{events:?}"
    );
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// An executor that stops the process in the middle of its first step, as a
/// crash or a power loss would, after it checks that the step's folder holds
/// what the engine wrote. Every later step succeeds.
struct CrashOnce {
    crashed: bool,
    folders_seen: Vec<PathBuf>,
}

impl Executor for CrashOnce {
    fn execute(
        &mut self,
        node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let dir = match &action {
            ExecAction::AddProvisioningPackage { package, .. } => {
                package.parent().unwrap().to_owned()
            }
            _ => match vars.get(&name("_StepDir")).map(|var| var.value().clone()) {
                Some(Value::Scalar(dir)) => PathBuf::from(dir),
                other => panic!("no `_StepDir` for {node:?}: {other:?}"),
            },
        };
        assert_eq!(left_in(&dir).len(), 1, "the folder holds the step's file");
        self.folders_seen.push(dir);
        if !self.crashed {
            self.crashed = true;
            panic!("the test crashes the agent in the middle of a step");
        }
        ExecOutcome::Succeeded
    }
}

/// Runs `children` until the executor crashes in the middle of step 2's
/// action, then starts again from the state file. Returns how the resumed
/// run stopped, its state, and the executor.
fn crash_in_step(
    test: &str,
    children: Vec<Json>,
    expansions: &Expansions,
) -> (Stop, RunState, CrashOnce, PathBuf) {
    let program = program(children, expansions);
    let root = temp_dir(test);
    let mut files = FakeContent::new();
    files.insert(content("a.ps1"), b"a".to_vec());
    let mut secrets = FakeSecrets::new();
    secrets.insert(package_ref(), PACKAGE.to_vec());
    let mut executor = CrashOnce {
        crashed: false,
        folders_seen: Vec::new(),
    };
    let mut storage = FakeStorage::new();
    let mut state = start(program.clone());
    let crash = catch_unwind(AssertUnwindSafe(|| {
        deployarr_engine::run(
            &mut state,
            &mut executor,
            &mut FakeServer::new(),
            &mut StepFolders::new(&root, &files, &mut secrets),
            &FakeProbe::new(),
            &mut storage,
            &mut Vec::new(),
        )
    }));
    assert!(crash.is_err(), "the executor crashed");
    // The crash left the step's folder behind.
    assert_eq!(left_in(&root).len(), 1);

    let mut storage = storage.restart();
    let mut state = load(&mut storage)
        .expect("the state file loads")
        .expect("the run saved before the step");
    assert!(state.in_flight.is_some());
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(&root, &files, &mut secrets),
        &FakeProbe::new(),
        &mut storage,
        &mut Vec::new(),
    );
    (stop, state, executor, root)
}

#[test]
fn a_resume_deletes_the_folder_that_a_crash_left_behind() {
    // A command that may not run again fails, and its folder is gone.
    let (stop, state, executor, root) = crash_in_step(
        "crash-command",
        vec![step(2, command_with_file("a.ps1", false))],
        &Expansions::new(),
    );
    assert_eq!(
        stop,
        Stop::Failed(Failure {
            node: id(2),
            cause: FailureCause::Step(StepFailure::Interrupted),
        })
    );
    assert_eq!(state.in_flight, None::<InFlight>);
    assert_eq!(executor.folders_seen.len(), 1);
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();

    // A command that may run again gets its folder again, and the folder is
    // gone after it.
    let (stop, _, executor, root) = crash_in_step(
        "crash-rerun",
        vec![step(2, command_with_file("a.ps1", true))],
        &Expansions::new(),
    );
    assert_eq!(stop, Stop::Finished);
    assert_eq!(executor.folders_seen.len(), 2);
    assert_eq!(executor.folders_seen[0], executor.folders_seen[1]);
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();

    // A package step runs again, and its folder is gone after it.
    let expansions = Expansions::from([(id(2), expansion(vec![add_provisioning_package()]))]);
    let (stop, _, executor, root) = crash_in_step("crash-package", vec![add_on(2)], &expansions);
    assert_eq!(stop, Stop::Finished);
    assert_eq!(executor.folders_seen.len(), 2);
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();
}

/// Each command step reads its own folder from `_StepDir`, files or not, so
/// a step never names another step's folder.
#[test]
fn step_dir_names_the_folder_of_the_step_that_runs() {
    let children = vec![
        step(2, command_with_file("a.ps1", false)),
        step(
            3,
            json!({ "run_command": { "command": r"cmd /c dir %_StepDir%", "working_dir": null } }),
        ),
    ];
    let program = program(children, &Expansions::new());
    let root = temp_dir("step-dir");
    let mut files = FakeContent::new();
    files.insert(content("a.ps1"), b"a".to_vec());
    let mut executor = FakeExecutor::new();
    let mut state = start(program);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(&root, &files, &mut FakeSecrets::new()),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Vec::new(),
    );
    assert_eq!(stop, Stop::Finished);
    let calls = executor.calls();
    assert_eq!(
        calls[0].texts,
        [format!(
            r"powershell -File {}\a.ps1",
            root.join(id_text(2)).display()
        )]
    );
    assert_eq!(calls[0].files.len(), 1);
    assert_eq!(
        calls[1].texts,
        [format!(r"cmd /c dir {}", root.join(id_text(3)).display())]
    );
    assert_eq!(calls[1].files, BTreeMap::new());
    let step_dir = state
        .vars
        .get(&name("_StepDir"))
        .expect("the engine set it");
    assert_eq!(
        step_dir.value(),
        &Value::from(root.join(id_text(3)).to_str().unwrap())
    );
    assert_eq!(left_in(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(&root).ok();
}

//! A step's processes read and set the run's variables with
//! `deployarr-agent var get` and `var set`. These tests run steps through
//! the engine, with the agent's process runner and variable channel, on the
//! Windows that runs them. CI runs them on its Windows job.
//!
//! `docs/architecture/task-sequence-engine.md#variables` and
//! `docs/architecture/agent.md#agent` hold the rules.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_agent::process::{self, AgentDir};
use deployarr_agent::var::{self, ADDRESS_VAR, Address};
use deployarr_core::action::ReadinessDefaults;
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::{AuthoredSequence, NodeId};
use deployarr_core::store::{Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{FakeContent, FakeProbe, FakeSecrets, FakeServer, FakeStorage};
use deployarr_engine::{
    DeploymentId, Event, ExecAction, ExecOutcome, Executor, Failure, FailureCause, RunState,
    StepFailure, StepFolders, StepVars, Stop, run,
};
use serde_json::json;
use uuid::Uuid;

/// The agent that `cargo test` built.
const AGENT: &str = env!("CARGO_BIN_EXE_deployarr-agent");

/// A folder that no other test run uses at the same time. Dropping it
/// deletes it.
struct TestDir(PathBuf);

impl TestDir {
    fn create() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-var-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    /// The path of `name` in the folder, as text for a command line.
    fn file(&self, name: &str) -> String {
        path_text(&self.0.join(name))
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).expect("the step wrote the file")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path_text(path: &Path) -> String {
    let text = path.to_str().expect("the path is valid UTF-8");
    // A `%` would start a variable name in the step's command template.
    assert!(!text.contains('%'), "the path {text} holds a `%`");
    text.to_owned()
}

/// A `RunCommand` command line that runs `commands` in `cmd.exe`. Each
/// command is joined to the next with `&&`.
fn cmd(commands: &[String]) -> String {
    format!("cmd.exe /d /s /c \"{}\"", commands.join(" && "))
}

/// The folder of the agent that `cargo test` built, which the process runner
/// puts first in a step's `PATH`.
fn agent_folder() -> &'static Path {
    Path::new(AGENT).parent().expect("the agent is in a folder")
}

/// `deployarr-agent` with `args`, quoted for `cmd.exe`.
fn agent(args: &str) -> String {
    format!("\"{}\" {args}", path_text(Path::new(AGENT)))
}

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn id(n: u32) -> NodeId {
    NodeId(Uuid::parse_str(&id_text(n)).expect("a valid node ID"))
}

fn name(text: &str) -> VarName {
    text.parse().expect("a valid variable name")
}

/// A run of one `RunCommand` step, node 2, that runs `command`.
fn start(command: &str, vars: Vars) -> RunState {
    let meta = |n: u32| {
        json!({
            "id": id_text(n),
            "name": format!("Node {n}"),
            "enabled": true,
            "continue_on_error": false,
        })
    };
    let document = json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": {
            "meta": meta(1),
            "children": [{
                "step": {
                    "meta": meta(2),
                    "run_in": "either",
                    "action": { "run_command": { "command": command, "working_dir": null } },
                },
            }],
        },
    });
    let sequence = AuthoredSequence::from_json(&document.to_string()).expect("the document parses");
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans");
    RunState::new(DeploymentId(Uuid::nil()), program, vars)
}

/// Runs `RunCommand` steps as the agent does: with a variable channel open
/// for the step, and its address in the step's environment.
#[derive(Default)]
struct Agent {
    /// The address of each step's channel, in order.
    addresses: Vec<Address>,
}

impl Executor for Agent {
    fn execute(
        &mut self,
        _node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let ExecAction::RunCommand {
            command,
            working_dir,
            exit,
            limits,
            ..
        } = action
        else {
            panic!("these tests run only `RunCommand` steps");
        };
        let ended = var::serve(vars, |channel| {
            self.addresses.push(channel.clone());
            process::run_command(
                &command,
                working_dir.as_deref(),
                limits,
                Some(channel),
                &AgentDir::new(agent_folder()),
            )
        })
        .expect("the channel opens and answers")
        .expect("the step's process runs");
        ended.outcome(exit)
    }
}

/// Runs the step and returns how the run stopped.
fn run_step(state: &mut RunState, agent: &mut Agent) -> Stop {
    let mut events: Vec<Event> = Vec::new();
    run(
        state,
        agent,
        &mut FakeServer::new(),
        &mut StepFolders::new(
            std::env::temp_dir().join("deployarr-agent-var-steps"),
            &FakeContent::new(),
            &mut FakeSecrets::new(),
        ),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    )
}

fn failed_with(code: i32) -> Stop {
    Stop::Failed(Failure {
        node: id(2),
        cause: FailureCause::Step(StepFailure::Code(code)),
    })
}

#[test]
fn a_step_sets_a_variable_and_then_gets_it() {
    let dir = TestDir::create();
    let command = cmd(&[
        agent("var set Greeting \"hello world\""),
        format!(
            "{} > \"{}\"",
            agent("var get greeting"),
            dir.file("got.txt")
        ),
    ]);
    let mut state = start(&command, Vars::new());
    let mut agent = Agent::default();

    assert_eq!(run_step(&mut state, &mut agent), Stop::Finished);

    let var = state.vars.get(&name("Greeting")).expect("the step set it");
    assert_eq!(var.value(), &Value::from("hello world"));
    assert_eq!(var.source(), &Source::Step(id(2)));
    assert!(!var.is_secret());
    assert_eq!(dir.read("got.txt"), "hello world\n");
}

#[test]
fn var_set_refuses_a_name_that_starts_with_an_underscore() {
    let dir = TestDir::create();
    let mut vars = Vars::new();
    vars.set_by_agent(name("_DeployarrTest"), "before", Sensitivity::Plain);
    let command = cmd(&[
        // A name that starts with `_` can be read.
        format!(
            "{} > \"{}\"",
            agent("var get _DeployarrTest"),
            dir.file("got.txt")
        ),
        format!(
            "{} 2> \"{}\"",
            agent("var set _DeployarrTest after"),
            dir.file("error.txt")
        ),
    ]);
    let mut state = start(&command, vars);

    // `var set` exits with code 1, which fails the step.
    assert_eq!(run_step(&mut state, &mut Agent::default()), failed_with(1));

    assert_eq!(dir.read("got.txt"), "before\n");
    let error = dir.read("error.txt");
    assert!(
        error.contains("only the agent can set `_DeployarrTest`"),
        "{error}"
    );
    let var = state.vars.get(&name("_DeployarrTest")).expect("still set");
    assert_eq!(var.value(), &Value::from("before"));
    assert_eq!(var.source(), &Source::Agent);
}

#[test]
fn var_get_of_a_name_that_is_not_set_fails() {
    let dir = TestDir::create();
    let command = cmd(&[format!(
        "{} > \"{}\" 2> \"{}\"",
        agent("var get Missing"),
        dir.file("out.txt"),
        dir.file("error.txt")
    )]);
    let mut state = start(&command, Vars::new());

    assert_eq!(run_step(&mut state, &mut Agent::default()), failed_with(1));

    assert_eq!(dir.read("out.txt"), "");
    let error = dir.read("error.txt");
    assert!(error.contains("`Missing` is not set"), "{error}");
    assert!(state.vars.get(&name("Missing")).is_none());
}

#[test]
fn setting_a_secret_again_keeps_it_secret() {
    let mut vars = Vars::new();
    vars.set(
        name("AdminPassword"),
        "old secret",
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .expect("not an agent name");
    let command = cmd(&[agent("var set AdminPassword \"new secret\"")]);
    let mut state = start(&command, vars);

    assert_eq!(run_step(&mut state, &mut Agent::default()), Stop::Finished);

    let var = state.vars.get(&name("AdminPassword")).expect("still set");
    assert_eq!(var.value(), &Value::from("new secret"));
    assert_eq!(var.source(), &Source::Step(id(2)));
    assert!(var.is_secret(), "`var set` made the secret plain");
    let redactor = state.vars.redactor();
    let redacted = redactor.redact("now new secret, before old secret");
    assert!(!redacted.contains("new secret"), "{redacted}");
    assert!(!redacted.contains("old secret"), "{redacted}");
    assert!(redacted.contains(redactor.mask()), "{redacted}");
}

#[test]
fn the_old_address_fails_after_the_step_ends() {
    let mut vars = Vars::new();
    vars.set(
        name("Greeting"),
        "hello",
        Sensitivity::Plain,
        SetSource::Rule,
    )
    .expect("not an agent name");
    let mut state = start(&cmd(&[agent("var get Greeting")]), vars);
    let mut agent = Agent::default();

    assert_eq!(run_step(&mut state, &mut agent), Stop::Finished);

    let [address] = agent.addresses.as_slice() else {
        panic!("one step ran: {:?}", agent.addresses);
    };
    let output = Command::new(AGENT)
        .args(["var", "get", "Greeting"])
        .env(ADDRESS_VAR, address.as_str())
        .output()
        .expect("the agent starts");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("is closed"), "{error}");
}

#[test]
fn var_get_outside_a_step_fails() {
    let output = Command::new(AGENT)
        .args(["var", "get", "Greeting"])
        .env_remove(ADDRESS_VAR)
        .output()
        .expect("the agent starts");
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(&format!("`{ADDRESS_VAR}` is not set")),
        "{error}"
    );
}

#[test]
fn a_cmd_step_runs_the_agent_by_name() {
    let dir = TestDir::create();
    let command = cmd(&[
        "deployarr-agent var set Greeting hello".to_owned(),
        format!(
            "deployarr-agent var get greeting > \"{}\"",
            dir.file("got.txt")
        ),
    ]);
    let mut state = start(&command, Vars::new());

    assert_eq!(run_step(&mut state, &mut Agent::default()), Stop::Finished);

    let var = state.vars.get(&name("Greeting")).expect("the step set it");
    assert_eq!(var.value(), &Value::from("hello"));
    assert_eq!(dir.read("got.txt"), "hello\n");
}

#[test]
fn a_powershell_step_runs_the_agent_by_name() {
    // When PowerShell cannot find the command, `$LASTEXITCODE` is empty and
    // the step exits with 0, so the test checks the variable too.
    let command = "powershell.exe -NoProfile -NonInteractive -Command \
                   \"deployarr-agent var set FromPowerShell yes; exit $LASTEXITCODE\"";
    let mut state = start(command, Vars::new());

    assert_eq!(run_step(&mut state, &mut Agent::default()), Stop::Finished);

    let var = state
        .vars
        .get(&name("FromPowerShell"))
        .expect("the step set it");
    assert_eq!(var.value(), &Value::from("yes"));
}

#[test]
fn the_steps_path_starts_with_the_agents_folder() {
    let dir = TestDir::create();
    // `/u` makes `set` write UTF-16 to the file.
    let command = format!("cmd.exe /d /u /s /c \"set > \"{}\"\"", dir.file("env.txt"));
    let mut state = start(&command, Vars::new());

    assert_eq!(run_step(&mut state, &mut Agent::default()), Stop::Finished);

    let bytes = std::fs::read(dir.0.join("env.txt")).expect("the step wrote the file");
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    let text = String::from_utf16(&units).expect("`set` wrote UTF-16");
    let paths: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| name.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value)
        .collect();
    let folder = path_text(agent_folder());
    let expected = match std::env::var("PATH") {
        Ok(own) if !own.is_empty() => format!("{folder};{own}"),
        _ => folder,
    };
    assert_eq!(paths, [expected.as_str()]);
}

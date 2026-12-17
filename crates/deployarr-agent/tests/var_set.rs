//! `deployarr-agent var set` reads a value from standard input with `-`, and
//! marks a variable secret with `--secret`. These tests run a step through
//! the engine with the agent's variable channel, on the Windows that runs
//! them. CI runs them on its Windows job.
//!
//! `docs/architecture/agent.md#agent` and
//! `docs/architecture/task-sequence-engine.md#variables` hold the rules.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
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
    DeploymentId, Event, ExecAction, ExecOutcome, Executor, RunState, Severity, StepFolders,
    StepVars, Stop, run,
};
use serde_json::json;
use uuid::Uuid;

/// The agent that `cargo test` built.
const AGENT: &str = env!("CARGO_BIN_EXE_deployarr-agent");

/// What the usage text starts with.
const USAGE: &str = "usage: deployarr-agent var get <name>";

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

/// One run of `deployarr-agent var` with these words after `var`, and these
/// bytes on its standard input.
struct Call {
    args: Vec<&'static str>,
    stdin: Vec<u8>,
}

fn call(args: &[&'static str], stdin: &[u8]) -> Call {
    Call {
        args: args.to_vec(),
        stdin: stdin.to_vec(),
    }
}

/// Runs `deployarr-agent var` as a step's process does, with the step's
/// channel in its environment, and with `stdin` piped into it.
fn run_agent(channel: &Address, call: &Call) -> Output {
    let mut child = Command::new(AGENT)
        .arg("var")
        .args(&call.args)
        .env(ADDRESS_VAR, channel.as_str())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the agent starts");
    let mut stdin = child.stdin.take().expect("standard input is piped");
    stdin
        .write_all(&call.stdin)
        .expect("the agent reads its input");
    // Closing the pipe ends the input.
    drop(stdin);
    child.wait_with_output().expect("the agent runs")
}

/// Runs the step as the agent does, with a variable channel open for it.
///
/// With no calls, the step runs its command. Otherwise the step runs each
/// call in order through the channel, and its command is not used. After
/// the channel closes, the step logs `log` through [`StepVars::log`].
#[derive(Default)]
struct Agent {
    calls: Vec<Call>,
    /// The output of each call, in order.
    outputs: Vec<Output>,
    log: Option<String>,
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
        let calls = &self.calls;
        let (outcome, outputs) = var::serve(vars, |channel| {
            if calls.is_empty() {
                let ended = process::run_command(
                    &command,
                    working_dir.as_deref(),
                    limits,
                    Some(channel),
                    &AgentDir::new(Path::new(AGENT).parent().expect("the agent is in a folder")),
                )
                .expect("the step's process runs");
                (ended.outcome(exit), Vec::new())
            } else {
                let outputs = calls.iter().map(|call| run_agent(channel, call)).collect();
                (ExecOutcome::Succeeded, outputs)
            }
        })
        .expect("the channel opens and answers");
        self.outputs = outputs;
        if let Some(line) = &self.log {
            vars.log(Severity::Info, line.clone());
        }
        outcome
    }
}

/// Runs the step and returns how the run stopped, and its events.
fn run_step(state: &mut RunState, agent: &mut Agent) -> (Stop, Vec<Event>) {
    let mut events: Vec<Event> = Vec::new();
    let stop = run(
        state,
        agent,
        &mut FakeServer::new(),
        &mut StepFolders::new(
            std::env::temp_dir().join("deployarr-agent-var-set-steps"),
            &FakeContent::new(),
            &mut FakeSecrets::new(),
        ),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    (stop, events)
}

/// The text of each line that the step logged.
fn logged(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Log { node, text, .. } if *node == id(2) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn assert_succeeded(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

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
            "deployarr-var-set-test-{}-{nanos}-{}",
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

#[test]
fn a_step_pipes_a_value_into_var_set_and_gets_it_back() {
    let dir = TestDir::create();
    let agent = path_text(Path::new(AGENT));
    // `echo` ends its line with `\r\n`, which `var set` removes.
    let command = format!(
        "cmd.exe /d /s /c \"echo hello world| \"{agent}\" var set Greeting - && \"{agent}\" var get Greeting > \"{}\"\"",
        dir.file("got.txt")
    );
    let mut state = start(&command, Vars::new());

    let (stop, _) = run_step(&mut state, &mut Agent::default());

    assert_eq!(stop, Stop::Finished);
    let var = state.vars.get(&name("Greeting")).expect("the step set it");
    assert_eq!(var.value(), &Value::from("hello world"));
    assert_eq!(var.source(), &Source::Step(id(2)));
    assert!(!var.is_secret());
    assert_eq!(dir.read("got.txt"), "hello world\n");
}

#[test]
fn var_set_from_standard_input_removes_only_one_line_ending() {
    let cases: [(&'static str, &[u8], &str); 8] = [
        ("Crlf", b"one\r\n", "one"),
        ("Lf", b"two\n", "two"),
        ("TwoLf", b"three\n\n", "three\n"),
        ("TwoCrlf", b"four\r\n\r\n", "four\r\n"),
        ("Cr", b"five\r", "five\r"),
        ("Spaces", b"  six  \n", "  six  "),
        ("Empty", b"", ""),
        ("Dash", b"-", "-"),
    ];
    let mut calls: Vec<Call> = cases
        .iter()
        .map(|&(var, input, _)| call(&["set", var, "-"], input))
        .collect();
    calls.push(call(&["get", "Crlf"], b""));
    calls.push(call(&["get", "Lf"], b""));
    let mut agent = Agent {
        calls,
        ..Agent::default()
    };
    let mut state = start("unused", Vars::new());

    let (stop, _) = run_step(&mut state, &mut agent);

    assert_eq!(stop, Stop::Finished);
    for output in &agent.outputs {
        assert_succeeded(output);
    }
    for (var, _, value) in cases {
        let set = state.vars.get(&name(var)).expect("the step set it");
        assert_eq!(set.value(), &Value::from(value), "{var}");
        assert_eq!(set.source(), &Source::Step(id(2)), "{var}");
        assert!(!set.is_secret(), "{var}");
    }
    let [.., got_crlf, got_lf] = agent.outputs.as_slice() else {
        panic!("every call ran");
    };
    assert_eq!(got_crlf.stdout, b"one\n");
    assert_eq!(got_lf.stdout, b"two\n");
}

#[test]
fn var_set_refuses_standard_input_that_is_not_utf_8() {
    let mut vars = Vars::new();
    vars.set(name("Token"), "before", Sensitivity::Plain, SetSource::Rule)
        .expect("not an agent name");
    let input: &[u8] = b"\xffinputtext\xfe\n";
    let mut agent = Agent {
        calls: vec![call(&["set", "Token", "-"], input)],
        ..Agent::default()
    };
    let mut state = start("unused", vars);

    let (stop, _) = run_step(&mut state, &mut agent);

    assert_eq!(stop, Stop::Finished);
    let [output] = agent.outputs.as_slice() else {
        panic!("one call ran");
    };
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("standard input is not valid UTF-8"),
        "{error}"
    );
    assert!(!error.contains("inputtext"), "{error}");
    assert!(
        !output.stderr.iter().any(|byte| [0xff, 0xfe].contains(byte)),
        "{error}"
    );
    let var = state.vars.get(&name("Token")).expect("still set");
    assert_eq!(var.value(), &Value::from("before"));
    assert_eq!(var.source(), &Source::Rule);
}

#[test]
fn var_set_secret_masks_the_value_in_a_later_log_line() {
    let mut agent = Agent {
        calls: vec![
            call(&["set", "--secret", "ArgToken", "argument secret"], b""),
            call(&["set", "--secret", "StdinToken", "-"], b"input secret\r\n"),
        ],
        log: Some("then argument secret and input secret".to_owned()),
        ..Agent::default()
    };
    let mut state = start("unused", Vars::new());

    let (stop, events) = run_step(&mut state, &mut agent);

    assert_eq!(stop, Stop::Finished);
    for output in &agent.outputs {
        assert_succeeded(output);
    }
    for (var, value) in [
        ("ArgToken", "argument secret"),
        ("StdinToken", "input secret"),
    ] {
        let set = state.vars.get(&name(var)).expect("the step set it");
        assert_eq!(set.value(), &Value::from(value), "{var}");
        assert_eq!(set.source(), &Source::Step(id(2)), "{var}");
        assert!(set.is_secret(), "{var} is not secret");
    }
    let mask = state.vars.redactor().mask().to_owned();
    let line = logged(&events)
        .into_iter()
        .find(|line| line.starts_with("then "))
        .expect("the step logged the line");
    assert!(!line.contains("argument secret"), "{line}");
    assert!(!line.contains("input secret"), "{line}");
    assert!(line.contains(&mask), "{line}");
}

#[test]
fn secret_makes_a_plain_variable_secret_and_plain_keeps_a_secret() {
    let mut vars = Vars::new();
    vars.set(name("WasPlain"), "old", Sensitivity::Plain, SetSource::Rule)
        .expect("not an agent name");
    vars.set(
        name("WasSecret"),
        "old secret",
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .expect("not an agent name");
    let mut agent = Agent {
        calls: vec![
            call(&["set", "--secret", "WasPlain", "-"], b"new plain\n"),
            call(&["set", "WasSecret", "-"], b"new secret\n"),
        ],
        ..Agent::default()
    };
    let mut state = start("unused", vars);

    let (stop, _) = run_step(&mut state, &mut agent);

    assert_eq!(stop, Stop::Finished);
    for output in &agent.outputs {
        assert_succeeded(output);
    }
    for (var, value) in [("WasPlain", "new plain"), ("WasSecret", "new secret")] {
        let set = state.vars.get(&name(var)).expect("still set");
        assert_eq!(set.value(), &Value::from(value), "{var}");
        assert!(set.is_secret(), "{var} is not secret");
    }
}

#[test]
fn var_set_prints_the_usage_for_a_form_that_it_does_not_know() {
    let forms: [&[&str]; 9] = [
        // An unknown flag.
        &["set", "--force", "Name", "value"],
        &["set", "--secret", "--secret", "Name", "value"],
        // `--secret` after the name.
        &["set", "Name", "--secret", "value"],
        &["set", "Name", "value", "--secret"],
        &["set", "Name", "--secret"],
        // A missing value or name.
        &["set", "Name"],
        &["set", "--secret", "Name"],
        &["set", "--secret"],
        &["set"],
    ];
    for form in forms {
        // Without a channel, a form that parses fails for that instead.
        let output = Command::new(AGENT)
            .arg("var")
            .args(form)
            .env_remove(ADDRESS_VAR)
            .output()
            .expect("the agent starts");
        assert_eq!(output.status.code(), Some(1), "{form:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.starts_with(USAGE), "{form:?}: {error}");
        assert!(
            error.contains("var set [--secret] <name> -"),
            "{form:?}: {error}"
        );
    }
}

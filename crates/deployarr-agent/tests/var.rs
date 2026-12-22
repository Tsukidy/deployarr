//! A step's processes read and set the run's variables with
//! `deployarr-agent var get` and `var set`. These tests run steps through
//! the engine, with the agent's process runner and variable channel, on the
//! Windows that runs them. Some run them with `WindowsExecutor`, as the
//! service and `deployarr-agent run` do. CI runs them on its Windows job.
//!
//! `docs/architecture/task-sequence-engine.md#variables` and
//! `docs/architecture/agent.md#agent` hold the rules.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_agent::content::ContentFolder;
use deployarr_agent::executor::{NoSecrets, WindowsExecutor};
use deployarr_agent::process::{self, AgentDir};
use deployarr_agent::var::{self, ADDRESS_VAR, Address};
use deployarr_core::action::{Action, ReadinessDefaults};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::{AuthoredSequence, NodeId, Step};
use deployarr_core::store::{Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{FakeContent, FakeProbe, FakeSecrets, FakeServer, FakeStorage};
use deployarr_engine::{
    DeploymentId, Event, ExecAction, ExecOutcome, Executor, Failure, FailureCause, RunState,
    StepFailure, StepFolders, StepVars, Stop, run,
};
use serde_json::{Value as Json, json};
use uuid::Uuid;
use windows::Win32::Globalization::GetOEMCP;
use windows::Win32::System::Console::{
    GetConsoleCP, GetConsoleOutputCP, SetConsoleCP, SetConsoleOutputCP,
};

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

fn meta(n: u32) -> Json {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

/// Step `n`, which does `action`.
fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "either", "action": action } })
}

/// A `RunCommand` step, node `n`, that runs `command`.
fn command_step(n: u32, command: &str) -> Json {
    step(
        n,
        json!({ "run_command": { "command": command, "working_dir": null } }),
    )
}

/// A run of one `RunCommand` step, node 2, that runs `command`.
fn start(command: &str, vars: Vars) -> RunState {
    start_steps(vec![command_step(2, command)], vars)
}

/// A run of `children`, the steps under the root.
fn start_steps(children: Vec<Json>, vars: Vars) -> RunState {
    start_expanded(children, &Expansions::new(), vars)
}

/// A run of `children`, the steps under the root, with the add-on steps
/// among them replaced by `expansions`.
fn start_expanded(children: Vec<Json>, expansions: &Expansions, vars: Vars) -> RunState {
    let document = json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": children },
    });
    let sequence = AuthoredSequence::from_json(&document.to_string()).expect("the document parses");
    let program = plan(
        &sequence,
        expansions,
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans");
    RunState::new(DeploymentId(Uuid::nil()), program, vars)
}

/// Runs `RunCommand` and `RunPowerShell` steps as the agent does: with a
/// variable channel open for the step, and its address in the step's
/// environment.
#[derive(Default)]
struct Agent {
    /// The address of each step's channel, in order.
    addresses: Vec<Address>,
    /// The folder that holds the scripts of `RunPowerShell` steps. A step's
    /// `ContentRef` is a file name in it.
    scripts: PathBuf,
}

impl Executor for Agent {
    fn execute(
        &mut self,
        _node: NodeId,
        action: ExecAction<'_>,
        vars: &mut StepVars<'_>,
    ) -> ExecOutcome {
        let (exit, ended) = match action {
            ExecAction::RunCommand {
                command,
                working_dir,
                exit,
                limits,
                ..
            } => (
                exit,
                var::serve(vars, |channel| {
                    self.addresses.push(channel.clone());
                    process::run_command(
                        &command,
                        working_dir.as_deref(),
                        limits,
                        Some(channel),
                        &AgentDir::new(agent_folder()),
                    )
                }),
            ),
            ExecAction::RunPowerShell {
                script,
                args,
                exit,
                limits,
                ..
            } => {
                let script = self.scripts.join(script.to_string());
                (
                    exit,
                    var::serve(vars, |channel| {
                        self.addresses.push(channel.clone());
                        process::run_powershell(
                            &script,
                            &args,
                            limits,
                            Some(channel),
                            &AgentDir::new(agent_folder()),
                        )
                    }),
                )
            }
            other => {
                panic!("these tests run only `RunCommand` and `RunPowerShell` steps: {other:?}")
            }
        };
        ended
            .expect("the channel opens and answers")
            .expect("the step's process runs")
            .outcome(exit)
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

/// Runs the steps with [`WindowsExecutor`], as the service and
/// `deployarr-agent run` do, with the content in `dir`'s `content` folder.
/// Returns how the run stopped, and its events.
fn run_windows(dir: &TestDir, state: &mut RunState) -> (Stop, Vec<Event>) {
    let content = ContentFolder::new(dir.0.join(ContentFolder::NAME));
    let scripts = dir.0.join("scripts");
    let mut executor = WindowsExecutor::new(content.clone(), &scripts);
    let mut events = Vec::new();
    let stop = run(
        state,
        &mut executor,
        &mut FakeServer::new(),
        &mut StepFolders::new(scripts, &content, &mut NoSecrets),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut events,
    );
    (stop, events)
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

/// `var get` from a step of an add-on's expansion refuses a secret that the
/// host holds and prints no value. The same `var get` from a step that the
/// admin wrote prints the value.
#[test]
fn var_get_refuses_a_host_held_secret_to_a_step_from_an_add_on() {
    let dir = TestDir::create();
    let mut vars = Vars::new();
    vars.set(
        name("ProductKey"),
        "host held key",
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .expect("not an agent name");
    let get = |label: &str| {
        cmd(&[format!(
            "{} > \"{}\" 2> \"{}\"",
            agent("var get ProductKey"),
            dir.file(&format!("{label}-out.txt")),
            dir.file(&format!("{label}-error.txt"))
        )])
    };
    let add_on = step(
        3,
        json!({ "add_on": {
            "addon": "acme.activation",
            "kind": "activate",
            "config_version": 1,
            "config": {},
        } }),
    );
    let child: Step<Action> = serde_json::from_value(json!({
        "meta": meta(0x100),
        "run_in": "either",
        "action": { "run_command": { "command": get("add-on"), "working_dir": null } },
    }))
    .expect("the step parses");
    let mut state = start_expanded(
        vec![command_step(2, &get("admin")), add_on],
        &Expansions::from([(id(3), vec![child])]),
        vars,
    );

    let stop = run_step(&mut state, &mut Agent::default());

    // `var get` exits with code 1, which fails the add-on's step.
    assert!(
        matches!(
            &stop,
            Stop::Failed(Failure {
                node,
                cause: FailureCause::Step(StepFailure::Code(1)),
            }) if *node != id(2)
        ),
        "{stop:?}"
    );
    assert_eq!(dir.read("admin-out.txt"), "host held key\n");
    assert_eq!(dir.read("add-on-out.txt"), "");
    let error = dir.read("add-on-error.txt");
    assert!(
        error.contains("`ProductKey` is a secret that the host holds"),
        "{error}"
    );
    assert!(!error.contains("host held key"), "{error}");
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

/// Values outside ASCII. Code page 437, the OEM code page of an en-US
/// Windows, holds the first three characters but no CJK character.
const NON_ASCII: [&str; 5] = ["é", "ß", "Ω", "中", "Café, Straße, Ω, 中文"];

/// The code page of UTF-8.
const UTF8: u32 = 65001;

/// The tests that set the console's code page hold this lock, because the
/// steps of tests that run at the same time can share the test process's
/// console.
static CONSOLE: Mutex<()> = Mutex::new(());

/// Gives the test process's console the OEM code page while it lives, for
/// input and output, and then puts back the code pages it had.
///
/// The agent runs as a service, with no console, so Windows gives each
/// step's process a new console, and a new console starts in the OEM code
/// page. The test process shares its console with its steps, and a CI
/// runner can set that console to UTF-8, so the tests set it the way a step
/// under the service finds it. `chcp` shows the input code page, so both
/// change. With no console, as when the test process runs as a service,
/// each step gets a new console, and nothing changes.
struct OemConsole {
    _lock: MutexGuard<'static, ()>,
    /// The input and output code pages to put back.
    restore: Option<(u32, u32)>,
}

impl OemConsole {
    fn set() -> Self {
        let lock = CONSOLE.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: each call takes and returns plain numbers.
        let restore = unsafe {
            let before = (GetConsoleCP(), GetConsoleOutputCP());
            let oem = GetOEMCP();
            (before.0 != 0
                && before.1 != 0
                && SetConsoleCP(oem).is_ok()
                && SetConsoleOutputCP(oem).is_ok())
            .then_some(before)
        };
        Self {
            _lock: lock,
            restore,
        }
    }
}

impl Drop for OemConsole {
    fn drop(&mut self) {
        if let Some((input, output)) = self.restore {
            // SAFETY: each call takes a plain number.
            unsafe {
                let _ = SetConsoleCP(input);
                let _ = SetConsoleOutputCP(output);
            }
        }
    }
}

/// What a script read with `var get`.
#[derive(Debug)]
struct Read {
    /// The console's code page when the step started.
    code_page: u32,
    /// What a plain capture read.
    plain: String,
    /// What a capture read with the console's output code page set to UTF-8.
    utf8: String,
}

impl Read {
    /// Whether a plain capture read the value as UTF-8 bytes decoded in the
    /// console's code page, which garbles it unless that code page is UTF-8,
    /// and a capture with the code page set to UTF-8 read it exactly.
    fn as_documented(&self, value: &str) -> bool {
        (self.plain == value) == (self.code_page == UTF8) && self.utf8 == value
    }
}

/// A `RunPowerShell` script that captures `var get Sample` twice into a
/// variable, first as it is and then with `[Console]::OutputEncoding` set to
/// UTF-8, as the agent page says, and writes each capture to a file as
/// UTF-8. It also writes what a plain capture reads when PowerShell decodes
/// the UTF-8 bytes of `$Value` with `[Console]::OutputEncoding`.
const READ_PS1: &str = "\
param($Agent, $Value, $Out)\r
$ErrorActionPreference = 'Stop'\r
function Save($Name, $Text) { [System.IO.File]::WriteAllText((Join-Path $Out $Name), $Text) }\r
$encoding = [Console]::OutputEncoding\r
Save 'code-page.txt' ([string]$encoding.CodePage)\r
Save 'decoded.txt' $encoding.GetString([System.Text.Encoding]::UTF8.GetBytes($Value))\r
$plain = & $Agent var get Sample\r
if ($LASTEXITCODE -ne 0) { exit 10 }\r
Save 'plain.txt' $plain\r
$saved = [Console]::OutputEncoding\r
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\r
try { $utf8 = & $Agent var get Sample } finally { [Console]::OutputEncoding = $saved }\r
if ($LASTEXITCODE -ne 0) { exit 11 }\r
Save 'utf8.txt' $utf8\r
";

#[test]
fn a_powershell_script_reads_a_non_ascii_value_with_the_console_set_to_utf8() {
    let _console = OemConsole::set();
    let mut wrong = Vec::new();
    for value in NON_ASCII {
        let dir = TestDir::create();
        std::fs::write(dir.0.join("read.ps1"), READ_PS1).expect("write the script");
        let mut vars = Vars::new();
        vars.set(name("Sample"), value, Sensitivity::Plain, SetSource::Rule)
            .expect("not an agent name");
        let action = json!({
            "run_powershell": {
                "script": "read.ps1",
                "args": [path_text(Path::new(AGENT)), "%Sample%", path_text(&dir.0)],
            },
        });
        let mut state = start_steps(vec![step(2, action)], vars);
        let mut agent = Agent {
            scripts: dir.0.clone(),
            ..Agent::default()
        };

        assert_eq!(run_step(&mut state, &mut agent), Stop::Finished, "{value}");

        let read = Read {
            code_page: dir.read("code-page.txt").parse().expect("a code page"),
            plain: dir.read("plain.txt"),
            utf8: dir.read("utf8.txt"),
        };
        let decoded = dir.read("decoded.txt");
        if !read.as_documented(value) || read.plain != decoded {
            wrong.push((value, read, decoded));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A `RunCommand` batch file that captures `var get Sample` twice with
/// `for /f`, first as it is and then with `chcp 65001`, as the agent page
/// says, and sets `CodePage`, `Plain`, and `Utf8` with `var set`. Its
/// argument is the agent's path.
const READ_CMD: &str = "\
@echo off\r
setlocal\r
for /f \"tokens=2 delims=:.\" %%c in ('chcp') do set /a CodePage=%%c\r
for /f \"delims=\" %%v in ('\"\"%~1\" var get Sample\"') do set \"Plain=%%v\"\r
chcp 65001 >nul\r
for /f \"delims=\" %%v in ('\"\"%~1\" var get Sample\"') do set \"Utf8=%%v\"\r
chcp %CodePage% >nul\r
\"%~1\" var set CodePage %CodePage% || exit /b 10\r
\"%~1\" var set Plain \"%Plain%\" || exit /b 11\r
\"%~1\" var set Utf8 \"%Utf8%\" || exit /b 12\r
";

#[test]
fn a_cmd_for_loop_reads_a_non_ascii_value_with_the_console_set_to_utf8() {
    let _console = OemConsole::set();
    let mut wrong = Vec::new();
    for value in NON_ASCII {
        let dir = TestDir::create();
        std::fs::write(dir.0.join("read.cmd"), READ_CMD).expect("write the batch file");
        let mut vars = Vars::new();
        vars.set(name("Sample"), value, Sensitivity::Plain, SetSource::Rule)
            .expect("not an agent name");
        let command = format!(
            "cmd.exe /d /c \"\"{}\" \"{}\"\"",
            dir.file("read.cmd"),
            path_text(Path::new(AGENT))
        );
        let mut state = start(&command, vars);

        assert_eq!(
            run_step(&mut state, &mut Agent::default()),
            Stop::Finished,
            "{value}"
        );

        let text = |var: &str| match state.vars.get(&name(var)).map(|var| var.value()) {
            Some(Value::Scalar(text)) => text.clone(),
            other => panic!("{var} is {other:?}"),
        };
        let read = Read {
            code_page: text("CodePage").parse().expect("a code page"),
            plain: text("Plain"),
            utf8: text("Utf8"),
        };
        if !read.as_documented(value) {
            wrong.push((value, read));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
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

#[test]
fn the_windows_executor_keeps_what_a_command_step_sets_for_the_next_step() {
    let dir = TestDir::create();
    let mut state = start_steps(
        vec![
            command_step(2, &cmd(&[agent("var set Greeting \"hello world\"")])),
            // The engine substitutes `%Greeting%` before `cmd.exe` runs.
            command_step(
                3,
                &cmd(&[format!("echo %Greeting%> \"{}\"", dir.file("got.txt"))]),
            ),
        ],
        Vars::new(),
    );

    let (stop, events) = run_windows(&dir, &mut state);

    assert_eq!(stop, Stop::Finished, "{events:#?}");
    let var = state.vars.get(&name("Greeting")).expect("the step set it");
    assert_eq!(var.value(), &Value::from("hello world"));
    assert_eq!(var.source(), &Source::Step(id(2)));
    assert_eq!(dir.read("got.txt"), "hello world\r\n");
}

/// The script of the `RunPowerShell` step. It reads `Greeting` with the agent
/// at `$Agent`, and writes the value to `$Out`.
const GET_SCRIPT: &str = "param($Agent, $Out)\r
$value = & $Agent var get Greeting\r
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }\r
Set-Content -LiteralPath $Out -Value $value -NoNewline\r
";

#[test]
fn the_windows_executor_lets_a_powershell_step_get_a_variable() {
    let dir = TestDir::create();
    let content = dir.0.join(ContentFolder::NAME);
    std::fs::create_dir(&content).expect("create the content folder");
    std::fs::write(content.join("get.ps1"), GET_SCRIPT).expect("write the script");
    let mut state = start_steps(
        vec![
            step(
                2,
                json!({ "set_variable": { "name": "Greeting", "value": "hello world" } }),
            ),
            step(
                3,
                json!({ "run_powershell": {
                    "script": "get.ps1",
                    "args": [path_text(Path::new(AGENT)), dir.file("got.txt")],
                } }),
            ),
        ],
        Vars::new(),
    );

    let (stop, events) = run_windows(&dir, &mut state);

    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(dir.read("got.txt"), "hello world");
    // The agent still deletes the script's file after the step.
    let left: Vec<_> = std::fs::read_dir(dir.0.join("scripts"))
        .expect("the scripts folder exists")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

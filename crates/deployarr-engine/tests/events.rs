//! The engine reports events with every secret redacted, and the CMTrace
//! writer turns them into log lines.
//!
//! `docs/architecture/task-sequence-engine.md#variables` holds the rules that
//! these tests cover.

use deployarr_core::action::{ActionKind, ReadinessDefaults};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::Program;
use deployarr_core::sequence::{AuthoredSequence, NodeId};
use deployarr_core::store::{Sensitivity, SetSource, Value, Vars};
use deployarr_core::variable::VarName;
use deployarr_engine::fake::{
    FakeContent, FakeExecutor, FakeProbe, FakeSecrets, FakeServer, FakeStorage, Script,
};
use deployarr_engine::{
    CmTrace, DeploymentId, Event, EventSink, ExecOutcome, RunState, Severity, StepEnd, StepFolders,
    Stop, run,
};
use serde_json::{Value as Json, json};
use time::{Date, Month, OffsetDateTime, UtcOffset};
use uuid::Uuid;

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

fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "either", "action": action } })
}

fn command(n: u32, command: &str) -> Json {
    step(
        n,
        json!({ "run_command": { "command": command, "working_dir": null } }),
    )
}

fn set_variable(n: u32, name: &str, value: &str) -> Json {
    step(
        n,
        json!({ "set_variable": { "name": name, "value": value } }),
    )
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

fn at(hour: u8, offset_hours: i8) -> OffsetDateTime {
    Date::from_calendar_date(2026, Month::March, 4)
        .and_then(|date| date.with_hms_milli(hour, 6, 7, 89))
        .and_then(|time| Ok(time.assume_offset(UtcOffset::from_hms(offset_hours, 0, 0)?)))
        .expect("a valid time")
}

/// A CMTrace writer to memory whose clock always reads 05:06:07.089 on
/// 4 March 2026 at UTC-08:00.
fn cmtrace() -> CmTrace<Vec<u8>, impl FnMut() -> OffsetDateTime> {
    CmTrace::new(Vec::new(), "deployarr", 42, || at(5, -8))
}

fn text(log: CmTrace<Vec<u8>, impl FnMut() -> OffsetDateTime>) -> String {
    assert!(log.error().is_none());
    String::from_utf8(log.into_inner()).expect("the log is UTF-8")
}

/// Hands each event to both sinks.
struct Tee<'a>(&'a mut dyn EventSink, &'a mut dyn EventSink);

impl EventSink for Tee<'_> {
    fn event(&mut self, event: &Event) {
        self.0.event(event);
        self.1.event(event);
    }
}

#[test]
fn a_cmtrace_line_has_its_time_date_component_type_and_thread() {
    let mut times = [at(5, -8), at(23, 2)].into_iter();
    let mut log = CmTrace::new(Vec::new(), "deployarr", 42, move || {
        times.next().expect("two lines")
    });
    log.event(&Event::Log {
        node: id(2),
        severity: Severity::Warning,
        text: "disk 0 is small".to_owned(),
    });
    log.event(&Event::StepEnd {
        node: id(3),
        end: StepEnd::Failed {
            reason: "the step failed with code 5".to_owned(),
        },
    });
    assert_eq!(
        text(log),
        "<![LOG[Node 00000000-0000-4000-8000-000000000002: disk 0 is small]LOG]!>\
         <time=\"05:06:07.089+480\" date=\"03-04-2026\" component=\"deployarr\" \
         context=\"\" type=\"2\" thread=\"42\" file=\"\">\r\n\
         <![LOG[Step 00000000-0000-4000-8000-000000000003 failed: the step failed with code 5]LOG]!>\
         <time=\"23:06:07.089-120\" date=\"03-04-2026\" component=\"deployarr\" \
         context=\"\" type=\"3\" thread=\"42\" file=\"\">\r\n"
    );
}

/// A note is a line of its own, in the same format as an event's line.
#[test]
fn a_note_is_a_cmtrace_line_with_its_severity() {
    let mut log = cmtrace();
    log.note(Severity::Error, "the deployment stopped");
    assert_eq!(
        text(log),
        "<![LOG[the deployment stopped]LOG]!>\
         <time=\"05:06:07.089+480\" date=\"03-04-2026\" component=\"deployarr\" \
         context=\"\" type=\"3\" thread=\"42\" file=\"\">\r\n"
    );
}

/// Asserts that `line` holds the end of a CMTrace message once, right before
/// the line's `time` field, and returns the message.
fn message(line: &str) -> &str {
    assert_eq!(line.matches("]LOG]!>").count(), 1, "{line}");
    let (message, rest) = line.split_once("]LOG]!>").expect("one end");
    assert!(rest.starts_with("<time=\"05:06:07.089+480\""), "{line}");
    message.strip_prefix("<![LOG[").expect("a message start")
}

/// A note whose text holds the end of a message cannot end it early and
/// forge the line's fields.
#[test]
fn a_note_that_holds_the_end_of_a_message_does_not_end_it() {
    let mut log = cmtrace();
    log.note(Severity::Info, "out ]LOG]!><time=\"00:00:00.000+000\" fake");
    let text = text(log);
    assert_eq!(
        message(&text),
        "out ]LOG] !><time=\"00:00:00.000+000\" fake"
    );
    assert!(text.ends_with("type=\"1\" thread=\"42\" file=\"\">\r\n"));
}

/// An event's text gets the same treatment as a note's.
#[test]
fn an_event_that_holds_the_end_of_a_message_does_not_end_it() {
    let mut log = cmtrace();
    log.event(&Event::Log {
        node: id(2),
        severity: Severity::Warning,
        text: "a]LOG]!>b".to_owned(),
    });
    let text = text(log);
    assert_eq!(
        message(&text),
        "Node 00000000-0000-4000-8000-000000000002: a]LOG] !>b"
    );
    assert!(text.contains("type=\"2\""));
}

/// Ends of a message that repeat, nest, or sit next to each other all lose
/// their meaning, and the change makes no new one.
#[test]
fn repeated_and_nested_ends_of_a_message_do_not_end_it() {
    for (text, written) in [
        ("]LOG]!>]LOG]!>", "]LOG] !>]LOG] !>"),
        ("]LOG]]LOG]!>!>", "]LOG]]LOG] !>!>"),
        ("]LOG]!>!>", "]LOG] !>!>"),
        ("]LOG]]LOG]!>", "]LOG]]LOG] !>"),
        ("]]LOG]!>>", "]]LOG] !>>"),
        ("]LOG] !>", "]LOG] !>"),
    ] {
        let mut log = cmtrace();
        log.note(Severity::Info, text);
        assert_eq!(message(&self::text(log)), written, "{text}");
    }
}

/// A step whose command names a secret reports and logs the command
/// template. The executor still gets the value.
#[test]
fn a_step_logs_its_command_template_and_not_the_secret() {
    let secret = "Qj#4xZ";
    let mut vars = Vars::new();
    vars.set(name("Pw"), secret, Sensitivity::Secret, SetSource::Rule)
        .expect("a settable name");
    let template = r"net use Z: \\srv\share /user:admin %Pw%";
    let mut state = RunState::new(
        DeploymentId(Uuid::nil()),
        program(vec![command(2, template)]),
        vars,
    );
    let mut executor = FakeExecutor::new();
    let mut events = Vec::new();
    let mut log = cmtrace();
    let stop = run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Tee(&mut events, &mut log),
    );
    assert_eq!(stop, Stop::Finished);

    assert_eq!(
        executor.calls()[0].texts,
        vec![format!(r"net use Z: \\srv\share /user:admin {secret}")]
    );
    assert_eq!(
        events,
        vec![
            Event::StepStart {
                node: id(2),
                kind: ActionKind::RunCommand,
                templates: vec![template.to_owned()],
            },
            Event::StepEnd {
                node: id(2),
                end: StepEnd::Succeeded,
            },
        ]
    );
    let text = text(log);
    let start = text.lines().next().expect("a line");
    assert!(
        start.starts_with(&format!(
            "<![LOG[Step {} starts RunCommand: `{template}`]LOG]!>",
            id_text(2)
        )),
        "{start}"
    );
    assert!(!text.contains(secret), "{text}");
}

/// Every stretch of 3 characters of `secret`.
fn parts(secret: &str) -> Vec<String> {
    let chars: Vec<char> = secret.chars().collect();
    chars.windows(3).map(|part| part.iter().collect()).collect()
}

/// A step sets a secret, `SetVariable` copies it into a plain variable,
/// a step changes it, and a step adds a second secret that overlaps the
/// first one's new value. Steps log every value, a step fails, and a command
/// names them all. No event and no log line holds 3 characters in a row of
/// any value.
#[test]
fn no_event_and_no_log_line_holds_a_secret() {
    let first = "Qj#4xZ";
    let second = "Vk$8wY!m";
    let third = "Y!mGp&3";
    // The second and third secrets overlap in `Y!m`.
    let joined = "Vk$8wY!mGp&3";
    let mut executor = FakeExecutor::new();
    executor
        .script(
            id(2),
            Script {
                set: vec![(name("Pw"), Value::from(first), Sensitivity::Secret)],
                progress: None,
                save: false,
                outcome: ExecOutcome::Succeeded,
            },
        )
        .log(
            id(2),
            Severity::Info,
            &format!("set the password to {first}"),
        )
        .script(
            id(4),
            Script {
                // A later write keeps the variable secret.
                set: vec![(name("Pw"), Value::from(second), Sensitivity::Plain)],
                progress: None,
                save: false,
                outcome: ExecOutcome::Succeeded,
            },
        )
        .log(
            id(4),
            Severity::Warning,
            &format!("changed {first} to {second}"),
        )
        .script(
            id(5),
            Script {
                set: vec![(name("Key"), Value::from(third), Sensitivity::Secret)],
                progress: None,
                save: false,
                outcome: ExecOutcome::Failed { code: 5 },
            },
        )
        .log(
            id(5),
            Severity::Error,
            &format!("{first} {second} {third} {joined}"),
        )
        .log(id(6), Severity::Info, &format!("echo: {joined}"));
    let mut add_key = step(
        5,
        json!({ "run_command": { "command": "add-key %Pw%", "working_dir": "C:\\\\Keys" } }),
    );
    add_key["step"]["meta"]["continue_on_error"] = json!(true);
    let mut state = RunState::new(
        DeploymentId(Uuid::nil()),
        program(vec![
            command(2, "set-password"),
            set_variable(3, "Copy", "%Pw%"),
            command(4, "change-password"),
            add_key,
            command(6, "echo %Pw%%Key% %Copy%"),
        ]),
        Vars::new(),
    );
    let mut events = Vec::new();
    let mut log = cmtrace();
    let stop = run(
        &mut state,
        &mut executor,
        &mut FakeServer::new(),
        no_files!(),
        &FakeProbe::new(),
        &mut FakeStorage::new(),
        &mut Tee(&mut events, &mut log),
    );
    assert_eq!(stop, Stop::Finished);
    let copy = state.vars.get(&name("Copy")).expect("step 3 set `Copy`");
    assert_eq!(copy.value(), &Value::from(first));
    assert!(!copy.is_secret());
    // The executor got the values, so the run did carry them.
    assert_eq!(
        executor.calls()[3].texts,
        vec![format!("echo {second}{third} {first}")]
    );

    let mask = "████████";
    let log = text(log);
    let lines: Vec<String> = events
        .iter()
        .map(|event| format!("{event:?}"))
        .chain(log.lines().map(str::to_owned))
        .collect();
    for line in &lines {
        for secret in [first, second, third] {
            for part in parts(secret) {
                assert!(!line.contains(&part), "`{part}` of a secret in {line}");
            }
        }
    }
    // Each logged value became one mask, and the overlapping secrets one mask
    // for both.
    let logged: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            Event::Log { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        logged,
        vec![
            format!("set the password to {mask}"),
            format!("changed {mask} to {mask}"),
            format!("{mask} {mask} {mask} {mask}"),
            format!("echo: {mask}"),
        ]
    );
    assert!(events.contains(&Event::StepEnd {
        node: id(5),
        end: StepEnd::Failed {
            reason: "the step failed with code 5".to_owned(),
        },
    }));
    // The log shows the templates, which name the variables.
    assert!(
        log.contains(&format!(
            "Step {} starts RunCommand: `echo %Pw%%Key% %Copy%`",
            id_text(6)
        )),
        "{log}"
    );
    assert!(
        log.contains(&format!("Step {} starts SetVariable: `%Pw%`", id_text(3))),
        "{log}"
    );
}

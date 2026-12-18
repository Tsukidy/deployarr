//! The serde forms of `SaveIssue` and `SaveAnswer`, and `save::check`, the
//! save check that the server runs.

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::catalog::Catalog;
use deployarr_core::image::Images;
use deployarr_core::plan::{Severity, validate};
use deployarr_core::save::{SaveAnswer, SaveFinding, check};
use serde_json::{Value, json};

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn step(n: u32, run_in: &str, action: Value) -> Value {
    json!({ "step": {
        "meta": { "id": id_text(n), "name": format!("Node {n}"), "enabled": true, "continue_on_error": false },
        "run_in": run_in,
        "action": action,
    } })
}

fn document(children: Vec<Value>) -> String {
    json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": [],
        "root": {
            "meta": { "id": id_text(1), "name": "Root", "enabled": true, "continue_on_error": false },
            "children": children,
        },
    })
    .to_string()
}

fn add_on() -> Value {
    json!({ "add_on": {
        "addon": "acme.autopilot",
        "kind": "register",
        "config_version": 1,
        "config": {},
    } })
}

fn check_empty(json: &str) -> Result<deployarr_core::save::Checked, SaveAnswer> {
    check(
        json,
        &Catalog::default(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
}

#[test]
fn a_save_issue_serializes_with_its_node_path_severity_and_message() {
    let json = document(vec![step(
        2,
        "win_pe",
        json!({ "restart": { "into": "installed_os" } }),
    )]);
    let sequence = deployarr_core::sequence::AuthoredSequence::from_json(&json).unwrap();
    let issues = validate(
        &sequence,
        &Catalog::default(),
        &Images::new(),
        &ReadinessDefaults::default(),
    );
    assert_eq!(issues.len(), 1, "{issues:?}");

    let written = serde_json::to_value(&issues[0]).unwrap();
    assert_eq!(
        written,
        json!({
            "node": id_text(2),
            "path": "root.children[0]",
            "severity": "error",
            "message": issues[0].check.to_string(),
        })
    );
    let read: SaveFinding = serde_json::from_value(written).unwrap();
    assert_eq!(read, SaveFinding::from(&issues[0]));
}

#[test]
fn a_sequence_with_an_error_is_refused_with_every_finding() {
    let json = document(vec![
        step(2, "full_os", add_on()),
        step(
            3,
            "win_pe",
            json!({ "restart": { "into": "installed_os" } }),
        ),
    ]);

    let Err(SaveAnswer::Refused { findings }) = check_empty(&json) else {
        panic!("not refused");
    };

    let summary: Vec<_> = findings
        .iter()
        .map(|finding| (finding.path.as_str(), finding.severity))
        .collect();
    assert_eq!(
        summary,
        [
            ("root.children[0]", Severity::Warning),
            ("root.children[1]", Severity::Error)
        ]
    );
}

#[test]
fn a_sequence_with_only_warnings_passes_with_them() {
    let json = document(vec![step(2, "full_os", add_on())]);

    let checked = check_empty(&json).unwrap();

    assert_eq!(checked.sequence.id.as_str(), "TEST");
    assert_eq!(checked.warnings.len(), 1);
    assert_eq!(checked.warnings[0].severity, Severity::Warning);
    assert_eq!(checked.warnings[0].path, "root.children[0]");
}

#[test]
fn json_that_does_not_parse_is_unreadable_with_the_path() {
    let json = document(vec![step(
        2,
        "nowhere",
        json!({ "restart": { "into": "installed_os" } }),
    )]);

    let Err(SaveAnswer::Unreadable(error)) = check_empty(&json) else {
        panic!("not unreadable");
    };

    assert_eq!(error.path(), "root.children[0].step.run_in");
}

#[test]
fn each_save_answer_reads_back_equal() {
    let finding = SaveFinding {
        node: serde_json::from_value(json!(id_text(2))).unwrap(),
        path: "root.children[0]".to_owned(),
        severity: Severity::Warning,
        message: "a message".to_owned(),
    };
    let Err(unreadable) = check_empty("{}") else {
        panic!("an empty object parses");
    };
    let answers = [
        SaveAnswer::Saved {
            id: "W11-PRO-STD".parse().unwrap(),
            version: 3,
            findings: vec![finding.clone()],
        },
        SaveAnswer::Refused {
            findings: vec![finding],
        },
        unreadable,
    ];
    let written: Vec<Value> = answers
        .iter()
        .map(|answer| serde_json::to_value(answer).unwrap())
        .collect();

    assert_eq!(written[0]["saved"]["id"], "W11-PRO-STD");
    assert_eq!(written[0]["saved"]["version"], 3);
    assert_eq!(written[1]["refused"]["findings"][0]["severity"], "warning");
    assert_eq!(written[2]["unreadable"]["path"], ".");
    for (answer, written) in answers.iter().zip(written) {
        let read: SaveAnswer = serde_json::from_value(written).unwrap();
        assert_eq!(&read, answer);
    }
}

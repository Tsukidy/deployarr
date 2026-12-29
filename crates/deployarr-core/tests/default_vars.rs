//! How the server applies a task sequence's `default_vars`.

use deployarr_core::lookup::Resolver;
use deployarr_core::sequence::{ApplyDefaultError, ApplyDefaultErrorKind, DefaultVars};
use deployarr_core::store::{Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::template::Template;
use deployarr_core::variable::{VarAssignment, VarName};

use Sensitivity::{Plain, Secret};

fn name(text: &str) -> VarName {
    text.parse().expect("a valid variable name")
}

/// The defaults, each a name and a template, in list order.
fn defaults(entries: &[(&str, &str)]) -> DefaultVars {
    DefaultVars::new(
        entries
            .iter()
            .map(|&(text, template)| VarAssignment {
                name: text.parse().expect("a settable variable name"),
                value: Template::new(template),
            })
            .collect(),
    )
    .expect("no two entries name the same variable")
}

fn value_of(vars: &Vars, text: &str) -> Option<Value> {
    vars.get(&name(text)).map(|var| var.value().clone())
}

fn source(vars: &Vars, text: &str) -> Source {
    vars.get(&name(text))
        .expect("a set variable")
        .source()
        .clone()
}

/// Variables as the other sources leave them: a plain fact, a secret prompt
/// answer, an empty lookup match, and a list from a rule.
fn gathered() -> Vars {
    let mut vars = Vars::new();
    vars.set(name("Make"), "Contoso", Plain, SetSource::Fact)
        .unwrap();
    vars.set(name("AdminPassword"), "Hunter2!", Secret, SetSource::Prompt)
        .unwrap();
    vars.set(
        name("OSDComputerName"),
        "",
        Plain,
        SetSource::Lookup(Resolver::PreStaged),
    )
    .unwrap();
    vars.set(
        name("Applications"),
        vec!["7-Zip".to_owned(), "Notepad++".to_owned()],
        Plain,
        SetSource::Rule,
    )
    .unwrap();
    vars
}

/// Applies `defaults` to `vars`, and checks that a failure leaves `vars` as
/// they were.
fn apply(defaults: &DefaultVars, vars: &mut Vars) -> Result<(), ApplyDefaultError> {
    let before = vars.clone();
    let result = defaults.apply(vars);
    if result.is_err() {
        assert_eq!(*vars, before, "a failed call changes no variable");
    }
    result
}

#[test]
fn the_entries_apply_in_list_order() {
    let mut vars = gathered();

    apply(
        &defaults(&[
            ("TimeZone", "UTC"),
            ("OSDComputerName", "%Make%-%TimeZone%"),
            ("Label", "%OSDComputerName% at 100%%"),
        ]),
        &mut vars,
    )
    .unwrap();

    assert_eq!(value_of(&vars, "TimeZone"), Some("UTC".into()));
    assert_eq!(
        value_of(&vars, "OSDComputerName"),
        Some("Contoso-UTC".into())
    );
    assert_eq!(value_of(&vars, "Label"), Some("Contoso-UTC at 100%".into()));
}

#[test]
fn a_template_cannot_read_a_variable_that_a_later_entry_fills() {
    let mut vars = gathered();

    let error = apply(
        &defaults(&[("OSDComputerName", "%TimeZone%"), ("TimeZone", "UTC")]),
        &mut vars,
    )
    .unwrap_err();

    assert_eq!(
        error,
        ApplyDefaultError {
            index: 0,
            kind: ApplyDefaultErrorKind::Undefined {
                name: "TimeZone".to_owned()
            },
        }
    );
}

#[test]
fn a_default_fills_an_empty_value_and_keeps_a_set_one() {
    let mut vars = gathered();

    apply(
        &defaults(&[("OSDComputerName", "PC-%Make%"), ("Make", "Fabrikam")]),
        &mut vars,
    )
    .unwrap();

    assert_eq!(
        value_of(&vars, "OSDComputerName"),
        Some("PC-Contoso".into())
    );
    assert_eq!(source(&vars, "OSDComputerName"), Source::SequenceDefault);
    assert_eq!(value_of(&vars, "Make"), Some("Contoso".into()));
    assert_eq!(source(&vars, "Make"), Source::Fact);
}

#[test]
fn each_variable_that_a_default_fills_records_the_sequence_default() {
    let mut vars = gathered();

    apply(
        &defaults(&[
            ("TimeZone", "UTC"),
            ("osdcomputername", "PC"),
            ("AdminPassword", "Default1!"),
        ]),
        &mut vars,
    )
    .unwrap();

    assert_eq!(source(&vars, "TimeZone"), Source::SequenceDefault);
    assert_eq!(source(&vars, "OSDComputerName"), Source::SequenceDefault);
    assert_eq!(source(&vars, "AdminPassword"), Source::Prompt);
    assert_eq!(source(&vars, "Make"), Source::Fact);
    assert_eq!(source(&vars, "Applications"), Source::Rule);
}

#[test]
fn no_defaults_change_nothing() {
    let mut vars = gathered();

    apply(&DefaultVars::default(), &mut vars).unwrap();

    assert_eq!(vars, gathered());
}

/// Each bad template, with the kind of error it gives.
fn bad_templates() -> Vec<(&'static str, ApplyDefaultErrorKind)> {
    vec![
        (
            "%Missing%",
            ApplyDefaultErrorKind::Undefined {
                name: "Missing".to_owned(),
            },
        ),
        ("50%", ApplyDefaultErrorKind::Unterminated { offset: 2 }),
        (
            "%Applications%",
            ApplyDefaultErrorKind::List {
                name: name("Applications"),
            },
        ),
    ]
}

#[test]
fn a_bad_template_fails_the_whole_call() {
    for (template, kind) in bad_templates() {
        let mut vars = gathered();

        // The first entry would fill `TimeZone`, and the failed call undoes it.
        let error = apply(
            &defaults(&[("TimeZone", "UTC"), ("Unset", template)]),
            &mut vars,
        )
        .unwrap_err();

        assert_eq!(error, ApplyDefaultError { index: 1, kind }, "{template}");
        assert_eq!(vars.get(&name("TimeZone")), None, "{template}");
    }
}

#[test]
fn a_bad_template_fails_also_when_its_variable_is_set() {
    for (template, kind) in bad_templates() {
        let mut vars = gathered();

        let error = apply(
            &defaults(&[("TimeZone", "UTC"), ("Make", template)]),
            &mut vars,
        )
        .unwrap_err();

        assert_eq!(error, ApplyDefaultError { index: 1, kind }, "{template}");
        assert_eq!(value_of(&vars, "Make"), Some("Contoso".into()));
    }
}

#[test]
fn an_empty_list_counts_as_unset_but_still_cannot_be_substituted() {
    let mut vars = Vars::new();
    vars.set(name("Apps"), Vec::<String>::new(), Plain, SetSource::Rule)
        .unwrap();

    let error = apply(&defaults(&[("Label", "%Apps%")]), &mut vars).unwrap_err();

    assert_eq!(
        error.kind,
        ApplyDefaultErrorKind::List { name: name("Apps") }
    );
}

#[test]
fn no_name_falls_back_to_a_process_environment() {
    // Each name is one that a Windows or Linux process environment defines.
    for env_name in ["PATH", "SystemRoot", "ProgramFiles(x86)", "TEMP"] {
        let mut vars = Vars::new();
        let template = format!("%{env_name}%");

        let error = apply(&defaults(&[("Label", &template)]), &mut vars).unwrap_err();

        assert_eq!(
            error,
            ApplyDefaultError {
                index: 0,
                kind: ApplyDefaultErrorKind::Undefined {
                    name: env_name.to_owned()
                },
            }
        );
    }
}

#[test]
fn the_error_names_the_entry_and_the_kind() {
    let mut vars = gathered();

    let error = apply(
        &defaults(&[("TimeZone", "UTC"), ("Label", "%Applications%")]),
        &mut vars,
    )
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "default_vars[1]: `%Applications%` names a list, and a list cannot be substituted into text"
    );
}

#[test]
fn the_error_holds_no_value() {
    let values = ["Contoso", "Hunter2!", "7-Zip", "Notepad++", "UTC"];
    // Each entry reads the variables before its error, so a value that leaked
    // into the error would show.
    let cases = [
        "%Make%%AdminPassword%%Missing%",
        "%Make%%AdminPassword%%TimeZone%50%",
        "%Make%%AdminPassword%%Applications%",
    ];
    for template in cases {
        let mut vars = gathered();

        let error = apply(
            &defaults(&[("TimeZone", "UTC"), ("Label", template)]),
            &mut vars,
        )
        .unwrap_err();

        assert_eq!(error.index, 1, "{template}");
        let shown = format!("{error} {error:?}");
        for value in values {
            assert!(!shown.contains(value), "{shown} holds {value}");
        }
    }
}

#[test]
fn a_default_does_not_fill_an_empty_fact() {
    let mut vars = gathered();
    vars.set(name("HypervisorVendor"), "", Plain, SetSource::Fact)
        .unwrap();

    apply(&defaults(&[("HypervisorVendor", "None")]), &mut vars).unwrap();

    assert_eq!(value_of(&vars, "HypervisorVendor"), Some("".into()));
    assert_eq!(source(&vars, "HypervisorVendor"), Source::Fact);
}

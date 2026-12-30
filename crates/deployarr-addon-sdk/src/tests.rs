//! The exports of a component, called on the host target.

use std::cell::Cell;

use deployarr_core::action::Action;
use deployarr_core::addon::KindId;
use deployarr_core::lookup::{IdentityKind, LookupInput};
use deployarr_core::sequence::{Node, Step};
use deployarr_core::store::Sensitivity;
use serde_json::{Value, json};

use crate::bindings::deployarr::types::types as wire;
use crate::bindings::exports::deployarr::addon::{
    actions, describe, events, importer, jobs_handler, migrate, resolver, steps,
};
use crate::component::{Component, Declarations, Declared};
use crate::{
    ActionOutput, AddOn, Assignment, CallContext, ConfigScope, Diagnostic, Draft, Error, Event,
    ExpandContext, JobFailure, MarkedAssignment, Match, Outcome, Severity,
};

const DECLARATIONS: Declarations = Declarations {
    id: "acme.recorder",
    resolvers: &[("by-serial", None), ("by-number", Some("order-number"))],
    steps: &["known"],
    join_kinds: &["directory"],
    events: &["deployment.finished"],
    jobs: &["known"],
    actions: &["known"],
    importers: &["known"],
};

const NODE: &str = "e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21";

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
}

/// Counts the calls that reach the author's code.
struct Recorder;

impl Declared for Recorder {
    const DECLARATIONS: Declarations = DECLARATIONS;
}

fn count() {
    CALLS.set(CALLS.get() + 1);
}

fn variable() -> MarkedAssignment {
    MarkedAssignment {
        name: "OrderNumber".parse().expect("a variable name"),
        value: "42".into(),
        sensitivity: Sensitivity::Secret,
    }
}

impl AddOn for Recorder {
    fn resolve(_: &KindId, input: &LookupInput) -> Result<Outcome, Error> {
        count();
        let matched_on = match input {
            LookupInput::Identity(identity) => {
                assert_eq!(identity.facts()[0].value, "PF3XYZ12");
                Some(identity.facts()[0].kind)
            }
            LookupInput::Prompt(answers) => {
                assert_eq!(answers.prompt().to_string(), "acme.recorder order-number");
                assert_eq!(answers.answers()["order_no"], "42");
                None
            }
        };
        Ok(Outcome::Matched(Match {
            task_sequence: "W11-STD".parse().expect("a task sequence ID"),
            variables: vec![variable()],
            matched_on,
        }))
    }

    fn expand(_: &KindId, config: &Value, _: &ExpandContext) -> Result<Vec<Step<Action>>, Error> {
        count();
        let step = serde_json::from_value(config.clone())
            .map_err(|error| Error::Failed(error.to_string()))?;
        Ok(vec![step])
    }

    fn call(
        _: &KindId,
        _: &Value,
        _: &[Assignment],
        _: &CallContext,
    ) -> Result<Vec<MarkedAssignment>, Error> {
        count();
        Ok(vec![variable()])
    }

    fn handle(_: &Event) -> Result<(), Error> {
        count();
        Err(Error::Rejected(vec![Diagnostic {
            severity: Severity::Info,
            path: "/a".to_owned(),
            message: "b".to_owned(),
        }]))
    }

    fn run_job(_: &KindId, _: &Value, _: u32) -> Result<(), JobFailure> {
        count();
        Err(JobFailure::Retry("later".to_owned()))
    }

    fn run_action(_: &KindId, _: &Value, by: &str) -> Result<ActionOutput, Error> {
        count();
        Ok(ActionOutput::Message(by.to_owned()))
    }

    fn import(_: &KindId, _: &str, _: &[u8]) -> Result<Draft, Error> {
        count();
        Err(Error::Failed("no draft".to_owned()))
    }

    fn migrate_config(scope: &ConfigScope, _: u32, _: Value) -> Result<Value, Error> {
        count();
        Ok(json!(format!("{scope:?}")))
    }
}

/// An add-on that keeps every default body.
struct Defaults;

impl Declared for Defaults {
    const DECLARATIONS: Declarations = DECLARATIONS;
}

impl AddOn for Defaults {}

/// What each export that takes a kind answers, by export. A migration scope
/// takes the kind of a step and of a join profile.
fn call_all<A: AddOn + Declared>(kind: &str) -> Vec<(&'static str, Result<(), String>)> {
    type C<A> = Component<A>;
    let empty = || "{}".to_owned();
    let kind = || kind.to_owned();
    let answer = |result: Result<(), wire::ExportError>| result.map_err(|e| format!("{e:?}"));
    let config = |scope: String| <C<A> as migrate::Guest>::config(scope, 1, empty()).map(drop);
    let expand = steps::ExpandContext {
        run_in: steps::RunIn::Either,
        variables: Vec::new(),
    };
    let call = steps::CallContext {
        deployment: NODE.to_owned(),
        node: NODE.to_owned(),
        attempt: 1,
    };
    let event = events::Event {
        id: "1".to_owned(),
        kind: kind(),
        schema_version: 1,
        at: "2026-01-31T08:00:00Z".to_owned(),
        deployment: None,
        payload: empty(),
    };
    vec![
        (
            "resolve",
            answer(<C<A> as resolver::Guest>::resolve(kind(), serial()).map(drop)),
        ),
        (
            "expand",
            answer(<C<A> as steps::Guest>::expand(kind(), empty(), expand).map(drop)),
        ),
        (
            "call",
            answer(<C<A> as steps::Guest>::call(kind(), empty(), Vec::new(), call).map(drop)),
        ),
        ("handle", answer(<C<A> as events::Guest>::handle(event))),
        (
            "run_job",
            <C<A> as jobs_handler::Guest>::run(kind(), empty(), 1).map_err(|e| format!("{e:?}")),
        ),
        (
            "run_action",
            answer(<C<A> as actions::Guest>::run(kind(), empty(), String::new()).map(drop)),
        ),
        (
            "import",
            answer(<C<A> as importer::Guest>::import(kind(), String::new(), Vec::new()).map(drop)),
        ),
        ("migrate_config", answer(config(format!("step:{}", kind())))),
        ("migrate_config", answer(config(format!("join:{}", kind())))),
        ("migrate_config", answer(config(kind()))),
    ]
}

fn serial() -> resolver::Input {
    resolver::Input::Identity(vec![resolver::IdentityFact {
        kind: resolver::IdentityKind::SystemSerial,
        value: "PF3XYZ12".to_owned(),
    }])
}

#[test]
fn a_kind_that_the_manifest_lacks_never_reaches_the_author() {
    // `Known` differs in case, and `` and `a b` are no kind IDs at all.
    for kind in ["unknown", "Known", "", "a b"] {
        for (export, answer) in call_all::<Recorder>(kind) {
            let error = answer.expect_err(export);
            assert!(error.contains("UnknownKind"), "{export} {kind:?}: {error}");
        }
    }
    assert_eq!(CALLS.get(), 0);

    // The counter does see a call for a kind that the manifest declares.
    let answer = <Component<Recorder> as actions::Guest>::run(
        "known".to_owned(),
        "{}".to_owned(),
        "admin".to_owned(),
    );
    assert!(matches!(answer, Ok(actions::Output::Message(by)) if by == "admin"));
    assert_eq!(CALLS.get(), 1);
}

#[test]
fn a_default_body_says_which_function_is_missing() {
    let declared = [
        ("by-serial", "resolve"),
        ("known", "expand"),
        ("known", "call"),
        ("deployment.finished", "handle"),
        ("known", "run_job"),
        ("known", "run_action"),
        ("known", "import"),
        ("known", "migrate_config"),
        ("directory", "migrate_config"),
        ("settings", "migrate_config"),
    ];
    for (index, (kind, export)) in declared.into_iter().enumerate() {
        let (called, answer) = call_all::<Defaults>(kind).swap_remove(index);
        assert_eq!(called, export);
        let error = answer.expect_err(export);
        assert!(
            error.contains(&format!("the add-on does not implement `{export}`")),
            "{error}"
        );
    }
    let error = <Component<Defaults> as migrate::Guest>::data(1).expect_err("no body");
    assert_eq!(error, "the add-on does not implement `migrate_data`");
}

#[test]
fn describe_leaves_out_the_join_kinds() {
    let kinds = <Component<Recorder> as describe::Guest>::describe();
    assert_eq!(kinds.resolvers, ["by-serial", "by-number"]);
    let lists = [
        kinds.steps,
        kinds.events,
        kinds.jobs,
        kinds.actions,
        kinds.importers,
    ];
    assert!(!lists.concat().contains(&"directory".to_owned()));
}

#[test]
fn a_resolver_gets_the_input_that_it_declares() {
    let resolve = |resolver: &str, input| {
        <Component<Recorder> as resolver::Guest>::resolve(resolver.to_owned(), input)
    };
    let number = || resolver::Input::Prompt(vec![("order_no".to_owned(), "42".to_owned())]);
    for (resolver, input, matched_on) in [
        ("by-serial", serial(), Some(IdentityKind::SystemSerial)),
        ("by-number", number(), None),
    ] {
        let Ok(resolver::Outcome::Matched(found)) = resolve(resolver, input) else {
            panic!("{resolver} matches");
        };
        assert_eq!(found.task_sequence, "W11-STD");
        assert_eq!(found.matched_on.is_some(), matched_on.is_some());
        let [variable] = &found.variables[..] else {
            panic!("one variable");
        };
        assert_eq!(variable.name, "OrderNumber");
        assert!(matches!(variable.sensitivity, wire::Sensitivity::Secret));
    }
    for (resolver, input) in [("by-serial", number()), ("by-number", serial())] {
        assert!(matches!(
            resolve(resolver, input),
            Err(wire::ExportError::Failed(_))
        ));
    }
}

#[test]
fn an_expansion_is_a_list_of_step_nodes() {
    let step = json!({
        "meta": {
            "id": NODE,
            "name": "Set",
            "enabled": true,
            "continue_on_error": false,
            "condition": null,
        },
        "run_in": "full_os",
        "action": {"set_variable": {"name": "A", "value": "b"}},
    });
    let answer = <Component<Recorder> as steps::Guest>::expand(
        "known".to_owned(),
        step.to_string(),
        steps::ExpandContext {
            run_in: steps::RunIn::FullOs,
            variables: Vec::new(),
        },
    )
    .expect("the step expands");
    let nodes: Vec<Node<Action>> = serde_json::from_str(&answer).expect("step nodes");
    assert!(matches!(&nodes[..], [Node::Step(step)] if step.meta.name == "Set"));
}

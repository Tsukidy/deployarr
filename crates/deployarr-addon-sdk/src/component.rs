//! The component's exports. Each one refuses a kind that the manifest lacks,
//! converts between the generated types and the types of [`AddOn`], and calls
//! the author's function.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use deployarr_core::action::Action;
use deployarr_core::addon::{AddOnRef, KindId};
use deployarr_core::lookup::{
    IdentityFact, IdentityKind, LookupInput, PromptAnswers, UsableIdentity,
};
use deployarr_core::sequence::{Node, RunIn};
use deployarr_core::store::{Sensitivity, Value as VarValue};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::add_on::{
    ActionOutput, AddOn, Assignment, CallContext, ConfigScope, Diagnostic, Error, Event,
    ExpandContext, JobFailure, MarkedAssignment, Outcome, Severity,
};
use crate::bindings::deployarr::types::types as wire;
use crate::bindings::exports::deployarr::addon::{
    actions, describe, events, importer, jobs_handler, migrate, resolver, steps,
};

/// What the manifest of an add-on declares. `export!` generates it.
pub struct Declarations {
    pub id: &'static str,
    /// Each resolver, and the prompt that it reads.
    pub resolvers: &'static [(&'static str, Option<&'static str>)],
    pub steps: &'static [&'static str],
    /// `describe` leaves these out, because a join kind adds no export. The
    /// scope of `migrate.config` can name one.
    pub join_kinds: &'static [&'static str],
    pub events: &'static [&'static str],
    pub jobs: &'static [&'static str],
    pub actions: &'static [&'static str],
    pub importers: &'static [&'static str],
}

pub trait Declared {
    const DECLARATIONS: Declarations;
}

/// Uses the author's type in a host build, which has no exports. The type then
/// needs its [`AddOn`] implementation there too, and is no dead code.
pub const fn check<A: AddOn + Declared>() {}

/// The component of an add-on.
pub struct Component<A>(PhantomData<A>);

impl<A: Declared> describe::Guest for Component<A> {
    fn describe() -> describe::Kinds {
        let declared = &A::DECLARATIONS;
        let owned = |kinds: &[&str]| kinds.iter().map(|&kind| kind.to_owned()).collect();
        describe::Kinds {
            resolvers: declared
                .resolvers
                .iter()
                .map(|(id, _)| (*id).to_owned())
                .collect(),
            steps: owned(declared.steps),
            events: owned(declared.events),
            jobs: owned(declared.jobs),
            actions: owned(declared.actions),
            importers: owned(declared.importers),
        }
    }
}

impl<A: AddOn + Declared> resolver::Guest for Component<A> {
    fn resolve(
        resolver: String,
        given: resolver::Input,
    ) -> Result<resolver::Outcome, wire::ExportError> {
        let (_, prompt) = A::DECLARATIONS
            .resolvers
            .iter()
            .find(|(id, _)| *id == resolver)
            .ok_or(wire::ExportError::UnknownKind)?;
        let resolver = parse("resolver", resolver)?;
        let input = match (given, prompt) {
            (resolver::Input::Identity(facts), None) => {
                let facts: Vec<IdentityFact> = facts
                    .into_iter()
                    .map(|fact| IdentityFact {
                        kind: identity_kind(fact.kind),
                        value: fact.value,
                    })
                    .collect();
                UsableIdentity::from_gathered(&facts).map(LookupInput::Identity)
            }
            (resolver::Input::Prompt(answers), Some(prompt)) => {
                let prompt = AddOnRef {
                    addon: parse("add-on ID", A::DECLARATIONS.id.to_owned())?,
                    kind: parse("prompt", (*prompt).to_owned())?,
                };
                let answers: BTreeMap<String, String> = answers.into_iter().collect();
                PromptAnswers::new(prompt, answers).map(LookupInput::Prompt)
            }
            _ => {
                return Err(failed(
                    "the host sent input that the resolver does not declare",
                ));
            }
        }
        .ok_or_else(|| failed("the host sent no usable identity fact and no answer"))?;
        Ok(match A::resolve(&resolver, &input)? {
            Outcome::Matched(found) => resolver::Outcome::Matched(resolver::Matched {
                task_sequence: found.task_sequence.to_string(),
                variables: marked(found.variables),
                matched_on: found.matched_on.map(wire_identity_kind),
            }),
            Outcome::NoMatch(reason) => resolver::Outcome::NoMatch(reason),
        })
    }
}

impl<A: AddOn + Declared> steps::Guest for Component<A> {
    fn expand(
        kind: String,
        config: String,
        ctx: steps::ExpandContext,
    ) -> Result<String, wire::ExportError> {
        let kind = declared(A::DECLARATIONS.steps, kind)?;
        let context = ExpandContext {
            run_in: match ctx.run_in {
                steps::RunIn::WinPe => RunIn::WinPe,
                steps::RunIn::FullOs => RunIn::FullOs,
                steps::RunIn::Either => RunIn::Either,
            },
            variables: assignments(ctx.variables)?,
        };
        let steps = A::expand(&kind, &json(&config)?, &context)?;
        let nodes: Vec<Node<Action>> = steps.into_iter().map(Node::<Action>::Step).collect();
        json_text(&nodes)
    }

    fn call(
        kind: String,
        config: String,
        inputs: Vec<wire::Assignment>,
        ctx: steps::CallContext,
    ) -> Result<Vec<wire::MarkedAssignment>, wire::ExportError> {
        let kind = declared(A::DECLARATIONS.steps, kind)?;
        let context = CallContext {
            deployment: parse("deployment ID", ctx.deployment)?,
            node: parse("node ID", ctx.node)?,
            attempt: ctx.attempt,
        };
        let variables = A::call(&kind, &json(&config)?, &assignments(inputs)?, &context)?;
        Ok(marked(variables))
    }
}

impl<A: AddOn + Declared> events::Guest for Component<A> {
    fn handle(e: events::Event) -> Result<(), wire::ExportError> {
        if !A::DECLARATIONS.events.contains(&e.kind.as_str()) {
            return Err(wire::ExportError::UnknownKind);
        }
        let event = Event {
            id: e.id,
            kind: parse("event kind", e.kind)?,
            schema_version: e.schema_version,
            at: parse("event time", e.at)?,
            deployment: e
                .deployment
                .map(|id| parse("deployment ID", id))
                .transpose()?,
            payload: json(&e.payload)?,
        };
        Ok(A::handle(&event)?)
    }
}

impl<A: AddOn + Declared> jobs_handler::Guest for Component<A> {
    fn run(job: String, payload: String, attempt: u32) -> Result<(), jobs_handler::Failure> {
        let job =
            declared(A::DECLARATIONS.jobs, job).map_err(|_| jobs_handler::Failure::UnknownKind)?;
        // The payload is the same at the next attempt, so a retry cannot help.
        let payload: Value = serde_json::from_str(&payload)
            .map_err(|error| jobs_handler::Failure::GiveUp(not_json(&error)))?;
        A::run_job(&job, &payload, attempt).map_err(|failure| match failure {
            JobFailure::Retry(reason) => jobs_handler::Failure::Retry(reason),
            JobFailure::GiveUp(reason) => jobs_handler::Failure::GiveUp(reason),
        })
    }
}

impl<A: AddOn + Declared> actions::Guest for Component<A> {
    fn run(
        action: String,
        input: String,
        by: String,
    ) -> Result<actions::Output, wire::ExportError> {
        let action = declared(A::DECLARATIONS.actions, action)?;
        Ok(match A::run_action(&action, &json(&input)?, &by)? {
            ActionOutput::Message(text) => actions::Output::Message(text),
            ActionOutput::Table { columns, rows } => {
                actions::Output::Table(actions::Table { columns, rows })
            }
            ActionOutput::Trace(lines) => actions::Output::Trace(lines),
            ActionOutput::File {
                name,
                media_type,
                body,
            } => actions::Output::File(actions::File {
                name,
                media_type,
                body,
            }),
        })
    }
}

impl<A: AddOn + Declared> importer::Guest for Component<A> {
    fn import(
        importer: String,
        filename: String,
        data: Vec<u8>,
    ) -> Result<importer::Draft, wire::ExportError> {
        let importer = declared(A::DECLARATIONS.importers, importer)?;
        let draft = A::import(&importer, &filename, &data)?;
        Ok(importer::Draft {
            task_sequence: json_text(&draft.task_sequence)?,
            notes: draft
                .notes
                .into_iter()
                .map(|note| importer::Note {
                    node: note.node.0.to_string(),
                    text: note.text,
                })
                .collect(),
        })
    }
}

impl<A: AddOn + Declared> migrate::Guest for Component<A> {
    fn config(scope: String, from: u32, doc: String) -> Result<String, wire::ExportError> {
        let scope = match scope.split_once(':') {
            None if scope == "settings" => ConfigScope::Settings,
            Some(("step", kind)) => {
                ConfigScope::Step(declared(A::DECLARATIONS.steps, kind.to_owned())?)
            }
            Some(("join", kind)) => {
                ConfigScope::Join(declared(A::DECLARATIONS.join_kinds, kind.to_owned())?)
            }
            _ => return Err(wire::ExportError::UnknownKind),
        };
        json_text(&A::migrate_config(&scope, from, json(&doc)?)?)
    }

    fn data(from: u32) -> Result<(), String> {
        A::migrate_data(from)
    }
}

impl From<Error> for wire::ExportError {
    fn from(error: Error) -> Self {
        match error {
            Error::Failed(reason) => Self::Failed(reason),
            Error::Rejected(diagnostics) => {
                Self::Rejected(diagnostics.into_iter().map(Into::into).collect())
            }
        }
    }
}

impl From<Diagnostic> for wire::Diagnostic {
    fn from(diagnostic: Diagnostic) -> Self {
        let Diagnostic {
            severity,
            path,
            message,
        } = diagnostic;
        let severity = match severity {
            Severity::Error => wire::Severity::Error,
            Severity::Warning => wire::Severity::Warning,
            Severity::Info => wire::Severity::Info,
        };
        Self {
            severity,
            path,
            message,
        }
    }
}

/// The kind, when the manifest declares it.
fn declared(kinds: &[&str], kind: String) -> Result<KindId, wire::ExportError> {
    if kinds.contains(&kind.as_str()) {
        parse("kind", kind)
    } else {
        Err(wire::ExportError::UnknownKind)
    }
}

/// Text from the host as the core type that reads it. Each of these types has a
/// JSON form that is one string.
fn parse<T: DeserializeOwned>(what: &str, text: String) -> Result<T, wire::ExportError> {
    serde_json::from_value(Value::String(text))
        .map_err(|error| failed(&format!("the host sent an invalid {what}: {error}")))
}

fn json(text: &str) -> Result<Value, wire::ExportError> {
    serde_json::from_str(text).map_err(|error| failed(&not_json(&error)))
}

fn not_json(error: &serde_json::Error) -> String {
    format!("the host sent a document that is not JSON: {error}")
}

fn json_text<T: Serialize>(value: &T) -> Result<String, wire::ExportError> {
    serde_json::to_string(value)
        .map_err(|error| failed(&format!("the add-on's answer has no JSON form: {error}")))
}

fn failed(reason: &str) -> wire::ExportError {
    wire::ExportError::Failed(reason.to_owned())
}

fn assignments(sent: Vec<wire::Assignment>) -> Result<Vec<Assignment>, wire::ExportError> {
    sent.into_iter()
        .map(|variable| {
            Ok(Assignment {
                name: parse("variable name", variable.name)?,
                value: match variable.value {
                    wire::VarValue::Scalar(text) => VarValue::Scalar(text),
                    wire::VarValue::Items(items) => VarValue::List(items),
                },
            })
        })
        .collect()
}

fn marked(variables: Vec<MarkedAssignment>) -> Vec<wire::MarkedAssignment> {
    variables
        .into_iter()
        .map(|variable| wire::MarkedAssignment {
            name: variable.name.to_string(),
            value: match variable.value {
                VarValue::Scalar(text) => wire::VarValue::Scalar(text),
                VarValue::List(items) => wire::VarValue::Items(items),
            },
            sensitivity: match variable.sensitivity {
                Sensitivity::Plain => wire::Sensitivity::Plain,
                Sensitivity::Secret => wire::Sensitivity::Secret,
            },
        })
        .collect()
}

fn identity_kind(kind: resolver::IdentityKind) -> IdentityKind {
    match kind {
        resolver::IdentityKind::SystemSerial => IdentityKind::SystemSerial,
        resolver::IdentityKind::BaseboardSerial => IdentityKind::BaseboardSerial,
        resolver::IdentityKind::ChassisSerial => IdentityKind::ChassisSerial,
        resolver::IdentityKind::Uuid => IdentityKind::Uuid,
        resolver::IdentityKind::Mac => IdentityKind::Mac,
    }
}

fn wire_identity_kind(kind: IdentityKind) -> resolver::IdentityKind {
    match kind {
        IdentityKind::SystemSerial => resolver::IdentityKind::SystemSerial,
        IdentityKind::BaseboardSerial => resolver::IdentityKind::BaseboardSerial,
        IdentityKind::ChassisSerial => resolver::IdentityKind::ChassisSerial,
        IdentityKind::Uuid => resolver::IdentityKind::Uuid,
        IdentityKind::Mac => resolver::IdentityKind::Mac,
    }
}

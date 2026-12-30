//! The "hello" fixture add-on. It declares one kind of each extension point
//! that `describe` lists, and does the least that each one can do.

use deployarr_addon_sdk::deployarr_core::action::Action;
use deployarr_addon_sdk::deployarr_core::addon::KindId;
use deployarr_addon_sdk::deployarr_core::lookup::LookupInput;
use deployarr_addon_sdk::deployarr_core::sequence::{AuthoredSequence, Step};
use deployarr_addon_sdk::deployarr_core::store::Sensitivity;
use deployarr_addon_sdk::host::log;
use deployarr_addon_sdk::serde_json::{Value, from_value, json};
use deployarr_addon_sdk::{
    ActionOutput, AddOn, Assignment, CallContext, Draft, Error, Event, ExpandContext, JobFailure,
    MarkedAssignment, Outcome,
};

struct Hello;

deployarr_addon_sdk::export!(Hello);

impl AddOn for Hello {
    fn resolve(_: &KindId, _: &LookupInput) -> Result<Outcome, Error> {
        Ok(Outcome::NoMatch("hello matches no PC".to_owned()))
    }

    fn expand(
        _: &KindId,
        config: &Value,
        context: &ExpandContext,
    ) -> Result<Vec<Step<Action>>, Error> {
        let step = json!({
            "meta": {
                "id": "00000000-0000-0000-0000-000000000001",
                "name": "Set Greeting",
                "enabled": true,
                "continue_on_error": false,
                "condition": null,
            },
            "run_in": context.run_in,
            "action": {"set_variable": {"name": "Greeting", "value": greeting(config)}},
        });
        let step = from_value(step).map_err(|error| Error::Failed(error.to_string()))?;
        Ok(vec![step])
    }

    fn call(
        _: &KindId,
        config: &Value,
        _: &[Assignment],
        _: &CallContext,
    ) -> Result<Vec<MarkedAssignment>, Error> {
        Ok(vec![MarkedAssignment {
            name: "Greeting".parse().expect("a variable name"),
            value: greeting(config).into(),
            sensitivity: Sensitivity::Plain,
        }])
    }

    fn handle(event: &Event) -> Result<(), Error> {
        log::write(log::Level::Info, &format!("hello, {}", event.kind));
        Ok(())
    }

    fn run_job(_: &KindId, _: &Value, _: u32) -> Result<(), JobFailure> {
        Ok(())
    }

    fn run_action(_: &KindId, input: &Value, _: &str) -> Result<ActionOutput, Error> {
        Ok(ActionOutput::Message(greeting(input)))
    }

    fn import(_: &KindId, _: &str, _: &[u8]) -> Result<Draft, Error> {
        let sequence = json!({
            "schema_version": 1,
            "id": "HELLO",
            "version": 1,
            "name": "Hello",
            "default_vars": [],
            "root": {
                "meta": {
                    "id": "00000000-0000-0000-0000-000000000002",
                    "name": "Hello",
                    "enabled": true,
                    "continue_on_error": false,
                    "condition": null,
                },
                "children": [],
            },
        });
        let task_sequence = AuthoredSequence::from_json(&sequence.to_string())
            .map_err(|error| Error::Failed(error.to_string()))?;
        Ok(Draft {
            task_sequence,
            notes: Vec::new(),
        })
    }
}

fn greeting(form: &Value) -> String {
    format!("hello, {}", form["name"].as_str().unwrap_or("nobody"))
}

#[cfg(test)]
mod tests {
    use deployarr_addon_sdk::__private::Component;
    use deployarr_addon_sdk::__private::exports::deployarr::addon::describe;
    use deployarr_addon_sdk::deployarr_core::manifest::Manifest;

    use super::*;

    #[test]
    fn describe_lists_the_kinds_of_the_manifest() {
        let manifest: Manifest =
            toml::from_str(include_str!("../addon.toml")).expect("the manifest parses");
        let kinds = <Component<Hello> as describe::Guest>::describe();
        let ids = |ids: Vec<&KindId>| ids.iter().map(ToString::to_string).collect::<Vec<_>>();
        let events: Vec<String> = manifest.events.iter().map(ToString::to_string).collect();
        assert_eq!(kinds.resolvers, ids(manifest.resolvers.keys().collect()));
        assert_eq!(kinds.steps, ids(manifest.step_kinds.keys().collect()));
        assert_eq!(kinds.events, events);
        assert_eq!(kinds.jobs, ids(manifest.jobs.iter().collect()));
        assert_eq!(kinds.actions, ids(manifest.actions.keys().collect()));
        assert_eq!(kinds.importers, ids(manifest.importers.keys().collect()));
        // The manifest declares one of each, so no list above is empty.
        let describe::Kinds {
            resolvers,
            steps,
            events,
            jobs,
            actions,
            importers,
        } = kinds;
        for list in [resolvers, steps, events, jobs, actions, importers] {
            assert_eq!(list.len(), 1);
        }
    }
}

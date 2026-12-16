//! The save format of `Program` and `Vars`, which the engine saves with the
//! rest of the run state.

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::image::{ImageFacts, Images, InstallationType};
use deployarr_core::lookup::Resolver;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::Program;
use deployarr_core::sequence::{AuthoredSequence, NodeId};
use deployarr_core::store::{Sensitivity, SetSource, Value, Vars};
use deployarr_core::variable::VarName;
use serde_json::json;
use uuid::Uuid;

use Sensitivity::{Plain, Secret};

const SAMPLE: &str = include_str!("data/windows-11-pro.json");

fn name(text: &str) -> VarName {
    text.parse().expect("a valid variable name")
}

/// The sample, planned. It holds every condition and every action that
/// `deployarr-core` implements but the ones that come from add-ons.
fn sample_program() -> Program {
    let sequence = AuthoredSequence::from_json(SAMPLE).expect("the sample parses");
    let images = Images::from([(
        "win11-24h2-pro-x64".parse().expect("a valid image name"),
        ImageFacts {
            installation_type: InstallationType::Client,
            build: 26100,
        },
    )]);
    plan(
        &sequence,
        &Expansions::new(),
        &images,
        &ReadinessDefaults::default(),
    )
    .unwrap_or_else(|errors| panic!("{errors}"))
}

fn load_program(saved: serde_json::Value) -> Result<Program, String> {
    serde_json::from_value(saved).map_err(|error| error.to_string())
}

fn round_trip(vars: &Vars) -> Vars {
    let saved = serde_json::to_string(vars).expect("the store saves");
    serde_json::from_str(&saved).expect("the saved store loads")
}

#[test]
fn a_saved_program_loads_back_equal() {
    let program = sample_program();

    let saved = serde_json::to_string(&program).expect("the program saves");
    let loaded: Program = serde_json::from_str(&saved).expect("the saved program loads");

    assert_eq!(loaded, program);
}

#[test]
fn a_saved_program_names_its_sequence_and_lists_its_instructions() {
    let saved = serde_json::to_value(sample_program()).expect("the program saves");

    assert_eq!(saved["sequence_id"], json!("W11-PRO-STD"));
    assert_eq!(saved["sequence_version"], json!(7));
    // The root group runs to the end, past the last of the 19 instructions.
    assert_eq!(saved["instrs"][0]["enter"]["skip_to"], json!(19));
    assert_eq!(
        saved["instrs"][0]["enter"]["on_error"],
        json!("fail_deployment")
    );
    assert_eq!(saved["instrs"][8]["exec"]["on_error"], json!("continue"));
}

#[test]
fn a_program_with_a_backward_jump_fails_to_load() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    // "Finish in Windows" starts at 10 and skips to 19.
    assert_eq!(saved["instrs"][10]["enter"]["skip_to"], json!(19));
    saved["instrs"][10]["enter"]["skip_to"] = json!(4);

    let error = load_program(saved).expect_err("a backward jump fails to load");

    assert!(
        error.contains("instruction 10 jumps to 4"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_program_with_a_jump_to_its_own_instruction_fails_to_load() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    saved["instrs"][3]["exec"]["on_error"] = json!({ "jump_to": 3 });

    let error = load_program(saved).expect_err("a jump that stays put fails to load");

    assert!(
        error.contains("instruction 3 jumps to 3"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_program_with_a_jump_past_the_end_fails_to_load() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    saved["instrs"][0]["enter"]["on_error"] = json!({ "jump_to": 20 });

    let error = load_program(saved).expect_err("a jump past the end fails to load");

    assert!(
        error.contains("instruction 0 jumps to 20"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_program_with_forward_jumps_up_to_the_end_loads() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    saved["instrs"][3]["exec"]["on_error"] = json!({ "jump_to": 4 });
    saved["instrs"][10]["enter"]["on_error"] = json!({ "jump_to": 19 });

    load_program(saved).expect("forward jumps load");
}

#[test]
fn a_program_with_a_group_that_continues_on_error_fails_to_load() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    assert_eq!(
        saved["instrs"][10]["enter"]["on_error"],
        json!("fail_deployment")
    );
    saved["instrs"][10]["enter"]["on_error"] = json!("continue");

    let error = load_program(saved).expect_err("a group that continues fails to load");

    assert!(
        error.contains("instruction 10 starts a group whose on_error is continue"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_program_with_a_step_that_continues_on_error_loads() {
    let mut saved = serde_json::to_value(sample_program()).expect("the program saves");
    assert_eq!(
        saved["instrs"][3]["exec"]["on_error"],
        json!("fail_deployment")
    );
    saved["instrs"][3]["exec"]["on_error"] = json!("continue");

    load_program(saved).expect("a step that continues loads");
}

#[test]
fn a_loaded_store_masks_a_secret_and_every_value_it_held_before() {
    let mut vars = Vars::new();
    vars.set(name("AdminPassword"), "Hunter2!", Secret, SetSource::Prompt)
        .unwrap();
    vars.set(
        name("AdminPassword"),
        "Correct-Horse",
        Plain,
        SetSource::Rule,
    )
    .unwrap();
    let text = "old=Hunter2! new=Correct-Horse";
    let before = vars.redactor().redact(text).into_owned();
    assert_eq!(before, "old=████████ new=████████");

    let loaded = round_trip(&vars);

    assert_eq!(loaded, vars);
    assert_eq!(loaded.redactor().redact(text), before);
}

#[test]
fn a_loaded_store_keeps_each_value_secret_flag_and_source() {
    let step = NodeId(Uuid::from_u128(0x5e7));
    let mut vars = Vars::new();
    vars.set(name("Make"), "Contoso", Plain, SetSource::Fact)
        .unwrap();
    vars.set(
        name("ProductKeys"),
        vec!["AAAAA-11111".to_owned(), "BBBBB-22222".to_owned()],
        Secret,
        SetSource::Lookup(Resolver::PreStaged),
    )
    .unwrap();
    vars.set(
        name("OSDComputerName"),
        "PC-01",
        Plain,
        SetSource::Step(step),
    )
    .unwrap();
    vars.set(name("Applications"), Vec::new(), Plain, SetSource::Rule)
        .unwrap();
    vars.apply_default(name("TimeZone"), "UTC").unwrap();
    vars.set_by_agent(name("_JoinToken"), "tok-9f8e", Secret);

    let loaded = round_trip(&vars);

    assert_eq!(loaded, vars);
    let saved: Vec<_> = vars.iter().collect();
    let restored: Vec<_> = loaded.iter().collect();
    assert_eq!(restored, saved);
    let keys = loaded.get(&name("productkeys")).expect("a loaded variable");
    assert!(keys.is_secret());
    assert_eq!(
        keys.value(),
        &Value::List(vec!["AAAAA-11111".to_owned(), "BBBBB-22222".to_owned()])
    );
    assert_eq!(
        loaded.redactor().redact("AAAAA-11111 tok-9f8e Contoso"),
        "████████ ████████ Contoso"
    );
}

#[test]
fn a_saved_store_writes_each_variable_and_the_retired_secrets() {
    let mut vars = Vars::new();
    vars.set(name("AdminPassword"), "Hunter2!", Secret, SetSource::Prompt)
        .unwrap();
    vars.set(name("AdminPassword"), "", Plain, SetSource::Rule)
        .unwrap();

    let saved = serde_json::to_value(&vars).expect("the store saves");

    assert_eq!(
        saved,
        json!({
            "vars": [{
                "name": "AdminPassword",
                "value": { "scalar": "" },
                "sensitivity": "secret",
                "source": "rule",
            }],
            "retired_secrets": ["Hunter2!"],
        })
    );
}

#[test]
fn a_store_with_two_variables_of_one_name_fails_to_load() {
    let var = |name: &str| {
        json!({
            "name": name,
            "value": { "scalar": "x" },
            "sensitivity": "plain",
            "source": "rule",
        })
    };
    let saved = json!({ "vars": [var("Make"), var("MAKE")], "retired_secrets": [] });

    let error = serde_json::from_value::<Vars>(saved).expect_err("a repeated name fails");

    assert!(
        error.to_string().contains("two variables named `MAKE`"),
        "unexpected error: {error}"
    );
}

#[test]
fn a_store_with_an_empty_retired_secret_fails_to_load() {
    let saved = json!({ "vars": [], "retired_secrets": ["kept", ""] });

    let error = serde_json::from_value::<Vars>(saved).expect_err("an empty secret fails");

    assert!(
        error.to_string().contains("retired secret 1 is empty"),
        "unexpected error: {error}"
    );
}

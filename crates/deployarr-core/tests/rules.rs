//! The rules that both `validate` and `plan` check, run through both on
//! sequences with no add-on step and no join slot, and the program that `plan`
//! builds.

use deployarr_core::action::{
    Action, BuiltinAction, CheckMode, DiskCheck, MemoryCheck, ProcessorCheck, ReadinessCheck,
    ReadinessChecks, ReadinessDefaults,
};
use deployarr_core::catalog::Catalog;
use deployarr_core::image::{
    ImageFacts, ImageKind, Images, InstallationType, ServerImage, kept_images,
};
use deployarr_core::plan::{
    Expansions, NodePath, PlanCheck, PlanErrors, PlanIssue, Rule, SaveCheck, SaveIssue, plan,
    validate,
};
use deployarr_core::program::OnError::{Continue, FailDeployment};
use deployarr_core::program::{Instr, OnError, Pc, Program};
use deployarr_core::sequence::{AuthoredSequence, Group, Node, NodeId, RunIn, Step};
use serde_json::{Value, json};

use self::Shape::{Enter, Exec};

const SAMPLE: &str = include_str!("data/windows-11-pro.json");

// Builders for small sequences. Node `n` has the ID that ends in `n`, written
// in hex, and the root is node 1.

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn id(n: u32) -> NodeId {
    serde_json::from_value(json!(id_text(n))).expect("a valid node ID")
}

fn meta(n: u32) -> Value {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

fn step(n: u32, run_in: &str, action: Value) -> Value {
    json!({ "step": { "meta": meta(n), "run_in": run_in, "action": action } })
}

fn group(n: u32, children: Vec<Value>) -> Value {
    json!({ "group": { "meta": meta(n), "children": children } })
}

fn root(children: Vec<Value>) -> Value {
    json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 3,
        "name": "Test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": children },
    })
}

/// Sets one field of a node's `meta`. `node` is a node or a whole sequence,
/// whose root then gets the field.
fn with(mut node: Value, field: &str, value: Value) -> Value {
    let meta = if node.get("root").is_some() {
        &mut node["root"]["meta"]
    } else if node.get("step").is_some() {
        &mut node["step"]["meta"]
    } else {
        &mut node["group"]["meta"]
    };
    meta[field] = value;
    node
}

fn disabled(node: Value) -> Value {
    with(node, "enabled", json!(false))
}

fn continue_on_error(node: Value) -> Value {
    with(node, "continue_on_error", json!(true))
}

fn when(node: Value, condition: Value) -> Value {
    with(node, "condition", condition)
}

fn command() -> Value {
    json!({ "run_command": { "command": "cmd /c exit 0" } })
}

fn partition() -> Value {
    json!({ "partition_disk": { "layout": "uefi-gpt" } })
}

fn apply_image() -> Value {
    json!({ "apply_os_image": { "image": "win11-24h2-pro-x64" } })
}

fn restart() -> Value {
    json!({ "restart": { "into": "installed_os" } })
}

fn drivers() -> Value {
    json!({ "apply_drivers": { "selection": "auto" } })
}

fn unattend() -> Value {
    json!({ "apply_unattend": { "template": "standard" } })
}

fn restart_into_win_pe() -> Value {
    json!({ "restart": { "into": "win_pe" } })
}

fn enable_bitlocker() -> Value {
    json!({ "enable_bitlocker": {} })
}

fn suspend_bitlocker() -> Value {
    json!({ "suspend_bitlocker": { "restarts": 2 } })
}

fn installed_msi() -> Value {
    json!({ "installed_msi": { "product_code": "23170f69-40c1-2702-2408-000001000000" } })
}

fn wmi() -> Value {
    json!({
        "wmi": {
            "namespace": "root\\cimv2",
            "query": "SELECT * FROM Win32_Battery",
            "ignore_failure": true,
        },
    })
}

fn var_exists() -> Value {
    json!({ "var": { "name": "AssetTag", "test": "exists" } })
}

fn parse(document: &Value) -> AuthoredSequence {
    AuthoredSequence::from_json(&document.to_string()).expect("the document parses")
}

/// The image facts that the documents here use. `apply_image` names the
/// Windows 11 image.
fn images() -> Images {
    let image = |installation_type, build| ImageFacts {
        installation_type,
        build,
    };
    Images::from([
        (
            "win11-24h2-pro-x64".parse().expect("a valid image name"),
            image(InstallationType::Client, 26100),
        ),
        (
            "win10-22h2-pro-x64".parse().expect("a valid image name"),
            image(InstallationType::Client, 19041),
        ),
        (
            "server-2025-core-x64".parse().expect("a valid image name"),
            image(InstallationType::ServerCore, 26100),
        ),
        (
            "server-2025-std-x64".parse().expect("a valid image name"),
            image(InstallationType::Server, 26100),
        ),
    ])
}

/// Plans the document with [`images`] and the shipped readiness defaults, and
/// checks that `validate` agrees with `plan`.
fn plan_and_validate(document: &Value) -> Result<Program, PlanErrors> {
    plan_and_validate_with(document, &ReadinessDefaults::default())
}

/// Plans the document with [`images`] and the readiness defaults, and checks
/// that `validate` agrees with `plan`.
fn plan_and_validate_with(
    document: &Value,
    readiness: &ReadinessDefaults,
) -> Result<Program, PlanErrors> {
    let sequence = parse(document);
    let result = plan(&sequence, &Expansions::new(), &images(), readiness);
    let errors = match &result {
        Ok(_) => &[][..],
        Err(errors) => {
            assert_eq!(errors.unused_expansions(), []);
            errors.issues()
        }
    };
    assert_validate_agrees_with(&sequence, errors, readiness);
    result
}

/// `validate` reports the same rules at the same nodes as `plan`, as errors,
/// for a sequence with no add-on step and no join slot.
#[track_caller]
fn assert_validate_agrees(sequence: &AuthoredSequence, errors: &[PlanIssue]) {
    assert_validate_agrees_with(sequence, errors, &ReadinessDefaults::default());
}

#[track_caller]
fn assert_validate_agrees_with(
    sequence: &AuthoredSequence,
    errors: &[PlanIssue],
    readiness: &ReadinessDefaults,
) {
    let expected: Vec<SaveIssue> = errors
        .iter()
        .map(|error| {
            let PlanCheck::Rule(rule) = &error.check else {
                panic!("expected a rule, found {error}");
            };
            SaveIssue {
                node: error.node,
                path: error.path.clone(),
                check: SaveCheck::Rule(rule.clone()),
            }
        })
        .collect();
    assert_eq!(
        validate(sequence, &Catalog::default(), &images(), readiness),
        expected
    );
}

fn plan_ok(document: &Value) -> Program {
    let program = plan_and_validate(document).unwrap_or_else(|errors| panic!("{errors}"));
    assert_jumps_forward(&program);
    program
}

fn plan_err(document: &Value) -> Vec<PlanIssue> {
    match plan_and_validate(document) {
        Ok(program) => panic!("expected errors, compiled {program:?}"),
        Err(errors) => errors.issues().to_vec(),
    }
}

fn error(n: u32, path: Vec<usize>, rule: Rule) -> PlanIssue {
    PlanIssue {
        node: id(n),
        path: NodePath::from(path),
        check: PlanCheck::Rule(rule),
    }
}

fn run_in(name: &str) -> RunIn {
    serde_json::from_value(json!(name)).expect("a valid run_in")
}

/// Every jump lands after its own instruction and no later than the end. That
/// covers the `skip_to` and the `on_error` of each `Enter`, and no `Enter`
/// holds `Continue`.
fn assert_jumps_forward(program: &Program) {
    for (pc, instr) in program.instrs().iter().enumerate() {
        let (skip_to, on_error) = match instr {
            Instr::Enter {
                skip_to, on_error, ..
            } => {
                assert_ne!(*on_error, Continue, "the Enter at {pc} holds Continue");
                (Some(*skip_to), *on_error)
            }
            Instr::Exec { on_error, .. } => (None, *on_error),
        };
        let on_error = match on_error {
            OnError::JumpTo(target) => Some(target),
            Continue | FailDeployment => None,
        };
        for target in [skip_to, on_error].into_iter().flatten() {
            assert!(
                Pc(pc) < target && target <= program.end(),
                "the jump at {pc} goes to {target:?}"
            );
        }
    }
}

/// An instruction without its condition and action, with each node ID
/// shortened to its last 32 bits.
#[derive(Debug, PartialEq, Eq)]
enum Shape {
    Enter(u32, usize),
    Exec(u32, OnError),
}

fn short(node: NodeId) -> u32 {
    (node.0.as_u128() & 0xffff_ffff) as u32
}

fn shapes(program: &Program) -> Vec<Shape> {
    program
        .instrs()
        .iter()
        .map(|instr| match instr {
            Instr::Enter { node, skip_to, .. } => Shape::Enter(short(*node), skip_to.0),
            Instr::Exec { node, on_error, .. } => Shape::Exec(short(*node), *on_error),
        })
        .collect()
}

fn jump_to(pc: usize) -> OnError {
    OnError::JumpTo(Pc(pc))
}

/// Each `Enter` as its node, shortened like [`short`], and its `on_error`.
fn enters(program: &Program) -> Vec<(u32, OnError)> {
    program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Enter { node, on_error, .. } => Some((short(*node), *on_error)),
            Instr::Exec { .. } => None,
        })
        .collect()
}

/// The `on_error` of the instruction for node `n`.
fn on_error_of(program: &Program, n: u32) -> OnError {
    program
        .instrs()
        .iter()
        .find_map(|instr| match instr {
            Instr::Enter { node, on_error, .. } | Instr::Exec { node, on_error, .. }
                if short(*node) == n =>
            {
                Some(*on_error)
            }
            Instr::Enter { .. } | Instr::Exec { .. } => None,
        })
        .unwrap_or_else(|| panic!("no instruction for node {n:#x}"))
}

/// The steps of the tree in document order, with the disabled ones and the
/// ones inside a disabled group left out.
fn kept_steps<'a>(group: &'a Group<Action>, out: &mut Vec<&'a Step<Action>>) {
    for child in &group.children {
        match child {
            Node::Group(group) if group.meta.enabled => kept_steps(group, out),
            Node::Step(step) if step.meta.enabled => out.push(step),
            Node::Group(_) | Node::Step(_) => {}
        }
    }
}

#[test]
fn the_sample_compiles_to_a_flat_program() {
    let sequence = AuthoredSequence::from_json(SAMPLE).expect("the sample parses");

    let program = plan(
        &sequence,
        &Expansions::new(),
        &images(),
        &ReadinessDefaults::default(),
    )
    .unwrap_or_else(|errors| panic!("{errors}"));

    assert_jumps_forward(&program);
    assert_validate_agrees(&sequence, &[]);
    assert_eq!(program.source().0.as_str(), "W11-PRO-STD");
    assert_eq!(program.source().1, 7);
    // The root, then "Install Windows" with its 8 steps, then "Finish in
    // Windows" with 8 of its 9 steps. Its eighth step, 0x10, is disabled.
    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 19),
            Enter(0x0a, 10),
            Exec(0x02, FailDeployment),
            Exec(0x03, FailDeployment),
            Exec(0x04, FailDeployment),
            Exec(0x05, FailDeployment),
            Exec(0x06, FailDeployment),
            Exec(0x07, FailDeployment),
            Exec(0x08, Continue),
            Exec(0x09, FailDeployment),
            Enter(0x11, 19),
            Exec(0x0b, FailDeployment),
            Exec(0x0c, FailDeployment),
            Exec(0x0d, FailDeployment),
            Exec(0x0e, FailDeployment),
            Exec(0x0f, FailDeployment),
            Exec(0x13, FailDeployment),
            Exec(0x14, FailDeployment),
            Exec(0x12, FailDeployment),
        ]
    );
    assert_eq!(program.end(), Pc(19));

    // Each instruction carries its node's condition, and each step its
    // `run_in` and action.
    let Node::Group(finish) = &sequence.root.children[1] else {
        panic!("the sample's second child is a group");
    };
    let Instr::Enter { condition, .. } = &program.instrs()[10] else {
        panic!("expected Enter at 10");
    };
    assert_eq!(condition, &finish.meta.condition);
    assert!(condition.is_some());

    // The sample holds no add-on step or join slot, so each kept step holds a
    // built-in action. The `check_readiness` step leaves the Secure Boot check
    // unset, and its image is Windows 11, so the program sets it to warn.
    let mut steps = Vec::new();
    kept_steps(&sequence.root, &mut steps);
    let execs: Vec<_> = program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Exec {
                node,
                condition,
                run_in,
                action,
                ..
            } => Some((*node, condition, *run_in, action.clone())),
            Instr::Enter { .. } => None,
        })
        .collect();
    let expected: Vec<_> = steps
        .iter()
        .map(|step| {
            let Action::Builtin(action) = &step.action else {
                panic!("{} holds no built-in action", step.meta.name);
            };
            let mut action = action.clone();
            if let BuiltinAction::CheckReadiness { checks } = &mut action {
                assert_eq!(checks.secure_boot, None);
                checks.secure_boot = Some(CheckMode::Warn);
            }
            (step.meta.id, &step.meta.condition, step.run_in, action)
        })
        .collect();
    assert_eq!(execs, expected);
}

#[test]
fn on_error_jumps_to_the_end_of_the_nearest_group_with_continue_on_error() {
    let document = root(vec![
        continue_on_error(group(
            0x10,
            vec![
                step(0x11, "either", command()),
                group(
                    0x20,
                    vec![
                        step(0x21, "either", command()),
                        continue_on_error(group(
                            0x30,
                            vec![
                                step(0x31, "either", command()),
                                continue_on_error(step(0x32, "either", command())),
                            ],
                        )),
                        step(0x22, "either", command()),
                    ],
                ),
                step(0x12, "either", command()),
            ],
        )),
        step(0x02, "either", command()),
        group(0x40, vec![step(0x41, "either", command())]),
    ]);

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 13),
            Enter(0x10, 10),
            // 0x10 has continue_on_error, so its steps jump to its end.
            Exec(0x11, jump_to(10)),
            Enter(0x20, 9),
            // 0x20 has no continue_on_error, so 0x10 is the nearest.
            Exec(0x21, jump_to(10)),
            Enter(0x30, 8),
            // 0x30 is nearer than 0x10.
            Exec(0x31, jump_to(8)),
            // The step's own continue_on_error wins.
            Exec(0x32, Continue),
            Exec(0x22, jump_to(10)),
            Exec(0x12, jump_to(10)),
            // No enclosing group has continue_on_error.
            Exec(0x02, FailDeployment),
            Enter(0x40, 13),
            Exec(0x41, FailDeployment),
        ]
    );
}

#[test]
fn a_root_with_continue_on_error_catches_failures_at_the_end_of_the_program() {
    let document = continue_on_error(root(vec![
        step(0x02, "either", command()),
        group(0x03, vec![step(0x04, "either", command())]),
    ]));

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 4),
            Exec(0x02, jump_to(4)),
            Enter(0x03, 4),
            Exec(0x04, jump_to(4)),
        ]
    );
    assert_eq!(program.end(), Pc(4));
}

#[test]
fn a_group_whose_condition_fails_to_evaluate_fails_like_a_step_directly_inside_it() {
    let document = root(vec![
        continue_on_error(group(
            0x10,
            vec![
                step(0x11, "either", command()),
                group(
                    0x20,
                    vec![
                        step(0x21, "either", command()),
                        continue_on_error(group(0x30, vec![step(0x31, "either", command())])),
                        group(0x40, vec![step(0x41, "either", command())]),
                    ],
                ),
                step(0x12, "either", command()),
            ],
        )),
        group(0x50, vec![step(0x51, "either", command())]),
        step(0x02, "either", command()),
    ]);

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 13),
            Enter(0x10, 10),
            Exec(0x11, jump_to(10)),
            Enter(0x20, 9),
            Exec(0x21, jump_to(10)),
            Enter(0x30, 7),
            Exec(0x31, jump_to(7)),
            Enter(0x40, 9),
            Exec(0x41, jump_to(10)),
            Exec(0x12, jump_to(10)),
            Enter(0x50, 12),
            Exec(0x51, FailDeployment),
            Exec(0x02, FailDeployment),
        ]
    );
    assert_eq!(
        enters(&program),
        [
            // No enclosing group has continue_on_error.
            (0x01, FailDeployment),
            // A group with continue_on_error jumps to its own skip_to.
            (0x10, jump_to(10)),
            // 0x20 has no continue_on_error, so it passes the failure to 0x10.
            (0x20, jump_to(10)),
            (0x30, jump_to(7)),
            // Two levels up, past 0x20 to 0x10. 0x40 and 0x20 both end at 9.
            (0x40, jump_to(10)),
            (0x50, FailDeployment),
        ]
    );
    // Each group's `Enter` goes where a failed step without continue_on_error
    // directly inside the group goes.
    for (group, step) in [
        (0x01, 0x02),
        (0x10, 0x11),
        (0x20, 0x21),
        (0x30, 0x31),
        (0x40, 0x41),
        (0x50, 0x51),
    ] {
        assert_eq!(
            on_error_of(&program, group),
            on_error_of(&program, step),
            "group {group:#x}"
        );
    }
}

#[test]
fn a_root_whose_condition_fails_to_evaluate_ends_the_program_or_the_deployment() {
    let children = || {
        vec![
            step(0x02, "either", command()),
            group(0x03, vec![step(0x04, "either", command())]),
        ]
    };

    let caught = plan_ok(&continue_on_error(root(children())));
    let failed = plan_ok(&root(children()));

    // With continue_on_error, the root jumps to the end of the program.
    assert_eq!(caught.end(), Pc(4));
    assert_eq!(enters(&caught), [(0x01, jump_to(4)), (0x03, jump_to(4))]);
    // Without it, the deployment fails.
    assert_eq!(
        enters(&failed),
        [(0x01, FailDeployment), (0x03, FailDeployment)]
    );
}

#[test]
fn disabled_nodes_are_dropped_with_everything_inside_them() {
    let document = root(vec![
        disabled(step(0x02, "either", command())),
        continue_on_error(group(
            0x03,
            vec![
                step(0x04, "either", command()),
                disabled(group(
                    0x05,
                    vec![
                        step(0x06, "either", command()),
                        step(0x07, "win_pe", apply_image()),
                    ],
                )),
                step(0x08, "either", command()),
            ],
        )),
        step(0x09, "either", command()),
    ]);

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 5),
            Enter(0x03, 4),
            Exec(0x04, jump_to(4)),
            Exec(0x08, jump_to(4)),
            Exec(0x09, FailDeployment),
        ]
    );
}

#[test]
fn a_disabled_step_is_still_checked_by_itself() {
    let document = root(vec![
        disabled(step(0x02, "full_os", apply_image())),
        disabled(group(
            0x03,
            vec![when(step(0x04, "win_pe", command()), wmi())],
        )),
    ]);

    assert_eq!(
        plan_err(&document),
        [
            error(
                0x02,
                vec![0],
                Rule::RunIn {
                    action: "apply_os_image",
                    run_in: RunIn::FullOs,
                    allowed: &[RunIn::WinPe],
                },
            ),
            error(0x04, vec![1, 0], Rule::FullOsCondition { condition: "wmi" },),
        ]
    );
}

#[test]
fn a_disabled_root_compiles_to_an_empty_program() {
    let document = disabled(root(vec![step(0x02, "either", command())]));

    let program = plan_ok(&document);

    assert_eq!(program.instrs(), []);
    assert_eq!(program.end(), Pc(0));
}

#[test]
fn each_action_allows_only_the_run_in_values_in_its_table() {
    let table: [(&str, Value, &[&str]); 15] = [
        ("partition_disk", partition(), &["win_pe"]),
        ("apply_os_image", apply_image(), &["win_pe"]),
        (
            "apply_drivers",
            json!({ "apply_drivers": { "selection": "auto" } }),
            &["win_pe"],
        ),
        (
            "apply_unattend",
            json!({ "apply_unattend": { "template": "standard" } }),
            &["win_pe"],
        ),
        (
            "check_readiness",
            json!({ "check_readiness": {} }),
            &["win_pe"],
        ),
        (
            "install_applications",
            json!({ "install_applications": { "apps": { "one": "7zip-24.08" } } }),
            &["full_os"],
        ),
        (
            "install_updates",
            json!({ "install_updates": {} }),
            &["full_os"],
        ),
        (
            "verify_drivers",
            json!({ "verify_drivers": { "policy": "warn" } }),
            &["full_os"],
        ),
        (
            "activate_windows",
            json!({ "activate_windows": { "online": true } }),
            &["full_os"],
        ),
        ("enable_bitlocker", enable_bitlocker(), &["full_os"]),
        ("suspend_bitlocker", suspend_bitlocker(), &["full_os"]),
        ("run_command", command(), &["win_pe", "full_os", "either"]),
        (
            "run_powershell",
            json!({ "run_powershell": { "script": "scripts/a.ps1", "args": [] } }),
            &["win_pe", "full_os", "either"],
        ),
        (
            "set_variable",
            json!({ "set_variable": { "name": "OSDComputerName", "value": "PC-1" } }),
            &["win_pe", "full_os", "either"],
        ),
        ("restart", restart(), &["win_pe", "full_os", "either"]),
    ];

    for (name, action, allowed) in table {
        let allowed: Vec<RunIn> = allowed.iter().map(|name| run_in(name)).collect();
        for written in ["win_pe", "full_os", "either"] {
            // The partition and image steps come first, so a `win_pe` restart,
            // `apply_drivers`, and `apply_unattend` are allowed.
            let document = root(vec![
                step(0x02, "win_pe", partition()),
                step(0x04, "win_pe", apply_image()),
                step(0x03, written, action.clone()),
            ]);

            let result = plan_and_validate(&document);

            if allowed.contains(&run_in(written)) {
                assert!(result.is_ok(), "{name} with {written}: {result:?}");
            } else {
                let errors = result.expect_err(&format!("{name} with {written} must fail"));
                let [
                    PlanIssue {
                        node,
                        path,
                        check:
                            PlanCheck::Rule(Rule::RunIn {
                                action,
                                run_in: found,
                                allowed: listed,
                            }),
                    },
                ] = errors.issues()
                else {
                    panic!("{name} with {written}: {errors}");
                };
                assert_eq!(short(*node), 0x03);
                assert_eq!(path.indices(), [2]);
                assert_eq!(*action, name);
                assert_eq!(*found, run_in(written));
                assert_eq!(listed.to_vec(), allowed);
            }
        }
    }
}

#[test]
fn an_install_updates_step_in_win_pe_fails_and_the_error_names_the_node() {
    let document = root(vec![group(
        0x02,
        vec![
            step(0x03, "win_pe", partition()),
            step(0x04, "win_pe", json!({ "install_updates": {} })),
        ],
    )]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x04,
            vec![0, 1],
            Rule::RunIn {
                action: "install_updates",
                run_in: RunIn::WinPe,
                allowed: &[RunIn::FullOs],
            },
        )]
    );
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[0].group.children[1], node {}: `install_updates` runs only with `run_in` `full_os`, and this step has `win_pe`",
            id_text(0x04)
        )
    );
}

#[test]
fn a_win_pe_step_with_an_installed_msi_or_wmi_condition_fails() {
    let cases = [
        (installed_msi(), "installed_msi"),
        (wmi(), "wmi"),
        (json!({ "not": wmi() }), "wmi"),
        (
            json!({ "all": [var_exists(), { "any": [var_exists(), installed_msi()] }, wmi()] }),
            "installed_msi",
        ),
    ];

    for (condition, name) in cases {
        let document = root(vec![when(
            step(0x02, "win_pe", command()),
            condition.clone(),
        )]);

        assert_eq!(
            plan_err(&document),
            [error(
                0x02,
                vec![0],
                Rule::FullOsCondition { condition: name },
            )],
            "{condition}"
        );

        // An `either` step needs a restart into the installed OS before it,
        // for the rule on conditions before that restart.
        for other in ["full_os", "either"] {
            let document = root(vec![
                step(0x03, "either", restart()),
                when(step(0x02, other, command()), condition.clone()),
            ]);
            plan_ok(&document);
        }
    }
}

#[test]
fn a_win_pe_step_with_a_condition_that_win_pe_can_answer_compiles() {
    let conditions = [
        var_exists(),
        json!({ "registry": { "key": "HKEY_LOCAL_MACHINE\\SYSTEM\\Setup", "value": "SystemSetupInProgress", "test": { "equals": 1 } } }),
        json!({ "file": { "path": "X:\\Windows\\System32\\wpeinit.exe" } }),
        json!({ "folder": { "path": "X:\\Windows" } }),
        json!({ "not": { "any": [var_exists()] } }),
    ];

    for condition in conditions {
        plan_ok(&root(vec![when(
            step(0x02, "win_pe", command()),
            condition,
        )]));
    }
}

fn before_installed_os(condition: &'static str) -> Rule {
    Rule::FullOsConditionBeforeInstalledOs { condition }
}

/// Group `n` with condition `condition`, which holds one step with `run_in`
/// `either`.
fn conditional_group(n: u32, condition: Value) -> Value {
    when(group(n, vec![step(n + 1, "either", command())]), condition)
}

/// An `installed_msi` condition inside `not` inside `any`.
fn nested_installed_msi() -> Value {
    json!({ "any": [var_exists(), { "not": installed_msi() }] })
}

#[test]
fn a_root_with_a_wmi_condition_fails() {
    // The root's `Enter` is the first instruction, so it comes before every
    // restart.
    let cases = [
        vec![step(0x02, "either", command())],
        vec![
            step(0x02, "either", restart()),
            step(0x03, "either", command()),
        ],
    ];

    for children in cases {
        let document = when(root(children), wmi());

        let errors = plan_err(&document);

        assert_eq!(
            errors,
            [error(0x01, vec![], before_installed_os("wmi"))],
            "{document}"
        );
        assert_eq!(
            errors[0].to_string(),
            format!(
                "root, node {}: a `wmi` condition works only in the full OS. The run reaches this node in WinPE, because no `restart` into `installed_os` comes before it",
                id_text(0x01)
            )
        );
    }
}

#[test]
fn a_group_with_a_nested_installed_msi_condition_before_the_first_restart_into_the_os_fails() {
    let document = root(vec![
        step(0x02, "win_pe", partition()),
        group(
            0x03,
            vec![
                conditional_group(0x04, nested_installed_msi()),
                step(0x06, "win_pe", restart()),
            ],
        ),
    ]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x04,
            vec![1, 0],
            before_installed_os("installed_msi")
        )]
    );
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[1].group.children[0], node {}: a `installed_msi` condition works only in the full OS. The run reaches this node in WinPE, because no `restart` into `installed_os` comes before it",
            id_text(0x04)
        )
    );
}

#[test]
fn a_group_with_a_nested_installed_msi_condition_after_the_first_restart_into_the_os_compiles() {
    let cases = [
        root(vec![
            step(0x02, "win_pe", partition()),
            step(0x03, "win_pe", restart()),
            conditional_group(0x04, nested_installed_msi()),
        ]),
        // The restart counts with a condition of its own, in a group with a
        // condition.
        root(vec![
            step(0x02, "win_pe", partition()),
            when(
                group(
                    0x03,
                    vec![when(step(0x06, "win_pe", restart()), var_exists())],
                ),
                var_exists(),
            ),
            conditional_group(0x04, nested_installed_msi()),
        ]),
    ];

    for document in cases {
        plan_ok(&document);
    }
}

#[test]
fn only_an_enabled_restart_into_the_os_lets_a_later_group_have_a_wmi_condition() {
    let cases = [
        // After a restart into WinPE only.
        step(0x03, "win_pe", restart_into_win_pe()),
        // After a disabled restart into the installed OS.
        disabled(step(0x03, "win_pe", restart())),
        // After a restart into the installed OS in a disabled group.
        disabled(group(0x03, vec![step(0x06, "win_pe", restart())])),
    ];

    for earlier in cases {
        let document = root(vec![
            step(0x02, "win_pe", partition()),
            earlier,
            conditional_group(0x04, wmi()),
        ]);

        assert_eq!(
            plan_err(&document),
            [error(0x04, vec![2], before_installed_os("wmi"))],
            "{document}"
        );
    }
}

#[test]
fn a_disabled_group_with_a_wmi_condition_before_the_first_restart_into_the_os_compiles() {
    let cases = [
        root(vec![disabled(conditional_group(0x02, wmi()))]),
        // A group inside a disabled group counts as disabled.
        root(vec![disabled(group(
            0x02,
            vec![conditional_group(0x03, wmi())],
        ))]),
    ];

    for document in cases {
        plan_ok(&document);
    }
}

#[test]
fn an_either_step_with_a_wmi_condition_fails_only_before_the_first_restart_into_the_os() {
    let before = root(vec![
        when(step(0x02, "either", command()), wmi()),
        step(0x03, "either", restart()),
    ]);
    assert_eq!(
        plan_err(&before),
        [error(0x02, vec![0], before_installed_os("wmi"))]
    );

    let after = root(vec![
        step(0x03, "either", restart()),
        when(step(0x02, "either", command()), wmi()),
    ]);
    plan_ok(&after);

    // The rule checks neither a `full_os` step nor a disabled `either` step.
    plan_ok(&root(vec![
        when(step(0x02, "full_os", command()), wmi()),
        disabled(when(step(0x04, "either", command()), wmi())),
        step(0x03, "either", restart()),
    ]));
}

#[test]
fn the_first_either_restart_into_the_os_with_a_wmi_condition_fails() {
    // The run evaluates the first restart's condition in WinPE. A later
    // restart with the same condition passes.
    let document = root(vec![
        step(0x02, "win_pe", partition()),
        group(
            0x03,
            vec![
                when(step(0x04, "either", restart()), wmi()),
                when(step(0x05, "either", restart()), wmi()),
            ],
        ),
    ]);
    assert_eq!(
        plan_err(&document),
        [error(0x04, vec![1, 0], before_installed_os("wmi"))]
    );

    plan_ok(&root(vec![
        step(0x02, "win_pe", partition()),
        step(0x03, "win_pe", restart()),
        when(step(0x04, "either", restart()), wmi()),
    ]));
}

#[test]
fn full_os_conditions_before_the_first_restart_into_the_os_are_reported_in_document_order() {
    let document = when(
        root(vec![
            when(
                group(
                    0x02,
                    vec![
                        when(step(0x03, "either", command()), installed_msi()),
                        when(step(0x04, "win_pe", command()), wmi()),
                    ],
                ),
                wmi(),
            ),
            step(0x05, "either", restart()),
            when(
                group(0x06, vec![when(step(0x07, "either", command()), wmi())]),
                installed_msi(),
            ),
        ]),
        wmi(),
    );

    assert_eq!(
        plan_err(&document),
        [
            error(0x01, vec![], before_installed_os("wmi")),
            error(0x02, vec![0], before_installed_os("wmi")),
            error(0x03, vec![0, 0], before_installed_os("installed_msi")),
            // A `win_pe` step gets only the rule for `win_pe` steps.
            error(0x04, vec![0, 1], Rule::FullOsCondition { condition: "wmi" }),
        ]
    );
}

#[test]
fn a_win_pe_restart_before_the_first_partition_disk_fails() {
    let cases = [
        // Directly before the partition step.
        (
            root(vec![
                step(0x02, "win_pe", restart()),
                step(0x03, "win_pe", partition()),
            ]),
            0x02,
            vec![0],
        ),
        // With no partition step at all.
        (root(vec![step(0x02, "win_pe", restart())]), 0x02, vec![0]),
        // In a group that comes before the partition step's group.
        (
            root(vec![
                group(0x02, vec![step(0x03, "win_pe", restart())]),
                group(0x04, vec![step(0x05, "win_pe", partition())]),
            ]),
            0x03,
            vec![0, 0],
        ),
        // After a disabled partition step, which the program drops.
        (
            root(vec![
                disabled(step(0x02, "win_pe", partition())),
                step(0x03, "win_pe", restart()),
                step(0x04, "win_pe", partition()),
            ]),
            0x03,
            vec![1],
        ),
    ];

    for (document, node, path) in cases {
        assert_eq!(
            plan_err(&document),
            [error(node, path, Rule::RestartBeforePartition)],
            "{document}"
        );
    }
}

#[test]
fn a_win_pe_restart_after_the_first_partition_disk_compiles() {
    let document = root(vec![
        group(
            0x02,
            vec![
                step(0x03, "win_pe", json!({ "check_readiness": {} })),
                step(0x04, "win_pe", partition()),
            ],
        ),
        group(
            0x05,
            vec![
                step(0x06, "win_pe", apply_image()),
                step(0x07, "win_pe", restart()),
            ],
        ),
    ]);

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 7),
            Enter(0x02, 4),
            Exec(0x03, FailDeployment),
            Exec(0x04, FailDeployment),
            Enter(0x05, 7),
            Exec(0x06, FailDeployment),
            Exec(0x07, FailDeployment),
        ]
    );
}

#[test]
fn a_restart_that_is_not_a_win_pe_step_passes_before_the_partition_step() {
    for written in ["either", "full_os"] {
        plan_ok(&root(vec![
            step(0x02, written, restart()),
            step(0x03, "win_pe", partition()),
        ]));
    }
    // A disabled restart is dropped, so it is not checked.
    plan_ok(&root(vec![
        disabled(step(0x02, "win_pe", restart())),
        step(0x03, "win_pe", partition()),
    ]));
}

#[test]
fn an_apply_drivers_or_apply_unattend_step_before_the_first_apply_os_image_fails() {
    for (action, name) in [(drivers(), "apply_drivers"), (unattend(), "apply_unattend")] {
        let cases = [
            // Directly before the image step.
            (
                root(vec![
                    step(0x02, "win_pe", action.clone()),
                    step(0x03, "win_pe", apply_image()),
                ]),
                0x02,
                vec![0],
            ),
            // In a group that comes before the image step's group.
            (
                root(vec![
                    group(
                        0x02,
                        vec![
                            step(0x03, "win_pe", partition()),
                            step(0x04, "win_pe", action.clone()),
                        ],
                    ),
                    group(0x05, vec![step(0x06, "win_pe", apply_image())]),
                ]),
                0x04,
                vec![0, 1],
            ),
            // After a disabled image step, which the program drops.
            (
                root(vec![
                    disabled(step(0x02, "win_pe", apply_image())),
                    step(0x03, "win_pe", action.clone()),
                    step(0x04, "win_pe", apply_image()),
                ]),
                0x03,
                vec![1],
            ),
            // After an image step inside a disabled group.
            (
                root(vec![
                    disabled(group(0x02, vec![step(0x03, "win_pe", apply_image())])),
                    step(0x04, "win_pe", action.clone()),
                    step(0x05, "win_pe", apply_image()),
                ]),
                0x04,
                vec![1],
            ),
        ];

        for (document, node, path) in cases {
            let errors = plan_err(&document);

            assert_eq!(
                errors,
                [error(
                    node,
                    path.clone(),
                    Rule::BeforeOsImage { action: name }
                )],
                "{document}"
            );
            assert_eq!(
                errors[0].to_string(),
                format!(
                    "{}, node {}: `{name}` acts on the applied image, so it must come after the first `apply_os_image` step",
                    NodePath::from(path),
                    id_text(node)
                )
            );
        }
    }
}

#[test]
fn apply_drivers_and_apply_unattend_steps_after_the_first_apply_os_image_compile() {
    // A second image step later does not matter. The first one comes before.
    let document = root(vec![
        group(
            0x02,
            vec![
                step(0x03, "win_pe", partition()),
                step(0x04, "win_pe", apply_image()),
            ],
        ),
        group(
            0x05,
            vec![
                step(0x06, "win_pe", drivers()),
                step(0x07, "win_pe", unattend()),
            ],
        ),
        step(0x08, "win_pe", apply_image()),
        step(0x09, "win_pe", drivers()),
    ]);

    let program = plan_ok(&document);

    assert_eq!(
        shapes(&program),
        [
            Enter(0x01, 9),
            Enter(0x02, 4),
            Exec(0x03, FailDeployment),
            Exec(0x04, FailDeployment),
            Enter(0x05, 7),
            Exec(0x06, FailDeployment),
            Exec(0x07, FailDeployment),
            Exec(0x08, FailDeployment),
            Exec(0x09, FailDeployment),
        ]
    );
}

#[test]
fn an_apply_os_image_step_with_a_condition_still_comes_before() {
    // The rule ignores conditions. If the image step is skipped at run time,
    // the agent fails the later step.
    let cases = [
        // The image step is in a group with a condition, and the later steps
        // are outside that group.
        root(vec![
            when(
                group(0x02, vec![step(0x03, "win_pe", apply_image())]),
                var_exists(),
            ),
            step(0x04, "win_pe", drivers()),
            step(0x05, "win_pe", unattend()),
        ]),
        // The image step has a condition of its own.
        root(vec![
            when(step(0x02, "win_pe", apply_image()), var_exists()),
            step(0x03, "win_pe", drivers()),
            step(0x04, "win_pe", unattend()),
        ]),
    ];

    for document in cases {
        plan_ok(&document);
    }
}

#[test]
fn a_disabled_apply_drivers_or_apply_unattend_step_before_the_image_is_not_checked() {
    // The program drops disabled steps and everything inside a disabled
    // group, so the order rule does not see them.
    plan_ok(&root(vec![
        disabled(step(0x02, "win_pe", drivers())),
        disabled(step(0x03, "win_pe", unattend())),
        disabled(group(
            0x04,
            vec![
                step(0x05, "win_pe", drivers()),
                step(0x06, "win_pe", unattend()),
            ],
        )),
        step(0x07, "win_pe", apply_image()),
    ]));
}

#[test]
fn a_sequence_with_no_apply_os_image_fails_for_each_apply_drivers_and_apply_unattend() {
    let document = root(vec![
        step(0x02, "win_pe", partition()),
        step(0x03, "win_pe", drivers()),
        group(
            0x04,
            vec![
                step(0x05, "win_pe", unattend()),
                step(0x06, "win_pe", drivers()),
            ],
        ),
        disabled(step(0x07, "win_pe", drivers())),
        step(0x08, "win_pe", unattend()),
    ]);

    assert_eq!(
        plan_err(&document),
        [
            error(
                0x03,
                vec![1],
                Rule::BeforeOsImage {
                    action: "apply_drivers",
                },
            ),
            error(
                0x05,
                vec![2, 0],
                Rule::BeforeOsImage {
                    action: "apply_unattend",
                },
            ),
            error(
                0x06,
                vec![2, 1],
                Rule::BeforeOsImage {
                    action: "apply_drivers",
                },
            ),
            error(
                0x08,
                vec![4],
                Rule::BeforeOsImage {
                    action: "apply_unattend",
                },
            ),
        ]
    );
}

#[test]
fn a_restart_into_win_pe_after_enable_bitlocker_fails() {
    let cases = [
        // Directly after the BitLocker step.
        (
            root(vec![
                step(0x02, "full_os", enable_bitlocker()),
                step(0x03, "full_os", restart_into_win_pe()),
            ]),
            0x03,
            vec![1],
        ),
        // Whatever the restart's `run_in`.
        (
            root(vec![
                step(0x02, "win_pe", partition()),
                step(0x03, "full_os", enable_bitlocker()),
                step(0x04, "either", restart_into_win_pe()),
            ]),
            0x04,
            vec![2],
        ),
        (
            root(vec![
                step(0x02, "win_pe", partition()),
                step(0x03, "full_os", enable_bitlocker()),
                step(0x04, "win_pe", restart_into_win_pe()),
            ]),
            0x04,
            vec![2],
        ),
        // In a later group, after a step that suspends BitLocker.
        (
            root(vec![
                group(0x02, vec![step(0x03, "full_os", enable_bitlocker())]),
                group(
                    0x04,
                    vec![
                        step(0x05, "full_os", suspend_bitlocker()),
                        step(0x06, "full_os", restart_into_win_pe()),
                    ],
                ),
            ]),
            0x06,
            vec![1, 1],
        ),
        // After a disabled BitLocker step and an enabled one.
        (
            root(vec![
                disabled(step(0x02, "full_os", enable_bitlocker())),
                step(0x03, "full_os", enable_bitlocker()),
                step(0x04, "full_os", restart_into_win_pe()),
            ]),
            0x04,
            vec![2],
        ),
    ];

    for (document, node, path) in cases {
        assert_eq!(
            plan_err(&document),
            [error(node, path, Rule::RestartIntoWinPeAfterBitLocker)],
            "{document}"
        );
    }
}

#[test]
fn every_restart_into_win_pe_after_enable_bitlocker_fails() {
    let document = root(vec![
        step(0x02, "full_os", enable_bitlocker()),
        step(0x03, "full_os", restart_into_win_pe()),
        step(0x04, "full_os", restart()),
        step(0x05, "full_os", restart_into_win_pe()),
    ]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [
            error(0x03, vec![1], Rule::RestartIntoWinPeAfterBitLocker),
            error(0x05, vec![3], Rule::RestartIntoWinPeAfterBitLocker),
        ]
    );
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[1], node {}: a `restart` with `into` `win_pe` must not come after an `enable_bitlocker` step. The state is on the Windows volume, and the agent in WinPE cannot read it once BitLocker protects that volume",
            id_text(0x03)
        )
    );
}

#[test]
fn a_restart_into_win_pe_after_a_disabled_enable_bitlocker_compiles() {
    let documents = [
        root(vec![
            disabled(step(0x02, "full_os", enable_bitlocker())),
            step(0x03, "full_os", restart_into_win_pe()),
        ]),
        root(vec![
            disabled(group(0x02, vec![step(0x03, "full_os", enable_bitlocker())])),
            step(0x04, "full_os", restart_into_win_pe()),
        ]),
    ];

    for document in documents {
        plan_ok(&document);
    }
}

#[test]
fn other_restarts_around_enable_bitlocker_compile() {
    let documents = [
        // A restart into the installed OS after the BitLocker step.
        root(vec![
            step(0x02, "full_os", enable_bitlocker()),
            step(0x03, "full_os", restart()),
        ]),
        // A restart into WinPE before the BitLocker step.
        root(vec![
            step(0x02, "full_os", restart_into_win_pe()),
            step(0x03, "full_os", enable_bitlocker()),
        ]),
        // A disabled restart into WinPE after the BitLocker step.
        root(vec![
            step(0x02, "full_os", enable_bitlocker()),
            disabled(step(0x03, "full_os", restart_into_win_pe())),
        ]),
        // A restart into WinPE after a step that only suspends BitLocker.
        root(vec![
            step(0x02, "full_os", suspend_bitlocker()),
            step(0x03, "full_os", restart_into_win_pe()),
        ]),
    ];

    for document in documents {
        plan_ok(&document);
    }
}

#[test]
fn a_node_id_shared_by_two_sibling_steps_fails_and_the_error_names_the_id() {
    let document = root(vec![
        step(0x02, "either", command()),
        step(0x02, "either", command()),
    ]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x02,
            vec![1],
            Rule::DuplicateNodeId {
                first: NodePath::from(vec![0]),
            },
        )]
    );
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[1], node {}: the node at `root.children[0]` has the same ID",
            id_text(0x02)
        )
    );
}

#[test]
fn a_node_id_shared_by_a_group_and_its_child_step_fails_and_the_error_names_the_id() {
    let document = root(vec![group(0x02, vec![step(0x02, "either", command())])]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x02,
            vec![0, 0],
            Rule::DuplicateNodeId {
                first: NodePath::from(vec![0]),
            },
        )]
    );
    assert!(errors[0].to_string().contains(&id_text(0x02)));
}

#[test]
fn every_node_counts_for_a_duplicate_id() {
    let cases = [
        // The root and a step.
        (
            root(vec![step(0x01, "either", command())]),
            vec![error(
                0x01,
                vec![0],
                Rule::DuplicateNodeId {
                    first: NodePath::default(),
                },
            )],
        ),
        // A disabled step and a kept one.
        (
            root(vec![
                disabled(step(0x02, "either", command())),
                step(0x02, "either", command()),
            ]),
            vec![error(
                0x02,
                vec![1],
                Rule::DuplicateNodeId {
                    first: NodePath::from(vec![0]),
                },
            )],
        ),
        // A kept step and a step inside a disabled group.
        (
            root(vec![
                step(0x02, "either", command()),
                disabled(group(0x03, vec![step(0x02, "either", command())])),
            ]),
            vec![error(
                0x02,
                vec![1, 0],
                Rule::DuplicateNodeId {
                    first: NodePath::from(vec![0]),
                },
            )],
        ),
        // Three nodes with one ID. Both later ones name the first.
        (
            root(vec![
                step(0x02, "either", command()),
                group(0x02, vec![step(0x02, "either", command())]),
            ]),
            vec![
                error(
                    0x02,
                    vec![1],
                    Rule::DuplicateNodeId {
                        first: NodePath::from(vec![0]),
                    },
                ),
                error(
                    0x02,
                    vec![1, 0],
                    Rule::DuplicateNodeId {
                        first: NodePath::from(vec![0]),
                    },
                ),
            ],
        ),
    ];

    for (document, expected) in cases {
        assert_eq!(plan_err(&document), expected, "{document}");
    }
}

#[test]
fn every_error_is_reported_in_document_order() {
    let document = root(vec![
        step(0x02, "full_os", apply_image()),
        group(
            0x03,
            vec![
                when(step(0x04, "win_pe", command()), wmi()),
                step(0x02, "win_pe", restart()),
            ],
        ),
        step(
            0x05,
            "win_pe",
            json!({ "verify_drivers": { "policy": "fail" } }),
        ),
    ]);

    let errors = plan_and_validate(&document).expect_err("the sequence breaks five rules");

    assert_eq!(
        errors.issues(),
        [
            error(
                0x02,
                vec![0],
                Rule::RunIn {
                    action: "apply_os_image",
                    run_in: RunIn::FullOs,
                    allowed: &[RunIn::WinPe],
                },
            ),
            error(0x04, vec![1, 0], Rule::FullOsCondition { condition: "wmi" },),
            error(
                0x02,
                vec![1, 1],
                Rule::DuplicateNodeId {
                    first: NodePath::from(vec![0]),
                },
            ),
            error(0x02, vec![1, 1], Rule::RestartBeforePartition),
            error(
                0x05,
                vec![2],
                Rule::RunIn {
                    action: "verify_drivers",
                    run_in: RunIn::WinPe,
                    allowed: &[RunIn::FullOs],
                },
            ),
        ]
    );
    let expected = [
        format!(
            "root.children[0], node {}: `apply_os_image` runs only with `run_in` `win_pe`, and this step has `full_os`",
            id_text(0x02)
        ),
        format!(
            "root.children[1].group.children[0], node {}: a `wmi` condition works only in the full OS, so a step with `run_in` `win_pe` cannot have one",
            id_text(0x04)
        ),
        format!(
            "root.children[1].group.children[1], node {}: the node at `root.children[0]` has the same ID",
            id_text(0x02)
        ),
        format!(
            "root.children[1].group.children[1], node {}: a `restart` with `run_in` `win_pe` must come after the first `partition_disk` step. Until then the state is on `X:`, and the restart loses it",
            id_text(0x02)
        ),
        format!(
            "root.children[2], node {}: `verify_drivers` runs only with `run_in` `full_os`, and this step has `win_pe`",
            id_text(0x05)
        ),
    ];
    assert_eq!(errors.to_string(), expected.join("\n"));
}

#[test]
fn plan_errors_list_their_issues_in_order() {
    let document = root(vec![
        step(0x02, "full_os", apply_image()),
        step(0x02, "full_os", apply_image()),
    ]);

    let errors: PlanErrors = plan_and_validate(&document).expect_err("the sequence breaks rules");

    let nodes: Vec<_> = errors
        .issues()
        .iter()
        .map(|error| error.path.to_string())
        .collect();
    assert_eq!(
        nodes,
        ["root.children[0]", "root.children[1]", "root.children[1]"]
    );
}

// The readiness rules. A `check_readiness` step that leaves a check unset
// takes the default for the kind of the images that the `apply_os_image`
// steps name.

fn image(name: &str) -> Value {
    json!({ "apply_os_image": { "image": name } })
}

const WINDOWS_11: &str = "win11-24h2-pro-x64";
const WINDOWS_10: &str = "win10-22h2-pro-x64";
const SERVER: &str = "server-2025-core-x64";

fn check_readiness(checks: Value) -> Value {
    json!({ "check_readiness": { "checks": checks } })
}

/// A sequence with a `check_readiness` step, node 2, a partition step, and
/// then an `apply_os_image` step for each image, from node 4 on.
fn readiness_sequence(checks: Value, images: &[&str]) -> Value {
    let mut children = vec![
        step(0x02, "win_pe", check_readiness(checks)),
        step(0x03, "win_pe", partition()),
    ];
    for (n, name) in (0x04..).zip(images) {
        children.push(step(n, "win_pe", image(name)));
    }
    root(children)
}

/// The checks of the `check_readiness` step, node `n`, in the program.
fn planned_checks(program: &Program, n: u32) -> ReadinessChecks {
    program
        .instrs()
        .iter()
        .find_map(|instr| match instr {
            Instr::Exec {
                node,
                action: BuiltinAction::CheckReadiness { checks },
                ..
            } if *node == id(n) => Some(checks.clone()),
            Instr::Enter { .. } | Instr::Exec { .. } => None,
        })
        .unwrap_or_else(|| panic!("no check_readiness step at node {n:#x}"))
}

/// Every check set. Memory, disk, and processor fail, and `firmware` is the
/// mode of the UEFI and TPM checks. Secure Boot warns.
fn all_set(memory_mib: u32, disk_gb: u32, cores: u32, firmware: CheckMode) -> ReadinessChecks {
    ReadinessChecks {
        memory: Some(MemoryCheck {
            min_mib: memory_mib,
            mode: CheckMode::Fail,
        }),
        disk: Some(DiskCheck {
            min_gb: disk_gb,
            mode: CheckMode::Fail,
        }),
        processor: Some(ProcessorCheck {
            min_cores: cores,
            mode: CheckMode::Fail,
        }),
        uefi: Some(firmware),
        tpm_2_0: Some(firmware),
        secure_boot: Some(CheckMode::Warn),
    }
}

fn windows_11_defaults() -> ReadinessChecks {
    all_set(4096, 64, 2, CheckMode::Fail)
}

fn windows_10_and_server_defaults() -> ReadinessChecks {
    all_set(2048, 32, 1, CheckMode::Warn)
}

/// Sets every check, as the Windows 11 defaults do.
fn every_check() -> Value {
    json!({
        "memory": { "min_mib": 4096, "mode": "fail" },
        "disk": { "min_gb": 64, "mode": "fail" },
        "processor": { "min_cores": 2, "mode": "fail" },
        "uefi": "fail",
        "tpm_2_0": "fail",
        "secure_boot": "warn",
    })
}

#[test]
fn unset_readiness_checks_take_the_defaults_of_the_one_image_kind() {
    let cases = [
        (vec![WINDOWS_11], windows_11_defaults()),
        (vec![WINDOWS_11, WINDOWS_11], windows_11_defaults()),
        (vec![WINDOWS_10], windows_10_and_server_defaults()),
        (vec![SERVER], windows_10_and_server_defaults()),
    ];

    for (images, expected) in cases {
        let program = plan_ok(&readiness_sequence(json!({}), &images));

        assert_eq!(planned_checks(&program, 0x02), expected, "{images:?}");
    }
}

#[test]
fn a_set_readiness_check_keeps_its_value() {
    let checks = json!({
        "memory": { "min_mib": 8192, "mode": "warn" },
        "uefi": "off",
        "secure_boot": null,
    });

    let program = plan_ok(&readiness_sequence(checks, &[WINDOWS_11]));

    assert_eq!(
        planned_checks(&program, 0x02),
        ReadinessChecks {
            memory: Some(MemoryCheck {
                min_mib: 8192,
                mode: CheckMode::Warn,
            }),
            uefi: Some(CheckMode::Off),
            ..windows_11_defaults()
        }
    );
}

#[test]
fn windows_10_and_server_images_share_the_shipped_defaults() {
    let program = plan_ok(&readiness_sequence(json!({}), &[WINDOWS_10, SERVER]));

    assert_eq!(
        planned_checks(&program, 0x02),
        windows_10_and_server_defaults()
    );
}

#[test]
fn mixed_image_kinds_need_each_check_whose_defaults_differ() {
    let document = readiness_sequence(json!({}), &[WINDOWS_11, WINDOWS_10]);

    let errors = plan_err(&document);

    // Secure Boot warns for every kind, so it may stay unset.
    let kinds = vec![ImageKind::Windows11, ImageKind::Windows10];
    let expected: Vec<_> = [
        ReadinessCheck::Memory,
        ReadinessCheck::Disk,
        ReadinessCheck::Processor,
        ReadinessCheck::Uefi,
        ReadinessCheck::Tpm20,
    ]
    .into_iter()
    .map(|check| {
        error(
            0x02,
            vec![0],
            Rule::ReadinessKinds {
                check,
                kinds: kinds.clone(),
            },
        )
    })
    .collect();
    assert_eq!(errors, expected);
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[0], node {}: the `apply_os_image` steps name Windows 11 and Windows 10 images, whose defaults for the `memory` check differ, so this `check_readiness` step must set it",
            id_text(0x02)
        )
    );
}

#[test]
fn mixed_image_kinds_pass_when_the_step_sets_each_check_whose_defaults_differ() {
    let checks = json!({
        "memory": { "min_mib": 4096, "mode": "fail" },
        "disk": { "min_gb": 64, "mode": "fail" },
        "processor": { "min_cores": 2, "mode": "fail" },
        "uefi": "warn",
        "tpm_2_0": "warn",
    });

    let program = plan_ok(&readiness_sequence(
        checks,
        &[WINDOWS_11, WINDOWS_10, SERVER],
    ));

    assert_eq!(
        planned_checks(&program, 0x02),
        all_set(4096, 64, 2, CheckMode::Warn)
    );
}

#[test]
fn mixed_image_kinds_name_every_kind_and_only_the_unset_check() {
    let checks = json!({
        "disk": { "min_gb": 64, "mode": "fail" },
        "processor": { "min_cores": 2, "mode": "fail" },
        "uefi": "warn",
        "tpm_2_0": "warn",
    });

    let errors = plan_err(&readiness_sequence(
        checks,
        &[SERVER, WINDOWS_11, WINDOWS_10],
    ));

    assert_eq!(
        errors,
        [error(
            0x02,
            vec![0],
            Rule::ReadinessKinds {
                check: ReadinessCheck::Memory,
                kinds: vec![
                    ImageKind::Windows11,
                    ImageKind::Windows10,
                    ImageKind::Server
                ],
            },
        )]
    );
    assert!(
        errors[0]
            .to_string()
            .contains("name Windows 11, Windows 10 and Server images"),
        "{}",
        errors[0]
    );
}

#[test]
fn a_changed_default_fails_planning_of_a_sequence_that_saved() {
    let document = readiness_sequence(json!({}), &[WINDOWS_10, SERVER]);
    // With the shipped defaults, the two kinds agree.
    let sequence = parse(&document);
    assert_eq!(
        validate(
            &sequence,
            &Catalog::default(),
            &images(),
            &ReadinessDefaults::default()
        ),
        []
    );
    let mut readiness = ReadinessDefaults::default();
    readiness.server.memory.min_mib = 1024;

    let errors = plan_and_validate_with(&document, &readiness)
        .expect_err("the kinds' memory defaults differ")
        .issues()
        .to_vec();

    assert_eq!(
        errors,
        [error(
            0x02,
            vec![0],
            Rule::ReadinessKinds {
                check: ReadinessCheck::Memory,
                kinds: vec![ImageKind::Windows10, ImageKind::Server],
            },
        )]
    );
    assert!(
        errors[0].to_string().contains(
            "name Windows 10 and Server images, whose defaults for the `memory` check differ"
        ),
        "{}",
        errors[0]
    );
}

#[test]
fn with_no_image_each_unset_readiness_check_fails() {
    let checks = json!({
        "memory": { "min_mib": 4096, "mode": "fail" },
        "processor": { "min_cores": 2, "mode": "fail" },
        "uefi": "fail",
        "tpm_2_0": "fail",
    });

    let errors = plan_err(&readiness_sequence(checks, &[]));

    assert_eq!(
        errors,
        [
            error(
                0x02,
                vec![0],
                Rule::ReadinessNoImage {
                    check: ReadinessCheck::Disk,
                },
            ),
            error(
                0x02,
                vec![0],
                Rule::ReadinessNoImage {
                    check: ReadinessCheck::SecureBoot,
                },
            ),
        ]
    );
    assert!(
        errors[0]
            .to_string()
            .contains("so this `check_readiness` step must set the `disk` check"),
        "{}",
        errors[0]
    );
}

#[test]
fn with_no_image_a_step_that_sets_every_check_passes() {
    let program = plan_ok(&readiness_sequence(every_check(), &[]));

    assert_eq!(planned_checks(&program, 0x02), windows_11_defaults());
}

#[test]
fn the_readiness_rules_skip_disabled_steps() {
    // A disabled `apply_os_image` step never applies its image, so its kind
    // does not count.
    let document = root(vec![
        step(0x02, "win_pe", check_readiness(json!({}))),
        step(0x03, "win_pe", partition()),
        step(0x04, "win_pe", image(WINDOWS_11)),
        disabled(step(0x05, "win_pe", image(WINDOWS_10))),
        disabled(group(0x06, vec![step(0x07, "win_pe", image(SERVER))])),
    ]);
    let program = plan_ok(&document);
    assert_eq!(planned_checks(&program, 0x02), windows_11_defaults());

    // With only a disabled image, the sequence has no image.
    let document = root(vec![
        step(0x02, "win_pe", check_readiness(json!({}))),
        disabled(step(0x04, "win_pe", image(WINDOWS_11))),
    ]);
    let errors = plan_err(&document);
    assert_eq!(errors.len(), 6, "{errors:?}");

    // A disabled `check_readiness` step never runs, so it needs no default.
    let document = root(vec![disabled(step(
        0x02,
        "win_pe",
        check_readiness(json!({})),
    ))]);
    plan_ok(&document);
}

#[test]
fn an_image_behind_a_condition_still_counts() {
    let document = root(vec![
        step(0x02, "win_pe", check_readiness(json!({}))),
        step(0x03, "win_pe", partition()),
        step(0x04, "win_pe", image(WINDOWS_11)),
        when(step(0x05, "win_pe", image(WINDOWS_10)), var_exists()),
    ]);

    let errors = plan_err(&document);

    assert_eq!(errors.len(), 5, "{errors:?}");
}

// The rule on an image with no facts. Each kept `apply_os_image` step whose
// image has no entry in the images fails, because the server does not hold
// the image.

const UNKNOWN: &str = "unknown-image";

fn unknown_image() -> Rule {
    Rule::UnknownImage {
        image: UNKNOWN.parse().expect("a valid image name"),
    }
}

#[test]
fn an_image_with_no_facts_fails_when_a_check_needs_its_kind() {
    let document = readiness_sequence(json!({ "uefi": "off" }), &[WINDOWS_11, UNKNOWN]);

    let errors = plan_err(&document);

    assert_eq!(errors, [error(0x05, vec![3], unknown_image())]);
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[3], node {}: the server holds no image `unknown-image`",
            id_text(0x05)
        )
    );
}

#[test]
fn an_only_image_with_no_facts_gives_one_error_when_a_check_is_unset() {
    let document = readiness_sequence(json!({}), &[UNKNOWN]);

    let errors = plan_err(&document);

    assert_eq!(errors, [error(0x04, vec![2], unknown_image())]);
}

#[test]
fn an_image_with_no_facts_fails_when_a_step_sets_every_check() {
    let document = readiness_sequence(every_check(), &[UNKNOWN]);

    let errors = plan_err(&document);

    assert_eq!(errors, [error(0x04, vec![2], unknown_image())]);
}

#[test]
fn an_image_with_no_facts_fails_with_no_check_readiness_step() {
    let document = root(vec![
        step(0x02, "win_pe", partition()),
        step(0x03, "win_pe", image(WINDOWS_11)),
        group(0x04, vec![step(0x05, "win_pe", image(UNKNOWN))]),
        when(step(0x06, "win_pe", image(UNKNOWN)), var_exists()),
    ]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [
            error(0x05, vec![2, 0], unknown_image()),
            error(0x06, vec![3], unknown_image()),
        ]
    );
}

#[test]
fn a_disabled_apply_os_image_step_with_an_image_with_no_facts_passes() {
    let document = root(vec![
        step(0x02, "win_pe", check_readiness(json!({}))),
        step(0x03, "win_pe", partition()),
        step(0x04, "win_pe", image(WINDOWS_11)),
        disabled(step(0x05, "win_pe", image(UNKNOWN))),
        disabled(group(0x06, vec![step(0x07, "win_pe", image(UNKNOWN))])),
    ]);

    let program = plan_ok(&document);

    assert_eq!(planned_checks(&program, 0x02), windows_11_defaults());
}

#[test]
fn an_image_with_no_facts_still_lets_the_known_kinds_fail_a_check() {
    // The memory defaults of Windows 11 and Windows 10 differ, so the unset
    // memory check fails whatever the kind of the image with no facts is.
    let mut checks = every_check();
    checks
        .as_object_mut()
        .expect("the checks are an object")
        .remove("memory");
    let document = readiness_sequence(checks, &[WINDOWS_11, WINDOWS_10, UNKNOWN]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [
            error(
                0x02,
                vec![0],
                Rule::ReadinessKinds {
                    check: ReadinessCheck::Memory,
                    kinds: vec![ImageKind::Windows11, ImageKind::Windows10],
                },
            ),
            error(0x06, vec![4], unknown_image()),
        ]
    );
}

// The Server rule for `enable_bitlocker`. A sequence counts as Server when a
// kept `apply_os_image` step names an image whose installation type is
// `Server` or `Server Core`, and then it cannot hold an enabled
// `enable_bitlocker` step.

const SERVER_DESKTOP: &str = "server-2025-std-x64";

/// A sequence with a partition step, node 2, then the `apply_os_image` steps
/// in `images`, then a restart into the installed OS, node 0x0e, and then the
/// steps in `rest`.
fn bitlocker_sequence(images: Vec<Value>, rest: Vec<Value>) -> Value {
    let mut children = vec![step(0x02, "win_pe", partition())];
    children.extend(images);
    children.push(step(0x0e, "win_pe", restart()));
    children.extend(rest);
    root(children)
}

fn image_step(n: u32, name: &str) -> Value {
    step(n, "win_pe", image(name))
}

fn bitlocker_step(n: u32) -> Value {
    step(n, "full_os", enable_bitlocker())
}

fn server_bitlocker(name: &str, installation_type: InstallationType) -> Rule {
    Rule::ServerBitLocker {
        image: name.parse().expect("a valid image name"),
        installation_type,
    }
}

#[test]
fn an_enabled_enable_bitlocker_step_with_a_server_core_image_fails() {
    let document = bitlocker_sequence(vec![image_step(0x03, SERVER)], vec![bitlocker_step(0x0f)]);

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x0f,
            vec![3],
            server_bitlocker(SERVER, InstallationType::ServerCore),
        )]
    );
    assert_eq!(
        errors[0].to_string(),
        format!(
            "root.children[3], node {}: an `apply_os_image` step names the image `server-2025-core-x64`, whose installation type is `Server Core`, and a sequence for a Server image cannot hold an enabled `enable_bitlocker` step",
            id_text(0x0f)
        )
    );
}

#[test]
fn a_disabled_enable_bitlocker_step_with_a_server_image_passes() {
    let documents = [
        bitlocker_sequence(
            vec![image_step(0x03, SERVER)],
            vec![disabled(bitlocker_step(0x0f))],
        ),
        bitlocker_sequence(
            vec![image_step(0x03, SERVER_DESKTOP)],
            vec![disabled(group(0x0f, vec![bitlocker_step(0x10)]))],
        ),
    ];

    for document in documents {
        plan_ok(&document);
    }
}

#[test]
fn a_server_image_behind_a_condition_beside_a_client_image_fails() {
    let document = bitlocker_sequence(
        vec![
            when(image_step(0x03, WINDOWS_11), var_exists()),
            when(image_step(0x04, SERVER_DESKTOP), var_exists()),
        ],
        vec![bitlocker_step(0x0f)],
    );

    let errors = plan_err(&document);

    assert_eq!(
        errors,
        [error(
            0x0f,
            vec![4],
            server_bitlocker(SERVER_DESKTOP, InstallationType::Server),
        )]
    );
    assert!(
        errors[0]
            .to_string()
            .contains("whose installation type is `Server`, and"),
        "{}",
        errors[0]
    );
}

#[test]
fn every_enabled_enable_bitlocker_step_fails_and_names_the_first_server_image() {
    let document = bitlocker_sequence(
        vec![
            image_step(0x03, WINDOWS_10),
            image_step(0x04, SERVER_DESKTOP),
            image_step(0x05, SERVER),
        ],
        vec![
            bitlocker_step(0x0f),
            group(0x10, vec![bitlocker_step(0x11)]),
        ],
    );

    let errors = plan_err(&document);

    let rule = server_bitlocker(SERVER_DESKTOP, InstallationType::Server);
    assert_eq!(
        errors,
        [
            error(0x0f, vec![5], rule.clone()),
            error(0x11, vec![6, 0], rule),
        ]
    );
}

#[test]
fn a_disabled_apply_os_image_step_does_not_make_a_sequence_count_as_server() {
    let document = bitlocker_sequence(
        vec![
            image_step(0x03, WINDOWS_11),
            disabled(image_step(0x04, SERVER)),
            disabled(group(0x05, vec![image_step(0x06, SERVER_DESKTOP)])),
        ],
        vec![bitlocker_step(0x0f)],
    );

    plan_ok(&document);
    assert_eq!(ServerImage::of(&parse(&document), &images()), None);
}

#[test]
fn an_enabled_enable_bitlocker_step_with_only_client_images_passes() {
    let document = bitlocker_sequence(
        vec![image_step(0x03, WINDOWS_11), image_step(0x04, WINDOWS_10)],
        vec![bitlocker_step(0x0f)],
    );

    plan_ok(&document);
}

#[test]
fn an_image_with_no_facts_does_not_make_a_sequence_count_as_server() {
    let document = bitlocker_sequence(vec![image_step(0x03, UNKNOWN)], vec![bitlocker_step(0x0f)]);

    let errors = plan_err(&document);

    assert_eq!(errors, [error(0x03, vec![1], unknown_image())]);
}

#[test]
fn server_image_reads_the_kept_apply_os_image_steps_in_document_order() {
    let document = bitlocker_sequence(
        vec![
            disabled(image_step(0x03, SERVER_DESKTOP)),
            image_step(0x04, WINDOWS_11),
            group(0x05, vec![when(image_step(0x06, SERVER), var_exists())]),
            image_step(0x07, SERVER_DESKTOP),
        ],
        vec![],
    );
    let sequence = parse(&document);

    let kept: Vec<String> = kept_images(&sequence)
        .into_iter()
        .map(|image| image.to_string())
        .collect();

    assert_eq!(kept, [WINDOWS_11, SERVER, SERVER_DESKTOP]);
    assert_eq!(
        ServerImage::of(&sequence, &images()),
        Some(ServerImage {
            image: SERVER.parse().expect("a valid image name"),
            installation_type: InstallationType::ServerCore,
        })
    );
}

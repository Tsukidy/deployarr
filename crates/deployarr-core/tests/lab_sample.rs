//! The sample task sequence of the M1 lab check, `tools/lab/m1/sequence.json`,
//! parses and plans as the agent's install command plans it.

use deployarr_core::action::{BuiltinAction, ReadinessDefaults, RestartTarget};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::Instr;
use deployarr_core::sequence::AuthoredSequence;

const SAMPLE: &str = include_str!("../../../tools/lab/m1/sequence.json");

#[test]
fn the_m1_sample_parses_and_plans_with_three_restarts() {
    let sequence = AuthoredSequence::from_json(SAMPLE).expect("the sample parses");
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sample plans");
    let actions: Vec<&BuiltinAction> = program
        .instrs()
        .iter()
        .filter_map(|instr| match instr {
            Instr::Exec { action, .. } => Some(action),
            Instr::Enter { .. } => None,
        })
        .collect();
    // Two `Restart` steps into the installed OS, and one step that exits with
    // 3010, which the default reboot list holds.
    let restarts = actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                BuiltinAction::Restart {
                    into: RestartTarget::InstalledOs
                }
            )
        })
        .count();
    assert_eq!(restarts, 2);
    let exits_3010 = actions
        .iter()
        .filter(|action| match action {
            BuiltinAction::RunCommand { command, exit, .. } => {
                command.as_str().ends_with("& exit 3010\"") && exit.reboot().contains(&3010)
            }
            _ => false,
        })
        .count();
    assert_eq!(exits_3010, 1);
}

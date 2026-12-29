//! Tests of the decision that ends the wait, and of the registry reads on the
//! Windows that runs them. `deployment/tests.rs` drives the wait in a run.

use deployarr_core::end_state::EndState;
use deployarr_core::store::Vars;

use super::{SetupState, SetupValues, WindowsSetup, end_state};

/// The image states that Microsoft's Windows Setup states page documents.
const IMAGE_STATES: [&str; 6] = [
    "IMAGE_STATE_COMPLETE",
    "IMAGE_STATE_UNDEPLOYABLE",
    "IMAGE_STATE_GENERALIZE_RESEAL_TO_OOBE",
    "IMAGE_STATE_GENERALIZE_RESEAL_TO_AUDIT",
    "IMAGE_STATE_SPECIALIZE_RESEAL_TO_OOBE",
    "IMAGE_STATE_SPECIALIZE_RESEAL_TO_AUDIT",
];

#[test]
fn one_image_state_ends_the_wait_in_each_end_state_and_only_when_setup_does_not_run() {
    for (end_state, ends) in [
        (EndState::ReadyToUse, "IMAGE_STATE_COMPLETE"),
        (
            EndState::CustomerOobe,
            "IMAGE_STATE_SPECIALIZE_RESEAL_TO_AUDIT",
        ),
    ] {
        let states = IMAGE_STATES.into_iter().map(Some).chain([None]);
        for image_state in states {
            for in_progress in [Some(0), Some(1), None] {
                let values = SetupValues {
                    image_state: image_state.map(str::to_owned),
                    in_progress,
                };
                assert_eq!(
                    values.finished(end_state),
                    image_state == Some(ends) && in_progress == Some(0),
                    "{end_state:?}: {values}"
                );
            }
        }
    }
}

#[test]
fn the_end_state_comes_from_its_variable() {
    let with = |value: &str| {
        let mut vars = Vars::new();
        vars.apply_default("EndState".parse().expect("a name"), value)
            .expect("set EndState");
        end_state(&vars)
    };
    assert_eq!(with("ReadyToUse"), Some(EndState::ReadyToUse));
    assert_eq!(with("CustomerOobe"), Some(EndState::CustomerOobe));
    assert_eq!(with("Other"), None);
    assert_eq!(end_state(&Vars::new()), None);
}

/// The Windows that runs the tests has both values, and its Setup is over.
#[test]
fn both_values_are_read_from_the_registry() {
    let values = WindowsSetup.read().expect("read the values");
    assert!(
        values
            .image_state
            .as_deref()
            .is_some_and(|state| state.starts_with("IMAGE_STATE_")),
        "{values}"
    );
    assert_eq!(values.in_progress, Some(0), "{values}");
}

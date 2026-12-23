//! The JSON form of `CheckInputs`, the save check's catalog, images, and
//! readiness defaults, which the server writes and the web UI reads.

use deployarr_core::action::{CheckMode, ReadinessDefaults};
use deployarr_core::catalog::Catalog;
use deployarr_core::image::{ImageFacts, Images, InstallationType};
use deployarr_core::save::CheckInputs;
use serde_json::json;

fn inputs() -> CheckInputs {
    let catalog: Catalog = serde_json::from_value(json!({
        "acme.autopilot": { "step_kinds": { "register": {
            "label": "Register with Autopilot",
            "run_in": "full_os",
            "availability": "enabled",
            "config": { "current": 1, "versions": { "1": {} } },
        } } },
    }))
    .unwrap();
    let mut images = Images::new();
    images.insert(
        "win11-24h2-pro-x64".parse().unwrap(),
        ImageFacts {
            installation_type: InstallationType::Client,
            build: 26100,
        },
    );
    images.insert(
        "ws2025-core-x64".parse().unwrap(),
        ImageFacts {
            installation_type: InstallationType::ServerCore,
            build: 26100,
        },
    );
    let mut readiness = ReadinessDefaults::default();
    readiness.server.tpm_2_0 = CheckMode::Fail;
    readiness.windows_11.memory.min_mib = 8192;
    CheckInputs {
        catalog,
        images,
        readiness,
    }
}

#[test]
fn check_inputs_round_trip_through_their_json_form() {
    let inputs = inputs();

    let written = serde_json::to_value(&inputs).unwrap();

    assert_eq!(
        written["images"],
        json!({
            "win11-24h2-pro-x64": { "installation_type": "client", "build": 26100 },
            "ws2025-core-x64": { "installation_type": "server_core", "build": 26100 },
        })
    );
    assert_eq!(
        written["catalog"]["acme.autopilot"]["step_kinds"]["register"]["run_in"],
        "full_os"
    );
    assert_eq!(written["readiness"]["server"]["tpm_2_0"], "fail");
    assert_eq!(
        written["readiness"]["windows_11"]["memory"],
        json!({ "min_mib": 8192, "mode": "fail" })
    );
    let read: CheckInputs = serde_json::from_value(written).unwrap();
    assert_eq!(read, inputs);
}

#[test]
fn the_default_inputs_are_empty_with_the_built_in_readiness_defaults() {
    let inputs = CheckInputs::default();

    assert_eq!(inputs.catalog, Catalog::default());
    assert!(inputs.images.is_empty());
    assert_eq!(inputs.readiness, ReadinessDefaults::default());
    let written = serde_json::to_value(&inputs).unwrap();
    assert_eq!(written["catalog"], json!({}));
    assert_eq!(written["images"], json!({}));
    assert_eq!(
        serde_json::from_value::<CheckInputs>(written).unwrap(),
        inputs
    );
}

#[test]
fn check_inputs_refuse_an_unknown_field() {
    let mut written = serde_json::to_value(CheckInputs::default()).unwrap();
    written["extra"] = json!(1);
    assert!(serde_json::from_value::<CheckInputs>(written).is_err());

    let mut written = serde_json::to_value(inputs()).unwrap();
    written["images"]["win11-24h2-pro-x64"]["edition"] = json!("Pro");
    assert!(serde_json::from_value::<CheckInputs>(written).is_err());

    let mut written = serde_json::to_value(CheckInputs::default()).unwrap();
    written["images"] = json!({ "win11": { "installation_type": "Client", "build": 1 } });
    assert!(serde_json::from_value::<CheckInputs>(written).is_err());
}

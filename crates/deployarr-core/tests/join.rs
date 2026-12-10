//! The check of a join profile against the images that a sequence names. A
//! sequence that counts as Server may use only `Workgroup` and `Domain`
//! profiles.

use std::collections::BTreeMap;

use deployarr_core::addon::AddOnRef;
use deployarr_core::image::{ImageFacts, Images, InstallationType};
use deployarr_core::join::{
    JoinImageError, JoinProfile, check_join_profile_images, join_profile_default,
};
use deployarr_core::sequence::AuthoredSequence;
use serde_json::{Value, json};

const WINDOWS_11: &str = "win11-24h2-pro-x64";
const WINDOWS_10: &str = "win10-22h2-pro-x64";
const SERVER: &str = "server-2025-std-x64";
const SERVER_CORE: &str = "server-2025-core-x64";

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn meta(n: u32) -> Value {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

/// An `apply_os_image` step, node `n`, for the image.
fn image_step(n: u32, image: &str) -> Value {
    json!({
        "step": {
            "meta": meta(n),
            "run_in": "win_pe",
            "action": { "apply_os_image": { "image": image } },
        },
    })
}

fn disabled(mut step: Value) -> Value {
    step["step"]["meta"]["enabled"] = json!(false);
    step
}

fn behind_a_condition(mut step: Value) -> Value {
    step["step"]["meta"]["condition"] = json!({ "var": { "name": "AssetTag", "test": "exists" } });
    step
}

/// A sequence with these default variables and children of its root.
fn sequence_with(default_vars: Value, children: Vec<Value>) -> AuthoredSequence {
    let document = json!({
        "schema_version": 1,
        "id": "TEST",
        "version": 1,
        "name": "Test",
        "default_vars": default_vars,
        "root": { "meta": meta(1), "children": children },
    });
    AuthoredSequence::from_json(&document.to_string()).expect("the document parses")
}

/// A sequence with an `apply_os_image` step for each image, from node 2 on.
fn sequence(images: &[&str]) -> AuthoredSequence {
    sequence_with(
        json!([]),
        (2..)
            .zip(images)
            .map(|(n, image)| image_step(n, image))
            .collect(),
    )
}

fn images() -> Images {
    let image = |installation_type, build| ImageFacts {
        installation_type,
        build,
    };
    Images::from([
        (
            WINDOWS_11.parse().expect("a valid image name"),
            image(InstallationType::Client, 26100),
        ),
        (
            WINDOWS_10.parse().expect("a valid image name"),
            image(InstallationType::Client, 19041),
        ),
        (
            SERVER.parse().expect("a valid image name"),
            image(InstallationType::Server, 26100),
        ),
        (
            SERVER_CORE.parse().expect("a valid image name"),
            image(InstallationType::ServerCore, 26100),
        ),
    ])
}

fn profile(json: Value) -> JoinProfile {
    serde_json::from_value(json).expect("the profile parses")
}

fn workgroup() -> JoinProfile {
    profile(json!({ "workgroup": { "name": "WORKGROUP" } }))
}

fn domain() -> JoinProfile {
    profile(json!({
        "domain": {
            "domain": "lab.example",
            "ou": null,
            "account": "LAB\\join",
            "password": "lab-join-password",
        },
    }))
}

fn entra() -> JoinProfile {
    profile(json!({
        "add_on": {
            "kind": { "addon": "deployarr.entra-join", "kind": "bulk-enrollment" },
            "config_version": 1,
            "config": {},
        },
    }))
}

fn bulk_enrollment() -> AddOnRef {
    AddOnRef {
        addon: "deployarr.entra-join".parse().expect("a valid add-on ID"),
        kind: "bulk-enrollment".parse().expect("a valid kind ID"),
    }
}

fn server_add_on_join(image: &str, installation_type: InstallationType) -> JoinImageError {
    JoinImageError::ServerAddOnJoin {
        image: image.parse().expect("a valid image name"),
        installation_type,
        profile: "Entra".into(),
        kind: bulk_enrollment(),
    }
}

#[test]
fn an_add_on_join_profile_for_a_server_image_fails() {
    let result = check_join_profile_images(&sequence(&[SERVER]), &images(), "Entra", &entra());

    let error = result.expect_err("a Server image cannot use an add-on's join profile");
    assert_eq!(error, server_add_on_join(SERVER, InstallationType::Server));
    assert_eq!(
        error.to_string(),
        "an `apply_os_image` step names the image `server-2025-std-x64`, whose installation type is `Server`, and a Server image can use only `workgroup` and `domain` join profiles, not the profile \"Entra\" of the join kind `bulk-enrollment` of `deployarr.entra-join`"
    );
}

#[test]
fn an_add_on_join_profile_for_a_server_core_image_beside_a_client_image_fails() {
    let sequence = sequence_with(
        json!([]),
        vec![
            behind_a_condition(image_step(2, WINDOWS_11)),
            behind_a_condition(image_step(3, SERVER_CORE)),
        ],
    );

    assert_eq!(
        check_join_profile_images(&sequence, &images(), "Entra", &entra()),
        Err(server_add_on_join(
            SERVER_CORE,
            InstallationType::ServerCore
        ))
    );
}

#[test]
fn workgroup_and_domain_profiles_pass_for_a_server_image() {
    for profile in [workgroup(), domain()] {
        assert_eq!(
            check_join_profile_images(&sequence(&[SERVER]), &images(), "Base", &profile),
            Ok(()),
            "{profile:?}"
        );
    }
}

#[test]
fn every_profile_passes_for_a_sequence_with_only_client_images() {
    for images_named in [&[WINDOWS_11][..], &[WINDOWS_11, WINDOWS_10], &[]] {
        for profile in [workgroup(), domain(), entra()] {
            assert_eq!(
                check_join_profile_images(&sequence(images_named), &images(), "Any", &profile),
                Ok(()),
                "{images_named:?} {profile:?}"
            );
        }
    }
}

#[test]
fn a_disabled_apply_os_image_step_does_not_make_a_sequence_count_as_server() {
    let sequence = sequence_with(
        json!([]),
        vec![image_step(2, WINDOWS_11), disabled(image_step(3, SERVER))],
    );

    assert_eq!(
        check_join_profile_images(&sequence, &images(), "Entra", &entra()),
        Ok(())
    );
}

#[test]
fn an_image_with_no_facts_does_not_make_a_sequence_count_as_server() {
    assert_eq!(
        check_join_profile_images(&sequence(&["unknown-image"]), &images(), "Entra", &entra()),
        Ok(())
    );
}

/// The save of a sequence, as the server runs it: the check reads the profile
/// that the sequence's `JoinProfile` default names, when the server holds one
/// of that name. Otherwise the save check has no profile to check.
fn save(
    sequence: &AuthoredSequence,
    profiles: &BTreeMap<&str, JoinProfile>,
) -> Result<(), JoinImageError> {
    match join_profile_default(sequence).and_then(|name| Some((name, profiles.get(name)?))) {
        None => Ok(()),
        Some((name, profile)) => check_join_profile_images(sequence, &images(), name, profile),
    }
}

/// A sequence for a Server image whose `JoinProfile` default is `value`.
fn server_sequence_with_default(value: &str) -> AuthoredSequence {
    sequence_with(
        json!([{ "name": "joinprofile", "value": value }]),
        vec![image_step(2, SERVER)],
    )
}

#[test]
fn saving_a_server_sequence_whose_join_profile_default_names_an_add_on_profile_fails() {
    let profiles = BTreeMap::from([("Entra", entra()), ("Lab domain", domain())]);

    assert_eq!(
        save(&server_sequence_with_default("Entra"), &profiles),
        Err(server_add_on_join(SERVER, InstallationType::Server))
    );
    assert_eq!(
        save(&server_sequence_with_default("Lab domain"), &profiles),
        Ok(())
    );
    // With no default, the PC uses the built-in `Workgroup` profile.
    assert_eq!(save(&sequence(&[SERVER]), &profiles), Ok(()));
}

#[test]
fn a_join_profile_default_with_a_percent_sign_gives_the_save_check_no_profile() {
    for value in ["%SiteJoin%", "Entra%%"] {
        assert_eq!(
            join_profile_default(&server_sequence_with_default(value)),
            None,
            "{value}"
        );
    }
    assert_eq!(
        join_profile_default(&server_sequence_with_default("Entra")),
        Some("Entra")
    );
}

#[test]
fn the_check_after_lookup_catches_an_add_on_profile_that_a_default_reference_names() {
    // At save, `%SiteJoin%` names no profile, so the save check passes.
    let sequence = server_sequence_with_default("%SiteJoin%");
    let profiles = BTreeMap::from([("Entra", entra())]);
    assert_eq!(save(&sequence, &profiles), Ok(()));

    // After lookup, `SiteJoin` gives `Entra`, and the check reads that profile.
    assert_eq!(
        check_join_profile_images(&sequence, &images(), "Entra", &entra()),
        Err(server_add_on_join(SERVER, InstallationType::Server))
    );
}

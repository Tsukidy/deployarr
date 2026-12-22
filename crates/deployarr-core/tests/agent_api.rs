//! The serde forms of the agent API: the registration, its answer, the
//! content manifest, the credential, and the agent config file.

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::agent_api::{
    AgentConfig, Credential, CredentialError, FailedDeployment, ManifestEntry, RegisterAnswer,
    Registered, Registration, Sha256, Sha256Error,
};
use deployarr_core::image::Images;
use deployarr_core::lookup::{IdentityFact, IdentityKind, Resolver};
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::AuthoredSequence;
use deployarr_core::store::{Sensitivity, SetSource, Vars};
use serde_json::json;
use uuid::Uuid;

/// The SHA-256 of `abc`, from FIPS 180-2, appendix B.1.
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

const M1_SAMPLE: &str = include_str!("../../../tools/lab/m1/sequence.json");

#[test]
fn a_sha256_reads_and_writes_only_64_lowercase_hex_digits() {
    let hash: Sha256 = ABC.parse().unwrap();
    assert_eq!(hash.to_string(), ABC);
    assert_eq!(hash.as_bytes()[0], 0xba);
    assert_eq!(Sha256::from_bytes(*hash.as_bytes()), hash);
    assert_eq!(serde_json::to_value(hash).unwrap(), json!(ABC));
    for bad in [
        ABC.to_uppercase(),
        ABC[1..].to_owned(),
        format!("{ABC}0"),
        ABC.replace('a', "g"),
        String::new(),
    ] {
        assert_eq!(bad.parse::<Sha256>(), Err(Sha256Error), "{bad}");
        assert!(
            serde_json::from_value::<Sha256>(json!(bad)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_credential_is_64_lowercase_hex_digits_and_debug_hides_it() {
    let credential = Credential::from_random_bytes([0xab; 32]);
    let text = "ab".repeat(32);
    assert_eq!(credential.expose(), text);
    assert_eq!(serde_json::to_value(&credential).unwrap(), json!(text));
    assert_eq!(text.parse::<Credential>(), Ok(credential.clone()));
    assert_eq!(format!("{credential:?}"), "Credential(..)");
    for bad in [text.to_uppercase(), text[2..].to_owned(), String::new()] {
        assert_eq!(bad.parse::<Credential>(), Err(CredentialError), "{bad}");
    }
}

#[test]
fn a_registration_holds_the_pcs_identity_facts() {
    let registration: Registration = serde_json::from_value(json!({
        "identity": [
            { "kind": "mac", "value": "00:15:5D:01:02:03" },
            { "kind": "system_serial", "value": "SN-1" },
        ],
    }))
    .unwrap();
    assert_eq!(
        registration.identity,
        [
            IdentityFact {
                kind: IdentityKind::Mac,
                value: "00:15:5D:01:02:03".into()
            },
            IdentityFact {
                kind: IdentityKind::SystemSerial,
                value: "SN-1".into()
            },
        ]
    );
    for bad in [
        json!({ "identity": [{ "kind": "mac", "value": "x", "extra": 1 }] }),
        json!({ "identity": [{ "kind": "wwn", "value": "x" }] }),
        json!({ "identity": [], "extra": 1 }),
        json!({}),
    ] {
        assert!(
            serde_json::from_value::<Registration>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_registered_answer_reads_back_as_the_server_wrote_it() {
    let sequence = AuthoredSequence::from_json(M1_SAMPLE).unwrap();
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .unwrap();
    let mut variables = Vars::new();
    variables
        .set(
            "ComputerName".parse().unwrap(),
            "PC-042",
            Sensitivity::Plain,
            SetSource::Lookup(Resolver::PreStaged),
        )
        .unwrap();
    let answer = RegisterAnswer::Registered(Registered {
        deployment_id: Uuid::from_u128(0x0123_4567_89ab_4def_8123_4567_89ab_cdef),
        program,
        variables,
        manifest: vec![ManifestEntry {
            content: "append.ps1".parse().unwrap(),
            sha256: ABC.parse().unwrap(),
            size: 3,
        }],
        credential: Credential::from_random_bytes([1; 32]),
    });

    let written = serde_json::to_value(&answer).unwrap();

    let registered = &written["registered"];
    assert_eq!(
        registered["deployment_id"],
        "01234567-89ab-4def-8123-456789abcdef"
    );
    assert_eq!(registered["program"]["sequence_id"], "M1-THREE-RESTARTS");
    assert_eq!(
        registered["manifest"],
        json!([{ "content": "append.ps1", "sha256": ABC, "size": 3 }])
    );
    assert_eq!(registered["credential"], "01".repeat(32));
    assert_eq!(
        serde_json::from_value::<RegisterAnswer>(written).unwrap(),
        answer
    );
}

#[test]
fn the_other_answers_have_their_own_forms() {
    let id = Uuid::from_u128(1);
    for (answer, written) in [
        (RegisterAnswer::NoMatch, json!("no_match")),
        (
            RegisterAnswer::Ambiguous {
                macs: vec!["00:15:5D:01:02:03".into(), "00:15:5D:0A:0B:0C".into()],
            },
            json!({ "ambiguous": { "macs": ["00:15:5D:01:02:03", "00:15:5D:0A:0B:0C"] } }),
        ),
        (
            RegisterAnswer::Failed(FailedDeployment {
                deployment_id: id,
                error: "default_vars[0]: ...".into(),
            }),
            json!({ "failed": {
                "deployment_id": "00000000-0000-0000-0000-000000000001",
                "error": "default_vars[0]: ...",
            } }),
        ),
        (
            RegisterAnswer::Unreadable {
                path: "identity[0].kind".into(),
                message: "unknown variant".into(),
            },
            json!({ "unreadable": { "path": "identity[0].kind", "message": "unknown variant" } }),
        ),
    ] {
        assert_eq!(serde_json::to_value(&answer).unwrap(), written);
        assert_eq!(
            serde_json::from_value::<RegisterAnswer>(written).unwrap(),
            answer
        );
    }
}

#[test]
fn the_agent_config_holds_the_server_url_and_the_ca_certificate() {
    let config: AgentConfig = serde_json::from_value(json!({
        "server_url": "https://deploy.example.lan:8443",
        "ca_certificate": "-----BEGIN CERTIFICATE-----\n...\n-----END CERTIFICATE-----\n",
    }))
    .unwrap();
    assert_eq!(config.server_url, "https://deploy.example.lan:8443");
    assert!(
        serde_json::from_value::<AgentConfig>(json!({
            "server_url": "https://deploy.example.lan:8443",
            "ca_certificate": "",
            "extra": 1,
        }))
        .is_err()
    );
}

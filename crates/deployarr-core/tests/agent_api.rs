//! The serde forms of the agent API: the registration, its answer, the
//! content manifest, the credential, the events and the result, and the
//! agent config file.

use deployarr_core::action::{ActionKind, ReadinessDefaults};
use deployarr_core::agent_api::{
    AgentConfig, CaCertificate, CaCertificateError, Credential, CredentialError, DeploymentResult,
    DriverFile, DriverPackage, Event, EventBatch, Facts, FailedDeployment, ImageEntry,
    ManifestEntry, NumberedEvent, RegisterAnswer, Registered, Registration, ServerUrl,
    ServerUrlError, Severity, Sha256, Sha256Error, StepEnd,
};
use deployarr_core::deployment::DeploymentId;
use deployarr_core::image::{Images, InstallationType};
use deployarr_core::lookup::{IdentityFact, IdentityKind, Resolver};
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::{AuthoredSequence, NodeId};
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
fn an_unknown_fact_differs_from_a_false_or_an_empty_one() {
    let facts = |json: &str| serde_json::from_str::<Facts>(json).unwrap();
    let unknown = facts("{}");
    assert_eq!(unknown, Facts::default());
    for (known, null) in [
        (r#"{"is_vm": false}"#, r#"{"is_vm": null}"#),
        (r#"{"make": ""}"#, r#"{"make": null}"#),
        (r#"{"chassis_type": "absent"}"#, r#"{"chassis_type": null}"#),
        (r#"{"secure_boot": false}"#, r#"{"secure_boot": null}"#),
        (r#"{"disks": []}"#, r#"{"disks": null}"#),
        (r#"{"devices": []}"#, r#"{"devices": null}"#),
    ] {
        assert_eq!(facts(null), unknown, "{null}");
        let known = facts(known);
        assert_ne!(known, unknown);
        // The agent writes what the server reads.
        assert_eq!(facts(&serde_json::to_string(&known).unwrap()), known);
    }
}

/// An agent from before the disk number sends none.
#[test]
fn a_disk_without_a_number_still_parses() {
    let facts = |disk: &str| {
        let facts = format!(r#"{{"disks": [{disk}]}}"#);
        let facts: Facts = serde_json::from_str(&facts).unwrap();
        facts.disks.unwrap().remove(0)
    };
    let mut disk = facts(r#"{"size_bytes": 500, "bus_type": 17, "removable": false}"#);
    assert_eq!((disk.number, disk.size_bytes), (None, Some(500)));
    disk.number = Some(1);
    assert_eq!(facts(&serde_json::to_string(&disk).unwrap()), disk);
}

#[test]
fn a_registration_with_no_facts_is_written_as_the_m2_agent_writes_it() {
    let text = r#"{"identity":[{"kind":"mac","value":"00:15:5D:01:02:03"}]}"#;
    let registration: Registration = serde_json::from_str(text).unwrap();
    assert_eq!(
        (&registration.facts, registration.environment),
        (&None, None)
    );
    assert_eq!(serde_json::to_string(&registration).unwrap(), text);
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
    // An agent that sends no answers writes no `answers` field.
    assert!(registration.answers.is_empty());
    let written = serde_json::to_value(&registration).unwrap();
    assert_eq!(written.get("answers"), None);
    for bad in [
        json!({ "identity": [{ "kind": "mac", "value": "x", "extra": 1 }] }),
        json!({ "identity": [], "answers": { "ProductKey": "x" } }),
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
fn a_registrations_answers_read_back_and_its_debug_text_leaves_them_out() {
    let written = json!({ "identity": [], "answers": { "product_key": "W269N" } });
    let registration: Registration = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(serde_json::to_value(&registration).unwrap(), written);
    let debug = format!("{registration:?}");
    assert!(debug.contains("product_key"), "{debug}");
    assert!(!debug.contains("W269N"), "{debug}");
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
            "OSDComputerName".parse().unwrap(),
            "PC-042",
            Sensitivity::Plain,
            SetSource::Lookup(Resolver::PreStaged),
        )
        .unwrap();
    let answer = RegisterAnswer::Registered(Registered {
        deployment_id: DeploymentId(Uuid::from_u128(0x0123_4567_89ab_4def_8123_4567_89ab_cdef)),
        program,
        variables,
        manifest: vec![ManifestEntry {
            content: "append.ps1".parse().unwrap(),
            sha256: ABC.parse().unwrap(),
            size: 3,
        }],
        drivers: vec![DriverPackage {
            name: "NetKVM/w11".parse().unwrap(),
            files: vec![DriverFile {
                path: "x64/netkvm.sys".parse().unwrap(),
                sha256: ABC.parse().unwrap(),
                size: 3,
            }],
        }],
        images: vec![
            ImageEntry {
                name: "win11-24h2-pro-x64".parse().unwrap(),
                sha256: ABC.parse().unwrap(),
                size: 3,
                installation_type: InstallationType::Client,
                build: 26100,
                edition_id: Some("Professional".into()),
                recovery_partition_size: Some(849_779_424),
            },
            ImageEntry {
                name: "custom".parse().unwrap(),
                sha256: ABC.parse().unwrap(),
                size: 3,
                installation_type: InstallationType::ServerCore,
                build: 20348,
                edition_id: None,
                recovery_partition_size: None,
            },
        ],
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
    assert_eq!(
        registered["drivers"],
        json!([{
            "name": "NetKVM/w11",
            "files": [{ "path": "x64/netkvm.sys", "sha256": ABC, "size": 3 }],
        }])
    );
    // An unknown value is written as `null`, not left out.
    assert_eq!(
        registered["images"],
        json!([
            {
                "name": "win11-24h2-pro-x64",
                "sha256": ABC,
                "size": 3,
                "installation_type": "client",
                "build": 26100,
                "edition_id": "Professional",
                "recovery_partition_size": 849_779_424,
            },
            {
                "name": "custom",
                "sha256": ABC,
                "size": 3,
                "installation_type": "server_core",
                "build": 20348,
                "edition_id": null,
                "recovery_partition_size": null,
            },
        ])
    );
    assert_eq!(registered["credential"], "01".repeat(32));
    assert_eq!(
        serde_json::from_value::<RegisterAnswer>(written).unwrap(),
        answer
    );
}

#[test]
fn a_driver_package_with_a_bad_path_does_not_parse() {
    let package = |name: &str, path: &str| {
        serde_json::from_value::<DriverPackage>(json!({
            "name": name,
            "files": [{ "path": path, "sha256": ABC, "size": 3 }],
        }))
    };
    for name in ["NetKVM/w11", "."] {
        let read = package(name, "x64/netkvm.sys").unwrap();
        assert_eq!(read.name.as_str(), name);
    }
    for (name, path) in [
        ("lan", r"..\..\a.sys"),
        ("lan", "."),
        ("a:b", "a.sys"),
        ("..", "a.sys"),
        ("./lan", "a.sys"),
        ("", "a.sys"),
    ] {
        assert!(package(name, path).is_err(), "{name:?} {path:?}");
    }
}

#[test]
fn the_other_answers_have_their_own_forms() {
    let id = DeploymentId(Uuid::from_u128(1));
    let spec = json!({ "id": "order-number", "title": "Order number", "field": [
        { "key": "order_no", "label": "Type it", "max_len": 9 },
    ] });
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
            RegisterAnswer::Running { deployment_id: id },
            json!({ "running": { "deployment_id": "00000000-0000-0000-0000-000000000001" } }),
        ),
        (
            RegisterAnswer::Prompt {
                spec: serde_json::from_value(spec.clone()).unwrap(),
                error: None,
            },
            json!({ "prompt": { "spec": spec } }),
        ),
        (
            RegisterAnswer::Prompt {
                spec: serde_json::from_value(spec.clone()).unwrap(),
                error: Some("too long".into()),
            },
            json!({ "prompt": { "spec": spec, "error": "too long" } }),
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
fn an_event_batch_numbers_each_step_start_step_end_and_log_line() {
    let node = NodeId(Uuid::from_u128(2));
    let written = json!({ "events": [
        { "number": 0, "event": { "step_start": {
            "node": "00000000-0000-0000-0000-000000000002",
            "kind": "run_powershell",
            "templates": ["%OSDComputerName%"],
        } } },
        { "number": 1, "event": { "log": {
            "node": "00000000-0000-0000-0000-000000000002",
            "severity": "warning",
            "text": "a line",
        } } },
        { "number": 2, "event": { "step_end": {
            "node": "00000000-0000-0000-0000-000000000002",
            "end": { "failed": { "reason": "the step failed with code 5" } },
        } } },
        { "number": 3, "event": { "step_end": {
            "node": "00000000-0000-0000-0000-000000000002",
            "end": { "reboot": { "rerun": true } },
        } } },
        { "number": 4, "event": { "step_end": {
            "node": "00000000-0000-0000-0000-000000000002",
            "end": "succeeded",
        } } },
    ] });
    let batch = EventBatch {
        events: vec![
            NumberedEvent {
                number: 0,
                event: Event::StepStart {
                    node,
                    kind: ActionKind::RunPowerShell,
                    templates: vec!["%OSDComputerName%".into()],
                    truncated: false,
                },
            },
            NumberedEvent {
                number: 1,
                event: Event::Log {
                    node,
                    severity: Severity::Warning,
                    text: "a line".into(),
                    truncated: false,
                },
            },
            NumberedEvent {
                number: 2,
                event: Event::StepEnd {
                    node,
                    end: StepEnd::Failed {
                        reason: "the step failed with code 5".into(),
                        truncated: false,
                    },
                },
            },
            NumberedEvent {
                number: 3,
                event: Event::StepEnd {
                    node,
                    end: StepEnd::Reboot { rerun: true },
                },
            },
            NumberedEvent {
                number: 4,
                event: Event::StepEnd {
                    node,
                    end: StepEnd::Succeeded,
                },
            },
        ],
    };
    assert_eq!(serde_json::to_value(&batch).unwrap(), written);
    assert_eq!(
        serde_json::from_value::<EventBatch>(written).unwrap(),
        batch
    );
    // An event without its number, or with a field it does not have, is
    // refused.
    for bad in [
        json!({ "events": [{ "event": { "log": {
            "node": "00000000-0000-0000-0000-000000000002",
            "severity": "info",
            "text": "a line",
        } } }] }),
        json!({ "events": [{ "number": 0, "event": { "log": {
            "node": "00000000-0000-0000-0000-000000000002",
            "severity": "info",
            "text": "a line",
            "extra": 1,
        } } }] }),
        json!({ "events": [{ "number": -1, "event": { "log": {
            "node": "00000000-0000-0000-0000-000000000002",
            "severity": "debug",
            "text": "a line",
        } } }] }),
    ] {
        assert!(
            serde_json::from_value::<EventBatch>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_shortened_event_is_marked_and_an_event_without_the_mark_is_whole() {
    let node = "00000000-0000-0000-0000-000000000002";
    for (mut written, fields) in [
        (
            json!({ "step_start": { "node": node, "kind": "run_command", "templates": ["cmd"] } }),
            "/step_start",
        ),
        (
            json!({ "step_end": { "node": node, "end": { "failed": { "reason": "it" } } } }),
            "/step_end/end/failed",
        ),
        (
            json!({ "log": { "node": node, "severity": "info", "text": "a line" } }),
            "/log",
        ),
    ] {
        // The form that an agent without the mark sent and the server stored.
        let whole: Event = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(serde_json::to_value(&whole).unwrap(), written);

        written.pointer_mut(fields).unwrap()["truncated"] = json!(true);
        let shortened: Event = serde_json::from_value(written.clone()).unwrap();
        assert_ne!(shortened, whole);
        assert_eq!(serde_json::to_value(&shortened).unwrap(), written);
    }
}

#[test]
fn an_action_kind_is_written_as_its_actions_tag() {
    for (kind, tag) in [
        (ActionKind::RunCommand, "run_command"),
        (ActionKind::RunPowerShell, "run_powershell"),
        (ActionKind::ApplyOsImage, "apply_os_image"),
        (ActionKind::EnableBitLocker, "enable_bitlocker"),
        (ActionKind::SuspendBitLocker, "suspend_bitlocker"),
        (
            ActionKind::AddProvisioningPackage,
            "add_provisioning_package",
        ),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(tag));
    }
    for kind in ActionKind::ALL {
        let written = serde_json::to_value(kind).unwrap();
        assert_eq!(
            serde_json::from_value::<ActionKind>(written).unwrap(),
            *kind
        );
    }
}

#[test]
fn a_deployment_id_reads_only_the_guid_forms_of_a_task_sequence() {
    let id = DeploymentId(Uuid::from_u128(0xe2b6a5f1_4c3d_4b2a_9f8e_7d6c5b4a3f21));
    let failed = |text: &str| json!({ "failed": { "deployment_id": text, "error": "e" } });
    let running = |text: &str| json!({ "running": { "deployment_id": text } });
    for text in [
        "e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21",
        "E2B6A5F1-4C3D-4B2A-9F8E-7D6C5B4A3F21",
        "{e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21}",
        "{E2B6A5F1-4C3D-4B2A-9F8E-7D6C5B4A3F21}",
    ] {
        assert_eq!(
            serde_json::from_value::<RegisterAnswer>(failed(text)).unwrap(),
            RegisterAnswer::Failed(FailedDeployment {
                deployment_id: id,
                error: "e".into(),
            }),
            "{text}"
        );
        assert_eq!(
            serde_json::from_value::<RegisterAnswer>(running(text)).unwrap(),
            RegisterAnswer::Running { deployment_id: id },
            "{text}"
        );
        assert_eq!(
            serde_json::from_value::<DeploymentId>(json!(text)).unwrap(),
            id
        );
    }
    for text in [
        "urn:uuid:e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21",
        "e2b6a5f14c3d4b2a9f8e7d6c5b4a3f21",
    ] {
        for written in [failed(text), running(text)] {
            assert!(
                serde_json::from_value::<RegisterAnswer>(written.clone()).is_err(),
                "{written}"
            );
        }
        assert!(serde_json::from_value::<DeploymentId>(json!(text)).is_err());
    }
}

#[test]
fn a_deployment_result_is_succeeded_or_failed_with_a_reason() {
    for (result, written) in [
        (DeploymentResult::Succeeded, json!("succeeded")),
        (
            DeploymentResult::Failed {
                reason: "step 3 failed".into(),
            },
            json!({ "failed": { "reason": "step 3 failed" } }),
        ),
    ] {
        assert_eq!(serde_json::to_value(&result).unwrap(), written);
        assert_eq!(
            serde_json::from_value::<DeploymentResult>(written).unwrap(),
            result
        );
    }
    assert!(serde_json::from_value::<DeploymentResult>(json!("running")).is_err());
}

#[test]
fn a_registered_answer_refuses_a_deployment_id_in_the_urn_or_simple_form() {
    let program = plan(
        &AuthoredSequence::from_json(M1_SAMPLE).unwrap(),
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .unwrap();
    let answer = RegisterAnswer::Registered(Registered {
        deployment_id: DeploymentId(Uuid::from_u128(0xe2b6a5f1_4c3d_4b2a_9f8e_7d6c5b4a3f21)),
        program,
        variables: Vars::new(),
        manifest: vec![],
        drivers: vec![],
        images: vec![],
        credential: Credential::from_random_bytes([1; 32]),
    });
    let written = serde_json::to_value(&answer).unwrap();
    // An answer with no driver packages or no images leaves the field out.
    assert_eq!(written["registered"].get("drivers"), None);
    assert_eq!(written["registered"].get("images"), None);
    for (text, reads) in [
        ("{E2B6A5F1-4C3D-4B2A-9F8E-7D6C5B4A3F21}", true),
        ("E2B6A5F1-4C3D-4B2A-9F8E-7D6C5B4A3F21", true),
        ("urn:uuid:e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21", false),
        ("e2b6a5f14c3d4b2a9f8e7d6c5b4a3f21", false),
    ] {
        let mut changed = written.clone();
        changed["registered"]["deployment_id"] = json!(text);
        let read = serde_json::from_value::<RegisterAnswer>(changed);
        if reads {
            assert_eq!(read.unwrap(), answer, "{text}");
        } else {
            assert!(read.is_err(), "{text}");
        }
    }
}

/// A PEM block in the form that the server's CA writes.
const CA_PEM: &str =
    "-----BEGIN CERTIFICATE-----\nMIIBkTCB+6ADAgECAhQ=\nAbCd/+==\n-----END CERTIFICATE-----\n";

#[test]
fn the_agent_config_holds_the_server_url_and_the_ca_certificate() {
    let config: AgentConfig = serde_json::from_value(json!({
        "server_url": "https://deploy.example.lan:8443",
        "ca_certificate": CA_PEM,
    }))
    .unwrap();
    assert_eq!(
        config.server_url.as_str(),
        "https://deploy.example.lan:8443"
    );
    assert_eq!(config.ca_certificate.pem(), CA_PEM);
    assert_eq!(
        serde_json::to_value(&config).unwrap(),
        json!({ "server_url": "https://deploy.example.lan:8443", "ca_certificate": CA_PEM })
    );
    for refused in [
        json!({ "server_url": "https://deploy.example.lan:8443", "ca_certificate": CA_PEM, "extra": 1 }),
        json!({ "server_url": "http://deploy.example.lan:8443", "ca_certificate": CA_PEM }),
        json!({ "server_url": "https://deploy.example.lan:8443", "ca_certificate": "" }),
    ] {
        assert!(
            serde_json::from_value::<AgentConfig>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_server_url_is_https_and_a_host_with_an_optional_port() {
    for (url, written, host) in [
        (
            "https://deploy.example.lan:8443",
            "https://deploy.example.lan:8443",
            "deploy.example.lan",
        ),
        (
            "https://DEPLOY.example.lan/",
            "https://DEPLOY.example.lan",
            "DEPLOY.example.lan",
        ),
        (
            "https://192.0.2.10:8443/",
            "https://192.0.2.10:8443",
            "192.0.2.10",
        ),
        (
            "https://[2001:db8::10]:8443",
            "https://[2001:db8::10]:8443",
            "2001:db8::10",
        ),
        ("https://[::1]", "https://[::1]", "::1"),
        (
            "https://localhost:65535",
            "https://localhost:65535",
            "localhost",
        ),
    ] {
        let parsed: ServerUrl = url.parse().unwrap();
        assert_eq!((parsed.as_str(), parsed.host()), (written, host), "{url}");
        assert_eq!(parsed.to_string(), written);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), json!(written));
    }
    for bad in [
        "http://deploy.example.lan:8443",
        "https://deploy.example.lan:8443/api",
        "https://deploy.example.lan:8443?x=1",
        "https://deploy.example.lan:8443#top",
        "https://user@deploy.example.lan:8443",
        "https://deploy.example.lan:",
        "https://deploy.example.lan:+8443",
        "https://deploy.example.lan:65536",
        "https://deploy..example.lan",
        "https://-deploy.example.lan",
        "https://[2001:db8::zz]:8443",
        "https://2001:db8::10",
        "https://",
        "deploy.example.lan:8443",
        "not a url",
        "",
    ] {
        assert_eq!(bad.parse::<ServerUrl>(), Err(ServerUrlError), "{bad}");
        assert!(
            serde_json::from_value::<ServerUrl>(json!(bad)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_ca_certificate_is_one_pem_certificate_block() {
    let certificate: CaCertificate = CA_PEM.parse().unwrap();
    assert_eq!(certificate.pem(), CA_PEM);
    let crlf = CA_PEM.replace('\n', "\r\n");
    assert_eq!(crlf.parse::<CaCertificate>().unwrap().pem(), crlf);
    for bad in [
        String::new(),
        "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n".to_owned(),
        CA_PEM.replace("CERTIFICATE", "PRIVATE KEY"),
        CA_PEM.replace("AbCd", "Ab.d"),
        format!("{CA_PEM}{CA_PEM}"),
        CA_PEM.replace("-----END CERTIFICATE-----\n", ""),
        "/etc/deployarr/ca.pem".to_owned(),
    ] {
        assert_eq!(
            bad.parse::<CaCertificate>(),
            Err(CaCertificateError),
            "{bad}"
        );
        assert!(
            serde_json::from_value::<CaCertificate>(json!(bad)).is_err(),
            "{bad}"
        );
    }
}

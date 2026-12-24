//! Tests of the answer to a registration, of the file beside the state file,
//! and of the install form that registers, with a fake registration. CI runs
//! them on its Windows job. `tests/service.rs` registers with a test HTTPS
//! server.

use deployarr_core::action::{ContentRef, ReadinessDefaults};
use deployarr_core::agent_api::{
    Credential, FailedDeployment, ManifestEntry, RegisterAnswer, Registered, Sha256,
};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::AuthoredSequence;
use deployarr_core::store::Vars;
use deployarr_engine::{DeploymentId, FileStorage, load};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use serde_json::Value as Json;
use uuid::Uuid;

use super::{RegisterError, ServerFile, ServerFileError, answer};
use crate::content::Content;
use crate::deployment::{CreateError, Ended, Paths, create, create_from_server, run};
use crate::reboot::Reboot;
use crate::service::ServiceControl;
use crate::testing::{TestDir, command, sequence};

const MACS: [&str; 2] = ["00:15:5D:01:02:03", "00:15:5D:0A:0B:0C"];

fn macs() -> Vec<String> {
    MACS.iter().map(|mac| (*mac).to_owned()).collect()
}

fn deployment_id() -> DeploymentId {
    DeploymentId(Uuid::from_u128(0x1111_2222_3333_4444_8555_6666_7777_8888))
}

fn credential() -> Credential {
    Credential::from_random_bytes([0x5a; 32])
}

/// A deployment of these steps as the server sends it, with the variable
/// `Greeting` set to `hello`.
fn registered(children: Vec<Json>) -> Registered {
    let sequence = AuthoredSequence::from_json(&sequence(children)).expect("the sequence parses");
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans");
    let mut variables = Vars::new();
    variables
        .apply_default("Greeting".parse().expect("a name"), "hello")
        .expect("set Greeting");
    let content: ContentRef = "scripts/a.ps1".parse().expect("a ContentRef");
    Registered {
        deployment_id: deployment_id(),
        program,
        variables,
        manifest: vec![ManifestEntry {
            content,
            sha256: Sha256::from_bytes([3; 32]),
            size: 12,
        }],
        credential: credential(),
    }
}

fn body(answer: &RegisterAnswer) -> Vec<u8> {
    serde_json::to_vec(answer).expect("write the answer")
}

#[test]
fn a_registered_answer_is_the_deployment_to_run() {
    let sent = registered(vec![]);
    for status in [200, 201] {
        let got = answer(
            status,
            &body(&RegisterAnswer::Registered(sent.clone())),
            &macs(),
        )
        .expect("the answer holds a deployment");
        assert_eq!(got, sent);
    }
}

#[test]
fn a_no_match_names_each_mac_address_that_the_agent_sent() {
    let error =
        answer(404, &body(&RegisterAnswer::NoMatch), &macs()).expect_err("no match is an error");
    assert!(
        matches!(&error, RegisterError::NoMatch { macs: sent } if *sent == macs()),
        "{error:?}"
    );
    let text = error.to_string();
    for mac in MACS {
        assert!(text.contains(mac), "{text}");
    }
}

#[test]
fn every_other_answer_is_an_error_that_says_why() {
    let other = deployment_id();
    let cases = [
        (
            409,
            RegisterAnswer::Ambiguous {
                macs: vec![MACS[1].to_owned()],
            },
            MACS[1].to_owned(),
        ),
        (
            409,
            RegisterAnswer::Running {
                deployment_id: other,
            },
            other.0.to_string(),
        ),
        (
            201,
            RegisterAnswer::Failed(FailedDeployment {
                deployment_id: other,
                error: "the default `A` fails".to_owned(),
            }),
            "the default `A` fails".to_owned(),
        ),
        (
            422,
            RegisterAnswer::Unreadable {
                path: "identity".to_owned(),
                message: "missing".to_owned(),
            },
            "`identity`".to_owned(),
        ),
    ];
    for (status, sent, named) in cases {
        let error = answer(status, &body(&sent), &macs()).expect_err("the answer is an error");
        let text = error.to_string();
        assert!(text.contains(&named), "{text}");
    }
}

/// An answer that does not parse names its place, and none of its text,
/// which can hold the credential.
#[test]
fn an_answer_that_does_not_parse_holds_none_of_the_body() {
    let secret = credential().expose();
    let text = format!("{{\"registered\": {{\"credential\": \"{secret}\"");
    let error = answer(201, text.as_bytes(), &macs()).expect_err("the answer is cut short");
    assert!(
        matches!(error, RegisterError::Unparsable { status: 201, .. }),
        "{error:?}"
    );
    assert!(!error.to_string().contains(&secret), "{error}");
    let error = answer(502, b"<html>bad gateway</html>", &macs()).expect_err("not an answer");
    assert!(matches!(error, RegisterError::Status(502)), "{error:?}");
}

#[test]
fn the_server_file_reads_back_what_was_written_and_hides_its_text() {
    let dir = TestDir::create("server-file");
    let path = dir.file(ServerFile::NAME);
    let sent = registered(vec![]);
    let file = ServerFile {
        credential: sent.credential,
        manifest: sent.manifest,
    };
    file.write(&path).expect("write the file");
    assert_eq!(ServerFile::read(&path).expect("read the file"), file);
    assert!(
        !dir.file("server.json.new").exists(),
        "the temporary file stays"
    );

    let secret = credential().expose();
    std::fs::write(&path, format!("{{\"credential\": \"{secret}\", \"x\": 1}}"))
        .expect("write a broken file");
    let error = ServerFile::read(&path).expect_err("an unknown field");
    assert!(matches!(error, ServerFileError::Parse { .. }), "{error:?}");
    assert!(!error.to_string().contains(&secret), "{error}");
}

/// A CA certificate in PEM form, which the agent config file holds.
fn ca_pem() -> String {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    params
        .distinguished_name
        .push(DnType::CommonName, "test CA");
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    let key = KeyPair::generate().expect("a CA key");
    params.self_signed(&key).expect("a CA certificate").pem()
}

/// An agent config file in `dir` for a server that the tests never reach.
fn config_file(dir: &TestDir) -> (std::path::PathBuf, String) {
    let text = format!(
        "server_url = \"https://127.0.0.1:9\"\nca_certificate = \"\"\"\n{}\"\"\"\n",
        ca_pem()
    );
    let path = dir.file("agent.toml");
    std::fs::write(&path, &text).expect("write the agent config file");
    (path, text)
}

#[test]
fn install_from_the_server_keeps_the_config_the_credential_and_the_first_state() {
    let dir = TestDir::create("install-server");
    let (config, text) = config_file(&dir);
    let paths = Paths::in_folder(dir.path());
    let sent = registered(vec![command(2, "cmd.exe /d /c exit 0")]);
    let mut seen = None;
    let deployment = create_from_server(&config, &paths, |config| {
        seen = Some(config.server_url.to_string());
        Ok(sent.clone())
    })
    .expect("create the deployment");
    assert_eq!(deployment, sent.deployment_id);
    assert_eq!(seen.as_deref(), Some("https://127.0.0.1:9"));
    assert_eq!(
        std::fs::read_to_string(paths.config_file()).expect("read the copy"),
        text
    );
    assert_eq!(
        ServerFile::read(&paths.server_file()).expect("read the server file"),
        ServerFile {
            credential: sent.credential.clone(),
            manifest: sent.manifest.clone(),
        }
    );
    assert_eq!(paths.server_file().parent(), Some(paths.state.as_path()));
    let state = load(&mut FileStorage::new(&paths.state))
        .expect("the state file loads")
        .expect("the state file exists");
    assert_eq!(state.deployment, sent.deployment_id);
    assert_eq!(state.program, sent.program);
    assert_eq!(state.vars, sent.variables);
    assert_eq!(state.pc.0, 0);
}

#[test]
fn a_no_match_leaves_no_state_credential_or_config() {
    let dir = TestDir::create("install-no-match");
    let (config, _) = config_file(&dir);
    let paths = Paths::in_folder(dir.path());
    let error = create_from_server(&config, &paths, |_| {
        Err(RegisterError::NoMatch { macs: macs() })
    })
    .expect_err("no match");
    assert!(
        matches!(error, CreateError::Register(RegisterError::NoMatch { .. })),
        "{error:?}"
    );
    for mac in MACS {
        assert!(error.to_string().contains(mac), "{error}");
    }
    assert!(!paths.root.exists(), "the Deployarr folder stays");
}

#[test]
fn install_from_the_server_does_not_register_beside_a_deployment() {
    let dir = TestDir::create("install-exists");
    let (config, _) = config_file(&dir);
    let paths = Paths::in_folder(dir.path());
    std::fs::write(dir.file("sequence.json"), sequence(vec![])).expect("write the sequence");
    create(&dir.file("sequence.json"), &paths).expect("create a local deployment");
    let error = create_from_server(&config, &paths, |_| -> Result<Registered, _> {
        panic!("the agent registered beside a deployment")
    })
    .expect_err("a deployment is there");
    assert!(matches!(error, CreateError::Exists(_)), "{error:?}");
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "the deployment is gone"
    );
}

#[test]
fn a_config_file_that_does_not_parse_fails_before_anything_is_written() {
    let dir = TestDir::create("install-bad-config");
    let config = dir.file("agent.toml");
    std::fs::write(&config, "server_url = \"http://plain\"\n").expect("write the file");
    let paths = Paths::in_folder(dir.path());
    let error = create_from_server(&config, &paths, |_| -> Result<Registered, _> {
        panic!("the agent registered with a broken config")
    })
    .expect_err("the file does not parse");
    assert!(matches!(error, CreateError::Config(_)), "{error:?}");
    assert!(!paths.root.exists(), "the Deployarr folder was made");
}

/// A [`Reboot`] that never sees a marker and never restarts.
struct NoReboot;

impl Reboot for NoReboot {
    fn marker_exists(&mut self) -> std::io::Result<bool> {
        Ok(false)
    }

    fn write_marker(&mut self) -> std::io::Result<()> {
        unreachable!("no step asks for a restart")
    }

    fn reboot(&mut self) -> std::io::Result<()> {
        unreachable!("no step asks for a restart")
    }
}

/// A [`ServiceControl`] that changes no service.
struct NoService;

impl ServiceControl for NoService {
    fn delete(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    fn set_demand_start(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The run of a deployment that the server sent uses the server's variables
/// and the files beside the state. Its steps read no content, so the run
/// sends nothing to the server.
#[test]
fn a_run_of_a_server_deployment_uses_the_variables_that_the_server_sent() {
    let dir = TestDir::create("run-server");
    let (config, _) = config_file(&dir);
    let paths = Paths::in_folder(dir.path());
    let out = dir.file("out.txt");
    let out = out.to_str().expect("the temp folder is valid UTF-8");
    let sent = registered(vec![command(
        2,
        &format!(r#"cmd.exe /d /c "echo %Greeting%> "{out}"""#),
    )]);
    create_from_server(&config, &paths, |_| Ok(sent.clone())).expect("create the deployment");
    let ended =
        run(&Content::Server, &paths, &mut NoReboot, &mut NoService).expect("the run finishes");
    assert_eq!(ended, Ended::Finished(sent.deployment_id));
    assert_eq!(
        std::fs::read_to_string(out)
            .expect("the step wrote the file")
            .trim_end(),
        "hello"
    );
    assert!(!paths.root.exists(), "the Deployarr folder stays");
}

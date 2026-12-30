//! The `DeployarrAgent` service runs a task sequence from a local file to the
//! end, and a second agent for the same deployment stops with an error. A
//! finished run deletes the service and the state folder. A failed run sets
//! the service to start on demand and keeps the state folder, and
//! `deployarr-agent remove` deletes both.
//!
//! `install --config` registers with a test HTTPS server, and the service
//! runs the deployment that the server sent with the content that it
//! downloads, also after its process dies and the service starts again, and
//! reports its events, its result, and its log to the server. A
//! registration that the server matches to no record installs nothing.
//!
//! One more test does the same with a real `deployarr-server`: the service
//! runs the deployment that the server planned from a pre-staged record, and
//! the admin API shows its events and its result.
//!
//! The tests install the service and run deployments at the agent's fixed
//! paths, so `cargo test` skips them. CI runs them on its Windows job with
//! `cargo test -p deployarr-agent --test service -- --ignored`. They need an
//! administrator, and no deployment at the fixed paths. The test with the
//! real server needs `deployarr-server.exe` beside the agent's exe, where
//! `cargo test --workspace` and `cargo build -p deployarr-server` put it.
//! They share the service and the paths, so they run one at a time.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deployarr_agent::content::ContentFolder;
use deployarr_agent::deployment::{self, LOG_FILE, Paths};
use deployarr_agent::folder;
use deployarr_agent::service;
use deployarr_core::action::ReadinessDefaults;
use deployarr_core::agent_api::{
    Credential, Event, EventBatch, ManifestEntry, RegisterAnswer, Registered, Registration, Sha256,
    StepEnd,
};
use deployarr_core::image::Images;
use deployarr_core::lookup::{IdentityFact, IdentityKind};
use deployarr_core::monitor::{DeploymentState, DeploymentSummary, StoredEvent};
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::sequence::AuthoredSequence;
use deployarr_core::store::Vars;
use deployarr_engine::{DeploymentId, FileStorage};
use serde_json::{Value as Json, json};
use sha2::Digest;

mod agent_api;
mod real_server;

const AGENT: &str = env!("CARGO_BIN_EXE_deployarr-agent");

/// How long the test waits for the service at each stage.
const WAIT: Duration = Duration::from_secs(180);

/// Held by each test, because the tests share the service and the paths.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

fn id_text(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

fn meta(n: u32) -> Json {
    json!({
        "id": id_text(n),
        "name": format!("Node {n}"),
        "enabled": true,
        "continue_on_error": false,
    })
}

fn step(n: u32, action: Json) -> Json {
    json!({ "step": { "meta": meta(n), "run_in": "full_os", "action": action } })
}

fn text(path: &Path) -> String {
    path.to_str()
        .expect("the temp folder is valid UTF-8")
        .to_owned()
}

/// The script of the `RunPowerShell` step. It says that it is waiting, waits
/// for the test to release it, and then writes its first argument to a file.
const SCRIPT: &str = "param($Text, $Out, $Waiting, $Release)\r
Set-Content -LiteralPath $Waiting -Value waiting\r
while (-not (Test-Path -LiteralPath $Release)) { Start-Sleep -Milliseconds 100 }\r
Set-Content -LiteralPath $Out -Value $Text -NoNewline\r
";

/// Deletes the service, the deployment, and the test folder at the end, and
/// releases the script, whether the test passed or not.
struct Cleanup {
    dir: PathBuf,
    paths: Paths,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("release"), "release");
        let _ = Command::new("sc.exe")
            .args(["delete", service::NAME])
            .output();
        let _ = std::fs::remove_dir_all(&self.paths.state);
        let _ = std::fs::remove_dir_all(&self.paths.scripts);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn agent(args: &[&str]) -> Output {
    let output = Command::new(AGENT)
        .args(args)
        .output()
        .expect("start the agent");
    println!(
        "deployarr-agent {args:?}: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// The output of `sc.exe <command> DeployarrAgent`.
fn sc(command: &str) -> String {
    let output = Command::new("sc.exe")
        .args([command, service::NAME])
        .output()
        .expect("run sc.exe");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Whether the service is installed. For a service that is not, `sc.exe
/// query` exits with error 1060, `ERROR_SERVICE_DOES_NOT_EXIST`, and prints
/// `FAILED 1060`.
fn installed() -> bool {
    let output = Command::new("sc.exe")
        .args(["query", service::NAME])
        .output()
        .expect("run sc.exe");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    !(output.status.code() == Some(1060) || text.contains("FAILED 1060"))
}

/// The fields of `sc.exe` output, such as `STATE` and `WIN32_EXIT_CODE`, each
/// with its value's words joined by one space.
fn fields(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            Some((name.trim().to_owned(), value))
        })
        .collect()
}

fn query() -> Vec<(String, String)> {
    fields(&sc("query"))
}

fn field(fields: &[(String, String)], name: &str) -> String {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

/// The text that the log gained after it was `from` bytes long.
fn log_since(log: &Path, from: usize) -> String {
    let bytes = std::fs::read(log).unwrap_or_default();
    String::from_utf8_lossy(bytes.get(from..).unwrap_or_default()).into_owned()
}

/// Waits until `done` holds. Fails with the log when `WAIT` passes first.
fn wait_for(what: &str, log: &Path, from: usize, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}. The service: {:?}\nThe log:\n{}",
            query(),
            log_since(log, from)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn count(log: &str, text: &str) -> usize {
    log.lines().filter(|line| line.contains(text)).count()
}

#[test]
#[ignore = "installs the DeployarrAgent service and runs a deployment at the fixed paths. CI runs it on its Windows job."]
fn the_service_runs_a_sequence_to_the_end_and_a_second_agent_stops() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let dir = std::env::temp_dir().join(format!(
        "deployarr-service-test-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("create the test folder");
    let cleanup = Cleanup {
        dir: dir.clone(),
        paths: paths.clone(),
    };
    let sequence_file = dir.join("sequence.json");
    let content = ContentFolder::beside(&sequence_file);
    std::fs::create_dir(content.dir()).expect("create the content folder");
    std::fs::write(content.dir().join("wait.ps1"), SCRIPT).expect("write the script");
    let document = json!({
        "schema_version": 1,
        "id": "SERVICE-TEST",
        "version": 1,
        "name": "Service test",
        "default_vars": [],
        "root": {
            "meta": meta(1),
            "children": [
                step(2, json!({ "set_variable": { "name": "Greeting", "value": "hello" } })),
                step(3, json!({ "run_command": {
                    "command": format!(
                        r#"cmd.exe /d /c "echo %Greeting%> "{}"""#,
                        text(&dir.join("command.txt"))
                    ),
                    "working_dir": null,
                } })),
                step(4, json!({ "run_powershell": {
                    "script": "wait.ps1",
                    "args": [
                        "%Greeting% world",
                        text(&dir.join("script.txt")),
                        text(&dir.join("waiting")),
                        text(&dir.join("release")),
                    ],
                    "limits": { "max_runtime_secs": 600 },
                } })),
            ],
        },
    });
    std::fs::write(&sequence_file, document.to_string()).expect("write the sequence");
    let log = paths.log.join(LOG_FILE);
    let from = std::fs::metadata(&log).map_or(0, |meta| meta.len() as usize);

    let install = agent(&["install", &text(&sequence_file)]);
    assert!(install.status.success(), "the install command failed");
    let deployment = deployarr_engine::load(&mut FileStorage::new(&paths.state))
        .expect("the state file loads")
        .expect("the install command wrote the state file")
        .deployment;

    // The service starts automatically, runs as LocalSystem, and restarts
    // after a failure.
    let config = fields(&sc("qc"));
    assert_eq!(field(&config, "START_TYPE"), "2 AUTO_START", "{config:?}");
    assert_eq!(
        field(&config, "SERVICE_START_NAME"),
        "LocalSystem",
        "{config:?}"
    );
    let failure = sc("qfailure");
    assert!(failure.contains("RESTART"), "{failure}");

    // While the service waits in the `RunPowerShell` step, a second agent for
    // the same deployment stops with an error.
    wait_for("the script to start", &log, from, || {
        dir.join("waiting").exists()
    });
    let second = agent(&["run", &text(content.dir())]);
    assert!(!second.status.success(), "the second agent ran");
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(
        stderr.contains(&format!(
            "another agent is running deployment {}",
            deployment.0
        )),
        "{stderr}"
    );
    assert!(
        !dir.join("script.txt").exists(),
        "the second agent ran the script"
    );

    // The remove command refuses while the service runs, and deletes
    // nothing.
    let remove = agent(&["remove"]);
    assert!(!remove.status.success(), "remove ran beside the service");
    let stderr = String::from_utf8_lossy(&remove.stderr);
    assert!(
        stderr.contains("service is running, and it accepts no stop request"),
        "{stderr}"
    );
    assert!(installed(), "remove deleted the running service");
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "remove deleted the state file"
    );

    // The finished run deletes the service and the state folder, and the
    // log stays.
    std::fs::write(dir.join("release"), "release").expect("release the script");
    wait_for("the service to be deleted", &log, from, || !installed());
    let log_text = log_since(&log, from);
    assert!(!paths.state.exists(), "the state folder is still there");
    assert_eq!(
        count(&log_text, "Deleted the DeployarrAgent service"),
        1,
        "{log_text}"
    );
    for n in 2..=4 {
        let node = id_text(n);
        assert_eq!(
            count(&log_text, &format!("Step {node} starts")),
            1,
            "{log_text}"
        );
        assert_eq!(
            count(&log_text, &format!("Step {node} succeeded")),
            1,
            "{log_text}"
        );
    }
    assert_eq!(
        count(&log_text, &format!("Deployment {} finished", deployment.0)),
        1,
        "{log_text}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("command.txt"))
            .expect("the command wrote its file")
            .trim_end(),
        "hello"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("script.txt")).expect("the script wrote its file"),
        "hello world"
    );
    drop(cleanup);
}

/// A new test folder with `sequence.json`, which holds these steps, and an
/// empty content folder.
fn test_folder(label: &str, n: u32, steps: Vec<Json>) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let dir = std::env::temp_dir().join(format!(
        "deployarr-{label}-test-{}-{nanos}-{n}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("create the test folder");
    let sequence_file = dir.join("sequence.json");
    std::fs::create_dir(ContentFolder::beside(&sequence_file).dir())
        .expect("create the content folder");
    let document = json!({
        "schema_version": 1,
        "id": "REMOVE-TEST",
        "version": 1,
        "name": "Remove test",
        "default_vars": [],
        "root": { "meta": meta(1), "children": steps },
    });
    std::fs::write(&sequence_file, document.to_string()).expect("write the sequence");
    dir
}

/// Installs a deployment of a step that fails, and waits until the service
/// stops.
fn install_a_failing_deployment(dir: &Path, log: &Path, from: usize) {
    let install = agent(&["install", &text(&dir.join("sequence.json"))]);
    assert!(install.status.success(), "the install command failed");
    wait_for("the service to stop", log, from, || {
        field(&query(), "STATE").ends_with("STOPPED")
    });
}

#[test]
#[ignore = "installs the DeployarrAgent service and runs deployments at the fixed paths. CI runs it on its Windows job."]
fn a_failed_run_keeps_the_service_on_demand_and_remove_deletes_it_and_the_state() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let failing = test_folder(
        "remove",
        1,
        vec![
            step(
                2,
                json!({ "run_command": {
                "command": "cmd.exe /d /c exit 1",
                "working_dir": null,
            } }),
            ),
            step(3, json!({ "set_variable": { "name": "A", "value": "b" } })),
        ],
    );
    let finishing = test_folder(
        "remove",
        2,
        vec![step(
            2,
            json!({ "set_variable": { "name": "A", "value": "b" } }),
        )],
    );
    let _cleanup = (
        Cleanup {
            dir: failing.clone(),
            paths: paths.clone(),
        },
        Cleanup {
            dir: finishing.clone(),
            paths: paths.clone(),
        },
    );
    let log = paths.log.join(LOG_FILE);
    let from = std::fs::metadata(&log).map_or(0, |meta| meta.len() as usize);

    // A failed run sets the service to start on demand, keeps its failure
    // actions, and keeps the state folder.
    install_a_failing_deployment(&failing, &log, from);
    let log_text = log_since(&log, from);
    assert!(
        log_text.contains("the deployment failed"),
        "{:?}\n{log_text}",
        query()
    );
    let config = fields(&sc("qc"));
    assert_eq!(field(&config, "START_TYPE"), "3 DEMAND_START", "{config:?}");
    let failure = sc("qfailure");
    assert!(failure.contains("RESTART"), "{failure}");
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "the failed run deleted the state file"
    );

    // The remove command deletes the service and the state folder.
    let remove = agent(&["remove"]);
    assert!(remove.status.success(), "remove failed");
    assert!(!installed(), "remove left the service");
    assert!(!paths.state.exists(), "remove left the state folder");

    // With only the service left, remove deletes it.
    install_a_failing_deployment(&failing, &log, from);
    std::fs::remove_dir_all(&paths.state).expect("delete the state folder");
    let remove = agent(&["remove"]);
    assert!(
        remove.status.success(),
        "remove failed with no state folder"
    );
    assert!(!installed(), "remove left the service");

    // After remove, the install command works again, and its run finishes.
    let install = agent(&["install", &text(&finishing.join("sequence.json"))]);
    assert!(install.status.success(), "the install after remove failed");
    wait_for("the service to be deleted", &log, from, || !installed());
    assert!(!paths.state.exists(), "the state folder is still there");

    // With neither left, remove succeeds.
    let remove = agent(&["remove"]);
    assert!(
        remove.status.success(),
        "remove failed with nothing to remove"
    );

    // With only the state folder left, as after a crash between the state
    // file and the service's install, remove deletes it.
    deployment::create(&finishing.join("sequence.json"), &paths)
        .expect("create a deployment with no service");
    let remove = agent(&["remove"]);
    assert!(remove.status.success(), "remove failed with no service");
    assert!(!paths.state.exists(), "remove left the state folder");
    let install = agent(&["install", &text(&finishing.join("sequence.json"))]);
    assert!(install.status.success(), "the install after remove failed");
    wait_for("the service to be deleted", &log, from, || !installed());
}

/// The script of the server's `RunPowerShell` step. It records that it
/// started, says that it is waiting, waits for the test to release it, and
/// then writes its first argument to a file.
const SERVER_SCRIPT: &str = "param($Text, $Out, $Waiting, $Release, $Runs)\r
Add-Content -LiteralPath $Runs -Value run\r
Set-Content -LiteralPath $Waiting -Value waiting\r
while (-not (Test-Path -LiteralPath $Release)) { Start-Sleep -Milliseconds 100 }\r
Set-Content -LiteralPath $Out -Value $Text -NoNewline\r
";

/// Deletes the service, the Deployarr folder, and the test folder at the
/// end, and releases the script, whether the test passed or not.
struct ServerCleanup {
    dir: PathBuf,
    paths: Paths,
}

impl Drop for ServerCleanup {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("release"), "release");
        let _ = Command::new("sc.exe")
            .args(["delete", service::NAME])
            .output();
        let _ = deployment::remove(&self.paths);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A new empty test folder.
fn new_folder(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let dir = std::env::temp_dir().join(format!(
        "deployarr-{label}-test-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("create the test folder");
    dir
}

/// A new test folder, with the agent config file of `server` in it.
fn server_folder(label: &str, server: &agent_api::TestServer) -> (PathBuf, PathBuf) {
    let dir = new_folder(label);
    let config = dir.join("agent.toml");
    std::fs::write(&config, server.agent_config()).expect("write the agent config file");
    (dir, config)
}

/// The MAC addresses in the body of a registration.
fn registered_macs(request: &agent_api::Request) -> Vec<String> {
    let registration: Registration =
        serde_json::from_slice(&request.body).expect("the registration parses");
    registration
        .identity
        .into_iter()
        .map(|fact| {
            assert_eq!(fact.kind, IdentityKind::Mac, "{fact:?}");
            fact.value
        })
        .collect()
}

/// The PID in `sc.exe queryex` output.
fn service_pid() -> String {
    field(&fields(&sc("queryex")), "PID")
}

/// The lines of the file at `path`, or none when it is not there.
fn lines(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

#[test]
#[ignore = "installs the DeployarrAgent service and runs a deployment at the fixed paths. CI runs it on its Windows job."]
fn install_registers_with_the_server_and_the_service_resumes_its_deployment_after_a_crash() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let mut bytes = [0x5a_u8; 16];
    bytes[..4].copy_from_slice(&nanos.to_le_bytes());
    bytes[4..8].copy_from_slice(&std::process::id().to_le_bytes());
    let deployment = DeploymentId(uuid::Builder::from_random_bytes(bytes).into_uuid());
    let credential = Credential::from_random_bytes([0xa5; 32]);
    let bearer = format!("Bearer {}", credential.expose());
    let script = SERVER_SCRIPT.as_bytes().to_vec();
    let sha256 = Sha256::from_bytes(sha2::Sha256::digest(&script).into());
    let size = script.len() as u64;

    // The test folder holds the step's files, and the sequence needs its
    // path, so the server's answer is set once the folder exists.
    let answer = Arc::new(OnceLock::<Vec<u8>>::new());
    let blob = format!("/api/v1/agent/deployments/{}/blobs/{sha256}", deployment.0);
    let reports = format!("/api/v1/agent/deployments/{}/", deployment.0);
    let server = {
        let answer = Arc::clone(&answer);
        let bearer = bearer.clone();
        let reports = reports.clone();
        agent_api::TestServer::start(move |request| {
            match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/api/v1/agent/registrations") => (
                    201,
                    "application/json",
                    answer.get().cloned().unwrap_or_default(),
                ),
                ("GET", path) if path == blob => {
                    if request.authorization.as_deref() == Some(bearer.as_str()) {
                        (200, "application/octet-stream", script.clone())
                    } else {
                        (401, "text/plain", Vec::new())
                    }
                }
                // The events, the heartbeats, the result, and the log.
                ("POST" | "PUT", path) if path.starts_with(&reports) => {
                    if request.authorization.as_deref() == Some(bearer.as_str()) {
                        (204, "text/plain", Vec::new())
                    } else {
                        (401, "text/plain", Vec::new())
                    }
                }
                _ => (404, "text/plain", Vec::new()),
            }
        })
    };
    let (dir, config) = server_folder("server-install", &server);
    let cleanup = ServerCleanup {
        dir: dir.clone(),
        paths: paths.clone(),
    };
    let document = json!({
        "schema_version": 1,
        "id": "SERVER-TEST",
        "version": 1,
        "name": "Server test",
        "default_vars": [],
        "root": {
            "meta": meta(1),
            "children": [
                step(2, json!({ "run_command": {
                    "command": format!(
                        r#"cmd.exe /d /c "echo %Greeting%>> "{}"""#,
                        text(&dir.join("command.txt"))
                    ),
                    "working_dir": null,
                } })),
                step(3, json!({ "run_powershell": {
                    "script": "wait.ps1",
                    "args": [
                        "%Greeting% world",
                        text(&dir.join("script.txt")),
                        text(&dir.join("waiting")),
                        text(&dir.join("release")),
                        text(&dir.join("runs.txt")),
                    ],
                    "limits": { "max_runtime_secs": 600, "rerun_if_interrupted": true },
                } })),
            ],
        },
    });
    let sequence = AuthoredSequence::from_json(&document.to_string()).expect("the sequence parses");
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
    let registered = RegisterAnswer::Registered(Registered {
        deployment_id: deployment,
        program,
        variables,
        manifest: vec![ManifestEntry {
            content: "wait.ps1".parse().expect("a ContentRef"),
            sha256,
            size,
        }],
        drivers: Vec::new(),
        images: Vec::new(),
        credential,
    });
    answer
        .set(serde_json::to_vec(&registered).expect("write the answer"))
        .expect("set the answer once");
    let log = paths.log.join(LOG_FILE);
    let from = std::fs::metadata(&log).map_or(0, |meta| meta.len() as usize);

    let install = agent(&["install", "--config", &text(&config)]);
    assert!(install.status.success(), "the install command failed");
    let stdout = String::from_utf8_lossy(&install.stdout);
    assert!(stdout.contains(&deployment.0.to_string()), "{stdout}");

    // The agent registered once, by its MAC addresses, as JSON.
    let requests = server.requests();
    let registrations: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/api/v1/agent/registrations")
        .collect();
    assert_eq!(registrations.len(), 1, "{requests:?}");
    assert_eq!(
        registrations[0].content_type.as_deref(),
        Some("application/json")
    );
    assert!(registrations[0].authorization.is_none());
    let macs = registered_macs(registrations[0]);
    assert!(!macs.is_empty(), "the agent sent no MAC address");

    // The Deployarr folder holds the agent config file's copy, the credential
    // beside the state file, and the server's deployment.
    assert_eq!(
        std::fs::read_to_string(paths.config_file()).expect("read the config copy"),
        server.agent_config()
    );
    assert_eq!(paths.server_file().parent(), Some(paths.state.as_path()));
    assert!(paths.server_file().exists(), "no credential file");
    let state = deployarr_engine::load(&mut FileStorage::new(&paths.state))
        .expect("the state file loads")
        .expect("the install command wrote the state file");
    assert_eq!(state.deployment, deployment);

    // The service runs `service --server`, starts automatically, runs as
    // LocalSystem, and restarts after a failure.
    let config = fields(&sc("qc"));
    assert!(
        field(&config, "BINARY_PATH_NAME").ends_with(" service --server"),
        "{config:?}"
    );
    assert_eq!(field(&config, "START_TYPE"), "2 AUTO_START", "{config:?}");
    assert_eq!(
        field(&config, "SERVICE_START_NAME"),
        "LocalSystem",
        "{config:?}"
    );

    // The service downloads the script from the server with the credential.
    wait_for("the script to start", &log, from, || {
        lines(&dir.join("runs.txt")) == 1
    });
    let blobs = |server: &agent_api::TestServer| -> Vec<agent_api::Request> {
        server
            .requests()
            .into_iter()
            .filter(|request| request.path.contains("/blobs/"))
            .collect()
    };
    let downloads = blobs(&server);
    assert_eq!(downloads.len(), 1, "{downloads:?}");
    assert_eq!(downloads[0].authorization.as_deref(), Some(bearer.as_str()));

    // The run command refuses the server's deployment, and the service goes
    // on with it.
    let run = agent(&["run", &text(&dir)]);
    assert!(!run.status.success(), "run took the server's deployment");
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("came from the server"), "{stderr}");
    assert!(stderr.contains("deployarr-agent remove"), "{stderr}");

    // The service's process dies in the step, with the step's processes, as
    // in a crash. The service control manager starts it again after a
    // minute, and it goes on with the same deployment. It runs the
    // interrupted step again, which downloads the script again, and not the
    // step before it.
    let pid = service_pid();
    let kill = Command::new("taskkill.exe")
        .args(["/F", "/T", "/PID", &pid])
        .output()
        .expect("run taskkill.exe");
    assert!(kill.status.success(), "taskkill failed: {kill:?}");
    wait_for("the service to start again", &log, from, || {
        lines(&dir.join("runs.txt")) == 2
    });
    std::fs::write(dir.join("release"), "release").expect("release the script");
    wait_for("the service to be deleted", &log, from, || !installed());

    let log_text = log_since(&log, from);
    assert!(!paths.root.exists(), "the Deployarr folder is still there");
    assert_eq!(
        count(
            &log_text,
            &format!("Deployment {} runs from instruction", deployment.0)
        ),
        2,
        "{log_text}"
    );
    assert_eq!(
        count(&log_text, &format!("Step {} starts", id_text(2))),
        1,
        "{log_text}"
    );
    assert_eq!(
        count(&log_text, &format!("Step {} succeeded", id_text(3))),
        1,
        "{log_text}"
    );
    assert_eq!(
        count(&log_text, &format!("Deployment {} finished", deployment.0)),
        1,
        "{log_text}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("command.txt"))
            .expect("the command wrote its file")
            .lines()
            .collect::<Vec<_>>(),
        ["hello"]
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("script.txt")).expect("the script wrote its file"),
        "hello world"
    );
    let downloads = blobs(&server);
    assert_eq!(downloads.len(), 2, "{downloads:?}");
    assert!(
        downloads
            .iter()
            .all(|request| request.authorization.as_deref() == Some(bearer.as_str())),
        "{downloads:?}"
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.path == "/api/v1/agent/registrations")
            .count(),
        1,
        "the service registered again"
    );
    // The reports reached the server before the service went. The crash
    // gave no number to two different events.
    assert_eq!(
        count(
            &log_text,
            "Sent the deployment's events, its result, and this log to the server"
        ),
        1,
        "{log_text}"
    );
    let requests = server.requests();
    let result = requests
        .iter()
        .find(|request| request.path == format!("{reports}result"))
        .expect("the server got the result");
    assert_eq!(result.body, b"\"succeeded\"");
    // The uploaded log starts where the log on the PC ended at the install,
    // and holds the lines from before and after the crash.
    let upload = requests
        .iter()
        .find(|request| request.path == format!("{reports}log"))
        .expect("the server got the log");
    let upload = String::from_utf8_lossy(&upload.body);
    assert!(
        log_text.starts_with(&*upload),
        "{upload}\nThe log:\n{log_text}"
    );
    assert_eq!(count(&upload, "runs from instruction"), 2, "{upload}");
    let mut events = std::collections::BTreeMap::new();
    for request in requests
        .iter()
        .filter(|request| request.path == format!("{reports}events"))
    {
        let batch: EventBatch = serde_json::from_slice(&request.body).expect("an event batch");
        for event in batch.events {
            let first = events.entry(event.number).or_insert_with(|| event.clone());
            assert_eq!(*first, event, "two events have number {}", event.number);
        }
    }
    let numbers: Vec<u64> = events.keys().copied().collect();
    assert_eq!(numbers, (1..=numbers.len() as u64).collect::<Vec<_>>());
    drop(cleanup);
}

/// The script of the real server's `RunPowerShell` step. It writes its first
/// argument to a file.
const REAL_SERVER_SCRIPT: &str = "param($Text, $Out)\r
Set-Content -LiteralPath $Out -Value $Text -NoNewline\r
";

#[test]
#[ignore = "installs the DeployarrAgent service and runs a deployment at the fixed paths. CI runs it on its Windows job."]
fn the_service_runs_a_deployment_from_a_real_server_and_its_events_reach_it() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let dir = new_folder("real-server");
    // The server stops before the cleanup deletes its data folder, because
    // locals drop in reverse order.
    let _cleanup = ServerCleanup {
        dir: dir.clone(),
        paths: paths.clone(),
    };
    let server = real_server::RealServer::start(&dir);

    // The admin saves the task sequence and its content, and pre-stages this
    // PC by one of its MAC addresses.
    let document = json!({
        "schema_version": 1,
        "id": "REAL-SERVER-TEST",
        "version": 1,
        "name": "Real server test",
        "default_vars": [{ "name": "Greeting", "value": "hello" }],
        "root": {
            "meta": meta(1),
            "children": [
                step(2, json!({ "run_command": {
                    "command": format!(
                        r#"cmd.exe /d /c "echo %Greeting%> "{}"""#,
                        text(&dir.join("command.txt"))
                    ),
                    "working_dir": null,
                } })),
                step(3, json!({ "run_powershell": {
                    "script": "scripts/write.ps1",
                    "args": ["%Greeting% %Planet%", text(&dir.join("script.txt"))],
                } })),
            ],
        },
    });
    server.post("/task-sequences", &document);
    server.upload("scripts/write.ps1", REAL_SERVER_SCRIPT.as_bytes());
    let mac = deployarr_agent::mac::mac_addresses()
        .expect("read the MAC addresses")
        .into_iter()
        .find(|mac| {
            let fact = IdentityFact {
                kind: IdentityKind::Mac,
                value: mac.clone(),
            };
            !fact.is_placeholder()
        })
        .expect("the PC has a usable MAC address");
    server.post(
        "/pre-staged-records",
        &json!({
            "mac": mac,
            "task_sequence": "REAL-SERVER-TEST",
            "variables": [{ "name": "Planet", "value": { "scalar": "world" } }],
        }),
    );
    let log = paths.log.join(LOG_FILE);
    let from = std::fs::metadata(&log).map_or(0, |meta| meta.len() as usize);

    let install = agent(&["install", "--config", &text(&server.agent_config)]);
    assert!(install.status.success(), "the install command failed");
    wait_for("the service to be deleted", &log, from, || !installed());

    let log_text = log_since(&log, from);
    assert!(!paths.root.exists(), "the Deployarr folder is still there");
    assert_eq!(
        std::fs::read_to_string(dir.join("command.txt"))
            .expect("the command wrote its file")
            .trim_end(),
        "hello"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("script.txt")).expect("the script wrote its file"),
        "hello world"
    );
    assert_eq!(
        count(
            &log_text,
            "Sent the deployment's events, its result, and this log to the server"
        ),
        1,
        "{log_text}"
    );

    // The server holds one deployment, which succeeded, with the start and
    // the end of each step, each under its own number.
    let deployments: Vec<DeploymentSummary> = server.get("/deployments");
    assert_eq!(deployments.len(), 1, "{deployments:?}");
    let deployment = &deployments[0];
    assert_eq!(deployment.mac, mac);
    assert_eq!(
        deployment.state,
        DeploymentState::Succeeded,
        "{deployment:?}"
    );
    assert!(deployment.last_heartbeat_at.is_some(), "{deployment:?}");
    assert_eq!(
        count(
            &log_text,
            &format!("Deployment {} finished", deployment.id.0)
        ),
        1,
        "{log_text}"
    );
    let events: Vec<StoredEvent> = server.get(&format!("/deployments/{}/events", deployment.id.0));
    let numbers: Vec<i64> = events.iter().map(|event| event.number).collect();
    assert_eq!(numbers, (1..=events.len() as i64).collect::<Vec<_>>());
    let steps: Vec<(&str, String)> = events
        .iter()
        .filter_map(|stored| match &stored.event {
            Event::StepStart { node, .. } => Some(("start", node.0.to_string())),
            Event::StepEnd {
                node,
                end: StepEnd::Succeeded,
            } => Some(("succeeded", node.0.to_string())),
            Event::StepEnd { .. } => panic!("a step did not succeed: {stored:?}"),
            Event::Log { .. } => None,
        })
        .collect();
    assert_eq!(
        steps,
        [
            ("start", id_text(2)),
            ("succeeded", id_text(2)),
            ("start", id_text(3)),
            ("succeeded", id_text(3)),
        ]
    );
}

#[test]
#[ignore = "runs the install command at the fixed paths. CI runs it on its Windows job."]
fn install_with_no_match_names_the_mac_addresses_and_installs_nothing() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let server =
        agent_api::TestServer::start(|_| (404, "application/json", b"\"no_match\"".to_vec()));
    let (dir, config) = server_folder("server-no-match", &server);
    let _cleanup = ServerCleanup {
        dir,
        paths: paths.clone(),
    };

    let install = agent(&["install", "--config", &text(&config)]);
    assert!(!install.status.success(), "the install command succeeded");
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let stderr = String::from_utf8_lossy(&install.stderr);
    assert!(stderr.contains("no pre-staged record"), "{stderr}");
    for mac in registered_macs(&requests[0]) {
        assert!(stderr.contains(&mac), "{mac} is not in: {stderr}");
    }
    assert!(!installed(), "the install command installed the service");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "the install command wrote a state file"
    );
    assert!(
        !paths.server_file().exists(),
        "the install command kept a credential"
    );
    assert!(
        !paths.config_file().exists(),
        "the install command kept the agent config file"
    );
}

/// The service is there with no state file, as after a hand delete of the
/// Deployarr folder.
#[test]
#[ignore = "creates the DeployarrAgent service and runs the install command at the fixed paths. CI runs it on its Windows job."]
fn install_with_the_service_installed_sends_nothing_and_changes_nothing() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let server =
        agent_api::TestServer::start(|_| (404, "application/json", b"\"no_match\"".to_vec()));
    let (dir, config) = server_folder("server-service-installed", &server);
    let _cleanup = ServerCleanup {
        dir,
        paths: paths.clone(),
    };
    let create = Command::new("sc.exe")
        .args(["create", service::NAME])
        .args(["binPath=", "C:\\leftover.exe service --server"])
        .args(["start=", "demand"])
        .output()
        .expect("run sc.exe");
    assert!(create.status.success(), "sc.exe create failed: {create:?}");
    folder::ensure(&paths.root).expect("create the Deployarr folder");
    let leftover = paths.root.join("leftover.txt");
    std::fs::write(&leftover, "leftover").expect("write a file in the Deployarr folder");
    let before = sc("qc");

    let install = agent(&["install", "--config", &text(&config)]);

    assert!(!install.status.success(), "the install command succeeded");
    let requests = server.requests();
    assert!(requests.is_empty(), "{requests:?}");
    let stderr = String::from_utf8_lossy(&install.stderr);
    assert!(
        stderr.contains("the DeployarrAgent service is already installed"),
        "{stderr}"
    );
    assert!(stderr.contains("deployarr-agent remove"), "{stderr}");
    assert!(installed(), "the install command deleted the service");
    assert_eq!(sc("qc"), before);
    assert_eq!(
        std::fs::read_to_string(&leftover).expect("the Deployarr folder stays"),
        "leftover"
    );

    // The remove command that the error names clears the way.
    let remove = agent(&["remove"]);
    assert!(remove.status.success(), "remove failed");
    assert!(!installed(), "remove left the service");
}

/// The service is there, so the install of a second one fails. The install
/// command then deletes only what it made.
#[test]
#[ignore = "creates the DeployarrAgent service and runs the install command at the fixed paths. CI runs it on its Windows job."]
fn a_failed_service_install_keeps_the_sequence_file_and_its_content() {
    let _serial = serial();
    let paths = Paths::system().expect("read the Windows folder");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "{} already holds a deployment",
        paths.state.display()
    );
    let dir = test_folder(
        "failed-service-install",
        1,
        vec![step(
            2,
            json!({ "set_variable": { "name": "A", "value": "b" } }),
        )],
    );
    let _cleanup = ServerCleanup {
        dir: dir.clone(),
        paths: paths.clone(),
    };
    let create = Command::new("sc.exe")
        .args(["create", service::NAME])
        .args(["binPath=", "C:\\leftover.exe service --server"])
        .args(["start=", "demand"])
        .output()
        .expect("run sc.exe");
    assert!(create.status.success(), "sc.exe create failed: {create:?}");
    // An earlier test can leave the folder.
    deployment::remove(&paths).expect("delete the Deployarr folder");
    folder::ensure(&paths.root).expect("create the Deployarr folder");
    let sequence = paths.root.join("sequence.json");
    std::fs::copy(dir.join("sequence.json"), &sequence).expect("write the sequence");
    let content = ContentFolder::beside(&sequence).dir().to_owned();
    std::fs::create_dir(&content).expect("create the content folder");
    std::fs::write(content.join("setup.ps1"), "setup").expect("write a content file");

    // The second install fails on the service too, and not on a deployment
    // that the first one left.
    for _ in 0..2 {
        let install = agent(&["install", &text(&sequence)]);
        assert!(!install.status.success(), "the install command succeeded");
        let stderr = String::from_utf8_lossy(&install.stderr);
        assert!(
            stderr.contains("cannot install the DeployarrAgent service"),
            "{stderr}"
        );
        assert!(!paths.state.exists(), "the state folder is still there");
        assert_eq!(
            std::fs::read(&sequence).expect("the sequence file stays"),
            std::fs::read(dir.join("sequence.json")).expect("read the sequence")
        );
        assert_eq!(
            std::fs::read_to_string(content.join("setup.ps1")).expect("the content stays"),
            "setup"
        );
    }

    // With nothing else in the folder, the failed install leaves no folder.
    deployment::remove(&paths).expect("delete the Deployarr folder");
    let install = agent(&["install", &text(&dir.join("sequence.json"))]);
    assert!(!install.status.success(), "the install command succeeded");
    assert!(!paths.root.exists(), "the Deployarr folder is still there");
}

//! The `DeployarrAgent` service runs a task sequence from a local file to the
//! end, and a second agent for the same deployment stops with an error. A
//! finished run deletes the service and the state folder. A failed run sets
//! the service to start on demand and keeps the state folder, and
//! `deployarr-agent remove` deletes both.
//!
//! The tests install the service and run deployments at the agent's fixed
//! paths, so `cargo test` skips them. CI runs them on its Windows job with
//! `cargo test -p deployarr-agent --test service -- --ignored`. They need an
//! administrator, and no deployment at the fixed paths. They share the
//! service and the paths, so they run one at a time.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deployarr_agent::content::ContentFolder;
use deployarr_agent::deployment::{self, LOG_FILE, Paths};
use deployarr_agent::service;
use deployarr_engine::FileStorage;
use serde_json::{Value as Json, json};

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

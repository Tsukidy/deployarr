//! Tests that create and run deployments in a test folder on the Windows that
//! runs them. CI runs them on its Windows job. The service test in
//! `tests/service.rs` runs a deployment at the fixed paths.

use deployarr_engine::FileStorage;
use serde_json::Value as Json;

use super::{CreateError, DeploymentLock, LOG_FILE, Paths, RunError, create, run};
use crate::content::ContentFolder;
use crate::testing::{TestDir, command, id, id_text, powershell, sequence, set_variable};

/// A test folder that holds `sequence.json` with these steps, and a script
/// `write.ps1` in its content folder, which writes its first argument to the
/// file its second argument names.
fn deployment(children: Vec<Json>) -> TestDir {
    let dir = TestDir::create("deployment");
    std::fs::write(dir.file("sequence.json"), sequence(children)).expect("write the sequence");
    let content = ContentFolder::beside(&dir.file("sequence.json"));
    std::fs::create_dir(content.dir()).expect("create the content folder");
    std::fs::write(
        content.dir().join("write.ps1"),
        "param($Text, $Out)\r\nSet-Content -LiteralPath $Out -Value $Text -NoNewline\r\n",
    )
    .expect("write the script");
    dir
}

fn path(dir: &TestDir, name: &str) -> String {
    dir.file(name)
        .to_str()
        .expect("the temp folder is valid UTF-8")
        .to_owned()
}

/// The log's lines that hold `text`.
fn count(log: &str, text: &str) -> usize {
    log.lines().filter(|line| line.contains(text)).count()
}

#[test]
fn a_deployment_runs_set_variable_run_command_and_run_powershell_to_the_end() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![
        set_variable(2, "Greeting", "hello"),
        command(
            3,
            &format!(
                r#"cmd.exe /d /c "echo %Greeting%> "{}"""#,
                path(&dir, "command.txt")
            ),
        ),
        powershell(
            4,
            "write.ps1",
            &["%Greeting% world", &path(&dir, "script.txt")],
        ),
    ]);
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    assert_eq!(
        run(content.dir(), &paths).expect("the run finishes"),
        deployment
    );
    assert_eq!(
        std::fs::read_to_string(dir.file("command.txt"))
            .expect("the command wrote its file")
            .trim_end(),
        "hello"
    );
    assert_eq!(
        std::fs::read_to_string(dir.file("script.txt")).expect("the script wrote its file"),
        "hello world"
    );
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    for n in 2..=4 {
        let node = id_text(n);
        assert_eq!(count(&log, &format!("Step {node} starts")), 1, "{log}");
        assert_eq!(count(&log, &format!("Step {node} succeeded")), 1, "{log}");
    }
    assert_eq!(
        count(&log, &format!("Deployment {} finished", deployment.0)),
        1,
        "{log}"
    );
    // A second run of a finished deployment runs no step again.
    run(content.dir(), &paths).expect("the second run finishes");
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, &format!("Step {} starts", id(2).0)), 1, "{log}");
}

#[test]
fn a_second_agent_for_the_same_deployment_stops_with_an_error() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let first = DeploymentLock::take(deployment).expect("the first agent takes the mutex");
    let error = run(content.dir(), &paths).expect_err("the second agent stops");
    assert!(
        matches!(error, RunError::AlreadyRunning(running) if running == deployment),
        "{error:?}"
    );
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, "starts"), 0, "{log}");
    assert_eq!(count(&log, "another agent is running"), 1, "{log}");
    // Once the first agent ends, the deployment runs.
    drop(first);
    run(content.dir(), &paths).expect("the run finishes");
}

#[test]
fn the_install_command_does_not_replace_a_deployment() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let paths = Paths::in_folder(dir.path());
    let first = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let error = create(&steps.file("sequence.json"), &paths).expect_err("a second create fails");
    assert!(matches!(error, CreateError::Exists(_)), "{error:?}");
    let state = deployarr_engine::load(&mut FileStorage::new(&paths.state))
        .expect("the state file loads")
        .expect("the state file exists");
    assert_eq!(state.deployment, first);
}

#[test]
fn each_deployment_gets_a_new_version_4_id() {
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let ids: Vec<_> = (0..2)
        .map(|_| {
            let dir = TestDir::create("deployment-paths");
            create(&steps.file("sequence.json"), &Paths::in_folder(dir.path()))
                .expect("create the deployment")
        })
        .collect();
    assert_ne!(ids[0], ids[1]);
    for deployment in ids {
        assert_eq!(deployment.0.get_version_num(), 4);
    }
}

#[test]
fn the_fixed_paths_are_on_the_system_drive_and_in_the_windows_temp_folder() {
    let paths = Paths::system().expect("read the Windows folder");
    let windows = std::env::var("SystemRoot").expect("Windows sets SystemRoot");
    let drive = std::env::var("SystemDrive").expect("Windows sets SystemDrive");
    assert!(
        paths
            .state
            .as_os_str()
            .eq_ignore_ascii_case(format!(r"{drive}\Deployarr\state")),
        "{paths:?}"
    );
    assert!(
        paths
            .log
            .as_os_str()
            .eq_ignore_ascii_case(format!(r"{windows}\Temp\Deployarr")),
        "{paths:?}"
    );
}

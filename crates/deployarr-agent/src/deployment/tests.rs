//! Tests that create and run deployments in a test folder on the Windows that
//! runs them. CI runs them on its Windows job. The service test in
//! `tests/service.rs` runs a deployment at the fixed paths.

use std::io;
use std::path::PathBuf;

use deployarr_core::program::Instr;
use deployarr_core::sequence::NodeId;
use deployarr_engine::{FileStorage, StepOutcome, StepResult, load};
use serde_json::Value as Json;

use super::{CreateError, DeploymentLock, Ended, LOG_FILE, Paths, RunError, create, run};
use crate::content::ContentFolder;
use crate::folder;
use crate::reboot::Reboot;
use crate::service::ServiceControl;
use crate::testing::{TestDir, command, id, id_text, powershell, restart, sequence, set_variable};

/// A call of [`FakeReboot`], with what the state file held at the time.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    /// The marker was written. The state file held `last` as its last step
    /// result, and its program counter named the step `next`.
    WriteMarker {
        last: Option<StepResult>,
        next: Option<NodeId>,
    },
    /// The restart was asked for, with the marker written or not.
    Reboot { marker: bool },
}

/// A [`Reboot`] that records its calls and restarts nothing.
struct FakeReboot {
    state: PathBuf,
    marker: bool,
    calls: Vec<Call>,
}

impl FakeReboot {
    fn new(paths: &Paths) -> Self {
        Self {
            state: paths.state.clone(),
            marker: false,
            calls: Vec::new(),
        }
    }

    /// Windows restarts, which clears the marker.
    fn restart_windows(&mut self) {
        self.marker = false;
    }
}

impl Reboot for FakeReboot {
    fn marker_exists(&mut self) -> io::Result<bool> {
        Ok(self.marker)
    }

    fn write_marker(&mut self) -> io::Result<()> {
        let state = load(&mut FileStorage::new(&self.state))
            .expect("the state file loads")
            .expect("the state file exists");
        let next = match state.program.instrs().get(state.pc.0) {
            Some(Instr::Exec { node, .. }) => Some(*node),
            _ => None,
        };
        self.calls.push(Call::WriteMarker {
            last: state.last,
            next,
        });
        self.marker = true;
        Ok(())
    }

    fn reboot(&mut self) -> io::Result<()> {
        self.calls.push(Call::Reboot {
            marker: self.marker,
        });
        Ok(())
    }
}

/// A call of [`FakeService`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceCall {
    Delete,
    SetDemandStart,
}

/// A [`ServiceControl`] that records its calls and changes no service. With
/// `fail_delete`, each delete fails.
#[derive(Default)]
struct FakeService {
    calls: Vec<ServiceCall>,
    fail_delete: bool,
}

impl ServiceControl for FakeService {
    fn delete(&mut self) -> io::Result<()> {
        self.calls.push(ServiceCall::Delete);
        if self.fail_delete {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(())
    }

    fn set_demand_start(&mut self) -> io::Result<()> {
        self.calls.push(ServiceCall::SetDemandStart);
        Ok(())
    }
}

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
    let mut service = FakeService::default();
    assert_eq!(
        run(
            content.dir(),
            &paths,
            &mut FakeReboot::new(&paths),
            &mut service,
        )
        .expect("the run finishes"),
        Ended::Finished(deployment)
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
    // The finished run deleted the service, and then the state folder. The
    // log stays.
    assert_eq!(service.calls, [ServiceCall::Delete]);
    assert!(!paths.state.exists(), "the state folder is still there");
    assert_eq!(
        count(&log, "Deleted the DeployarrAgent service"),
        1,
        "{log}"
    );
    // A second run finds no deployment and runs no step again.
    let error = run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect_err("the second run finds no deployment");
    assert!(matches!(error, RunError::NoDeployment(_)), "{error:?}");
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, &format!("Step {} starts", id(2).0)), 1, "{log}");
}

/// A finished run whose service cannot be deleted keeps the state, so the
/// next run finds the finished deployment, runs no step again, and deletes
/// both.
#[test]
fn a_finished_run_keeps_the_state_until_the_service_is_deleted() {
    let dir = TestDir::create("deployment-paths");
    let out = path(&dir, "out.txt");
    let steps = deployment(vec![command(2, &append(&out, "two"))]);
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let mut failing = FakeService {
        fail_delete: true,
        ..FakeService::default()
    };
    let error = run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut failing,
    )
    .expect_err("the service delete fails");
    assert!(
        matches!(error, RunError::DeleteService(finished, _) if finished == deployment),
        "{error:?}"
    );
    assert_eq!(failing.calls, [ServiceCall::Delete]);
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "the state file is gone"
    );

    let mut service = FakeService::default();
    assert_eq!(
        run(
            content.dir(),
            &paths,
            &mut FakeReboot::new(&paths),
            &mut service,
        )
        .expect("the run finishes"),
        Ended::Finished(deployment)
    );
    assert_eq!(service.calls, [ServiceCall::Delete]);
    assert!(!paths.state.exists(), "the state folder is still there");
    let written = std::fs::read_to_string(&out).expect("the step wrote the file");
    assert_eq!(written.lines().collect::<Vec<_>>(), ["two"]);
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(
        count(&log, "deployarr-agent remove as administrator"),
        1,
        "{log}"
    );
    assert_eq!(
        count(&log, "Deleted the DeployarrAgent service"),
        1,
        "{log}"
    );
}

/// A failed run sets the service to start on demand and keeps the state
/// folder.
#[test]
fn a_failed_run_sets_the_service_to_demand_start_and_keeps_the_state() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![
        command(2, "cmd.exe /d /c exit 1"),
        set_variable(3, "A", "b"),
    ]);
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let mut service = FakeService::default();
    let error = run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
    )
    .expect_err("the run fails");
    assert!(matches!(error, RunError::Stopped(_)), "{error:?}");
    assert_eq!(service.calls, [ServiceCall::SetDemandStart]);
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "the state file is gone"
    );
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, "now starts only on demand"), 1, "{log}");
}

#[test]
fn a_second_agent_for_the_same_deployment_stops_with_an_error() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let first = DeploymentLock::take(deployment).expect("the first agent takes the mutex");
    let mut service = FakeService::default();
    let error = run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
    )
    .expect_err("the second agent stops");
    assert!(
        matches!(error, RunError::AlreadyRunning(running) if running == deployment),
        "{error:?}"
    );
    // The second agent leaves the service as it is.
    assert_eq!(service.calls, []);
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, "starts"), 0, "{log}");
    assert_eq!(count(&log, "another agent is running"), 1, "{log}");
    // Once the first agent ends, the deployment runs.
    drop(first);
    run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect("the run finishes");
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
fn create_and_run_make_the_deployarr_and_log_folders_through_the_folder_check() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    for folder in [&paths.root, &paths.log] {
        assert!(folder.is_dir(), "{}", folder.display());
        // The check accepts a folder that it made, and refuses any other.
        folder::ensure(folder).expect("the folder passes the check");
    }
    // The run accepts the folders that the install made.
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect("the run finishes");
}

#[test]
fn create_and_run_refuse_a_deployarr_folder_that_the_check_refuses() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "Greeting", "hello")]);
    let paths = Paths::in_folder(dir.path());
    // A folder with the ACL that it inherits, as a local user could make it.
    std::fs::create_dir(&paths.root).expect("make the Deployarr folder");
    let error = create(&steps.file("sequence.json"), &paths).expect_err("the install refuses");
    assert!(
        matches!(&error, CreateError::Protect(refused) if refused.path == paths.root),
        "{error:?}"
    );
    assert!(error.to_string().contains("does not use it"), "{error}");
    assert!(!paths.state.exists(), "{}", paths.state.display());

    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let error = run(
        content.dir(),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect_err("the run refuses");
    assert!(
        matches!(&error, RunError::Protect(refused) if refused.path == paths.root),
        "{error:?}"
    );
    // The log folder passed its check, so the log says why the run stopped.
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, "does not use it"), 1, "{log}");
    assert_eq!(count(&log, "runs from instruction"), 0, "{log}");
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
            .root
            .as_os_str()
            .eq_ignore_ascii_case(format!(r"{drive}\Deployarr")),
        "{paths:?}"
    );
    assert_eq!(paths.state.parent(), Some(paths.root.as_path()));
    assert_eq!(paths.scripts.parent(), Some(paths.root.as_path()));
    assert!(
        paths
            .log
            .as_os_str()
            .eq_ignore_ascii_case(format!(r"{windows}\Temp\Deployarr")),
        "{paths:?}"
    );
}

/// A `RunCommand` that appends `text` to the file `out`.
fn append(out: &str, text: &str) -> String {
    format!(r#"cmd.exe /d /c "echo {text}>> "{out}"""#)
}

#[test]
fn a_restart_saves_the_state_then_writes_the_marker_then_restarts_windows() {
    let dir = TestDir::create("deployment-paths");
    let out = path(&dir, "out.txt");
    let steps = deployment(vec![
        command(2, &append(&out, "two")),
        restart(3, "installed_os"),
        // Exit code 3010 is in the default reboot list.
        command(
            4,
            // The parentheses keep the space before `&` out of the file.
            &format!(r#"cmd.exe /d /c "(echo four)>> "{out}" & exit 3010""#),
        ),
        command(5, &append(&out, "five")),
    ]);
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let mut reboot = FakeReboot::new(&paths);
    let mut service = FakeService::default();
    let succeeded = |n| {
        Some(StepResult {
            node: id(n),
            outcome: StepOutcome::Succeeded,
        })
    };

    // The `Restart` step: the state file already records it and names the
    // next step when the marker is written, and the restart comes after the
    // marker.
    assert_eq!(
        run(content.dir(), &paths, &mut reboot, &mut service).expect("the run restarts Windows"),
        Ended::Restarting(deployment)
    );
    assert_eq!(
        reboot.calls,
        [
            Call::WriteMarker {
                last: succeeded(3),
                next: Some(id(4)),
            },
            Call::Reboot { marker: true },
        ]
    );

    // Until Windows restarts, a start refuses to resume, and says why.
    let error = run(content.dir(), &paths, &mut reboot, &mut service)
        .expect_err("the start refuses to resume");
    assert!(
        matches!(error, RunError::RestartPending(pending) if pending == deployment),
        "{error:?}"
    );
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, "the reboot marker exists"), 1, "{log}");
    assert_eq!(count(&log, &format!("Step {} starts", id(4).0)), 0, "{log}");

    // A step whose exit code is in its reboot list restarts Windows the same
    // way.
    reboot.restart_windows();
    reboot.calls.clear();
    assert_eq!(
        run(content.dir(), &paths, &mut reboot, &mut service).expect("the run restarts Windows"),
        Ended::Restarting(deployment)
    );
    assert_eq!(
        reboot.calls,
        [
            Call::WriteMarker {
                last: succeeded(4),
                next: Some(id(5)),
            },
            Call::Reboot { marker: true },
        ]
    );

    reboot.restart_windows();
    reboot.calls.clear();
    assert_eq!(
        run(content.dir(), &paths, &mut reboot, &mut service).expect("the run finishes"),
        Ended::Finished(deployment)
    );
    assert_eq!(reboot.calls, []);
    let written = std::fs::read_to_string(&out).expect("the steps wrote the file");
    assert_eq!(written.lines().collect::<Vec<_>>(), ["two", "four", "five"]);
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    for n in 2..=5 {
        let node = id_text(n);
        assert_eq!(count(&log, &format!("Step {node} starts")), 1, "{log}");
        assert_eq!(count(&log, &format!("Step {node} succeeded")), 1, "{log}");
    }
    assert_eq!(count(&log, "restarts Windows, and goes on"), 2, "{log}");
    // Only the finished run changed the service, and the refused start left
    // it as it is.
    assert_eq!(service.calls, [ServiceCall::Delete]);
}

/// A marker that cannot be written stops the run before the restart, and the
/// state file still names the next step.
#[test]
fn a_marker_that_cannot_be_written_stops_the_run_before_the_restart() {
    struct NoMarker(Vec<&'static str>);
    impl Reboot for NoMarker {
        fn marker_exists(&mut self) -> io::Result<bool> {
            Ok(false)
        }
        fn write_marker(&mut self) -> io::Result<()> {
            self.0.push("write_marker");
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn reboot(&mut self) -> io::Result<()> {
            self.0.push("reboot");
            Ok(())
        }
    }
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![restart(2, "installed_os"), set_variable(3, "A", "b")]);
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let mut reboot = NoMarker(Vec::new());
    let mut service = FakeService::default();
    let error = run(content.dir(), &paths, &mut reboot, &mut service).expect_err("the run stops");
    assert!(matches!(error, RunError::WriteMarker(_)), "{error:?}");
    assert_eq!(reboot.0, ["write_marker"]);
    // A restart by hand continues the deployment, so the service still
    // starts at boot.
    assert_eq!(service.calls, []);
    let state = load(&mut FileStorage::new(&paths.state))
        .expect("the state file loads")
        .expect("the state file exists");
    assert!(matches!(
        state.program.instrs().get(state.pc.0),
        Some(Instr::Exec { node, .. }) if *node == id(3)
    ));
}

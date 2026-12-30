//! Tests that create and run deployments in a test folder on the Windows that
//! runs them. CI runs them on its Windows job. The service test in
//! `tests/service.rs` runs a deployment at the fixed paths.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use deployarr_core::action::ReadinessDefaults;
use deployarr_core::agent_api::{
    Credential, DeploymentResult, EventBatch, ManifestEntry, NumberedEvent, Registered, Sha256,
};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Instr, Program};
use deployarr_core::sequence::{AuthoredSequence, NodeId};
use deployarr_core::store::{Sensitivity, SetSource, Vars};
use deployarr_engine::{DeploymentId, FileStorage, RunState, StepOutcome, StepResult, load, save};
use serde_json::{Value as Json, json};

use super::{
    CreateError, DeploymentLock, Ended, LOG_FILE, Paths, RunError, create, create_from_server,
    log_length, new_deployment_id, remove, run, run_with_settings, run_with_setup, undo_create,
};
use crate::content::{Content, ContentFolder};
use crate::folder::{self, FolderError, Reason};
use crate::reboot::Reboot;
use crate::registration::ServerFile;
use crate::report::{RESULT_BYTES, Settings};
use crate::server::Retry;
use crate::service::ServiceControl;
use crate::setup::{SetupState, SetupValues, SetupWait};
use crate::testing::{
    Request, TestDir, TestServer, command, id, id_text, powershell, restart, sequence,
    set_variable, step,
};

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
            &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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
            &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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

/// Makes a junction at `link` that points to the folder `target`.
fn junction(link: &Path, target: &Path) {
    let output = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("run mklink");
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// The names in the folder `dir`.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .expect("read the folder")
        .map(|entry| {
            entry
                .expect("read an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// A finished run deletes the whole Deployarr folder: the state folder,
/// `scripts` with a file that a step left in it, and any other file, such as
/// the agent config file. The log stays. A first run whose service cannot be
/// deleted keeps the folder, so the test sees what the second run deletes.
#[test]
fn a_finished_run_deletes_the_deployarr_folder_and_keeps_the_log() {
    let dir = TestDir::create("deployment-paths");
    let out = path(&dir, "script.txt");
    let steps = deployment(vec![
        powershell(2, "write.ps1", &["hello", &out]),
        step(
            3,
            json!({ "run_command": {
                "command": r#"cmd.exe /d /c copy /y /b "%_StepDir%\data.txt" "%_StepDir%\..\left.txt""#,
                "working_dir": null,
                "files": [{ "name": "data.txt", "content": "data.txt" }],
            } }),
        ),
    ]);
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    std::fs::write(content.dir().join("data.txt"), "data").expect("write the step file");
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    // A stand-in for the agent config file, which `install` copies into the
    // folder from M2 on.
    std::fs::write(paths.root.join("agent.toml"), "").expect("write the config file");

    let error = run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService {
            fail_delete: true,
            ..FakeService::default()
        },
    )
    .expect_err("the service delete fails");
    assert!(matches!(error, RunError::DeleteService(..)), "{error:?}");
    assert_eq!(
        std::fs::read_to_string(&out).expect("the script wrote its file"),
        "hello"
    );
    assert_eq!(names(&paths.root), ["agent.toml", "scripts", "state"]);
    assert_eq!(names(&paths.scripts), ["left.txt"]);

    let mut service = FakeService::default();
    assert_eq!(
        run(
            &Content::Folder(content.dir().to_owned()),
            &paths,
            &mut FakeReboot::new(&paths),
            &mut service,
        )
        .expect("the run finishes"),
        Ended::Finished(deployment)
    );
    assert_eq!(service.calls, [ServiceCall::Delete]);
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(
        count(
            &log,
            "Deleted the DeployarrAgent service, if it was installed, and the Deployarr folder"
        ),
        1,
        "{log}"
    );
}

/// The finish's deletes and the remove command succeed on a folder that is
/// partly gone, and on a folder that is gone.
#[test]
fn the_deletes_succeed_on_a_folder_that_is_partly_gone_or_gone() {
    // The finish, after a crash that deleted `scripts` but not the state.
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService {
            fail_delete: true,
            ..FakeService::default()
        },
    )
    .expect_err("the service delete fails");
    let _ = std::fs::remove_dir_all(&paths.scripts);
    assert_eq!(names(&paths.root), ["state"]);
    run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect("the run finishes");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));

    // Remove, with only `scripts` left.
    folder::ensure(&paths.root).expect("make the Deployarr folder");
    std::fs::create_dir_all(paths.scripts.join(id_text(2))).expect("make a step folder");
    std::fs::write(paths.scripts.join("left.ps1"), "").expect("write a script file");
    remove(&paths).expect("remove deletes the rest");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));

    // Remove, with the folder gone.
    remove(&paths).expect("remove succeeds with nothing to delete");
}

/// A delete that fails ends the finished run with an error that names the
/// path and `deployarr-agent remove`. The state file, which goes last, is
/// still there, and remove deletes the rest once the file is free.
#[test]
fn a_failed_delete_names_the_path_and_keeps_the_state_file() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let paths = Paths::in_folder(dir.path());
    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService {
            fail_delete: true,
            ..FakeService::default()
        },
    )
    .expect_err("the service delete fails");
    std::fs::create_dir_all(&paths.scripts).expect("make the scripts folder");
    // A file that another process holds open with no sharing cannot be
    // deleted.
    let held = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(paths.scripts.join("held.txt"))
        .expect("hold a file");

    let error = run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect_err("the folder delete fails");
    assert!(
        matches!(&error, RunError::DeleteFolder(finished, _) if *finished == deployment),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains(&*paths.scripts.to_string_lossy()), "{text}");
    assert!(text.contains("deployarr-agent remove"), "{text}");
    assert!(
        paths.state.join(FileStorage::STATE).exists(),
        "the state file is gone"
    );

    drop(held);
    remove(&paths).expect("remove deletes the rest");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));
}

/// A junction or a symbolic link in the folder goes as a link, and its
/// target stays. The agent runs as LocalSystem, so a delete that followed a
/// link could delete files outside the folder.
#[test]
fn the_deletes_remove_links_in_the_folder_and_keep_their_targets() {
    let dir = TestDir::create("deployment-paths");
    let outside = dir.file("outside");
    std::fs::create_dir(&outside).expect("make the outside folder");
    std::fs::write(outside.join("keep.txt"), "keep").expect("write the outside file");
    let paths = Paths::in_folder(dir.path());
    folder::ensure(&paths.root).expect("make the Deployarr folder");
    let step_folder = paths.scripts.join(id_text(2));
    std::fs::create_dir_all(&step_folder).expect("make a step folder");
    std::fs::create_dir(&paths.state).expect("make the state folder");
    junction(&paths.root.join("junction"), &outside);
    junction(&step_folder.join("junction"), &outside);
    std::os::windows::fs::symlink_dir(&outside, paths.root.join("folder-link"))
        .expect("make a folder link");
    std::os::windows::fs::symlink_file(outside.join("keep.txt"), paths.state.join("file-link"))
        .expect("make a file link");

    remove(&paths).expect("remove deletes the folder");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));
    assert_eq!(names(&outside), ["keep.txt"]);
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.txt")).expect("read the outside file"),
        "keep"
    );
}

/// A Deployarr folder that is itself a junction is refused, and nothing in
/// its target is deleted.
#[test]
fn the_deletes_refuse_a_deployarr_folder_that_is_a_junction() {
    let dir = TestDir::create("deployment-paths");
    let outside = dir.file("outside");
    std::fs::create_dir(&outside).expect("make the outside folder");
    std::fs::write(outside.join("keep.txt"), "keep").expect("write the outside file");
    let paths = Paths::in_folder(dir.path());
    junction(&paths.root, &outside);

    let error = remove(&paths).expect_err("remove refuses the junction");
    let text = error.to_string();
    assert!(text.contains("junction or a symbolic link"), "{text}");
    assert!(text.contains(&*paths.root.to_string_lossy()), "{text}");
    assert_eq!(names(&outside), ["keep.txt"]);
}

/// A state folder that is a junction goes as a link, and the files in its
/// target stay.
#[test]
fn the_undo_of_an_install_follows_no_junction() {
    let dir = TestDir::create("deployment-paths");
    let paths = Paths::in_folder(dir.path());
    let outside = dir.file("outside");
    std::fs::create_dir(&outside).expect("make a folder outside");
    for name in [FileStorage::STATE, ServerFile::NAME] {
        std::fs::write(outside.join(name), "keep").expect("write a file outside");
    }
    folder::ensure(&paths.root).expect("make the Deployarr folder");
    junction(&paths.state, &outside);

    undo_create(&paths);
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));
    assert_eq!(names(&outside), [ServerFile::NAME, FileStorage::STATE]);

    // A Deployarr folder that is a junction stays, with its target.
    junction(&paths.root, &outside);
    std::fs::write(paths.config_file(), "keep").expect("write a config file outside");
    undo_create(&paths);
    assert_eq!(
        names(&paths.root),
        ["agent.toml", ServerFile::NAME, FileStorage::STATE]
    );
}

/// The install command works after a finished run and after remove, and the
/// folder that it makes again passes the folder check, so it has the
/// protected DACL.
#[test]
fn install_works_after_a_finished_run_and_after_remove() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
    )
    .expect("the run finishes");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));

    create(&steps.file("sequence.json"), &paths).expect("install after the finished run");
    folder::ensure(&paths.root).expect("the new folder passes the check");
    remove(&paths).expect("remove deletes the deployment");
    assert!(!paths.root.exists(), "{:?}", names(&paths.root));

    create(&steps.file("sequence.json"), &paths).expect("install after remove");
    folder::ensure(&paths.root).expect("the new folder passes the check");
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
        &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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
        &Content::Folder(content.dir().to_owned()),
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

/// Paths in `dir` whose Deployarr folder and log folder pass the folder check,
/// and a folder `outside` that holds `files`, each with its own name as its
/// content.
fn paths_and_outside(dir: &TestDir, files: &[&str]) -> (Paths, PathBuf) {
    let paths = Paths::in_folder(dir.path());
    folder::ensure(&paths.root).expect("make the Deployarr folder");
    folder::ensure(&paths.log).expect("make the log folder");
    let outside = dir.file("outside");
    std::fs::create_dir(&outside).expect("make a folder outside");
    for file in files {
        std::fs::write(outside.join(file), file).expect("write a file outside");
    }
    (paths, outside)
}

/// Asserts that `refused` names `link` and says that it is a reparse point,
/// and that `link` is still a link to `outside`.
fn assert_refuses_the_link(refused: &FolderError, link: &Path, outside: &Path) {
    assert_eq!(refused.path, link);
    assert!(
        matches!(refused.reason, Reason::ReparsePoint),
        "{refused:?}"
    );
    let text = refused.to_string();
    assert!(text.contains(&*link.to_string_lossy()), "{text}");
    assert!(text.contains("reparse point"), "{text}");
    std::fs::read_link(link).expect("the junction is still there");
    assert_eq!(
        link.canonicalize().expect("follow the junction"),
        outside.canonicalize().expect("find the folder outside")
    );
}

/// Asserts that `create` refuses `link`, a junction to `outside`, and changes
/// no file under `dir`.
fn assert_create_refuses(dir: &TestDir, paths: &Paths, link: &Path, outside: &Path) {
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let before = snapshot(dir.path());
    let error = create(&steps.file("sequence.json"), paths).expect_err("the install refuses");
    let CreateError::Protect(refused) = &error else {
        panic!("{error:?}");
    };
    assert_refuses_the_link(refused, link, outside);
    assert!(before == snapshot(dir.path()), "the install changed a file");
}

/// Asserts that `create_from_server` refuses `link`, a junction to `outside`,
/// does not register, and changes no file under `dir`.
fn assert_create_from_server_refuses(dir: &TestDir, paths: &Paths, link: &Path, outside: &Path) {
    let config = dir.file("agent.toml");
    std::fs::write(&config, TestServer::start().agent_config())
        .expect("write the agent config file");
    let before = snapshot(dir.path());
    let error = super::create_from_server(&config, paths, |_| {
        panic!("the agent registered with a link in the Deployarr folder")
    })
    .expect_err("the install refuses");
    let CreateError::Protect(refused) = &error else {
        panic!("{error:?}");
    };
    assert_refuses_the_link(refused, link, outside);
    assert!(before == snapshot(dir.path()), "the install changed a file");
    assert!(
        !paths.config_file().exists(),
        "the install wrote the agent config file"
    );
}

/// The credential would go to the junction's target, and the undo of a failed
/// install would leave it there.
#[test]
fn install_from_the_server_does_not_register_with_a_state_folder_that_is_a_junction() {
    let dir = TestDir::create("deployment-link");
    let (paths, outside) = paths_and_outside(&dir, &["keep.txt"]);
    junction(&paths.state, &outside);
    assert_create_from_server_refuses(&dir, &paths, &paths.state, &outside);
}

#[test]
fn install_refuses_a_state_folder_that_is_a_junction_and_deletes_nothing_in_its_target() {
    let dir = TestDir::create("deployment-link");
    let (paths, outside) = paths_and_outside(&dir, &[ServerFile::NAME, "server.json.new"]);
    junction(&paths.state, &outside);
    assert_create_refuses(&dir, &paths, &paths.state, &outside);
    assert_eq!(names(&outside), [ServerFile::NAME, "server.json.new"]);
}

/// The look for a state file follows the junction, so the refusal comes
/// first.
#[test]
fn install_reports_the_junction_and_not_the_state_file_in_its_target() {
    let dir = TestDir::create("deployment-link");
    let (paths, outside) = paths_and_outside(&dir, &[FileStorage::STATE]);
    junction(&paths.state, &outside);
    assert_create_refuses(&dir, &paths, &paths.state, &outside);
    assert_create_from_server_refuses(&dir, &paths, &paths.state, &outside);
}

#[test]
fn install_refuses_a_scripts_folder_that_is_a_junction() {
    let dir = TestDir::create("deployment-link");
    let (paths, outside) = paths_and_outside(&dir, &[]);
    junction(&paths.scripts, &outside);
    assert_create_refuses(&dir, &paths, &paths.scripts, &outside);
    assert_create_from_server_refuses(&dir, &paths, &paths.scripts, &outside);
    assert_eq!(names(&outside), Vec::<String>::new());
}

/// Asserts that a run of the deployment in `paths`, whose steps are in
/// `steps`, refuses `link`, a junction to `outside`. It runs no step, leaves
/// the service and the Deployarr folder as they are, and logs the reason.
fn assert_run_refuses(steps: &TestDir, paths: &Paths, link: &Path, outside: &Path) {
    let before = (snapshot(&paths.root), snapshot(outside));
    let content = ContentFolder::beside(&steps.file("sequence.json"));
    let mut reboot = FakeReboot::new(paths);
    let mut service = FakeService::default();
    let error = run(
        &Content::Folder(content.dir().to_owned()),
        paths,
        &mut reboot,
        &mut service,
    )
    .expect_err("the run refuses");
    let RunError::Protect(refused) = &error else {
        panic!("{error:?}");
    };
    assert_refuses_the_link(refused, link, outside);
    assert!(
        before == (snapshot(&paths.root), snapshot(outside)),
        "the run changed a file"
    );
    assert_eq!(reboot.calls, []);
    assert_eq!(service.calls, []);
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert_eq!(count(&log, &error.to_string()), 1, "{log}");
    assert_eq!(count(&log, "runs from instruction"), 0, "{log}");
}

/// An administrator moves the state folder and leaves a junction.
#[test]
fn a_run_refuses_a_state_folder_that_is_a_junction() {
    let dir = TestDir::create("deployment-link");
    let steps = deployment(vec![command(
        2,
        &format!(r#"cmd.exe /d /c "echo ran> "{}"""#, path(&dir, "ran.txt")),
    )]);
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let outside = dir.file("outside");
    std::fs::rename(&paths.state, &outside).expect("move the state folder");
    junction(&paths.state, &outside);

    assert_run_refuses(&steps, &paths, &paths.state, &outside);
    assert!(!dir.file("ran.txt").exists(), "a step ran");
    assert_eq!(names(&outside), [FileStorage::STATE]);
}

#[test]
fn a_run_refuses_a_scripts_folder_that_is_a_junction() {
    let dir = TestDir::create("deployment-link");
    let steps = deployment(vec![powershell(
        2,
        "write.ps1",
        &["ran", &path(&dir, "ran.txt")],
    )]);
    let paths = Paths::in_folder(dir.path());
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    let outside = dir.file("outside");
    std::fs::create_dir(&outside).expect("make a folder outside");
    junction(&paths.scripts, &outside);

    assert_run_refuses(&steps, &paths, &paths.scripts, &outside);
    assert!(!dir.file("ran.txt").exists(), "a step ran");
    assert_eq!(names(&outside), Vec::<String>::new());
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
        run(
            &Content::Folder(content.dir().to_owned()),
            &paths,
            &mut reboot,
            &mut service
        )
        .expect("the run restarts Windows"),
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
    let error = run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut reboot,
        &mut service,
    )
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
        run(
            &Content::Folder(content.dir().to_owned()),
            &paths,
            &mut reboot,
            &mut service
        )
        .expect("the run restarts Windows"),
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
        run(
            &Content::Folder(content.dir().to_owned()),
            &paths,
            &mut reboot,
            &mut service
        )
        .expect("the run finishes"),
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
    let error = run(
        &Content::Folder(content.dir().to_owned()),
        &paths,
        &mut reboot,
        &mut service,
    )
    .expect_err("the run stops");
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

/// Short waits for the reports, so a test of a server that is down ends in
/// seconds.
const QUICK: Settings = Settings {
    heartbeat: Duration::from_millis(200),
    first_delay: Duration::from_millis(50),
    max_delay: Duration::from_millis(200),
    end: Retry {
        attempts: 3,
        first_delay: Duration::from_millis(50),
    },
};

/// The program of a task sequence with these steps.
fn program(children: Vec<Json>) -> Program {
    let sequence = AuthoredSequence::from_json(&sequence(children)).expect("the sequence parses");
    plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .expect("the sequence plans")
}

/// A deployment that `server` sent, as an `install --config` with no record of
/// the log's start leaves it: the agent config file's copy, the credential
/// with an empty manifest, and the first state of these steps with `vars`.
fn server_deployment(
    dir: &TestDir,
    server: &TestServer,
    children: Vec<Json>,
    vars: Vars,
) -> (Paths, DeploymentId) {
    let paths = Paths::in_folder(dir.path());
    folder::ensure(&paths.root).expect("create the Deployarr folder");
    std::fs::create_dir_all(&paths.state).expect("create the state folder");
    std::fs::write(paths.config_file(), server.agent_config()).expect("write the config");
    ServerFile {
        credential: Credential::from_random_bytes([7; 32]),
        manifest: Vec::new(),
        log_start: None,
    }
    .write(&paths.server_file())
    .expect("write the server file");
    let program = program(children);
    // The tests run at the same time, and the deployment's mutex is global, so
    // each deployment needs its own ID.
    let deployment = new_deployment_id().expect("make a deployment ID");
    save(
        &mut FileStorage::new(&paths.state),
        &RunState::new(deployment, program, vars),
    )
    .expect("save the first state");
    (paths, deployment)
}

/// Every file and folder under `dir`, by its path, with each file's bytes.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("read the folder") {
            let path = entry.expect("read the entry").path();
            if path.is_dir() {
                folders.push(path.clone());
                found.insert(path, None);
            } else {
                let bytes = std::fs::read(&path).expect("read the file");
                found.insert(path, Some(bytes));
            }
        }
    }
    found
}

#[test]
fn a_run_from_a_folder_refuses_a_deployment_that_the_server_sent_and_changes_nothing() {
    let dir = TestDir::create("deployment-run-server");
    let server = TestServer::start();
    let steps = vec![command(
        2,
        &format!(r#"cmd.exe /d /c "echo ran> "{}"""#, path(&dir, "ran.txt")),
    )];
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let credential = Credential::from_random_bytes([0x5a; 32]);
    let sha256 = Sha256::from_bytes([0xc3; 32]);
    ServerFile {
        credential: credential.clone(),
        manifest: vec![ManifestEntry {
            content: "tools/setup.cmd".parse().expect("a ContentRef"),
            sha256,
            size: 987_654_321,
        }],
        log_start: None,
    }
    .write(&paths.server_file())
    .expect("write the server file");
    // The service may run the deployment at the same time, so the refusal
    // must come before the agent looks at the mutex.
    let lock = DeploymentLock::take(deployment).expect("take the mutex");
    let before = snapshot(dir.path());
    let mut reboot = FakeReboot::new(&paths);
    let mut service = FakeService::default();

    let error = super::run_from_folder(dir.path(), &paths, &mut reboot, &mut service)
        .expect_err("the run is refused");

    drop(lock);
    let text = error.to_string();
    assert!(text.contains("came from the server"), "{text}");
    assert!(text.contains("DeployarrAgent service"), "{text}");
    assert!(text.contains("deployarr-agent remove"), "{text}");
    let shown = format!("{text} {error:?}");
    for secret in [
        credential.expose().to_string(),
        sha256.to_string(),
        "tools/setup.cmd".to_owned(),
        "987654321".to_owned(),
        "https://".to_owned(),
        "BEGIN CERTIFICATE".to_owned(),
    ] {
        assert!(!shown.contains(&secret), "{secret} is in: {shown}");
    }
    assert!(!dir.file("ran.txt").exists(), "a step ran");
    assert_eq!(reboot.calls, []);
    assert_eq!(service.calls, []);
    assert_eq!(server.requests().len(), 0);
    // The snapshot covers the log folder too, which the refusal does not
    // create.
    assert!(before == snapshot(dir.path()), "the refusal changed a file");
}

/// What an `install --config` leaves when it stops before the state file: the
/// agent config file's copy, and the credential with the manifest.
fn interrupted_install(dir: &TestDir) -> Paths {
    let server = TestServer::start();
    let (paths, _) = server_deployment(dir, &server, vec![], Vars::new());
    std::fs::remove_file(paths.state.join(FileStorage::STATE)).expect("delete the state file");
    assert!(paths.config_file().exists(), "no config file");
    assert!(paths.server_file().exists(), "no server file");
    paths
}

#[test]
fn install_after_an_interrupted_install_from_the_server_creates_a_local_deployment() {
    let dir = TestDir::create("deployment-paths");
    let paths = interrupted_install(&dir);
    let steps = deployment(vec![command(
        2,
        &format!(r#"cmd.exe /d /c "echo ran> "{}"""#, path(&dir, "ran.txt")),
    )]);

    let deployment = create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    assert_eq!(names(&paths.root), ["state"]);
    assert_eq!(names(&paths.state), [FileStorage::STATE]);

    let content = ContentFolder::beside(&steps.file("sequence.json"));
    assert_eq!(
        super::run_from_folder(
            content.dir(),
            &paths,
            &mut FakeReboot::new(&paths),
            &mut FakeService::default(),
        )
        .expect("the run finishes"),
        Ended::Finished(deployment)
    );
    assert!(dir.file("ran.txt").exists(), "the step did not run");
}

/// A crash inside a write leaves that write's temporary file.
#[test]
fn install_deletes_the_temporary_files_of_an_interrupted_install_from_the_server() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let paths = Paths::in_folder(dir.path());
    folder::ensure(&paths.root).expect("make the Deployarr folder");
    std::fs::create_dir(&paths.state).expect("make the state folder");
    std::fs::write(paths.root.join("agent.toml.new"), "part").expect("write a leftover");
    std::fs::write(paths.state.join("server.json.new"), "part").expect("write a leftover");

    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    assert_eq!(names(&paths.root), ["state"]);
    assert_eq!(names(&paths.state), [FileStorage::STATE]);
}

#[test]
fn install_creates_no_deployment_when_a_leftover_cannot_be_deleted() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let paths = interrupted_install(&dir);
    let content = std::fs::read_to_string(paths.server_file()).expect("read the server file");
    let credential =
        serde_json::from_str::<Json>(&content).expect("the server file parses")["credential"]
            .as_str()
            .expect("the credential is text")
            .to_owned();
    // A file that another process holds open with no sharing cannot be
    // deleted.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(paths.server_file())
        .expect("hold the server file");

    let error = create(&steps.file("sequence.json"), &paths).expect_err("the install fails");
    let text = error.to_string();
    assert!(
        text.contains(&*paths.server_file().to_string_lossy()),
        "{text}"
    );
    let shown = format!("{text} {error:?}");
    assert!(
        !shown.contains(&credential),
        "the credential is in: {shown}"
    );
    assert!(!shown.contains("manifest"), "{shown}");
    assert!(
        !paths.state.join(FileStorage::STATE).exists(),
        "the install wrote a state file"
    );

    // Once the file is free, the install works.
    drop(held);
    create(&steps.file("sequence.json"), &paths).expect("create the deployment");
    assert!(!paths.server_file().exists(), "the server file stays");
}

#[test]
fn install_beside_a_deployment_from_the_server_changes_none_of_its_files() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let server = TestServer::start();
    let (paths, _) = server_deployment(&dir, &server, vec![], Vars::new());
    let before = snapshot(&paths.root);

    let error = create(&steps.file("sequence.json"), &paths).expect_err("the install fails");
    assert!(matches!(error, CreateError::Exists(_)), "{error:?}");
    assert!(
        before == snapshot(&paths.root),
        "the install changed a file"
    );
}

/// A deployment from the server whose state file is a symbolic link to
/// itself, so the check for the state file fails.
fn uncheckable_deployment(dir: &TestDir) -> Paths {
    let server = TestServer::start();
    let (paths, _) = server_deployment(dir, &server, vec![], Vars::new());
    let state_file = paths.state.join(FileStorage::STATE);
    std::fs::remove_file(&state_file).expect("delete the state file");
    std::os::windows::fs::symlink_file(&state_file, &state_file).expect("link the state file");
    state_file
        .try_exists()
        .expect_err("the check for the state file fails");
    paths
}

/// The names in the Deployarr folder and the state folder, the bytes of the
/// agent config file and the server file, and the target of the state file's
/// link. [`snapshot`] cannot read a link to itself.
fn uncheckable_files(paths: &Paths) -> (Vec<String>, Vec<String>, Vec<u8>, Vec<u8>, PathBuf) {
    (
        names(&paths.root),
        names(&paths.state),
        std::fs::read(paths.config_file()).expect("read the config file"),
        std::fs::read(paths.server_file()).expect("read the server file"),
        std::fs::read_link(paths.state.join(FileStorage::STATE)).expect("read the link"),
    )
}

/// Asserts that `error` says that the check for the state file failed, and
/// names the file.
fn assert_cannot_check(error: &CreateError, paths: &Paths) {
    let state_file = paths.state.join(FileStorage::STATE);
    assert!(
        matches!(error, CreateError::FindStateFile(path, _) if *path == state_file),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains(&*state_file.to_string_lossy()), "{text}");
}

#[test]
fn install_changes_nothing_when_it_cannot_check_for_a_state_file() {
    let dir = TestDir::create("deployment-paths");
    let steps = deployment(vec![set_variable(2, "A", "b")]);
    let paths = uncheckable_deployment(&dir);
    let before = uncheckable_files(&paths);

    let error = create(&steps.file("sequence.json"), &paths).expect_err("the install fails");
    assert_cannot_check(&error, &paths);
    assert_eq!(uncheckable_files(&paths), before);
}

#[test]
fn install_from_the_server_does_not_register_when_it_cannot_check_for_a_state_file() {
    let dir = TestDir::create("deployment-paths");
    let paths = uncheckable_deployment(&dir);
    let config = dir.file("agent.toml");
    std::fs::copy(paths.config_file(), &config).expect("write the agent config file");
    let before = uncheckable_files(&paths);

    let error = super::create_from_server(&config, &paths, |_| {
        panic!("the agent registered without a check for a state file")
    })
    .expect_err("the install fails");
    assert_cannot_check(&error, &paths);
    assert_eq!(uncheckable_files(&paths), before);
}

/// A technician can keep the sequence file and its content folder in the
/// Deployarr folder.
#[test]
fn install_keeps_a_sequence_file_and_its_content_in_the_deployarr_folder() {
    let dir = TestDir::create("deployment-paths");
    let paths = interrupted_install(&dir);
    let file = paths.root.join("sequence.json");
    let content = ContentFolder::beside(&file);
    std::fs::write(&file, sequence(vec![set_variable(2, "A", "b")])).expect("write the sequence");
    std::fs::create_dir(content.dir()).expect("make the content folder");
    std::fs::write(content.dir().join("agent.toml"), "keep").expect("write a content file");

    create(&file, &paths).expect("create the deployment");
    assert_eq!(names(&paths.root), ["content", "sequence.json", "state"]);
    assert_eq!(names(content.dir()), ["agent.toml"]);
}

#[test]
fn a_sequence_file_that_does_not_parse_fails_before_a_leftover_is_deleted() {
    let dir = TestDir::create("deployment-paths");
    let paths = interrupted_install(&dir);
    std::fs::write(dir.file("sequence.json"), "{").expect("write the sequence");
    let before = snapshot(dir.path());

    let error = create(&dir.file("sequence.json"), &paths).expect_err("the install fails");
    assert!(matches!(error, CreateError::Parse(_)), "{error:?}");
    assert!(before == snapshot(dir.path()), "the install changed a file");
}

fn route(deployment: DeploymentId, name: &str) -> String {
    format!("/api/v1/agent/deployments/{}/{name}", deployment.0)
}

/// The events of every batch that the server got, in the order it got
/// them, each with the time the server got its batch.
fn received(requests: &[Request], deployment: DeploymentId) -> Vec<(NumberedEvent, Instant)> {
    requests
        .iter()
        .filter(|request| request.path == route(deployment, "events"))
        .flat_map(|request| {
            serde_json::from_slice::<EventBatch>(&request.body)
                .expect("an event batch")
                .events
                .into_iter()
                .map(|event| (event, request.at))
        })
        .collect()
}

/// A [`ServiceControl`] that records each call with the paths of the
/// requests that the server had got by then, and changes no service.
struct WatchingService<'a> {
    server: &'a TestServer,
    calls: Vec<(ServiceCall, Vec<String>)>,
}

impl WatchingService<'_> {
    fn record(&mut self, call: ServiceCall) {
        let paths = self
            .server
            .requests()
            .into_iter()
            .map(|request| request.path)
            .collect();
        self.calls.push((call, paths));
    }
}

impl ServiceControl for WatchingService<'_> {
    fn delete(&mut self) -> io::Result<()> {
        self.record(ServiceCall::Delete);
        Ok(())
    }

    fn set_demand_start(&mut self) -> io::Result<()> {
        self.record(ServiceCall::SetDemandStart);
        Ok(())
    }
}

/// Waits up to 60 seconds for the file `path`.
fn wait_for_file(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{} did not appear",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A `RunCommand` step's command that creates the file `create` and then
/// waits until the file `wait` exists.
fn signal_and_wait(dir: &TestDir, create: &str, wait: &str) -> String {
    format!(
        r#"powershell.exe -NoProfile -Command "New-Item -ItemType File -Path '{}' | Out-Null; while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 50 }}""#,
        path(dir, create),
        path(dir, wait)
    )
}

#[test]
fn a_run_sends_each_event_once_without_waiting_for_a_server_that_goes_down_and_comes_back() {
    let dir = TestDir::create("deployment-reports");
    let server = TestServer::start();
    let mut steps = vec![command(2, &signal_and_wait(&dir, "down-please", "is-down"))];
    for n in 3..=5 {
        steps.push(command(
            n,
            &format!(
                r#"cmd.exe /d /c "echo {n}> "{}"""#,
                path(&dir, &format!("step{n}.txt"))
            ),
        ));
    }
    steps.push(command(6, &signal_and_wait(&dir, "up-please", "is-up")));
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let mut service = WatchingService {
        server: &server,
        calls: Vec::new(),
    };
    let up = std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            run_with_settings(
                &Content::Server,
                &paths,
                &mut FakeReboot::new(&paths),
                &mut service,
                QUICK,
            )
        });
        wait_for_file(&dir.file("down-please"));
        server.set_down(true);
        std::fs::write(dir.file("is-down"), "").expect("release step 2");
        wait_for_file(&dir.file("up-please"));
        // Steps 3 to 5 ran while the server was down.
        for n in 3..=5 {
            assert!(
                dir.file(&format!("step{n}.txt")).exists(),
                "step {n} did not run"
            );
        }
        assert!(
            server.refused() > 0,
            "the agent sent nothing while the server was down"
        );
        let up = Instant::now();
        server.set_down(false);
        std::fs::write(dir.file("is-up"), "").expect("release step 6");
        assert_eq!(
            run.join()
                .expect("the run's thread")
                .expect("the run finishes"),
            Ended::Finished(deployment)
        );
        up
    });

    let requests = server.requests();
    let events = received(&requests, deployment);
    let mut numbers: Vec<u64> = events.iter().map(|(event, _)| event.number).collect();
    numbers.sort_unstable();
    assert_eq!(
        numbers,
        (1..=numbers.len() as u64).collect::<Vec<_>>(),
        "{events:?}"
    );
    // The events of steps 3 to 5 reached the server only after it came
    // back, so the steps did not wait for it.
    for n in 3..=5 {
        let starts: Vec<_> = events
            .iter()
            .filter(|(event, _)| {
                matches!(&event.event, deployarr_core::agent_api::Event::StepStart { node, .. } if *node == id(n))
            })
            .collect();
        assert_eq!(starts.len(), 1, "{events:?}");
        assert!(
            starts[0].1 > up,
            "step {n}'s start reached the server while it was down"
        );
    }
    // The result and the log reached the server before the service was
    // deleted, and the state folder went after that.
    let result = requests
        .iter()
        .find(|request| request.path == route(deployment, "result"))
        .expect("the server got the result");
    assert_eq!(result.body, b"\"succeeded\"");
    let log = requests
        .iter()
        .find(|request| request.path == route(deployment, "log"))
        .expect("the server got the log");
    let log = String::from_utf8_lossy(&log.body);
    assert!(
        log.contains(&format!("Deployment {} finished", deployment.0)),
        "{log}"
    );
    assert_eq!(service.calls.len(), 1);
    let (call, seen) = &service.calls[0];
    assert_eq!(*call, ServiceCall::Delete);
    let place = |name: &str| {
        seen.iter()
            .position(|path| *path == route(deployment, name))
    };
    let last_events = seen
        .iter()
        .rposition(|path| *path == route(deployment, "events"));
    assert!(
        last_events < place("result") && place("result") < place("log"),
        "{seen:?}"
    );
    assert!(place("log").is_some(), "{seen:?}");
    assert!(!paths.state.exists(), "the state folder is still there");
}

#[test]
fn a_failed_run_sends_its_result_and_log_before_it_sets_the_service_and_no_secret_reaches_the_server()
 {
    const SECRET: &str = "s3cr3t-value-of-the-test";
    let dir = TestDir::create("deployment-reports-secret");
    let server = TestServer::start();
    let mut vars = Vars::new();
    vars.set(
        "Token".parse().expect("a valid name"),
        SECRET,
        Sensitivity::Secret,
        SetSource::Prompt,
    )
    .expect("set the secret");
    let steps = vec![
        command(
            2,
            &format!(
                r#"cmd.exe /d /c "echo {SECRET}> "{}"""#,
                path(&dir, "secret.txt")
            ),
        ),
        command(3, "cmd.exe /d /c exit 5"),
    ];
    let (paths, deployment) = server_deployment(&dir, &server, steps, vars);
    let mut service = WatchingService {
        server: &server,
        calls: Vec::new(),
    };
    let error = run_with_settings(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
        QUICK,
    )
    .expect_err("the deployment fails");
    let RunError::Stopped(reason) = error else {
        panic!("not a failed deployment: {error:?}");
    };
    // The step ran with the secret, so the events had it to redact.
    assert_eq!(
        std::fs::read_to_string(dir.file("secret.txt"))
            .expect("step 2 wrote its file")
            .trim_end(),
        SECRET
    );

    let requests = server.requests();
    for request in &requests {
        let body = String::from_utf8_lossy(&request.body);
        assert!(
            !body.contains(SECRET),
            "{} holds the secret: {body}",
            request.path
        );
    }
    let events = received(&requests, deployment);
    assert!(
        events.iter().any(|(event, _)| matches!(
            &event.event,
            deployarr_core::agent_api::Event::StepStart { node, templates, .. }
                if *node == id(2) && templates.iter().any(|text| text.contains("echo "))
        )),
        "{events:?}"
    );
    let result = requests
        .iter()
        .find(|request| request.path == route(deployment, "result"))
        .expect("the server got the result");
    let result: DeploymentResult = serde_json::from_slice(&result.body).expect("a result");
    assert_eq!(result, DeploymentResult::Failed { reason });
    let (call, seen) = &service.calls[0];
    assert_eq!(*call, ServiceCall::SetDemandStart);
    assert!(seen.contains(&route(deployment, "result")), "{seen:?}");
    assert!(seen.contains(&route(deployment, "log")), "{seen:?}");
    // A failed run keeps the state folder with the queue of events.
    assert!(paths.state.join(crate::report::EVENTS_FILE).exists());
}

#[test]
fn an_event_that_the_server_refuses_leaves_a_warning_in_the_log_during_the_run_and_at_its_end() {
    let dir = TestDir::create("deployment-reports-refused");
    let server = TestServer::start();
    // The server is busy when it first gets event 6. The thread then waits
    // for longer than the run takes, so the end of the run sends event 6.
    let settings = Settings {
        first_delay: Duration::from_secs(600),
        max_delay: Duration::from_secs(600),
        ..QUICK
    };
    let busy = AtomicBool::new(true);
    server.set_answer(move |path, body| {
        let body = String::from_utf8_lossy(body);
        if !path.ends_with("/events") {
            204
        } else if body.contains("last-mark") && busy.swap(false, Ordering::SeqCst) {
            503
        } else if body.contains("first-mark") || body.contains("last-mark") {
            422
        } else {
            204
        }
    });
    let steps = vec![
        set_variable(2, "First", "first-mark"),
        command(3, &signal_and_wait(&dir, "step3", "go-on")),
        set_variable(4, "Last", "last-mark"),
    ];
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let mut service = WatchingService {
        server: &server,
        calls: Vec::new(),
    };
    let accepted = |requests: &[Request]| {
        let requests: Vec<_> = requests
            .iter()
            .filter(|request| request.status == 204)
            .cloned()
            .collect();
        received(&requests, deployment)
            .iter()
            .map(|(event, _)| event.number)
            .collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            run_with_settings(
                &Content::Server,
                &paths,
                &mut FakeReboot::new(&paths),
                &mut service,
                settings,
            )
        });
        wait_for_file(&dir.file("step3"));
        // The server accepts step 3's start only after it refused event 1.
        server.wait_for("step 3's start", |requests| accepted(requests).contains(&3));
        std::fs::write(dir.file("go-on"), "").expect("release step 3");
        run.join()
            .expect("the run's thread")
            .expect("the run finishes");
    });

    // Events 1 and 6 are the starts of steps 2 and 4.
    assert_eq!(accepted(&server.requests()), [2, 3, 4, 5, 7]);
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    for (number, node) in [(1, 2), (6, 4)] {
        let what = format!(
            "the server refused event {number}, a step start of node {} with status 422",
            id_text(node)
        );
        let warnings: Vec<_> = log.lines().filter(|line| line.contains(&what)).collect();
        assert_eq!(warnings.len(), 1, "{log}");
        assert!(warnings[0].contains(r#"type="2""#), "{}", warnings[0]);
        assert!(!warnings[0].contains("-mark"), "{}", warnings[0]);
    }
    assert!(!log.contains("Sent the deployment's events"), "{log}");
    // The uploaded copy holds the warning from the run, and not the one from
    // the calls at its end.
    let requests = server.requests();
    let upload = requests
        .iter()
        .find(|request| request.path == route(deployment, "log"))
        .expect("the server got the log");
    let upload = String::from_utf8_lossy(&upload.body);
    assert!(upload.contains("the server refused event 1,"), "{upload}");
    assert!(!upload.contains("the server refused event 6,"), "{upload}");
}

#[test]
fn an_event_too_large_to_send_reaches_the_server_shortened_and_the_log_whole_with_a_warning() {
    let dir = TestDir::create("deployment-reports-large");
    let server = TestServer::start();
    let value = format!("start {} end", "x".repeat(3_000_000));
    let steps = vec![set_variable(2, "Large", &value)];
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let mut service = WatchingService {
        server: &server,
        calls: Vec::new(),
    };
    run_with_settings(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
        QUICK,
    )
    .expect("the deployment finishes");

    let events = received(&server.requests(), deployment);
    let numbers: Vec<u64> = events.iter().map(|(event, _)| event.number).collect();
    assert_eq!(numbers, [1, 2]);
    let deployarr_core::agent_api::Event::StepStart {
        templates,
        truncated,
        ..
    } = &events[0].0.event
    else {
        panic!("the first event is not a step start");
    };
    assert!(*truncated);
    assert_eq!(templates.len(), 1);
    assert!(templates[0].starts_with("start ") && value.starts_with(&templates[0]));

    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    assert!(log.contains(&value));
    let warnings: Vec<_> = log
        .lines()
        .filter(|line| line.contains("event 1, a step start of node"))
        .collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains(r#"type="2""#), "{}", warnings[0]);
    assert!(!warnings[0].contains("xxx"));
}

/// Runs a deployment whose one step fails, because its template `value` names
/// a variable that does not exist. Gives the run's reason, the body of the
/// result and the log that the server got, and the log on the PC.
fn failed_with_template(label: &str, value: &str) -> (String, Vec<u8>, String, String) {
    let dir = TestDir::create(label);
    let server = TestServer::start();
    let steps = vec![set_variable(2, "Large", value)];
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let mut service = WatchingService {
        server: &server,
        calls: Vec::new(),
    };
    let error = run_with_settings(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
        QUICK,
    )
    .expect_err("the deployment fails");
    let RunError::Stopped(reason) = error else {
        panic!("not a failed deployment: {error:?}");
    };
    let requests = server.requests();
    let body = |name: &str| {
        requests
            .iter()
            .find(|request| request.path == route(deployment, name))
            .unwrap_or_else(|| panic!("the server got no {name}"))
            .body
            .clone()
    };
    let uploaded = String::from_utf8(body("log")).expect("the uploaded log is UTF-8");
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    (reason, body("result"), uploaded, log)
}

/// The reason of the failed result in `body`.
fn reason_of(body: &[u8]) -> String {
    match serde_json::from_slice(body).expect("a result") {
        DeploymentResult::Failed { reason } => reason,
        DeploymentResult::Succeeded => panic!("the result is not a failure"),
    }
}

const REASON_WARNING: &str = "the reason of the deployment's failure is";
const REASON_NOTE: &str =
    " [The agent shortened this reason. The CMTrace log holds the whole reason.]";

#[test]
fn a_reason_too_large_to_send_reaches_the_server_shortened_and_the_log_whole_with_a_warning() {
    let value = format!("%DeployarrTestMissing% {}", "x".repeat(3_000_000));
    let (reason, body, uploaded, log) = failed_with_template("deployment-reason-large", &value);
    assert!(reason.contains(&value));

    assert_eq!(body.len(), RESULT_BYTES, "the reason fills the result");
    let sent = reason_of(&body);
    let start = sent.strip_suffix(REASON_NOTE).expect("the note");
    assert!(reason.starts_with(start));

    // The log on the PC and the uploaded one hold the whole reason and one
    // warning with its size and none of its text.
    for log in [&log, &uploaded] {
        assert!(log.contains(&format!("<![LOG[{reason}]LOG]!>")));
        let warnings: Vec<_> = log
            .lines()
            .filter(|line| line.contains(REASON_WARNING))
            .collect();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(&format!("{REASON_WARNING} {} bytes", reason.len())));
        assert!(warnings[0].contains(r#"type="2""#), "{}", warnings[0]);
        assert!(!warnings[0].contains("xxx"));
    }
}

#[test]
fn a_reason_that_just_fits_is_sent_unchanged_with_no_warning() {
    let value = |bytes: usize| format!("%DeployarrTestMissing% {}", "x".repeat(bytes));
    // The size of the result around the `x` characters, which JSON writes as
    // one byte each.
    let (_, body, _, _) = failed_with_template("deployment-reason-short", &value(0));
    let bytes = RESULT_BYTES - body.len();

    let (reason, body, uploaded, log) =
        failed_with_template("deployment-reason-fits", &value(bytes));
    assert_eq!(body.len(), RESULT_BYTES);
    assert!(reason_of(&body) == reason, "the reason was changed");
    assert!(!log.contains(REASON_WARNING) && !uploaded.contains(REASON_WARNING));
}

/// A stand-in for the registry reads of [`SetupWait`]. It gives each of
/// `values` once, and then the last one again and again. It calls `on_read`
/// with the number of the read before each one.
struct FakeSetup<F: FnMut(usize)> {
    values: Vec<(&'static str, u32)>,
    reads: usize,
    on_read: F,
}

impl<F: FnMut(usize)> SetupState for FakeSetup<F> {
    fn read(&mut self) -> io::Result<SetupValues> {
        (self.on_read)(self.reads);
        let (image_state, in_progress) = self.values[self.reads.min(self.values.len() - 1)];
        self.reads += 1;
        Ok(SetupValues {
            image_state: Some(image_state.to_owned()),
            in_progress: Some(in_progress),
        })
    }
}

/// Variables with this `EndState`.
fn end_state_vars(end_state: &str) -> Vars {
    let mut vars = Vars::new();
    vars.apply_default("EndState".parse().expect("a valid name"), end_state)
        .expect("set EndState");
    vars
}

/// A deployment that came through the handoff sends heartbeats and runs no
/// step while Windows Setup runs. The log holds both values at the start and
/// at each change, once each.
#[test]
fn a_deployment_from_the_handoff_runs_no_step_before_windows_setup_has_finished() {
    for (end_state, last) in [
        ("ReadyToUse", "IMAGE_STATE_COMPLETE"),
        ("CustomerOobe", "IMAGE_STATE_SPECIALIZE_RESEAL_TO_AUDIT"),
    ] {
        let dir = TestDir::create("deployment-setup");
        let server = TestServer::start();
        let out = path(&dir, "out.txt");
        let steps = vec![command(2, &append(&out, "two"))];
        let (paths, deployment) =
            server_deployment(&dir, &server, steps, end_state_vars(end_state));
        std::fs::write(paths.handoff_file(), "").expect("mark the handoff");
        let heartbeat = route(deployment, "heartbeat");
        let mut setup = FakeSetup {
            values: vec![
                ("IMAGE_STATE_UNDEPLOYABLE", 1),
                ("IMAGE_STATE_UNDEPLOYABLE", 1),
                (last, 1),
                (last, 0),
            ],
            reads: 0,
            on_read: |read| {
                assert!(
                    !dir.file("out.txt").exists(),
                    "a step ran before read {read}"
                );
                // The first heartbeat goes at the start of the run, and the
                // others on the timer.
                server.wait_for("heartbeat during the wait", |requests| {
                    let count = requests
                        .iter()
                        .filter(|request| request.path == heartbeat)
                        .count();
                    count > read
                });
            },
        };
        let ended = run_with_setup(
            &Content::Server,
            &paths,
            &mut FakeReboot::new(&paths),
            &mut FakeService::default(),
            QUICK,
            SetupWait {
                setup: &mut setup,
                interval: Duration::from_millis(1),
                limit: Duration::from_secs(120),
            },
        )
        .expect("the run finishes");
        assert_eq!(ended, Ended::Finished(deployment));
        assert_eq!(setup.reads, 4);
        assert!(dir.file("out.txt").exists(), "the step did not run");
        let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
        for (values, times) in [
            (
                "ImageState is IMAGE_STATE_UNDEPLOYABLE, and SystemSetupInProgress is 1".to_owned(),
                1,
            ),
            (
                format!("ImageState is {last}, and SystemSetupInProgress is 1"),
                1,
            ),
            (
                format!("ImageState is {last}, and SystemSetupInProgress is 0"),
                1,
            ),
            ("Windows Setup: ".to_owned(), 3),
        ] {
            assert_eq!(count(&log, &values), times, "{values}: {log}");
        }
    }
}

/// At the time limit the deployment fails, with the last values in the reason
/// that the server gets. No step runs, and the service no longer starts at
/// boot.
#[test]
fn a_wait_that_reaches_the_time_limit_fails_the_deployment_with_the_last_values() {
    let dir = TestDir::create("deployment-setup");
    let server = TestServer::start();
    let out = path(&dir, "out.txt");
    let steps = vec![command(2, &append(&out, "two"))];
    let (paths, deployment) =
        server_deployment(&dir, &server, steps, end_state_vars("CustomerOobe"));
    std::fs::write(paths.handoff_file(), "").expect("mark the handoff");
    let mut service = FakeService::default();
    let error = run_with_setup(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut service,
        QUICK,
        SetupWait {
            setup: &mut FakeSetup {
                values: vec![("IMAGE_STATE_UNDEPLOYABLE", 1), ("IMAGE_STATE_COMPLETE", 0)],
                reads: 0,
                on_read: |_| {},
            },
            interval: Duration::from_millis(5),
            limit: Duration::from_millis(100),
        },
    )
    .expect_err("the wait ends at the time limit");
    let RunError::Stopped(reason) = error else {
        panic!("not a failed deployment: {error:?}");
    };
    assert!(
        reason.contains("ImageState is IMAGE_STATE_COMPLETE, and SystemSetupInProgress is 0"),
        "{reason}"
    );
    assert!(!dir.file("out.txt").exists(), "a step ran");
    assert_eq!(service.calls, [ServiceCall::SetDemandStart]);
    let requests = server.requests();
    let result = requests
        .iter()
        .find(|request| request.path == route(deployment, "result"))
        .expect("the server got the result");
    let result: DeploymentResult = serde_json::from_slice(&result.body).expect("a result");
    assert_eq!(result, DeploymentResult::Failed { reason });
}

/// A deployment that `install --config` started has no handoff file, so it
/// reads no value and waits for nothing.
#[test]
fn a_deployment_from_install_does_not_wait_for_windows_setup() {
    let dir = TestDir::create("deployment-setup");
    let server = TestServer::start();
    let steps = vec![set_variable(2, "A", "b")];
    let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
    let ended = run_with_setup(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
        QUICK,
        SetupWait::agent(&mut FakeSetup {
            values: Vec::new(),
            reads: 0,
            on_read: |_| panic!("the agent read the state of Windows Setup"),
        }),
    )
    .expect("the run finishes");
    assert_eq!(ended, Ended::Finished(deployment));
}

/// The agent cannot tell what to wait for without an end state, so it runs no
/// step.
#[test]
fn a_deployment_from_the_handoff_with_no_end_state_fails() {
    let dir = TestDir::create("deployment-setup");
    let server = TestServer::start();
    let steps = vec![set_variable(2, "A", "b")];
    let (paths, _) = server_deployment(&dir, &server, steps, Vars::new());
    std::fs::write(paths.handoff_file(), "").expect("mark the handoff");
    let error = run_with_settings(
        &Content::Server,
        &paths,
        &mut FakeReboot::new(&paths),
        &mut FakeService::default(),
        QUICK,
    )
    .expect_err("the run fails");
    assert!(error.to_string().contains("EndState"), "{error}");
}

/// Lines of an earlier deployment in the CMTrace log.
const EARLIER: &str = "<![LOG[Deployment 9655dd7a runs from instruction 0]LOG]!>\r\n<![LOG[Deployment 9655dd7a finished]LOG]!>\r\n";

/// Writes [`EARLIER`] to the CMTrace log, and nothing else.
fn earlier_log(paths: &Paths) {
    folder::ensure(&paths.log).expect("make the log folder");
    std::fs::write(paths.log.join(LOG_FILE), EARLIER).expect("write the earlier lines");
}

/// Creates a deployment of these steps with [`create_from_server`], beside a
/// log that already holds [`EARLIER`].
fn install_beside_an_earlier_log(
    dir: &TestDir,
    server: &TestServer,
    children: Vec<Json>,
) -> (Paths, DeploymentId) {
    let paths = Paths::in_folder(dir.path());
    earlier_log(&paths);
    let config = dir.file("agent.toml");
    std::fs::write(&config, server.agent_config()).expect("write the agent config file");
    let deployment = create_from_server(&config, &paths, |_| {
        Ok(Registered {
            deployment_id: new_deployment_id().expect("make a deployment ID"),
            program: program(children),
            variables: Vars::new(),
            manifest: Vec::new(),
            drivers: Vec::new(),
            images: Vec::new(),
            credential: Credential::from_random_bytes([7; 32]),
        })
    })
    .expect("create the deployment");
    (paths, deployment)
}

/// Runs the server's deployment in `paths` once.
fn run_server_deployment(paths: &Paths, reboot: &mut FakeReboot) -> Result<Ended, RunError> {
    run_with_settings(
        &Content::Server,
        paths,
        reboot,
        &mut FakeService::default(),
        QUICK,
    )
}

/// The log that the server got for `deployment`, once.
fn uploaded_log(server: &TestServer, deployment: DeploymentId) -> String {
    let uploads: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.path == route(deployment, "log"))
        .collect();
    assert_eq!(uploads.len(), 1, "{uploads:?}");
    String::from_utf8(uploads[0].body.clone()).expect("the uploaded log is UTF-8")
}

/// Asserts that `upload` holds each line that the log on the PC gained after
/// [`EARLIER`], from the first one to the line that says that `deployment`
/// finished, and that the log on the PC still holds [`EARLIER`].
fn assert_only_this_deployments_lines(paths: &Paths, deployment: DeploymentId, upload: &str) {
    let log = std::fs::read_to_string(paths.log.join(LOG_FILE)).expect("read the log");
    let own = log
        .strip_prefix(EARLIER)
        .expect("the log on the PC starts with the earlier deployment's lines");
    assert!(!upload.is_empty(), "the upload is empty");
    assert!(own.starts_with(upload), "{upload}\nThe log:\n{log}");
    let last = upload.lines().last().expect("the upload has a line");
    assert!(
        last.contains(&format!("Deployment {} finished", deployment.0)),
        "{upload}"
    );
}

#[test]
fn the_uploaded_log_holds_no_line_of_an_earlier_deployment() {
    let dir = TestDir::create("deployment-log-start");
    let server = TestServer::start();
    let steps = vec![set_variable(2, "A", "b")];
    let (paths, deployment) = install_beside_an_earlier_log(&dir, &server, steps);
    assert_eq!(
        run_server_deployment(&paths, &mut FakeReboot::new(&paths)).expect("the run finishes"),
        Ended::Finished(deployment)
    );
    let upload = uploaded_log(&server, deployment);
    assert_only_this_deployments_lines(&paths, deployment, &upload);
    assert_eq!(count(&upload, "runs from instruction 0"), 1, "{upload}");
}

#[test]
fn the_uploaded_log_holds_the_lines_from_before_and_after_a_restart() {
    let dir = TestDir::create("deployment-log-start");
    let server = TestServer::start();
    let steps = vec![restart(2, "installed_os"), set_variable(3, "A", "b")];
    let (paths, deployment) = install_beside_an_earlier_log(&dir, &server, steps);
    let mut reboot = FakeReboot::new(&paths);
    assert_eq!(
        run_server_deployment(&paths, &mut reboot).expect("the run restarts Windows"),
        Ended::Restarting(deployment)
    );
    reboot.restart_windows();
    assert_eq!(
        run_server_deployment(&paths, &mut reboot).expect("the run finishes"),
        Ended::Finished(deployment)
    );
    let upload = uploaded_log(&server, deployment);
    assert_only_this_deployments_lines(&paths, deployment, &upload);
    assert_eq!(count(&upload, "runs from instruction"), 2, "{upload}");
    let restarts = format!(
        "Deployment {} restarts Windows, and goes on after the restart",
        deployment.0
    );
    assert_eq!(count(&upload, &restarts), 1, "{upload}");
}

/// The place in the file decides which deployment a line belongs to, because
/// the line need not name it.
#[test]
fn the_uploaded_log_holds_an_error_that_names_no_deployment() {
    let dir = TestDir::create("deployment-log-start");
    let server = TestServer::start();
    let steps = vec![set_variable(2, "A", "b")];
    let (paths, deployment) = install_beside_an_earlier_log(&dir, &server, steps);
    let state_file = paths.state.join(FileStorage::STATE);
    let state = std::fs::read(&state_file).expect("read the state file");
    std::fs::write(&state_file, "{").expect("break the state file");
    let error = run_server_deployment(&paths, &mut FakeReboot::new(&paths))
        .expect_err("the state file does not load");
    assert!(matches!(error, RunError::Load(_)), "{error:?}");
    let error = error.to_string();
    assert!(!error.contains(&deployment.0.to_string()), "{error}");
    std::fs::write(&state_file, state).expect("write the state file again");

    assert_eq!(
        run_server_deployment(&paths, &mut FakeReboot::new(&paths)).expect("the run finishes"),
        Ended::Finished(deployment)
    );
    let upload = uploaded_log(&server, deployment);
    assert_only_this_deployments_lines(&paths, deployment, &upload);
    assert_eq!(count(&upload, "cannot load the state file"), 1, "{upload}");
}

/// An earlier agent version left no record, and a log that is shorter than the
/// record is not the file that the install saw.
#[test]
fn the_whole_log_is_uploaded_without_a_record_that_fits_it() {
    for log_start in [None, Some(1 << 30)] {
        let dir = TestDir::create("deployment-log-start");
        let server = TestServer::start();
        let steps = vec![set_variable(2, "A", "b")];
        let (paths, deployment) = server_deployment(&dir, &server, steps, Vars::new());
        earlier_log(&paths);
        ServerFile {
            log_start,
            ..ServerFile::read(&paths.server_file()).expect("read the server file")
        }
        .write(&paths.server_file())
        .expect("write the server file");
        assert_eq!(
            run_server_deployment(&paths, &mut FakeReboot::new(&paths)).expect("the run finishes"),
            Ended::Finished(deployment)
        );
        let upload = uploaded_log(&server, deployment);
        let own = upload.strip_prefix(EARLIER).expect("the whole log");
        assert_only_this_deployments_lines(&paths, deployment, own);
    }
}

#[test]
fn a_log_length_is_0_with_no_file_and_nothing_when_it_cannot_be_read() {
    let dir = TestDir::create("deployment-log-start");
    let file = dir.file(LOG_FILE);
    assert_eq!(log_length(&file), Some(0));
    std::fs::write(&file, EARLIER).expect("write the log");
    assert_eq!(log_length(&file), Some(EARLIER.len() as u64));
    assert_eq!(log_length(&dir.file("no\0path")), None);
}

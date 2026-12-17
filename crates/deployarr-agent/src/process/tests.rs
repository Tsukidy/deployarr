//! Tests that start processes on the Windows that runs them. CI runs them on
//! its Windows job.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use deployarr_core::action::{ExitCodes, StepLimits};
use deployarr_core::non_empty::NonEmpty;
use deployarr_engine::ExecOutcome;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use super::{Exit, Stage, TIMED_OUT, push_arg, run_command, run_powershell};

/// A folder that no other test run uses at the same time. Dropping it
/// deletes it.
struct TestDir(PathBuf);

impl TestDir {
    fn create() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-process-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The path of `name` as PowerShell text in single quotes.
    fn quoted(&self, name: &str) -> String {
        let path = self.file(name);
        let path = path.to_str().expect("the temp folder is valid UTF-8");
        format!("'{}'", path.replace('\'', "''"))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn codes(success: &[i32], reboot: &[i32]) -> ExitCodes {
    let success = NonEmpty::try_from(success.to_vec()).expect("a success code");
    ExitCodes::new(success, reboot.to_vec()).expect("no code is in both lists")
}

fn limit(secs: u32) -> StepLimits {
    StepLimits {
        max_runtime_secs: NonZeroU32::new(secs),
        ..StepLimits::default()
    }
}

/// Whether the process with this ID is still running.
fn running(pid: u32) -> bool {
    // SAFETY: the call opens a process by ID and needs no other input.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        // No process has the ID any more.
        return false;
    };
    // SAFETY: `process` is open.
    let event = unsafe { WaitForSingleObject(process, 0) };
    // SAFETY: `process` is open, and nothing else owns it.
    unsafe { CloseHandle(process) }.expect("close the process handle");
    event != WAIT_OBJECT_0
}

#[test]
fn exit_codes_decide_the_outcome() {
    let default = ExitCodes::default();
    let custom_success = codes(&[0, 5, -2_147_024_891], &[3010, 1641]);
    let custom_reboot = codes(&[0], &[7]);
    let cases = [
        // The default lists: 0 succeeds, 3010 and 1641 reboot.
        (&default, Exit::Code(0), ExecOutcome::Succeeded),
        (
            &default,
            Exit::Code(3010),
            ExecOutcome::Reboot { rerun: false },
        ),
        (
            &default,
            Exit::Code(1641),
            ExecOutcome::Reboot { rerun: false },
        ),
        (&default, Exit::Code(1), ExecOutcome::Failed { code: 1 }),
        // A custom success list, with an HRESULT as its signed value.
        (&custom_success, Exit::Code(5), ExecOutcome::Succeeded),
        (
            &custom_success,
            Exit::Code(-2_147_024_891),
            ExecOutcome::Succeeded,
        ),
        (
            &custom_success,
            Exit::Code(3010),
            ExecOutcome::Reboot { rerun: false },
        ),
        (
            &custom_success,
            Exit::Code(6),
            ExecOutcome::Failed { code: 6 },
        ),
        // A custom reboot list replaces 3010 and 1641.
        (
            &custom_reboot,
            Exit::Code(7),
            ExecOutcome::Reboot { rerun: false },
        ),
        (
            &custom_reboot,
            Exit::Code(3010),
            ExecOutcome::Failed { code: 3010 },
        ),
        (&custom_reboot, Exit::Code(0), ExecOutcome::Succeeded),
        // A timeout fails, whatever the lists hold.
        (
            &default,
            Exit::TimedOut,
            ExecOutcome::Failed { code: TIMED_OUT },
        ),
        (
            &codes(&[TIMED_OUT], &[]),
            Exit::TimedOut,
            ExecOutcome::Failed { code: TIMED_OUT },
        ),
    ];
    for (exit, ended, expected) in cases {
        assert_eq!(ended.outcome(exit), expected, "{ended:?} under {exit:?}");
    }
}

#[test]
fn arguments_are_quoted_for_the_c_runtime() {
    let cases = [
        ("", r#""""#),
        ("plain", r#""plain""#),
        ("two words", r#""two words""#),
        (r#"say "hi""#, r#""say \"hi\"""#),
        (r"C:\Program Files\", r#""C:\Program Files\\""#),
        (r#"a\"b"#, r#""a\\\"b""#),
        (r"a\\b", r#""a\\b""#),
    ];
    for (arg, expected) in cases {
        let mut command = String::new();
        push_arg(&mut command, arg);
        assert_eq!(command, expected, "{arg:?}");
    }
}

#[test]
fn run_powershell_passes_an_empty_argument_to_the_script() {
    let dir = TestDir::create();
    // The script writes how many arguments it got, then each one in
    // brackets, so an empty one shows as `[]`.
    let script = format!(
        "$text = \"$($args.Count) \" + (($args | ForEach-Object {{ \"[$_]\" }}) -join '')\r\n\
         [System.IO.File]::WriteAllText({}, $text)\r\n",
        dir.quoted("args.txt"),
    );
    let script_path = dir.file("empty.ps1");
    std::fs::write(&script_path, script).expect("write the script");
    let args: Vec<String> = ["before", "", "after"].map(String::from).to_vec();

    let ended = run_powershell(&script_path, &args, &StepLimits::default(), None)
        .expect("powershell.exe runs");
    assert_eq!(ended, Exit::Code(0));
    let received = std::fs::read_to_string(dir.file("args.txt")).expect("the script ran");
    assert_eq!(received, "3 [before][][after]");
}

#[test]
fn run_command_returns_the_exit_code() {
    let default = ExitCodes::default();
    let custom = codes(&[0, 4], &[9]);
    let cases = [
        (0, &default, ExecOutcome::Succeeded),
        (3010, &default, ExecOutcome::Reboot { rerun: false }),
        (1641, &default, ExecOutcome::Reboot { rerun: false }),
        (2, &default, ExecOutcome::Failed { code: 2 }),
        (4, &custom, ExecOutcome::Succeeded),
        (9, &custom, ExecOutcome::Reboot { rerun: false }),
        (3010, &custom, ExecOutcome::Failed { code: 3010 }),
        (-1, &default, ExecOutcome::Failed { code: -1 }),
    ];
    for (code, exit, expected) in cases {
        let ended = run_command(
            &format!("cmd.exe /d /c exit {code}"),
            None,
            &StepLimits::default(),
            None,
        )
        .expect("cmd.exe runs");
        assert_eq!(ended, Exit::Code(code));
        assert_eq!(ended.outcome(exit), expected, "exit {code} under {exit:?}");
    }
}

#[test]
fn run_command_runs_in_its_working_folder() {
    let dir = TestDir::create();
    std::fs::write(dir.file("marker.txt"), "").expect("write the marker");
    let command = "cmd.exe /d /c if exist marker.txt (exit 0) else (exit 7)";
    let folder = dir.path().to_str().expect("the temp folder is valid UTF-8");
    let limits = StepLimits::default();
    assert_eq!(
        run_command(command, Some(folder), &limits, None),
        Ok(Exit::Code(0))
    );
    let other = TestDir::create();
    let other = other
        .path()
        .to_str()
        .expect("the temp folder is valid UTF-8");
    assert_eq!(
        run_command(command, Some(other), &limits, None),
        Ok(Exit::Code(7))
    );
}

#[test]
fn run_command_times_out() {
    let started = Instant::now();
    let ended = run_command(
        "cmd.exe /d /c ping -n 60 127.0.0.1 >nul",
        None,
        &limit(1),
        None,
    )
    .expect("cmd.exe runs");
    assert_eq!(ended, Exit::TimedOut);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(30),
        "the step ended after {elapsed:?}"
    );
}

#[test]
fn a_timeout_ends_the_whole_process_tree() {
    let dir = TestDir::create();
    let pids = dir.file("pids.txt");
    // The step's process starts `cmd.exe`, which starts `ping.exe`. It writes
    // all three process IDs once the grandchild runs, and then waits far
    // longer than the step's limit.
    let script = format!(
        "$child = Start-Process -FilePath $env:ComSpec -ArgumentList '/d /c ping -n 300 127.0.0.1 >nul' -NoNewWindow -PassThru\r\n\
         $grandchild = $null\r\n\
         while (-not $grandchild) {{\r\n\
         \x20   Start-Sleep -Milliseconds 100\r\n\
         \x20   $grandchild = Get-CimInstance Win32_Process -Filter \"ParentProcessId = $($child.Id) AND Name = 'PING.EXE'\"\r\n\
         }}\r\n\
         [System.IO.File]::WriteAllText({}, \"$PID $($child.Id) $($grandchild.ProcessId)\")\r\n\
         Start-Sleep -Seconds 300\r\n",
        dir.quoted("pids.txt"),
    );
    let script_path = dir.file("tree.ps1");
    std::fs::write(&script_path, script).expect("write the script");

    let started = Instant::now();
    let ended = run_powershell(&script_path, &[], &limit(30), None).expect("powershell.exe runs");
    assert_eq!(ended, Exit::TimedOut);
    assert_eq!(
        ended.outcome(&ExitCodes::default()),
        ExecOutcome::Failed { code: TIMED_OUT }
    );
    assert!(
        started.elapsed() < Duration::from_secs(120),
        "the step ended after {:?}",
        started.elapsed()
    );

    let pids = std::fs::read_to_string(pids).expect("the script wrote its process IDs in time");
    let pids: Vec<u32> = pids
        .split_whitespace()
        .map(|pid| pid.parse().expect("a process ID"))
        .collect();
    assert_eq!(pids.len(), 3, "{pids:?}");
    for (pid, role) in pids
        .into_iter()
        .zip(["powershell.exe", "cmd.exe", "ping.exe"])
    {
        assert!(!running(pid), "{role}, process {pid}, still runs");
    }
}

#[test]
fn run_powershell_passes_each_argument_unchanged() {
    let dir = TestDir::create();
    // The script joins its arguments with NUL, which no argument holds.
    let script = format!(
        "[System.IO.File]::WriteAllText({}, ($args -join \"`0\"))\r\nexit 3010\r\n",
        dir.quoted("args.txt"),
    );
    let script_path = dir.file("args folder").join("echo args.ps1");
    std::fs::create_dir(script_path.parent().expect("a parent")).expect("create the folder");
    std::fs::write(&script_path, script).expect("write the script");
    let args: Vec<String> = [
        "two words",
        "\"quoted\"",
        "say \"hi\" now",
        r"C:\Program Files\App\",
        r#"a\"b"#,
        r"a\\b",
        "it's $env:SystemRoot %SystemRoot%",
        "tab\there",
        "ünïcödé",
        "'single'",
    ]
    .map(String::from)
    .to_vec();

    let ended = run_powershell(&script_path, &args, &StepLimits::default(), None)
        .expect("powershell.exe runs");
    assert_eq!(ended, Exit::Code(3010));
    let received = std::fs::read_to_string(dir.file("args.txt")).expect("the script ran");
    let received: Vec<&str> = received.split('\0').collect();
    assert_eq!(received, args);
}

#[test]
fn a_nul_in_the_command_line_fails_before_it_starts() {
    let error = run_command("cmd.exe /d /c exit 0\0", None, &StepLimits::default(), None)
        .expect_err("a NUL fails");
    assert_eq!(error.stage, Stage::Prepare);
    assert_eq!(error.code(), ERROR_INVALID_PARAMETER.to_hresult().0);
}

#[test]
fn a_missing_program_fails_to_start() {
    let error = run_command(
        "deployarr-no-such-program.exe",
        None,
        &StepLimits::default(),
        None,
    )
    .expect_err("the program does not exist");
    assert_eq!(error.stage, Stage::StartProcess);
    assert_eq!(error.code(), ERROR_FILE_NOT_FOUND.to_hresult().0);
}

//! Tests of the `ActivateWindows` step with stand-ins for `cscript.exe` and
//! `slmgr.vbs`. No test changes the license of the Windows that runs it. CI
//! runs them on its Windows job.

use std::path::Path;

use deployarr_core::store::{Sensitivity, SetSource, Vars};
use deployarr_engine::{Event, RunState, StepEnd, StepFailure, StepOutcome, Stop};
use serde_json::json;
use windows::Win32::Foundation::E_INVALIDARG;

use super::{folder, lines, run_with_vars};
use crate::content::ContentFolder;
use crate::executor::WindowsExecutor;
use crate::executor::activation::Slmgr;
use crate::process::system_directory;
use crate::testing::{TestDir, step};

const KEY: &str = "AAAAA-BBBBB-CCCCC-DDDDD-EEEEE";

/// What the redactor puts in place of a secret.
const MASK: &str = "████████";

/// The code of a rejected key, `0xC004F050`.
const REJECTED: i32 = 0xC004_F050_u32.cast_signed();

type Ran = (Stop, RunState, Vec<Event>);

/// The variables of a run. A test passes `None` for one that is not set.
fn vars(key: Option<&str>, end_state: Option<&str>) -> Vars {
    let mut vars = Vars::new();
    for (name, value, sensitivity) in [
        ("ProductKey", key, Sensitivity::Secret),
        ("EndState", end_state, Sensitivity::Plain),
    ] {
        if let Some(value) = value {
            let name = name.parse().expect("a valid name");
            vars.set(name, value, sensitivity, SetSource::Prompt)
                .expect("the name does not start with `_`");
        }
    }
    vars
}

/// Runs one `ActivateWindows` step, node 2, with `slmgr`.
fn activate(dir: &TestDir, slmgr: Slmgr, online: bool, vars: Vars) -> Ran {
    let content = ContentFolder::new(dir.file(ContentFolder::NAME));
    let mut executor = WindowsExecutor::new(content, dir.file("scripts"));
    executor.slmgr = Ok(slmgr);
    let action = json!({ "activate_windows": { "online": online } });
    run_with_vars(dir, vars, vec![step(2, action)], &mut executor)
}

/// A stand-in for `cscript.exe` that adds a line with its arguments to
/// `calls.txt`, prints `<option> <key>` in UTF-16, and exits with `code` for
/// the option `fails` and with 0 for every other.
fn stand_in(dir: &TestDir, fails: &str, code: i32) -> Slmgr {
    for option in ["ipk", "ato", "cpky"] {
        let text = format!("Text of {option}:\r\n{KEY} é中\r\n");
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(dir.file(&format!("{option}.txt")), bytes).expect("write the output");
    }
    let host = dir.file("cscript.cmd");
    std::fs::write(
        &host,
        format!(
            "@echo off\r\n\
             >>\"%~dp0calls.txt\" echo %~1 %~2 %~nx3 %~4 %~5\r\n\
             type \"%~dp0%~n4.txt\"\r\n\
             if \"%~4\"==\"{fails}\" exit /b {code}\r\n\
             exit /b 0\r\n"
        ),
    )
    .expect("write the stand-in");
    Slmgr {
        host,
        script: dir.file("slmgr.vbs"),
    }
}

/// The `slmgr` options and arguments of each call to the stand-in. Checks
/// the arguments before them.
fn calls(dir: &TestDir) -> Vec<String> {
    let calls = std::fs::read_to_string(dir.file("calls.txt")).unwrap_or_default();
    calls
        .lines()
        .map(|line| {
            let options = line.strip_prefix("//NoLogo //U slmgr.vbs ");
            options.expect(line).trim_end().to_owned()
        })
        .collect()
}

/// The code and the reason that the step failed with. Checks that the step's
/// end event holds both.
fn failure((stop, state, events): &Ran) -> (i32, String) {
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    let Some(StepOutcome::Failed(failure)) = state.last.as_ref().map(|last| &last.outcome) else {
        panic!("{:?}", state.last);
    };
    let ended = events.iter().any(|event| {
        matches!(event, Event::StepEnd { end: StepEnd::Failed { reason }, .. }
            if *reason == failure.to_string())
    });
    assert!(ended, "{events:#?}");
    match failure {
        StepFailure::Reason { code, reason } => (*code, reason.clone()),
        other => panic!("{other:?}"),
    }
}

/// Checks that no event and no part of the result holds the key.
fn assert_no_key((stop, state, events): &Ran) {
    let text = format!("{stop:?} {:?} {:?} {events:?}", state.last, state.failed);
    assert!(!text.contains(KEY), "{text}");
}

#[test]
fn the_commands_follow_the_end_state_and_online() {
    let ipk = format!("/ipk {KEY}");
    let cases: [(&str, bool, &[&str]); 4] = [
        ("ReadyToUse", false, &[&ipk, "/cpky"]),
        ("ReadyToUse", true, &[&ipk, "/ato", "/cpky"]),
        ("CustomerOobe", false, &[&ipk]),
        ("CustomerOobe", true, &[&ipk, "/ato"]),
    ];
    for (end_state, online, expected) in cases {
        let dir = folder();
        let slmgr = stand_in(&dir, "none", 0);
        let ran = activate(&dir, slmgr, online, vars(Some(KEY), Some(end_state)));
        assert_eq!(ran.0, Stop::Finished, "{:#?}", ran.2);
        assert_eq!(calls(&dir), expected, "{end_state}, online {online}");
        // The stand-in prints the key in every call.
        assert_no_key(&ran);
        assert_eq!(
            lines(&ran.2, deployarr_engine::Severity::Info)[0],
            format!("`slmgr /ipk`: Text of ipk: {MASK} é中")
        );
    }
}

#[test]
fn a_rejected_key_fails_the_step_with_the_code_and_the_masked_text() {
    let dir = folder();
    let slmgr = stand_in(&dir, "/ipk", REJECTED);
    let ran = activate(&dir, slmgr, true, vars(Some(KEY), Some("ReadyToUse")));
    assert_eq!(
        failure(&ran),
        (
            REJECTED,
            format!("`slmgr /ipk` failed: Text of ipk: {MASK} é中")
        )
    );
    assert_eq!(calls(&dir), [format!("/ipk {KEY}")]);
    assert_no_key(&ran);
}

#[test]
fn a_failed_activation_fails_the_step() {
    let dir = folder();
    let slmgr = stand_in(&dir, "/ato", 5);
    let ran = activate(&dir, slmgr, true, vars(Some(KEY), Some("CustomerOobe")));
    assert_eq!(failure(&ran).0, 5);
    assert_no_key(&ran);
}

/// The step masks the key itself, so a key in a variable that is not marked
/// secret stays out of the log too.
#[test]
fn a_key_in_a_plain_variable_is_masked_too() {
    for fails in ["none", "/ipk"] {
        let dir = folder();
        let mut vars = vars(None, Some("ReadyToUse"));
        let name = "ProductKey".parse().expect("a valid name");
        vars.set(name, KEY, Sensitivity::Plain, SetSource::Rule)
            .expect("the name does not start with `_`");
        let ran = activate(&dir, stand_in(&dir, fails, 1), false, vars);
        assert_no_key(&ran);
    }
}

#[test]
fn a_missing_or_empty_key_fails_the_step_and_runs_nothing() {
    for key in [None, Some("")] {
        let dir = folder();
        let slmgr = stand_in(&dir, "none", 0);
        let ran = activate(&dir, slmgr, false, vars(key, Some("ReadyToUse")));
        let expected = "the variable `ProductKey` holds no product key".to_owned();
        assert_eq!(failure(&ran), (E_INVALIDARG.0, expected));
        assert!(calls(&dir).is_empty());
    }
}

#[test]
fn a_missing_or_unknown_end_state_fails_the_step_and_runs_nothing() {
    for end_state in [None, Some("Other")] {
        let dir = folder();
        let slmgr = stand_in(&dir, "none", 0);
        let ran = activate(&dir, slmgr, false, vars(Some(KEY), end_state));
        let expected = "the variable `EndState` is not `ReadyToUse` or `CustomerOobe`".to_owned();
        assert_eq!(failure(&ran), (E_INVALIDARG.0, expected));
        assert!(calls(&dir).is_empty());
    }
}

/// The real `cscript.exe` with a stand-in script writes UTF-16 with `//U`,
/// and gives the script's `WScript.Quit` code as its exit code.
#[test]
fn the_real_script_host_gives_the_scripts_text_and_code() {
    let dir = folder();
    let script = dir.file("slmgr.vbs");
    std::fs::write(
        &script,
        "WScript.Echo \"Error: 0xC004F050 \" & ChrW(&H4E2D) & \" \" & WScript.Arguments(1)\r\n\
         WScript.Quit &HC004F050\r\n",
    )
    .expect("write the stand-in script");
    let system = Slmgr::system().expect("the system folder");
    let ran = activate(
        &dir,
        Slmgr { script, ..system },
        false,
        vars(Some(KEY), Some("ReadyToUse")),
    );
    assert_eq!(
        failure(&ran),
        (
            REJECTED,
            format!("`slmgr /ipk` failed: Error: 0xC004F050 中 {MASK}")
        )
    );
    assert_no_key(&ran);
}

#[test]
fn a_script_that_is_missing_fails_the_step_with_the_script_hosts_text() {
    let dir = folder();
    let slmgr = Slmgr {
        script: dir.file("missing.vbs"),
        ..Slmgr::system().expect("the system folder")
    };
    let ran = activate(&dir, slmgr, false, vars(Some(KEY), Some("ReadyToUse")));
    let (_, reason) = failure(&ran);
    assert!(reason.contains("missing.vbs"), "{reason}");
}

#[test]
fn the_step_uses_cscript_and_slmgr_from_the_system_folder() {
    let folder = system_directory().expect("the system folder");
    let slmgr = Slmgr::system().expect("the system folder");
    assert_eq!(slmgr.host, Path::new(&folder).join("cscript.exe"));
    assert_eq!(slmgr.script, Path::new(&folder).join("slmgr.vbs"));
}

/// Temporary: records how the real script host behaves on the runner.
#[test]
fn zz_diagnose_the_script_host() {
    use std::process::Command;
    let dir = folder();
    let system = Slmgr::system().expect("the system folder");
    let scripts = [
        ("quit5", "WScript.Echo \"hello\"\r\nWScript.Quit 5\r\n"),
        (
            "quitneg",
            "WScript.Echo \"hello\"\r\nWScript.Quit &HC004F050\r\n",
        ),
        (
            "uni",
            "WScript.Echo \"x\" & ChrW(&H4E2D) & ChrW(233)\r\nWScript.Quit 7\r\n",
        ),
        (
            "stdout",
            "WScript.StdOut.WriteLine \"x\" & ChrW(233)\r\nWScript.Quit 7\r\n",
        ),
        ("raise", "WScript.Echo \"a\"\r\nErr.Raise 5\r\n"),
    ];
    let mut runs: Vec<(String, std::path::PathBuf, Vec<&str>)> = Vec::new();
    for (name, text) in scripts {
        let path = dir.file(&format!("{name}.vbs"));
        std::fs::write(&path, text).expect("write");
        runs.push((name.to_owned(), path, vec![]));
    }
    runs.push(("missing".to_owned(), dir.file("missing.vbs"), vec![]));
    runs.push((
        "real-ipk".to_owned(),
        system.script.clone(),
        vec!["/ipk", KEY],
    ));
    runs.push((
        "real-ipk-w269".to_owned(),
        system.script.clone(),
        vec!["/ipk", "W269N-WFGWX-YVC9B-4J6C9-T83GY"],
    ));
    runs.push((
        "real-bad-option".to_owned(),
        system.script.clone(),
        vec!["/zzz"],
    ));
    let mut report = String::new();
    for (name, script, args) in &runs {
        for host_args in [&["//NoLogo"][..], &["//NoLogo", "//U"][..]] {
            let output = Command::new(&system.host)
                .args(host_args)
                .arg(script)
                .args(args)
                .output()
                .expect("cscript starts");
            report.push_str(&format!(
                "DIAG {name} {host_args:?} code={:?} out={:?} err={:?}\n",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout[..output.stdout.len().min(400)]),
                String::from_utf8_lossy(&output.stderr[..output.stderr.len().min(400)]),
            ));
        }
    }
    panic!("{report}");
}

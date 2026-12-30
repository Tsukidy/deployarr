//! Tests of the start with stand-ins for `wpeinit`, `drvload`, and
//! `pnputil`, which are batch files. CI runs them on its Windows job.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use deployarr_engine::Severity;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use super::{
    Files, NetworkWait, Programs, Start, StartError, Ui, console_text, wait_for_command_prompts,
};
use crate::deployment::KeepAwake;
use crate::screen::{MessageView, StatusView, StopView};
use crate::testing::{TestDir, TestServer};
use crate::winpe::network::Adapter;

/// The device of `bad.inf`, as `pnputil` lists it.
const DEVICES: &str = "Microsoft PnP Utility\r\n\r\n\
    Instance ID:                PCI\\VEN_1AF4&DEV_1000\\3&11583659&0&18\r\n\
    Status:                     Problem\r\n\
    Problem Code:               52 (0x34) [CM_PROB_UNSIGNED_DRIVER]\r\n\
    Hardware IDs:               PCI\\VEN_1AF4&DEV_1000&REV_00\r\n\
    \x20                           PCI\\VEN_1AF4&DEV_1000\r\n";

/// It waits a second before it writes its line. So a start that does not
/// wait for it writes the `drvload` lines first.
const WPEINIT: &str = "@echo off\r\n\
    ping -n 2 127.0.0.1 >nul\r\n\
    echo wpeinit>>\"%~dp0calls.txt\"\r\n";

const DRVLOAD: &str = "@echo off\r\n\
    echo drvload %~nx1>>\"%~dp0calls.txt\"\r\n\
    if /i \"%~nx1\"==\"bad.inf\" goto bad\r\n\
    echo DrvLoad: Successfully loaded %~1.\r\n\
    exit /b 0\r\n\
    :bad\r\n\
    echo cmd: drvload this load of BAD.INF>>\"%~dp0setupapi.dev.log\"\r\n\
    echo sig: a line about something else>>\"%~dp0setupapi.dev.log\"\r\n\
    echo DrvLoad: Unable to load %~nx1\r\n\
    exit /b 5\r\n";

const PNPUTIL: &str = "@echo off\r\n\
    if not \"%~1 %~2\"==\"/enum-devices /deviceids\" exit /b 87\r\n\
    type \"%~dp0devices.txt\"\r\n";

/// A boot image's files in a test folder: two drivers that load, one that
/// does not, and the config file of a test server.
fn boot_image(dir: &TestDir) -> Files {
    for (name, text) in [
        ("wpeinit.cmd", WPEINIT),
        ("drvload.cmd", DRVLOAD),
        ("pnputil.cmd", PNPUTIL),
        ("devices.txt", DEVICES),
        ("setupapi.dev.log", "cmd: an earlier load of bad.inf\r\n"),
    ] {
        fs::write(dir.file(name), text).expect("write a stand-in");
    }
    fs::write(dir.file("agent.toml"), TestServer::start().agent_config()).expect("write");
    let drivers = dir.file("drivers");
    for (path, text) in [
        ("a/good.inf", "[Version]"),
        ("a/good.sys", ""),
        ("b/deep/bad.inf", "%nic% = nic, PCI\\VEN_1AF4&DEV_1000\r\n"),
        ("c/LAST.INF", "[Version]"),
    ] {
        let path = drivers.join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create a driver folder");
        fs::write(path, text).expect("write a driver file");
    }
    Files {
        programs: Programs {
            wpeinit: dir.file("wpeinit.cmd"),
            drvload: dir.file("drvload.cmd"),
            pnputil: dir.file("pnputil.cmd"),
        },
        drivers,
        config: dir.file("agent.toml"),
        setupapi_log: dir.file("setupapi.dev.log"),
    }
}

/// A screen that keeps what it shows. A key press brings the network up on
/// its `keys_until_up`th time.
#[derive(Default)]
struct FakeScreen<'a> {
    shown: Vec<StatusView>,
    messages: Vec<MessageView>,
    network_up: Option<&'a Cell<bool>>,
    keys_until_up: usize,
    /// How many more checks find a command prompt that runs.
    command_prompt: Cell<u32>,
}

impl Ui for FakeScreen<'_> {
    fn show(&mut self, view: &StatusView) -> io::Result<()> {
        self.shown.push(view.clone());
        Ok(())
    }

    fn message(&mut self, view: MessageView) -> io::Result<()> {
        self.messages.push(view);
        if let Some(up) = self.network_up {
            up.set(self.messages.len() >= self.keys_until_up);
        }
        Ok(())
    }

    fn stopped(&mut self, _view: StopView) -> io::Result<()> {
        Ok(())
    }

    fn command_prompt_runs(&self) -> bool {
        let left = self.command_prompt.get();
        self.command_prompt.set(left.saturating_sub(1));
        left > 0
    }
}

fn adapter(up: bool) -> Adapter {
    Adapter {
        name: "Ethernet".to_owned(),
        description: "Test Adapter".to_owned(),
        mac: None,
        up,
        addresses: if up {
            vec!["10.43.0.186".parse().expect("an address")]
        } else {
            Vec::new()
        },
    }
}

struct Ran {
    result: Result<String, StartError>,
    problems: Vec<String>,
    log: Vec<(Severity, String)>,
}

/// Runs the start. An adapter is there, and `up` says whether it has an
/// address.
fn start(files: &Files, ui: &mut FakeScreen<'_>, up: &Cell<bool>) -> Ran {
    start_with_reply(files, ui, up, &mut || Ok(None))
}

/// Runs the start, as [`start`] does, with `reply` as the read of
/// `BootServerReply`.
fn start_with_reply(
    files: &Files,
    ui: &mut FakeScreen<'_>,
    up: &Cell<bool>,
    reply: &mut dyn FnMut() -> io::Result<Option<Vec<u8>>>,
) -> Ran {
    let mut problems = Vec::new();
    let mut log = Vec::new();
    let result = Start {
        ui,
        log: &mut |severity, text| log.push((severity, text.to_owned())),
        files,
        boot_server_reply: reply,
        adapters: &mut || Ok(vec![adapter(up.get())]),
        network: NetworkWait {
            limit: Duration::from_millis(50),
            interval: Duration::from_millis(10),
        },
        problems: &mut problems,
    }
    .run()
    .map(|config| config.server_url.to_string());
    Ran {
        result,
        problems,
        log,
    }
}

#[test]
fn the_start_waits_for_wpeinit_and_goes_on_past_a_driver_that_does_not_load() {
    let dir = TestDir::create("winpe-drivers");
    let files = boot_image(&dir);
    let mut ui = FakeScreen::default();

    let ran = start(&files, &mut ui, &Cell::new(true));

    let url = ran.result.expect("the start succeeds");
    assert!(url.starts_with("https://127.0.0.1:"), "{url}");
    let calls = fs::read_to_string(dir.file("calls.txt")).expect("read the calls");
    let calls: Vec<&str> = calls.lines().map(str::trim).collect();
    assert_eq!(
        calls,
        [
            "wpeinit",
            "drvload good.inf",
            "drvload bad.inf",
            "drvload LAST.INF"
        ]
    );

    let [problem] = ran.problems.as_slice() else {
        panic!("not one problem: {:?}", ran.problems);
    };
    for part in [
        r"b\deep\bad.inf did not load",
        "exit code 5 (0x00000005)",
        "DrvLoad: Unable to load bad.inf",
        r"Device PCI\VEN_1AF4&DEV_1000\3&11583659&0&18: problem code 52 (0x34) [CM_PROB_UNSIGNED_DRIVER]",
        "cmd: drvload this load of BAD.INF",
    ] {
        assert!(problem.contains(part), "{part} is not in {problem}");
    }
    for part in ["an earlier load", "something else"] {
        assert!(!problem.contains(part), "{part} is in {problem}");
    }
    assert!(ran.log.contains(&(Severity::Warning, problem.clone())));
    let loaded = "Successfully loaded";
    let loads = ran.log.iter().filter(|(_, text)| text.contains(loaded));
    assert_eq!(loads.count(), 2, "{:?}", ran.log);
    // The screen shows the driver while the next one loads.
    let last = ui.shown.last().expect("a view");
    assert_eq!(last.step, "Loading driver 3 of 3");
    assert_eq!(last.problems, ran.problems);
    assert!(ui.messages.is_empty(), "{:?}", ui.messages);
}

#[test]
fn a_network_that_never_comes_up_shows_the_adapters_and_a_key_waits_again() {
    let dir = TestDir::create("winpe-network");
    let files = boot_image(&dir);
    let up = Cell::new(false);
    let mut ui = FakeScreen {
        network_up: Some(&up),
        keys_until_up: 2,
        ..FakeScreen::default()
    };

    let ran = start(&files, &mut ui, &up);

    assert!(ran.result.is_ok(), "{:?}", ran.result);
    // The first key found no network again, and the second one found it.
    assert_eq!(ui.messages.len(), 2, "{:?}", ui.messages);
    let down = "Ethernet (Test Adapter), down, no address";
    for message in &ui.messages {
        assert!(message.text.contains(down), "{}", message.text);
        // The network's own driver may be the one that did not load.
        assert!(message.text.contains("bad.inf did not load"));
    }
    let waits = ui
        .shown
        .iter()
        .filter(|view| view.step.starts_with("Waiting"));
    assert!(waits.clone().count() >= 2);
    assert!(waits.into_iter().all(|view| view.details.contains(down)));
    let errors = ran
        .log
        .iter()
        .filter(|(severity, _)| *severity == Severity::Error);
    assert_eq!(errors.count(), 2, "{:?}", ran.log);
}

#[test]
fn a_bad_config_file_stops_the_start_with_an_error_that_names_it() {
    let dir = TestDir::create("winpe-config");
    let files = boot_image(&dir);
    fs::write(&files.config, "server_url = \"http://plain\"\n").expect("write the config file");

    let ran = start(&files, &mut FakeScreen::default(), &Cell::new(true));

    let error = ran.result.expect_err("the config file is bad");
    assert!(matches!(error, StartError::Config { .. }), "{error}");
    let error = error.to_string();
    assert!(error.contains("agent.toml"), "{error}");
    assert!(error.contains("does not parse"), "{error}");
}

#[test]
fn an_image_with_no_drivers_and_a_missing_wpeinit_still_starts() {
    let dir = TestDir::create("winpe-bare");
    let mut files = boot_image(&dir);
    files.programs = Programs::in_folder(Path::new(r"C:\no such folder"));
    files.drivers = dir.file("no drivers");

    let ran = start(&files, &mut FakeScreen::default(), &Cell::new(true));

    assert!(ran.result.is_ok(), "{:?}", ran.result);
    let [problem] = ran.problems.as_slice() else {
        panic!("not one problem: {:?}", ran.problems);
    };
    assert!(problem.starts_with("cannot start wpeinit"), "{problem}");
}

/// The lines of the log that name the PXE server's reply.
fn reply_lines(ran: &Ran) -> Vec<Severity> {
    ran.log
        .iter()
        .filter(|(_, text)| text.contains("booted WinPE"))
        .map(|(severity, _)| *severity)
        .collect()
}

/// The reply names a server at `10.41.0.1`. Whatever it holds, the start goes
/// on and gives the server of the config file.
#[test]
fn the_reply_of_the_pxe_server_changes_only_the_log() {
    let dir = TestDir::create("winpe-boot-server");
    let files = boot_image(&dir);
    let config = fs::read_to_string(&files.config).expect("read the config file");
    let mut reply = vec![0; 236];
    reply[20..24].copy_from_slice(&[10, 41, 0, 1]);
    reply.extend([99, 130, 83, 99, 255]);
    type Reply = io::Result<Option<Vec<u8>>>;
    let replies: [(Reply, &[Severity]); 4] = [
        (Ok(Some(reply)), &[Severity::Info]),
        (Ok(None), &[]),
        (Ok(Some(vec![1, 2, 3])), &[Severity::Warning]),
        (Err(io::Error::other("no access")), &[Severity::Warning]),
    ];
    for (reply, expected) in replies {
        let mut reply = Some(reply);
        let ran = start_with_reply(
            &files,
            &mut FakeScreen::default(),
            &Cell::new(true),
            &mut || reply.take().expect("one read"),
        );
        assert_eq!(reply_lines(&ran), expected, "{:?}", ran.log);
        let url = ran.result.expect("the start succeeds");
        assert!(
            config.contains(url.trim_end_matches('/')),
            "{url}: {config}"
        );
        // The driver that does not load is the only problem on the screen.
        assert_eq!(ran.problems.len(), 1, "{:?}", ran.problems);
    }
}

/// The Windows of the CI job did not boot from a PXE server.
#[test]
fn a_windows_that_no_pxe_server_booted_has_no_reply() {
    let value = crate::winpe::boot_server::read().expect("read the registry");
    assert_eq!(value, None);
}

#[test]
fn a_restart_waits_until_the_command_prompt_is_closed() {
    let mut ui = FakeScreen {
        command_prompt: Cell::new(3),
        ..FakeScreen::default()
    };
    wait_for_command_prompts(&mut ui, Duration::from_millis(1)).expect("the screen works");
    assert_eq!(ui.shown.len(), 3, "the restart did not wait");
    assert_eq!(ui.command_prompt.get(), 0);
    assert!(ui.shown[0].step.contains("command prompt"));
}

#[test]
fn output_that_is_not_utf_8_is_read_in_the_oem_code_page() {
    assert_eq!(console_text("Größe".as_bytes()), "Größe");
    // The byte is no UTF-8. Its character depends on the PC's code page, and
    // the ASCII around it does not.
    let text = console_text(b"Gr\x94sse");
    assert!(text.starts_with("Gr") && text.ends_with("sse"), "{text}");
}

/// The command keeps this value until it ends. `SetThreadExecutionState`
/// returns the state that the thread had before.
#[test]
fn the_pc_stays_awake_while_the_agent_holds_the_request() {
    let awake = KeepAwake::start().expect("SetThreadExecutionState");
    // SAFETY: the calls take flags and need no other input.
    let held = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    assert!(held.contains(ES_SYSTEM_REQUIRED), "{held:?}");
    drop(awake);
    // SAFETY: as above.
    let after = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    assert!(!after.contains(ES_SYSTEM_REQUIRED), "{after:?}");
}

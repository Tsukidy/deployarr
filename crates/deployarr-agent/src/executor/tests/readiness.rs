//! Tests of the `CheckReadiness` step with stand-ins for the facts, and once
//! with the facts of the Windows that runs them. CI runs them on its Windows
//! job. `readiness::tests` covers the compare itself.

use deployarr_core::agent_api::{Disk, Facts, FirmwareType, TpmVersion};
use deployarr_core::store::{Source, Value};
use deployarr_core::variable::VarName;
use deployarr_engine::{Event, RunState, Severity, StepFailure, StepOutcome, Stop};
use serde_json::json;
use windows::Win32::Foundation::E_FAIL;

use super::{errors, folder, lines, run_with};
use crate::content::ContentFolder;
use crate::executor::{Gather, WinPeExecutor};
use crate::gather::{self, Gathered};
use crate::testing::step;

/// The line that the stand-ins for `gather` log.
const GATHER_LINE: &str = "a line of the gather";

/// A PC that meets every check but the memory check and the Secure Boot
/// check, whose fact is unknown.
fn small_pc(log: &mut dyn FnMut(&str)) -> Gathered {
    log(GATHER_LINE);
    Gathered {
        facts: Facts {
            memory_mib: Some(2048),
            disks: Some(vec![Disk {
                number: Some(0),
                size_bytes: Some(32_000_000_000),
                bus_type: Some(17),
                removable: Some(false),
            }]),
            processor_cores: Some(4),
            firmware_type: Some(FirmwareType::Uefi),
            tpm_version: Some(TpmVersion::V2_0),
            ..Facts::default()
        },
        ..Gathered::default()
    }
}

/// A PC that meets every check but the disk check, because it has two internal
/// disks.
fn two_disk_pc(_: &mut dyn FnMut(&str)) -> Gathered {
    let disk = |number, size_bytes, bus_type| Disk {
        number: Some(number),
        size_bytes: Some(size_bytes),
        bus_type: Some(bus_type),
        removable: Some(false),
    };
    let mut gathered = small_pc(&mut |_| ());
    gathered.facts.memory_mib = Some(4096);
    gathered.facts.secure_boot = Some(true);
    gathered.facts.disks = Some(vec![
        disk(0, 500_000_000_000, 17),
        disk(1, 4_000_000_000_000, 11),
    ]);
    gathered
}

/// Runs one `CheckReadiness` step, node 2, on the PC of `gather`. The memory
/// check has the mode `memory`, the TPM check is off, and the others have the
/// mode `rest`.
fn check(gather: Gather, memory: &str, rest: &str) -> (Stop, RunState, Vec<Event>) {
    let dir = folder();
    let content = ContentFolder::new(dir.file(ContentFolder::NAME));
    let mut executor = WinPeExecutor::new(content, dir.file("scripts"));
    executor.gather = gather;
    let mut step = step(
        2,
        json!({ "check_readiness": { "checks": {
            "memory": { "min_mib": 4096, "mode": memory },
            "disk": { "min_gb": 32, "mode": rest },
            "processor": { "min_cores": 2, "mode": rest },
            "uefi": rest,
            "tpm_2_0": "off",
            "secure_boot": rest,
        } } }),
    );
    step["step"]["run_in"] = json!("win_pe");
    run_with(&dir, vec![step], &mut executor)
}

fn assert_variable(state: &RunState, name: &str, value: &str) {
    let name: VarName = name.parse().expect("a valid name");
    let var = state.vars.get(&name).expect("the step set the variable");
    assert_eq!(var.value(), &Value::from(value), "{name}");
    assert_eq!(var.source(), &Source::Agent, "{name}");
}

const MEMORY_LINE: &str =
    "the `memory` check failed: the required value is 4096 MiB, and the value found is 2048 MiB";
const SECURE_BOOT_LINE: &str =
    "the `secure_boot` check failed: the required value is on, and the value found is unknown";

#[test]
fn failed_checks_in_fail_mode_fail_the_step_after_every_check_ran() {
    let (stop, state, events) = check(small_pc, "fail", "fail");
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last.as_ref().map(|last| &last.outcome),
        Some(&StepOutcome::Failed(StepFailure::Reason {
            code: E_FAIL.0,
            reason: format!("{MEMORY_LINE}. {SECURE_BOOT_LINE}"),
        }))
    );
    assert_eq!(errors(&events), [MEMORY_LINE, SECURE_BOOT_LINE]);
    let infos = lines(&events, Severity::Info);
    assert!(infos.contains(&GATHER_LINE), "{infos:?}");
    for (name, value) in [
        ("_ReadinessMemory", "failed"),
        ("_ReadinessMemoryRequired", "4096"),
        ("_ReadinessMemoryFound", "2048"),
        ("_ReadinessDisk", "passed"),
        ("_ReadinessTpm20", "off"),
        ("_ReadinessTpm20Found", ""),
        ("_ReadinessSecureBootFound", "unknown"),
    ] {
        assert_variable(&state, name, value);
    }
}

#[test]
fn failed_checks_in_warn_mode_log_a_warning_and_the_step_succeeds() {
    let (stop, state, events) = check(small_pc, "warn", "warn");
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(errors(&events), [""; 0]);
    assert_eq!(
        lines(&events, Severity::Warning),
        [MEMORY_LINE, SECURE_BOOT_LINE]
    );
    assert_variable(&state, "_ReadinessMemory", "warned");
}

#[test]
fn a_check_that_is_off_does_not_fail_the_step() {
    let (stop, state, events) = check(small_pc, "off", "warn");
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(lines(&events, Severity::Warning), [SECURE_BOOT_LINE]);
    assert_variable(&state, "_ReadinessMemory", "off");
}

const TWO_DISKS_LINES: [&str; 3] = [
    "the `disk` check failed: the required value is 32 GB, and the value found is several",
    "possible target: disk 0, 500 GB, bus type 17 (NVMe)",
    "possible target: disk 1, 4000 GB, bus type 11 (SATA)",
];

#[test]
fn two_internal_disks_fail_the_step_and_the_reason_lists_both() {
    let (stop, state, events) = check(two_disk_pc, "fail", "fail");
    assert!(matches!(stop, Stop::Failed(_)), "{stop:?}");
    assert_eq!(
        state.last.as_ref().map(|last| &last.outcome),
        Some(&StepOutcome::Failed(StepFailure::Reason {
            code: E_FAIL.0,
            reason: TWO_DISKS_LINES.join(". "),
        }))
    );
    assert_eq!(errors(&events), TWO_DISKS_LINES);
    assert_variable(&state, "_ReadinessDisk", "failed");
    assert_variable(&state, "_ReadinessDiskFound", "several");
}

#[test]
fn two_internal_disks_in_warn_mode_log_a_warning_and_the_step_succeeds() {
    let (stop, state, events) = check(two_disk_pc, "warn", "warn");
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    assert_eq!(lines(&events, Severity::Warning), TWO_DISKS_LINES);
    assert_variable(&state, "_ReadinessDisk", "warned");
    assert_variable(&state, "_ReadinessDiskFound", "several");
}

/// The runner has cores, so the step has read the real facts.
#[test]
fn the_step_reads_the_facts_of_the_pc() {
    let (stop, state, events) = check(gather::gather, "warn", "warn");
    assert_eq!(stop, Stop::Finished, "{events:#?}");
    let name: VarName = "_ReadinessProcessorFound".parse().expect("a valid name");
    let cores = state.vars.get(&name).expect("the step set the variable");
    let Value::Scalar(cores) = cores.value() else {
        panic!("{cores:?}");
    };
    assert!(cores.parse::<u32>().is_ok_and(|cores| cores > 0), "{cores}");
}

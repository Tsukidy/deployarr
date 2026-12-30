use deployarr_core::action::{DiskCheck, MemoryCheck, ProcessorCheck};

use super::*;

/// The number of `BusTypeUsb` in Windows' `STORAGE_BUS_TYPE`.
const BUS_TYPE_USB: u32 = 7;

/// The Windows 11 minimums, with every check in `mode`.
fn checks(mode: CheckMode) -> ReadinessChecks {
    ReadinessChecks {
        memory: Some(MemoryCheck {
            min_mib: 4096,
            mode,
        }),
        disk: Some(DiskCheck { min_gb: 64, mode }),
        processor: Some(ProcessorCheck { min_cores: 2, mode }),
        uefi: Some(mode),
        tpm_2_0: Some(mode),
        secure_boot: Some(mode),
    }
}

fn internal(size_bytes: u64) -> Disk {
    Disk {
        number: Some(0),
        size_bytes: Some(size_bytes),
        bus_type: Some(17),
        removable: Some(false),
    }
}

fn usb(size_bytes: u64) -> Disk {
    Disk {
        bus_type: Some(BUS_TYPE_USB),
        ..internal(size_bytes)
    }
}

/// A PC that is exactly at each minimum of [`checks`].
fn good_pc() -> Facts {
    Facts {
        memory_mib: Some(4096),
        disks: Some(vec![internal(64 * GB)]),
        processor_cores: Some(2),
        firmware_type: Some(FirmwareType::Uefi),
        tpm_version: Some(TpmVersion::V2_0),
        secure_boot: Some(true),
        ..Facts::default()
    }
}

/// A PC that is below each minimum of [`checks`].
fn bad_pc() -> Facts {
    Facts {
        memory_mib: Some(4095),
        disks: Some(vec![internal(64 * GB - 1)]),
        processor_cores: Some(1),
        firmware_type: Some(FirmwareType::Bios),
        tpm_version: Some(TpmVersion::V1_2),
        secure_boot: Some(false),
        ..Facts::default()
    }
}

/// The result, the required value, and the value found of each check.
fn values(mode: CheckMode, facts: &Facts) -> Vec<(CheckResult, String, String)> {
    let checked = compare(&checks(mode), facts).expect("every check is set");
    let order: Vec<_> = checked.iter().map(|checked| checked.check).collect();
    assert_eq!(order, ReadinessCheck::ALL);
    checked
        .into_iter()
        .map(|checked| (checked.result, checked.required, checked.found))
        .collect()
}

/// What [`values`] gives when every check has `result` and the PC has
/// `found`.
fn expected(result: CheckResult, found: [&str; 6]) -> Vec<(CheckResult, String, String)> {
    ["4096", "64", "2", "uefi", "2.0", "on"]
        .into_iter()
        .zip(found)
        .map(|(required, found)| (result, required.to_owned(), found.to_owned()))
        .collect()
}

const GOOD: [&str; 6] = ["4096", "64", "2", "uefi", "2.0", "on"];
const BAD: [&str; 6] = ["4095", "63", "1", "bios", "1.2", "off"];

#[test]
fn each_check_passes_at_its_minimum() {
    for mode in [CheckMode::Fail, CheckMode::Warn] {
        assert_eq!(
            values(mode, &good_pc()),
            expected(CheckResult::Passed, GOOD)
        );
    }
}

#[test]
fn each_check_below_its_minimum_fails_or_warns_by_its_mode() {
    assert_eq!(
        values(CheckMode::Fail, &bad_pc()),
        expected(CheckResult::Failed, BAD)
    );
    assert_eq!(
        values(CheckMode::Warn, &bad_pc()),
        expected(CheckResult::Warned, BAD)
    );
}

#[test]
fn each_unknown_fact_fails_or_warns_by_the_mode_of_its_check() {
    let unknown = Facts::default();
    assert_eq!(
        values(CheckMode::Fail, &unknown),
        expected(CheckResult::Failed, [UNKNOWN; 6])
    );
    assert_eq!(
        values(CheckMode::Warn, &unknown),
        expected(CheckResult::Warned, [UNKNOWN; 6])
    );
}

#[test]
fn a_check_that_is_off_is_skipped() {
    let off = (CheckResult::Off, String::new(), String::new());
    for facts in [good_pc(), bad_pc(), Facts::default()] {
        assert_eq!(values(CheckMode::Off, &facts), vec![off.clone(); 6]);
    }
}

#[test]
fn an_unset_check_is_an_error_that_names_it() {
    let mut checks = checks(CheckMode::Fail);
    checks.tpm_2_0 = None;
    assert_eq!(compare(&checks, &good_pc()), Err(ReadinessCheck::Tpm20));
}

/// The disk check of a 32 GB minimum on a PC with `disks`.
fn disk_of(disks: Vec<Disk>) -> (bool, String) {
    let measured = disk(32, Some(&disks));
    (measured.met, measured.found)
}

#[test]
fn a_disk_of_32_000_000_000_bytes_is_32_gb() {
    assert_eq!(
        disk_of(vec![internal(32_000_000_000)]),
        (true, "32".to_owned())
    );
    assert_eq!(
        disk_of(vec![internal(31_999_999_999)]),
        (false, "31".to_owned())
    );
}

#[test]
fn the_disk_check_reads_the_only_disk_that_is_not_usb_and_not_removable() {
    let removable = Disk {
        removable: Some(true),
        ..internal(500 * GB)
    };
    assert_eq!(
        disk_of(vec![usb(500 * GB), removable.clone(), internal(20 * GB)]),
        (false, "20".to_owned())
    );
    assert_eq!(
        disk_of(vec![usb(500 * GB), removable]),
        (false, "none".to_owned())
    );
    assert_eq!(disk_of(Vec::new()), (false, "none".to_owned()));
}

#[test]
fn a_disk_that_the_agent_could_not_read_makes_the_disk_unknown() {
    let unknown = (false, UNKNOWN.to_owned());
    // The unread disk can be a second internal one.
    assert_eq!(disk_of(vec![Disk::default(), internal(500 * GB)]), unknown);
    assert_eq!(disk_of(vec![internal(500 * GB), Disk::default()]), unknown);
    let no_size = Disk {
        size_bytes: None,
        ..internal(0)
    };
    assert_eq!(disk_of(vec![no_size]), unknown);
    let unread_usb = Disk {
        bus_type: Some(BUS_TYPE_USB),
        ..Disk::default()
    };
    assert_eq!(
        disk_of(vec![unread_usb, internal(500 * GB)]),
        (true, "500".to_owned())
    );
}

/// The disk check of a PC with a disk of each size, in gigabytes, with the
/// disk numbers from 0.
fn disk_check(mode: CheckMode, sizes_gb: &[u64]) -> Checked {
    let disks = (0..)
        .zip(sizes_gb)
        .map(|(number, size)| Disk {
            number: Some(number),
            ..internal(size * GB)
        })
        .collect();
    let facts = Facts {
        disks: Some(disks),
        ..good_pc()
    };
    compare(&checks(mode), &facts)
        .expect("every check is set")
        .remove(1)
}

#[test]
fn two_internal_disks_do_not_meet_the_disk_check_whatever_their_sizes_are() {
    for sizes in [[500, 4000], [4000, 500], [20, 500], [20, 20]] {
        let checked = disk_check(CheckMode::Fail, &sizes);
        assert_eq!(checked.check, ReadinessCheck::Disk);
        assert_eq!(checked.result, CheckResult::Failed);
        assert_eq!(checked.found, "several");
        assert_eq!(
            checked.line(),
            "the `disk` check failed: the required value is 64 GB, and the value found is several"
        );
        assert_eq!(
            checked.targets,
            [0, 1].map(|number| format!(
                "possible target: disk {number}, {} GB, bus type 17 (NVMe)",
                sizes[number]
            ))
        );
        assert_eq!(
            disk_check(CheckMode::Warn, &sizes).result,
            CheckResult::Warned
        );
    }
    let targets = disk_check(CheckMode::Fail, &[500]).targets;
    assert_eq!(targets, [""; 0]);
}

/// The log lines of every check.
fn lines(mode: CheckMode, facts: &Facts) -> Vec<String> {
    compare(&checks(mode), facts)
        .expect("every check is set")
        .iter()
        .map(Checked::line)
        .collect()
}

#[test]
fn the_line_of_a_failed_check_names_it_with_both_values() {
    let expected = [
        "the `memory` check failed: the required value is 4096 MiB, and the value found is 4095 MiB",
        "the `disk` check failed: the required value is 64 GB, and the value found is 63 GB",
        "the `processor` check failed: the required value is 2, and the value found is 1",
        "the `uefi` check failed: the required value is uefi, and the value found is bios",
        "the `tpm_2_0` check failed: the required value is 2.0, and the value found is 1.2",
        "the `secure_boot` check failed: the required value is on, and the value found is off",
    ];
    assert_eq!(lines(CheckMode::Fail, &bad_pc()), expected);
    assert_eq!(lines(CheckMode::Warn, &bad_pc()), expected);
}

#[test]
fn the_line_of_an_unknown_fact_says_so() {
    for line in lines(CheckMode::Fail, &Facts::default()) {
        assert!(line.ends_with("and the value found is unknown"), "{line}");
    }
}

#[test]
fn each_check_has_its_three_variables() {
    let checked = compare(&checks(CheckMode::Fail), &bad_pc()).expect("every check is set");
    let variables: Vec<String> = checked
        .iter()
        .flat_map(Checked::variables)
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    assert_eq!(
        variables,
        [
            "_ReadinessMemory=failed",
            "_ReadinessMemoryRequired=4096",
            "_ReadinessMemoryFound=4095",
            "_ReadinessDisk=failed",
            "_ReadinessDiskRequired=64",
            "_ReadinessDiskFound=63",
            "_ReadinessProcessor=failed",
            "_ReadinessProcessorRequired=2",
            "_ReadinessProcessorFound=1",
            "_ReadinessUefi=failed",
            "_ReadinessUefiRequired=uefi",
            "_ReadinessUefiFound=bios",
            "_ReadinessTpm20=failed",
            "_ReadinessTpm20Required=2.0",
            "_ReadinessTpm20Found=1.2",
            "_ReadinessSecureBoot=failed",
            "_ReadinessSecureBootRequired=on",
            "_ReadinessSecureBootFound=off",
        ]
    );
}

//! The TPM version, from `Tbsi_GetDeviceInfo` or else from the IDs of the
//! TPM's device.
//!
//! `docs/architecture/agent.md#tpm-version` holds the rules.

use std::fmt;
use std::io;

use deployarr_core::agent_api::TpmVersion;

use super::ScannedDevice;

/// The IDs that base WinPE's `tpm.inf` binds to the TPM driver, with the TPM
/// version of each ID's description
/// (`docs/research/winpe-10.1.26100.9457.md#tbsdll`).
const TPM_IDS: [(&str, TpmVersion); 10] = [
    (r"ACPI\PNP0C31", TpmVersion::V1_2),
    ("*PNP0C31", TpmVersion::V1_2),
    (r"ACPI\BCM0101", TpmVersion::V1_2),
    (r"ACPI\BCM0102", TpmVersion::V1_2),
    (r"ACPI\FTPM0101", TpmVersion::V2_0),
    ("*FTPM0101", TpmVersion::V2_0),
    (r"ACPI\MSFT0101", TpmVersion::V2_0),
    ("*MSFT0101", TpmVersion::V2_0),
    (
        r"{36DEAA79-C5DD-447C-95E6-B3859589291A}\TrEETPM",
        TpmVersion::V2_0,
    ),
    (
        r"{1F75CF6D-F709-4C0C-8BCB-0CDCA1289DDD}\TrEETPM",
        TpmVersion::V2_0,
    ),
];

/// The device status flag `DN_STARTED` of `cfg.h`.
const DN_STARTED: u32 = 0x8;
/// The device status flag `DN_HAS_PROBLEM` of `cfg.h`.
const DN_HAS_PROBLEM: u32 = 0x400;

/// What `CM_Get_DevNode_Status` says about a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceStatus {
    /// The `DN_` flags.
    pub flags: u32,
    /// The `CM_PROB_` code. It means something only with `DN_HAS_PROBLEM`.
    pub problem: u32,
}

impl DeviceStatus {
    /// Whether the device has started with no problem code.
    fn counts(self) -> bool {
        self.flags & (DN_STARTED | DN_HAS_PROBLEM) == DN_STARTED
    }
}

/// Writes the status flags and the problem code.
impl fmt::Display for DeviceStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "status {:#010x}, ", self.flags)?;
        if self.flags & DN_HAS_PROBLEM == 0 {
            f.write_str("no problem code")
        } else {
            write!(f, "problem code {}", self.problem)
        }
    }
}

/// A present device that lists an ID of [`TPM_IDS`].
struct Matched<'a> {
    device: &'a ScannedDevice,
    /// The ID that decides the version, as the device lists it.
    id: &'a str,
    /// Whether `id` is a hardware ID. It is a compatible ID otherwise.
    hardware: bool,
    version: TpmVersion,
    status: DeviceStatus,
}

/// Writes the device, the ID, its kind, and the device's status.
impl fmt::Display for Matched<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "device {} with the {} ID {}, {}",
            self.device.instance_id,
            if self.hardware {
                "hardware"
            } else {
                "compatible"
            },
            self.id,
            self.status
        )
    }
}

/// The TPM version, or `None` when it is unknown. `tbs` is the `tpmVersion`
/// that `Tbsi_GetDeviceInfo` gave, or why it gave none. `log` gets the source
/// of the version.
pub(super) fn tpm_version(
    tbs: &io::Result<u32>,
    scan: &io::Result<Vec<ScannedDevice>>,
    log: &mut dyn FnMut(&str),
) -> Option<TpmVersion> {
    // `TPM_VERSION_12` is 1 and `TPM_VERSION_20` is 2 in `tbs.h`.
    let known = match tbs {
        Ok(1) => Some(TpmVersion::V1_2),
        Ok(2) => Some(TpmVersion::V2_0),
        Ok(other) => {
            log(&format!(
                "Tbsi_GetDeviceInfo gave the tpmVersion {other}. The agent reads the TPM version from the device IDs."
            ));
            None
        }
        Err(error) => {
            log(&format!(
                "{error}. The agent reads the TPM version from the device IDs."
            ));
            None
        }
    };
    if let Some(version) = known {
        log(&format!(
            "The TPM version is {}, from Tbsi_GetDeviceInfo.",
            text(version)
        ));
        return known;
    }
    match scan {
        Ok(devices) => map_devices(devices, log),
        Err(error) => {
            log(&format!(
                "The TPM version is unknown, because the device scan failed: {error}"
            ));
            None
        }
    }
}

/// Maps the IDs of the present devices to a TPM version.
///
/// Only a device that has started with no problem code counts. When two of
/// them read different versions, 2.0 wins.
fn map_devices(devices: &[ScannedDevice], log: &mut dyn FnMut(&str)) -> Option<TpmVersion> {
    let mut matched = Vec::new();
    for device in devices {
        let Some((id, hardware, version)) = tpm_id(device) else {
            continue;
        };
        match device.status {
            Ok(status) => matched.push(Matched {
                device,
                id,
                hardware,
                version,
                status,
            }),
            Err(code) => {
                log(&format!(
                    "The TPM version is unknown, because the device scan failed: CM_Get_DevNode_Status returned the CR_ code {code:#04x} for the device {} with the ID {id}",
                    device.instance_id
                ));
                return None;
            }
        }
    }
    if matched.is_empty() {
        log("The TPM version is unknown, because no present device lists an ID of a TPM.");
        return None;
    }
    let counted = |version| {
        matched
            .iter()
            .find(|device| device.status.counts() && device.version == version)
    };
    let Some(source) = counted(TpmVersion::V2_0).or_else(|| counted(TpmVersion::V1_2)) else {
        let list: Vec<String> = matched.iter().map(ToString::to_string).collect();
        log(&format!(
            "The TPM version is unknown, because no TPM device has started with no problem code: {}",
            list.join("; ")
        ));
        return None;
    };
    for other in &matched {
        if !std::ptr::eq(other, source) {
            log(&format!("The TPM version does not come from the {other}."));
        }
    }
    log(&format!(
        "The TPM version is {}, from the {source}.",
        text(source.version)
    ));
    Some(source.version)
}

/// The ID that decides the device's version: the first ID of the table among
/// its hardware IDs, or else among its compatible IDs. The flag says whether
/// it is a hardware ID.
fn tpm_id(device: &ScannedDevice) -> Option<(&str, bool, TpmVersion)> {
    let first = |ids: &'_ [String]| {
        ids.iter().enumerate().find_map(|(index, id)| {
            TPM_IDS
                .iter()
                .find(|(tpm_id, _)| tpm_id.eq_ignore_ascii_case(id))
                .map(|&(_, version)| (index, version))
        })
    };
    let ids = &device.ids;
    if let Some((index, version)) = first(&ids.hardware_ids) {
        return Some((&ids.hardware_ids[index], true, version));
    }
    let (index, version) = first(&ids.compatible_ids)?;
    Some((&ids.compatible_ids[index], false, version))
}

fn text(version: TpmVersion) -> &'static str {
    match version {
        TpmVersion::V1_2 => "1.2",
        TpmVersion::V2_0 => "2.0",
    }
}

#[cfg(test)]
mod tests {
    use deployarr_core::agent_api::Device;

    use super::*;

    const STARTED: Result<DeviceStatus, u32> = Ok(DeviceStatus {
        flags: 0x0180_200A,
        problem: 0,
    });
    /// `CM_PROB_FAILED_START`, with `DN_STARTED` set too.
    const PROBLEM: Result<DeviceStatus, u32> = Ok(DeviceStatus {
        flags: 0x0180_240A,
        problem: 10,
    });
    const STOPPED: Result<DeviceStatus, u32> = Ok(DeviceStatus {
        flags: 0x0180_2000,
        problem: 0,
    });

    fn device(
        instance_id: &str,
        hardware_ids: &[&str],
        compatible_ids: &[&str],
        status: Result<DeviceStatus, u32>,
    ) -> ScannedDevice {
        let ids = |ids: &[&str]| ids.iter().map(|&id| id.to_owned()).collect();
        ScannedDevice {
            instance_id: instance_id.into(),
            ids: Device {
                hardware_ids: ids(hardware_ids),
                compatible_ids: ids(compatible_ids),
            },
            status,
        }
    }

    fn keyboard() -> ScannedDevice {
        device("KBD", &[r"ACPI\PNP0303"], &[], STARTED)
    }

    /// The version and the log of a PC whose `tbs.dll` does not load.
    fn map(devices: Vec<ScannedDevice>) -> (Option<TpmVersion>, Vec<String>) {
        read(Err(io::Error::other("tbs.dll does not load")), Ok(devices))
    }

    fn read(
        tbs: io::Result<u32>,
        scan: io::Result<Vec<ScannedDevice>>,
    ) -> (Option<TpmVersion>, Vec<String>) {
        let mut lines = Vec::new();
        let version = tpm_version(&tbs, &scan, &mut |line| lines.push(line.to_owned()));
        (version, lines)
    }

    /// The last line, which names the source, holds each of `parts`.
    fn assert_source(lines: &[String], parts: &[&str]) {
        let last = lines.last().unwrap();
        for part in parts {
            assert!(last.contains(part), "{part}: {lines:?}");
        }
    }

    #[test]
    fn tbs_gives_the_version_without_the_scan() {
        for (tpm_version, expected, name) in
            [(1, TpmVersion::V1_2, "1.2"), (2, TpmVersion::V2_0, "2.0")]
        {
            let (version, lines) = read(Ok(tpm_version), Err(io::Error::other("no scan")));
            assert_eq!(version, Some(expected));
            assert_eq!(
                lines,
                [format!(
                    "The TPM version is {name}, from Tbsi_GetDeviceInfo."
                )]
            );
        }
    }

    #[test]
    fn a_tbs_that_gives_no_version_runs_the_mapping_and_is_logged() {
        for (tbs, reason) in [
            (Err(io::Error::other("tbs.dll does not load")), "tbs.dll"),
            (
                Err(io::Error::other("Tbsi_GetDeviceInfo returned 0x8028400f")),
                "0x8028400f",
            ),
            (Ok(0), "tpmVersion 0"),
        ] {
            let tpm = device("TPM-1", &[r"ACPI\MSFT0101"], &[], STARTED);
            let (version, lines) = read(tbs, Ok(vec![keyboard(), tpm]));
            assert_eq!(version, Some(TpmVersion::V2_0));
            assert_eq!(lines.len(), 2);
            assert!(lines[0].contains(reason), "{lines:?}");
            assert_source(
                &lines,
                &[
                    "is 2.0",
                    "TPM-1",
                    r"hardware ID ACPI\MSFT0101",
                    "status 0x0180200a",
                    "no problem code",
                ],
            );
        }
    }

    #[test]
    fn each_id_of_the_table_gives_its_version_in_any_case_and_list() {
        for (id, expected) in TPM_IDS {
            for id in [
                id.to_owned(),
                id.to_ascii_lowercase(),
                id.to_ascii_uppercase(),
            ] {
                let hardware = device("TPM-1", &[r"ACPI\VEN_INTC", &id], &[], STARTED);
                let (version, lines) = map(vec![hardware]);
                assert_eq!(version, Some(expected), "{id}");
                assert_source(&lines, &[&format!("hardware ID {id}")]);

                let compatible = device("TPM-1", &[r"ACPI\VEN_INTC"], &["X", &id], STARTED);
                let (version, lines) = map(vec![compatible]);
                assert_eq!(version, Some(expected), "{id}");
                assert_source(&lines, &[&format!("compatible ID {id}")]);
            }
        }
    }

    #[test]
    fn a_device_with_ids_of_both_versions_reads_its_first_hardware_id() {
        for (hardware, compatible, expected) in [
            (
                vec![r"ACPI\PNP0C31"],
                vec![r"ACPI\MSFT0101"],
                TpmVersion::V1_2,
            ),
            (
                vec![r"ACPI\MSFT0101", r"ACPI\PNP0C31"],
                vec![],
                TpmVersion::V2_0,
            ),
            (
                vec!["X"],
                vec![r"ACPI\PNP0C31", r"ACPI\MSFT0101"],
                TpmVersion::V1_2,
            ),
        ] {
            let (version, _) = map(vec![device("TPM-1", &hardware, &compatible, STARTED)]);
            assert_eq!(version, Some(expected), "{hardware:?} {compatible:?}");
        }
    }

    #[test]
    fn two_counted_devices_of_different_versions_read_2_0() {
        let old = device("TPM-OLD", &[r"ACPI\PNP0C31"], &[], STARTED);
        let new = device("TPM-NEW", &[r"ACPI\MSFT0101"], &[], STARTED);
        for devices in [vec![old.clone(), new.clone()], vec![new, old]] {
            let (version, lines) = map(devices);
            assert_eq!(version, Some(TpmVersion::V2_0));
            assert_source(&lines, &["is 2.0", "TPM-NEW"]);
            assert!(lines[1].contains("TPM-OLD"), "{lines:?}");
        }
    }

    #[test]
    fn a_counted_1_2_device_wins_over_a_2_0_device_that_does_not_count() {
        let (version, lines) = map(vec![
            device("TPM-NEW", &[r"ACPI\MSFT0101"], &[], PROBLEM),
            device("TPM-OLD", &[r"ACPI\PNP0C31"], &[], STARTED),
        ]);
        assert_eq!(version, Some(TpmVersion::V1_2));
        assert_source(&lines, &["is 1.2", "TPM-OLD", r"hardware ID ACPI\PNP0C31"]);
        assert!(lines[1].contains("problem code 10"), "{lines:?}");
    }

    #[test]
    fn a_device_with_a_problem_or_not_started_does_not_count() {
        for status in [PROBLEM, STOPPED] {
            let (version, _) = map(vec![device("TPM-1", &[r"ACPI\MSFT0101"], &[], status)]);
            assert_eq!(version, None, "{status:?}");
        }
        let (version, lines) = map(vec![
            device("TPM-1", &[r"ACPI\MSFT0101"], &[], PROBLEM),
            device("TPM-2", &["X"], &[r"ACPI\PNP0C31"], STOPPED),
        ]);
        assert_eq!(version, None);
        assert_source(
            &lines,
            &[
                "is unknown",
                r"TPM-1 with the hardware ID ACPI\MSFT0101, status 0x0180240a, problem code 10",
                r"TPM-2 with the compatible ID ACPI\PNP0C31, status 0x01802000, no problem code",
            ],
        );
    }

    #[test]
    fn no_matching_id_is_unknown() {
        for devices in [
            vec![],
            vec![keyboard()],
            vec![device("X", &[r"ACPI\MSFT0101X"], &[], STARTED)],
        ] {
            let (version, lines) = map(devices);
            assert_eq!(version, None);
            assert_source(&lines, &["is unknown", "no present device lists an ID"]);
        }
    }

    #[test]
    fn a_failed_scan_is_unknown_and_gives_its_error() {
        let (version, lines) = read(
            Err(io::Error::other("tbs.dll does not load")),
            Err(io::Error::from_raw_os_error(1722)),
        );
        assert_eq!(version, None);
        assert_source(
            &lines,
            &["is unknown", "device scan failed", "os error 1722"],
        );
    }

    /// The failure of one matched device fails the scan, even when another one
    /// counts. A device that does not match has no part in it.
    #[test]
    fn a_failed_status_call_on_a_matched_device_is_a_failed_scan() {
        let counted = device("TPM-1", &[r"ACPI\MSFT0101"], &[], STARTED);
        let failed = device("TPM-2", &[r"ACPI\PNP0C31"], &[], Err(0x0D));
        for devices in [
            vec![counted.clone(), failed.clone()],
            vec![failed, counted.clone()],
        ] {
            let (version, lines) = map(devices);
            assert_eq!(version, None);
            assert_source(&lines, &["device scan failed", "CR_ code 0x0d", "TPM-2"]);
        }
        let other = device("KBD", &[r"ACPI\PNP0303"], &[], Err(0x0D));
        assert_eq!(map(vec![other, counted]).0, Some(TpmVersion::V2_0));
    }
}

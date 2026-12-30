//! The compare of a `CheckReadiness` step: the PC's facts against the step's
//! six checks.
//!
//! [`compare`] calls no Windows function, so its tests run on every platform.
//! `docs/architecture/readiness-check.md` holds the rules.

use deployarr_core::action::{CheckMode, ReadinessCheck, ReadinessChecks};
use deployarr_core::agent_api::{Disk, Facts, FirmwareType, TpmVersion};
use deployarr_core::variable::VarName;

#[cfg(test)]
mod tests;

/// The bytes of a decimal gigabyte, the unit of `DiskCheck::min_gb`.
const GB: u64 = 1_000_000_000;
/// The number of `BusTypeUsb` in Windows' `STORAGE_BUS_TYPE`.
const BUS_TYPE_USB: u32 = 7;
/// The value found of a fact that the agent could not read.
const UNKNOWN: &str = "unknown";

/// How one check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckResult {
    Passed,
    /// The PC does not meet the check, and the check's mode is warn.
    Warned,
    /// The PC does not meet the check, and the check's mode is fail.
    Failed,
    /// The check is off, so nothing was compared.
    Off,
}

impl CheckResult {
    /// The value of the check's result variable.
    pub fn name(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Warned => "warned",
            Self::Failed => "failed",
            Self::Off => "off",
        }
    }
}

/// One check after the compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub check: ReadinessCheck,
    pub result: CheckResult,
    /// The value that the check requires. Empty when the check is off.
    pub required: String,
    /// The value that the PC has. Empty when the check is off.
    pub found: String,
    /// What follows a number in the log line, such as ` MiB`.
    unit: &'static str,
}

impl Checked {
    /// The check's variables with their values: the result, the required
    /// value, and the value found.
    pub fn variables(&self) -> [(VarName, &str); 3] {
        let name = match self.check {
            ReadinessCheck::Memory => "Memory",
            ReadinessCheck::Disk => "Disk",
            ReadinessCheck::Processor => "Processor",
            ReadinessCheck::Uefi => "Uefi",
            ReadinessCheck::Tpm20 => "Tpm20",
            ReadinessCheck::SecureBoot => "SecureBoot",
        };
        [
            ("", self.result.name()),
            ("Required", &self.required),
            ("Found", &self.found),
        ]
        .map(|(suffix, value)| {
            let name = format!("_Readiness{name}{suffix}");
            (name.parse().expect("a valid variable name"), value)
        })
    }

    /// The check's log line.
    pub fn line(&self) -> String {
        let check = self.check.name();
        let ended = match self.result {
            CheckResult::Off => return format!("the `{check}` check is off"),
            CheckResult::Passed => "passed",
            CheckResult::Warned | CheckResult::Failed => "failed",
        };
        let with_unit = |value: &str| {
            let is_number = value.bytes().all(|byte| byte.is_ascii_digit());
            format!("{value}{}", if is_number { self.unit } else { "" })
        };
        format!(
            "the `{check}` check {ended}: the required value is {}, and the value found is {}",
            with_unit(&self.required),
            with_unit(&self.found)
        )
    }
}

/// Compares `facts` with `checks`, and returns every check in the order of
/// [`ReadinessCheck::ALL`]. A fact that is unknown does not meet its check.
///
/// # Errors
///
/// The first check that is unset. The server sets every check when it plans
/// the deployment, so its program holds none.
pub fn compare(checks: &ReadinessChecks, facts: &Facts) -> Result<Vec<Checked>, ReadinessCheck> {
    let compare_one = |check| {
        let (mode, measured) = match check {
            ReadinessCheck::Memory => checks
                .memory
                .as_ref()
                .map(|set| (set.mode, at_least(set.min_mib, facts.memory_mib, " MiB"))),
            ReadinessCheck::Disk => checks
                .disk
                .as_ref()
                .map(|set| (set.mode, disk(set.min_gb, facts.disks.as_deref()))),
            ReadinessCheck::Processor => checks
                .processor
                .as_ref()
                .map(|set| (set.mode, at_least(set.min_cores, facts.processor_cores, ""))),
            ReadinessCheck::Uefi => checks.uefi.map(|mode| {
                let found = facts.firmware_type.map(|firmware| match firmware {
                    FirmwareType::Uefi => "uefi",
                    FirmwareType::Bios => "bios",
                });
                (mode, equals("uefi", found))
            }),
            ReadinessCheck::Tpm20 => checks.tpm_2_0.map(|mode| {
                let found = facts.tpm_version.map(|version| match version {
                    TpmVersion::V1_2 => "1.2",
                    TpmVersion::V2_0 => "2.0",
                });
                (mode, equals("2.0", found))
            }),
            ReadinessCheck::SecureBoot => checks.secure_boot.map(|mode| {
                let found = facts.secure_boot.map(|on| if on { "on" } else { "off" });
                (mode, equals("on", found))
            }),
        }
        .ok_or(check)?;
        let result = match mode {
            CheckMode::Off => {
                return Ok(Checked {
                    check,
                    result: CheckResult::Off,
                    required: String::new(),
                    found: String::new(),
                    unit: "",
                });
            }
            _ if measured.met => CheckResult::Passed,
            CheckMode::Warn => CheckResult::Warned,
            CheckMode::Fail => CheckResult::Failed,
        };
        Ok(Checked {
            check,
            result,
            required: measured.required,
            found: measured.found,
            unit: measured.unit,
        })
    };
    ReadinessCheck::ALL
        .iter()
        .copied()
        .map(compare_one)
        .collect()
}

/// A fact beside the value that its check requires.
struct Measured {
    met: bool,
    required: String,
    found: String,
    unit: &'static str,
}

fn at_least(min: u32, found: Option<u32>, unit: &'static str) -> Measured {
    Measured {
        met: found.is_some_and(|found| found >= min),
        required: min.to_string(),
        found: found.map_or_else(|| UNKNOWN.to_owned(), |found| found.to_string()),
        unit,
    }
}

fn equals(required: &str, found: Option<&str>) -> Measured {
    Measured {
        met: found == Some(required),
        required: required.to_owned(),
        found: found.unwrap_or(UNKNOWN).to_owned(),
        unit: "",
    }
}

/// The size found is in whole gigabytes, rounded down. That never changes the
/// result, because the minimum is a whole number of gigabytes.
fn disk(min_gb: u32, disks: Option<&[Disk]>) -> Measured {
    let target = disks.map_or(Target::Unknown, first_internal);
    let size_gb = match target {
        Target::Disk(disk) => disk.size_bytes.map(|bytes| bytes / GB),
        Target::NoDisk | Target::Unknown => None,
    };
    Measured {
        met: size_gb.is_some_and(|size| size >= u64::from(min_gb)),
        required: min_gb.to_string(),
        found: match (size_gb, target) {
            (Some(size), _) => size.to_string(),
            (None, Target::NoDisk) => "none".to_owned(),
            (None, _) => UNKNOWN.to_owned(),
        },
        unit: " GB",
    }
}

/// What `DiskSelector::FirstInternal` picks from a list of disks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target<'a> {
    Disk(&'a Disk),
    /// Every disk is a USB disk or removable, or the list is empty.
    NoDisk,
    /// The bus type or the removable flag of a disk is unknown, and that disk
    /// can be the one to pick.
    Unknown,
}

/// The first disk that is neither a USB disk nor removable.
fn first_internal(disks: &[Disk]) -> Target<'_> {
    disks
        .iter()
        .find_map(|disk| match (disk.bus_type, disk.removable) {
            (Some(BUS_TYPE_USB), _) | (_, Some(true)) => None,
            (Some(_), Some(false)) => Some(Target::Disk(disk)),
            (None, _) | (_, None) => Some(Target::Unknown),
        })
        .unwrap_or(Target::NoDisk)
}

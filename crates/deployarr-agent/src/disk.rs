//! The choice of the disk that deployarr may erase.
//!
//! [`target`] calls no Windows function, so its tests run on every platform.
//! `docs/architecture/disk-layout-and-boot-files.md` holds the rule.

use deployarr_core::agent_api::Disk;

#[cfg(test)]
mod tests;

/// The bytes of a decimal gigabyte, the unit that disks are sold in.
pub(crate) const GB: u64 = 1_000_000_000;

// The numbers of Windows' `STORAGE_BUS_TYPE` that the choice reads.
const BUS_TYPE_UNKNOWN: u32 = 0;
const BUS_TYPE_USB: u32 = 7;

/// What `DiskSelector::FirstInternal` finds on a PC. Only [`Target::One`]
/// names a disk that deployarr may erase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target<'a> {
    /// The only disk that is neither a USB disk nor removable.
    One(&'a Disk),
    /// Every disk is a USB disk or removable, or the PC has no disk.
    NoDisk,
    /// Each of the two or more disks that are known to be neither a USB disk
    /// nor removable, in the order of the list.
    Several(Vec<&'a Disk>),
    /// The list is unknown, or it holds a disk that could be a target, whose
    /// bus type or removable flag is unknown.
    Unknown,
}

/// The disk that deployarr may erase, from the PC's disks. `None` is a list
/// that the agent could not read. The order of the list never changes the
/// answer.
pub fn target(disks: Option<&[Disk]>) -> Target<'_> {
    let Some(disks) = disks else {
        return Target::Unknown;
    };
    let mut targets = Vec::new();
    let mut unknown = false;
    for disk in disks {
        match (disk.bus_type, disk.removable) {
            (Some(BUS_TYPE_USB), _) | (_, Some(true)) => {}
            (None | Some(BUS_TYPE_UNKNOWN), _) | (_, None) => unknown = true,
            (Some(_), Some(false)) => targets.push(disk),
        }
    }
    match targets[..] {
        [_, _, ..] => Target::Several(targets),
        _ if unknown => Target::Unknown,
        [disk] => Target::One(disk),
        [] => Target::NoDisk,
    }
}

/// The disk's number, size, and bus type, for the log. The size is in whole
/// decimal gigabytes, rounded down.
pub fn describe(disk: &Disk) -> String {
    let number = disk.number.map_or_else(
        || "a disk with an unknown number".to_owned(),
        |number| format!("disk {number}"),
    );
    let size = disk.size_bytes.map_or_else(
        || "unknown size".to_owned(),
        |bytes| format!("{} GB", bytes / GB),
    );
    let bus = disk.bus_type.map_or_else(
        || "unknown bus type".to_owned(),
        |bus| {
            let name = match bus {
                1 => " (SCSI)",
                3 => " (ATA)",
                8 => " (RAID)",
                10 => " (SAS)",
                11 => " (SATA)",
                17 => " (NVMe)",
                _ => "",
            };
            format!("bus type {bus}{name}")
        },
    );
    format!("{number}, {size}, {bus}")
}

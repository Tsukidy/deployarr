//! The PXE settings that the admin API reads and replaces. The server writes
//! them, and the web UI reads them, so both share these types.

use alloc::collections::BTreeSet;
use alloc::string::String;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::mac::MacAddress;

/// A whole number from `MIN` to `MAX`. Reading any other number fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct Bounded<const MIN: u32, const MAX: u32>(u32);

impl<const MIN: u32, const MAX: u32> Bounded<MIN, MAX> {
    pub fn get(self) -> u32 {
        self.0
    }
}

/// A number outside the range of a [`Bounded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange {
    value: u32,
    min: u32,
    max: u32,
}

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { value, min, max } = self;
        write!(f, "{value} is not from {min} to {max}")
    }
}

impl core::error::Error for OutOfRange {}

impl<const MIN: u32, const MAX: u32> TryFrom<u32> for Bounded<MIN, MAX> {
    type Error = OutOfRange;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if (MIN..=MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(OutOfRange {
                value,
                min: MIN,
                max: MAX,
            })
        }
    }
}

impl<const MIN: u32, const MAX: u32> From<Bounded<MIN, MAX>> for u32 {
    fn from(bounded: Bounded<MIN, MAX>) -> Self {
        bounded.0
    }
}

/// Which copy of `bootmgfw.efi` UEFI PCs get, by the year of the Microsoft
/// certificate authority that signed it. It is written as `"signed_2023"` or
/// `"signed_2011"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UefiBootManager {
    #[serde(rename = "signed_2023")]
    Signed2023,
    #[serde(rename = "signed_2011")]
    Signed2011,
}

impl UefiBootManager {
    /// The copy as the admin API and the database write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Signed2023 => "signed_2023",
            Self::Signed2011 => "signed_2011",
        }
    }

    /// Reads the text that [`Self::as_str`] writes. `None` for any other
    /// text.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "signed_2023" => Some(Self::Signed2023),
            "signed_2011" => Some(Self::Signed2011),
            _ => None,
        }
    }
}

/// Every PXE setting. Each field is required, because a change replaces them
/// all.
///
/// ```json
/// {
///   "interfaces": ["00:15:5D:01:02:03"],
///   "skip_port_67": false,
///   "uefi_boot_manager": "signed_2023",
///   "bcd_block_size": 1456,
///   "bcd_window_size": 8,
///   "tftp_retransmit_secs": 5,
///   "tftp_retries": 5
/// }
/// ```
///
/// `Default` gives the settings of a new server. It names no interface, so a
/// new server answers no PXE request until an admin chooses one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PxeSettings {
    /// The interfaces that the PXE services listen on, by MAC address. An
    /// address that the JSON repeats counts once.
    pub interfaces: BTreeSet<MacAddress>,
    /// Whether the DHCP service leaves UDP port 67 to another DHCP server on
    /// the host.
    pub skip_port_67: bool,
    pub uefi_boot_manager: UefiBootManager,
    /// `ramdisktftpblocksize` in the BCD templates, in bytes. The TFTP server
    /// takes no `blksize` above 32768.
    pub bcd_block_size: Bounded<512, 32768>,
    /// `ramdisktftpwindowsize` in the BCD templates, in blocks. The TFTP
    /// server takes no `windowsize` above 32.
    pub bcd_window_size: Bounded<1, 32>,
    /// How long the TFTP server waits for an ACK before it sends again, in
    /// seconds.
    pub tftp_retransmit_secs: Bounded<1, 60>,
    /// How many times the TFTP server sends again before it ends the
    /// transfer.
    pub tftp_retries: Bounded<1, 20>,
}

impl Default for PxeSettings {
    fn default() -> Self {
        Self {
            interfaces: BTreeSet::new(),
            skip_port_67: false,
            uefi_boot_manager: UefiBootManager::Signed2023,
            bcd_block_size: Bounded(1456),
            bcd_window_size: Bounded(8),
            tftp_retransmit_secs: Bounded(5),
            tftp_retries: Bounded(5),
        }
    }
}

/// The admin API's answer to a change of the PXE settings.
///
/// - `{"saved": {"interfaces": [...], ...}}`, with every setting as stored
/// - `{"refused": {"path": "bcd_block_size", "message": "..."}}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PxeSettingsAnswer {
    Saved(PxeSettings),
    /// A value does not parse or is out of its range, so the server stored
    /// nothing. `path` names the field, such as `interfaces[1]`.
    Refused {
        path: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_and_the_answer_read_what_they_write() {
        // Reading checks the ranges, so this also shows that each default is
        // in its range.
        let answer = PxeSettingsAnswer::Saved(PxeSettings::default());
        let json = serde_json::to_string(&answer).unwrap();
        assert_eq!(
            serde_json::from_str::<PxeSettingsAnswer>(&json).unwrap(),
            answer
        );
    }

    #[test]
    fn each_boot_manager_reads_the_name_that_it_writes() {
        for manager in [UefiBootManager::Signed2023, UefiBootManager::Signed2011] {
            assert_eq!(UefiBootManager::from_name(manager.as_str()), Some(manager));
            assert_eq!(serde_json::to_value(manager).unwrap(), manager.as_str());
        }
    }

    #[test]
    fn a_number_reads_only_inside_its_range() {
        for (text, reads) in [("0", false), ("1", true), ("32", true), ("33", false)] {
            let read = serde_json::from_str::<Bounded<1, 32>>(text);
            assert_eq!(read.is_ok(), reads, "{text}");
        }
    }
}

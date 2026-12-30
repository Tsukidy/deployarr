//! The facts about a PC that a registration carries, and the variables that
//! the server sets from them.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde::{Deserialize, Serialize};

use crate::mac::MacAddress;
use crate::store::{Sensitivity, SetSource, Value, Vars};
use crate::variable::VarName;

/// What the agent gathered about the machine, besides its identity facts.
///
/// Each fact can be unknown, such as when the agent could not read it. An
/// unknown fact is `None`, written as `null` or left out. It differs from a
/// flag that is `false`, from text that is empty, and from an empty list.
///
/// [`Facts::vars`] gives the variable of each fact that is one value.
///
/// ```json
/// {
///   "make": "Contoso", "model": "Latitude 7440", "sku": "0C0A",
///   "baseboard_manufacturer": "Contoso", "baseboard_product": "0X9XYZ",
///   "chassis_type": {"type": 10},
///   "is_laptop": true, "is_desktop": false, "is_server": false,
///   "is_vm": false, "hypervisor_vendor": "",
///   "firmware_type": "uefi", "secure_boot": true, "tpm_version": "2.0",
///   "memory_mib": 16384, "processor_cores": 10,
///   "adapters": [{"description": "Contoso Gigabit", "mac": "00:15:5D:01:02:03"}],
///   "disks": [{"number": 0, "size_bytes": 512110190592, "bus_type": 17, "removable": false}],
///   "devices": [{"hardware_ids": ["ACPI\\MSFT0101"], "compatible_ids": []}]
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Facts {
    /// The manufacturer of SMBIOS type 1.
    pub make: Option<String>,
    /// The product name of SMBIOS type 1.
    pub model: Option<String>,
    /// The SKU number of SMBIOS type 1.
    pub sku: Option<String>,
    /// The manufacturer of SMBIOS type 2.
    pub baseboard_manufacturer: Option<String>,
    /// The product of SMBIOS type 2.
    pub baseboard_product: Option<String>,
    pub chassis_type: Option<ChassisType>,
    pub is_laptop: Option<bool>,
    pub is_desktop: Option<bool>,
    pub is_server: Option<bool>,
    /// Whether the PC is a virtual machine.
    pub is_vm: Option<bool>,
    /// The hypervisor's CPUID signature, such as `Microsoft Hv`. Empty when
    /// no hypervisor is present.
    pub hypervisor_vendor: Option<String>,
    pub firmware_type: Option<FirmwareType>,
    /// Whether Secure Boot is on.
    pub secure_boot: Option<bool>,
    pub tpm_version: Option<TpmVersion>,
    /// The installed memory in mebibytes, 2^20 bytes.
    pub memory_mib: Option<u32>,
    pub processor_cores: Option<u32>,
    pub adapters: Option<Vec<Adapter>>,
    pub disks: Option<Vec<Disk>>,
    pub devices: Option<Vec<Device>>,
}

/// The chassis type of the PC's SMBIOS type 3 structures. It is written as
/// `"absent"` or `{"type": 10}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChassisType {
    /// The table holds no structure that names the PC's own chassis.
    Absent,
    /// The number that the SMBIOS specification gives the type, without the
    /// lock bit, such as 10 for a notebook.
    Type(u8),
}

/// The firmware that started the PC. It is written as `"bios"` or `"uefi"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareType {
    Bios,
    Uefi,
}

/// The version of the PC's TPM. It is written as `"1.2"` or `"2.0"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TpmVersion {
    #[serde(rename = "1.2")]
    V1_2,
    #[serde(rename = "2.0")]
    V2_0,
}

/// A network adapter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Adapter {
    /// The adapter's name, as Windows describes it.
    pub description: Option<String>,
    pub mac: Option<MacAddress>,
}

/// A disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Disk {
    /// The number that Windows and `diskpart` give the disk. It holds only
    /// until the next restart, because Windows can number the disks
    /// differently each time it starts.
    pub number: Option<u32>,
    pub size_bytes: Option<u64>,
    /// The number of Windows' `STORAGE_BUS_TYPE`, such as 7 for USB.
    pub bus_type: Option<u32>,
    pub removable: Option<bool>,
}

/// A present device, with its IDs in the order that Windows lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub hardware_ids: Vec<String>,
    /// Empty when the device has none.
    pub compatible_ids: Vec<String>,
}

/// The environment that the agent runs in when it registers. It is written
/// as `"win_pe"` or `"full_os"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentEnvironment {
    WinPe,
    /// A running Windows.
    FullOs,
}

impl AgentEnvironment {
    /// The environment as the registration and the database write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WinPe => "win_pe",
            Self::FullOs => "full_os",
        }
    }
}

impl Facts {
    /// The variable of each fact that is one value, with
    /// [`Source::Fact`](crate::store::Source::Fact) as its source.
    ///
    /// An unknown fact sets no variable. A flag sets `true` or `false`, and
    /// an empty text or an absent chassis type sets an empty value. The
    /// adapters, the disks, and the devices set none.
    ///
    /// A name is MDT's where MDT has one for the fact, so a condition from
    /// an MDT task sequence reads it.
    pub fn vars(&self) -> Vars {
        let text = |value: &Option<String>| value.clone();
        let flag = |value: Option<bool>| value.map(|value| value.to_string());
        let number = |value: Option<u32>| value.map(|value| value.to_string());
        let values = [
            ("Make", text(&self.make)),
            ("Model", text(&self.model)),
            ("SKU", text(&self.sku)),
            ("BaseboardManufacturer", text(&self.baseboard_manufacturer)),
            ("Product", text(&self.baseboard_product)),
            (
                "ChassisType",
                self.chassis_type.map(|chassis| match chassis {
                    ChassisType::Absent => String::new(),
                    ChassisType::Type(number) => number.to_string(),
                }),
            ),
            ("IsLaptop", flag(self.is_laptop)),
            ("IsDesktop", flag(self.is_desktop)),
            ("IsServer", flag(self.is_server)),
            ("IsVM", flag(self.is_vm)),
            ("HypervisorVendor", text(&self.hypervisor_vendor)),
            (
                "IsUEFI",
                flag(
                    self.firmware_type
                        .map(|firmware| firmware == FirmwareType::Uefi),
                ),
            ),
            ("SecureBoot", flag(self.secure_boot)),
            (
                "TpmVersion",
                self.tpm_version.map(|version| {
                    String::from(match version {
                        TpmVersion::V1_2 => "1.2",
                        TpmVersion::V2_0 => "2.0",
                    })
                }),
            ),
            ("Memory", number(self.memory_mib)),
            ("ProcessorCores", number(self.processor_cores)),
        ];
        let mut vars = Vars::new();
        for (name, value) in values {
            let Some(value) = value else { continue };
            let name: VarName = name.parse().expect("each name above is a variable name");
            vars.set(
                name,
                Value::Scalar(value),
                Sensitivity::Plain,
                SetSource::Fact,
            )
            .expect("no name above starts with `_`");
        }
        vars
    }
}

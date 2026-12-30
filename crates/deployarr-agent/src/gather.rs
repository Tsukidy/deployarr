//! The facts that the agent gathers about the PC for its registration.
//!
//! [`Readings`] holds what the agent read from the PC, with the error of each
//! read that failed. [`Readings::assemble`] turns it into the identity facts
//! and the [`Facts`]. It calls no Windows function, so its tests run on every
//! platform. `gather`, in the Windows build, makes the reads.
//!
//! `docs/architecture/agent.md#chassis-and-vm-facts` and
//! `docs/architecture/order-lookup.md#identity-facts` hold the rules.

use std::fmt;
use std::io;

use deployarr_core::agent_api::{Adapter, ChassisType, Device, Disk, Facts};
use deployarr_core::lookup::{IdentityFact, IdentityKind};
use deployarr_smbios::Smbios;

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod devices;
mod firmware;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod tbs;
#[cfg(test)]
mod tests;
mod tpm;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod windows;

pub use self::firmware::Firmware;
pub use self::tpm::DeviceStatus;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub use self::windows::gather;

/// What the agent tells the server about the PC when it registers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gathered {
    /// The identity facts, as the firmware holds them. The server drops a
    /// placeholder such as `Default string`.
    pub identity: Vec<IdentityFact>,
    /// The other facts. One that the agent could not read is `None`.
    pub facts: Facts,
}

/// What the agent read from the PC.
#[derive(Debug)]
pub struct Readings<F> {
    /// The bytes that `GetSystemFirmwareTable('RSMB')` returns.
    pub smbios: io::Result<Vec<u8>>,
    /// The hypervisor's CPUID signature, from [`hypervisor`].
    pub hypervisor: Option<String>,
    /// The network adapters, without the loopback adapter.
    pub adapters: io::Result<Vec<NetworkAdapter>>,
    /// The reads behind the firmware type and the Secure Boot state.
    pub firmware: F,
    /// The installed memory in KiB.
    pub memory_kib: io::Result<u64>,
    pub processor_cores: io::Result<u32>,
    pub disks: io::Result<Vec<ReadDisk>>,
    /// The present devices. An error when the scan did not reach its end.
    pub devices: io::Result<Vec<ScannedDevice>>,
    /// The `tpmVersion` of `Tbsi_GetDeviceInfo`, or an error whose text names
    /// the load or the call that failed.
    pub tbs: io::Result<u32>,
}

/// A present device that the scan found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedDevice {
    /// The device instance ID, which names the device in the log.
    pub instance_id: String,
    pub ids: Device,
    /// What `CM_Get_DevNode_Status` says, or the `CR_` code of its failure.
    pub status: Result<DeviceStatus, u32>,
}

/// A network adapter that the agent read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkAdapter {
    pub description: String,
    /// Such as `00:15:5D:01:02:03`. `None` when the physical address is not
    /// six bytes long.
    pub mac: Option<String>,
}

/// A disk that the agent found.
#[derive(Debug)]
pub struct ReadDisk {
    /// The path of the disk's device interface, for the log.
    pub path: String,
    /// The error of opening the disk, or the reads of the open disk.
    pub reads: io::Result<DiskReads>,
}

/// What the agent read from an open disk.
#[derive(Debug)]
pub struct DiskReads {
    /// The disk number, such as 0 for `PhysicalDrive0`.
    pub number: io::Result<u32>,
    pub device: io::Result<StorageDevice>,
    pub size_bytes: io::Result<u64>,
}

/// The parts of Windows' `STORAGE_DEVICE_DESCRIPTOR` that are facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageDevice {
    /// The number of `STORAGE_BUS_TYPE`, such as 7 for USB.
    pub bus_type: u32,
    pub removable: bool,
}

impl<F: Firmware> Readings<F> {
    /// The facts that the readings give. `log` gets a line for each reading
    /// that failed and for each signal that says the PC is a virtual machine.
    pub fn assemble(self, log: &mut dyn FnMut(&str)) -> Gathered {
        let mut gathered = Gathered::default();
        let smbios = match self.smbios {
            Ok(table) => parse_smbios(&table),
            Err(error) => Err(format!("cannot read the SMBIOS table: {error}")),
        };
        let smbios_vm = match smbios {
            Ok(smbios) => {
                let vm = smbios.virtual_machine;
                add_smbios(smbios, &mut gathered);
                vm
            }
            Err(reason) => {
                log(&format!("The SMBIOS facts are unknown: {reason}"));
                false
            }
        };

        let hypervisor_present = self.hypervisor.is_some();
        if hypervisor_present {
            log(
                "The hypervisor present bit of CPUID leaf 1 says that the PC is a virtual machine.",
            );
        }
        if smbios_vm {
            log("The virtual machine bit of SMBIOS type 0 says that the PC is a virtual machine.");
        }
        gathered.facts.is_vm = Some(is_vm(hypervisor_present, smbios_vm));
        gathered.facts.hypervisor_vendor = Some(self.hypervisor.unwrap_or_default());

        if let Some(adapters) = known("network adapters", self.adapters, log) {
            let macs = unique_macs(&adapters);
            gathered
                .identity
                .extend(macs.into_iter().map(|value| IdentityFact {
                    kind: IdentityKind::Mac,
                    value,
                }));
            gathered.facts.adapters = Some(adapters.into_iter().map(adapter_fact).collect());
        }

        let facts = &mut gathered.facts;
        facts.firmware_type = firmware::firmware_type(&self.firmware, log);
        facts.secure_boot = firmware::secure_boot(&self.firmware, log);
        facts.memory_mib = known("installed memory", self.memory_kib, log)
            .map(|kib| u32::try_from(kib / 1024).unwrap_or(u32::MAX));
        facts.processor_cores = known("number of processor cores", self.processor_cores, log);
        facts.disks = known("disks", self.disks, log)
            .map(|disks| disks.into_iter().map(|disk| disk_fact(disk, log)).collect());
        facts.tpm_version = tpm::tpm_version(&self.tbs, &self.devices, log);
        facts.devices = known("devices", self.devices, log)
            .map(|devices| devices.into_iter().map(|device| device.ids).collect());
        gathered
    }
}

/// The value of a read, or `None` and a log line with the error when the read
/// failed. `what` names the fact.
fn known<T>(what: impl fmt::Display, read: io::Result<T>, log: &mut dyn FnMut(&str)) -> Option<T> {
    read.map_err(|error| log(&format!("Unknown fact: cannot read the {what}: {error}")))
        .ok()
}

/// The MAC addresses of `adapters`, in their order, each once.
pub fn unique_macs(adapters: &[NetworkAdapter]) -> Vec<String> {
    let mut macs: Vec<String> = Vec::new();
    for mac in adapters.iter().filter_map(|adapter| adapter.mac.as_ref()) {
        if !macs.contains(mac) {
            macs.push(mac.clone());
        }
    }
    macs
}

/// The fact of one adapter. Its MAC address is unknown when it is a
/// placeholder that two PCs could share.
fn adapter_fact(adapter: NetworkAdapter) -> Adapter {
    Adapter {
        description: Some(adapter.description),
        mac: adapter.mac.and_then(|mac| mac.parse().ok()),
    }
}

/// The fact of one disk. A disk that cannot be read stays in the list with
/// unknown values, so it never looks like a disk that is not there.
fn disk_fact(disk: ReadDisk, log: &mut dyn FnMut(&str)) -> Disk {
    let path = &disk.path;
    let Some(reads) = known(format_args!("disk {path}"), disk.reads, log) else {
        return Disk::default();
    };
    let device = known(
        format_args!("bus type and removable flag of disk {path}"),
        reads.device,
        log,
    );
    Disk {
        number: known(format_args!("number of disk {path}"), reads.number, log),
        size_bytes: known(format_args!("size of disk {path}"), reads.size_bytes, log),
        bus_type: device.map(|device| device.bus_type),
        removable: device.map(|device| device.removable),
    }
}

/// Parses the bytes that `GetSystemFirmwareTable` returned. The error says
/// why they give no fact.
fn parse_smbios(table: &[u8]) -> Result<Smbios, String> {
    let smbios = Smbios::parse(table).map_err(|error| error.to_string())?;
    if smbios == Smbios::default() {
        return Err(format!(
            "the SMBIOS table of {} bytes gives none of them",
            table.len()
        ));
    }
    Ok(smbios)
}

/// Adds the facts that an SMBIOS table gives. A text that the table does not
/// hold stays unknown.
fn add_smbios(smbios: Smbios, gathered: &mut Gathered) {
    let chassis_serial = smbios
        .pc_chassis()
        .next()
        .and_then(|chassis| chassis.serial.clone());
    // `order-lookup.md#identity-facts` sets this form.
    let uuid = smbios
        .system
        .uuid
        .map(|uuid| format!("{:X}", uuid.hyphenated()));
    let form = smbios.form_factor();
    let facts = &mut gathered.facts;
    facts.chassis_type = Some(
        smbios
            .chassis_type()
            .map_or(ChassisType::Absent, ChassisType::Type),
    );
    facts.is_laptop = Some(form.laptop);
    facts.is_desktop = Some(form.desktop);
    facts.is_server = Some(form.server);
    facts.make = smbios.system.manufacturer;
    facts.model = smbios.system.product;
    facts.sku = smbios.system.sku;
    facts.baseboard_manufacturer = smbios.baseboard.manufacturer;
    facts.baseboard_product = smbios.baseboard.product;

    let values = [
        (IdentityKind::SystemSerial, smbios.system.serial),
        (IdentityKind::BaseboardSerial, smbios.baseboard.serial),
        (IdentityKind::ChassisSerial, chassis_serial),
        (IdentityKind::Uuid, uuid),
    ];
    for (kind, value) in values {
        if let Some(value) = value {
            gathered.identity.push(IdentityFact { kind, value });
        }
    }
}

/// Whether the PC is a virtual machine: either signal is enough. A signal
/// that the agent could not read counts as `false`. No text, such as the
/// make or the model, is a signal.
pub fn is_vm(hypervisor_present: bool, smbios_vm_bit: bool) -> bool {
    hypervisor_present || smbios_vm_bit
}

/// The registers that a CPUID leaf returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Leaf {
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

/// The vendor signature of the hypervisor, or `None` when the hypervisor
/// present bit, bit 31 of ECX in leaf 1, is clear. `cpuid` returns a leaf.
///
/// The signature is the 12 bytes of EBX, ECX, and EDX in leaf `0x40000000`,
/// without the NUL bytes at its end.
pub fn hypervisor(cpuid: impl Fn(u32) -> Leaf) -> Option<String> {
    if cpuid(1).ecx & (1 << 31) == 0 {
        return None;
    }
    let leaf = cpuid(0x4000_0000);
    let bytes = [leaf.ebx, leaf.ecx, leaf.edx]
        .map(u32::to_le_bytes)
        .concat();
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_end_matches('\0').to_owned())
}

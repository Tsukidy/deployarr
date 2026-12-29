//! The facts that the agent gathers about the PC for its registration.
//!
//! [`Readings`] holds what the agent read from the PC, with the error of each
//! read that failed. [`Readings::assemble`] turns it into the identity facts
//! and the [`Facts`]. It calls no Windows function, so its tests run on every
//! platform. `gather`, in the Windows build, makes the reads.
//!
//! `docs/architecture/agent.md#chassis-and-vm-facts` and
//! `docs/architecture/order-lookup.md#identity-facts` hold the rules.

use std::io;

use deployarr_core::agent_api::{ChassisType, Facts};
use deployarr_core::lookup::{IdentityFact, IdentityKind};
use deployarr_smbios::Smbios;

#[cfg(test)]
mod tests;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod windows;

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
pub struct Readings {
    /// The bytes that `GetSystemFirmwareTable('RSMB')` returns.
    pub smbios: io::Result<Vec<u8>>,
    /// The hypervisor's CPUID signature, from [`hypervisor`].
    pub hypervisor: Option<String>,
    /// The MAC addresses of the network adapters.
    pub macs: io::Result<Vec<String>>,
}

impl Readings {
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

        match self.macs {
            Ok(macs) => gathered
                .identity
                .extend(macs.into_iter().map(|value| IdentityFact {
                    kind: IdentityKind::Mac,
                    value,
                })),
            Err(error) => log(&format!(
                "The MAC addresses are unknown: cannot read the network adapters: {error}"
            )),
        }
        gathered
    }
}

/// Parses the bytes that `GetSystemFirmwareTable` returned. The error says
/// why they give no fact.
fn parse_smbios(table: &[u8]) -> Result<Smbios, String> {
    let smbios = Smbios::parse(table).map_err(|error| error.to_string())?;
    if smbios == Smbios::default() {
        return Err(format!(
            "the SMBIOS table of {} bytes holds no structure that the agent can read",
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

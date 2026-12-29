//! The reads behind [`Readings`].

use std::arch::x86_64::__cpuid;
use std::io;

use windows::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};

use super::{Gathered, Leaf, Readings, hypervisor};
use crate::mac;

/// Gathers the facts of the PC that the agent runs on. A read that fails
/// leaves its facts unknown, and `log` gets a line with the reason.
pub fn gather(log: &mut dyn FnMut(&str)) -> Gathered {
    read().assemble(log)
}

fn read() -> Readings {
    Readings {
        smbios: smbios_table(),
        hypervisor: hypervisor(cpuid),
        macs: mac::mac_addresses(),
    }
}

fn cpuid(leaf: u32) -> Leaf {
    let registers = __cpuid(leaf);
    Leaf {
        ebx: registers.ebx,
        ecx: registers.ecx,
        edx: registers.edx,
    }
}

/// The raw SMBIOS table, behind the header that Windows puts before it.
fn smbios_table() -> io::Result<Vec<u8>> {
    let mut table = Vec::new();
    loop {
        // SAFETY: the binding passes the buffer with its length.
        let size = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut table)) } as usize;
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        // A size above the buffer's is the size that the table needs, and
        // the buffer is not written.
        if size <= table.len() {
            table.truncate(size);
            return Ok(table);
        }
        table.resize(size, 0);
    }
}

#[cfg(test)]
mod tests {
    use deployarr_core::lookup::IdentityKind;
    use deployarr_smbios::Smbios;

    use super::*;

    /// The Windows that runs the test has an adapter with a MAC address. The
    /// log names each VM signal that reads true, and no other.
    #[test]
    fn the_pc_gives_its_facts() {
        let mut lines = Vec::new();
        let gathered = gather(&mut |line| lines.push(line.to_owned()));

        assert!(
            gathered
                .identity
                .iter()
                .any(|fact| fact.kind == IdentityKind::Mac),
            "{gathered:?}"
        );
        let present = hypervisor(cpuid).is_some();
        let table = smbios_table().expect("GetSystemFirmwareTable");
        let bit = Smbios::parse(&table).expect("parse").virtual_machine;
        assert_eq!(gathered.facts.is_vm, Some(present || bit));
        let names = |signal: &str| lines.iter().any(|line| line.contains(signal));
        assert_eq!(names("CPUID leaf 1"), present, "{lines:?}");
        assert_eq!(names("SMBIOS type 0"), bit, "{lines:?}");
        assert!(gathered.facts.chassis_type.is_some(), "{lines:?}");
        assert!(gathered.facts.hypervisor_vendor.is_some());
    }
}

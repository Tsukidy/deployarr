use std::io;

use super::*;

/// `KVMKVMKVM` and three NUL bytes, as leaf `0x40000000` returns them.
const KVM: Leaf = Leaf {
    ebx: u32::from_le_bytes(*b"KVMK"),
    ecx: u32::from_le_bytes(*b"VMKV"),
    edx: u32::from_le_bytes(*b"M\0\0\0"),
};
const PRESENT: Leaf = Leaf {
    ebx: 0,
    ecx: 1 << 31,
    edx: 0,
};

const UUID_BYTES: [u8; 16] = [
    0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF,
];

/// A structure of type `kind` with `fields` after its 4-byte header.
fn structure(kind: u8, fields: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut bytes = vec![kind, u8::try_from(4 + fields.len()).unwrap(), 0, 0];
    bytes.extend(fields);
    for string in strings {
        bytes.extend(string.as_bytes());
        bytes.push(0);
    }
    if strings.is_empty() {
        bytes.push(0);
    }
    bytes.push(0);
    bytes
}

/// A table with these structures, as `GetSystemFirmwareTable` returns it.
fn table(structures: &[Vec<u8>]) -> Vec<u8> {
    let structures = structures.concat();
    let mut data = vec![0, 3, 7, 0];
    data.extend(u32::try_from(structures.len()).unwrap().to_le_bytes());
    data.extend(structures);
    data
}

/// A type 0 structure whose Extension Byte 2 is `extension`.
fn bios(extension: u8) -> Vec<u8> {
    let mut fields = [0; 0x14 - 4];
    fields[0x13 - 4] = extension;
    structure(0, &fields, &[])
}

fn system(make: &str, model: &str) -> Vec<u8> {
    let mut fields = vec![1, 2, 0, 3];
    fields.extend(UUID_BYTES);
    fields.extend([0, 4]);
    structure(1, &fields, &[make, model, "SYSTEM-1", "SKU-1"])
}

fn baseboard() -> Vec<u8> {
    structure(2, &[1, 2, 0, 3], &["Board Maker", "Board-1", "BOARD-1"])
}

fn chassis(chassis_type: u8, serial: &str) -> Vec<u8> {
    structure(3, &[0, chassis_type, 0, 1], &[serial])
}

/// Readings of a physical PC with the SMBIOS table `smbios`.
fn readings(smbios: Vec<u8>) -> Readings {
    Readings {
        smbios: Ok(smbios),
        hypervisor: None,
        macs: Ok(vec!["00:15:5D:01:02:03".into()]),
    }
}

fn assemble(readings: Readings) -> (Gathered, Vec<String>) {
    let mut lines = Vec::new();
    let gathered = readings.assemble(&mut |line| lines.push(line.to_owned()));
    (gathered, lines)
}

fn fact(kind: IdentityKind, value: &str) -> IdentityFact {
    IdentityFact {
        kind,
        value: value.into(),
    }
}

#[test]
fn a_pc_gives_every_identity_kind_and_its_smbios_facts() {
    let (gathered, lines) = assemble(readings(table(&[
        bios(0),
        system("Contoso", "Latitude 7440"),
        baseboard(),
        chassis(12, "DOCK-1"),
        chassis(0x80 | 10, "CHASSIS-1"),
        chassis(29, "ENCLOSURE-1"),
    ])));
    assert_eq!(
        gathered,
        Gathered {
            identity: vec![
                fact(IdentityKind::SystemSerial, "SYSTEM-1"),
                fact(IdentityKind::BaseboardSerial, "BOARD-1"),
                fact(IdentityKind::ChassisSerial, "CHASSIS-1"),
                fact(IdentityKind::Uuid, "00112233-4455-6677-8899-AABBCCDDEEFF"),
                fact(IdentityKind::Mac, "00:15:5D:01:02:03"),
            ],
            facts: Facts {
                make: Some("Contoso".into()),
                model: Some("Latitude 7440".into()),
                sku: Some("SKU-1".into()),
                baseboard_manufacturer: Some("Board Maker".into()),
                baseboard_product: Some("Board-1".into()),
                chassis_type: Some(ChassisType::Type(10)),
                is_laptop: Some(true),
                is_desktop: Some(false),
                is_server: Some(false),
                is_vm: Some(false),
                hypervisor_vendor: Some(String::new()),
                ..Facts::default()
            },
        }
    );
    assert_eq!(lines, [""; 0]);
}

#[test]
fn a_table_with_only_a_dock_has_no_chassis_type_and_no_chassis_serial() {
    let (gathered, _) = assemble(readings(table(&[
        system("Contoso", "Latitude 7440"),
        chassis(12, "DOCK-1"),
    ])));
    assert_eq!(gathered.facts.chassis_type, Some(ChassisType::Absent));
    assert_eq!(gathered.facts.is_laptop, Some(false));
    assert!(
        gathered
            .identity
            .iter()
            .all(|fact| fact.kind != IdentityKind::ChassisSerial)
    );
}

#[test]
fn either_vm_signal_sets_the_flag() {
    assert!(is_vm(true, false));
    assert!(is_vm(false, true));
    assert!(is_vm(true, true));
    assert!(!is_vm(false, false));
}

#[test]
fn the_log_names_each_vm_signal_that_reads_true() {
    for (present, bit) in [(true, false), (false, true), (true, true), (false, false)] {
        let mut readings = readings(table(&[bios(if bit { 0x10 } else { 0xEF })]));
        readings.hypervisor = present.then(|| "Microsoft Hv".to_owned());
        let (gathered, lines) = assemble(readings);
        assert_eq!(gathered.facts.is_vm, Some(present || bit));
        let names = |signal: &str| lines.iter().any(|line| line.contains(signal));
        assert_eq!(names("CPUID leaf 1"), present, "{lines:?}");
        assert_eq!(names("SMBIOS type 0"), bit, "{lines:?}");
    }
}

#[test]
fn a_make_and_a_model_that_name_a_hypervisor_do_not_set_the_vm_flag() {
    for (make, model) in [
        ("VMware, Inc.", "VMware Virtual Platform"),
        ("Microsoft Corporation", "Virtual Machine"),
        ("innotek GmbH", "VirtualBox"),
        ("Xen", "HVM domU"),
    ] {
        let (gathered, _) = assemble(readings(table(&[bios(0), system(make, model)])));
        assert_eq!(gathered.facts.model.as_deref(), Some(model));
        assert_eq!(gathered.facts.is_vm, Some(false), "{make} {model}");
    }
}

#[test]
fn the_hypervisor_vendor_loses_its_trailing_nul_bytes() {
    let vendor = hypervisor(|leaf| match leaf {
        1 => PRESENT,
        0x4000_0000 => KVM,
        other => panic!("leaf {other:#x} is not read"),
    });
    assert_eq!(vendor.as_deref(), Some("KVMKVMKVM"));
}

#[test]
fn no_hypervisor_gives_an_empty_vendor() {
    let vendor = hypervisor(|leaf| match leaf {
        1 => Leaf {
            ecx: !(1 << 31),
            ..KVM
        },
        other => panic!("leaf {other:#x} is not read"),
    });
    assert_eq!(vendor, None);
    let (gathered, _) = assemble(readings(table(&[bios(0)])));
    assert_eq!(gathered.facts.hypervisor_vendor.as_deref(), Some(""));
}

/// The table cannot be read, does not parse, or holds no structure. Only the
/// SMBIOS facts are unknown.
#[test]
fn a_bad_smbios_table_leaves_the_other_facts() {
    let cases = [
        (
            Err(io::Error::other("no such provider")),
            "no such provider",
        ),
        (Ok(vec![0; 7]), "has 7 bytes, and its header alone needs 8"),
        (Ok(table(&[vec![1, 3, 0, 0]])), "holds no structure"),
    ];
    for (smbios, reason) in cases {
        let (gathered, lines) = assemble(Readings {
            smbios,
            hypervisor: Some("KVMKVMKVM".into()),
            ..readings(Vec::new())
        });
        assert_eq!(
            gathered,
            Gathered {
                identity: vec![fact(IdentityKind::Mac, "00:15:5D:01:02:03")],
                facts: Facts {
                    is_vm: Some(true),
                    hypervisor_vendor: Some("KVMKVMKVM".into()),
                    ..Facts::default()
                },
            }
        );
        assert!(lines[0].contains(reason), "{lines:?}");
    }
}

#[test]
fn unreadable_adapters_leave_the_other_facts() {
    let (gathered, lines) = assemble(Readings {
        macs: Err(io::Error::from_raw_os_error(5)),
        ..readings(table(&[system("Contoso", "Latitude 7440")]))
    });
    assert_eq!(gathered.facts.make.as_deref(), Some("Contoso"));
    assert!(
        gathered
            .identity
            .iter()
            .all(|fact| fact.kind != IdentityKind::Mac)
    );
    assert!(lines[0].contains("os error 5"), "{lines:?}");
}

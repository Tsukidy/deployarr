use std::cell::RefCell;
use std::io;

use deployarr_core::agent_api::{FirmwareType, TpmVersion};

use super::*;
use crate::disk::{Target, target};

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

/// Firmware whose reads give Win32 error codes or values.
#[derive(Debug, Clone)]
struct Fake {
    firmware_type: Result<Option<FirmwareType>, i32>,
    privilege: Result<(), i32>,
    variable: Result<Vec<u8>, i32>,
    secure_boot_value: Result<Option<u32>, i32>,
    /// The calls that need or enable the privilege, in order.
    calls: RefCell<Vec<String>>,
}

impl Firmware for Fake {
    fn firmware_type(&self) -> io::Result<Option<FirmwareType>> {
        self.firmware_type.map_err(io::Error::from_raw_os_error)
    }

    fn enable_privilege(&self) -> io::Result<()> {
        self.calls.borrow_mut().push("privilege".into());
        self.privilege.map_err(io::Error::from_raw_os_error)
    }

    fn variable(&self, name: &str, namespace: &str) -> io::Result<Vec<u8>> {
        self.calls.borrow_mut().push(format!("{name}{namespace}"));
        self.variable.clone().map_err(io::Error::from_raw_os_error)
    }

    fn secure_boot_value(&self) -> io::Result<Option<u32>> {
        self.secure_boot_value.map_err(io::Error::from_raw_os_error)
    }
}

/// UEFI firmware with Secure Boot on, whose facts the first reads give.
fn uefi() -> Fake {
    Fake {
        firmware_type: Ok(Some(FirmwareType::Uefi)),
        privilege: Ok(()),
        variable: Ok(vec![1]),
        secure_boot_value: Ok(Some(1)),
        calls: RefCell::default(),
    }
}

fn adapter(description: &str, mac: Option<&str>) -> NetworkAdapter {
    NetworkAdapter {
        description: description.into(),
        mac: mac.map(str::to_owned),
    }
}

const GIB: u64 = 1024 * 1024 * 1024;

fn tpm_ids() -> Device {
    Device {
        hardware_ids: vec![r"ACPI\MSFT0101".into(), "*MSFT0101".into()],
        compatible_ids: Vec::new(),
    }
}

/// Readings of a physical PC with the SMBIOS table `smbios`.
fn readings(smbios: Vec<u8>) -> Readings<Fake> {
    Readings {
        smbios: Ok(smbios),
        hypervisor: None,
        adapters: Ok(vec![adapter("Contoso Gigabit", Some("00:15:5D:01:02:03"))]),
        firmware: uefi(),
        memory_kib: Ok(16 * 1024 * 1024),
        processor_cores: Ok(10),
        disks: Ok(vec![ReadDisk {
            path: "disk-0".into(),
            reads: Ok(DiskReads {
                number: Ok(0),
                device: Ok(StorageDevice {
                    bus_type: 17,
                    removable: false,
                }),
                size_bytes: Ok(512 * GIB),
            }),
        }]),
        devices: Ok(vec![ScannedDevice {
            instance_id: r"ACPI\MSFT0101\1".into(),
            ids: tpm_ids(),
            // `DN_STARTED`.
            status: Ok(DeviceStatus {
                flags: 0x8,
                problem: 0,
            }),
        }]),
        tbs: Ok(2),
    }
}

/// The facts of [`readings`] that do not come from SMBIOS or `cpuid`.
fn hardware_facts() -> Facts {
    Facts {
        firmware_type: Some(FirmwareType::Uefi),
        secure_boot: Some(true),
        memory_mib: Some(16 * 1024),
        processor_cores: Some(10),
        adapters: Some(vec![Adapter {
            description: Some("Contoso Gigabit".into()),
            mac: Some("00:15:5D:01:02:03".parse().unwrap()),
        }]),
        disks: Some(vec![Disk {
            number: Some(0),
            size_bytes: Some(512 * GIB),
            bus_type: Some(17),
            removable: Some(false),
        }]),
        devices: Some(vec![tpm_ids()]),
        tpm_version: Some(TpmVersion::V2_0),
        ..Facts::default()
    }
}

fn assemble(readings: Readings<Fake>) -> (Gathered, Vec<String>) {
    let mut lines = Vec::new();
    let gathered = readings.assemble(&mut |line| lines.push(line.to_owned()));
    (gathered, lines)
}

/// `error` as a failed read gives it.
fn failed<T>(error: i32) -> io::Result<T> {
    Err(io::Error::from_raw_os_error(error))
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
                ..hardware_facts()
            },
        }
    );
    assert_eq!(lines, ["The TPM version is 2.0, from Tbsi_GetDeviceInfo."]);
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

/// The table cannot be read, does not parse, or gives no fact. Only the
/// SMBIOS facts are unknown.
#[test]
fn a_bad_smbios_table_leaves_the_other_facts() {
    let cases = [
        (
            Err(io::Error::other("no such provider")),
            "no such provider",
        ),
        (Ok(vec![0; 7]), "has 7 bytes, and its header alone needs 8"),
        (Ok(table(&[vec![1, 3, 0, 0]])), "gives none of them"),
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
                    ..hardware_facts()
                },
            }
        );
        assert!(lines[0].contains(reason), "{lines:?}");
    }
}

#[test]
fn unreadable_adapters_leave_the_other_facts() {
    let (gathered, lines) = assemble(Readings {
        adapters: failed(5),
        ..readings(table(&[system("Contoso", "Latitude 7440")]))
    });
    assert_eq!(gathered.facts.make.as_deref(), Some("Contoso"));
    assert!(
        gathered
            .identity
            .iter()
            .all(|fact| fact.kind != IdentityKind::Mac)
    );
    assert_eq!(gathered.facts.adapters, None);
    assert!(lines[0].contains("network adapters"), "{lines:?}");
    assert!(lines[0].contains("os error 5"), "{lines:?}");
}

#[test]
fn an_adapter_with_no_usable_mac_is_a_fact_and_each_mac_is_sent_once() {
    let (gathered, _) = assemble(Readings {
        adapters: Ok(vec![
            adapter("Team", Some("00:15:5D:01:02:03")),
            adapter("Member", Some("00:15:5D:01:02:03")),
            adapter("Tunnel", None),
            adapter("Broken", Some("00:00:00:00:00:00")),
        ]),
        ..readings(table(&[bios(0)]))
    });
    let mac = "00:15:5D:01:02:03".parse().ok();
    let facts: Vec<_> = gathered
        .facts
        .adapters
        .unwrap()
        .into_iter()
        .map(|adapter| (adapter.description.unwrap(), adapter.mac))
        .collect();
    assert_eq!(
        facts,
        [
            ("Team".into(), mac),
            ("Member".into(), mac),
            ("Tunnel".into(), None),
            ("Broken".into(), None),
        ]
    );
    assert_eq!(
        gathered.identity,
        [
            fact(IdentityKind::Mac, "00:15:5D:01:02:03"),
            fact(IdentityKind::Mac, "00:00:00:00:00:00"),
        ]
    );
}

/// Every hardware read fails, each with its own error. The SMBIOS facts still
/// go, and the log names each fact with its error.
#[test]
fn a_failed_read_leaves_its_fact_unknown_with_the_windows_error() {
    let (gathered, lines) = assemble(Readings {
        memory_kib: failed(13),
        processor_cores: failed(87),
        disks: failed(1117),
        devices: failed(1722),
        tbs: Err(io::Error::other("tbs.dll does not load")),
        firmware: Fake {
            firmware_type: Err(120),
            privilege: Err(1300),
            secure_boot_value: Err(5),
            ..uefi()
        },
        ..readings(table(&[bios(0), system("Contoso", "Latitude 7440")]))
    });
    assert_eq!(gathered.facts.make.as_deref(), Some("Contoso"));
    assert_eq!(
        Facts {
            make: None,
            model: None,
            sku: None,
            chassis_type: None,
            is_laptop: None,
            is_desktop: None,
            is_server: None,
            is_vm: None,
            hypervisor_vendor: None,
            ..gathered.facts
        },
        Facts {
            adapters: hardware_facts().adapters,
            ..Facts::default()
        }
    );
    for (what, code) in [
        ("installed memory", 13),
        ("processor cores", 87),
        ("disks", 1117),
        ("read the devices", 1722),
        ("TPM version is unknown", 1722),
        ("GetFirmwareType", 120),
        ("firmware type", 1300),
        ("UEFISecureBootEnabled", 5),
        ("Secure Boot state", 1300),
    ] {
        assert!(
            lines
                .iter()
                .any(|line| line.contains(what) && line.contains(&format!("os error {code})"))),
            "{what}: {lines:?}"
        );
    }
}

/// A disk that does not open and one with no size stay in the list.
#[test]
fn a_disk_that_cannot_be_read_stays_in_the_list() {
    let (gathered, lines) = assemble(Readings {
        disks: Ok(vec![
            ReadDisk {
                path: "disk-0".into(),
                reads: failed(5),
            },
            ReadDisk {
                path: "disk-1".into(),
                reads: Ok(DiskReads {
                    number: Ok(1),
                    device: Ok(StorageDevice {
                        bus_type: 7,
                        removable: true,
                    }),
                    size_bytes: failed(21),
                }),
            },
            ReadDisk {
                path: "disk-2".into(),
                reads: Ok(DiskReads {
                    number: Ok(2),
                    device: failed(1),
                    size_bytes: Ok(GIB),
                }),
            },
        ]),
        ..readings(table(&[system("Contoso", "Latitude 7440")]))
    });
    assert_eq!(
        gathered.facts.disks.unwrap(),
        [
            Disk::default(),
            Disk {
                number: Some(1),
                size_bytes: None,
                bus_type: Some(7),
                removable: Some(true),
            },
            Disk {
                number: Some(2),
                size_bytes: Some(GIB),
                bus_type: None,
                removable: None,
            },
        ]
    );
    // The last line names the source of the TPM version.
    assert_eq!(lines.len(), 4, "{lines:?}");
    for (line, disk, code) in [(0, "disk-0", 5), (1, "disk-1", 21), (2, "disk-2", 1)] {
        assert!(lines[line].contains(disk), "{lines:?}");
        assert!(
            lines[line].contains(&format!("os error {code})")),
            "{lines:?}"
        );
    }
}

/// A failed read of the disk number leaves only the number unknown, and the
/// disk is still the target.
#[test]
fn an_unknown_disk_number_is_logged_and_does_not_change_the_target() {
    let mut read = readings(table(&[system("Contoso", "Latitude 7440")]));
    let disk = &mut read.disks.as_mut().unwrap()[0];
    disk.reads.as_mut().unwrap().number = failed(1);
    let (gathered, lines) = assemble(read);
    let disks = gathered.facts.disks.unwrap();
    let expected = Disk {
        number: None,
        size_bytes: Some(512 * GIB),
        bus_type: Some(17),
        removable: Some(false),
    };
    assert_eq!(target(Some(&disks)), Target::One(&expected));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("number of disk disk-0") && line.contains("os error 1)")),
        "{lines:?}"
    );
}

/// Runs one of the two firmware functions on `fake`.
fn read<T>(
    fake: &Fake,
    function: impl Fn(&Fake, &mut dyn FnMut(&str)) -> T,
) -> (T, Vec<String>, Vec<String>) {
    let mut lines = Vec::new();
    let value = function(fake, &mut |line| lines.push(line.to_owned()));
    (value, fake.calls.borrow().clone(), lines)
}

#[test]
fn get_firmware_type_alone_gives_the_firmware_type() {
    for firmware_type in [FirmwareType::Bios, FirmwareType::Uefi] {
        let fake = Fake {
            firmware_type: Ok(Some(firmware_type)),
            ..uefi()
        };
        let (value, calls, lines) = read(&fake, firmware::firmware_type);
        assert_eq!(value, Some(firmware_type));
        assert_eq!((calls.len(), lines.len()), (0, 0));
    }
}

#[test]
fn the_firmware_type_fallback_enables_the_privilege_first() {
    for (variable, expected) in [
        (Ok(vec![0]), Some(FirmwareType::Uefi)),
        // `ERROR_INVALID_FUNCTION`: a BIOS PC.
        (Err(1), Some(FirmwareType::Bios)),
        // `ERROR_NOACCESS` and `ERROR_ENVVAR_NOT_FOUND`: UEFI firmware that
        // has no variable with an empty name.
        (Err(998), Some(FirmwareType::Uefi)),
        (Err(203), Some(FirmwareType::Uefi)),
        // `ERROR_PRIVILEGE_NOT_HELD` says nothing about the firmware.
        (Err(1314), None),
    ] {
        for firmware_type in [Ok(None), Err(120)] {
            let fake = Fake {
                firmware_type,
                variable: variable.clone(),
                ..uefi()
            };
            let (value, calls, _) = read(&fake, firmware::firmware_type);
            assert_eq!(value, expected, "{variable:?}");
            assert_eq!(
                calls,
                ["privilege", "{00000000-0000-0000-0000-000000000000}"]
            );
        }
    }
}

#[test]
fn without_the_privilege_the_firmware_type_is_unknown_and_not_uefi() {
    let fake = Fake {
        firmware_type: Ok(None),
        privilege: Err(1300),
        ..uefi()
    };
    let (value, calls, lines) = read(&fake, firmware::firmware_type);
    assert_eq!(value, None);
    assert_eq!(calls, ["privilege"]);
    assert!(lines[1].contains("os error 1300"), "{lines:?}");
}

#[test]
fn the_registry_value_alone_gives_the_secure_boot_state() {
    for (value, expected) in [(0, false), (1, true)] {
        let fake = Fake {
            secure_boot_value: Ok(Some(value)),
            variable: Err(1),
            ..uefi()
        };
        let (state, calls, lines) = read(&fake, firmware::secure_boot);
        assert_eq!(state, Some(expected));
        assert_eq!((calls.len(), lines.len()), (0, 0));
    }
}

#[test]
fn a_missing_registry_value_reads_the_secure_boot_variable() {
    for (value, expected) in [(0, false), (1, true)] {
        let fake = Fake {
            secure_boot_value: Ok(None),
            variable: Ok(vec![value]),
            ..uefi()
        };
        let (state, calls, _) = read(&fake, firmware::secure_boot);
        assert_eq!(state, Some(expected));
        assert_eq!(
            calls,
            [
                "privilege",
                "SecureBoot{8be4df61-93ca-11d2-aa0d-00e098032b8c}"
            ]
        );
    }
}

#[test]
fn two_failed_secure_boot_reads_are_unknown_and_not_off() {
    for (value, privilege, variable, reason) in [
        (Ok(None), Ok(()), Err(203), "os error 203"),
        (Err(5), Ok(()), Err(1), "os error 1)"),
        (Ok(None), Err(1300), Ok(vec![0]), "os error 1300"),
        (Ok(Some(7)), Ok(()), Ok(vec![]), "it holds []"),
    ] {
        let fake = Fake {
            secure_boot_value: value,
            privilege,
            variable,
            ..uefi()
        };
        let (state, _, lines) = read(&fake, firmware::secure_boot);
        assert_eq!(state, None);
        let last = lines.last().unwrap();
        assert!(last.contains("Unknown fact"), "{lines:?}");
        assert!(last.contains(reason), "{lines:?}");
    }
}

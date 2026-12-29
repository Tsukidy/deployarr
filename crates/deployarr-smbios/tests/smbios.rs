//! Parses two tables that QEMU made and tables built by hand.
//! `data/make_qemu_tables.py` says how to make the QEMU tables again.

use deployarr_smbios::{Baseboard, Chassis, FormFactor, MissingHeader, Smbios, System};
use uuid::uuid;

const QEMU_OVMF: &[u8] = include_bytes!("data/qemu-ovmf.bin");
const QEMU_SEABIOS: &[u8] = include_bytes!("data/qemu-seabios.bin");

/// `table` behind the header that `GetSystemFirmwareTable('RSMB')` adds.
fn rsmb(table: &[u8]) -> Vec<u8> {
    let mut data = vec![0, 2, 8, 0];
    data.extend(u32::try_from(table.len()).unwrap().to_le_bytes());
    data.extend(table);
    data
}

fn parse(table: &[u8]) -> Smbios {
    Smbios::parse(&rsmb(table)).unwrap()
}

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

fn end_marker() -> Vec<u8> {
    structure(127, &[], &[])
}

/// A type 1 structure whose manufacturer, product, and serial have the string
/// indexes `indexes`.
fn system(indexes: [u8; 3], strings: &[&str]) -> Vec<u8> {
    let [manufacturer, product, serial] = indexes;
    structure(1, &[manufacturer, product, 0, serial], strings)
}

/// A type 3 structure with the Type byte `chassis_type`.
fn chassis(chassis_type: u8, serial: &str) -> Vec<u8> {
    structure(3, &[0, chassis_type, 0, 1], &[serial])
}

/// A type 0 structure of `length` bytes whose bytes past the header are all
/// `0xFF`.
fn bios(length: usize) -> Vec<u8> {
    structure(0, &vec![0xFF; length - 4], &[])
}

/// The table that every QEMU VM of `make_qemu_tables.py` has, apart from the
/// machine's name and the VM bit.
fn qemu(product: &str, virtual_machine: bool) -> Smbios {
    Smbios {
        system: System {
            serial: Some("SYSTEM-1".into()),
            uuid: Some(uuid!("00112233-4455-6677-8899-aabbccddeeff")),
            manufacturer: Some("QEMU".into()),
            product: Some(product.into()),
            sku: Some("SKU-1".into()),
        },
        baseboard: Baseboard {
            serial: Some("BOARD-1".into()),
            manufacturer: Some("Board Maker".into()),
            product: Some("Board-1".into()),
        },
        chassis: vec![Chassis {
            serial: Some("CHASSIS-1".into()),
            chassis_type: 1,
        }],
        virtual_machine,
    }
}

#[test]
fn reads_the_table_of_qemu_with_ovmf() {
    let smbios = parse(QEMU_OVMF);
    assert_eq!(smbios, qemu("Standard PC (Q35 + ICH9, 2009)", true));
    assert_eq!(smbios.chassis_type(), Some(1));
    assert_eq!(smbios.form_factor(), FormFactor::default());
}

#[test]
fn reads_the_table_of_qemu_with_seabios() {
    let smbios = parse(QEMU_SEABIOS);
    assert_eq!(smbios, qemu("Standard PC (i440FX + PIIX, 1996)", false));
}

#[test]
fn two_chassis_keep_their_serials_and_can_set_two_flags() {
    let smbios = parse(&[chassis(10, "LAPTOP"), chassis(3, "DESKTOP"), end_marker()].concat());
    assert_eq!(
        smbios.chassis,
        [
            Chassis {
                serial: Some("LAPTOP".into()),
                chassis_type: 10
            },
            Chassis {
                serial: Some("DESKTOP".into()),
                chassis_type: 3
            },
        ]
    );
    assert_eq!(smbios.chassis_type(), Some(10));
    assert_eq!(
        smbios.form_factor(),
        FormFactor {
            laptop: true,
            desktop: true,
            server: false
        }
    );
}

#[test]
fn the_chassis_type_skips_docks_and_peripherals_and_drops_the_lock_bit() {
    let table = [
        chassis(12, "DOCK"),
        chassis(0x80 | 21, "PERIPHERAL"),
        chassis(0x80 | 9, "PC"),
        chassis(3, "SECOND"),
    ]
    .concat();
    assert_eq!(parse(&table).chassis_type(), Some(9));

    let only_skipped = parse(&[chassis(0x80 | 12, "DOCK"), chassis(21, "PERIPHERAL")].concat());
    assert_eq!(only_skipped.chassis_type(), None);
    assert_eq!(only_skipped.form_factor(), FormFactor::default());

    assert_eq!(parse(&end_marker()).chassis_type(), None);
}

/// Checks all 128 types against the table in `docs/architecture/agent.md`,
/// each with the lock bit clear and set.
#[test]
fn each_chassis_type_sets_the_flag_whose_list_names_it() {
    const LAPTOP: &[u8] = &[8, 9, 10, 11, 14, 18, 30, 31, 32];
    const DESKTOP: &[u8] = &[3, 4, 5, 6, 7, 13, 15, 16, 35, 36];
    const SERVER: &[u8] = &[23, 28];
    for chassis_type in 0..=0x7F {
        let expected = FormFactor {
            laptop: LAPTOP.contains(&chassis_type),
            desktop: DESKTOP.contains(&chassis_type),
            server: SERVER.contains(&chassis_type),
        };
        for byte in [chassis_type, 0x80 | chassis_type] {
            assert_eq!(
                parse(&chassis(byte, "PC")).form_factor(),
                expected,
                "Type byte {byte}"
            );
        }
    }
}

#[test]
fn a_type_0_structure_too_short_for_the_vm_bit_reads_as_clear() {
    assert!(parse(&bios(0x14)).virtual_machine);
    assert!(!parse(&bios(0x13)).virtual_machine);
    assert!(!parse(&end_marker()).virtual_machine);
}

#[test]
fn a_string_index_of_0_or_past_the_set_gives_no_value() {
    let smbios = parse(&system([0, 3, 2], &["Maker", "SERIAL"]));
    assert_eq!(smbios.system.manufacturer, None);
    assert_eq!(smbios.system.product, None);
    assert_eq!(smbios.system.serial.as_deref(), Some("SERIAL"));

    // The structure has no string at all.
    assert_eq!(parse(&system([1, 2, 255], &[])).system, System::default());
}

#[test]
fn a_string_that_is_not_utf_8_gives_no_value() {
    let mut table = system([1, 2, 0], &["Maker", "Product"]);
    table[8] = 0xFF;
    let system = parse(&table).system;
    assert_eq!(system.manufacturer, None);
    assert_eq!(system.product.as_deref(), Some("Product"));
}

#[test]
fn a_structure_that_runs_past_the_table_ends_it() {
    let whole = system([0, 0, 1], &["SERIAL"]);
    let mut too_long = structure(2, &[0, 0, 0, 1], &["BOARD"]);
    too_long[1] = 0xFF;
    let mut no_string_end = structure(2, &[0, 0, 0, 1], &["BOARD"]);
    no_string_end.pop();
    // A Length below 4 does not even hold the structure's own header.
    let mut too_short = structure(2, &[0, 0, 0, 1], &["BOARD"]);
    too_short[1] = 3;
    for broken in [too_long, no_string_end, too_short] {
        let smbios = parse(&[whole.clone(), broken].concat());
        assert_eq!(smbios.system.serial.as_deref(), Some("SERIAL"));
        assert_eq!(smbios.baseboard, Baseboard::default());
    }
}

#[test]
fn a_table_with_no_end_marker_ends_at_its_last_byte() {
    let end = end_marker().len();
    let without_marker = &QEMU_SEABIOS[..QEMU_SEABIOS.len() - end];
    assert_eq!(parse(without_marker), parse(QEMU_SEABIOS));
}

#[test]
fn nothing_after_the_end_marker_or_the_headers_length_is_read() {
    let serial = system([0, 0, 1], &["SERIAL"]);
    assert_eq!(
        parse(&[end_marker(), serial.clone()].concat()),
        Smbios::default()
    );

    let mut data = rsmb(&[]);
    data.extend(serial);
    assert_eq!(Smbios::parse(&data), Ok(Smbios::default()));
}

#[test]
fn data_shorter_than_the_header_is_an_error() {
    assert_eq!(Smbios::parse(&[]), Err(MissingHeader { len: 0 }));
    let error = Smbios::parse(&[0; 7]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the SMBIOS data has 7 bytes, and its header alone needs 8"
    );
    assert_eq!(Smbios::parse(&[0; 8]), Ok(Smbios::default()));
}

/// Cuts each real table at every byte, once with a header that tells the
/// whole length and once with one that tells the cut length.
#[test]
fn no_prefix_of_a_real_table_panics() {
    for table in [QEMU_OVMF, QEMU_SEABIOS] {
        let whole = rsmb(table);
        for cut in 0..=whole.len() {
            let result = Smbios::parse(&whole[..cut]);
            assert_eq!(result.is_err(), cut < 8, "{cut} bytes");
            if let Some(cut_table) = cut.checked_sub(8) {
                assert_eq!(result, Ok(parse(&table[..cut_table])), "{cut} bytes");
            }
        }
    }
}

/// Sets each byte of each real table to values that break its lengths,
/// indexes, and string ends.
#[test]
fn no_changed_byte_of_a_real_table_panics() {
    for table in [QEMU_OVMF, QEMU_SEABIOS] {
        let whole = rsmb(table);
        for at in 0..whole.len() {
            for value in [0, 1, 3, 4, 0x7F, 0xFF] {
                let mut changed = whole.clone();
                changed[at] = value;
                assert!(Smbios::parse(&changed).is_ok());
            }
        }
    }
}

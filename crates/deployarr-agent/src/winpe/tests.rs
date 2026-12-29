//! Tests of the report on a driver that did not load. They run on every
//! platform.

use super::{device_problems, inf_text, lines_that_name};

/// Three devices as `pnputil` lists them in WinPE 10.0.26100, from
/// `docs/research/virtio-win-0.1.302/pe-records/03-devices-before.txt`, with
/// the matching drivers left out.
const DEVICES: &str = r"Microsoft PnP Utility

Instance ID:                PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00\3&11583659&0&10
Device Description:         SCSI Controller
Class Name:                 Unknown
Class GUID:                 Unknown
Manufacturer Name:          Unknown
Status:                     Problem
Problem Code:               28 (0x1C) [CM_PROB_FAILED_INSTALL]
Problem Status:             0xC0000490
Hardware IDs:               PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00
                            PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4
Compatible IDs:             PCI\VEN_1AF4&DEV_1001&REV_00
                            PCI\VEN_1AF4&DEV_1001

Instance ID:                PCI\VEN_8086&DEV_2922&SUBSYS_11001AF4&REV_02\3&11583659&0&FA
Device Description:         Standard SATA AHCI Controller
Class Name:                 HDC
Class GUID:                 {4d36e96a-e325-11ce-bfc1-08002be10318}
Manufacturer Name:          Standard SATA AHCI Controller
Status:                     Started
Driver Name:                mshdc.inf
Hardware IDs:               PCI\VEN_8086&DEV_2922&SUBSYS_11001AF4&REV_02
                            PCI\VEN_8086&DEV_2922&CC_0106
Compatible IDs:             PCI\VEN_8086
                            PCI\CC_0106

Instance ID:                PCI\VEN_1234&DEV_1111&SUBSYS_11001AF4&REV_02\3&11583659&0&08
Device Description:         Video Controller (VGA Compatible)
Class Name:                 Unknown
Status:                     Problem
Problem Code:               28 (0x1C) [CM_PROB_FAILED_INSTALL]
Hardware IDs:               PCI\VEN_1234&DEV_1111&SUBSYS_11001AF4&REV_02
";

const SCSI: &str = r"PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00\3&11583659&0&10: problem code 28 (0x1C) [CM_PROB_FAILED_INSTALL]";

#[test]
fn a_device_that_the_inf_names_gives_its_problem_code() {
    let inf = "[Version]\r\nClass = SCSIAdapter\r\n[Red.NTamd64]\r\n\
        %d% = scsi_inst, PCI\\ven_1af4&dev_1001 ; the PCI\\VEN_1234&DEV_1111 is not ours\r\n";
    assert_eq!(device_problems(DEVICES, inf), [SCSI]);
}

#[test]
fn a_device_that_works_has_no_problem_code() {
    let inf = "%d% = ahci, \"PCI\\CC_0106\"\n";
    assert_eq!(
        device_problems(DEVICES, inf),
        [r"PCI\VEN_8086&DEV_2922&SUBSYS_11001AF4&REV_02\3&11583659&0&FA: no problem code"]
    );
}

/// `HDC` and `Unknown` are values in the list, and no device IDs.
#[test]
fn an_inf_for_an_absent_device_names_none() {
    let inf = "Class = HDC\n%d% = x, PCI\\VEN_9999, Unknown\n";
    assert!(device_problems(DEVICES, inf).is_empty());
    assert!(device_problems("", inf).is_empty());
}

#[test]
fn the_labels_can_be_in_another_language() {
    let devices = "Instanz-ID:   ACPI\\PNP0A08\\0\nProblemcode:  10 (0x0A) [CM_PROB_FAILED_START]\n\
        Hardware-IDs: ACPI\\VEN_PNP&DEV_0A08\n              *PNP0A08\n";
    assert_eq!(
        device_problems(devices, "%d% = x, *PNP0A08"),
        [r"ACPI\PNP0A08\0: problem code 10 (0x0A) [CM_PROB_FAILED_START]"]
    );
}

#[test]
fn an_inf_is_read_in_utf_16_and_in_ascii() {
    let text = "%d% = x, PCI\\VEN_1AF4";
    let little: Vec<u8> = [0xFEFF_u16]
        .into_iter()
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let big: Vec<u8> = [0xFEFF_u16]
        .into_iter()
        .chain(text.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(inf_text(&little), text);
    assert_eq!(inf_text(&big), text);
    assert_eq!(inf_text(text.as_bytes()), text);
    assert_eq!(inf_text(&[0xFF, 0xFE]), "");
    assert_eq!(inf_text(b""), "");
}

#[test]
fn only_the_lines_that_name_the_inf_are_kept() {
    let log = "     cmd: drvload X:\\d\\NetKVM.inf\r\n     sig: valid\r\n!!!  sto: failed 'netkvm.INF'\r\n     inf: viostor.inf\r\n";
    assert_eq!(
        lines_that_name(log, "netkvm.inf"),
        [
            r"cmd: drvload X:\d\NetKVM.inf",
            "!!!  sto: failed 'netkvm.INF'"
        ]
    );
}

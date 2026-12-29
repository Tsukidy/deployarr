//! Reads the class of INF files. The files in `data/` were written for these
//! tests, and none comes from a vendor.

use deployarr_inf::{ClassError, class};

/// Each class that the boot image's driver set needs, with its GUID.
const CLASSES: [(&str, &str); 4] = [
    ("Net", "{4D36E972-E325-11CE-BFC1-08002BE10318}"),
    ("SCSIAdapter", "{4d36e97b-e325-11ce-bfc1-08002be10318}"),
    ("HDC", "{4d36e96a-e325-11ce-bfc1-08002be10318}"),
    ("System", "{4d36e97d-e325-11ce-bfc1-08002be10318}"),
];

fn ok(inf: &str) -> String {
    class(inf.as_bytes()).unwrap()
}

/// `text` in each encoding that an INF file can have, with the encoding's
/// name.
fn encodings(text: &str) -> [(&'static str, Vec<u8>); 4] {
    let utf_16 = |unit: fn(u16) -> [u8; 2]| {
        let units = std::iter::once(0xFEFF).chain(text.encode_utf16());
        units.flat_map(unit).collect()
    };
    [
        ("UTF-16 little-endian", utf_16(u16::to_le_bytes)),
        ("UTF-16 big-endian", utf_16(u16::to_be_bytes)),
        ("UTF-8", text.as_bytes().to_vec()),
        ("UTF-8 with a mark", format!("\u{FEFF}{text}").into_bytes()),
    ]
}

#[test]
fn reads_the_class_of_each_file() {
    let files: [(&[u8], &str); 4] = [
        (include_bytes!("data/net-utf-16.inf"), "Net"),
        (include_bytes!("data/scsiadapter-utf-8.inf"), "SCSIAdapter"),
        (include_bytes!("data/hdc-ascii.inf"), "hdc"),
        (include_bytes!("data/system-ascii.inf"), "System"),
    ];
    for (inf, expected) in files {
        assert_eq!(class(inf).as_deref(), Ok(expected));
    }
}

#[test]
fn reads_each_class_in_each_encoding() {
    for (name, guid) in CLASSES {
        for provider in ["Test", "Prüfgerät"] {
            let head = format!("[Version]\r\nProvider=\"{provider}\"\r\n");
            for entry in [format!("Class={name}"), format!("ClassGUID={guid}")] {
                for (encoding, inf) in encodings(&format!("{head}{entry}\r\n")) {
                    assert_eq!(class(&inf).as_deref(), Ok(name), "{entry} in {encoding}");
                }
            }
        }
    }
}

#[test]
fn class_wins_over_class_guid() {
    let guid = CLASSES[0].1;
    assert_eq!(
        ok(&format!("[Version]\nClassGUID={guid}\nClass=Custom")),
        "Custom"
    );
    // A `Class` with no value is no class.
    assert_eq!(ok(&format!("[Version]\nClass=\nClassGUID={guid}")), "Net");
}

#[test]
fn a_comment_is_not_read() {
    assert_eq!(
        ok("; [Version]\n[Version] ; one\n;Class=HDC\nClass=Net;two"),
        "Net"
    );
    // Only the text of a comment names a class here.
    assert_eq!(
        class(b"[Version]\nSignature=x ; Class=Net\n; Class=Net\nClass= ; Net"),
        Err(ClassError::NoClass)
    );
}

#[test]
fn a_quoted_value_loses_its_quotes_and_keeps_what_they_protect() {
    assert_eq!(ok("[Version]\nClass=\"Net\" ; Class"), "Net");
    assert_eq!(ok("[Version]\nClass=\"A;B,\"\"C\"\"\",D"), "A;B,\"C\"");
    let guid = CLASSES[1].1;
    assert_eq!(
        ok(&format!("[Version]\nClassGUID=\"{guid}\"")),
        "SCSIAdapter"
    );
}

#[test]
fn section_names_and_keys_have_no_case() {
    assert_eq!(ok("[version]\nCLASS=Net"), "Net");
    assert_eq!(ok("[VERSION]\nclass=Net"), "Net");
    assert_eq!(
        ok(&format!("[vErSiOn]\nclassguid={}", CLASSES[3].1)),
        "System"
    );
}

#[test]
fn only_the_version_section_counts_and_a_second_one_is_part_of_it() {
    assert_eq!(
        ok(
            "Class=A\n[Other]\nClass=B\n[Version]\nSignature=x\n[Other]\nClass=C\n[Version]\nClass=Net"
        ),
        "Net"
    );
}

#[test]
fn a_byte_that_is_not_utf_8_does_not_hide_the_class() {
    assert_eq!(
        class(b"[Version]\nProvider=\"Ger\xE4t\"\nClass=Net").as_deref(),
        Ok("Net")
    );
}

#[test]
fn a_file_with_no_version_section_is_an_error() {
    for inf in [
        "",
        "Class=Net",
        "[Versions]\nClass=Net",
        "; [Version]\nClass=Net",
    ] {
        assert_eq!(
            class(inf.as_bytes()),
            Err(ClassError::NoVersionSection),
            "{inf:?}"
        );
    }
    assert_eq!(
        ClassError::NoVersionSection.to_string(),
        "the INF file has no [Version] section"
    );
}

#[test]
fn a_file_with_neither_key_is_an_error() {
    let error = class(b"[Version]\nSignature=\"$Windows NT$\"\n[Other]\nClass=Net").unwrap_err();
    assert_eq!(error, ClassError::NoClass);
    assert_eq!(
        error.to_string(),
        "the INF file's [Version] section has neither Class nor ClassGUID"
    );
}

#[test]
fn a_class_guid_that_is_not_a_standard_one_is_an_error() {
    for guid in ["{00000000-0000-0000-0000-000000000000}", "Net"] {
        let error = class(format!("[Version]\nClassGUID={guid}").as_bytes()).unwrap_err();
        assert_eq!(error, ClassError::UnknownClassGuid(guid.into()));
        assert!(error.to_string().contains(guid), "{error}");
    }
}

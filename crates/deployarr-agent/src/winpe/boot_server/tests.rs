//! The packets come from the captures of the PXE lab, in
//! `docs/research/pxe-lab/captures`.

use super::*;

/// Options 53 and 54 of each ACK.
const TYPE_AND_SERVER: &str = "35010536040a290001";
/// Option 97 of the lab's `bios` VM.
const BIOS_UUID: &str = "6111000042414c000000408000000000000021";
/// Option 60, `PXEClient`.
const CLASS: &str = "3c09505845436c69656e74";
/// Option 252, `boot\bios.bcd`.
const BIOS_BCD: &str = "fc0d626f6f745c62696f732e626364";

fn hex(text: &str) -> Vec<u8> {
    let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
        panic!("an odd number of digits");
    };
    pairs
        .iter()
        .map(|pair| {
            let pair = str::from_utf8(pair).expect("ASCII");
            u8::from_str_radix(pair, 16).expect("hex")
        })
        .collect()
}

/// A message with `start`, the bytes up to the hardware address, and
/// `options`, the bytes behind the magic cookie. The rest is zero.
fn message(start: &str, boot_file: &str, options: &[&str]) -> Vec<u8> {
    let mut message = hex(start);
    message.resize(108, 0);
    message.extend(boot_file.as_bytes());
    message.resize(236, 0);
    message.extend(MAGIC_COOKIE);
    message.extend(hex(&options.concat()));
    message
}

/// Frame 7 of `single-stage-chain-uefi.pcapng`, which that VM's value holds
/// byte for byte.
fn uefi_ack() -> Vec<u8> {
    let ack = message(
        "020106003ea517b6000000000a2900b0000000000a29000100000000525400410011",
        r"boot\x64\bootmgfw.efi",
        &[
            TYPE_AND_SERVER,
            "6111000042414c000000408000000000000011",
            CLASS,
            "fc0d626f6f745c756566692e626364",
            "ff0000000000",
        ],
    );
    assert_eq!(ack.len(), 300);
    ack
}

/// The value of the single-stage run on the `bios` VM: options in ascending
/// order, no end option, and zeros behind the last one.
fn bios_value_with_no_end_option() -> Vec<u8> {
    let mut value = message(
        "02010600dcb2760b000080000a2900c0000000000a29000100000000525400410021",
        r"boot\x64\pxeboot.n12",
        &[TYPE_AND_SERVER, CLASS, BIOS_UUID, BIOS_BCD],
    );
    value.extend([0; 64]);
    value
}

/// The value of the two-stage run on the `bios` VM: frame 13 of
/// `two-stage-chain-bios.pcapng`, 50 bytes that an older packet left, and
/// zeros.
fn bios_value_with_old_bytes() -> Vec<u8> {
    let option_250 = "fa1e02010105040000000003020014040200ba06085343434d205058450b0101";
    let mut value = message(
        "02010600b00e0532000000000a2900c0000000000a29000100000000525400410021",
        r"boot\x64\pxeboot.n12",
        &[
            TYPE_AND_SERVER,
            BIOS_UUID,
            CLASS,
            BIOS_BCD,
            "ff0000000000",
            // Bytes 300 to 311 of the first ACK, the end of its option 250
            // and its end option.
            &option_250[option_250.len() - 22..],
            "ff",
            "000021",
            option_250,
            "af01ff",
        ],
    );
    assert_eq!(value.len(), 350);
    value.extend([0; 64]);
    value
}

fn reply(boot_file: &str, bcd_path: &str) -> BootServerReply {
    let server = Ipv4Addr::new(10, 41, 0, 1);
    BootServerReply {
        siaddr: server,
        server_identifier: Some(server),
        boot_file: boot_file.to_owned(),
        bcd_path: Some(bcd_path.to_owned()),
    }
}

#[test]
fn a_byte_copy_of_an_ack_gives_its_server() {
    assert_eq!(
        parse(&uefi_ack()),
        Ok(reply(r"boot\x64\bootmgfw.efi", r"boot\uefi.bcd"))
    );
}

#[test]
fn a_value_with_another_option_order_and_no_end_option_parses() {
    let expected = Ok(reply(r"boot\x64\pxeboot.n12", r"boot\bios.bcd"));
    let value = bios_value_with_no_end_option();
    assert_eq!(parse(&value), expected);
    // The value can also end right behind its last option.
    assert_eq!(parse(&value[..value.len() - 64]), expected);
}

#[test]
fn bytes_after_the_end_option_do_not_count() {
    assert_eq!(
        parse(&bios_value_with_old_bytes()),
        Ok(reply(r"boot\x64\pxeboot.n12", r"boot\bios.bcd"))
    );
    // An older packet's option 252 behind the end option is not the reply's.
    let value = message("02", "", &[TYPE_AND_SERVER, "ff", BIOS_BCD]);
    assert_eq!(parse(&value).expect("a reply").bcd_path, None);
}

#[test]
fn an_option_that_runs_past_the_value_ends_the_list() {
    for rest in ["fc", "fc0d626f"] {
        let value = message("02", "", &[TYPE_AND_SERVER, rest]);
        let reply = parse(&value).expect("a reply");
        assert_eq!(
            reply.server_identifier,
            Some(Ipv4Addr::new(10, 41, 0, 1)),
            "{rest}"
        );
        assert_eq!(reply.bcd_path, None, "{rest}");
    }
}

#[test]
fn the_line_names_each_part_of_the_reply() {
    assert_eq!(
        line(Ok(Some(uefi_ack()))),
        Ok(Some(
            r"A PXE server booted WinPE. Its reply has siaddr 10.41.0.1, option 54 10.41.0.1, boot file boot\x64\bootmgfw.efi, and option 252 boot\uefi.bcd"
                .to_owned()
        ))
    );
}

/// A line break, a line separator, and a right-to-left override could each
/// make the line look like something else.
#[test]
fn only_printable_ascii_reaches_the_log() {
    for boot_file in ["a\r\nb", "a\u{2028}b", "a\u{202E}b"] {
        let line = line(Ok(Some(message("02", boot_file, &[]))));
        let line = line.expect("a reply").expect("a line");
        let allowed = |char| matches!(char, ' '..='~' | '\u{FFFD}');
        assert!(line.chars().all(allowed), "{line:?}");
        assert!(line.contains("boot file a\u{FFFD}"), "{line:?}");
        assert!(line.contains("option 252 missing"), "{line:?}");
    }
}

#[test]
fn a_missing_value_gives_no_line_and_no_warning() {
    assert_eq!(line(Ok(None)), Ok(None));
}

#[test]
fn a_value_that_does_not_parse_or_cannot_be_read_gives_a_warning() {
    let mut no_cookie = uefi_ack();
    no_cookie[236] = 0;
    for value in [Vec::new(), uefi_ack()[..239].to_vec(), no_cookie] {
        let warning = line(Ok(Some(value))).expect_err("no reply");
        assert!(warning.contains("BootServerReply: it "), "{warning}");
    }
    let warning = line(Err(io::Error::other("access denied"))).expect_err("no value");
    assert!(warning.ends_with("access denied"), "{warning}");
}

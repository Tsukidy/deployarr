//! The lab requests and the prototype's replies come from frames 1 to 7, 38,
//! and 40 of `single-stage-chain-uefi-dhcp.txt` and
//! `single-stage-chain-bios-dhcp.txt` in `docs/research/pxe-lab/captures/`.

use super::*;

mod server;

const SERVER: Ipv4Addr = Ipv4Addr::new(10, 41, 0, 1);
const UEFI_CLIENT: Ipv4Addr = Ipv4Addr::new(10, 41, 0, 176);
const BIOS_CLIENT: Ipv4Addr = Ipv4Addr::new(10, 41, 0, 192);
const NO_ADDRESS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 68);
const UEFI_MAC: [u8; 6] = [0x52, 0x54, 0, 0x41, 0, 0x11];
const BIOS_MAC: [u8; 6] = [0x52, 0x54, 0, 0x41, 0, 0x21];
const UEFI_GUID: [u8; 17] = lab_guid(0x11);
const BIOS_GUID: [u8; 17] = lab_guid(0x21);

/// `4c414200-0000-4000-8000-0000000000` and the last byte, as option 97
/// carries it.
const fn lab_guid(last: u8) -> [u8; 17] {
    let mut value = [0; 17];
    value[2] = 0x42;
    value[3] = 0x41;
    value[4] = 0x4c;
    value[8] = 0x40;
    value[9] = 0x80;
    value[16] = last;
    value
}

/// Every field of a DHCP message.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Message {
    op: u8,
    htype: u8,
    hlen: u8,
    hops: u8,
    xid: u32,
    secs: u16,
    flags: u16,
    ciaddr: Ipv4Addr,
    yiaddr: Ipv4Addr,
    siaddr: Ipv4Addr,
    giaddr: Ipv4Addr,
    chaddr: [u8; 16],
    sname: Vec<u8>,
    file: Vec<u8>,
    options: Vec<(u8, Vec<u8>)>,
    /// The bytes after the end option.
    padding: Vec<u8>,
}

impl Message {
    fn request(xid: u32, mac: [u8; 6], options: &[(u8, &[u8])]) -> Self {
        let mut chaddr = [0; 16];
        chaddr[..6].copy_from_slice(&mac);
        Self {
            op: 1,
            htype: 1,
            hlen: 6,
            hops: 0,
            xid,
            secs: 0,
            flags: 0,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr,
            sname: vec![0; 64],
            file: vec![0; 128],
            options: options
                .iter()
                .map(|(code, value)| (*code, value.to_vec()))
                .collect(),
            padding: Vec::new(),
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.op, self.htype, self.hlen, self.hops];
        out.extend(self.xid.to_be_bytes());
        out.extend(self.secs.to_be_bytes());
        out.extend(self.flags.to_be_bytes());
        for address in [self.ciaddr, self.yiaddr, self.siaddr, self.giaddr] {
            out.extend(address.octets());
        }
        out.extend(self.chaddr);
        out.extend(&self.sname);
        out.extend(&self.file);
        out.extend([99, 130, 83, 99]);
        for (code, value) in &self.options {
            out.extend([*code, u8::try_from(value.len()).unwrap()]);
            out.extend(value);
        }
        out.push(255);
        out.extend(&self.padding);
        out
    }

    fn decode(datagram: &[u8]) -> Self {
        let address = |at: usize| {
            Ipv4Addr::from(<[u8; 4]>::try_from(&datagram[at..at + 4]).expect("4 bytes"))
        };
        assert_eq!(datagram[236..240], [99, 130, 83, 99]);
        let mut options = Vec::new();
        let mut at = 240;
        while datagram[at] != 255 {
            let end = at + 2 + usize::from(datagram[at + 1]);
            options.push((datagram[at], datagram[at + 2..end].to_vec()));
            at = end;
        }
        Self {
            op: datagram[0],
            htype: datagram[1],
            hlen: datagram[2],
            hops: datagram[3],
            xid: u32::from_be_bytes(datagram[4..8].try_into().unwrap()),
            secs: u16::from_be_bytes(datagram[8..10].try_into().unwrap()),
            flags: u16::from_be_bytes(datagram[10..12].try_into().unwrap()),
            ciaddr: address(12),
            yiaddr: address(16),
            siaddr: address(20),
            giaddr: address(24),
            chaddr: datagram[28..44].try_into().unwrap(),
            sname: datagram[44..108].to_vec(),
            file: datagram[108..236].to_vec(),
            options,
            padding: datagram[at + 1..].to_vec(),
        }
    }

    fn option(&self, code: u8) -> Option<&[u8]> {
        self.options
            .iter()
            .find(|(found, _)| *found == code)
            .map(|(_, value)| value.as_slice())
    }

    fn set_option(&mut self, code: u8, value: &[u8]) {
        self.remove_option(code);
        self.options.push((code, value.to_vec()));
    }

    fn remove_option(&mut self, code: u8) {
        self.options.retain(|(found, _)| *found != code);
    }

    fn file_name(&self) -> &str {
        let end = self.file.iter().position(|byte| *byte == 0).unwrap();
        assert!(self.file[end..].iter().all(|byte| *byte == 0));
        std::str::from_utf8(&self.file[..end]).unwrap()
    }
}

const OVMF_PARAMETERS: &[u8] = &[
    1, 2, 3, 4, 5, 6, 12, 13, 15, 17, 18, 22, 23, 28, 40, 41, 42, 43, 50, 51, 54, 58, 59, 60, 66,
    67, 97, 128, 129, 130, 131, 132, 133, 134, 135,
];
const OVMF_CLASS: &[u8] = b"PXEClient:Arch:00007:UNDI:003000";

/// Frame 1.
fn ovmf_discover() -> Message {
    let mut message = Message::request(
        0x2ee5_a6b1,
        UEFI_MAC,
        &[
            (53, &[1]),
            (57, &[5, 0xc0]),
            (55, OVMF_PARAMETERS),
            (97, &UEFI_GUID),
            (94, &[1, 3, 0]),
            (93, &[0, 7]),
            (60, OVMF_CLASS),
        ],
    );
    message.flags = 0x8000;
    message
}

/// Frame 4.
fn ovmf_lease_request() -> Message {
    let mut message = Message::request(
        0x2ee5_a6b1,
        UEFI_MAC,
        &[
            (53, &[3]),
            (54, &[10, 41, 0, 1]),
            (50, &[10, 41, 0, 176]),
            (57, &[0xff, 0]),
            (55, OVMF_PARAMETERS),
            (97, &UEFI_GUID),
            (94, &[1, 3, 0]),
            (93, &[0, 7]),
            (60, OVMF_CLASS),
        ],
    );
    message.flags = 0x8000;
    message
}

/// Frame 6.
fn ovmf_boot_file_request() -> Message {
    let mut message = Message::request(
        0x3ea5_17b6,
        UEFI_MAC,
        &[
            (53, &[3]),
            (55, OVMF_PARAMETERS),
            (57, &[5, 0xc0]),
            (60, OVMF_CLASS),
            (93, &[0, 7]),
            (94, &[1, 3, 0]),
            (97, &UEFI_GUID),
        ],
    );
    message.ciaddr = UEFI_CLIENT;
    message
}

/// The iPXE ROM sends these options in each of its three messages.
fn ipxe(kind: u8, secs: u16) -> Message {
    let mut message = Message::request(
        0xdcb2_760b,
        BIOS_MAC,
        &[
            (53, &[kind]),
            (57, &[5, 0xc0]),
            (93, &[0, 0]),
            (94, &[1, 2, 1]),
            (60, b"PXEClient:Arch:00000:UNDI:002001"),
            (77, b"iPXE"),
            (
                55,
                &[
                    1, 3, 6, 7, 12, 15, 17, 26, 42, 43, 60, 66, 67, 119, 121, 128, 129, 130, 131,
                    132, 133, 134, 135, 175, 203,
                ],
            ),
            (
                175,
                &[
                    0xb1, 5, 1, 0x80, 0x86, 0x10, 0x0e, 0xeb, 3, 1, 0, 0, 0x26, 1, 1, 0x17, 1, 1,
                    0x27, 1, 1, 0x22, 1, 1, 0x13, 1, 1, 0x14, 1, 1, 0x11, 1, 1, 0x19, 1, 1, 0x29,
                    1, 1, 0x10, 1, 2, 0x21, 1, 1, 0x15, 1, 1, 0x12, 1, 1, 0x18, 1, 1,
                ],
            ),
            (61, &[1, 0x52, 0x54, 0, 0x41, 0, 0x21]),
            (97, &BIOS_GUID),
        ],
    );
    message.secs = secs;
    message
}

/// Frame 1.
fn ipxe_discover() -> Message {
    ipxe(1, 4)
}

/// Frame 4.
fn ipxe_lease_request() -> Message {
    let mut message = ipxe(3, 11);
    message.set_option(54, &SERVER.octets());
    message.set_option(50, &BIOS_CLIENT.octets());
    message
}

/// Frame 6.
fn ipxe_boot_file_request() -> Message {
    let mut message = ipxe(3, 15);
    message.flags = 0x8000;
    message.ciaddr = BIOS_CLIENT;
    message.set_option(54, &SERVER.octets());
    message
}

/// The options that frames 38 and 40 share.
fn winpe(kind: u8) -> Message {
    Message::request(
        0x4610_edeb,
        BIOS_MAC,
        &[
            (53, &[kind]),
            (61, &[1, 0x52, 0x54, 0, 0x41, 0, 0x21]),
            (12, b"minint-597b8u7"),
            (60, b"MSFT 5.0"),
            (
                55,
                &[1, 3, 6, 15, 31, 33, 43, 44, 46, 47, 119, 121, 249, 252, 114],
            ),
        ],
    )
}

fn parse(message: &Message, source: SocketAddrV4) -> Request {
    Request::parse(&message.encode(), source).expect("the message parses")
}

fn answer(
    message: &Message,
    source: SocketAddrV4,
    port: Port,
    decision: Decision,
) -> Result<Reply, NoReply> {
    reply(&parse(message, source), port, SERVER, decision)
}

fn boot(message: &Message, source: SocketAddrV4, port: Port) -> Message {
    Message::decode(
        &answer(message, source, port, Decision::Boot)
            .expect("the message gets a reply")
            .datagram,
    )
}

/// The prototype's reply to `request`. It differs from the request only in
/// these fields.
fn prototype_reply(request: &Message, file: &[u8], options: &[(u8, &[u8])]) -> Message {
    let mut reply = Message::request(request.xid, UEFI_MAC, options);
    reply.op = 2;
    reply.siaddr = SERVER;
    reply.chaddr = request.chaddr;
    reply.file[..file.len()].copy_from_slice(file);
    reply
}

#[test]
fn a_request_parses_into_its_typed_fields() {
    let request = parse(
        &ovmf_boot_file_request(),
        SocketAddrV4::new(UEFI_CLIENT, 4011),
    );
    assert_eq!(request.source, SocketAddrV4::new(UEFI_CLIENT, 4011));
    assert_eq!(request.message_type, MessageType::Request);
    assert_eq!(request.mac, UEFI_MAC);
    assert_eq!(request.firmware, Some(Firmware::UefiX64));
    assert_eq!(
        request.machine_guid,
        Some(MachineGuid {
            type_byte: 0,
            guid: UEFI_GUID[1..].try_into().unwrap(),
        })
    );
    assert_eq!(request.relay_agent_information, None);
    assert!(!request.has_option_250);
}

#[test]
fn the_offer_to_ovmf_matches_the_prototype() {
    let request = ovmf_discover();
    let reply = answer(&request, NO_ADDRESS, Port::Dhcp, Decision::Boot).unwrap();
    // Frame 3.
    let mut expected = prototype_reply(
        &request,
        b"",
        &[
            (53, &[2]),
            (54, &[10, 41, 0, 1]),
            (97, &UEFI_GUID),
            (60, b"PXEClient"),
        ],
    );
    expected.flags = 0x8000;
    expected.padding = vec![0; 20];
    assert_eq!(Message::decode(&reply.datagram), expected);
    assert_eq!(
        reply.destination,
        SocketAddrV4::new(Ipv4Addr::BROADCAST, 68)
    );
}

#[test]
fn the_ack_to_ovmf_matches_the_prototype() {
    let request = ovmf_boot_file_request();
    let source = SocketAddrV4::new(UEFI_CLIENT, 4011);
    let reply = answer(&request, source, Port::ProxyDhcp, Decision::Boot).unwrap();
    // Frame 7.
    let mut expected = prototype_reply(
        &request,
        br"boot\x64\bootmgfw.efi",
        &[
            (53, &[5]),
            (54, &[10, 41, 0, 1]),
            (97, &UEFI_GUID),
            (60, b"PXEClient"),
            (252, br"boot\uefi.bcd"),
        ],
    );
    expected.ciaddr = UEFI_CLIENT;
    expected.padding = vec![0; 5];
    assert_eq!(Message::decode(&reply.datagram), expected);
    assert_eq!(reply.destination, source);
}

#[test]
fn the_offer_to_the_ipxe_rom_matches_the_prototype() {
    let request = ipxe_discover();
    let reply = answer(&request, NO_ADDRESS, Port::Dhcp, Decision::Boot).unwrap();
    // Frame 3.
    let mut expected = prototype_reply(
        &request,
        b"",
        &[
            (53, &[2]),
            (54, &[10, 41, 0, 1]),
            (97, &BIOS_GUID),
            (60, b"PXEClient"),
        ],
    );
    expected.secs = 4;
    expected.padding = vec![0; 20];
    assert_eq!(Message::decode(&reply.datagram), expected);
    assert_eq!(
        reply.destination,
        SocketAddrV4::new(Ipv4Addr::BROADCAST, 68)
    );
}

#[test]
fn the_ack_to_the_ipxe_rom_matches_the_prototype() {
    let request = ipxe_boot_file_request();
    let source = SocketAddrV4::new(BIOS_CLIENT, 68);
    let reply = answer(&request, source, Port::ProxyDhcp, Decision::Boot).unwrap();
    // Frame 7.
    let mut expected = prototype_reply(
        &request,
        br"boot\x64\pxeboot.n12",
        &[
            (53, &[5]),
            (54, &[10, 41, 0, 1]),
            (97, &BIOS_GUID),
            (60, b"PXEClient"),
            (252, br"boot\bios.bcd"),
        ],
    );
    expected.secs = 15;
    expected.flags = 0x8000;
    expected.ciaddr = BIOS_CLIENT;
    expected.padding = vec![0; 5];
    assert_eq!(Message::decode(&reply.datagram), expected);
    assert_eq!(reply.destination, source);
}

#[test]
fn only_the_ack_carries_the_boot_file_and_option_252() {
    for (discover, request, file, bcd) in [
        (
            ovmf_discover(),
            ovmf_boot_file_request(),
            r"boot\x64\bootmgfw.efi",
            br"boot\uefi.bcd",
        ),
        (
            ipxe_discover(),
            ipxe_boot_file_request(),
            r"boot\x64\pxeboot.n12",
            br"boot\bios.bcd",
        ),
    ] {
        let offer = boot(&discover, NO_ADDRESS, Port::Dhcp);
        assert_eq!(offer.option(53), Some([2].as_slice()));
        assert_eq!(offer.file_name(), "");
        assert_eq!(offer.option(43), None);
        assert_eq!(offer.option(252), None);

        let ack = boot(&request, NO_ADDRESS, Port::ProxyDhcp);
        assert_eq!(ack.option(53), Some([5].as_slice()));
        assert_eq!(ack.file_name(), file);
        assert_eq!(ack.option(43), None);
        assert_eq!(ack.option(252), Some(bcd.as_slice()));
    }
}

#[test]
fn other_message_types_get_no_reply() {
    for kind in [0, 2, 4, 5, 6, 7, 8, 9] {
        let mut message = ovmf_boot_file_request();
        message.set_option(53, &[kind]);
        for port in [Port::Dhcp, Port::ProxyDhcp] {
            assert_eq!(
                answer(&message, NO_ADDRESS, port, Decision::Boot),
                Err(NoReply::OtherMessageType(kind))
            );
        }
    }
}

#[test]
fn a_message_without_option_93_gets_no_reply() {
    for kind in [1, 3] {
        assert_eq!(
            answer(&winpe(kind), NO_ADDRESS, Port::Dhcp, Decision::Boot),
            Err(NoReply::NoOption93)
        );
    }
}

#[test]
fn on_port_67_a_request_needs_option_250() {
    for mut request in [ovmf_lease_request(), ipxe_lease_request()] {
        assert_eq!(
            answer(&request, NO_ADDRESS, Port::Dhcp, Decision::Boot),
            Err(NoReply::LeaseRequest)
        );
        request.set_option(250, &[]);
        let ack = boot(&request, NO_ADDRESS, Port::Dhcp);
        assert_eq!(ack.option(53), Some([5].as_slice()));
        assert_eq!(ack.option(250), None);
    }
}

#[test]
fn option_93_chooses_the_boot_files() {
    let ack = |arch: &[u8]| {
        let mut message = ovmf_boot_file_request();
        message.set_option(93, arch);
        answer(&message, NO_ADDRESS, Port::ProxyDhcp, Decision::Boot).map(|reply| {
            let reply = Message::decode(&reply.datagram);
            let bcd = String::from_utf8(reply.option(252).unwrap().to_vec()).unwrap();
            (reply.file_name().to_owned(), bcd)
        })
    };
    let bios = Ok((r"boot\x64\pxeboot.n12".into(), r"boot\bios.bcd".into()));
    let uefi = Ok((r"boot\x64\bootmgfw.efi".into(), r"boot\uefi.bcd".into()));
    assert_eq!(ack(&[0, 0]), bios);
    assert_eq!(ack(&[0, 7]), uefi);
    assert_eq!(ack(&[0, 9]), uefi);
    // The first entry of a list counts.
    assert_eq!(ack(&[0, 7, 0, 0]), uefi);
    for other in [1, 6, 8, 10, 11, 16, 0x0700, 0xffff] {
        assert_eq!(
            ack(&u16::to_be_bytes(other)),
            Err(NoReply::UnsupportedFirmware(other))
        );
    }
    // Option 93 holds 16-bit values, so a shorter one names no firmware.
    assert_eq!(ack(&[]), Err(NoReply::NoOption93));
    assert_eq!(ack(&[7]), Err(NoReply::NoOption93));
}

#[test]
fn a_finished_uefi_pc_gets_no_reply() {
    for (message, port) in [
        (ovmf_discover(), Port::Dhcp),
        (ovmf_boot_file_request(), Port::ProxyDhcp),
    ] {
        assert_eq!(
            answer(&message, NO_ADDRESS, port, Decision::Finished),
            Err(NoReply::Finished)
        );
    }
}

#[test]
fn a_finished_bios_pc_gets_abortpxe() {
    let finished = |message: &Message, port| {
        answer(message, NO_ADDRESS, port, Decision::Finished).expect("the PC gets a reply")
    };
    let offer = finished(&ipxe_discover(), Port::Dhcp);
    assert_eq!(
        Ok(offer),
        answer(&ipxe_discover(), NO_ADDRESS, Port::Dhcp, Decision::Boot)
    );
    let ack = finished(&ipxe_boot_file_request(), Port::ProxyDhcp);
    let ack = Message::decode(&ack.datagram);
    assert_eq!(ack.option(53), Some([5].as_slice()));
    assert_eq!(ack.file_name(), r"boot\x64\abortpxe.com");
    assert_eq!(ack.option(252), None);
}

#[test]
fn an_option_97_of_another_length_counts_as_absent() {
    let mut short = ovmf_discover();
    short.set_option(97, &UEFI_GUID[..16]);
    let mut long = ovmf_discover();
    long.set_option(97, &[UEFI_GUID.as_slice(), &[1]].concat());
    let mut absent = ovmf_discover();
    absent.remove_option(97);
    for discover in [short, long, absent] {
        assert_eq!(parse(&discover, NO_ADDRESS).machine_guid, None);
        let mut request = discover.clone();
        request.set_option(53, &[3]);
        for reply in [
            boot(&discover, NO_ADDRESS, Port::Dhcp),
            boot(&request, NO_ADDRESS, Port::ProxyDhcp),
        ] {
            assert_eq!(reply.option(97), None);
        }
    }
}

#[test]
fn a_relayed_request_gets_a_unicast_reply_with_its_option_82() {
    let relay = Ipv4Addr::new(10, 42, 0, 1);
    let source = SocketAddrV4::new(relay, 67);
    // The longest value that an option holds.
    let circuit = [7; 255];
    let mut request = ovmf_boot_file_request();
    request.set_option(53, &[1]);
    request.hops = 1;
    request.giaddr = relay;
    request.set_option(82, &circuit);
    for (kind, port) in [(1, Port::Dhcp), (3, Port::ProxyDhcp)] {
        request.set_option(53, &[kind]);
        let reply = answer(&request, source, port, Decision::Boot).unwrap();
        assert_eq!(reply.destination, source);
        let reply = Message::decode(&reply.datagram);
        assert_eq!(reply.option(82), Some(circuit.as_slice()));
        assert_eq!(reply.giaddr, relay);
        assert_eq!(reply.hops, 1);
    }
}

#[test]
fn every_reply_is_zero_padded_to_300_bytes_and_broadcast_without_a_source_address() {
    for (message, port) in [
        (ovmf_discover(), Port::Dhcp),
        (ovmf_boot_file_request(), Port::ProxyDhcp),
        (ipxe_discover(), Port::Dhcp),
        (ipxe_boot_file_request(), Port::ProxyDhcp),
    ] {
        for decision in [Decision::Boot, Decision::Finished] {
            let Ok(reply) = answer(&message, NO_ADDRESS, port, decision) else {
                continue;
            };
            assert_eq!(reply.datagram.len(), 300);
            let padding = Message::decode(&reply.datagram).padding;
            assert!(!padding.is_empty());
            assert!(padding.iter().all(|byte| *byte == 0));
            assert_eq!(
                reply.destination,
                SocketAddrV4::new(Ipv4Addr::BROADCAST, 68)
            );
        }
    }
}

#[test]
fn a_reply_copies_neither_sname_nor_file_from_the_request() {
    for (mut message, port) in [
        (ovmf_discover(), Port::Dhcp),
        (ovmf_boot_file_request(), Port::ProxyDhcp),
    ] {
        message.sname = vec![b's'; 64];
        let clean = boot(&message, NO_ADDRESS, port);
        message.file = vec![b'f'; 128];
        let reply = boot(&message, NO_ADDRESS, port);
        assert_eq!(reply.sname, vec![0; 64]);
        assert_eq!(reply.file, clean.file);
    }
}

#[test]
fn a_datagram_that_does_not_parse_gets_no_reply() {
    let whole = ovmf_discover().encode();
    let parse = |datagram: &[u8]| Request::parse(datagram, NO_ADDRESS).map(|_| ());
    assert_eq!(parse(&[]), Err(NoReply::Truncated));
    assert_eq!(parse(&whole[..239]), Err(NoReply::Truncated));

    let mut bad = whole.clone();
    bad[0] = 2;
    assert_eq!(parse(&bad), Err(NoReply::NotARequest));

    let mut bad = whole.clone();
    bad[2] = 8;
    assert_eq!(parse(&bad), Err(NoReply::NoMacAddress));

    let mut bad = whole.clone();
    bad[236] = 0;
    assert_eq!(parse(&bad), Err(NoReply::NoMagicCookie));

    // Option 60 is the last one, and the end option follows it.
    let end = whole.len() - 1;
    assert_eq!(parse(&whole[..end]), Ok(()));
    assert_eq!(parse(&whole[..end - 1]), Err(NoReply::TruncatedOption(60)));
    let no_length = end - OVMF_CLASS.len() - 1;
    assert_eq!(
        parse(&whole[..no_length]),
        Err(NoReply::TruncatedOption(60))
    );

    for value in [&[][..], &[1, 1]] {
        let mut message = ovmf_discover();
        message.set_option(53, value);
        assert_eq!(parse(&message.encode()), Err(NoReply::NoMessageType));
    }
    let mut message = ovmf_discover();
    message.remove_option(53);
    assert_eq!(parse(&message.encode()), Err(NoReply::NoMessageType));
}

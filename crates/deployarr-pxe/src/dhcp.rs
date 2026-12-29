//! The proxyDHCP rules: which PXE requests get a reply, and what it holds.
//!
//! [`Request::parse`] reads a datagram into a typed request, and [`reply`]
//! builds the OFFER or the ACK for it, or gives the reason that the PC gets
//! none. They open no socket. [`server`] binds the sockets and answers the
//! datagrams that arrive.
//!
//! `docs/architecture/pxe.md#dhcp` holds the rules.

pub mod server;

use std::fmt;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::ops::Range;

/// The BOOTP header, up to the magic cookie.
const HEADER_LEN: usize = 236;
const HLEN: usize = 2;
const SIADDR: Range<usize> = 20..24;
const MAC: Range<usize> = 28..34;
const SNAME: Range<usize> = 44..108;
const FILE: Range<usize> = 108..236;
const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const BOOTREQUEST: u8 = 1;
const BOOTREPLY: u8 = 2;

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;

const PAD: u8 = 0;
const MESSAGE_TYPE: u8 = 53;
const SERVER_IDENTIFIER: u8 = 54;
const CLASS_IDENTIFIER: u8 = 60;
const RELAY_AGENT_INFORMATION: u8 = 82;
const CLIENT_ARCHITECTURE: u8 = 93;
const MACHINE_GUID: u8 = 97;
const WDS_NETWORK_BOOT_PROGRAM: u8 = 250;
const BCD_PATH: u8 = 252;
const END: u8 = 255;

/// RFC 1542 section 2.1 lets a receiver discard a shorter message.
const MIN_REPLY_LEN: usize = 300;

/// A client's datagram, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub source: SocketAddrV4,
    pub message_type: MessageType,
    /// The MAC address in `chaddr`.
    pub mac: [u8; 6],
    /// Option 93. `None` means that the sender is not a PXE client.
    pub firmware: Option<Firmware>,
    /// Option 97. An option 97 whose length is not 17 counts as absent.
    pub machine_guid: Option<MachineGuid>,
    /// Option 82, which a relay adds and every reply echoes.
    pub relay_agent_information: Option<Vec<u8>>,
    /// Whether the request carries option 250, whatever its value. A WDS
    /// network boot program sends it in its second request.
    pub has_option_250: bool,
    /// The reply copies the header fields that it does not set.
    header: [u8; HEADER_LEN],
}

/// The message types that can get a reply, in option 53.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Discover,
    Request,
    Other(u8),
}

/// The firmware type, from the first entry of option 93.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    /// 0. Every BIOS PC sends it, whatever its CPU.
    Bios,
    /// 7 or 9.
    UefiX64,
    Other(u16),
}

/// The value of option 97, in the layout of RFC 4578 section 2.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineGuid {
    pub type_byte: u8,
    pub guid: [u8; 16],
}

/// The server port that a request arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    /// UDP 67, which the DHCP server's requests reach too.
    Dhcp,
    /// UDP 4011.
    ProxyDhcp,
}

/// The caller's answer for the PC that sent a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Boot,
    /// The PC's deployment succeeded, so it boots from its disk.
    Finished,
}

/// A reply, and where to send it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub datagram: Vec<u8>,
    pub destination: SocketAddrV4,
}

/// Why a datagram gets no reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoReply {
    /// The datagram ends before its options start.
    Truncated,
    /// The `op` field does not say BOOTREQUEST.
    NotARequest,
    /// `hlen` is not 6, so `chaddr` holds no MAC address.
    NoMacAddress,
    /// The BOOTP message holds no DHCP options.
    NoMagicCookie,
    /// The option with this code has no length byte, or runs past the end.
    TruncatedOption(u8),
    /// Option 53 is absent, or its length is not 1.
    NoMessageType,
    /// The message is not a DISCOVER or a REQUEST.
    OtherMessageType(u8),
    /// The sender is not a PXE client.
    NoOption93,
    /// No boot files fit this value of option 93.
    UnsupportedFirmware(u16),
    /// The REQUEST accepts the DHCP server's lease.
    LeaseRequest,
    /// The deployment of this UEFI PC succeeded.
    Finished,
}

impl fmt::Display for NoReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the datagram ends before its options start"),
            Self::NotARequest => f.write_str("the message is not a BOOTREQUEST"),
            Self::NoMacAddress => f.write_str("the message holds no 6-byte MAC address"),
            Self::NoMagicCookie => f.write_str("the message has no DHCP magic cookie"),
            Self::TruncatedOption(code) => {
                write!(f, "option {code} runs past the end of the datagram")
            }
            Self::NoMessageType => f.write_str("the message has no valid option 53"),
            Self::OtherMessageType(value) => write!(
                f,
                "message type {value} is neither a DISCOVER nor a REQUEST"
            ),
            Self::NoOption93 => f.write_str("the message has no option 93"),
            Self::UnsupportedFirmware(value) => {
                write!(
                    f,
                    "no boot files fit the firmware type {value} in option 93"
                )
            }
            Self::LeaseRequest => f.write_str("the REQUEST accepts the DHCP server's lease"),
            Self::Finished => f.write_str("the PC's deployment succeeded"),
        }
    }
}

impl std::error::Error for NoReply {}

impl Request {
    /// Parses a datagram that arrived from `source`. When an option repeats,
    /// the first one counts.
    pub fn parse(datagram: &[u8], source: SocketAddrV4) -> Result<Self, NoReply> {
        let (header, rest) = datagram
            .split_first_chunk::<HEADER_LEN>()
            .ok_or(NoReply::Truncated)?;
        let (cookie, options) = rest.split_first_chunk().ok_or(NoReply::Truncated)?;
        if header[0] != BOOTREQUEST {
            return Err(NoReply::NotARequest);
        }
        let mac = &header[MAC];
        if usize::from(header[HLEN]) != mac.len() {
            return Err(NoReply::NoMacAddress);
        }
        if *cookie != MAGIC_COOKIE {
            return Err(NoReply::NoMagicCookie);
        }
        let options = parse_options(options)?;
        let option = |code| {
            options
                .iter()
                .find(|(found, _)| *found == code)
                .map(|(_, value)| *value)
        };

        let message_type = match option(MESSAGE_TYPE) {
            Some([DISCOVER]) => MessageType::Discover,
            Some([REQUEST]) => MessageType::Request,
            Some([other]) => MessageType::Other(*other),
            _ => return Err(NoReply::NoMessageType),
        };
        let firmware = option(CLIENT_ARCHITECTURE)
            .and_then(|value| value.first_chunk())
            .map(|first| match u16::from_be_bytes(*first) {
                0 => Firmware::Bios,
                7 | 9 => Firmware::UefiX64,
                other => Firmware::Other(other),
            });
        let machine_guid = option(MACHINE_GUID).and_then(|value| {
            let (type_byte, guid) = value.split_first()?;
            Some(MachineGuid {
                type_byte: *type_byte,
                guid: guid.try_into().ok()?,
            })
        });
        Ok(Self {
            source,
            message_type,
            mac: mac.try_into().expect("the range is 6 bytes long"),
            firmware,
            machine_guid,
            relay_agent_information: option(RELAY_AGENT_INFORMATION).map(<[u8]>::to_vec),
            has_option_250: option(WDS_NETWORK_BOOT_PROGRAM).is_some(),
            header: *header,
        })
    }
}

fn parse_options(mut rest: &[u8]) -> Result<Vec<(u8, &[u8])>, NoReply> {
    let mut options = Vec::new();
    while let Some((&code, after)) = rest.split_first() {
        rest = after;
        match code {
            PAD => {}
            END => break,
            _ => {
                let (value, after) = after
                    .split_first()
                    .and_then(|(&len, after)| after.split_at_checked(len.into()))
                    .ok_or(NoReply::TruncatedOption(code))?;
                options.push((code, value));
                rest = after;
            }
        }
    }
    Ok(options)
}

/// The boot file of an ACK, and the path of the BCD that the boot program
/// reads, if it reads one.
struct BootFiles {
    file: &'static str,
    bcd: Option<&'static str>,
}

/// Decides the reply to `request`, which arrived on `port` of the address
/// `server`.
pub fn reply(
    request: &Request,
    port: Port,
    server: Ipv4Addr,
    decision: Decision,
) -> Result<Reply, NoReply> {
    if let MessageType::Other(value) = request.message_type {
        return Err(NoReply::OtherMessageType(value));
    }
    let boot_files = match (request.firmware, decision) {
        (None, _) => return Err(NoReply::NoOption93),
        (Some(Firmware::Other(value)), _) => return Err(NoReply::UnsupportedFirmware(value)),
        (Some(Firmware::UefiX64), Decision::Finished) => return Err(NoReply::Finished),
        (Some(Firmware::UefiX64), Decision::Boot) => BootFiles {
            file: r"boot\x64\bootmgfw.efi",
            bcd: Some(r"boot\uefi.bcd"),
        },
        (Some(Firmware::Bios), Decision::Boot) => BootFiles {
            file: r"boot\x64\pxeboot.n12",
            bcd: Some(r"boot\bios.bcd"),
        },
        (Some(Firmware::Bios), Decision::Finished) => BootFiles {
            file: r"boot\x64\abortpxe.com",
            bcd: None,
        },
    };
    let datagram = if request.message_type == MessageType::Discover {
        build(request, server, OFFER, None)
    } else if port == Port::Dhcp && !request.has_option_250 {
        return Err(NoReply::LeaseRequest);
    } else {
        build(request, server, ACK, Some(&boot_files))
    };
    let address = if request.source.ip().is_unspecified() {
        Ipv4Addr::BROADCAST
    } else {
        *request.source.ip()
    };
    Ok(Reply {
        datagram,
        destination: SocketAddrV4::new(address, request.source.port()),
    })
}

fn build(
    request: &Request,
    server: Ipv4Addr,
    message_type: u8,
    boot_files: Option<&BootFiles>,
) -> Vec<u8> {
    let mut header = request.header;
    header[0] = BOOTREPLY;
    header[SIADDR].copy_from_slice(&server.octets());
    header[SNAME].fill(0);
    header[FILE].fill(0);
    if let Some(boot_files) = boot_files {
        header[FILE][..boot_files.file.len()].copy_from_slice(boot_files.file.as_bytes());
    }

    let mut datagram = header.to_vec();
    datagram.extend(MAGIC_COOKIE);
    let mut option = |code: u8, value: &[u8]| {
        let len = u8::try_from(value.len()).expect("no option value is over 255 bytes");
        datagram.extend([code, len]);
        datagram.extend(value);
    };
    option(MESSAGE_TYPE, &[message_type]);
    option(SERVER_IDENTIFIER, &server.octets());
    if let Some(MachineGuid { type_byte, guid }) = request.machine_guid {
        option(MACHINE_GUID, &[&[type_byte], guid.as_slice()].concat());
    }
    option(CLASS_IDENTIFIER, b"PXEClient");
    if let Some(value) = &request.relay_agent_information {
        option(RELAY_AGENT_INFORMATION, value);
    }
    if let Some(bcd) = boot_files.and_then(|files| files.bcd) {
        option(BCD_PATH, bcd.as_bytes());
    }
    datagram.push(END);
    if datagram.len() < MIN_REPLY_LEN {
        datagram.resize(MIN_REPLY_LEN, 0);
    }
    datagram
}

#[cfg(test)]
mod tests;

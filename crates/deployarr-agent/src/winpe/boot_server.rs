//! The log line about the PXE server that booted WinPE.
//!
//! The registry value `BootServerReply` holds the DHCP reply that named the
//! boot manager. The line only helps an admin who has more than one PXE
//! server on a network. The agent config file names the server that the agent
//! talks to, whatever the reply holds.
//!
//! [`parse`] and [`line()`] call no Windows function, so their tests run on
//! every platform. `docs/architecture/pxe.md#boot-chain` holds the rules.

use std::io;
use std::net::Ipv4Addr;

#[cfg(test)]
mod tests;

/// The options start behind the BOOTP header and the magic cookie.
const OPTIONS: usize = 240;
const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const PAD: u8 = 0;
const SERVER_IDENTIFIER: u8 = 54;
/// The option that names the BCD store for the boot manager.
const BCD_PATH: u8 = 252;
const END: u8 = 255;

/// The parts of the reply that the log names. An option that the reply lacks
/// is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootServerReply {
    pub siaddr: Ipv4Addr,
    /// Option 54, the address by which the server names itself.
    pub server_identifier: Option<Ipv4Addr>,
    pub boot_file: String,
    /// Option 252.
    pub bcd_path: Option<String>,
}

/// Parses the value of `BootServerReply`.
///
/// The value is not always a copy of the server's packet. Its options can
/// have another order, it can lack an end option, and bytes of an older
/// packet can follow its end option.
///
/// # Errors
///
/// Why the value is not a DHCP message.
pub fn parse(value: &[u8]) -> Result<BootServerReply, &'static str> {
    let (header, options) = value
        .split_at_checked(OPTIONS)
        .ok_or("it is shorter than a DHCP header")?;
    if header[236..] != MAGIC_COOKIE {
        return Err("it has no DHCP magic cookie");
    }
    Ok(BootServerReply {
        siaddr: Ipv4Addr::new(header[20], header[21], header[22], header[23]),
        server_identifier: option(options, SERVER_IDENTIFIER)
            .and_then(|data| <[u8; 4]>::try_from(data).ok())
            .map(Ipv4Addr::from),
        boot_file: text(&header[108..236]),
        bcd_path: option(options, BCD_PATH).map(text),
    })
}

/// The data of the first option `code`, before the first end option or the
/// end of the value. An option that runs past the end of the value ends the
/// list too.
fn option(mut options: &[u8], code: u8) -> Option<&[u8]> {
    loop {
        match options {
            [PAD, rest @ ..] => options = rest,
            [] | [END, ..] | [_] => return None,
            [found, length, rest @ ..] => {
                let (data, rest) = rest.split_at_checked(usize::from(*length))?;
                if *found == code {
                    return Some(data);
                }
                options = rest;
            }
        }
    }
}

/// The text up to the first NUL, with U+FFFD for each byte that is not
/// printable ASCII. Any device on the network can send a reply, so nothing in
/// it, such as a line break, can make the log look like it has another line.
fn text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| match byte {
            b' '..=b'~' => char::from(byte),
            _ => char::REPLACEMENT_CHARACTER,
        })
        .collect()
}

/// The log line for the value that the agent read, or `None` for a PC that
/// has none, such as one that booted from the ISO.
///
/// # Errors
///
/// The text of a warning, when the value cannot be read or does not parse.
pub fn line(value: io::Result<Option<Vec<u8>>>) -> Result<Option<String>, String> {
    let unknown = |error: &dyn std::fmt::Display| {
        format!("cannot tell which PXE server booted WinPE: {error}")
    };
    let Some(value) = value.map_err(|error| unknown(&error))? else {
        return Ok(None);
    };
    let reply =
        parse(&value).map_err(|error| unknown(&format_args!("BootServerReply: {error}")))?;
    let identifier = reply
        .server_identifier
        .map_or_else(|| "missing".to_owned(), |address| address.to_string());
    Ok(Some(format!(
        "A PXE server booted WinPE. Its reply has siaddr {}, option 54 {identifier}, boot file {}, and option 252 {}",
        reply.siaddr,
        reply.boot_file,
        reply.bcd_path.as_deref().unwrap_or("missing"),
    )))
}

/// Reads the value from the registry. `None` when it is missing.
///
/// # Errors
///
/// The error of the registry read.
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub fn read() -> io::Result<Option<Vec<u8>>> {
    use crate::probe::registry;
    use deployarr_core::evaluate::{Hive, RegKey};

    let key = RegKey::parse(&format!(
        r"{}\SYSTEM\ControlSet001\Control\PXE",
        Hive::LocalMachine.name()
    ))
    .expect("the key starts with a hive");
    let data = registry::data(&key, "BootServerReply").map_err(io::Error::other)?;
    Ok(data.map(|(_, bytes)| bytes))
}

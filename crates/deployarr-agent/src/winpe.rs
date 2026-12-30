//! The agent as WinPE's shell, `deployarr-agent winpe`.
//!
//! - `shell` is the command. It opens the console screen and the log, runs
//!   the start, and then stays, because WinPE restarts the PC when its shell
//!   ends.
//! - `start` runs `wpeinit`, loads the boot image's drivers with `drvload`,
//!   reads the agent config file, and waits for the network.
//! - `network` lists the network adapters with their addresses.
//! - [`boot_server`] gives the log line about the PXE server that booted
//!   WinPE.
//!
//! This module itself holds the text work of the report on a driver that did
//! not load. It calls no Windows function, so its tests run on every
//! platform. `docs/architecture/agent.md#start-in-winpe` holds the rules.

use std::collections::BTreeSet;

pub mod boot_server;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod network;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod shell;
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub mod start;

#[cfg(test)]
mod tests;

/// The text of an INF file, which is UTF-16 with a byte order mark, or bytes
/// whose ASCII part is all that the report needs.
pub fn inf_text(bytes: &[u8]) -> String {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|&pair| unit(pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// One line for each device that an ID in the INF file `inf` names, with the
/// device's instance ID and its problem code. `devices` is the output of
/// `pnputil /enum-devices /deviceids`.
///
/// `pnputil` translates its labels, so this reads only the parts that no
/// language changes. A device is a block of lines whose first value is its
/// instance ID. A hardware ID or a compatible ID holds a `\` or starts with
/// `*`. A problem code's line ends with its name, such as
/// `28 (0x1C) [CM_PROB_FAILED_INSTALL]`.
pub fn device_problems(devices: &str, inf: &str) -> Vec<String> {
    let ids: BTreeSet<String> = inf
        .lines()
        .map(|line| line.split(';').next().unwrap_or_default())
        .flat_map(|line| line.split([',', '=']))
        .map(|part| part.trim().trim_matches('"').to_ascii_uppercase())
        .filter(|part| is_device_id(part))
        .collect();
    let lines: Vec<&str> = devices.lines().collect();
    lines
        .split(|line| line.trim().is_empty())
        .filter_map(|block| {
            let (first, rest) = block.split_first()?;
            let (_, instance) = first.split_once(':')?;
            let values = || rest.iter().map(|line| value(line));
            values()
                .any(|value| ids.contains(&value.to_ascii_uppercase()))
                .then(|| {
                    let problem = values()
                        .find(|value| value.contains("[CM_PROB_"))
                        .map_or("no problem code".to_owned(), |code| {
                            format!("problem code {code}")
                        });
                    format!("{}: {problem}", instance.trim())
                })
        })
        .collect()
}

/// The value on a line of `pnputil`'s output: the text after the label, or
/// the whole line when it continues a list and so starts with a space.
fn value(line: &str) -> &str {
    let value = if line.starts_with(char::is_whitespace) {
        line
    } else {
        line.split_once(':').map_or(line, |(_, value)| value)
    };
    value.trim()
}

fn is_device_id(text: &str) -> bool {
    text.contains('\\') || text.starts_with('*')
}

/// The lines of `log`, a part of `setupapi.dev.log`, that hold `inf_name`,
/// the file name of an INF, in any case.
pub fn lines_that_name(log: &str, inf_name: &str) -> Vec<String> {
    let inf_name = inf_name.to_lowercase();
    log.lines()
        .filter(|line| line.to_lowercase().contains(&inf_name))
        .map(|line| line.trim().to_owned())
        .collect()
}

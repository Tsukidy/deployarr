//! The PC's network adapters and their MAC addresses, which the agent sends to
//! the server when it registers.
//!
//! `docs/architecture/agent.md#agent` holds the rules. The agent reads them
//! with `GetAdaptersAddresses` from `iphlpapi.dll`, not WMI, so the same call
//! works in base WinPE.

use std::io;

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME,
    GAA_FLAG_SKIP_MULTICAST, GAA_FLAG_SKIP_UNICAST, GET_ADAPTERS_ADDRESSES_FLAGS,
    GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::Networking::WinSock::AF_UNSPEC;

use crate::gather::{NetworkAdapter, unique_macs};

#[cfg(test)]
mod tests;

/// The size of the first buffer, 15 KB, which Microsoft's
/// `GetAdaptersAddresses` page recommends.
const FIRST_BUFFER: usize = 15 * 1024;

/// The MAC address of each network adapter that has one, as six pairs of
/// uppercase hex digits joined by `:`, such as `00:15:5D:01:02:03`, in the
/// order that `GetAdaptersAddresses` lists the adapters, each once.
///
/// An adapter counts when its physical address is six bytes long and it is
/// not the loopback adapter. An adapter that is down counts too, because the
/// server matches the PC's pre-staged record on any of its MAC addresses.
///
/// # Errors
///
/// Any error from `GetAdaptersAddresses` other than `ERROR_NO_DATA`, which
/// means the PC has no adapter.
pub fn mac_addresses() -> io::Result<Vec<String>> {
    Ok(unique_macs(&adapters()?))
}

/// Each network adapter except the loopback adapter, in the order that
/// `GetAdaptersAddresses` lists them. Its MAC address is as
/// [`mac_addresses`] writes it.
///
/// # Errors
///
/// As [`mac_addresses`].
pub fn adapters() -> io::Result<Vec<NetworkAdapter>> {
    let mut adapters = Vec::new();
    for_each_adapter(
        GAA_FLAG_SKIP_UNICAST
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_SKIP_FRIENDLY_NAME,
        |adapter| {
            if adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                return;
            }
            let description = if adapter.Description.is_null() {
                String::new()
            } else {
                // SAFETY: a description that is not null points to a
                // NUL-terminated string in the entry's buffer.
                String::from_utf16_lossy(unsafe { adapter.Description.as_wide() })
            };
            adapters.push(NetworkAdapter {
                description,
                mac: adapter_mac(adapter),
            });
        },
    )?;
    Ok(adapters)
}

/// Calls `visit` with each entry of `GetAdaptersAddresses`, for IPv4 and
/// IPv6, with `flags`. The entry and what it points to are valid only during
/// the call.
///
/// # Errors
///
/// Any error from `GetAdaptersAddresses` other than `ERROR_NO_DATA`, which
/// means the PC has no adapter.
pub(crate) fn for_each_adapter(
    flags: GET_ADAPTERS_ADDRESSES_FLAGS,
    mut visit: impl FnMut(&IP_ADAPTER_ADDRESSES_LH),
) -> io::Result<()> {
    // `u64` units keep the buffer aligned for `IP_ADAPTER_ADDRESSES_LH`.
    let mut buffer = vec![0_u64; FIRST_BUFFER.div_ceil(8)];
    loop {
        let mut size = u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX);
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `first` points to `size` writable bytes, aligned for the
        // structure.
        let result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                flags,
                None,
                Some(first),
                &raw mut size,
            )
        };
        match result {
            code if code == NO_ERROR.0 => break,
            code if code == ERROR_NO_DATA.0 => return Ok(()),
            // `size` now holds the size that the list needs.
            code if code == ERROR_BUFFER_OVERFLOW.0 => {
                buffer.resize((size as usize).div_ceil(8), 0);
            }
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !next.is_null() {
        // SAFETY: `next` is the buffer's first entry or the `Next` of an
        // entry, which `GetAdaptersAddresses` set to another entry in the
        // buffer or to null.
        let adapter = unsafe { &*next };
        visit(adapter);
        next = adapter.Next;
    }
    Ok(())
}

/// The MAC address of `adapter`, or `None` when it has none.
pub(crate) fn adapter_mac(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    let length = adapter.PhysicalAddressLength as usize;
    let address = adapter.PhysicalAddress.get(..length).unwrap_or_default();
    mac_of(adapter.IfType, address)
}

/// The MAC address of an adapter of type `if_type` whose physical address is
/// `address`, or `None` when the adapter has none: the address is not six
/// bytes long, or the adapter is the loopback adapter.
fn mac_of(if_type: u32, address: &[u8]) -> Option<String> {
    if if_type == IF_TYPE_SOFTWARE_LOOPBACK || address.len() != 6 {
        return None;
    }
    let pairs: Vec<String> = address.iter().map(|byte| format!("{byte:02X}")).collect();
    Some(pairs.join(":"))
}

//! The network adapters with their addresses, for the wait for the network.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, IpDadStateDeprecated, IpDadStatePreferred, SOCKADDR_IN, SOCKADDR_IN6,
    SOCKET_ADDRESS,
};
use windows::core::PWSTR;

use crate::mac::{adapter_mac, for_each_adapter};

#[cfg(test)]
mod tests;

/// A network adapter, as the screen and the log show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// The name of its connection, such as `Ethernet`.
    pub name: String,
    /// What the driver calls it, such as `Red Hat VirtIO Ethernet Adapter`.
    pub description: String,
    pub mac: Option<String>,
    /// Whether it can send. An adapter with no cable is down.
    pub up: bool,
    /// The addresses that are ready to use.
    pub addresses: Vec<IpAddr>,
}

impl Adapter {
    /// Whether the adapter is up and has an address that can reach a server.
    /// A link-local address does not count. Windows gives one, such as
    /// `169.254.1.2`, also when no DHCP server answers.
    pub fn is_ready(&self) -> bool {
        self.up
            && self.addresses.iter().any(|address| match address {
                IpAddr::V4(address) => !address.is_link_local(),
                IpAddr::V6(address) => !address.is_unicast_link_local(),
            })
    }
}

impl fmt::Display for Adapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            name, description, ..
        } = self;
        write!(f, "{name} ({description})")?;
        if let Some(mac) = &self.mac {
            write!(f, ", {mac}")?;
        }
        f.write_str(if self.up { ", up" } else { ", down" })?;
        if self.addresses.is_empty() {
            return f.write_str(", no address");
        }
        for address in &self.addresses {
            write!(f, ", {address}")?;
        }
        Ok(())
    }
}

/// Every network adapter of the PC but the loopback adapter.
///
/// # Errors
///
/// Any error from `GetAdaptersAddresses`.
pub fn adapters() -> io::Result<Vec<Adapter>> {
    let mut adapters = Vec::new();
    for_each_adapter(
        GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER,
        |adapter| {
            if adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
                adapters.push(Adapter {
                    name: text(adapter.FriendlyName),
                    description: text(adapter.Description),
                    mac: adapter_mac(adapter),
                    up: adapter.OperStatus == IfOperStatusUp,
                    addresses: addresses(adapter),
                });
            }
        },
    )?;
    Ok(adapters)
}

fn text(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: `text` is a string of an entry of `GetAdaptersAddresses`, which
    // ends with a NUL and is valid as long as the entry.
    String::from_utf16_lossy(unsafe { text.as_wide() })
}

/// The unicast addresses of `adapter` that are ready to use. Windows still
/// checks whether another PC has an address in any other state.
fn addresses(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Vec<IpAddr> {
    let mut addresses = Vec::new();
    let mut next = adapter.FirstUnicastAddress;
    while !next.is_null() {
        // SAFETY: `next` is the first address of an entry of
        // `GetAdaptersAddresses` or the `Next` of an address, and each is
        // valid as long as the entry.
        let unicast = unsafe { &*next };
        if [IpDadStatePreferred, IpDadStateDeprecated].contains(&unicast.DadState) {
            addresses.extend(ip_address(&unicast.Address));
        }
        next = unicast.Next;
    }
    addresses
}

fn ip_address(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    if address.lpSockaddr.is_null() {
        return None;
    }
    // SAFETY: `lpSockaddr` points to a socket address, and its family names
    // the structure that it is. The addresses are in network byte order.
    unsafe {
        match (*address.lpSockaddr).sa_family {
            AF_INET => {
                let ip = (*address.lpSockaddr.cast::<SOCKADDR_IN>()).sin_addr;
                Some(Ipv4Addr::from(ip.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => {
                let ip = (*address.lpSockaddr.cast::<SOCKADDR_IN6>()).sin6_addr;
                Some(Ipv6Addr::from(ip.u.Byte).into())
            }
            _ => None,
        }
    }
}

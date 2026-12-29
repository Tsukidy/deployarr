//! The host's network interfaces, among which an admin chooses the ones that
//! the PXE service serves.

use std::collections::BTreeMap;
use std::io;
use std::net::Ipv4Addr;

use getifaddrs::{Address, InterfaceFilter, InterfaceFlags};

/// A network interface of the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// The device name on Linux, such as `eth0`, and the connection name on
    /// Windows, such as `Ethernet`.
    pub name: String,
    pub mac: [u8; 6],
    /// In the order that the system lists them.
    pub addresses: Vec<Ipv4Addr>,
}

impl Interface {
    /// The one address that the PXE service binds and puts in its replies,
    /// which is the first. `None` when the interface has no IPv4 address.
    pub fn served_address(&self) -> Option<Ipv4Addr> {
        self.addresses.first().copied()
    }
}

/// Lists the host's interfaces that have a MAC address and can broadcast,
/// with or without an IPv4 address. A PC finds a PXE server by broadcast, so
/// the list leaves out loopback interfaces and tunnels. Windows also leaves
/// out an adapter that TCP/IP is not bound to.
pub fn list() -> io::Result<Vec<Interface>> {
    let mut macs = BTreeMap::new();
    let mut addresses = BTreeMap::<_, Vec<_>>::new();
    for entry in InterfaceFilter::new().mac().v4().get()? {
        if !entry.flags.contains(InterfaceFlags::BROADCAST) {
            continue;
        }
        // Linux gives an address its label, such as `eth0:1`, in place of the
        // device name. So the index joins an interface's entries, and the
        // name comes from the MAC address's entry.
        match entry.address {
            Address::Mac(mac) => {
                #[cfg(windows)]
                let name = entry.description;
                #[cfg(not(windows))]
                let name = entry.name;
                macs.insert(entry.index, (name, mac));
            }
            Address::V4(address) => {
                addresses
                    .entry(entry.index)
                    .or_default()
                    .push(address.address);
            }
            Address::V6(_) => {}
        }
    }
    Ok(macs
        .into_iter()
        .map(|(index, (name, mac))| Interface {
            name,
            mac,
            addresses: addresses.remove(&index).unwrap_or_default(),
        })
        .collect())
}

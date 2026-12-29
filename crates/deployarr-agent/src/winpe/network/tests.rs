//! Tests of the adapter list. CI runs them on its Windows job.

use std::net::IpAddr;

use super::{Adapter, adapters};

fn adapter(up: bool, addresses: &[&str]) -> Adapter {
    Adapter {
        name: "Ethernet".to_owned(),
        description: "Test Adapter".to_owned(),
        mac: Some("00:15:5D:01:02:03".to_owned()),
        up,
        addresses: addresses
            .iter()
            .map(|address| address.parse().expect("an address"))
            .collect(),
    }
}

#[test]
fn only_an_adapter_that_is_up_with_a_routable_address_is_ready() {
    for address in ["10.43.0.186", "fd00::1", "2001:db8::5"] {
        assert!(adapter(true, &["fe80::1", address]).is_ready(), "{address}");
        assert!(!adapter(false, &[address]).is_ready(), "{address}");
    }
    assert!(!adapter(true, &[]).is_ready());
    assert!(!adapter(true, &["169.254.10.20", "fe80::1"]).is_ready());
}

#[test]
fn an_adapter_shows_its_name_mac_state_and_addresses() {
    assert_eq!(
        adapter(true, &["10.43.0.186", "fe80::1"]).to_string(),
        "Ethernet (Test Adapter), 00:15:5D:01:02:03, up, 10.43.0.186, fe80::1"
    );
    assert_eq!(
        adapter(false, &[]).to_string(),
        "Ethernet (Test Adapter), 00:15:5D:01:02:03, down, no address"
    );
}

/// The Windows that runs the test has a network. The address that Windows
/// sends from is on one adapter of the list, which is ready.
#[test]
fn the_pcs_adapters_hold_the_address_that_it_sends_from() {
    // Connecting a UDP socket picks the address and sends nothing.
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("a socket");
    socket.connect("192.0.2.1:9").expect("a route");
    let IpAddr::V4(own) = socket.local_addr().expect("the address").ip() else {
        panic!("not an IPv4 address");
    };
    let adapters = adapters().expect("GetAdaptersAddresses");
    let adapter = adapters
        .iter()
        .find(|adapter| adapter.addresses.contains(&own.into()))
        .unwrap_or_else(|| panic!("{own} is on none of {adapters:?}"));
    assert!(adapter.is_ready(), "{adapter:?}");
    assert!(!adapter.description.is_empty());
}

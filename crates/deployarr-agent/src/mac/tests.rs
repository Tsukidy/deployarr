use windows::Win32::NetworkManagement::IpHelper::{IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL};

use super::{mac_addresses, mac_of};

/// `IF_TYPE_ETHERNET_CSMACD`, an Ethernet adapter.
const ETHERNET: u32 = 6;

#[test]
fn a_six_byte_address_is_six_uppercase_hex_pairs() {
    assert_eq!(
        mac_of(ETHERNET, &[0x00, 0x15, 0x5d, 0x01, 0xab, 0xff]).as_deref(),
        Some("00:15:5D:01:AB:FF")
    );
    assert_eq!(
        mac_of(IF_TYPE_TUNNEL, &[1, 2, 3, 4, 5, 6]).as_deref(),
        Some("01:02:03:04:05:06")
    );
}

#[test]
fn the_loopback_adapter_and_other_lengths_have_no_mac() {
    assert_eq!(mac_of(IF_TYPE_SOFTWARE_LOOPBACK, &[1, 2, 3, 4, 5, 6]), None);
    assert_eq!(mac_of(ETHERNET, &[]), None);
    assert_eq!(mac_of(ETHERNET, &[1, 2, 3, 4]), None);
    assert_eq!(mac_of(IF_TYPE_TUNNEL, &[0, 0, 0, 0, 0, 0, 0, 0xe0]), None);
}

/// The Windows that runs the test has at least one adapter with a MAC
/// address, and the list holds each one once.
#[test]
fn the_pc_lists_each_mac_address_once() {
    let macs = mac_addresses().expect("GetAdaptersAddresses");
    assert!(!macs.is_empty(), "no adapter has a MAC address");
    for mac in &macs {
        assert_eq!(mac.len(), 17, "{mac}");
        assert_eq!(macs.iter().filter(|other| *other == mac).count(), 1);
    }
}

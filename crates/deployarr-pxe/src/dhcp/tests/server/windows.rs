//! The service on Windows.

use std::process::Command;

use socket2::{Domain, SockRef, Socket, Type};

use super::*;
use crate::interface;

/// A bind of port 67 with `SO_REUSEADDR`, which can take a port that a
/// socket without `SO_EXCLUSIVEADDRUSE` holds.
fn bind_with_reuse(address: Ipv4Addr) -> io::Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((address, 67)).into())
}

#[test]
fn port_67_binds_on_the_interface_address_and_refuses_a_second_bind() {
    let address = Ipv4Addr::new(127, 0, 0, 5);
    let server = Server::bind(&[interface("lo", &[address])], true).unwrap();
    for endpoint in &server.endpoints {
        assert!(endpoint.broadcasts.is_none());
        let options = SockRef::from(&endpoint.socket);
        assert!(options.exclusive_address().unwrap());
        assert!(!options.reuse_address().unwrap());
    }
    // A second service would fail on port 4011 first.
    let error = UdpSocket::bind((address, 67)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse, "{error}");
    let error = bind_with_reuse(address).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    drop(server);
    bind_with_reuse(address).unwrap();
}

#[test]
fn a_held_port_67_fails_the_bind_with_the_address_the_port_and_the_system_error() {
    let address = Ipv4Addr::new(127, 0, 0, 6);
    let _held = UdpSocket::bind((address, 67)).unwrap();
    assert_bind_fails("lo", address, 67);
}

#[test]
fn the_setting_that_skips_port_67_binds_no_port_67_socket() {
    let address = Ipv4Addr::new(127, 0, 0, 7);
    let _server = Server::bind(&[interface("lo", &[address])], false).unwrap();
    UdpSocket::bind((address, 67)).unwrap();
}

#[test]
fn a_unicast_to_port_67_gets_the_offer() {
    let address = Ipv4Addr::new(127, 0, 0, 8);
    start(
        Server::bind(&[interface("lo", &[address])], true).unwrap(),
        |_| ready(Decision::Boot),
    );
    let client = client(address);
    client
        .send_to(&ovmf_discover().encode(), (address, 67))
        .unwrap();
    let (offer, source) = receive(&client).unwrap();
    assert_eq!(source, (address, 67).into());
    assert_eq!(offer.siaddr, address);
}

fn powershell(command: &str) -> String {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", command])
        .output()
        .unwrap();
    assert!(output.status.success(), "{command}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Windows lists an adapter only when TCP/IP is bound to it.
#[test]
#[ignore = "reads the machine's adapters through PowerShell"]
fn the_list_holds_each_adapter_with_its_mac_and_its_addresses() {
    let listed = interface::list().unwrap();
    println!("{listed:#?}");
    let expected = powershell(
        "Get-NetAdapter | Where-Object { Get-NetIPInterface -InterfaceIndex $_.ifIndex \
         -AddressFamily IPv4 -ErrorAction SilentlyContinue } | ForEach-Object { \
         $a = (Get-NetIPAddress -InterfaceIndex $_.ifIndex -AddressFamily IPv4 \
         -ErrorAction SilentlyContinue).IPAddress | Sort-Object; \
         \"$($_.Name)|$($_.MacAddress)|$($a -join ',')\" }",
    );
    println!("{expected}");
    assert!(!expected.trim().is_empty());
    for line in expected.lines() {
        let [name, mac, addresses] = line.split('|').collect::<Vec<_>>()[..] else {
            panic!("{line}");
        };
        let found = listed
            .iter()
            .find(|interface| interface.name == name)
            .unwrap_or_else(|| panic!("the list lacks {line}"));
        assert_eq!(
            found.mac.map(|byte| format!("{byte:02X}")).join("-"),
            mac,
            "{line}"
        );
        let mut found: Vec<_> = found.addresses.iter().map(ToString::to_string).collect();
        found.sort();
        assert_eq!(found.join(","), addresses, "{line}");
    }
}

/// Every adapter gets a client on its address. The broadcast leaves through
/// that adapter, and the machine's own sockets receive a copy.
#[test]
#[ignore = "needs an adapter that can broadcast"]
fn a_broadcast_reaches_a_port_67_socket_bound_to_an_interface_address() {
    let mut interfaces = interface::list().unwrap();
    interfaces.retain(|interface| interface.served_address().is_some());
    assert!(!interfaces.is_empty());
    start(Server::bind(&interfaces, true).unwrap(), |_| {
        ready(Decision::Boot)
    });
    for interface in interfaces {
        let address = interface.served_address().unwrap();
        let client = client(address);
        client.set_broadcast(true).unwrap();
        client
            .send_to(&ovmf_discover().encode(), (Ipv4Addr::BROADCAST, 67))
            .unwrap();
        let mut servers = Vec::new();
        while let Ok((offer, _)) = receive(&client) {
            assert_eq!(offer.option(53), Some([2].as_slice()));
            servers.push(offer.siaddr);
            client
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
        }
        println!(
            "a broadcast from {address} on {} got an OFFER from {servers:?}",
            interface.name
        );
        assert_eq!(servers, [address]);
    }
}

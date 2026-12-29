//! The service on Linux, with each host in a network namespace of its own.
//!
//! The tests need root and `ip`, so `cargo test` skips them, and a CI step
//! runs them.

use std::fs::{self, File};
use std::process::Command;
use std::time::Instant;

use nix::sched::{CloneFlags, setns};
use socket2::{Domain, SockRef, Socket, Type};

use super::*;
use crate::interface;

/// Long enough that a reply would have come.
const SILENCE: Duration = Duration::from_secs(1);

const FIRST: Ipv4Addr = SERVER;
const SECOND: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 1);
const FIRST_MAC: [u8; 6] = [2, 0, 0, 0x41, 0, 1];
const SECOND_MAC: [u8; 6] = [2, 0, 0, 0x42, 0, 1];

fn ip(arguments: &str) {
    let output = Command::new("ip")
        .args(arguments.split_whitespace())
        .output()
        .unwrap();
    assert!(output.status.success(), "ip {arguments}: {output:?}");
}

/// The server's host, with the bridges `br1` and `br2`, and PCs on them.
struct Network {
    /// Starts the name of each of its namespaces.
    prefix: String,
    pcs: Vec<&'static str>,
}

impl Network {
    fn new(test: &str) -> Self {
        let prefix = format!("deployarr-{}-{test}", std::process::id());
        let network = Self {
            prefix,
            pcs: Vec::new(),
        };
        let server = network.namespace("server");
        ip(&format!("netns add {server}"));
        for (bridge, mac, address) in [
            ("br1", "02:00:00:41:00:01", FIRST),
            ("br2", "02:00:00:42:00:01", SECOND),
        ] {
            ip(&format!(
                "-n {server} link add {bridge} address {mac} type bridge"
            ));
            ip(&format!(
                "-n {server} address add {address}/24 broadcast + dev {bridge}"
            ));
            ip(&format!("-n {server} link set {bridge} up"));
        }
        network
    }

    fn namespace(&self, host: &str) -> String {
        format!("{}-{host}", self.prefix)
    }

    /// Connects a PC with no address to `bridge`.
    fn add_pc(&mut self, pc: &'static str, bridge: &str) {
        let (server, client) = (self.namespace("server"), self.namespace(pc));
        ip(&format!("netns add {client}"));
        self.pcs.push(pc);
        ip(&format!(
            "-n {server} link add {pc} type veth peer name eth0 netns {client}"
        ));
        ip(&format!("-n {server} link set {pc} master {bridge} up"));
        ip(&format!("-n {client} link set eth0 up"));
        // With this filter, which Ubuntu turns on, Linux drops the OFFER to
        // a host with no route to the server. A PC's firmware has no filter.
        self.on(pc, || {
            for interface in ["all", "eth0"] {
                let filter = format!("/proc/sys/net/ipv4/conf/{interface}/rp_filter");
                fs::write(filter, "0").unwrap();
            }
        });
    }

    fn set_address(&self, pc: &str, address: &str) {
        let client = self.namespace(pc);
        ip(&format!("-n {client} address add {address} dev eth0"));
    }

    /// Runs `f` in the namespace of `host`. A socket that `f` opens stays in
    /// that namespace.
    fn on<T: Send>(&self, host: &str, f: impl FnOnce() -> T + Send) -> T {
        let namespace = File::open(format!("/run/netns/{}", self.namespace(host))).unwrap();
        thread::scope(|scope| {
            scope
                .spawn(|| {
                    setns(namespace, CloneFlags::CLONE_NEWNET).unwrap();
                    f()
                })
                .join()
                .unwrap()
        })
    }

    fn bind(&self, chosen: &[&str], dhcp_port: bool) -> io::Result<Server> {
        self.on("server", || {
            let mut interfaces = interface::list().unwrap();
            interfaces.retain(|interface| chosen.contains(&interface.name.as_str()));
            assert_eq!(interfaces.len(), chosen.len());
            Server::bind(&interfaces, dhcp_port)
        })
    }

    /// A PC's socket on port 68, as its firmware uses before it has an
    /// address.
    fn firmware(&self, pc: &str) -> UdpSocket {
        self.on(pc, || {
            let socket = open("eth0", (Ipv4Addr::UNSPECIFIED, 68), false);
            socket.set_broadcast(true).unwrap();
            socket.set_read_timeout(Some(REPLY_WAIT)).unwrap();
            socket
        })
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        for host in self.pcs.iter().chain([&"server"]) {
            let _ = Command::new("ip")
                .args(["netns", "delete", &self.namespace(host)])
                .status();
        }
    }
}

/// A socket on `device`, or on every interface when `device` is empty.
/// `shared` sets the options that a `bind-dynamic` dnsmasq sets.
fn open(device: &str, address: (Ipv4Addr, u16), shared: bool) -> UdpSocket {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None).unwrap();
    if shared {
        socket.set_reuse_port(true).unwrap();
        socket.set_reuse_address(true).unwrap();
    }
    socket.bind(&SocketAddr::from(address).into()).unwrap();
    if !device.is_empty() {
        socket.bind_device(Some(device.as_bytes())).unwrap();
    }
    socket.into()
}

/// Sends `message` until a reply arrives, because a new bridge can drop the
/// first frames.
fn exchange(
    socket: &UdpSocket,
    message: &Message,
    server: (Ipv4Addr, u16),
) -> (Message, SocketAddr) {
    socket.set_read_timeout(Some(SILENCE)).unwrap();
    let deadline = Instant::now() + REPLY_WAIT;
    let reply = loop {
        socket.send_to(&message.encode(), server).unwrap();
        match receive(socket) {
            Ok(reply) => break reply,
            Err(error) => assert!(Instant::now() < deadline, "no reply: {error}"),
        }
    };
    // A reply to an earlier copy of the message must not count as the reply
    // to the next message.
    while receive(socket).is_ok() {}
    reply
}

fn assert_silent(socket: &UdpSocket) {
    socket.set_read_timeout(Some(SILENCE)).unwrap();
    let error = receive(socket).unwrap_err();
    assert!(
        matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
        "{error}"
    );
    socket.set_read_timeout(Some(REPLY_WAIT)).unwrap();
}

const BROADCAST: (Ipv4Addr, u16) = (Ipv4Addr::BROADCAST, 67);

#[test]
#[ignore = "needs root and network namespaces"]
fn a_pc_without_an_address_gets_the_offer_and_then_the_ack_on_port_4011() {
    let mut network = Network::new("exchange");
    network.add_pc("pc1", "br1");
    network.add_pc("pc2", "br1");
    network.add_pc("pc3", "br2");
    start(network.bind(&["br1", "br2"], true).unwrap(), |_| {
        ready(Decision::Boot)
    });
    let pc1 = network.firmware("pc1");
    let pc2 = network.firmware("pc2");
    let pc3 = network.firmware("pc3");

    let (offer, source) = exchange(&pc1, &ovmf_discover(), BROADCAST);
    assert_eq!(source, (FIRST, 67).into());
    assert_eq!(offer.option(53), Some([2].as_slice()));
    assert_eq!(offer.option(54), Some(FIRST.octets().as_slice()));
    assert_eq!(offer.siaddr, FIRST);
    // The other PC on the bridge receives the OFFER, so it is a broadcast.
    assert_eq!(receive(&pc2).unwrap(), (offer, source));
    // It leaves through no other interface.
    assert_silent(&pc3);

    let (offer, source) = exchange(&pc3, &ovmf_discover(), BROADCAST);
    assert_eq!(source, (SECOND, 67).into());
    assert_eq!(offer.option(54), Some(SECOND.octets().as_slice()));
    assert_eq!(offer.siaddr, SECOND);

    pc1.send_to(&ovmf_lease_request().encode(), BROADCAST)
        .unwrap();
    assert_silent(&pc1);

    network.set_address("pc1", "10.41.0.176/24");
    let pxe = network.on("pc1", || client(UEFI_CLIENT));
    let (ack, source) = exchange(&pxe, &ovmf_boot_file_request(), (FIRST, 4011));
    assert_eq!(source, (FIRST, 4011).into());
    assert_eq!(ack.option(53), Some([5].as_slice()));
    assert_eq!(ack.option(54), Some(FIRST.octets().as_slice()));
    assert_eq!(ack.siaddr, FIRST);
    assert_eq!(ack.file_name(), BOOT_FILE);
}

#[test]
#[ignore = "needs root and network namespaces"]
fn only_the_first_address_of_an_interface_goes_into_a_reply() {
    let mut network = Network::new("addresses");
    network.add_pc("pc1", "br1");
    let server = network.namespace("server");
    ip(&format!("-n {server} address add 10.43.0.1/24 dev br1"));
    start(network.bind(&["br1"], true).unwrap(), |_| {
        ready(Decision::Boot)
    });

    let (offer, source) = exchange(&network.firmware("pc1"), &ovmf_discover(), BROADCAST);
    assert_eq!(source, (FIRST, 67).into());
    assert_eq!(offer.siaddr, FIRST);

    // A free port 4011 on the second address shows that the service leaves
    // it.
    network.on("server", || {
        UdpSocket::bind((Ipv4Addr::new(10, 43, 0, 1), 4011)).unwrap();
        UdpSocket::bind((FIRST, 4011)).unwrap_err();
    });
}

#[test]
#[ignore = "needs root and network namespaces"]
fn port_67_gets_two_sockets_on_each_interface() {
    let network = Network::new("sockets");
    let server = network.bind(&["br1", "br2"], true).unwrap();
    let mut sockets = Vec::new();
    for endpoint in &server.endpoints {
        if endpoint.port == Port::ProxyDhcp {
            assert!(endpoint.broadcasts.is_none());
            continue;
        }
        for socket in [&endpoint.socket, endpoint.broadcasts.as_ref().unwrap()] {
            let options = SockRef::from(socket);
            assert!(options.reuse_address().unwrap());
            assert!(!options.reuse_port().unwrap());
            sockets.push((
                socket.local_addr().unwrap().to_string(),
                options
                    .device()
                    .unwrap()
                    .map(|name| String::from_utf8(name).unwrap()),
            ));
        }
    }
    let socket = |address: &str, device: Option<&str>| (address.into(), device.map(Into::into));
    assert_eq!(
        sockets,
        [
            socket("10.41.0.1:67", None),
            socket("0.0.0.0:67", Some("br1")),
            socket("10.42.0.1:67", None),
            socket("0.0.0.0:67", Some("br2")),
        ]
    );
}

#[test]
#[ignore = "needs root and network namespaces"]
fn the_setting_that_skips_port_67_binds_no_port_67_socket() {
    let network = Network::new("skip");
    // This bind fails beside any other socket on port 67.
    let bind_port_67 = || {
        network.on("server", || {
            UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 67)).map(|_| ())
        })
    };

    let server = network.bind(&["br1", "br2"], false).unwrap();
    bind_port_67().unwrap();
    drop(server);
    let _server = network.bind(&["br1", "br2"], true).unwrap();
    assert_eq!(bind_port_67().unwrap_err().kind(), io::ErrorKind::AddrInUse);
}

#[test]
#[ignore = "needs root and network namespaces"]
fn a_held_port_67_fails_the_bind_with_the_address_the_port_and_the_system_error() {
    let network = Network::new("held");
    network.on("server", || {
        // dnsmasq holds the port like this in its default mode.
        let _held = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 67)).unwrap();
        assert_bind_fails("br1", FIRST, 67);
    });
}

/// The unicasts of 20 lease renewals, each from a port of its own, that a
/// PC sends to `address`. Gives the sockets that sent them.
fn send_renewals(
    network: &Network,
    pc: &str,
    message: &Message,
    address: Ipv4Addr,
) -> Vec<UdpSocket> {
    network.on(pc, || {
        (0..20)
            .map(|_| {
                let socket = client(Ipv4Addr::UNSPECIFIED);
                socket.send_to(&message.encode(), (address, 67)).unwrap();
                socket
            })
            .collect()
    })
}

#[test]
#[ignore = "needs root and network namespaces"]
fn a_bind_dynamic_dhcp_server_on_another_interface_keeps_its_unicasts() {
    // dnsmasq limits its socket to the interface when it serves one, and to
    // none when it serves several.
    for (test, device, service_first) in [
        ("one-after", "br2", true),
        ("one-before", "br2", false),
        ("several-after", "", true),
        ("several-before", "", false),
    ] {
        let mut network = Network::new(test);
        network.add_pc("pc1", "br1");
        network.add_pc("pc2", "br2");
        network.set_address("pc1", "10.41.0.176/24");
        network.set_address("pc2", "10.42.0.176/24");
        let bind_other =
            || network.on("server", || open(device, (Ipv4Addr::UNSPECIFIED, 67), true));
        let (server, other) = if service_first {
            let server = network.bind(&["br1"], true).unwrap();
            (server, bind_other())
        } else {
            let other = bind_other();
            (network.bind(&["br1"], true).unwrap(), other)
        };
        start(server, |_| ready(Decision::Boot));

        // Port 67 answers a REQUEST only with option 250.
        let mut request = ovmf_boot_file_request();
        request.set_option(250, &[]);
        // The first exchange also waits until the bridge forwards.
        exchange(
            &network.on("pc1", || client(UEFI_CLIENT)),
            &request,
            (FIRST, 67),
        );
        for socket in send_renewals(&network, "pc1", &request, FIRST) {
            let (ack, source) = receive(&socket).unwrap();
            assert_eq!(source, (FIRST, 67).into(), "{test}");
            assert_eq!(ack.file_name(), BOOT_FILE, "{test}");
        }

        let renewals = send_renewals(&network, "pc2", &request, SECOND);
        other.set_read_timeout(Some(REPLY_WAIT)).unwrap();
        for _ in &renewals {
            let (_, source) = receive(&other)
                .unwrap_or_else(|error| panic!("{test}: the DHCP server lost a renewal: {error}"));
            assert_eq!(source.ip(), Ipv4Addr::new(10, 42, 0, 176));
        }
    }
}

#[test]
#[ignore = "needs root and network namespaces"]
fn the_list_holds_each_interface_with_its_mac_and_its_addresses() {
    let network = Network::new("list");
    let server = network.namespace("server");
    ip(&format!(
        "-n {server} address add 10.41.0.2/24 dev br1 label br1:1"
    ));
    ip(&format!(
        "-n {server} link add br3 address 02:00:00:43:00:01 type bridge"
    ));
    ip(&format!("-n {server} address add 127.0.0.1/8 dev lo"));
    ip(&format!("-n {server} link set lo up"));

    let interface = |name: &str, mac, addresses: &[Ipv4Addr]| Interface {
        name: name.to_owned(),
        mac,
        addresses: addresses.to_vec(),
    };
    assert_eq!(
        network.on("server", interface::list).unwrap(),
        [
            interface("br1", FIRST_MAC, &[FIRST, Ipv4Addr::new(10, 41, 0, 2)]),
            interface("br2", SECOND_MAC, &[SECOND]),
            interface("br3", [2, 0, 0, 0x43, 0, 1], &[]),
        ]
    );
}

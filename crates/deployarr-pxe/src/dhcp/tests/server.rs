//! Tests of the sockets. These use loopback addresses, one for each test,
//! because the ports are fixed.

use std::future::{pending, ready};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::dhcp::server::{MAX_EXCHANGES, Server};
use crate::interface::Interface;

#[cfg(target_os = "linux")]
mod namespaces;
#[cfg(windows)]
mod windows;

/// Long enough for a reply on a busy machine.
const REPLY_WAIT: Duration = Duration::from_secs(10);

const BOOT_FILE: &str = r"boot\x64\bootmgfw.efi";

fn interface(name: &str, addresses: &[Ipv4Addr]) -> Interface {
    Interface {
        name: name.to_owned(),
        mac: [2, 0, 0, 0, 0, 1],
        addresses: addresses.to_vec(),
    }
}

/// Runs `server` on a thread of its own until the test process ends.
fn start<A, F>(server: Server, answer: A)
where
    A: Fn(Request) -> F + Send + Sync + 'static,
    F: Future<Output = Decision> + Send + 'static,
{
    thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap()
            .block_on(server.run(answer))
            .unwrap();
    });
}

fn client(address: Ipv4Addr) -> UdpSocket {
    let socket = UdpSocket::bind((address, 0)).unwrap();
    socket.set_read_timeout(Some(REPLY_WAIT)).unwrap();
    socket
}

/// Reads one reply, and its source.
fn receive(socket: &UdpSocket) -> io::Result<(Message, SocketAddr)> {
    let mut buffer = [0; 2048];
    let (len, source) = socket.recv_from(&mut buffer)?;
    Ok((Message::decode(&buffer[..len]), source))
}

#[test]
fn a_request_to_port_4011_gets_the_callers_answer() {
    let address = Ipv4Addr::new(127, 0, 0, 2);
    start(
        Server::bind(&[interface("lo", &[address])], false).unwrap(),
        |request| {
            ready(match request.mac {
                BIOS_MAC => Decision::Finished,
                _ => Decision::Boot,
            })
        },
    );
    let client = client(address);

    client
        .send_to(&ovmf_boot_file_request().encode(), (address, 4011))
        .unwrap();
    let (ack, source) = receive(&client).unwrap();
    assert_eq!(source, (address, 4011).into());
    assert_eq!(ack.option(53), Some([5].as_slice()));
    assert_eq!(ack.option(54), Some(address.octets().as_slice()));
    assert_eq!(ack.siaddr, address);
    assert_eq!(ack.file_name(), BOOT_FILE);

    client
        .send_to(&ipxe_boot_file_request().encode(), (address, 4011))
        .unwrap();
    let (ack, _) = receive(&client).unwrap();
    assert_eq!(ack.file_name(), r"boot\x64\abortpxe.com");
}

#[test]
fn neither_bad_input_nor_a_slow_answer_nor_a_closed_client_stops_the_service() {
    let address = Ipv4Addr::new(127, 0, 0, 3);
    start(
        Server::bind(&[interface("lo", &[address])], false).unwrap(),
        |request| async move {
            if request.mac == BIOS_MAC {
                pending::<()>().await;
            }
            Decision::Boot
        },
    );
    let slow = client(address);
    slow.send_to(b"no DHCP message", (address, 4011)).unwrap();
    slow.send_to(&ipxe_boot_file_request().encode(), (address, 4011))
        .unwrap();
    // The replies find no socket. Windows then reports an error on the
    // service's socket.
    for _ in 0..10 {
        client(address)
            .send_to(&ovmf_boot_file_request().encode(), (address, 4011))
            .unwrap();
    }
    thread::sleep(Duration::from_millis(200));

    let client = client(address);
    client
        .send_to(&ovmf_boot_file_request().encode(), (address, 4011))
        .unwrap();
    let (ack, _) = receive(&client).unwrap();
    assert_eq!(ack.file_name(), BOOT_FILE);
}

#[test]
fn a_flood_of_requests_with_no_answer_yet_holds_a_limited_number_of_exchanges() {
    let address = Ipv4Addr::new(127, 0, 0, 9);
    let running = Arc::new(AtomicUsize::new(0));
    let answers = Arc::clone(&running);
    start(
        Server::bind(&[interface("lo", &[address])], false).unwrap(),
        move |_| {
            answers.fetch_add(1, Ordering::Relaxed);
            pending()
        },
    );
    let client = client(address);
    let request = ovmf_boot_file_request().encode();
    let deadline = Instant::now() + REPLY_WAIT;
    while running.load(Ordering::Relaxed) < MAX_EXCHANGES {
        assert!(Instant::now() < deadline, "the service stopped early");
        client.send_to(&request, (address, 4011)).unwrap();
    }
    for _ in 0..100 {
        client.send_to(&request, (address, 4011)).unwrap();
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(running.load(Ordering::Relaxed), MAX_EXCHANGES);
}

/// Binds the service where another socket holds `port` of `address`, and
/// checks the message.
fn assert_bind_fails(name: &str, address: Ipv4Addr, port: u16) {
    let error = Server::bind(&[interface(name, &[address])], port == 67).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse, "{error}");
    let system_error = UdpSocket::bind((address, port)).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("cannot bind UDP {address}:{port} on {name}: {system_error}")
    );
}

#[test]
fn a_held_port_4011_fails_the_bind_with_the_address_the_port_and_the_system_error() {
    let address = Ipv4Addr::new(127, 0, 0, 4);
    let _held = UdpSocket::bind((address, 4011)).unwrap();
    assert_bind_fails("lo", address, 4011);
}

#[test]
fn an_interface_without_an_ipv4_address_fails_the_bind() {
    let error = Server::bind(&[interface("eth7", &[])], false).unwrap_err();
    assert_eq!(error.to_string(), "the interface eth7 has no IPv4 address");
}

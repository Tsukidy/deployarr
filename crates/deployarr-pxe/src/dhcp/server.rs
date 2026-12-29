//! The proxyDHCP service: its sockets, and the loop that answers each
//! datagram.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;

use super::{Decision, NoReply, Port, Reply, Request, reply};
use crate::interface::Interface;

/// Longer than any UDP payload. Windows reports an error for a datagram that
/// is longer than the buffer.
const RECEIVE_BUFFER: usize = 65536;

/// How many requests of one socket can wait for the caller's answer. The
/// requests past it wait in the system's receive buffer, which drops them
/// when it is full. So a flood of requests cannot use up the host's memory.
pub(super) const MAX_EXCHANGES: usize = 1024;

impl Port {
    fn number(self) -> u16 {
        match self {
            Self::Dhcp => 67,
            Self::ProxyDhcp => 4011,
        }
    }
}

/// The bound sockets of the proxyDHCP service.
#[derive(Debug)]
pub struct Server {
    pub(super) endpoints: Vec<Endpoint>,
}

/// One port on one interface.
#[derive(Debug)]
pub(super) struct Endpoint {
    pub(super) port: Port,
    /// The interface's address, which goes into the replies.
    address: Ipv4Addr,
    /// Bound to `address`. Every reply leaves from this socket, so its source
    /// is `address`, and a broadcast leaves through the interface.
    pub(super) socket: std::net::UdpSocket,
    /// Receives the broadcasts of port 67 on Linux, where `socket` receives
    /// none.
    pub(super) broadcasts: Option<std::net::UdpSocket>,
}

impl Server {
    /// Binds UDP 4011 on the [served address](Interface::served_address) of
    /// each interface, and UDP 67 too when `dhcp_port` is true.
    ///
    /// The error of a failed bind names the address, the port, and the
    /// system's error.
    pub fn bind(interfaces: &[Interface], dhcp_port: bool) -> io::Result<Self> {
        let mut endpoints = Vec::new();
        for interface in interfaces {
            let address = interface.served_address().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    format!("the interface {} has no IPv4 address", interface.name),
                )
            })?;
            endpoints.push(Endpoint::bind(&interface.name, address, Port::ProxyDhcp)?);
            if dhcp_port {
                endpoints.push(Endpoint::bind(&interface.name, address, Port::Dhcp)?);
            }
        }
        Ok(Self { endpoints })
    }

    /// Answers PXE requests until a socket fails. Dropping the future closes
    /// the sockets.
    ///
    /// `answer` gives the caller's answer for the PC that sent a request. It
    /// runs only for a request that [`reply`] accepts, so it does not see the
    /// other DHCP traffic of the network.
    pub async fn run<A, F>(self, answer: A) -> io::Result<()>
    where
        A: Fn(Request) -> F + Send + Sync + 'static,
        F: Future<Output = Decision> + Send + 'static,
    {
        let answer = Arc::new(answer);
        let mut listeners = JoinSet::new();
        for endpoint in self.endpoints {
            let Endpoint { port, address, .. } = endpoint;
            let socket = Arc::new(UdpSocket::from_std(endpoint.socket)?);
            if let Some(broadcasts) = endpoint.broadcasts {
                let broadcasts = Arc::new(UdpSocket::from_std(broadcasts)?);
                let (socket, answer) = (Arc::clone(&socket), Arc::clone(&answer));
                listeners.spawn(listen(broadcasts, socket, port, address, answer));
            }
            let answer = Arc::clone(&answer);
            listeners.spawn(listen(Arc::clone(&socket), socket, port, address, answer));
        }
        match listeners.join_next().await {
            Some(ended) => ended.map_err(io::Error::other)?,
            None => Ok(()),
        }
    }
}

impl Endpoint {
    fn bind(interface: &str, address: Ipv4Addr, port: Port) -> io::Result<Self> {
        let open = |address, limit_to_interface| {
            open(interface, address, port, limit_to_interface).map_err(|error| {
                let port = port.number();
                io::Error::new(
                    error.kind(),
                    format!("cannot bind UDP {address}:{port} on {interface}: {error}"),
                )
            })
        };
        Ok(Self {
            port,
            address,
            socket: open(address, false)?,
            broadcasts: if cfg!(target_os = "linux") && port == Port::Dhcp {
                Some(open(Ipv4Addr::UNSPECIFIED, true)?)
            } else {
                None
            },
        })
    }
}

#[cfg_attr(
    not(target_os = "linux"),
    expect(
        unused_variables,
        reason = "only Linux limits a socket to an interface"
    )
)]
fn open(
    interface: &str,
    address: Ipv4Addr,
    port: Port,
    limit_to_interface: bool,
) -> io::Result<std::net::UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    #[cfg(target_os = "linux")]
    {
        if port == Port::Dhcp {
            // A DHCP server that serves only other interfaces of the host can
            // then bind the port too. `SO_REUSEPORT` would take a share of
            // that server's traffic.
            socket.set_reuse_address(true)?;
        }
        if limit_to_interface {
            socket.bind_device(Some(interface.as_bytes()))?;
        }
    }
    #[cfg(windows)]
    socket.set_exclusive_address(true)?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddrV4::new(address, port.number()).into())?;
    Ok(socket.into())
}

/// Starts a task for each datagram that arrives at `socket`. The replies
/// leave from `replies`.
async fn listen<A, F>(
    socket: Arc<UdpSocket>,
    replies: Arc<UdpSocket>,
    port: Port,
    address: Ipv4Addr,
    answer: Arc<A>,
) -> io::Result<()>
where
    A: Fn(Request) -> F + Send + Sync + 'static,
    F: Future<Output = Decision> + Send + 'static,
{
    let mut exchanges = JoinSet::new();
    let mut buffer = vec![0; RECEIVE_BUFFER];
    loop {
        tokio::select! {
            received = socket.recv_from(&mut buffer), if exchanges.len() < MAX_EXCHANGES => {
                let (len, source) = match received {
                    Ok((len, SocketAddr::V4(source))) => (len, source),
                    Ok((_, SocketAddr::V6(_))) => continue,
                    Err(error) if tells_of_an_earlier_reply(&error) => continue,
                    Err(error) => return Err(error),
                };
                let datagram = buffer[..len].to_vec();
                let (replies, answer) = (Arc::clone(&replies), Arc::clone(&answer));
                exchanges.spawn(async move {
                    if let Ok(reply) = exchange(&datagram, source, port, address, &*answer).await {
                        // A reply that does not leave ends only this exchange.
                        // The PC sends its request again.
                        let _ = replies.send_to(&reply.datagram, reply.destination).await;
                    }
                });
            }
            Some(_) = exchanges.join_next() => {}
        }
    }
}

/// Windows reports an ICMP message about an earlier reply on the next receive.
/// `ConnectionReset` tells of a closed port, and `WSAENETRESET` of a time to
/// live that ran out.
fn tells_of_an_earlier_reply(error: &io::Error) -> bool {
    const WSAENETRESET: i32 = 10052;
    error.kind() == io::ErrorKind::ConnectionReset
        || cfg!(windows) && error.raw_os_error() == Some(WSAENETRESET)
}

/// The reply to one datagram, with the caller's answer for the PC.
async fn exchange<A, F>(
    datagram: &[u8],
    source: SocketAddrV4,
    port: Port,
    address: Ipv4Addr,
    answer: &A,
) -> Result<Reply, NoReply>
where
    A: Fn(Request) -> F,
    F: Future<Output = Decision>,
{
    let request = Request::parse(datagram, source)?;
    // A request that gets no reply here gets none whatever the caller says.
    let boot = reply(&request, port, address, Decision::Boot)?;
    match answer(request.clone()).await {
        Decision::Boot => Ok(boot),
        Decision::Finished => reply(&request, port, address, Decision::Finished),
    }
}

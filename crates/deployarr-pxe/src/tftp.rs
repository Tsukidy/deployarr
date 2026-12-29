//! The TFTP read server (RFC 1350, 2347, 2348, 2349, and 7440).
//!
//! The boot managers load the BCD, `boot.sdi`, and `boot.wim` from it. The
//! server reads no folder of its own. The caller's [`FileSource`] maps each
//! path to a file.
//!
//! Each transfer ends with a [`Record`], which goes to the log and to the
//! caller's sink.
//!
//! `docs/architecture/pxe.md#tftp` holds the rules.

mod packet;
mod record;
mod transfer;

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncRead;
use tokio::net::UdpSocket;
use tokio::task::JoinSet;
use tokio::time::Instant;

use packet::{ErrorCode, Refusal, Request};
use record::{Recorder, Sessions, Sink};

pub use record::{Failure, Outcome, Record};

const PORT: u16 = 69;

/// Longer than any UDP payload. Windows reports an error for a datagram that
/// is longer than the buffer.
const RECEIVE_BUFFER: usize = 65536;

/// A path from a request, in the form that a [`FileSource`] looks up.
///
/// It separates its parts with `\`, starts with no `\`, is in lower case, and
/// holds no `..` and no `:`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedPath(String);

impl NormalizedPath {
    /// Normalizes `path`, or gives `None` when it holds `..` or `:`.
    pub fn new(path: &str) -> Option<Self> {
        if path.contains("..") || path.contains(':') {
            return None;
        }
        let path = path.replace('/', r"\").to_lowercase();
        Some(Self(path.trim_start_matches('\\').to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The files that the server serves.
pub trait FileSource: Send + Sync + 'static {
    type Reader: AsyncRead + Send + Unpin + 'static;

    /// Opens the file at `path`, or gives `None` when there is none.
    fn open(
        &self,
        path: &NormalizedPath,
    ) -> impl Future<Output = io::Result<Option<File<Self::Reader>>>> + Send;
}

/// An open file. The server reads it once, from start to end.
#[derive(Debug)]
pub struct File<R> {
    pub reader: R,
    pub size: u64,
}

/// When the server sends again to a client that does not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retransmit {
    /// How long the server waits for an answer.
    pub timeout: Duration,
    /// How many times in a row it sends again before it ends the transfer.
    pub retries: u32,
}

impl Default for Retransmit {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            retries: 5,
        }
    }
}

/// A TFTP server that listens on its addresses.
pub struct Server<S> {
    listeners: Vec<UdpSocket>,
    shared: Arc<Shared<S>>,
}

/// What every transfer of a server uses.
struct Shared<S> {
    source: S,
    retransmit: Retransmit,
    sink: Arc<Sink>,
    sessions: Arc<Sessions>,
}

impl<S: FileSource> Server<S> {
    /// Listens on UDP 69 on each of `addresses`.
    ///
    /// `sink` takes the record of each transfer. The transfer's task calls it,
    /// so it must not block.
    pub async fn bind(
        addresses: &[Ipv4Addr],
        source: S,
        retransmit: Retransmit,
        sink: impl Fn(Record) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::bind_port(addresses, PORT, source, retransmit, sink).await
    }

    async fn bind_port(
        addresses: &[Ipv4Addr],
        port: u16,
        source: S,
        retransmit: Retransmit,
        sink: impl Fn(Record) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let mut listeners = Vec::new();
        for address in addresses {
            listeners.push(UdpSocket::bind((*address, port)).await?);
        }
        Ok(Self {
            listeners,
            shared: Arc::new(Shared {
                source,
                retransmit,
                sink: Arc::new(sink),
                sessions: Arc::default(),
            }),
        })
    }

    /// Answers requests until a listening socket fails. Dropping the future
    /// ends every transfer.
    pub async fn run(self) -> io::Result<()> {
        let mut listeners = JoinSet::new();
        for listener in self.listeners {
            listeners.spawn(listen(listener, Arc::clone(&self.shared)));
        }
        match listeners.join_next().await {
            Some(ended) => ended.map_err(io::Error::other)?,
            None => Ok(()),
        }
    }
}

/// Starts a task for each datagram that arrives at `listener`.
async fn listen<S: FileSource>(listener: UdpSocket, shared: Arc<Shared<S>>) -> io::Result<()> {
    let address = listener.local_addr()?;
    let mut transfers = JoinSet::new();
    let mut buffer = vec![0; RECEIVE_BUFFER];
    loop {
        tokio::select! {
            received = listener.recv_from(&mut buffer) => {
                let (len, client) = received?;
                transfers.spawn(answer(
                    buffer[..len].to_vec(),
                    Instant::now(),
                    address,
                    client,
                    Arc::clone(&shared),
                ));
            }
            // A transfer's own failure ends only that transfer.
            Some(_) = transfers.join_next() => {}
        }
    }
}

/// Answers one datagram from a socket of its own on the address that
/// received it.
async fn answer<S: FileSource>(
    datagram: Vec<u8>,
    received: Instant,
    address: SocketAddr,
    client: SocketAddr,
    shared: Arc<Shared<S>>,
) -> io::Result<()> {
    let request = match Request::parse(&datagram) {
        Ok(Some(request)) => normalize(request),
        Ok(None) => return Ok(()),
        Err(refusal) => Err(refusal),
    };
    let (path, options) = match request {
        Ok(request) => request,
        Err(refusal) => {
            let socket = connect(address, client).await?;
            return socket.send(&refusal.encode()).await.map(|_| ());
        }
    };
    // The client sent its request again. The transfer that runs answers it,
    // because its timer sends the first packet again.
    let Some(session) = shared.sessions.claim(client, path.clone()) else {
        return Ok(());
    };
    let socket = connect(address, client).await?;
    match open(&path, &options, &shared.source).await {
        Ok((file, negotiated)) => {
            let sink = Arc::clone(&shared.sink);
            let recorder = Recorder::new(session, sink, received, file.size, &negotiated);
            transfer::send(&socket, file, &negotiated, shared.retransmit, recorder).await;
            Ok(())
        }
        Err(refusal) => socket.send(&refusal.encode()).await.map(|_| ()),
    }
}

/// A socket on `address` that receives only `client`'s packets.
async fn connect(address: SocketAddr, client: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((address.ip(), 0)).await?;
    socket.connect(client).await?;
    Ok(socket)
}

type Options = Vec<(String, String)>;

fn normalize(request: Request) -> Result<(NormalizedPath, Options), Refusal> {
    let path = NormalizedPath::new(&request.path)
        .ok_or(Refusal::new(ErrorCode::AccessViolation, "Access violation"))?;
    Ok((path, request.options))
}

/// Opens the requested file and settles the request's options.
async fn open<S: FileSource>(
    path: &NormalizedPath,
    options: &[(String, String)],
    source: &S,
) -> Result<(File<S::Reader>, packet::Negotiated), Refusal> {
    let file = match source.open(path).await {
        Ok(Some(file)) => file,
        Ok(None) => return Err(Refusal::new(ErrorCode::FileNotFound, "File not found")),
        Err(_) => return Err(Refusal::new(ErrorCode::NotDefined, "Cannot open the file")),
    };
    let negotiated = packet::negotiate(options, file.size)?;
    Ok((file, negotiated))
}

#[cfg(test)]
mod tests;

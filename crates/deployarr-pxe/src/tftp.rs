//! The TFTP read server (RFC 1350, 2347, 2348, 2349, and 7440).
//!
//! The boot managers load the BCD, `boot.sdi`, and `boot.wim` from it. The
//! server reads no folder of its own. The caller's [`FileSource`] maps each
//! path to a file.
//!
//! There is no retransmit timer yet, so a transfer whose client goes silent
//! stays open until the server stops.
//!
//! `docs/architecture/pxe.md#tftp` holds the rules.

mod packet;
mod transfer;

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use tokio::io::AsyncRead;
use tokio::net::UdpSocket;
use tokio::task::JoinSet;

use packet::{ErrorCode, Refusal, Request};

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

/// A TFTP server that listens on its addresses.
#[derive(Debug)]
pub struct Server<S> {
    listeners: Vec<UdpSocket>,
    source: Arc<S>,
}

impl<S: FileSource> Server<S> {
    /// Listens on UDP 69 on each of `addresses`.
    pub async fn bind(addresses: &[Ipv4Addr], source: S) -> io::Result<Self> {
        Self::bind_port(addresses, PORT, source).await
    }

    async fn bind_port(addresses: &[Ipv4Addr], port: u16, source: S) -> io::Result<Self> {
        let mut listeners = Vec::new();
        for address in addresses {
            listeners.push(UdpSocket::bind((*address, port)).await?);
        }
        Ok(Self {
            listeners,
            source: Arc::new(source),
        })
    }

    /// Answers requests until a listening socket fails. Dropping the future
    /// ends every transfer.
    pub async fn run(self) -> io::Result<()> {
        let mut listeners = JoinSet::new();
        for listener in self.listeners {
            listeners.spawn(listen(listener, Arc::clone(&self.source)));
        }
        match listeners.join_next().await {
            Some(ended) => ended.map_err(io::Error::other)?,
            None => Ok(()),
        }
    }
}

/// Starts a task for each datagram that arrives at `listener`.
async fn listen<S: FileSource>(listener: UdpSocket, source: Arc<S>) -> io::Result<()> {
    let address = listener.local_addr()?;
    let mut transfers = JoinSet::new();
    let mut buffer = vec![0; RECEIVE_BUFFER];
    loop {
        tokio::select! {
            received = listener.recv_from(&mut buffer) => {
                let (len, client) = received?;
                transfers.spawn(answer(
                    buffer[..len].to_vec(),
                    address,
                    client,
                    Arc::clone(&source),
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
    address: SocketAddr,
    client: SocketAddr,
    source: Arc<S>,
) -> io::Result<()> {
    let request = match Request::parse(&datagram) {
        Ok(Some(request)) => Ok(request),
        Ok(None) => return Ok(()),
        Err(refusal) => Err(refusal),
    };
    let socket = UdpSocket::bind((address.ip(), 0)).await?;
    // The socket then receives only this client's packets.
    socket.connect(client).await?;
    let opened = match request {
        Ok(request) => open(&request, &*source).await,
        Err(refusal) => Err(refusal),
    };
    match opened {
        Ok((file, negotiated)) => transfer::send(&socket, file, &negotiated).await,
        Err(refusal) => socket.send(&refusal.encode()).await.map(|_| ()),
    }
}

/// Opens the requested file and settles the request's options.
async fn open<S: FileSource>(
    request: &Request,
    source: &S,
) -> Result<(File<S::Reader>, packet::Negotiated), Refusal> {
    let path = NormalizedPath::new(&request.path)
        .ok_or(Refusal::new(ErrorCode::AccessViolation, "Access violation"))?;
    let file = match source.open(&path).await {
        Ok(Some(file)) => file,
        Ok(None) => return Err(Refusal::new(ErrorCode::FileNotFound, "File not found")),
        Err(_) => return Err(Refusal::new(ErrorCode::NotDefined, "Cannot open the file")),
    };
    let negotiated = packet::negotiate(&request.options, file.size)?;
    Ok((file, negotiated))
}

#[cfg(test)]
mod tests;

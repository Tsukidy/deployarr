//! The record that each transfer ends with, and the sessions that run.

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use tracing::info;

use super::NormalizedPath;
use super::packet::Negotiated;

/// What the server knows of a transfer when it ends.
///
/// A request that the server refuses starts no transfer and leaves no record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub client: SocketAddr,
    pub file: NormalizedPath,
    /// The size of the whole file in bytes.
    pub size: u64,
    /// The block size that the transfer used, in bytes.
    pub blksize: usize,
    /// The window size that the transfer used, in blocks.
    pub windowsize: usize,
    pub bytes_acked: u64,
    /// The OACK and DATA packets that the server sent more than once, counted
    /// once for each time it sent one again.
    pub retransmits: u64,
    /// The time from the request to the last ACK that told the server
    /// something new. It is `None` when no such ACK came, as in a size probe.
    pub time_to_last_ack: Option<Duration>,
    pub outcome: Outcome,
}

/// How a transfer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The client ACKed the last block. A client that asked for `tsize` needs
    /// to ACK only every byte, so it can leave out an empty last block.
    Complete,
    /// The client asked for `tsize` and answered the OACK with an ERROR.
    SizeProbe,
    Failed(Failure),
}

/// Why a transfer failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The client was silent through every retry.
    Timeout,
    /// The client sent an ERROR.
    ClientError,
    /// The server could not read the file.
    Read(io::ErrorKind),
    /// The transfer's socket failed.
    Network(io::ErrorKind),
    /// The server stopped during the transfer.
    Stopped,
}

/// The names that `docs/architecture/pxe.md#tftp` lists.
impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Complete => f.write_str("complete"),
            Self::SizeProbe => f.write_str("size-probe"),
            Self::Failed(Failure::Timeout) => f.write_str("timeout"),
            Self::Failed(Failure::ClientError) => f.write_str("client-error"),
            Self::Failed(Failure::Read(kind)) => write!(f, "read-error ({kind})"),
            Self::Failed(Failure::Network(kind)) => write!(f, "network-error ({kind})"),
            Self::Failed(Failure::Stopped) => f.write_str("stopped"),
        }
    }
}

/// Takes the record of each transfer.
pub(super) type Sink = dyn Fn(Record) + Send + Sync;

/// The client address, port, and file of each transfer that runs.
#[derive(Debug, Default)]
pub(super) struct Sessions(Mutex<HashSet<(SocketAddr, NormalizedPath)>>);

impl Sessions {
    fn lock(&self) -> MutexGuard<'_, HashSet<(SocketAddr, NormalizedPath)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives `None` while a session for the same client and file exists.
    pub(super) fn claim(
        self: &Arc<Self>,
        client: SocketAddr,
        file: NormalizedPath,
    ) -> Option<Session> {
        let key = (client, file);
        self.lock().insert(key.clone()).then(|| Session {
            sessions: Arc::clone(self),
            key,
        })
    }
}

/// A client's claim on one file, which ends when this drops.
pub(super) struct Session {
    sessions: Arc<Sessions>,
    key: (SocketAddr, NormalizedPath),
}

impl Drop for Session {
    fn drop(&mut self) {
        self.sessions.lock().remove(&self.key);
    }
}

/// Follows one transfer, and hands out its record when it drops. So a
/// transfer that the server drops when it stops leaves a record too.
pub(super) struct Recorder {
    /// `None` only while this drops.
    session: Option<Session>,
    sink: Arc<Sink>,
    requested: Instant,
    asked_for_tsize: bool,
    record: Record,
}

impl Recorder {
    pub(super) fn new(
        session: Session,
        sink: Arc<Sink>,
        requested: Instant,
        size: u64,
        negotiated: &Negotiated,
    ) -> Self {
        let (client, file) = session.key.clone();
        Self {
            session: Some(session),
            sink,
            requested,
            asked_for_tsize: negotiated.tsize,
            record: Record {
                client,
                file,
                size,
                blksize: negotiated.blksize,
                windowsize: negotiated.windowsize,
                bytes_acked: 0,
                retransmits: 0,
                time_to_last_ack: None,
                outcome: Outcome::Failed(Failure::Stopped),
            },
        }
    }

    /// Counts the client's first ACK for `block`. Block 0 is the OACK.
    pub(super) fn acked(&mut self, block: u64) {
        let record = &mut self.record;
        // Only the last block is short, so the product passes the file's
        // size by less than one block.
        record.bytes_acked = (block * record.blksize as u64).min(record.size);
        record.time_to_last_ack = Some(self.requested.elapsed());
    }

    pub(super) fn resent(&mut self, packets: u64) {
        self.record.retransmits += packets;
    }

    pub(super) fn end(mut self, outcome: Outcome) {
        self.record.outcome = outcome;
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // The client can ask for the file again once the record is out.
        self.session = None;
        let mut record = self.record.clone();
        // The boot managers know the size, and never ACK an empty last block.
        // An ACK for the OACK must have come, or an empty file would count
        // as complete before the client answers.
        if matches!(record.outcome, Outcome::Failed(_))
            && self.asked_for_tsize
            && record.time_to_last_ack.is_some()
            && record.bytes_acked == record.size
        {
            record.outcome = Outcome::Complete;
        }
        info!(
            client = %record.client,
            file = record.file.as_str(),
            size = record.size,
            blksize = record.blksize,
            windowsize = record.windowsize,
            bytes_acked = record.bytes_acked,
            retransmits = record.retransmits,
            seconds = record.time_to_last_ack.map(|time| time.as_secs_f64()),
            outcome = %record.outcome,
            "the TFTP transfer ended"
        );
        (self.sink)(record);
    }
}

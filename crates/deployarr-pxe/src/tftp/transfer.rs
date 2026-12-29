//! One transfer: the window of DATA packets, and the ACKs that move it.

use std::collections::VecDeque;
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::net::UdpSocket;
use tokio::time::{Instant, timeout_at};

use super::packet::{self, Answer, ErrorCode, Negotiated, Refusal};
use super::record::Recorder;
use super::{Failure, File, Outcome, RECEIVE_BUFFER, Retransmit};

/// A `tokio` file starts a blocking task for each read, so the transfer
/// reads many blocks at once.
const READ_BUFFER: usize = 256 * 1024;

/// Sends `file` to the client that `socket` is connected to, and records how
/// the transfer ends.
pub(super) async fn send<R: AsyncRead + Unpin>(
    socket: &UdpSocket,
    file: File<R>,
    negotiated: &Negotiated,
    retransmit: Retransmit,
    mut recorder: Recorder,
) {
    let outcome = exchange(socket, file, negotiated, retransmit, &mut recorder)
        .await
        .unwrap_or_else(Outcome::Failed);
    recorder.end(outcome);
}

async fn exchange<R: AsyncRead + Unpin>(
    socket: &UdpSocket,
    file: File<R>,
    negotiated: &Negotiated,
    retransmit: Retransmit,
    recorder: &mut Recorder,
) -> Result<Outcome, Failure> {
    let mut link = Link::new(socket, retransmit);
    if let Some(oack) = &negotiated.oack {
        link.send([oack]).await?;
        loop {
            match link.answer().await? {
                Some(Answer::Ack(0)) => break,
                Some(Answer::Ack(_)) => {}
                Some(Answer::Error) if negotiated.tsize => return Ok(Outcome::SizeProbe),
                Some(Answer::Error) => return Err(Failure::ClientError),
                None => {
                    link.use_retry()?;
                    recorder.resent(1);
                    link.send([oack]).await?;
                }
            }
        }
        recorder.acked(0);
        link.restore_retries();
    }

    let mut window = Window::new(file, negotiated);
    loop {
        let resent = match window.advance().await {
            Ok(resent) => resent,
            Err(error) => {
                let refusal = Refusal::new(ErrorCode::NotDefined, "Cannot read the file");
                // The transfer fails either way.
                let _ = link.send([&refusal.encode()]).await;
                return Err(Failure::Read(error.kind()));
            }
        };
        recorder.resent(resent);
        link.send(&window.packets).await?;
        loop {
            match link.answer().await? {
                Some(Answer::Ack(block)) => {
                    let had = window.acked;
                    let acked = window.ack(block);
                    if window.acked > had {
                        recorder.acked(window.acked);
                        link.restore_retries();
                    }
                    match acked {
                        Acked::Done => return Ok(Outcome::Complete),
                        Acked::SendWindow => break,
                        Acked::Ignored => {}
                    }
                }
                Some(Answer::Error) => return Err(Failure::ClientError),
                None => {
                    link.use_retry()?;
                    break;
                }
            }
        }
    }
}

/// The socket to the client, with the retransmit timer.
struct Link<'a> {
    socket: &'a UdpSocket,
    buffer: Vec<u8>,
    retransmit: Retransmit,
    retries_left: u32,
    /// When the server sends again. Each send moves it, and a packet that the
    /// server passes over does not.
    deadline: Instant,
}

impl<'a> Link<'a> {
    fn new(socket: &'a UdpSocket, retransmit: Retransmit) -> Self {
        Self {
            socket,
            buffer: vec![0; RECEIVE_BUFFER],
            retransmit,
            retries_left: retransmit.retries,
            deadline: Instant::now(),
        }
    }

    /// Sends `packets` and starts the timer.
    async fn send(
        &mut self,
        packets: impl IntoIterator<Item = &Vec<u8>, IntoIter: Send>,
    ) -> Result<(), Failure> {
        for packet in packets {
            if let Err(error) = self.socket.send(packet).await {
                pass_over_closed_port(&error)?;
            }
        }
        self.deadline = Instant::now() + self.retransmit.timeout;
        Ok(())
    }

    /// Waits for an ACK or an ERROR, and passes over any other packet. Gives
    /// `None` when the timer runs out first.
    async fn answer(&mut self) -> Result<Option<Answer>, Failure> {
        loop {
            let received = timeout_at(self.deadline, self.socket.recv(&mut self.buffer)).await;
            match received {
                Ok(Ok(len)) => {
                    if let Some(answer) = Answer::parse(&self.buffer[..len]) {
                        return Ok(Some(answer));
                    }
                }
                Ok(Err(error)) => pass_over_closed_port(&error)?,
                Err(_) => return Ok(None),
            }
        }
    }

    fn use_retry(&mut self) -> Result<(), Failure> {
        self.retries_left = self.retries_left.checked_sub(1).ok_or(Failure::Timeout)?;
        Ok(())
    }

    fn restore_retries(&mut self) {
        self.retries_left = self.retransmit.retries;
    }
}

/// Counts a packet to a closed port as lost, so the timer ends the transfer.
/// Linux reports the ICMP message for it as a refused connection, and Windows
/// as a reset one.
fn pass_over_closed_port(error: &io::Error) -> Result<(), Failure> {
    match error.kind() {
        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset => Ok(()),
        kind => Err(Failure::Network(kind)),
    }
}

/// The blocks that the server sends without an ACK. Blocks count from 1 in
/// 64 bits, and a packet carries the low 16 bits, so 0 follows 65535.
struct Window<R> {
    reader: BufReader<R>,
    /// The bytes that are not read yet.
    unread: u64,
    blksize: usize,
    windowsize: usize,
    /// The short block that ends the file. It is empty when the file is an
    /// exact number of blocks.
    last_block: u64,
    /// The last block that the client has. 0 is the OACK.
    acked: u64,
    /// The highest block sent so far.
    sent: u64,
    /// The highest block sent more than once.
    resent: Option<u64>,
    /// The packets from block `acked + 1` on.
    packets: VecDeque<Vec<u8>>,
}

/// What an ACK calls for.
enum Acked {
    /// The client has the whole file.
    Done,
    SendWindow,
    Ignored,
}

impl<R: AsyncRead + Unpin> Window<R> {
    fn new(file: File<R>, negotiated: &Negotiated) -> Self {
        Self {
            reader: BufReader::with_capacity(READ_BUFFER, file.reader),
            unread: file.size,
            blksize: negotiated.blksize,
            windowsize: negotiated.windowsize,
            last_block: file.size / negotiated.blksize as u64 + 1,
            acked: 0,
            sent: 0,
            resent: None,
            packets: VecDeque::new(),
        }
    }

    /// Reads the blocks that the window lacks, and counts all of it as sent.
    /// Gives how many of its blocks were sent before.
    async fn advance(&mut self) -> io::Result<u64> {
        let mut end = self.acked + self.packets.len() as u64;
        while self.packets.len() < self.windowsize && end < self.last_block {
            end += 1;
            let len = self
                .blksize
                .min(usize::try_from(self.unread).unwrap_or(usize::MAX));
            let mut packet = packet::data(end as u16, len);
            self.reader
                .read_exact(&mut packet[packet::DATA_HEADER..])
                .await?;
            self.unread -= len as u64;
            self.packets.push_back(packet);
        }
        let sent_before = self.sent - self.acked;
        if sent_before > 0 {
            self.resent = self.resent.max(Some(self.sent));
        }
        self.sent = end;
        Ok(sent_before)
    }

    fn ack(&mut self, block: u16) -> Acked {
        let newly_acked = block.wrapping_sub(self.acked as u16);
        if u64::from(newly_acked) > self.sent - self.acked {
            return Acked::Ignored;
        }
        if newly_acked == 0 {
            // The client repeats an ACK when it misses the first block of the
            // window. With a window of 1, the repeat can also be a delayed
            // copy, and an answer to it would double every later packet
            // (RFC 1123 section 4.2.3.1). The same holds for a repeat that a
            // block sent twice can cause.
            return if self.windowsize > 1 && Some(self.acked) > self.resent {
                Acked::SendWindow
            } else {
                Acked::Ignored
            };
        }
        self.acked += u64::from(newly_acked);
        self.packets.drain(..usize::from(newly_acked));
        if self.acked == self.last_block {
            Acked::Done
        } else {
            Acked::SendWindow
        }
    }
}

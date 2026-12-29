//! One transfer: the window of DATA packets, and the ACKs that move it.

use std::collections::VecDeque;
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::net::UdpSocket;

use super::packet::{self, Answer, ErrorCode, Negotiated, Refusal};
use super::{File, RECEIVE_BUFFER};

/// A `tokio` file starts a blocking task for each read, so the transfer
/// reads many blocks at once.
const READ_BUFFER: usize = 256 * 1024;

/// Sends `file` to the client that `socket` is connected to.
pub(super) async fn send<R: AsyncRead + Unpin>(
    socket: &UdpSocket,
    file: File<R>,
    negotiated: &Negotiated,
) -> io::Result<()> {
    let mut buffer = vec![0; RECEIVE_BUFFER];
    if let Some(oack) = &negotiated.oack {
        socket.send(oack).await?;
        loop {
            match answer(socket, &mut buffer).await? {
                Answer::Ack(0) => break,
                Answer::Ack(_) => {}
                Answer::Error => return Ok(()),
            }
        }
    }

    let mut window = Window::new(file, negotiated);
    loop {
        if let Err(error) = window.advance().await {
            let refusal = Refusal::new(ErrorCode::NotDefined, "Cannot read the file");
            socket.send(&refusal.encode()).await?;
            return Err(error);
        }
        for packet in &window.packets {
            socket.send(packet).await?;
        }
        loop {
            match answer(socket, &mut buffer).await? {
                Answer::Ack(block) => match window.ack(block) {
                    Acked::Done => return Ok(()),
                    Acked::SendWindow => break,
                    Acked::Ignored => {}
                },
                Answer::Error => return Ok(()),
            }
        }
    }
}

/// Waits for an ACK or an ERROR, and passes over any other packet.
async fn answer(socket: &UdpSocket, buffer: &mut [u8]) -> io::Result<Answer> {
    loop {
        let len = socket.recv(buffer).await?;
        if let Some(answer) = Answer::parse(&buffer[..len]) {
            return Ok(answer);
        }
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
    async fn advance(&mut self) -> io::Result<()> {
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
        if self.sent > self.acked {
            self.resent = self.resent.max(Some(self.sent));
        }
        self.sent = end;
        Ok(())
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

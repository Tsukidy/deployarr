//! A test client reads files from the server over loopback.

use std::collections::HashMap;
use std::io::Cursor;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc as blocking};

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{advance, timeout};

use super::*;

const RRQ: u16 = 1;
const WRQ: u16 = 2;

/// How long the client waits for a packet that must come.
const PACKET_WAIT: Duration = Duration::from_secs(20);
/// How long the client waits to show that no packet comes.
const SILENCE: Duration = Duration::from_millis(200);

/// Files in memory, by normalized path.
struct Memory(HashMap<&'static str, Vec<u8>>);

impl FileSource for Memory {
    type Reader = Cursor<Vec<u8>>;

    async fn open(&self, path: &NormalizedPath) -> io::Result<Option<File<Self::Reader>>> {
        Ok(self.0.get(path.as_str()).map(|bytes| File {
            size: bytes.len() as u64,
            reader: Cursor::new(bytes.clone()),
        }))
    }
}

/// `len` bytes that differ from one block to the next.
fn content(len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| (at ^ (at >> 8) ^ (at >> 16)) as u8)
        .collect()
}

async fn start<S: FileSource>(source: S) -> SocketAddr {
    start_recorded(source, Retransmit::default()).await.0
}

async fn start_recorded<S: FileSource>(
    source: S,
    retransmit: Retransmit,
) -> (SocketAddr, Records, JoinHandle<io::Result<()>>) {
    let (sender, records) = unbounded_channel();
    let sink = move |record| {
        // A test that reads no record drops the receiver.
        let _ = sender.send(record);
    };
    let server = Server::bind_port(&[Ipv4Addr::LOCALHOST], 0, source, retransmit, sink)
        .await
        .expect("the server binds a free port");
    let address = server.listeners[0].local_addr().unwrap();
    let running = tokio::spawn(server.run());
    (address, Records(records), running)
}

/// The records that a server's sink took.
struct Records(UnboundedReceiver<Record>);

impl Records {
    async fn next(&mut self) -> Record {
        timeout(PACKET_WAIT, self.0.recv())
            .await
            .expect("a transfer ends")
            .expect("the server runs")
    }

    fn expect_none(&mut self) {
        assert!(self.0.try_recv().is_err(), "a transfer ended");
    }
}

async fn serve(path: &'static str, bytes: Vec<u8>) -> SocketAddr {
    start(Memory(HashMap::from([(path, bytes)]))).await
}

#[derive(Debug, PartialEq, Eq)]
enum Packet {
    Data(u16, Vec<u8>),
    Oack(Vec<(String, String)>),
    Error(u16),
}

struct Client {
    socket: UdpSocket,
    /// The address that the last packet came from.
    peer: SocketAddr,
}

impl Client {
    async fn request(
        server: SocketAddr,
        opcode: u16,
        path: &str,
        options: &[(&str, &str)],
    ) -> Self {
        let client = Self {
            socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap(),
            peer: server,
        };
        client.ask(server, opcode, path, options).await;
        client
    }

    /// Sends a request from the client's port.
    async fn ask(&self, server: SocketAddr, opcode: u16, path: &str, options: &[(&str, &str)]) {
        let mut request = opcode.to_be_bytes().to_vec();
        for field in [path, "octet"]
            .into_iter()
            .chain(options.iter().flat_map(|(name, value)| [*name, *value]))
        {
            request.extend(field.as_bytes());
            request.push(0);
        }
        self.socket.send_to(&request, server).await.unwrap();
    }

    async fn read(server: SocketAddr, path: &str, options: &[(&str, &str)]) -> Self {
        Self::request(server, RRQ, path, options).await
    }

    async fn receive(&mut self) -> Packet {
        let mut buffer = vec![0; RECEIVE_BUFFER];
        let (len, peer) = timeout(PACKET_WAIT, self.socket.recv_from(&mut buffer))
            .await
            .expect("the server sends a packet")
            .unwrap();
        self.peer = peer;
        let second = u16::from_be_bytes([buffer[2], buffer[3]]);
        match u16::from_be_bytes([buffer[0], buffer[1]]) {
            3 => Packet::Data(second, buffer[4..len].to_vec()),
            5 => Packet::Error(second),
            6 => {
                assert_eq!(buffer[len - 1], 0);
                let fields: Vec<_> = buffer[2..len - 1]
                    .split(|byte| *byte == 0)
                    .map(|field| String::from_utf8(field.to_vec()).unwrap())
                    .collect();
                Packet::Oack(
                    fields
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|[name, value]| (name.clone(), value.clone()))
                        .collect(),
                )
            }
            opcode => panic!("the server sent opcode {opcode}"),
        }
    }

    async fn ack(&self, block: u16) {
        let packet = [4_u16.to_be_bytes(), block.to_be_bytes()].concat();
        self.socket.send_to(&packet, self.peer).await.unwrap();
    }

    async fn error(&self, code: u8) {
        let packet = [&[0, 5, 0, code], b"stop\0".as_slice()].concat();
        self.socket.send_to(&packet, self.peer).await.unwrap();
    }

    async fn expect_silence(&self) {
        let mut buffer = vec![0; RECEIVE_BUFFER];
        let received = timeout(SILENCE, self.socket.recv_from(&mut buffer)).await;
        // On Windows, a packet to a closed socket can come back as an error.
        assert!(
            !matches!(received, Ok(Ok(_))),
            "the server sent another packet"
        );
    }

    async fn expect_blocks(&mut self, blocks: std::ops::RangeInclusive<u16>, blksize: usize) {
        for expected in blocks {
            match self.receive().await {
                Packet::Data(block, bytes) => {
                    assert_eq!((block, bytes.len()), (expected, blksize));
                }
                other => panic!("block {expected}: {other:?}"),
            }
        }
    }

    /// Receives DATA to the end of the file, with an ACK for the last block
    /// of each window. Gives the file and the length of its last block.
    async fn download(&mut self, blksize: usize, windowsize: u64) -> (Vec<u8>, usize) {
        let mut file = Vec::new();
        let mut index: u64 = 0;
        loop {
            index += 1;
            let Packet::Data(block, bytes) = self.receive().await else {
                panic!("block {index} is no DATA");
            };
            assert_eq!(block, (index % 65536) as u16);
            assert!(bytes.len() <= blksize);
            file.extend(&bytes);
            let last = bytes.len() < blksize;
            if last || index.is_multiple_of(windowsize) {
                self.ack(block).await;
            }
            if last {
                return (file, bytes.len());
            }
        }
    }
}

fn oack(options: &[(&str, &str)]) -> Packet {
    Packet::Oack(
        options
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    )
}

#[tokio::test]
async fn a_request_without_options_gets_512_byte_blocks_and_no_oack() {
    let file = content(3 * 512 + 100);
    let server = serve(r"boot\uefi.bcd", file.clone()).await;
    let mut client = Client::read(server, r"boot\uefi.bcd", &[]).await;
    // `download` accepts only DATA, and block 1 is the first packet.
    assert_eq!(client.download(512, 1).await, (file, 100));
}

#[tokio::test]
async fn sizes_above_the_limits_are_clamped_before_the_oack() {
    let file = content(3 * 32768 + 7);
    let server = serve("boot.wim", file.clone()).await;
    let mut client = Client::read(
        server,
        "boot.wim",
        &[("tsize", "0"), ("blksize", "65464"), ("windowsize", "64")],
    )
    .await;
    assert_eq!(
        client.receive().await,
        oack(&[
            ("tsize", &file.len().to_string()),
            ("blksize", "32768"),
            ("windowsize", "32"),
        ])
    );
    client.ack(0).await;
    // The whole file fits in one window.
    assert_eq!(client.download(32768, 32).await, (file, 7));
}

#[tokio::test]
async fn a_clamped_window_holds_32_blocks() {
    let server = serve("boot.wim", content(40 * 512)).await;
    let mut client = Client::read(server, "boot.wim", &[("windowsize", "65535")]).await;
    assert_eq!(client.receive().await, oack(&[("windowsize", "32")]));
    client.ack(0).await;
    client.expect_blocks(1..=32, 512).await;
    client.expect_silence().await;
    client.ack(32).await;
    client.expect_blocks(33..=40, 512).await;
    client.expect_blocks(41..=41, 0).await;
}

#[tokio::test]
async fn a_window_of_1_waits_for_each_ack() {
    let file = content(2 * 1456 + 1);
    let server = serve("boot.sdi", file.clone()).await;
    let mut client = Client::read(
        server,
        "boot.sdi",
        &[("blksize", "1456"), ("windowsize", "1")],
    )
    .await;
    assert_eq!(
        client.receive().await,
        oack(&[("blksize", "1456"), ("windowsize", "1")])
    );
    client.expect_silence().await;
    client.ack(0).await;
    client.expect_blocks(1..=1, 1456).await;
    client.expect_silence().await;
    // A repeated ACK gets no second copy of the block.
    client.ack(0).await;
    client.expect_silence().await;
    client.ack(1).await;
    client.expect_blocks(2..=2, 1456).await;
    client.ack(2).await;
    client.expect_blocks(3..=3, 1).await;
}

#[tokio::test]
async fn after_an_ack_inside_the_window_the_server_sends_from_the_next_block() {
    let file = content(20 * 512);
    let server = serve("boot.wim", file.clone()).await;
    let mut client = Client::read(server, "boot.wim", &[("windowsize", "8")]).await;
    client.receive().await;
    client.ack(0).await;
    client.expect_blocks(1..=8, 512).await;
    client.ack(3).await;
    for expected in 4..=11_u16 {
        let start = usize::from(expected - 1) * 512;
        assert_eq!(
            client.receive().await,
            Packet::Data(expected, file[start..start + 512].to_vec())
        );
    }
    client.expect_silence().await;
    // An ACK from before the window, and one for a block not sent yet.
    client.ack(2).await;
    client.ack(12).await;
    client.expect_silence().await;
}

#[tokio::test]
async fn a_repeated_ack_gets_the_window_again_once() {
    let server = serve("boot.wim", content(20 * 512)).await;
    let mut client = Client::read(server, "boot.wim", &[("windowsize", "4")]).await;
    client.receive().await;
    client.ack(0).await;
    client.expect_blocks(1..=4, 512).await;
    client.ack(4).await;
    client.expect_blocks(5..=8, 512).await;
    // The client lost block 5.
    client.ack(4).await;
    client.expect_blocks(5..=8, 512).await;
    client.ack(4).await;
    client.expect_silence().await;
    client.ack(8).await;
    client.expect_blocks(9..=12, 512).await;
    // The second copy of blocks 5 to 8 can cause this repeat.
    client.ack(8).await;
    client.expect_silence().await;
    client.ack(12).await;
    client.expect_blocks(13..=16, 512).await;
    client.ack(12).await;
    client.expect_blocks(13..=16, 512).await;
}

#[tokio::test]
async fn a_missing_file_gets_error_1() {
    let server = serve("boot.wim", content(10)).await;
    for options in [&[][..], &[("tsize", "0")]] {
        let mut client = Client::read(server, r"\boot\x64\boot.stl", options).await;
        assert_eq!(client.receive().await, Packet::Error(1));
        assert_ne!(client.peer, server);
        assert_eq!(client.peer.ip(), server.ip());
    }
}

#[tokio::test]
async fn a_write_request_gets_an_error_and_stores_nothing() {
    let file = content(100);
    let server = serve("boot.wim", file.clone()).await;
    for path in ["boot.wim", "new.wim"] {
        let mut client = Client::request(server, WRQ, path, &[]).await;
        assert_eq!(client.receive().await, Packet::Error(2));
        let block = [&[0, 3, 0, 1], b"data".as_slice()].concat();
        client.socket.send_to(&block, client.peer).await.unwrap();
    }
    let mut client = Client::read(server, "boot.wim", &[]).await;
    assert_eq!(client.download(512, 1).await, (file, 100));
    let mut client = Client::read(server, "new.wim", &[]).await;
    assert_eq!(client.receive().await, Packet::Error(1));
}

#[tokio::test]
async fn block_0_follows_block_65535() {
    let file = content(66_000 * 8 + 3);
    let server = serve("boot.wim", file.clone()).await;
    let mut client = Client::read(
        server,
        "boot.wim",
        &[("blksize", "8"), ("windowsize", "32")],
    )
    .await;
    client.receive().await;
    client.ack(0).await;
    // `download` checks each block number.
    let (received, last) = client.download(8, 32).await;
    assert!(received == file, "the file arrives whole");
    assert_eq!(last, 3);
}

#[tokio::test]
async fn a_file_of_whole_blocks_ends_with_an_empty_block() {
    for blocks in [0, 1, 4] {
        let file = content(blocks * 512);
        let server = serve("boot.sdi", file.clone()).await;
        let mut client = Client::read(server, "boot.sdi", &[]).await;
        assert_eq!(client.download(512, 1).await, (file, 0));
        client.expect_silence().await;
    }
}

#[tokio::test]
async fn each_path_form_finds_the_file() {
    let file = content(10);
    let server = serve(r"boot\x64\bootmgfw.efi", file.clone()).await;
    for path in [
        r"boot\x64\bootmgfw.efi",
        r"\boot\x64\bootmgfw.efi",
        "boot/x64/bootmgfw.efi",
        "/boot/x64/bootmgfw.efi",
        r"\Boot\X64/BOOTMGFW.EFI",
    ] {
        let mut client = Client::read(server, path, &[]).await;
        assert_eq!(client.download(512, 1).await, (file.clone(), 10), "{path}");
    }
    for path in [
        r"..\boot.wim",
        r"boot\..\boot\x64\bootmgfw.efi",
        "boot/../boot/x64/bootmgfw.efi",
        r"C:\boot\x64\bootmgfw.efi",
        r"boot\x64\bootmgfw.efi:stream",
    ] {
        let mut client = Client::read(server, path, &[]).await;
        assert_eq!(client.receive().await, Packet::Error(2), "{path}");
    }
}

#[tokio::test]
async fn an_option_that_the_server_cannot_grant_gets_error_8() {
    let server = serve("boot.wim", content(10)).await;
    for option in [
        ("blksize", "7"),
        ("blksize", ""),
        ("blksize", "+512"),
        ("windowsize", "0"),
        ("windowsize", "-1"),
    ] {
        let mut client = Client::read(server, "boot.wim", &[option]).await;
        assert_eq!(client.receive().await, Packet::Error(8), "{option:?}");
    }
    // A number that fits no integer type is still above the limit.
    let long = "9".repeat(100);
    let mut client = Client::read(server, "boot.wim", &[("BlkSize", &long)]).await;
    assert_eq!(client.receive().await, oack(&[("BlkSize", "32768")]));
    // The server leaves out what it does not know.
    let mut client = Client::read(server, "boot.wim", &[("timeout", "5")]).await;
    client.expect_blocks(1..=1, 10).await;
}

#[tokio::test]
async fn a_datagram_that_is_no_request_gets_error_4_and_an_error_gets_nothing() {
    let server = serve("boot.wim", content(10)).await;
    for datagram in [
        &b""[..],
        b"\0",
        b"\0\x04\0\x01",
        b"\0\x09",
        b"\0\x01",
        b"\0\x01boot.wim\0",
        b"\0\x01boot.wim\0octet",
        b"\0\x01boot.wim\0octet\0tsize\0",
    ] {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        socket.send_to(datagram, server).await.unwrap();
        let mut client = Client {
            socket,
            peer: server,
        };
        assert_eq!(client.receive().await, Packet::Error(4), "{datagram:?}");
        client
            .socket
            .send_to(b"\0\x05\0\0stop\0", server)
            .await
            .unwrap();
        client.expect_silence().await;
    }
}

#[tokio::test]
async fn a_client_error_ends_the_transfer() {
    let server = serve("boot.wim", content(10 * 512)).await;
    for options in [&[("tsize", "0")][..], &[]] {
        let mut client = Client::read(server, "boot.wim", options).await;
        client.receive().await;
        client
            .socket
            .send_to(b"\0\x05\0\0TFTP Aborted\0", client.peer)
            .await
            .unwrap();
        client.ack(0).await;
        client.ack(1).await;
        client.expect_silence().await;
    }
}

#[tokio::test]
async fn transfers_run_at_once_from_their_own_sockets() {
    let file = content(20 * 512 + 1);
    let server = serve("boot.wim", file.clone()).await;
    let mut clients = Vec::new();
    for _ in 0..50 {
        let mut client = Client::read(server, "boot.wim", &[("tsize", "0")]).await;
        client.receive().await;
        clients.push(client);
    }
    let mut ports: Vec<_> = clients.iter().map(|client| client.peer.port()).collect();
    ports.push(server.port());
    ports.sort_unstable();
    ports.dedup();
    assert_eq!(ports.len(), 51);
    // The last client to ask is the first to finish.
    for client in clients.iter_mut().rev() {
        client.ack(0).await;
        assert_eq!(client.download(512, 1).await, (file.clone(), 1));
    }
}

#[tokio::test]
async fn the_server_listens_on_each_address() {
    let file = content(10);
    let source = Memory(HashMap::from([("boot.wim", file.clone())]));
    // Linux and Windows both answer on all of 127.0.0.0/8.
    let addresses = [Ipv4Addr::LOCALHOST, Ipv4Addr::new(127, 0, 0, 2)];
    let server = Server::bind_port(&addresses, 0, source, Retransmit::default(), drop)
        .await
        .unwrap();
    let listening: Vec<_> = server
        .listeners
        .iter()
        .map(|listener| listener.local_addr().unwrap())
        .collect();
    tokio::spawn(server.run());
    assert_eq!(listening.len(), 2);
    for (address, listener) in addresses.into_iter().zip(listening) {
        assert_eq!(listener.ip(), address);
        let mut client = Client::read(listener, "boot.wim", &[]).await;
        assert_eq!(client.download(512, 1).await, (file.clone(), 10));
        assert_eq!(client.peer.ip(), address);
    }
}

/// One file on disk, at the path `boot.wim`.
struct Disk(PathBuf);

impl FileSource for Disk {
    type Reader = tokio::fs::File;

    async fn open(&self, path: &NormalizedPath) -> io::Result<Option<File<Self::Reader>>> {
        assert_eq!(path.as_str(), "boot.wim");
        let reader = tokio::fs::File::open(&self.0).await?;
        let size = reader.metadata().await?.len();
        Ok(Some(File { reader, size }))
    }
}

#[tokio::test]
async fn tsize_of_a_file_over_4_gib_is_right() {
    const SIZE: u64 = (4 << 30) + 12_345;
    let path = std::env::temp_dir().join(format!("deployarr-pxe-tsize-{}", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    // On NTFS, a file is sparse only when it is marked so.
    #[cfg(windows)]
    assert!(
        std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    file.set_len(SIZE).unwrap();
    let server = start(Disk(path.clone())).await;
    let mut client = Client::read(server, "boot.wim", &[("tsize", "0")]).await;
    let answer = client.receive().await;
    client.ack(0).await;
    let first = client.receive().await;
    drop(file);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(answer, oack(&[("tsize", &SIZE.to_string())]));
    assert_eq!(first, Packet::Data(1, vec![0; 512]));
}

/// A file whose source fails to open it, or that ends before its size.
struct Broken {
    opens: bool,
}

impl FileSource for Broken {
    type Reader = Cursor<Vec<u8>>;

    async fn open(&self, _: &NormalizedPath) -> io::Result<Option<File<Self::Reader>>> {
        if !self.opens {
            return Err(io::Error::other("the disk failed"));
        }
        Ok(Some(File {
            reader: Cursor::new(content(10)),
            size: 20,
        }))
    }
}

#[tokio::test]
async fn a_file_that_cannot_be_read_gets_error_0() {
    for opens in [false, true] {
        let server = start(Broken { opens }).await;
        let mut client = Client::read(server, "boot.wim", &[]).await;
        assert_eq!(client.receive().await, Packet::Error(0));
    }
}

const TIMER: Duration = Duration::from_secs(5);
const MOMENT: Duration = Duration::from_millis(10);

/// The test's clock stands still while this lives, and only
/// [`tokio::time::advance`] moves it.
///
/// A paused clock on its own jumps to the next timer whenever every task
/// waits, so it could pass a packet that is still on its way. The clock never
/// does that while a blocking task runs. After a minute of real time the task
/// ends, so a packet that never comes fails the test and does not hang it.
struct StoppedClock(#[expect(dead_code, reason = "its drop ends the task")] blocking::Sender<()>);

fn stop_clock() -> StoppedClock {
    tokio::time::pause();
    let (sender, receiver) = blocking::channel();
    spawn_blocking(move || receiver.recv_timeout(Duration::from_secs(60)));
    StoppedClock(sender)
}

/// Shows that no packet waits for `client`. The wait is in real time, so it
/// works while the clock stands still.
async fn expect_no_packet(client: &Client) {
    spawn_blocking(|| std::thread::sleep(Duration::from_millis(50)))
        .await
        .unwrap();
    let mut buffer = vec![0; RECEIVE_BUFFER];
    let received = client.socket.try_recv_from(&mut buffer);
    assert!(received.is_err(), "the server sent another packet");
}

/// Goes to the moment before the timer runs out, then past it.
async fn pass_timer(client: &Client, timer: Duration) {
    advance(timer - MOMENT).await;
    expect_no_packet(client).await;
    advance(2 * MOMENT).await;
}

fn memory(files: &[(&'static str, usize)]) -> Memory {
    Memory(
        files
            .iter()
            .map(|(path, len)| (*path, content(*len)))
            .collect(),
    )
}

#[tokio::test]
async fn the_server_sends_the_window_again_on_each_retry_and_then_ends_the_transfer() {
    let _clock = stop_clock();
    let shorter = Retransmit {
        timeout: Duration::from_secs(2),
        retries: 3,
    };
    for (retransmit, timer, retries) in [
        (Retransmit::default(), TIMER, 5),
        (shorter, shorter.timeout, 3),
    ] {
        let (server, mut records, _) =
            start_recorded(memory(&[("boot.wim", 20 * 512)]), retransmit).await;
        let mut client = Client::read(server, "boot.wim", &[("windowsize", "4")]).await;
        client.receive().await;
        advance(Duration::from_secs(1)).await;
        client.ack(0).await;
        client.expect_blocks(1..=4, 512).await;
        for _ in 0..retries {
            pass_timer(&client, timer).await;
            client.expect_blocks(1..=4, 512).await;
        }
        records.expect_none();
        pass_timer(&client, timer).await;
        assert_eq!(
            records.next().await,
            Record {
                client: client.socket.local_addr().unwrap(),
                file: NormalizedPath::new("boot.wim").unwrap(),
                size: 20 * 512,
                blksize: 512,
                windowsize: 4,
                bytes_acked: 0,
                retransmits: u64::from(retransmit.retries) * 4,
                time_to_last_ack: Some(Duration::from_secs(1)),
                outcome: Outcome::Failed(Failure::Timeout),
            }
        );
        expect_no_packet(&client).await;
    }
}

#[tokio::test]
async fn the_server_sends_the_oack_again_on_each_retry() {
    let _clock = stop_clock();
    // An empty file is no complete transfer before the client answers.
    for len in [0, 512] {
        let (server, mut records, _) =
            start_recorded(memory(&[("boot.wim", len)]), Retransmit::default()).await;
        let mut client = Client::read(server, "boot.wim", &[("tsize", "0")]).await;
        let first = client.receive().await;
        for _ in 0..5 {
            pass_timer(&client, TIMER).await;
            assert_eq!(client.receive().await, first);
        }
        pass_timer(&client, TIMER).await;
        let record = records.next().await;
        assert_eq!(record.outcome, Outcome::Failed(Failure::Timeout));
        assert_eq!((record.retransmits, record.bytes_acked), (5, 0));
        assert_eq!(record.time_to_last_ack, None);
    }
}

#[tokio::test]
async fn a_new_ack_gives_back_every_retry_and_a_stray_packet_moves_no_timer() {
    let _clock = stop_clock();
    let (server, mut records, _) =
        start_recorded(memory(&[("boot.wim", 2 * 512 + 9)]), Retransmit::default()).await;
    let mut client = Client::read(server, "boot.wim", &[("blksize", "512")]).await;
    client.receive().await;
    let lengths = [512, 512, 9];
    for (block, len) in (1..).zip(lengths) {
        client.ack(block - 1).await;
        client.expect_blocks(block..=block, len).await;
        for _ in 0..5 {
            advance(TIMER / 2).await;
            // A repeated ACK is a stray packet with a window of 1.
            client.ack(block - 1).await;
            pass_timer(&client, TIMER / 2).await;
            client.expect_blocks(block..=block, len).await;
        }
    }
    client.ack(3).await;
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Complete);
    assert_eq!((record.retransmits, record.bytes_acked), (15, 2 * 512 + 9));
}

#[tokio::test]
async fn a_request_sent_again_starts_no_second_transfer() {
    let source = memory(&[("boot.wim", 1000), ("boot.sdi", 10)]);
    let (server, mut records, _) = start_recorded(source, Retransmit::default()).await;
    let mut client = Client::read(server, r"\boot.wim", &[]).await;
    client.expect_blocks(1..=1, 512).await;
    let transfer = client.peer;
    // The same file has more than one spelling.
    for path in [r"\boot.wim", "/BOOT.WIM"] {
        client.ask(server, RRQ, path, &[]).await;
        client.expect_silence().await;
    }
    client.ack(1).await;
    client.expect_blocks(2..=2, 488).await;
    assert_eq!(client.peer, transfer);

    // Another file, and another port, are transfers of their own.
    client.ask(server, RRQ, "boot.sdi", &[]).await;
    client.expect_blocks(1..=1, 10).await;
    client.ack(1).await;
    assert_eq!(records.next().await.file.as_str(), "boot.sdi");
    let mut other = Client::read(server, "boot.wim", &[]).await;
    other.expect_blocks(1..=1, 512).await;
    records.expect_none();

    client.peer = transfer;
    client.ack(2).await;
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Complete);
    assert_eq!((record.retransmits, record.bytes_acked), (0, 1000));

    // The session is over, so the same request starts a new transfer.
    client.ask(server, RRQ, "boot.wim", &[]).await;
    client.expect_blocks(1..=1, 512).await;
    assert_ne!(client.peer, transfer);
}

#[tokio::test]
async fn a_client_error_after_the_tsize_oack_ends_a_size_probe() {
    let (server, mut records, _) =
        start_recorded(memory(&[("boot.wim", 5000)]), Retransmit::default()).await;
    // The boot managers send ERROR 0, and OVMF sends ERROR 8.
    for (code, options) in [
        (0, &[("tsize", "0")][..]),
        (
            8,
            &[("tsize", "0"), ("blksize", "1468"), ("windowsize", "4")],
        ),
    ] {
        let mut client = Client::read(server, "boot.wim", options).await;
        client.receive().await;
        client.error(code).await;
        let record = records.next().await;
        assert_eq!(record.outcome, Outcome::SizeProbe, "ERROR {code}");
        assert_eq!((record.size, record.bytes_acked), (5000, 0));
        assert_eq!(record.time_to_last_ack, None);
    }
}

#[tokio::test]
async fn any_other_client_error_fails_the_transfer() {
    let (server, mut records, _) =
        start_recorded(memory(&[("boot.wim", 5000)]), Retransmit::default()).await;
    // Without `tsize`, the OACK tells no size.
    let mut client = Client::read(server, "boot.wim", &[("blksize", "1456")]).await;
    client.receive().await;
    client.error(0).await;
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Failed(Failure::ClientError));

    // The client answered the OACK with an ACK.
    let mut client = Client::read(server, "boot.wim", &[("tsize", "0")]).await;
    client.receive().await;
    client.ack(0).await;
    client.receive().await;
    client.error(0).await;
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Failed(Failure::ClientError));
}

#[tokio::test]
async fn an_empty_last_block_with_an_ack_ends_the_transfer_at_once() {
    let (server, mut records, _) =
        start_recorded(memory(&[("boot.sdi", 4 * 512)]), Retransmit::default()).await;
    let mut client = Client::read(server, "boot.sdi", &[("tsize", "0")]).await;
    client.receive().await;
    client.ack(0).await;
    assert_eq!(client.download(512, 1).await, (content(4 * 512), 0));
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Complete);
    assert_eq!((record.retransmits, record.bytes_acked), (0, 4 * 512));
}

#[tokio::test]
async fn an_empty_last_block_without_an_ack_fails_only_a_client_that_did_not_ask_for_tsize() {
    let _clock = stop_clock();
    let complete = Outcome::Complete;
    let timeout = Outcome::Failed(Failure::Timeout);
    for (option, blocks, outcome) in [
        ("tsize", 4, complete),
        ("tsize", 0, complete),
        ("blksize", 4, timeout),
    ] {
        let size = blocks * 512;
        let (server, mut records, _) =
            start_recorded(memory(&[("boot.sdi", size)]), Retransmit::default()).await;
        let mut client = Client::read(server, "boot.sdi", &[(option, "512")]).await;
        client.receive().await;
        client.ack(0).await;
        for block in 1..=blocks as u16 {
            client.expect_blocks(block..=block, 512).await;
            client.ack(block).await;
        }
        let empty = blocks as u16 + 1;
        client.expect_blocks(empty..=empty, 0).await;
        for _ in 0..5 {
            pass_timer(&client, TIMER).await;
            client.expect_blocks(empty..=empty, 0).await;
        }
        records.expect_none();
        pass_timer(&client, TIMER).await;
        let record = records.next().await;
        assert_eq!(record.outcome, outcome, "{option}, {blocks} blocks");
        assert_eq!((record.retransmits, record.bytes_acked), (5, size as u64));
        // The time leaves out the resends.
        assert_eq!(record.time_to_last_ack, Some(Duration::ZERO));
    }
}

/// On Windows, a packet to the closed port comes back as an error on the
/// socket that sent it. Linux reports one too.
#[tokio::test]
async fn a_client_that_goes_away_ends_only_its_own_transfer() {
    let _clock = stop_clock();
    let (server, mut records, _) =
        start_recorded(memory(&[("boot.wim", 20 * 512)]), Retransmit::default()).await;
    let mut gone = Client::read(server, "boot.wim", &[("tsize", "0"), ("windowsize", "4")]).await;
    gone.receive().await;
    gone.ack(0).await;
    gone.expect_blocks(1..=4, 512).await;
    let mut stays = Client::read(server, "boot.wim", &[]).await;
    let address = gone.socket.local_addr().unwrap();
    gone.ack(4).await;
    gone.expect_blocks(5..=8, 512).await;
    drop(gone);

    // Each step is shorter than the timer, so only the lost client's timer
    // runs out: 6 times, each at every second step.
    for block in 1..=12 {
        records.expect_none();
        stays.expect_blocks(block..=block, 512).await;
        advance(Duration::from_secs(3)).await;
        stays.ack(block).await;
    }
    let record = records.next().await;
    assert_eq!(record.client, address);
    assert_eq!(record.outcome, Outcome::Failed(Failure::Timeout));
    assert_eq!((record.retransmits, record.bytes_acked), (5 * 4, 4 * 512));

    let mut new = Client::read(server, "boot.wim", &[]).await;
    assert_eq!(new.download(512, 1).await, (content(20 * 512), 0));
    assert_eq!(records.next().await.outcome, Outcome::Complete);
    for block in 13..=20 {
        stays.expect_blocks(block..=block, 512).await;
        stays.ack(block).await;
    }
    stays.expect_blocks(21..=21, 0).await;
    stays.ack(21).await;
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Complete);
    assert_eq!(record.retransmits, 0);
}

/// Only root can send an ICMP message, so the test causes an error of the
/// system's own. A socket without a peer cannot send.
#[tokio::test]
async fn an_error_on_a_transfers_socket_counts_as_a_lost_packet() {
    let _clock = stop_clock();
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mut client = Client {
        peer: socket.local_addr().unwrap(),
        socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap(),
    };
    let address = client.socket.local_addr().unwrap();
    let file = File {
        reader: Cursor::new(content(10)),
        size: 10,
    };
    let options = [("tsize".to_owned(), "0".to_owned())];
    let negotiated = packet::negotiate(&options, file.size).unwrap();
    let session = Arc::new(Sessions::default())
        .claim(address, NormalizedPath::new("boot.sdi").unwrap())
        .unwrap();
    let (sender, records) = unbounded_channel();
    let mut records = Records(records);
    let sink = Arc::new(move |record| sender.send(record).unwrap());
    let recorder = Recorder::new(session, sink, Instant::now(), file.size, &negotiated);

    let retransmit = Retransmit::default();
    let transfer = transfer::send(&socket, file, &negotiated, retransmit, recorder);
    let download = async {
        expect_no_packet(&client).await;
        socket.connect(address).await.unwrap();
        advance(TIMER + MOMENT).await;
        client.receive().await;
        client.ack(0).await;
        client.expect_blocks(1..=1, 10).await;
        client.ack(1).await;
    };
    tokio::join!(transfer, download);
    let record = records.next().await;
    assert_eq!(record.outcome, Outcome::Complete);
    assert_eq!((record.retransmits, record.bytes_acked), (1, 10));
}

#[tokio::test(flavor = "multi_thread")]
async fn fifty_clients_download_at_once_and_each_gets_its_whole_file() {
    let file = content(200 * 1456 + 5);
    let source = Memory(HashMap::from([("boot.wim", file.clone())]));
    let (server, mut records, _) = start_recorded(source, Retransmit::default()).await;
    let started = Arc::new(tokio::sync::Barrier::new(50));
    let mut downloads = JoinSet::new();
    for _ in 0..50 {
        let started = Arc::clone(&started);
        downloads.spawn(async move {
            let options = [("tsize", "0"), ("blksize", "1456"), ("windowsize", "8")];
            let mut client = Client::read(server, "boot.wim", &options).await;
            client.receive().await;
            // Every transfer runs before the first one goes on.
            started.wait().await;
            client.ack(0).await;
            client.download(1456, 8).await
        });
    }
    while let Some(downloaded) = downloads.join_next().await {
        let (received, last) = downloaded.unwrap();
        assert!(received == file, "the file arrives whole");
        assert_eq!(last, 5);
    }
    for _ in 0..50 {
        let record = records.next().await;
        assert_eq!(record.outcome, Outcome::Complete);
        assert_eq!(record.bytes_acked, file.len() as u64);
    }
}

#[tokio::test]
async fn a_read_failure_and_a_stop_leave_a_record_and_a_refusal_leaves_none() {
    let (server, mut records, _) =
        start_recorded(Broken { opens: true }, Retransmit::default()).await;
    Client::read(server, "boot.wim", &[]).await.receive().await;
    assert_eq!(
        records.next().await.outcome,
        Outcome::Failed(Failure::Read(io::ErrorKind::UnexpectedEof))
    );

    let (server, mut records, running) =
        start_recorded(memory(&[("boot.wim", 1000)]), Retransmit::default()).await;
    let mut missing = Client::read(server, "none.wim", &[]).await;
    assert_eq!(missing.receive().await, Packet::Error(1));
    let mut client = Client::read(server, "boot.wim", &[]).await;
    client.receive().await;
    running.abort();
    let record = records.next().await;
    assert_eq!(record.file.as_str(), "boot.wim");
    assert_eq!(record.outcome, Outcome::Failed(Failure::Stopped));
}

/// A log writer that keeps the text.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn each_transfer_writes_its_record_to_the_log() {
    let _clock = stop_clock();
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // The test runs on one thread, so the subscriber sees the server's tasks.
    let _guard = tracing::subscriber::set_default(subscriber);
    let (server, mut records, _) =
        start_recorded(memory(&[(r"boot\boot.sdi", 600)]), Retransmit::default()).await;
    let options = [("tsize", "0"), ("windowsize", "2")];
    let mut client = Client::read(server, "/boot/boot.sdi", &options).await;
    client.receive().await;
    client.ack(0).await;
    client.expect_blocks(1..=1, 512).await;
    client.expect_blocks(2..=2, 88).await;
    advance(Duration::from_millis(1500)).await;
    client.ack(2).await;
    records.next().await;
    let mut probe = Client::read(server, "/boot/boot.sdi", &options).await;
    probe.receive().await;
    probe.error(0).await;
    records.next().await;

    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    let fields = |client: &Client, rest: &str| {
        let address = client.socket.local_addr().unwrap();
        format!(
            r#"client={address} file="boot\\boot.sdi" size=600 blksize=512 windowsize=2 {rest}"#
        )
    };
    let complete = "bytes_acked=600 retransmits=0 seconds=1.5 outcome=complete";
    assert!(lines[0].ends_with(&fields(&client, complete)), "{text}");
    let probed = "bytes_acked=0 retransmits=0 outcome=size-probe";
    assert!(lines[1].ends_with(&fields(&probe, probed)), "{text}");
}

#[test]
fn each_outcome_has_the_name_that_the_docs_give() {
    let eof = io::ErrorKind::UnexpectedEof;
    for (outcome, name) in [
        (Outcome::Complete, "complete"),
        (Outcome::SizeProbe, "size-probe"),
        (Outcome::Failed(Failure::Timeout), "timeout"),
        (Outcome::Failed(Failure::ClientError), "client-error"),
        (
            Outcome::Failed(Failure::Read(eof)),
            "read-error (unexpected end of file)",
        ),
        (Outcome::Failed(Failure::Stopped), "stopped"),
    ] {
        assert_eq!(outcome.to_string(), name);
    }
}

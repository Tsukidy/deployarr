//! A test client reads files from the server over loopback.

use std::collections::HashMap;
use std::io::Cursor;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use tokio::time::timeout;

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
    let server = Server::bind_port(&[Ipv4Addr::LOCALHOST], 0, source)
        .await
        .expect("the server binds a free port");
    let address = server.listeners[0].local_addr().unwrap();
    tokio::spawn(server.run());
    address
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
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut request = opcode.to_be_bytes().to_vec();
        for field in [path, "octet"]
            .into_iter()
            .chain(options.iter().flat_map(|(name, value)| [*name, *value]))
        {
            request.extend(field.as_bytes());
            request.push(0);
        }
        socket.send_to(&request, server).await.unwrap();
        Self {
            socket,
            peer: server,
        }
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
    let server = Server::bind_port(&addresses, 0, source).await.unwrap();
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

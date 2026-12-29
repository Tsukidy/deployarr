//! The "hello" component. The host in `host/` calls each export with a new instance.

use std::fmt::Debug;
use std::net::{TcpStream, ToSocketAddrs};

wit_bindgen::generate!({ world: "spike", path: "../wit" });

use deployarr::spike::clocks::Reading;
use deployarr::spike::sql;

struct Guest;
export!(Guest);

/// Reads the WASI interfaces themselves, because `std::time::Instant` hides its number.
fn reading() -> Reading {
    let wall = wasip2::clocks::wall_clock::now();
    Reading {
        wall_seconds: wall.seconds,
        wall_nanoseconds: wall.nanoseconds,
        monotonic: wasip2::clocks::monotonic_clock::now(),
        random: wasip2::random::random::get_random_bytes(32),
    }
}

fn outcome<T, E: Debug>(what: &str, result: Result<T, E>) -> String {
    match result {
        Ok(_) => format!("allowed: {what}"),
        Err(e) => format!("refused: {what}: {e:?}"),
    }
}

impl exports::deployarr::spike::pure_calls::Guest for Guest {
    fn read() -> Reading {
        reading()
    }

    fn query() -> Result<u32, sql::Error> {
        sql::query(0)
    }
}

impl exports::deployarr::spike::granted_calls::Guest for Guest {
    fn hello(name: String) -> String {
        format!("hello, {name}")
    }

    fn read() -> Reading {
        reading()
    }

    fn query(block_ms: u32) -> Result<u32, sql::Error> {
        sql::query(block_ms)
    }

    fn spin() {
        loop {
            std::hint::black_box(());
        }
    }

    fn touch_and_abort(bytes: u32) {
        let mut memory = vec![0u8; bytes as usize];
        for byte in memory.iter_mut().step_by(4096) {
            *byte = 1;
        }
        std::hint::black_box(&memory);
        std::process::abort();
    }

    fn reach(file: String, folder: String, address: String) -> Vec<String> {
        vec![
            outcome("open a file", std::fs::File::open(file)),
            outcome("list a folder", std::fs::read_dir(folder)),
            outcome("connect to an address", TcpStream::connect(address)),
            outcome("resolve a name", "localhost:80".to_socket_addrs()),
            outcome(
                "read the environment",
                std::env::vars().next().ok_or("no variables"),
            ),
        ]
    }
}

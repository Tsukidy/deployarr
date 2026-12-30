//! Only the server's own user can read what `deployarr-server serve` writes,
//! also in a data folder that other users can enter.

#![cfg(unix)]

mod common;
mod serve;

use std::os::unix::fs::PermissionsExt;

use common::{TestDir, get_health};

#[test]
fn a_data_folder_that_others_can_enter_gives_them_no_right_on_the_server_s_files() {
    let dir = TestDir::create("file-modes");
    let config = dir.write_config("127.0.0.1:0");
    let data = config.with_file_name("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (_server, addr, _, _log) = serve::start(&config);

    let response = get_health(addr, dir.ca_cert()).expect("read the health route");
    assert!(response.ends_with("\r\n\r\nok"), "{response}");

    let mut modes: Vec<(String, String)> = std::fs::read_dir(&data)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
            (
                entry.file_name().into_string().unwrap(),
                format!("{mode:o}"),
            )
        })
        .collect();
    modes.sort();
    let expected = [
        ("content", "700"),
        ("deployarr.db", "600"),
        ("deployarr.db-shm", "600"),
        ("deployarr.db-wal", "600"),
        ("pki", "700"),
    ];
    assert_eq!(
        modes,
        expected.map(|(name, mode)| (name.to_owned(), mode.to_owned()))
    );
}

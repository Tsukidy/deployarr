//! The `ca-cert` command.

use std::path::PathBuf;
use std::process::Command;

fn test_dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "deployarr-server-ca-cert-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir(&path).unwrap();
    path
}

#[test]
fn ca_cert_prints_the_stored_ca_certificate() {
    let dir = test_dir();
    let config = dir.join("server.toml");
    std::fs::write(
        &config,
        "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n",
    )
    .unwrap();

    let run = || {
        let output = Command::new(env!("CARGO_BIN_EXE_deployarr-server"))
            .arg("--config")
            .arg(&config)
            .arg("ca-cert")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = run();
    let stored = std::fs::read_to_string(dir.join("data/pki/ca/cert.pem")).unwrap();
    assert_eq!(first, stored);
    assert!(first.starts_with("-----BEGIN CERTIFICATE-----"), "{first}");
    assert_eq!(run(), stored);

    std::fs::remove_dir_all(&dir).unwrap();
}

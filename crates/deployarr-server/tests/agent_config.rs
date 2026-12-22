//! The `agent-config` command.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use deployarr_core::agent_api::AgentConfig;

/// A new empty folder for one test. Dropping it deletes it.
struct TestDir(PathBuf);

impl TestDir {
    fn create(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "deployarr-server-{label}-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn agent_config(config: &Path, output: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_deployarr-server"))
        .arg("--config")
        .arg(config)
        .arg("agent-config")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn agent_config_writes_the_server_url_and_the_ca_certificate() {
    let dir = TestDir::create("agent-config");
    let config = dir.path().join("server.toml");
    std::fs::write(
        &config,
        "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\n\
         certificate_names = [\"deploy.example.lan\"]\n\
         server_url = \"https://deploy.example.lan:8443/\"\n",
    )
    .unwrap();
    let file = dir.path().join("deployarr-agent.toml");
    // A file there is replaced.
    std::fs::write(&file, "old").unwrap();

    let output = agent_config(&config, &file);

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = std::fs::read_to_string(&file).unwrap();
    let written: AgentConfig = toml::from_str(&text).unwrap();
    // The file holds the PEM with LF line ends, also on Windows, where the
    // CA's `cert.pem` has CRLF line ends.
    let ca = std::fs::read_to_string(dir.path().join("data/pki/ca/cert.pem"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        written,
        AgentConfig {
            server_url: "https://deploy.example.lan:8443".parse().unwrap(),
            ca_certificate: ca.parse().unwrap(),
        }
    );
    assert!(ca.starts_with("-----BEGIN CERTIFICATE-----"), "{ca}");
    // The PEM stays readable in the file, one line of it per line.
    assert!(text.contains("\n-----BEGIN CERTIFICATE-----\n"), "{text}");
    assert!(!dir.path().join("deployarr-agent.toml.new").exists());
}

#[test]
fn agent_config_needs_a_server_url() {
    let dir = TestDir::create("agent-config-no-url");
    let config = dir.path().join("server.toml");
    std::fs::write(
        &config,
        "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n",
    )
    .unwrap();
    let file = dir.path().join("deployarr-agent.toml");

    let output = agent_config(&config, &file);

    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("server_url"), "{error}");
    assert!(!file.exists());
}

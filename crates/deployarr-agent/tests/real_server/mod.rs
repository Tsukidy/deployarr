//! Runs the real `deployarr-server` on loopback, for the test that installs
//! the agent from it, and calls its admin API.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use deployarr_core::agent_api::AgentConfig;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::de::DeserializeOwned;
use serde_json::Value as Json;
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};

/// How long the test waits for the server to listen, and for each answer.
const WAIT: Duration = Duration::from_secs(60);

/// Kills the server's process at the end.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A running server, with its config file and its data folder in the test
/// folder.
pub struct RealServer {
    _process: Process,
    /// `https://127.0.0.1:<port>/api/v1/admin`.
    admin: String,
    client: ureq::Agent,
    /// The agent config file that the server's `agent-config` command wrote.
    pub agent_config: PathBuf,
}

impl RealServer {
    /// Starts the server on a free loopback port, and writes its agent
    /// config file.
    pub fn start(dir: &Path) -> Self {
        let exe = Path::new(super::AGENT).with_file_name("deployarr-server.exe");
        assert!(
            exe.exists(),
            "{} is missing. Run `cargo build -p deployarr-server` first.",
            exe.display()
        );
        let config = dir.join("server.toml");
        let base = "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n";
        std::fs::write(&config, base).expect("write the server's config file");
        let mut process = Process(
            Command::new(&exe)
                .arg("--config")
                .arg(&config)
                .arg("serve")
                .env("RUST_LOG", "info")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("start the server"),
        );
        // The log names the port that the listener took. The thread reads the
        // log to its end, so the server can always write it.
        let stderr = process.0.stderr.take().expect("the server's stderr");
        let (send, addresses) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                println!("server: {line}");
                if line.contains("listening for HTTPS")
                    && let Some((_, address)) = line.split_once("address=")
                {
                    let _ = send.send(address.trim().to_owned());
                }
            }
        });
        let address = addresses
            .recv_timeout(WAIT)
            .expect("the server listens for HTTPS");

        // The agent config file needs the port, so the config file gets its
        // `server_url` now. The running server does not read it again.
        std::fs::write(
            &config,
            format!("{base}server_url = \"https://{address}\"\n"),
        )
        .expect("write the server's config file");
        let agent_config = dir.join("agent.toml");
        let output = Command::new(&exe)
            .arg("--config")
            .arg(&config)
            .arg("agent-config")
            .arg(&agent_config)
            .output()
            .expect("run the server's agent-config command");
        assert!(output.status.success(), "agent-config failed: {output:?}");
        let text = std::fs::read_to_string(&agent_config).expect("read the agent config file");
        let written: AgentConfig = toml::from_str(&text).expect("the agent config file parses");
        let ca = CertificateDer::from_pem_slice(written.ca_certificate.pem().as_bytes())
            .expect("the CA certificate's PEM");
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::Specific(Arc::new(vec![
                Certificate::from_der(&ca).to_owned(),
            ])))
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        let client = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .tls_config(tls)
                .proxy(None)
                .http_status_as_error(false)
                .timeout_global(Some(WAIT))
                .build(),
        );
        Self {
            _process: process,
            admin: format!("https://{address}/api/v1/admin"),
            client,
            agent_config,
        }
    }

    /// Posts `body` to `path` under the admin API, which must answer 201.
    pub fn post(&self, path: &str, body: &Json) {
        let answer = self
            .client
            .post(format!("{}{path}", self.admin))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .expect("call the admin API");
        read(path, 201, answer);
    }

    /// Uploads `bytes` to the content library under `name`.
    pub fn upload(&self, name: &str, bytes: &[u8]) {
        let answer = self
            .client
            .put(format!("{}/content/{name}", self.admin))
            .send(bytes)
            .expect("call the admin API");
        read(name, 201, answer);
    }

    /// Reads the JSON at `path` under the admin API.
    pub fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        let answer = self
            .client
            .get(format!("{}{path}", self.admin))
            .call()
            .expect("call the admin API");
        let text = read(path, 200, answer);
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}: {text}"))
    }
}

/// The body of an answer, which must have the status `expected`.
fn read(what: &str, expected: u16, mut answer: ureq::http::Response<ureq::Body>) -> String {
    let status = answer.status().as_u16();
    let text = answer
        .body_mut()
        .read_to_string()
        .expect("read the admin API's answer");
    assert_eq!(status, expected, "{what}: {text}");
    text
}

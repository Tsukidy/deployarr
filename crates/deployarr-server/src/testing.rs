//! Helpers for the server's tests.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use rustls_platform_verifier::Verifier;
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::config::{Config, LocalAdmin};
use crate::pki::provider;

/// A folder that no other test run uses at the same time. Dropping it
/// deletes it.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn create(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-{label}-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// A config whose data folder is `data` in this folder, whose web UI
    /// folder is `ui` in this folder, and whose one listener takes a free
    /// loopback port.
    pub fn config(&self) -> Config {
        Config::parse(
            "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\nui_dir = \"ui\"\n",
            self.path(),
        )
        .expect("a valid config")
    }
}

/// The local admin account of a config file with these keys, such as
/// `local_admin_password = "..."`.
pub fn local_admin(keys: &str) -> LocalAdmin {
    let required = "data_dir = \"d\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n";
    Config::parse(&format!("{required}{keys}\n"), Path::new(""))
        .expect("a valid config")
        .local_admin
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `write` while another connection of `pool` holds the write lock past
/// a short busy timeout, and checks that it fails with the clear error of
/// [`crate::db::write_error`] under `context`. Then releases the lock, runs
/// `write` again, and returns what it did.
pub async fn times_out_then_succeeds<T: std::fmt::Debug>(
    pool: &SqlitePool,
    context: &str,
    write: impl AsyncFn(&SqlitePool) -> anyhow::Result<T>,
) -> T {
    // The server's own options, with a busy timeout that a test can wait out.
    let options = pool.connect_options().as_ref().clone();
    let quick = SqlitePool::connect_with(options.busy_timeout(Duration::from_millis(100)))
        .await
        .expect("open the database again");
    let lock = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .expect("take the write lock");
    let error = write(&quick).await.expect_err("the write lock is held");
    lock.rollback().await.expect("release the write lock");
    let error = format!("{error:#}");
    assert!(error.starts_with(&format!("{context}: ")), "{error}");
    assert!(error.contains("held the write lock"), "{error}");
    assert!(!error.contains("database is locked"), "{error}");

    let done = write(&quick).await.expect("the write lock is free");
    quick.close().await;
    done
}

/// A client that trusts `ca` and nothing else.
pub fn trusting_only(ca: CertificateDer<'static>) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots.add(ca).expect("a CA certificate");
    ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("the provider's protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// A client that trusts what the operating system trusts: the Windows
/// certificate store on Windows, and the system's CA bundle on Linux.
pub fn trusting_system_roots() -> ClientConfig {
    let verifier = Verifier::new(provider()).expect("the system roots load");
    ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("the provider's protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth()
}

/// Reads `/health` over HTTPS from `addr` as `localhost`, and returns the
/// whole response.
pub async fn get_health(addr: SocketAddr, client: ClientConfig) -> io::Result<String> {
    get(addr, client, "/health").await
}

/// Reads `path` over HTTPS from `addr` as `localhost`, and returns the whole
/// response.
pub async fn get(addr: SocketAddr, client: ClientConfig, path: &str) -> io::Result<String> {
    let tcp = TcpStream::connect(addr).await?;
    let name = ServerName::try_from("localhost").expect("a DNS name");
    let mut tls = TlsConnector::from(Arc::new(client))
        .connect(name, tcp)
        .await?;
    tls.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await?;
    let mut response = Vec::new();
    // The server may close the connection without a TLS close_notify after
    // the response, which reads as an unexpected end.
    match tls.read_to_end(&mut response).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && !response.is_empty() => {}
        Err(error) => return Err(error),
    }
    String::from_utf8(response).map_err(io::Error::other)
}

/// A task sequence's JSON with one `partition_disk` step, which passes the
/// save check with an empty catalog and no images.
pub fn sequence_json(id: &str, name: &str, version: u32) -> String {
    format!(
        r#"{{
  "schema_version": 1,
  "id": "{id}",
  "version": {version},
  "name": "{name}",
  "default_vars": [],
  "root": {{
    "meta": {{ "id": "00000000-0000-4000-8000-000000000001", "name": "{name}", "enabled": true, "continue_on_error": false }},
    "children": [
      {{ "step": {{
        "meta": {{ "id": "00000000-0000-4000-8000-000000000002", "name": "Partition", "enabled": true, "continue_on_error": false }},
        "run_in": "win_pe",
        "action": {{ "partition_disk": {{ "layout": "uefi-gpt" }} }}
      }} }}
    ]
  }}
}}"#
    )
}

/// A task sequence's JSON whose one step runs the PowerShell script
/// `scripts/append.ps1` from the content library. `default_vars` is the JSON
/// array of its defaults, such as `[{"name": "TimeZone", "value": "UTC"}]`.
pub fn script_sequence_json(id: &str, default_vars: &str) -> String {
    format!(
        r#"{{
  "schema_version": 1,
  "id": "{id}",
  "version": 1,
  "name": "{id}",
  "default_vars": {default_vars},
  "root": {{
    "meta": {{ "id": "00000000-0000-4000-8000-000000000001", "name": "{id}", "enabled": true, "continue_on_error": false }},
    "children": [
      {{ "step": {{
        "meta": {{ "id": "00000000-0000-4000-8000-000000000002", "name": "Append", "enabled": true, "continue_on_error": false }},
        "run_in": "full_os",
        "action": {{ "run_powershell": {{ "script": "scripts/append.ps1", "args": ["%OSDComputerName%"] }} }}
      }} }}
    ]
  }}
}}"#
    )
}

/// The path of the fake `wimlib-imagex`, which `cargo test` builds from
/// `examples/fake_wimlib_imagex.rs`.
pub fn fake_wimlib_imagex() -> PathBuf {
    example("fake_wimlib_imagex")
}

/// The path of the fake 7-Zip, which `cargo test` builds from
/// `examples/fake_7z.rs`.
pub fn fake_7z() -> PathBuf {
    example("fake_7z")
}

/// The path of the program that `cargo test` builds from the example `name`.
fn example(name: &str) -> PathBuf {
    // The test runs from the target folder's `debug/deps`.
    let exe = std::env::current_exe().expect("the test's executable");
    let debug = exe.parent().and_then(Path::parent).expect("a build folder");
    let fake = debug
        .join("examples")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        fake.is_file(),
        "{} is missing. `cargo test -p deployarr-server` with no target option such as `--lib` builds it",
        fake.display()
    );
    fake
}

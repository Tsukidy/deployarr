//! The deployarr server: it reads its config file, keeps its data in
//! SQLite, creates its private CA, and serves HTTPS.
//!
//! The data folder holds:
//!
//! - `deployarr.db`, the SQLite database
//! - `pki/ca/`, the private CA's `cert.pem` and `key.pem`
//! - `pki/server/`, the server certificate's `cert.pem` and `key.pem`
//! - `content/blobs/`, the content store, and `content/tmp/`, its
//!   uploads, image exports, extracted ISO files, and boot image builds in
//!   progress

use std::future::Future;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum_server::Handle;
use deployarr_addons::{AddOnHost, Deps, RootKeys};
use deployarr_core::agent_api::AgentConfig;
use deployarr_core::save::CheckInputs;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

pub mod boot_images;
pub mod config;
pub mod content;
pub mod db;
pub mod deployments;
pub mod drivers;
pub mod http;
pub mod isos;
pub mod monitor;
pub mod os_images;
pub mod pki;
pub mod pre_staged;
pub mod pxe_settings;
pub mod reports;
pub mod sequences;
#[cfg(windows)]
pub mod service;
#[cfg(test)]
mod testing;
pub mod tool;
pub mod winpe_bases;

pub use config::Config;

/// The folder under the data folder that holds the certificates.
pub const PKI_DIR: &str = "pki";

/// How long a stop waits for open connections to finish before it closes
/// them.
pub const STOP_GRACE: Duration = Duration::from_secs(10);

/// A started server.
pub struct Server {
    local_addrs: Vec<SocketAddr>,
    handle: Handle<SocketAddr>,
    listeners: JoinSet<io::Result<()>>,
    pool: SqlitePool,
    live: monitor::Live,
    add_ons: AddOnHost,
}

/// Creates or reuses the CA and the server certificate, opens and migrates
/// the database, opens the add-on host, and binds each listen address.
pub async fn start(config: &Config) -> anyhow::Result<Server> {
    start_with(config, &mut || Ok(())).await
}

async fn start_with(config: &Config, checkpoint: pki::Checkpoint<'_>) -> anyhow::Result<Server> {
    let pki = pki::ensure_with(
        &config.data_dir.join(PKI_DIR),
        &config.certificate_names,
        OffsetDateTime::now_utc(),
        checkpoint,
    )?;
    let pool = db::open(&config.data_dir).await?;
    let content = content::Store::open(&config.data_dir).context("open the content store")?;
    if config.admin_allow_remote {
        warn!(
            "`admin_allow_remote` is on, so the admin API and the web UI answer a client at any address, and they have no sign-in yet"
        );
    }
    if config.readable_by_all && config.local_admin.password.is_some() {
        warn!(
            "the config file holds `local_admin_password`, and every user of this host can read the file. Remove the read permission of other users"
        );
    }
    if pki::others_have_rights(&config.data_dir).context("read the mode of the data folder")? {
        warn!(
            folder = %config.data_dir.display(),
            "other users of this host have rights on the data folder. Remove those rights"
        );
    }
    if !config.ui_dir.join("index.html").is_file() {
        warn!(
            folder = %config.ui_dir.display(),
            "the web UI folder holds no index.html. Build it with `cargo xtask ui`, or set `ui_dir`"
        );
    }
    let drivers = drivers::DriverFolder::new(config.driver_dir.clone());
    // A driver folder that the server cannot read does not stop the start.
    // The packages of the last scan stay.
    if let Err(error) = drivers.scan(&pool, &content).await {
        error!("the driver scan failed: {error:#}");
    }
    let add_ons = open_add_ons(&config.data_dir, &pool, &content).await?;
    let state = http::AppState {
        pool: pool.clone(),
        add_ons: add_ons.clone(),
        admin_allow_remote: config.admin_allow_remote,
        ui_dir: config.ui_dir.clone(),
        content,
        drivers,
        check_inputs: Arc::new(check_inputs(config)),
        live: monitor::Live::default(),
        pxe_changed: watch::Sender::default(),
        wimlib_imagex: config.wimlib_imagex.clone(),
        seven_zip: config.seven_zip.clone(),
        agent_files: agent_files(config)?,
        local_admin: config.local_admin.clone(),
    };
    let live = state.live.clone();
    let tls = http::tls_config(&pki)?;
    let handle = Handle::new();
    let mut listeners = JoinSet::new();
    let mut local_addrs = Vec::with_capacity(config.listen.len());
    for addr in &config.listen {
        let listener =
            std::net::TcpListener::bind(addr).with_context(|| format!("listen on {addr}"))?;
        let local = listener.local_addr()?;
        let server = axum_server::from_tcp_rustls(listener, tls.clone())?.handle(handle.clone());
        listeners.spawn(server.serve(
            http::router(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
        ));
        info!(address = %local, "listening for HTTPS");
        local_addrs.push(local);
    }
    Ok(Server {
        local_addrs,
        handle,
        listeners,
        pool,
        live,
        add_ons,
    })
}

/// How many root keys must sign a trust bundle.
const ROOT_KEY_THRESHOLD: NonZeroUsize = NonZeroUsize::new(2).unwrap();

/// Opens the add-on host. The server embeds no root key until M9 makes them,
/// so no trust bundle passes yet.
pub(crate) async fn open_add_ons(
    data_dir: &Path,
    pool: &SqlitePool,
    content: &content::Store,
) -> anyhow::Result<AddOnHost> {
    AddOnHost::open(Deps {
        db: pool.clone(),
        content: Arc::new(content.clone()),
        data_dir: data_dir.to_owned(),
        root_keys: RootKeys {
            keys: Vec::new(),
            threshold: ROOT_KEY_THRESHOLD,
        },
    })
    .await
    .context("open the add-on host")
}

/// What the save check and planning read besides a sequence and the stored
/// images: the config's readiness defaults. [`http::AppState::inputs`] adds
/// the images. The server stores no add-ons yet, so the catalog is empty.
/// The ticket that stores them fills it in.
fn check_inputs(config: &Config) -> CheckInputs {
    CheckInputs {
        readiness: config.readiness.clone(),
        ..CheckInputs::default()
    }
}

/// Returns the CA certificate in PEM form. Creates the CA first if the
/// data folder has none.
pub fn ca_cert_pem(config: &Config) -> anyhow::Result<String> {
    pki::ensure_ca(&config.data_dir.join(PKI_DIR), OffsetDateTime::now_utc())
}

/// Why the server cannot write an agent config file.
const NO_SERVER_URL: &str =
    "the config file has no `server_url`, the URL that agents use to reach the server";

/// What a boot image build takes of the agent. A config with no `server_url`
/// gives no agent config file, and a build then fails.
fn agent_files(config: &Config) -> anyhow::Result<boot_images::AgentFiles> {
    Ok(boot_images::AgentFiles {
        exe: config.agent_exe.clone(),
        config: match config.server_url {
            Some(_) => Some(agent_config(config)?),
            None => None,
        },
    })
}

/// The agent config file's text: the config's `server_url` and the CA
/// certificate, as TOML that [`AgentConfig`] reads. Creates the CA first if
/// the data folder has none.
///
/// The PEM goes in with LF line ends on every OS. On Windows the CA's
/// `cert.pem` has CRLF line ends, and TOML would write each `\r` as an
/// escape, so the file would no longer hold one PEM line per line.
pub fn agent_config(config: &Config) -> anyhow::Result<String> {
    let server_url = config.server_url.clone().context(NO_SERVER_URL)?;
    let ca_certificate = ca_cert_pem(config)?
        .replace("\r\n", "\n")
        .parse()
        .context("read the CA certificate")?;
    let agent = AgentConfig {
        server_url,
        ca_certificate,
    };
    toml::to_string(&agent).context("write the agent config file")
}

/// Writes the agent config file to `path`, replacing any file there. It
/// writes the text to a new file beside `path`, flushes it, and renames it,
/// so a crash leaves the old file or the whole new one.
pub fn write_agent_config(config: &Config, path: &Path) -> anyhow::Result<()> {
    let text = agent_config(config)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".new");
    let temp = std::path::PathBuf::from(temp);
    let mut file =
        std::fs::File::create(&temp).with_context(|| format!("create {}", temp.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("write {}", temp.display()))?;
    drop(file);
    std::fs::rename(&temp, path).with_context(|| format!("write {}", path.display()))
}

impl Server {
    /// The address that each listener bound, in the config's order.
    pub fn local_addrs(&self) -> &[SocketAddr] {
        &self.local_addrs
    }

    /// The database.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Serves until a listener fails or `stop` finishes, then shuts down.
    /// A stop returns `Ok`.
    pub async fn run_until(mut self, stop: impl Future<Output = ()>) -> anyhow::Result<()> {
        let result = tokio::select! {
            ended = self.listeners.join_next() => match ended {
                Some(ended) => ended
                    .context("a listener panicked")
                    .and_then(|served| served.context("a listener failed")),
                None => Ok(()),
            },
            () = stop => {
                info!("stopping");
                Ok(())
            }
        };
        self.shutdown().await;
        result
    }

    /// Ends the admin API's event streams, stops every listener, gives open
    /// connections up to [`STOP_GRACE`] to finish, stops the add-on host, and
    /// closes the database.
    pub async fn shutdown(mut self) {
        self.live.stop();
        self.handle.graceful_shutdown(Some(STOP_GRACE));
        while self.listeners.join_next().await.is_some() {}
        self.add_ons.stop().await;
        self.pool.close().await;
        info!("stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pki::tests::{checkpoints, crash_at, none_or_whole};
    use crate::testing::{TestDir, get, get_health, trusting_only, trusting_system_roots};

    fn ca_client(dir: &TestDir) -> rustls::ClientConfig {
        let ca = std::fs::read(dir.path().join("data/pki/ca/cert.pem")).unwrap();
        trusting_only(rustls::pki_types::pem::PemObject::from_pem_slice(&ca).unwrap())
    }

    async fn health_from(server: &Server, dir: &TestDir) -> String {
        get_health(server.local_addrs()[0], ca_client(dir))
            .await
            .unwrap()
    }

    /// A log that the tests read back.
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Log {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    /// Starts a server with `admin_allow_remote` set as given, and returns
    /// the warnings that the start logged. The web UI folder holds an
    /// `index.html`, so the start does not warn about it.
    async fn start_warnings(dir: &TestDir, admin_allow_remote: bool) -> (Server, String) {
        let mut config = dir.config();
        config.admin_allow_remote = admin_allow_remote;
        start_warnings_of(&config).await
    }

    /// [`start_warnings`] of a server with `config`.
    async fn start_warnings_of(config: &Config) -> (Server, String) {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        // The test runs on one thread, so the subscriber sees the whole
        // start.
        let guard = tracing::subscriber::set_default(subscriber);
        std::fs::create_dir(&config.ui_dir).unwrap();
        std::fs::write(config.ui_dir.join("index.html"), "").unwrap();
        let server = start(config).await.unwrap();
        drop(guard);
        (server, log.text())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_start_warns_when_the_admin_api_answers_any_address() {
        let dir = TestDir::create("server-admin-closed");
        let (server, warnings) = start_warnings(&dir, false).await;
        assert_eq!(warnings, "");
        server.shutdown().await;

        let dir = TestDir::create("server-admin-open");
        let (server, warnings) = start_warnings(&dir, true).await;
        assert!(warnings.contains("WARN"), "{warnings}");
        assert!(warnings.contains("admin_allow_remote"), "{warnings}");
        server.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn the_start_warns_when_every_user_can_read_a_file_that_holds_the_password() {
        use std::os::unix::fs::PermissionsExt;

        const PASSWORD: &str = "hunter2-Sw0rdfish";
        for (mode, password, warns) in [
            (0o644, true, true),
            (0o604, true, true),
            (0o640, true, false),
            (0o600, true, false),
            (0o644, false, false),
        ] {
            let dir = TestDir::create("server-password-mode");
            let file = dir.path().join("server.toml");
            let mut text = "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\n\
                            certificate_names = []\nui_dir = \"ui\"\n"
                .to_owned();
            if password {
                text.push_str(&format!("local_admin_password = \"{PASSWORD}\"\n"));
            }
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();

            let (server, warnings) = start_warnings_of(&Config::load(&file).unwrap()).await;

            let case = format!("{mode:o} {password}: {warnings}");
            assert_eq!(warnings.contains("local_admin_password"), warns, "{case}");
            assert_eq!(warnings.lines().count(), usize::from(warns), "{case}");
            assert!(!warnings.contains(PASSWORD), "{case}");
            server.shutdown().await;
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn the_start_warns_when_other_users_have_rights_on_the_data_folder() {
        use std::os::unix::fs::PermissionsExt;

        for (mode, warns) in [(0o755, true), (0o750, true), (0o701, true), (0o700, false)] {
            let dir = TestDir::create("server-data-mode");
            let config = dir.config();
            std::fs::create_dir(&config.data_dir).unwrap();
            std::fs::set_permissions(&config.data_dir, std::fs::Permissions::from_mode(mode))
                .unwrap();

            let (server, warnings) = start_warnings_of(&config).await;

            let case = format!("{mode:o}: {warnings}");
            assert_eq!(warnings.lines().count(), usize::from(warns), "{case}");
            let folder = config.data_dir.display().to_string();
            assert_eq!(warnings.contains(&folder), warns, "{case}");
            assert_eq!(
                warnings.contains("rights on the data folder"),
                warns,
                "{case}"
            );
            let after = std::fs::metadata(&config.data_dir).unwrap().permissions();
            assert_eq!(after.mode() & 0o777, mode, "{case}");
            server.shutdown().await;
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_missing_and_an_empty_driver_folder_each_give_a_warning_and_no_packages() {
        for exists in [false, true] {
            let dir = TestDir::create("server-no-drivers");
            let mut config = dir.config();
            let folder = dir.path().join("drivers");
            config.driver_dir = Some(folder.clone());
            // An earlier start found a package.
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("a.inf"), "[Version]\nClass=Net\n").unwrap();
            let server = start(&config).await.unwrap();
            let stored = drivers::list(server.pool()).await.unwrap();
            assert_eq!(stored.packages.len(), 1);
            server.shutdown().await;
            std::fs::remove_dir_all(&folder).unwrap();
            if exists {
                std::fs::create_dir(&folder).unwrap();
            }

            let (server, warnings) = start_warnings_of(&config).await;

            assert_eq!(warnings.lines().count(), 1, "{warnings}");
            assert!(warnings.contains("WARN"), "{warnings}");
            let text = if exists {
                "holds no driver package"
            } else {
                "does not exist"
            };
            assert!(warnings.contains(text), "{warnings}");
            let stored = drivers::list(server.pool()).await.unwrap();
            assert_eq!(stored.packages, []);
            assert!(health_from(&server, &dir).await.ends_with("ok"));
            server.shutdown().await;
        }
    }

    #[tokio::test]
    async fn a_driver_folder_that_the_server_cannot_read_does_not_stop_the_start() {
        let dir = TestDir::create("server-bad-drivers");
        let mut config = dir.config();
        let folder = dir.path().join("drivers");
        std::fs::write(&folder, "a file, not a folder").unwrap();
        config.driver_dir = Some(folder);
        let server = start(&config).await.unwrap();
        assert!(health_from(&server, &dir).await.ends_with("ok"));
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_loopback_client_reads_the_admin_api_over_https() {
        let dir = TestDir::create("server-admin-https");
        let server = start(&dir.config()).await.unwrap();
        let response = get(
            server.local_addrs()[0],
            ca_client(&dir),
            "/api/v1/admin/task-sequences",
        )
        .await
        .unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n[]"), "{response}");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn the_check_inputs_route_answers_the_config_s_readiness_defaults() {
        let dir = TestDir::create("server-readiness");
        let mut config = dir.config();
        config.readiness.server.memory.min_mib = 8192;
        let server = start(&config).await.unwrap();
        let response = get(
            server.local_addrs()[0],
            ca_client(&dir),
            "/api/v1/admin/check-inputs",
        )
        .await
        .unwrap();
        let (_, body) = response.split_once("\r\n\r\n").unwrap();
        let inputs: CheckInputs = serde_json::from_str(body).unwrap();
        assert_eq!(inputs.readiness, config.readiness);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_loopback_client_reads_the_ui_index_page_over_https() {
        let dir = TestDir::create("server-ui-index");
        let config = dir.config();
        std::fs::create_dir(&config.ui_dir).unwrap();
        let page = "<!DOCTYPE html><title>deployarr</title>";
        std::fs::write(config.ui_dir.join("index.html"), page).unwrap();
        let server = start(&config).await.unwrap();
        for path in ["/", "/task-sequences"] {
            let response = get(server.local_addrs()[0], ca_client(&dir), path)
                .await
                .unwrap();
            assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
            assert!(
                response.contains("\r\ncontent-type: text/html\r\n"),
                "{response}"
            );
            assert!(response.ends_with(&format!("\r\n\r\n{page}")), "{response}");
        }
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_client_that_trusts_only_the_ca_reads_the_health_route() {
        let dir = TestDir::create("server-health");
        let server = start(&dir.config()).await.unwrap();
        let response = health_from(&server, &dir).await;
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\nok"), "{response}");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_client_with_the_system_roots_alone_is_refused() {
        let dir = TestDir::create("server-system-roots");
        let server = start(&dir.config()).await.unwrap();
        let error = get_health(server.local_addrs()[0], trusting_system_roots())
            .await
            .unwrap_err();
        let tls = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
            .unwrap_or_else(|| panic!("not a TLS error: {error}"));
        assert!(matches!(tls, rustls::Error::InvalidCertificate(_)), "{tls}");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn a_stop_ends_the_run_and_closes_the_listeners_and_the_database() {
        let dir = TestDir::create("server-stop");
        let server = start(&dir.config()).await.unwrap();
        let addr = server.local_addrs()[0];
        assert!(health_from(&server, &dir).await.ends_with("ok"));
        let pool = server.pool().clone();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let run = tokio::spawn(server.run_until(async {
            let _ = stopped.await;
        }));
        stop.send(()).unwrap();
        run.await.unwrap().unwrap();
        assert!(pool.is_closed());
        let refused = tokio::net::TcpStream::connect(addr).await.unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
    }

    #[tokio::test]
    async fn a_second_start_reuses_the_certificates_and_the_database() {
        let dir = TestDir::create("server-restart");
        let pki = dir.path().join("data/pki");
        let server = start(&dir.config()).await.unwrap();
        let ca = std::fs::read(pki.join("ca/cert.pem")).unwrap();
        let cert = std::fs::read(pki.join("server/cert.pem")).unwrap();
        server.shutdown().await;

        let server = start(&dir.config()).await.unwrap();
        assert_eq!(std::fs::read(pki.join("ca/cert.pem")).unwrap(), ca);
        assert_eq!(std::fs::read(pki.join("server/cert.pem")).unwrap(), cert);
        let migrations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(server.pool())
            .await
            .unwrap();
        assert_eq!(migrations, db::MIGRATOR.iter().count() as i64);
        assert!(health_from(&server, &dir).await.ends_with("ok"));
        server.shutdown().await;
    }

    /// A first start stops at each step of creating the CA and the server
    /// certificate. After each stop the CA is absent or whole, and the next
    /// start keeps a whole CA, starts, and serves.
    #[tokio::test]
    async fn a_crash_at_each_step_of_creating_the_ca_leaves_none_or_a_whole_one() {
        let count_dir = TestDir::create("server-crash-count");
        let total = checkpoints(|checkpoint| {
            pki::ensure_with(
                &count_dir.path().join("pki"),
                &[],
                OffsetDateTime::now_utc(),
                checkpoint,
            )
            .unwrap();
        });
        // For each of the two folders: created the folder, created and
        // wrote two files, and renamed the folder.
        assert_eq!(total, 12);

        let mut whole = 0;
        for stop in 0..total {
            let dir = TestDir::create("server-crash");
            let config = dir.config();
            start_with(&config, &mut crash_at(stop))
                .await
                .err()
                .unwrap();
            let pki = dir.path().join("data/pki");
            let ca = none_or_whole(&pki.join("ca"));
            whole += usize::from(ca.is_some());

            let server = start(&config).await.unwrap();
            if let Some(ca) = ca {
                assert_eq!(
                    std::fs::read(pki.join("ca/cert.pem")).unwrap(),
                    ca,
                    "stop {stop}"
                );
            }
            assert!(
                health_from(&server, &dir).await.ends_with("ok"),
                "stop {stop}"
            );
            server.shutdown().await;
        }
        // The crashes before the rename left no CA. The later ones left a
        // whole one.
        assert_eq!(whole, total - 5);
    }
}

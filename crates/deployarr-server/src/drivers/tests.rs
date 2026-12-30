use std::net::SocketAddr;

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Request};
use axum::http::{Method, StatusCode};
use deployarr_core::save::CheckInputs;
use serde_json::{Value, json};
use tokio::sync::watch;
use tower::ServiceExt;

use super::*;
use crate::boot_images::AgentFiles;
use crate::config::LocalAdmin;
use crate::content::sha256_of;
use crate::http::{ADMIN_API, AppState, router};
use crate::monitor;
use crate::open_add_ons;
use crate::testing::{TestDir, times_out_then_succeeds};

const LOOPBACK: &str = "127.0.0.1:50000";
const REMOTE: &str = "192.0.2.7:50000";

/// An INF file that no class can be read from, as on an install disc.
const AUTORUN: &str = "[autorun]\r\nopen=setup.exe\r\n";

fn inf(class: &str) -> String {
    format!("[Version]\r\nSignature=\"$WINDOWS NT$\"\r\nClass={class}\r\n")
}

/// A driver folder, a database, and a content store.
struct Fixture {
    dir: TestDir,
    folder: DriverFolder,
    pool: SqlitePool,
    store: Store,
}

impl Fixture {
    /// A fixture whose driver folder holds `files`.
    async fn new(label: &str, files: &[(&str, &str)]) -> Self {
        let dir = TestDir::create(label);
        let fixture = Self {
            folder: DriverFolder::new(Some(dir.path().join("drivers"))),
            pool: db::open(dir.path()).await.unwrap(),
            store: Store::open(dir.path()).unwrap(),
            dir,
        };
        for (path, text) in files {
            fixture.write(path, text);
        }
        fixture
    }

    /// The path on disk of `path` in the driver folder.
    fn source(&self, path: &str) -> PathBuf {
        let folder = self.dir.path().join("drivers");
        path.split('/').fold(folder, |dir, name| dir.join(name))
    }

    fn write(&self, path: &str, text: &str) {
        let source = self.source(path);
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(source, text).unwrap();
    }

    async fn scan(&self) -> Drivers {
        self.folder.scan(&self.pool, &self.store).await.unwrap();
        list(&self.pool).await.unwrap()
    }

    /// The path inside `package` of each of its stored files, with the text
    /// that the content store holds for it.
    async fn files(&self, package: &str) -> Vec<(String, String)> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT path, sha256, size FROM driver_package_files WHERE package = ? ORDER BY path",
        )
        .bind(package)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(path, sha256, size)| {
                let text = std::fs::read(self.store.path(&sha256.parse().unwrap())).unwrap();
                assert_eq!(sha256_of(&text).to_string(), sha256, "{path}");
                assert_eq!(text.len() as i64, size, "{path}");
                (path, String::from_utf8(text).unwrap())
            })
            .collect()
    }

    async fn router(&self, admin_allow_remote: bool) -> Router {
        let add_ons = open_add_ons(self.dir.path(), &self.pool, &self.store);
        router(AppState {
            pool: self.pool.clone(),
            add_ons: add_ons.await.unwrap(),
            admin_allow_remote,
            ui_dir: self.dir.path().join("ui"),
            content: self.store.clone(),
            drivers: self.folder.clone(),
            check_inputs: Arc::new(CheckInputs::default()),
            live: monitor::Live::default(),
            pxe_changed: watch::Sender::default(),
            wimlib_imagex: "wimlib-imagex".into(),
            seven_zip: "7z".into(),
            agent_files: AgentFiles::default(),
            local_admin: LocalAdmin::default(),
        })
    }
}

fn package(path: &str, classes: &[&str]) -> DriverPackage {
    DriverPackage {
        path: path.to_owned(),
        classes: classes.iter().map(ToString::to_string).collect(),
    }
}

fn rejected(path: &str) -> RejectedInf {
    RejectedInf {
        path: path.to_owned(),
        reason: "the INF file has no [Version] section".to_owned(),
    }
}

fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect()
}

#[tokio::test]
async fn a_scan_stores_each_package_with_its_class_and_its_files() {
    let (net, scsi, system) = (inf("Net"), inf("SCSIAdapter"), inf("System"));
    let fixture = Fixture::new(
        "drivers-three",
        &[
            ("NetKVM/w11/amd64/netkvm.inf", &net),
            ("NetKVM/w11/amd64/netkvm.sys", "net driver"),
            ("viostor/viostor.INF", &scsi),
            ("chipset/chipset.inf", &system),
            ("readme.txt", "in no package"),
        ],
    )
    .await;

    let drivers = fixture.scan().await;

    assert_eq!(
        drivers,
        Drivers {
            packages: vec![
                package("NetKVM/w11/amd64", &["Net"]),
                package("chipset", &["System"]),
                package("viostor", &["SCSIAdapter"]),
            ],
            rejected: vec![],
        }
    );
    assert_eq!(
        fixture.files("NetKVM/w11/amd64").await,
        owned(&[("netkvm.inf", &net), ("netkvm.sys", "net driver")])
    );
    assert_eq!(
        fixture.files("viostor").await,
        owned(&[("viostor.INF", &scsi)])
    );
    assert!(!fixture.store.path(&sha256_of(b"in no package")).exists());
    fixture.pool.close().await;
}

#[tokio::test]
async fn the_topmost_folder_with_an_accepted_inf_is_one_package() {
    let (net, system) = (inf("Net"), inf("System"));
    let fixture = Fixture::new(
        "drivers-nested",
        &[
            ("vendor/lan/a.inf", &net),
            ("vendor/lan/x64/b.inf", &system),
            // A class name has no case, so this adds no class.
            ("vendor/lan/x64/c.inf", &inf("NET")),
            ("vendor/lan/x64/deep/b.sys", "b"),
            // The name starts as the package's does, but it is another
            // folder.
            ("vendor/lan2/readme.txt", "no INF"),
        ],
    )
    .await;

    let drivers = fixture.scan().await;

    assert_eq!(
        drivers.packages,
        [package("vendor/lan", &["Net", "System"])]
    );
    assert_eq!(
        fixture.files("vendor/lan").await,
        owned(&[
            ("a.inf", &net),
            ("x64/b.inf", &system),
            ("x64/c.inf", &inf("NET")),
            ("x64/deep/b.sys", "b"),
        ])
    );
    fixture.pool.close().await;
}

#[tokio::test]
async fn an_inf_in_the_driver_folder_itself_makes_the_whole_folder_one_package() {
    let net = inf("Net");
    let fixture = Fixture::new("drivers-root", &[("a.inf", &net), ("x64/a.sys", "a")]).await;

    assert_eq!(fixture.scan().await.packages, [package(".", &["Net"])]);

    assert_eq!(
        fixture.files(".").await,
        owned(&[("a.inf", &net), ("x64/a.sys", "a")])
    );
    fixture.pool.close().await;
}

#[tokio::test]
async fn a_bad_inf_beside_a_good_one_is_rejected_and_the_package_is_stored() {
    let net = inf("Net");
    let fixture = Fixture::new(
        "drivers-bad-beside-good",
        &[("lan/bad.inf", "not an INF"), ("lan/good.inf", &net)],
    )
    .await;

    let drivers = fixture.scan().await;

    assert_eq!(drivers.packages, [package("lan", &["Net"])]);
    assert_eq!(drivers.rejected, [rejected("lan/bad.inf")]);
    assert_eq!(
        fixture.files("lan").await,
        owned(&[("bad.inf", "not an INF"), ("good.inf", &net)])
    );
    fixture.pool.close().await;
}

#[tokio::test]
async fn a_folder_whose_only_inf_is_bad_makes_no_package() {
    let fixture = Fixture::new(
        "drivers-only-bad",
        &[("lan/bad.inf", "not an INF"), ("lan/a.sys", "a")],
    )
    .await;

    let drivers = fixture.scan().await;

    assert_eq!(drivers.packages, []);
    assert_eq!(drivers.rejected, [rejected("lan/bad.inf")]);
    fixture.pool.close().await;
}

#[tokio::test]
async fn an_autorun_inf_at_the_root_does_not_join_the_packages_below_it() {
    let fixture = Fixture::new(
        "drivers-autorun",
        &[
            ("autorun.inf", AUTORUN),
            ("lan/lan.inf", &inf("Net")),
            ("disk/disk.inf", &inf("SCSIAdapter")),
        ],
    )
    .await;

    let drivers = fixture.scan().await;

    assert_eq!(
        drivers.packages,
        [package("disk", &["SCSIAdapter"]), package("lan", &["Net"])]
    );
    assert_eq!(drivers.rejected, [rejected("autorun.inf")]);
    fixture.pool.close().await;
}

#[tokio::test]
async fn a_second_scan_replaces_what_the_first_one_stored() {
    let net = inf("Net");
    // The new file is longer than one chunk.
    let new = "new".repeat(CHUNK);
    let fixture = Fixture::new(
        "drivers-rescan",
        &[
            ("bad.inf", "not an INF"),
            ("disk/disk.inf", &inf("SCSIAdapter")),
            ("lan/lan.inf", &net),
            ("lan/lan.sys", "old"),
        ],
    )
    .await;
    let first = fixture.scan().await;
    assert_eq!(first.packages.len(), 2);
    // A scan with no change in the folder stores the same.
    assert_eq!(fixture.scan().await, first);

    fixture.write("lan/lan.sys", &new);
    std::fs::remove_file(fixture.source("bad.inf")).unwrap();
    std::fs::remove_dir_all(fixture.source("disk")).unwrap();
    let second = fixture.scan().await;

    assert_eq!(
        second,
        Drivers {
            packages: vec![package("lan", &["Net"])],
            rejected: vec![],
        }
    );
    assert_eq!(
        fixture.files("lan").await,
        owned(&[("lan.inf", &net), ("lan.sys", &new)])
    );
    assert_eq!(fixture.files("disk").await, []);
    fixture.pool.close().await;
}

#[tokio::test]
async fn a_scan_that_fails_keeps_what_the_last_one_stored() {
    let fixture = Fixture::new("drivers-failed", &[("lan/lan.inf", &inf("Net"))]).await;
    let stored = fixture.scan().await;
    let folder = fixture.dir.path().join("drivers");
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "a file, not a folder").unwrap();

    let failed = fixture.folder.scan(&fixture.pool, &fixture.store).await;

    assert!(failed.is_err());
    assert_eq!(list(&fixture.pool).await.unwrap(), stored);
    fixture.pool.close().await;
}

#[tokio::test]
async fn a_config_that_names_no_driver_folder_gives_no_packages() {
    let mut fixture = Fixture::new("drivers-unset", &[("lan/lan.inf", &inf("Net"))]).await;
    assert_eq!(fixture.scan().await.packages.len(), 1);

    fixture.folder = DriverFolder::new(None);

    assert_eq!(fixture.scan().await.packages, []);
    fixture.pool.close().await;
}

/// A link to a folder above it would make the scan endless.
#[cfg(unix)]
#[tokio::test]
async fn a_scan_follows_no_link() {
    let net = inf("Net");
    let fixture = Fixture::new("drivers-link", &[("lan/lan.inf", &net)]).await;
    std::os::unix::fs::symlink(fixture.source("lan"), fixture.source("lan/again")).unwrap();

    assert_eq!(fixture.scan().await.packages, [package("lan", &["Net"])]);

    assert_eq!(
        fixture.files("lan").await,
        owned(&[("lan.inf", net.as_str())])
    );
    fixture.pool.close().await;
}

/// Names that Windows does not allow, or that differ only in case, which only
/// a file system such as Linux's can hold.
#[cfg(target_os = "linux")]
mod unsafe_names {
    use std::sync::Mutex;

    use super::*;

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

    /// Scans a driver folder with `files`, each with the text of an INF.
    /// Returns the path of each stored package, and the log's warnings
    /// about left out packages, each from its `package` field on.
    async fn scan(label: &str, files: &[&str]) -> (Vec<String>, Vec<String>) {
        let net = inf("Net");
        let files: Vec<_> = files.iter().map(|path| (*path, net.as_str())).collect();
        let fixture = Fixture::new(label, &files).await;
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        // The test runs on one thread, so the subscriber sees the whole scan.
        let guard = tracing::subscriber::set_default(subscriber);
        let packages = fixture.scan().await.packages;
        drop(guard);
        fixture.pool.close().await;
        let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        let warnings = text
            .lines()
            .filter_map(|line| line.split_once("left out a package with an unsafe path "))
            .map(|(_, fields)| fields.to_owned())
            .collect();
        let packages = packages.into_iter().map(|package| package.path).collect();
        (packages, warnings)
    }

    #[tokio::test]
    async fn a_package_with_a_file_name_that_leaves_its_folder_is_left_out() {
        let (packages, warnings) = scan(
            "drivers-unsafe-file",
            &["disk/disk.inf", "lan/lan.inf", r"lan/x64/..\..\a.sys"],
        )
        .await;

        assert_eq!(packages, ["disk"]);
        assert_eq!(
            warnings,
            [
                r#"package="lan" path="x64/..\\..\\a.sys" reason=Windows allows no '\\' in the name of a file"#
            ]
        );
    }

    #[tokio::test]
    async fn a_package_with_a_bad_path_is_left_out() {
        let (packages, warnings) = scan(
            "drivers-unsafe-package",
            &["a:b/lan/a.inf", "disk/disk.inf", "nul/a.inf"],
        )
        .await;

        assert_eq!(packages, ["disk"]);
        assert_eq!(
            warnings,
            [
                r#"package="a:b/lan" path="a:b/lan" reason=Windows allows no ':' in the name of a file"#,
                r#"package="nul" path="nul" reason=Windows reserves the name "nul" for a device, with or without an extension"#,
            ]
        );
    }

    #[tokio::test]
    async fn a_package_with_two_paths_that_differ_only_in_case_is_left_out() {
        let (packages, warnings) = scan(
            "drivers-unsafe-case",
            &[
                "files/Ä.sys",
                "files/a.inf",
                "files/ä.sys",
                "folder/a.inf",
                "folder/X64/deep/a.sys",
                "folder/x64",
                // Two folders that differ only in case hold no clash.
                "good/a.inf",
                "good/X64/a.sys",
                "good/x64/b.sys",
            ],
        )
        .await;

        assert_eq!(packages, ["good"]);
        assert_eq!(
            warnings,
            [
                r#"package="files" path="ä.sys" reason=it differs only in case from the file "Ä.sys""#,
                r#"package="folder" path="x64" reason=it differs only in case from the folder "X64""#,
            ]
        );
    }

    #[tokio::test]
    async fn packages_that_differ_only_in_case_are_all_left_out() {
        let (packages, warnings) = scan(
            "drivers-unsafe-packages",
            &["Intel/LAN/a.inf", "disk/disk.inf", "intel/lan/b.inf"],
        )
        .await;

        assert_eq!(packages, ["disk"]);
        assert_eq!(
            warnings,
            [
                r#"package="Intel/LAN" path="Intel/LAN" reason=it differs only in case from the package "intel/lan""#,
                r#"package="intel/lan" path="intel/lan" reason=it differs only in case from the package "Intel/LAN""#,
            ]
        );
    }

    #[tokio::test]
    async fn a_folder_inside_a_left_out_package_becomes_no_package() {
        let (packages, _) = scan(
            "drivers-unsafe-nested",
            &["lan/NUL", "lan/lan.inf", "lan/x64/x64.inf"],
        )
        .await;
        assert_eq!(packages, [""; 0]);
    }

    #[tokio::test]
    async fn a_bad_name_outside_every_package_has_no_effect() {
        let net = inf("Net");
        let fixture = Fixture::new(
            "drivers-unsafe-outside",
            &[("lan/lan.inf", &net), ("q?.txt", "a"), ("LAN", "a file")],
        )
        .await;
        assert_eq!(fixture.scan().await.packages, [package("lan", &["Net"])]);
        fixture.pool.close().await;
    }
}

#[tokio::test]
async fn a_scan_that_times_out_on_the_write_lock_gives_a_clear_error() {
    let fixture = Fixture::new("drivers-lock", &[("lan/lan.inf", &inf("Net"))]).await;

    times_out_then_succeeds(&fixture.pool, "store the driver packages", async |pool| {
        fixture.folder.scan(pool, &fixture.store).await
    })
    .await;

    let drivers = list(&fixture.pool).await.unwrap();
    assert_eq!(drivers.packages, [package("lan", &["Net"])]);
    fixture.pool.close().await;
}

/// Sends a request with no body to `path` under the admin API.
async fn send(router: &Router, method: Method, path: &str, from: &str) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("{ADMIN_API}{path}"))
        .body(Body::empty())
        .unwrap();
    let client: SocketAddr = from.parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(client));
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, body.to_vec())
}

#[tokio::test]
async fn an_admin_scans_the_folder_and_lists_what_the_scan_stored() {
    let fixture = Fixture::new(
        "drivers-routes",
        &[("autorun.inf", AUTORUN), ("lan/lan.inf", &inf("Net"))],
    )
    .await;
    let router = fixture.router(false).await;
    let get = async || {
        let (status, body) = send(&router, Method::GET, "/drivers", LOOPBACK).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    let nothing = json!({ "packages": [], "rejected": [] });
    assert_eq!(get().await, nothing);

    // The routes follow the admin loopback rule, so this scans nothing.
    for (method, path) in [(Method::GET, "/drivers"), (Method::PUT, "/drivers/scan")] {
        let (status, _) = send(&router, method, path, REMOTE).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(get().await, nothing);

    let (status, body) = send(&router, Method::PUT, "/drivers/scan", LOOPBACK).await;

    assert_eq!(status, StatusCode::OK);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        answer,
        json!({
            "packages": [{ "path": "lan", "classes": ["Net"] }],
            "rejected": [{
                "path": "autorun.inf",
                "reason": "the INF file has no [Version] section",
            }],
        })
    );
    assert_eq!(get().await, answer);
    let (status, _) = send(&fixture.router(true).await, Method::GET, "/drivers", REMOTE).await;
    assert_eq!(status, StatusCode::OK);
    fixture.pool.close().await;
}

//! Tests of the import, which send requests to the router. The tests of the
//! WinPE bases use the same helpers.
//!
//! Each test in [`with_each_tool`]'s list runs with the fake
//! `wimlib-imagex`, on each OS. On Linux it also runs with the real one, on
//! small WIM files that it captures.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Request};
use axum::http::{Method, StatusCode, header};
use deployarr_core::save::CheckInputs;
use serde_json::{Value, json};
use tokio::sync::watch;
use tower::ServiceExt;

use super::*;
use crate::boot_images::AgentFiles;
use crate::config::LocalAdmin;
use crate::content;
use crate::drivers::DriverFolder;
use crate::http::{self, AppState};
use crate::monitor;
use crate::open_add_ons;
use crate::testing::{TestDir, fake_wimlib_imagex, times_out_then_succeeds};

pub(crate) const LOOPBACK: &str = "127.0.0.1:50000";
pub(crate) const REMOTE: &str = "192.0.2.7:50000";
pub(crate) const ADMIN: &str = "/api/v1/admin";

/// The values of one edition in a test's image file. An element whose value
/// is `None` is left out.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Edition {
    pub(crate) name: &'static str,
    pub(crate) edition_id: Option<&'static str>,
    pub(crate) installation_type: Option<&'static str>,
    pub(crate) arch: Option<&'static str>,
    pub(crate) version: Option<[&'static str; 3]>,
}

pub(crate) const PRO: Edition = Edition {
    name: "Windows 11 Pro",
    edition_id: Some("Professional"),
    installation_type: Some("Client"),
    arch: Some("9"),
    version: Some(["10", "0", "26100"]),
};
pub(crate) const SERVER_CORE: Edition = Edition {
    name: "Windows Server 2025 Standard",
    edition_id: Some("ServerStandard"),
    installation_type: Some("Server Core"),
    ..PRO
};
const NO_EDITION_ID: Edition = Edition {
    name: "Custom",
    edition_id: None,
    version: Some(["10", "0", "19041"]),
    ..PRO
};
pub(crate) const WINPE: Edition = Edition {
    name: "Windows PE",
    edition_id: Some("WindowsPE"),
    installation_type: Some("WindowsPE"),
    ..PRO
};
const WINDOWS_8_1: Edition = Edition {
    name: "Windows 8.1 Pro",
    version: Some(["6", "3", "9600"]),
    ..PRO
};
pub(crate) const ARM64: Edition = Edition {
    name: "Windows 11 Pro ARM",
    arch: Some("12"),
    ..PRO
};
const NO_VALUES: Edition = Edition {
    name: "Data",
    edition_id: None,
    installation_type: None,
    arch: None,
    version: None,
};

impl Edition {
    /// Each value with its path under the `IMAGE` element.
    fn properties(&self) -> Vec<(&'static str, &'static str)> {
        let [major, minor, build] = self.version.map_or([None; 3], |version| version.map(Some));
        [
            ("WINDOWS/ARCH", self.arch),
            ("WINDOWS/EDITIONID", self.edition_id),
            ("WINDOWS/INSTALLATIONTYPE", self.installation_type),
            ("WINDOWS/VERSION/MAJOR", major),
            ("WINDOWS/VERSION/MINOR", minor),
            ("WINDOWS/VERSION/BUILD", build),
        ]
        .into_iter()
        .filter_map(|(path, value)| Some((path, value?)))
        .collect()
    }
}

/// The `wimlib-imagex` that a test runs.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Tool {
    Fake,
    #[cfg(target_os = "linux")]
    Wimlib,
}

impl Tool {
    pub(crate) fn program(self) -> PathBuf {
        match self {
            Self::Fake => fake_wimlib_imagex(),
            #[cfg(target_os = "linux")]
            Self::Wimlib => "wimlib-imagex".into(),
        }
    }

    /// Writes an image file with `editions` at `file`, and damages the data
    /// of the first one. The real file is LZX, whose export does not check
    /// the data.
    pub(crate) fn write_damaged_image(self, file: &Path, editions: &[Edition]) {
        match self {
            Self::Fake => write_xml(file, editions, "<DAMAGED/>"),
            #[cfg(target_os = "linux")]
            Self::Wimlib => {
                // wimlib stores a tiny file plain, and an export checks such
                // data. So each edition's file is large enough to compress.
                capture(file, editions, |edition, dir| {
                    let text: String = (0..50_000)
                        .map(|line| format!("{} {line}\n", edition.name))
                        .collect();
                    std::fs::write(dir.join("edition.txt"), text).unwrap();
                });
                // The first edition's file follows the header, which is 208
                // bytes, and takes more than 40 KB.
                let mut bytes = std::fs::read(file).unwrap();
                for byte in &mut bytes[20_000..20_003] {
                    *byte = !*byte;
                }
                std::fs::write(file, bytes).unwrap();
            }
        }
    }

    /// Writes an image file with `editions` at `file`. A `.esd` file from
    /// the real tool is solid and LZMS.
    pub(crate) fn write_image(self, file: &Path, editions: &[Edition]) {
        match self {
            Self::Fake => write_xml(file, editions, ""),
            #[cfg(target_os = "linux")]
            Self::Wimlib => capture(file, editions, |edition, dir| {
                std::fs::write(dir.join("edition.txt"), edition.name).unwrap();
            }),
        }
    }

    /// Writes an image file at `file` whose one image is `edition` and holds
    /// `files`, each a path and its size in bytes.
    pub(crate) fn write_files(self, file: &Path, edition: Edition, files: &[(&str, usize)]) {
        match self {
            Self::Fake => {
                let files: String = files
                    .iter()
                    .map(|(path, size)| format!("<FILE PATH=\"{path}\" SIZE=\"{size}\"/>"))
                    .collect();
                write_xml(file, &[edition], &files);
            }
            #[cfg(target_os = "linux")]
            Self::Wimlib => capture(file, &[edition], |_, dir| {
                for (path, size) in files {
                    let path = dir.join(path.trim_start_matches('/'));
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, vec![b'x'; *size]).unwrap();
                }
            }),
        }
    }
}

/// Writes an image file with `editions` at `file` with the real tool. Each
/// edition holds what `fill` leaves in the folder that it gets, which is the
/// same one for each edition.
#[cfg(target_os = "linux")]
pub(crate) fn capture(file: &Path, editions: &[Edition], fill: impl Fn(&Edition, &Path)) {
    let dir = file.with_extension("files");
    std::fs::create_dir(&dir).unwrap();
    let captured = file.with_extension("captured");
    for (at, edition) in editions.iter().enumerate() {
        fill(edition, &dir);
        let command = if at == 0 { "capture" } else { "append" };
        let mut args: Vec<String> = [
            command,
            dir.to_str().unwrap(),
            captured.to_str().unwrap(),
            edition.name,
        ]
        .map(Into::into)
        .into();
        for (path, value) in edition.properties() {
            args.push(format!("--image-property={path}={value}"));
        }
        wimlib(&args);
    }
    if file.extension().is_some_and(|extension| extension == "esd") {
        let (captured, file) = (captured.to_str().unwrap(), file.to_str().unwrap());
        wimlib(&["export", captured, "all", file, "--solid"]);
    } else {
        std::fs::rename(captured, file).unwrap();
    }
}

/// Writes the fake tool's image file. `first` goes in the first image's XML.
pub(crate) fn write_xml(file: &Path, editions: &[Edition], first: &str) {
    let mut xml = "\u{feff}<WIM><TOTALBYTES>1</TOTALBYTES>".to_owned();
    for (at, edition) in editions.iter().enumerate() {
        let index = at + 1;
        let name = edition.name;
        let extra = if at == 0 { first } else { "" };
        xml += &format!("<IMAGE INDEX=\"{index}\"><NAME>{name}</NAME>{extra}<WINDOWS>");
        let mut version = String::new();
        for (path, value) in edition.properties() {
            let element = path.rsplit('/').next().unwrap();
            let into = if path.starts_with("WINDOWS/VERSION/") {
                &mut version
            } else {
                &mut xml
            };
            *into += &format!("<{element}>{value}</{element}>");
        }
        xml += &format!("<VERSION>{version}</VERSION></WINDOWS></IMAGE>");
    }
    xml += "</WIM>";
    let bytes: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::fs::write(file, bytes).unwrap();
}

/// Runs the real `wimlib-imagex`, and returns what it wrote.
#[cfg(target_os = "linux")]
pub(crate) fn wimlib(args: &[impl AsRef<std::ffi::OsStr>]) -> String {
    let output = std::process::Command::new("wimlib-imagex")
        .args(args)
        .output()
        .expect("run wimlib-imagex, which the package `wimtools` installs");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Runs each named test with each tool that the OS has.
macro_rules! with_each_tool {
    ($($name:ident)*) => {
        mod fake {
            $(#[tokio::test]
            async fn $name() {
                super::$name($crate::os_images::tests::Tool::Fake).await;
            })*
        }
        #[cfg(target_os = "linux")]
        mod wimlib {
            $(#[tokio::test]
            async fn $name() {
                super::$name($crate::os_images::tests::Tool::Wimlib).await;
            })*
        }
    };
}

pub(crate) use with_each_tool;

with_each_tool! {
    the_editions_route_lists_each_edition_with_its_values
    each_chosen_edition_becomes_its_own_stored_image
    an_edition_outside_the_installed_set_is_refused_and_the_others_import
    an_edition_of_an_esd_becomes_a_wim
    a_sequence_that_names_a_stored_image_saves_and_plans
    a_crash_at_each_point_leaves_no_row_without_its_blob
    an_import_under_a_stored_name_replaces_the_image
    a_file_that_is_no_image_is_refused_with_the_tool_s_output
    the_import_stores_the_size_of_the_recovery_partition
    a_damaged_edition_is_not_stored
    a_damaged_edition_keeps_the_stored_image_and_the_others_import
}

pub(crate) struct Api {
    pub(crate) dir: TestDir,
    pub(crate) pool: SqlitePool,
    pub(crate) store: Store,
    program: PathBuf,
    router: Router,
}

impl Api {
    pub(crate) async fn new(program: PathBuf) -> Self {
        Self::with(program, "7z".into(), |_| AgentFiles::default()).await
    }

    pub(crate) async fn with_seven_zip(program: PathBuf, seven_zip: PathBuf) -> Self {
        Self::with(program, seven_zip, |_| AgentFiles::default()).await
    }

    /// [`Api::new`] whose boot image builds take what `agent_files` gives for
    /// the server's folder.
    pub(crate) async fn with_agent(
        program: PathBuf,
        agent_files: impl FnOnce(&Path) -> AgentFiles,
    ) -> Self {
        Self::with(program, "7z".into(), agent_files).await
    }

    async fn with(
        program: PathBuf,
        seven_zip: PathBuf,
        agent_files: impl FnOnce(&Path) -> AgentFiles,
    ) -> Self {
        let dir = TestDir::create("os-images");
        let pool = db::open(dir.path()).await.unwrap();
        let store = Store::open(dir.path()).unwrap();
        let router = http::router(AppState {
            pool: pool.clone(),
            add_ons: open_add_ons(dir.path(), &pool, &store).await.unwrap(),
            admin_allow_remote: false,
            ui_dir: dir.path().join("ui"),
            content: store.clone(),
            drivers: DriverFolder::default(),
            check_inputs: Arc::new(CheckInputs::default()),
            live: monitor::Live::default(),
            pxe_changed: watch::Sender::default(),
            wimlib_imagex: program.clone(),
            seven_zip,
            agent_files: agent_files(dir.path()),
            local_admin: LocalAdmin::default(),
        });
        Self {
            dir,
            pool,
            store,
            program,
            router,
        }
    }

    pub(crate) fn importer(&self) -> Importer<'_> {
        Importer {
            pool: &self.pool,
            store: &self.store,
            wimlib_imagex: &self.program,
        }
    }

    /// Writes an image file with `editions`, and returns its path.
    pub(crate) fn image(&self, tool: Tool, name: &str, editions: &[Edition]) -> PathBuf {
        let file = self.dir.path().join(name);
        tool.write_image(&file, editions);
        file
    }

    pub(crate) async fn send(
        &self,
        method: Method,
        uri: &str,
        body: &Value,
    ) -> (StatusCode, Value) {
        let (status, body) = self
            .send_as(method, uri, body, LOOPBACK, "application/json")
            .await;
        (status, serde_json::from_str(&body).expect("a JSON answer"))
    }

    pub(crate) async fn send_as(
        &self,
        method: Method,
        uri: &str,
        body: &Value,
        from: &str,
        content_type: &str,
    ) -> (StatusCode, String) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body.to_string()))
            .unwrap();
        let client: SocketAddr = from.parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(client));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn editions(&self, file: &Path) -> (StatusCode, Value) {
        let body = json!({ "path": file });
        self.send(Method::POST, &format!("{ADMIN}/os-images/editions"), &body)
            .await
    }

    async fn import(&self, file: &Path, choices: &[(u32, &str)]) -> (StatusCode, Value) {
        let editions: Vec<Value> = choices
            .iter()
            .map(|(index, name)| json!({ "index": index, "name": name }))
            .collect();
        let body = json!({ "path": file, "editions": editions });
        self.send(Method::POST, &format!("{ADMIN}/os-images/import"), &body)
            .await
    }

    pub(crate) async fn list(&self) -> Vec<Value> {
        let (status, list) = self
            .send(Method::GET, &format!("{ADMIN}/os-images"), &Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        list.as_array().unwrap().clone()
    }

    /// The names of the editions in the blob that `image`, an entry of the
    /// list, names. Checks that the blob has the hash and size that the
    /// entry gives.
    pub(crate) async fn blob_editions(&self, image: &Value) -> Vec<String> {
        let sha256: Sha256 = image["sha256"].as_str().unwrap().parse().unwrap();
        let path = self.store.path(&sha256);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(content::sha256_of(&bytes), sha256);
        assert_eq!(image["size"], bytes.len());
        let editions = self.importer().editions(&path).await.unwrap();
        editions
            .into_iter()
            .map(|edition| edition.name.unwrap())
            .collect()
    }

    /// How many files the store's temporary folder holds.
    pub(crate) fn temporary_files(&self) -> usize {
        self.files_in("content/tmp")
    }

    pub(crate) fn blobs(&self) -> usize {
        self.files_in("content/blobs")
    }

    fn files_in(&self, folder: &str) -> usize {
        std::fs::read_dir(self.dir.path().join(folder))
            .unwrap()
            .count()
    }
}

async fn the_editions_route_lists_each_edition_with_its_values(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.image(tool, "install.wim", &[PRO, SERVER_CORE, WINPE, NO_VALUES]);

    let (status, answer) = api.editions(&file).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({ "editions": [
            {
                "index": 1, "name": "Windows 11 Pro", "edition_id": "Professional",
                "installation_type": "Client", "build": "26100", "arch": "9", "refusal": null,
            },
            {
                "index": 2, "name": "Windows Server 2025 Standard", "edition_id": "ServerStandard",
                "installation_type": "Server Core", "build": "26100", "arch": "9", "refusal": null,
            },
            {
                "index": 3, "name": "Windows PE", "edition_id": "WindowsPE",
                "installation_type": "WindowsPE", "build": "26100", "arch": "9",
                "refusal": "the image has architecture `9`, version `10.0.26100`, and installation type `WindowsPE`, and it is a WinPE image, not a Windows edition to install",
            },
            {
                "index": 4, "name": "Data", "edition_id": null,
                "installation_type": null, "build": null, "arch": null,
                "refusal": "the image has architecture `(missing)`, version `(missing).(missing).(missing)`, and installation type `(missing)`, and its `INSTALLATIONTYPE` value is missing",
            },
        ] })
    );
    assert_eq!(api.temporary_files(), 0);
    assert_eq!(api.list().await, [] as [Value; 0]);
}

async fn each_chosen_edition_becomes_its_own_stored_image(tool: Tool) {
    let api = Api::new(tool.program()).await;
    // A file name that a shell would split and expand.
    let file = api.image(
        tool,
        "my $(images) & more.wim",
        &[PRO, SERVER_CORE, NO_EDITION_ID],
    );

    let (status, answer) = api
        .import(&file, &[(3, "custom"), (2, "ws2025-std-core")])
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let list = api.list().await;
    assert_eq!(
        answer,
        json!({ "editions": [
            { "index": 3, "name": "custom", "result": { "imported": list[0] } },
            { "index": 2, "name": "ws2025-std-core", "result": { "imported": list[1] } },
        ] })
    );
    let known: Vec<Value> = list
        .iter()
        .map(|image| {
            assert!(image["imported_at"].as_i64().unwrap() > 0);
            json!([
                image["name"],
                image["edition_id"],
                image["installation_type"],
                image["build"]
            ])
        })
        .collect();
    assert_eq!(
        known,
        [
            json!(["custom", null, "client", 19041]),
            json!(["ws2025-std-core", "ServerStandard", "server_core", 26100]),
        ]
    );
    assert_eq!(api.blob_editions(&list[0]).await, [NO_EDITION_ID.name]);
    assert_eq!(api.blob_editions(&list[1]).await, [SERVER_CORE.name]);
    assert_eq!(api.temporary_files(), 0);

    let (status, inputs) = api
        .send(Method::GET, &format!("{ADMIN}/check-inputs"), &Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        inputs["images"],
        json!({
            "custom": { "installation_type": "client", "build": 19041 },
            "ws2025-std-core": { "installation_type": "server_core", "build": 26100 },
        })
    );
}

async fn an_edition_outside_the_installed_set_is_refused_and_the_others_import(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.image(tool, "install.wim", &[WINDOWS_8_1, PRO, ARM64, WINPE]);

    let (status, answer) = api
        .import(&file, &[(1, "w81"), (2, "w11"), (3, "arm"), (4, "pe")])
        .await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let results = &answer["editions"];
    for (at, found) in [
        (0, "version `6.3.9600`"),
        (2, "architecture `12`"),
        (3, "installation type `WindowsPE`"),
    ] {
        let message = results[at]["result"]["refused"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"));
        assert!(message.contains(found), "{message}");
    }
    let list = api.list().await;
    assert_eq!(list.len(), 1);
    assert_eq!(results[1]["result"]["imported"], list[0]);
    assert_eq!(list[0]["name"], "w11");
    assert_eq!(api.blob_editions(&list[0]).await, [PRO.name]);
}

async fn an_edition_of_an_esd_becomes_a_wim(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.image(tool, "install.esd", &[PRO, SERVER_CORE]);

    let (status, answer) = api.import(&file, &[(2, "server")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let list = api.list().await;
    assert_eq!(api.blob_editions(&list[0]).await, [SERVER_CORE.name]);
    #[cfg(target_os = "linux")]
    if matches!(tool, Tool::Wimlib) {
        let blob = api
            .store
            .path(&list[0]["sha256"].as_str().unwrap().parse().unwrap());
        let blob = blob.to_str().unwrap();
        let line = |file: &str, field: &str| {
            let info = wimlib(&["info", file]);
            let line = info.lines().find_map(|line| line.strip_prefix(field));
            line.unwrap_or_else(|| panic!("no {field} in {info}"))
                .trim()
                .to_owned()
        };
        assert_eq!(line(file.to_str().unwrap(), "Compression:"), "LZMS");
        // Version 3584 is a file with solid resources.
        assert_eq!(line(file.to_str().unwrap(), "Version:"), "3584");
        assert_eq!(line(blob, "Compression:"), "LZX");
        assert_eq!(line(blob, "Chunk Size:"), "32768 bytes");
        assert_eq!(line(blob, "Version:"), "68864");
        assert_eq!(line(blob, "Image Count:"), "1");
        wimlib(&["verify", blob]);
        assert_eq!(
            wimlib(&["extract", blob, "1", "/edition.txt", "--to-stdout"]),
            SERVER_CORE.name
        );
    }
}

/// A sequence that partitions the disk and applies the image `image`.
fn sequence(image: &str) -> Value {
    let mut sequence: Value =
        serde_json::from_str(&crate::testing::sequence_json("W11", "Windows 11", 1)).unwrap();
    sequence["root"]["children"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "step": {
            "meta": {
                "id": "00000000-0000-4000-8000-000000000003",
                "name": "Image",
                "enabled": true,
                "continue_on_error": false,
            },
            "run_in": "win_pe",
            "action": { "apply_os_image": { "image": image } },
        } }));
    sequence
}

async fn a_sequence_that_names_a_stored_image_saves_and_plans(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let save = format!("{ADMIN}/task-sequences");

    let (status, answer) = api.send(Method::POST, &save, &sequence("w11")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");

    let file = api.image(tool, "install.wim", &[PRO]);
    api.import(&file, &[(1, "w11")]).await;
    let (status, answer) = api.send(Method::POST, &save, &sequence("w11")).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, answer) = api.send(Method::POST, &save, &sequence("w12")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    let findings = answer["refused"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{answer}");
    assert_eq!(findings[0]["path"], "root.children[1]");
    assert!(
        findings[0]["message"].as_str().unwrap().contains("`w12`"),
        "{answer}"
    );

    let mac = "00:15:5D:01:02:03";
    let record = json!({
        "mac": mac,
        "task_sequence": "W11",
        "variables": [{ "name": "OSDComputerName", "value": { "scalar": "PC-042" } }],
    });
    let (status, answer) = api
        .send(
            Method::POST,
            &format!("{ADMIN}/pre-staged-records"),
            &record,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let register = "/api/v1/agent/registrations";
    let pc = json!({ "identity": [{ "kind": "mac", "value": mac }] });
    let (status, answer) = api.send(Method::POST, register, &pc).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert!(answer.get("registered").is_some(), "{answer}");

    // Planning reads the images that the server holds at that moment.
    sqlx::query("UPDATE deployments SET state = 'succeeded'")
        .execute(&api.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM os_images")
        .execute(&api.pool)
        .await
        .unwrap();
    let (status, answer) = api.send(Method::POST, register, &pc).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let error = answer["failed"].to_string();
    assert!(error.contains("`w11`"), "{answer}");
}

/// A panic at a checkpoint stops the import there, as a crash would.
async fn a_crash_at_each_point_leaves_no_row_without_its_blob(tool: Tool) {
    let source = TestDir::create("os-images-source");
    let file = source.path().join("install.wim");
    tool.write_image(&file, &[PRO, SERVER_CORE]);
    let choices = [(1, "w11"), (2, "server")].map(|(index, name)| Choice {
        index,
        name: name.parse().unwrap(),
    });

    let mut rows = Vec::new();
    for stop in 0.. {
        let api = Arc::new(Api::new(tool.program()).await);
        let (running, file_of, choices_of) = (api.clone(), file.clone(), choices.clone());
        let import = tokio::spawn(async move {
            let mut passed = 0;
            let mut checkpoint = || {
                assert_ne!(passed, stop, "the test stops the import here");
                passed += 1;
            };
            running
                .importer()
                .import_with(
                    &file_of,
                    &choices_of,
                    OffsetDateTime::now_utc(),
                    &mut checkpoint,
                )
                .await
        });
        match import.await {
            Ok(done) => {
                assert_eq!(done.unwrap().len(), 2);
                break;
            }
            Err(crash) => assert!(crash.is_panic(), "{crash}"),
        }

        let list = api.list().await;
        for image in &list {
            assert_eq!(api.blob_editions(image).await.len(), 1, "stop {stop}");
        }
        rows.push(list.len());

        // A crash that ends the process also leaves the temporary file. The
        // next start opens the store again, and the same import then stores
        // both images.
        let tmp = api.dir.path().join("content/tmp");
        std::fs::write(tmp.join("1-0"), b"part of a WIM").unwrap();
        Store::open(api.dir.path()).unwrap();
        assert_eq!(api.temporary_files(), 0);
        let (status, answer) = api.import(&file, &[(1, "w11"), (2, "server")]).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let list = api.list().await;
        assert_eq!(list.len(), 2, "stop {stop}: {answer}");
        assert_eq!(api.blob_editions(&list[0]).await, [SERVER_CORE.name]);
        assert_eq!(api.blob_editions(&list[1]).await, [PRO.name]);
    }
    // For each of the two editions: before the export, after it, before the
    // rename, after it, and after the row.
    assert_eq!(rows, [0, 0, 0, 0, 1, 1, 1, 1, 1, 2]);
}

async fn an_import_under_a_stored_name_replaces_the_image(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.image(tool, "install.wim", &[PRO, SERVER_CORE]);
    api.import(&file, &[(1, "current")]).await;
    let first = api.list().await;

    let (status, answer) = api.import(&file, &[(2, "current")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let second = api.list().await;
    assert_eq!(second.len(), 1);
    assert_eq!(second[0]["installation_type"], "server_core");
    assert_eq!(api.blob_editions(&second[0]).await, [SERVER_CORE.name]);
    // The old blob stays in the store.
    assert_eq!(api.blob_editions(&first[0]).await, [PRO.name]);
}

async fn a_file_that_is_no_image_is_refused_with_the_tool_s_output(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.dir.path().join("notes.txt");
    std::fs::write(
        &file,
        "not an image, and longer than the header of a WIM\n".repeat(9),
    )
    .unwrap();

    for (status, answer) in [
        api.editions(&file).await,
        api.import(&file, &[(1, "w11")]).await,
    ] {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], "path");
        let message = answer["refused"]["message"].as_str().unwrap();
        assert!(message.contains("Invalid magic characters"), "{message}");
    }
    assert_eq!(api.list().await, [] as [Value; 0]);
    assert_eq!(api.blobs(), 0);
    assert_eq!(api.temporary_files(), 0);
}

async fn the_import_stores_the_size_of_the_recovery_partition(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let reagent = "/Windows/System32/Recovery/ReAgent.xml";
    // Windows images write the name so.
    let winre = "/Windows/System32/Recovery/Winre.wim";
    for (name, files, size) in [
        (
            "with",
            &[(reagent, 7), (winre, 1_000_003)][..],
            json!(1_000_003 + 250 * 1024 * 1024),
        ),
        ("without", &[(reagent, 7)], Value::Null),
    ] {
        let file = api.dir.path().join(format!("{name}.wim"));
        tool.write_files(&file, PRO, files);

        let (status, answer) = api.import(&file, &[(1, name)]).await;

        assert_eq!(status, StatusCode::OK, "{answer}");
        let image = &answer["editions"][0]["result"]["imported"];
        assert_eq!(image.get("recovery_partition_size"), Some(&size));
        assert!(api.list().await.contains(image), "{answer}");
    }
}

#[tokio::test]
async fn an_image_whose_files_do_not_list_fails_with_the_tool_s_output() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let file = api.dir.path().join("install.wim");
    write_xml(&file, &[PRO], "<UNREADABLE/>");

    let (status, answer) = api.import(&file, &[(1, "w11")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let message = answer["editions"][0]["result"]["failed"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(
        message.starts_with("read the size of `winre.wim` in edition 1: "),
        "{message}"
    );
    assert!(message.contains("does not read"), "{message}");
    assert_eq!(api.list().await, [] as [Value; 0]);
    assert_eq!(api.blobs(), 0);
    assert_eq!(api.temporary_files(), 0);
}

/// Checks that the edition at `at` failed because its data is damaged.
fn assert_damaged(answer: &Value, at: usize) {
    let message = answer["editions"][at]["result"]["failed"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(message.contains("the image data is damaged"), "{message}");
    // The tool's output.
    assert!(message.contains("failed verification!"), "{message}");
}

async fn a_damaged_edition_is_not_stored(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.dir.path().join("install.wim");
    tool.write_damaged_image(&file, &[PRO]);

    let (status, answer) = api.import(&file, &[(1, "w11")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_damaged(&answer, 0);
    assert_eq!(api.list().await, [] as [Value; 0]);
    assert_eq!(api.blobs(), 0);
    assert_eq!(api.temporary_files(), 0);
}

async fn a_damaged_edition_keeps_the_stored_image_and_the_others_import(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.image(tool, "good.wim", &[PRO]);
    api.import(&file, &[(1, "w11")]).await;
    let before = api.list().await;
    let file = api.dir.path().join("install.wim");
    tool.write_damaged_image(&file, &[PRO, SERVER_CORE]);

    let (status, answer) = api.import(&file, &[(1, "w11"), (2, "server")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_damaged(&answer, 0);
    let list = api.list().await;
    assert_eq!(list.len(), 2, "{answer}");
    assert_eq!(answer["editions"][1]["result"]["imported"], list[0]);
    assert_eq!(api.blob_editions(&list[0]).await, [SERVER_CORE.name]);
    assert_eq!(list[1], before[0]);
    assert_eq!(api.blob_editions(&list[1]).await, [PRO.name]);
    assert_eq!(api.blobs(), 2);
    assert_eq!(api.temporary_files(), 0);
}

#[tokio::test]
async fn a_failed_export_gives_the_tool_s_output_and_the_others_import() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let broken = api.dir.path().join("broken.wim");
    write_xml(&broken, &[PRO, SERVER_CORE], "<FAIL/>");

    let (status, answer) = api.import(&broken, &[(1, "w11"), (2, "server")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let message = answer["editions"][0]["result"]["failed"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(message.starts_with("export edition 1: "), "{message}");
    assert!(
        message.contains("the export of a broken image failed"),
        "{message}"
    );
    let list = api.list().await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "server");
    assert_eq!(api.temporary_files(), 0);
}

/// The markers that end the fake `info` with no fault of the file, each with
/// what the message says about the run.
pub(crate) const FAILED_INFOS: [(&str, &str); 4] = [
    ("<INFO-CRASH/>", "the fake info crashes"),
    (
        "<INFO-EXIT CODE=\"39\"/>",
        "the fake info ends with code 39",
    ),
    (
        "<INFO-EXIT CODE=\"127\"/>",
        "the fake info ends with code 127",
    ),
    (
        "<INFO-EXIT CODE=\"255\"/>",
        "the fake info ends with code 255",
    ),
];

/// Checks the answer to a request whose `info` failed with no fault of the
/// file. `output` is the tool's output.
pub(crate) fn assert_failed_info(status: StatusCode, answer: &Value, output: &str) {
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    let message = answer["failed"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("the server could not read the image file with `wimlib-imagex`: "),
        "{message}"
    );
    assert!(message.contains(" failed with "), "{message}");
    assert!(message.contains(output), "{message}");
}

#[tokio::test]
async fn an_info_that_found_no_fault_with_the_file_answers_500() {
    for (marker, output) in FAILED_INFOS {
        let api = Api::new(fake_wimlib_imagex()).await;
        let file = api.dir.path().join("install.wim");
        write_xml(&file, &[PRO], marker);

        for (status, answer) in [
            api.editions(&file).await,
            api.import(&file, &[(1, "w11")]).await,
        ] {
            assert_failed_info(status, &answer, output);
        }
        assert_eq!(api.list().await, [] as [Value; 0]);
        assert_eq!(api.blobs(), 0);
        assert_eq!(api.temporary_files(), 0);
    }
}

/// wimlib's codes for a file that it cannot open and one that it cannot read.
#[tokio::test]
async fn a_file_that_the_tool_cannot_open_or_read_is_refused_with_its_output() {
    for code in [47, 50] {
        let api = Api::new(fake_wimlib_imagex()).await;
        let file = api.dir.path().join("install.wim");
        write_xml(&file, &[PRO], &format!("<INFO-EXIT CODE=\"{code}\"/>"));

        for (status, answer) in [
            api.editions(&file).await,
            api.import(&file, &[(1, "w11")]).await,
        ] {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
            assert_eq!(answer["refused"]["path"], "path");
            let message = answer["refused"]["message"].as_str().unwrap();
            let output = format!("the fake info ends with code {code}");
            assert!(message.contains(&output), "{message}");
        }
        assert_eq!(api.list().await, [] as [Value; 0]);
        assert_eq!(api.blobs(), 0);
        assert_eq!(api.temporary_files(), 0);
    }
}

#[tokio::test]
async fn a_missing_tool_answers_500_and_names_the_config_key() {
    let api = Api::new("deployarr-no-such-tool".into()).await;
    let file = api.image(Tool::Fake, "install.wim", &[PRO]);
    for (status, answer) in [
        api.editions(&file).await,
        api.import(&file, &[(1, "w11")]).await,
    ] {
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let message = answer["failed"]["message"].as_str().unwrap();
        assert!(message.contains("`wimlib_imagex`"), "{message}");
        assert!(message.contains("`deployarr-no-such-tool`"), "{message}");
    }
}

#[tokio::test]
async fn a_wrong_request_is_refused_with_its_field() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let file = api.image(Tool::Fake, "install.wim", &[PRO, SERVER_CORE]);
    let no_file = api.dir.path().join("none.wim");
    for (file, choices, path) in [
        (Path::new("install.wim"), vec![(1, "a")], "path"),
        (Path::new("--help"), vec![(1, "a")], "path"),
        (&no_file, vec![(1, "a")], "path"),
        (api.dir.path(), vec![(1, "a")], "path"),
        (&file, vec![], "editions"),
        (&file, vec![(1, "a"), (2, "a")], "editions[1].name"),
        (&file, vec![(1, "a"), (3, "b")], "editions[1].index"),
    ] {
        let (status, answer) = api.import(file, &choices).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], path, "{answer}");
    }
    let (status, answer) = api.import(&file, &[(1, "")]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["unreadable"]["path"], "editions[0].name");
    assert_eq!(api.list().await, [] as [Value; 0]);
}

#[tokio::test]
async fn the_routes_answer_only_loopback_and_only_json() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let file = api.image(Tool::Fake, "install.wim", &[PRO]);
    let body = json!({ "path": file });
    for (method, path) in [
        (Method::GET, "os-images"),
        (Method::POST, "os-images/editions"),
        (Method::POST, "os-images/import"),
    ] {
        let uri = format!("{ADMIN}/{path}");
        let (status, _) = api
            .send_as(method.clone(), &uri, &body, REMOTE, "application/json")
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        if method == Method::POST {
            let (status, _) = api
                .send_as(method, &uri, &body, LOOPBACK, "text/plain")
                .await;
            assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{path}");
        }
    }
}

#[test]
fn xml_that_does_not_read_is_an_error() {
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    assert_eq!(parse_xml(&utf16("<WIM/>")).unwrap().len(), 0);
    for bytes in [
        utf16("<WIM><IMAGE/></WIM>"),
        utf16("<WIM><IMAGE INDEX=\"one\"/></WIM>"),
        utf16("<WIM>"),
        utf16("<!DOCTYPE WIM [<!ENTITY a \"b\">]><WIM>&a;</WIM>"),
        b"<WIM/>x".to_vec(),
        vec![0x00, 0xd8],
        Vec::new(),
    ] {
        assert!(parse_xml(&bytes).is_err(), "{bytes:?}");
    }
}

#[tokio::test]
async fn an_import_that_times_out_on_the_write_lock_gives_a_clear_error() {
    let dir = TestDir::create("os-images-lock-timeout");
    let pool = db::open(dir.path()).await.unwrap();
    let image = times_out_then_succeeds(&pool, "store an OS image", async |pool| {
        let edition = image::Edition {
            facts: ImageFacts {
                installation_type: InstallationType::Client,
                build: 26100,
            },
            edition_id: None,
        };
        let blob = Blob {
            sha256: content::sha256_of(b"abc"),
            size: 3,
        };
        let name = "w11".parse().unwrap();
        insert(
            pool,
            &name,
            edition,
            blob,
            Some(262_144_001),
            OffsetDateTime::UNIX_EPOCH,
        )
        .await
    })
    .await;
    assert_eq!(list(&pool).await.unwrap(), [image]);
    pool.close().await;
}

//! Tests of the import, which send requests to the router. Each test in
//! [`with_each_tool`]'s list runs with the fake `wimlib-imagex`, and on Linux
//! also with the real one.

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::content::Store;
use crate::os_images::tests::{
    ADMIN, ARM64, Api, Edition, FAILED_INFOS, LOOPBACK, PRO, REMOTE, Tool, WINPE,
    assert_failed_info, with_each_tool, write_xml,
};
use crate::testing::{TestDir, fake_wimlib_imagex, times_out_then_succeeds};

const PACKAGE_FOLDER: &str = "/Windows/servicing/Packages";
const EX_FILES: [&str; 2] = [
    "/Windows/Boot/EFI_EX/bootmgfw_EX.efi",
    "/Windows/Boot/Fonts_EX/segoe_slboot_EX.ttf",
];

with_each_tool! {
    a_base_with_the_ex_files_and_components_is_stored_and_listed
    a_base_without_the_ex_files_and_components_says_so
    a_file_outside_the_winpe_set_is_refused_with_its_values
    a_damaged_base_is_refused_with_the_tool_s_output
    a_crash_at_each_point_leaves_no_base_without_its_blob
    an_import_under_a_stored_name_replaces_the_base
}

/// The manifest and the catalog of the package `identity`.
fn package(identity: &str) -> [String; 2] {
    ["mum", "cat"].map(|extension| format!("{PACKAGE_FOLDER}/{identity}.{extension}"))
}

async fn import_base(api: &Api, file: &Path, name: &str) -> (StatusCode, Value) {
    let body = json!({ "path": file, "name": name });
    api.send(Method::POST, &format!("{ADMIN}/winpe-bases/import"), &body)
        .await
}

async fn bases(api: &Api) -> Vec<Value> {
    let (status, list) = api
        .send(Method::GET, &format!("{ADMIN}/winpe-bases"), &Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    list.as_array().unwrap().clone()
}

/// Checks that the store holds the bytes of `file` as the blob of `base`.
fn assert_same_bytes(api: &Api, base: &Value, file: &Path) {
    let sha256 = base["sha256"].as_str().unwrap().parse().unwrap();
    let source = std::fs::read(file).unwrap();
    assert!(std::fs::read(api.store.path(&sha256)).unwrap() == source);
    assert_eq!(base["size"], source.len());
}

async fn a_base_with_the_ex_files_and_components_is_stored_and_listed(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let mut files: Vec<String> = EX_FILES.map(Into::into).into();
    for identity in [
        "Microsoft-Windows-WinPE-Package~31bf3856ad364e35~amd64~~10.0.26100.1",
        "WinPE-WMI-Package~31bf3856ad364e35~amd64~~10.0.26100.1",
        "WinPE-WMI-Package~31bf3856ad364e35~amd64~en-US~10.0.26100.1",
        "WinPE-WMI-Package-admin~31bf3856ad364e35~amd64~~10.0.26100.1",
        "WinPE-NetFx-Package~31bf3856ad364e35~amd64~~10.0.26100.1",
    ] {
        files.extend(package(identity));
    }
    let files: Vec<(&str, usize)> = files.iter().map(|path| (path.as_str(), 9)).collect();
    let file = api.dir.path().join("my $(base) & more.wim");
    tool.write_files(&file, WINPE, &files);
    // The store must still be able to write to its copy and delete it.
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions).unwrap();

    let (status, answer) = import_base(&api, &file, "adk-26100").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["name"], "adk-26100");
    assert_eq!(answer["arch"], "x64");
    assert_eq!(answer["version"], "10.0.26100");
    assert!(answer["imported_at"].as_i64().unwrap() > 0);
    assert_eq!(
        answer["report"],
        json!({
            "bootmgfw_ex": true,
            "fonts_ex": true,
            "optional_components": ["WinPE-NetFx", "WinPE-WMI"],
        })
    );
    assert_same_bytes(&api, &answer, &file);
    assert_eq!(bases(&api).await, [answer]);
    assert_eq!(api.temporary_files(), 0);
}

async fn a_base_without_the_ex_files_and_components_says_so(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.dir.path().join("winpe.wim");
    tool.write_files(&file, WINPE, &[("/Windows/Boot/EFI/bootmgfw.efi", 9)]);

    let (status, answer) = import_base(&api, &file, "old").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["report"],
        json!({ "bootmgfw_ex": false, "fonts_ex": false, "optional_components": [] })
    );
    assert_same_bytes(&api, &answer, &file);
    assert_eq!(bases(&api).await, [answer]);
}

async fn a_file_outside_the_winpe_set_is_refused_with_its_values(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let old = Edition {
        version: Some(["10", "0", "22621"]),
        ..WINPE
    };
    let arm64 = Edition {
        installation_type: WINPE.installation_type,
        ..ARM64
    };
    for (at, (edition, values, reason)) in [
        (
            PRO,
            "architecture `9`, version `10.0.26100`, and installation type `Client`",
            "not a WinPE base",
        ),
        (
            old,
            "architecture `9`, version `10.0.22621`, and installation type `WindowsPE`",
            "needs build 26100 or later",
        ),
        (
            arm64,
            "architecture `12`, version `10.0.26100`, and installation type `WindowsPE`",
            "only architecture 9",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let file = api.image(tool, &format!("{at}.wim"), &[edition]);

        let (status, answer) = import_base(&api, &file, "base").await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], "path");
        let message = answer["refused"]["message"].as_str().unwrap();
        assert!(message.contains(values), "{message}");
        assert!(message.contains(reason), "{message}");
    }
    assert_eq!(bases(&api).await, [] as [Value; 0]);
    assert_eq!(api.blobs(), 0);
}

async fn a_damaged_base_is_refused_with_the_tool_s_output(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let file = api.dir.path().join("winpe.wim");
    tool.write_damaged_image(&file, &[WINPE]);

    let (status, answer) = import_base(&api, &file, "base").await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["refused"]["path"], "path");
    let message = answer["refused"]["message"].as_str().unwrap();
    assert!(message.contains("the image data is damaged"), "{message}");
    assert!(message.contains("failed verification!"), "{message}");
    assert_eq!(bases(&api).await, [] as [Value; 0]);
    assert_eq!(api.blobs(), 0);
    assert_eq!(api.temporary_files(), 0);
}

/// A panic at a checkpoint stops the import there, as a crash would.
async fn a_crash_at_each_point_leaves_no_base_without_its_blob(tool: Tool) {
    let source = TestDir::create("winpe-bases-source");
    let file = source.path().join("winpe.wim");
    tool.write_files(&file, WINPE, &[(EX_FILES[0], 9)]);

    let mut rows = Vec::new();
    for stop in 0.. {
        let api = Arc::new(Api::new(tool.program()).await);
        let (running, source) = (api.clone(), file.clone());
        let import = tokio::spawn(async move {
            let mut passed = 0;
            let mut checkpoint = || {
                assert_ne!(passed, stop, "the test stops the import here");
                passed += 1;
            };
            let now = OffsetDateTime::now_utc();
            import_with(&running.importer(), &source, "base", now, &mut checkpoint).await
        });
        match import.await {
            Ok(done) => {
                assert_eq!(done.unwrap().name, "base");
                break;
            }
            Err(crash) => assert!(crash.is_panic(), "{crash}"),
        }

        let list = bases(&api).await;
        for base in &list {
            assert_same_bytes(&api, base, &file);
        }
        rows.push(list.len());

        // The next start opens the store again, and the same import then
        // stores the base.
        Store::open(api.dir.path()).unwrap();
        let (status, answer) = import_base(&api, &file, "base").await;
        assert_eq!(status, StatusCode::OK, "stop {stop}: {answer}");
        assert_same_bytes(&api, &answer, &file);
        assert_eq!(bases(&api).await, [answer], "stop {stop}");
    }
    // Before the copy, after it, after the checks, before the rename, after it,
    // and after the row.
    assert_eq!(rows, [0, 0, 0, 0, 0, 1]);
}

async fn an_import_under_a_stored_name_replaces_the_base(tool: Tool) {
    let api = Api::new(tool.program()).await;
    let first = api.dir.path().join("first.wim");
    tool.write_files(&first, WINPE, &[("/Windows/a.txt", 9)]);
    let second = api.dir.path().join("second.wim");
    tool.write_files(&second, WINPE, &[(EX_FILES[0], 9)]);
    let (_, before) = import_base(&api, &first, "base").await;

    let (status, answer) = import_base(&api, &second, "base").await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["report"]["bootmgfw_ex"], true);
    assert_eq!(bases(&api).await, [answer]);
    // The old blob stays in the store.
    assert_same_bytes(&api, &before, &first);
}

/// A check that did not end says nothing about the data, so the server failed
/// and the file is not refused.
#[tokio::test]
async fn a_base_that_the_tool_cannot_check_or_list_is_not_stored() {
    for (marker, found) in [
        ("<NOMEMORY/>", "check the image data: "),
        ("<UNREADABLE/>", "does not read"),
    ] {
        let api = Api::new(fake_wimlib_imagex()).await;
        let file = api.dir.path().join("winpe.wim");
        write_xml(&file, &[WINPE], marker);

        let (status, answer) = import_base(&api, &file, "base").await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
        let message = answer["failed"]["message"].as_str().unwrap();
        assert!(message.contains(found), "{message}");
        assert!(!message.contains("damaged"), "{message}");
        assert_eq!(bases(&api).await, [] as [Value; 0]);
        assert_eq!(api.blobs(), 0);
        assert_eq!(api.temporary_files(), 0);
    }
}

#[tokio::test]
async fn an_info_that_found_no_fault_with_the_file_answers_500() {
    for (marker, output) in FAILED_INFOS {
        let api = Api::new(fake_wimlib_imagex()).await;
        let file = api.dir.path().join("winpe.wim");
        write_xml(&file, &[WINPE], marker);

        let (status, answer) = import_base(&api, &file, "base").await;

        assert_failed_info(status, &answer, output);
        assert_eq!(bases(&api).await, [] as [Value; 0]);
        assert_eq!(api.blobs(), 0);
        assert_eq!(api.temporary_files(), 0);
    }
}

#[tokio::test]
async fn a_wrong_request_is_refused_with_its_field() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let file = api.image(Tool::Fake, "winpe.wim", &[WINPE]);
    let empty = api.image(Tool::Fake, "empty.wim", &[]);
    for (file, name, path) in [
        (Path::new("winpe.wim"), "base", "path"),
        (&empty, "base", "path"),
        (&file, "", "name"),
    ] {
        let (status, answer) = import_base(&api, file, name).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], path, "{answer}");
    }
    assert_eq!(bases(&api).await, [] as [Value; 0]);
}

#[tokio::test]
async fn the_routes_answer_only_loopback_and_only_json() {
    let api = Api::new(fake_wimlib_imagex()).await;
    let file = api.image(Tool::Fake, "winpe.wim", &[WINPE]);
    let body = json!({ "path": file, "name": "base" });
    let import = format!("{ADMIN}/winpe-bases/import");
    for (method, uri) in [
        (Method::GET, &format!("{ADMIN}/winpe-bases")),
        (Method::POST, &import),
    ] {
        let (status, _) = api
            .send_as(method, uri, &body, REMOTE, "application/json")
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    let (status, _) = api
        .send_as(Method::POST, &import, &body, LOOPBACK, "text/plain")
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

/// The names are those of real packages: in the ADK's `winpe.wim`
/// 10.0.26100.1, in its optional component CABs, and in the WinPE image of the
/// Windows 11 24H2 ESD.
#[test]
fn only_the_package_of_a_component_gives_its_name() {
    let neutral = "~31bf3856ad364e35~amd64~~10.0.26100.1.mum";
    for (package, component) in [
        ("WinPE-WMI-Package", Some("WinPE-WMI")),
        ("WinPE-Setup-Client-Package", Some("WinPE-Setup-Client")),
        ("WinPE-WDS-Tools-Package", Some("WinPE-WDS-Tools")),
        (
            "Microsoft-Windows-WinPE-FontSupport-JA-JP-Package",
            Some("WinPE-FontSupport-JA-JP"),
        ),
        (
            "Microsoft-Windows-WinPE-Fonts-Legacy-Package",
            Some("WinPE-Fonts-Legacy"),
        ),
        (
            "Microsoft-Windows-WinPE-GamingPeripherals-Package",
            Some("WinPE-GamingPeripherals"),
        ),
        ("WinPE-WMI-Package-admin", None),
        ("WinPE-WMI-Package-Wrapper", None),
        ("winpe-pppoe-package-printscan-deployment-package", None),
        ("WinPE-PPPoE-Package-printscan-deployment-Package", None),
        ("Microsoft-Windows-WinPE-Package", None),
        ("Microsoft-Windows-WinPE-Shell-Package", None),
        ("Microsoft-Hyper-V-WinPE-Drivers-Package", None),
    ] {
        let found = optional_component(&format!("{package}{neutral}"));
        assert_eq!(found.as_deref(), component, "{package}");
    }
    for file in [
        "WinPE-WMI-Package~31bf3856ad364e35~amd64~en-US~10.0.26100.1.mum",
        "WinPE-WMI-Package~31bf3856ad364e35~amd64~~10.0.26100.1.cat",
        "WinPE-WMI-Package.mum",
        "Packages",
    ] {
        assert_eq!(optional_component(file), None, "{file}");
    }
}

#[tokio::test]
async fn an_import_that_times_out_on_the_write_lock_gives_a_clear_error() {
    let dir = TestDir::create("winpe-bases-lock-timeout");
    let pool = db::open(dir.path()).await.unwrap();
    let stored = times_out_then_succeeds(&pool, "store a WinPE base", async |pool| {
        let report = Report {
            bootmgfw_ex: true,
            fonts_ex: false,
            optional_components: ["WinPE-WMI".to_owned()].into(),
        };
        let blob = Blob {
            sha256: crate::content::sha256_of(b"abc"),
            size: 3,
        };
        insert(
            pool,
            "base",
            26100,
            report,
            blob,
            OffsetDateTime::UNIX_EPOCH,
        )
        .await
    })
    .await;
    assert_eq!(list(&pool).await.unwrap(), [stored]);
    pool.close().await;
}

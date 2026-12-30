//! Tests of the import, which send requests to the router. Each test in
//! [`with_each_tool`]'s list runs with the fake 7-Zip and the fake
//! `wimlib-imagex`, on each OS. On Linux it also runs with the real ones, on a
//! small UDF ISO that `genisoimage` writes.

use std::path::PathBuf;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::os_images::tests::{
    ADMIN, ARM64, Api, Edition, LOOPBACK, PRO, REMOTE, SERVER_CORE, Tool, WINPE, with_each_tool,
};
use crate::testing::{TestDir, fake_7z, fake_wimlib_imagex, times_out_then_succeeds};

with_each_tool! {
    an_iso_gives_its_editions_its_base_and_its_boot_files
    an_iso_with_an_esd_imports_its_editions
    a_windows_10_iso_imports_its_editions_and_its_boot_wim_is_refused
    a_refused_edition_does_not_stop_the_base
    an_iso_without_some_of_its_files_says_which
    a_file_that_is_no_windows_iso_is_refused
}

/// Each boot file that the server keeps, in the order of the list, with the
/// fonts that the tests use.
const ALL_BOOT_FILES: [&str; 11] = [
    "boot/bcd",
    "boot/boot.sdi",
    "boot/etfsboot.com",
    "boot/fonts/wgl4_boot.ttf",
    "bootmgr",
    "bootmgr.efi",
    "efi/boot/bootx64.efi",
    "efi/microsoft/boot/bcd",
    "efi/microsoft/boot/efisys.bin",
    "efi/microsoft/boot/efisys_noprompt.bin",
    "efi/microsoft/boot/fonts/wgl4_boot.ttf",
];

/// The editions, the base, and the boot files of the ISO that most tests use.
const WINDOWS_11: (&[Edition], &[Edition], &[&str]) = (
    &[PRO, SERVER_CORE],
    &[WINPE],
    &[
        // Windows media writes these names in lowercase. The server takes any
        // letter case.
        "Boot/BCD",
        "boot/boot.sdi",
        "boot/etfsboot.com",
        "boot/fonts/wgl4_boot.ttf",
        "bootmgr",
        "BOOTMGR.EFI",
        "efi/boot/bootx64.efi",
        "efi/microsoft/boot/bcd",
        "efi/microsoft/boot/efisys.bin",
        "efi/microsoft/boot/efisys_noprompt.bin",
        "efi/microsoft/boot/fonts/wgl4_boot.ttf",
        // The server does not keep these.
        "boot/memtest.exe",
        "boot/fonts/readme.txt",
        "setup.exe",
    ],
);

async fn api(tool: Tool) -> Api {
    let seven_zip = match tool {
        Tool::Fake => fake_7z(),
        #[cfg(target_os = "linux")]
        Tool::Wimlib => "7z".into(),
    };
    Api::with_seven_zip(tool.program(), seven_zip).await
}

/// The bytes that a test's ISO holds in the file `path`.
fn bytes_of(path: &str) -> Vec<u8> {
    path.to_ascii_lowercase().into_bytes()
}

/// A new folder with the files of an ISO. `install` is the name of its
/// `sources/install` file.
fn media(
    api: &Api,
    tool: Tool,
    install: &str,
    (editions, boot_wim, boot_files): (&[Edition], &[Edition], &[&str]),
) -> PathBuf {
    let media = api.dir.path().join("media");
    let write = |path: &str, bytes: &[u8]| {
        let file = media.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    };
    write("sources/setup.dll", b"");
    // The real tool leaves its working files beside the image.
    for (name, images) in [(install, editions), ("boot.wim", boot_wim)] {
        if !images.is_empty() {
            let image = api.dir.path().join(name);
            tool.write_image(&image, images);
            std::fs::rename(image, media.join("sources").join(name)).unwrap();
        }
    }
    for path in boot_files {
        write(path, &bytes_of(path));
    }
    media
}

/// Writes an ISO that holds the files of the folder `media`, and returns its
/// path.
fn write_iso(api: &Api, tool: Tool, media: &Path) -> PathBuf {
    // A file name that a shell would split and expand.
    let iso = api.dir.path().join("my $(windows) & more.iso");
    match tool {
        Tool::Fake => {
            let mut files = BTreeMap::new();
            read_files(media, "", &mut files);
            std::fs::write(&iso, serde_json::to_vec(&files).unwrap()).unwrap();
        }
        // As Microsoft's ISOs do, this one shows its files only in the UDF
        // file system.
        #[cfg(target_os = "linux")]
        Tool::Wimlib => run_iso_tool("genisoimage", &["-udf", "-hide", "*"], media, &iso),
    }
    iso
}

/// Reads each file below `folder` into `files`, by its path after `prefix`.
fn read_files(folder: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
        if entry.file_type().unwrap().is_dir() {
            read_files(&entry.path(), &format!("{name}/"), files);
        } else {
            files.insert(name, std::fs::read(entry.path()).unwrap());
        }
    }
}

#[cfg(target_os = "linux")]
fn run_iso_tool(program: &str, options: &[&str], media: &Path, iso: &Path) {
    let output = std::process::Command::new(program)
        .args(options)
        .arg("-o")
        .args([iso, media])
        .output()
        .unwrap_or_else(|error| panic!("run {program}, which its own package installs: {error}"));
    assert!(output.status.success(), "{output:?}");
}

async fn editions(api: &Api, iso: &Path) -> (StatusCode, Value) {
    let body = json!({ "path": iso });
    api.send(Method::POST, &format!("{ADMIN}/isos/editions"), &body)
        .await
}

async fn import(api: &Api, iso: &Path, choices: &[(u32, &str)]) -> (StatusCode, Value) {
    let editions: Vec<Value> = choices
        .iter()
        .map(|(index, name)| json!({ "index": index, "name": name }))
        .collect();
    let body = json!({ "path": iso, "name": "media", "editions": editions });
    api.send(Method::POST, &format!("{ADMIN}/isos/import"), &body)
        .await
}

async fn list_of(api: &Api, route: &str) -> Vec<Value> {
    let (status, list) = api
        .send(Method::GET, &format!("{ADMIN}/{route}"), &Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    list.as_array().unwrap().clone()
}

/// Checks that the server holds nothing of an ISO.
async fn assert_nothing_stored(api: &Api) {
    for route in ["os-images", "winpe-bases", "isos"] {
        assert_eq!(list_of(api, route).await, [] as [Value; 0], "{route}");
    }
    assert_eq!(api.blobs(), 0);
    assert_eq!(api.temporary_files(), 0);
}

async fn an_iso_gives_its_editions_its_base_and_its_boot_files(tool: Tool) {
    let api = api(tool).await;
    let iso = write_iso(&api, tool, &media(&api, tool, "install.wim", WINDOWS_11));
    assert_whole_import(&api, &iso).await;
}

/// xorriso writes no UDF file system, so this ISO has only ISO 9660, as one
/// that an admin rebuilt can have.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_iso_with_no_udf_imports_too() {
    let tool = Tool::Wimlib;
    let api = api(tool).await;
    let iso = api.dir.path().join("iso9660.iso");
    let options = ["-as", "mkisofs", "-iso-level", "3", "-J", "-R"];
    let media = media(&api, tool, "install.wim", WINDOWS_11);
    run_iso_tool("xorriso", &options, &media, &iso);
    assert_whole_import(&api, &iso).await;
}

/// Lists and imports the editions of an ISO with the files of [`WINDOWS_11`],
/// and checks each part.
async fn assert_whole_import(api: &Api, iso: &Path) {
    let (status, answer) = editions(api, iso).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let names: Vec<&Value> = answer["editions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edition| &edition["name"])
        .collect();
    assert_eq!(names, [PRO.name, SERVER_CORE.name]);
    assert_nothing_stored(api).await;

    let (status, answer) = import(api, iso, &[(2, "server")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let images = api.list().await;
    assert_eq!(images.len(), 1);
    assert_eq!(
        answer["editions"],
        json!([{ "index": 2, "name": "server", "result": { "imported": images[0] } }])
    );
    assert_eq!(api.blob_editions(&images[0]).await, [SERVER_CORE.name]);

    let bases = list_of(api, "winpe-bases").await;
    assert_eq!(bases.len(), 1);
    assert_eq!(answer["winpe_base"], json!({ "imported": bases[0] }));
    assert_eq!(bases[0]["name"], "media");
    assert_eq!(bases[0]["version"], "10.0.26100");

    let isos = list_of(api, "isos").await;
    assert_eq!(isos.len(), 1);
    assert_eq!(answer["boot_files"], json!({ "imported": isos[0] }));
    assert_eq!(isos[0]["name"], "media");
    assert_eq!(isos[0]["path"], iso.to_str().unwrap());
    assert_eq!(isos[0]["missing_boot_files"], json!([]));
    assert!(isos[0]["imported_at"].as_i64().unwrap() > 0);
    let files = isos[0]["boot_files"].as_object().unwrap();
    let paths: Vec<&String> = files.keys().collect();
    assert_eq!(paths, ALL_BOOT_FILES);
    for (path, file) in files {
        let sha256 = file["sha256"].as_str().unwrap().parse().unwrap();
        let bytes = std::fs::read(api.store.path(&sha256)).unwrap();
        assert_eq!(bytes, bytes_of(path));
        assert_eq!(file["size"], bytes.len());
    }
    assert_eq!(api.temporary_files(), 0);
}

async fn an_iso_with_an_esd_imports_its_editions(tool: Tool) {
    let api = api(tool).await;
    let iso = write_iso(&api, tool, &media(&api, tool, "install.esd", WINDOWS_11));

    let (status, answer) = editions(&api, &iso).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["editions"][0]["name"], PRO.name);
    let (status, answer) = import(&api, &iso, &[(1, "pro")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let images = api.list().await;
    assert_eq!(answer["editions"][0]["result"]["imported"], images[0]);
    assert_eq!(api.blob_editions(&images[0]).await, [PRO.name]);
    assert_eq!(api.temporary_files(), 0);
}

async fn a_windows_10_iso_imports_its_editions_and_its_boot_wim_is_refused(tool: Tool) {
    let api = api(tool).await;
    let version = Some(["10", "0", "19041"]);
    let pro = Edition { version, ..PRO };
    let winpe = Edition { version, ..WINPE };
    let setup = Edition {
        name: "Windows Setup",
        ..winpe
    };
    let files = (&[pro][..], &[winpe, setup][..], WINDOWS_11.2);
    let iso = write_iso(&api, tool, &media(&api, tool, "install.wim", files));

    let (status, answer) = import(&api, &iso, &[(1, "w10")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["editions"][0]["result"]["imported"],
        api.list().await[0]
    );
    let message = answer["winpe_base"]["refused"]["message"].as_str().unwrap();
    assert!(
        message
            .contains("architecture `9`, version `10.0.19041`, and installation type `WindowsPE`"),
        "{message}"
    );
    assert_eq!(list_of(&api, "winpe-bases").await, [] as [Value; 0]);
    assert_eq!(
        answer["boot_files"]["imported"],
        list_of(&api, "isos").await[0]
    );
    assert_eq!(api.temporary_files(), 0);
}

async fn a_refused_edition_does_not_stop_the_base(tool: Tool) {
    let api = api(tool).await;
    let files = (&[ARM64][..], WINDOWS_11.1, WINDOWS_11.2);
    let iso = write_iso(&api, tool, &media(&api, tool, "install.wim", files));

    let (status, answer) = import(&api, &iso, &[(1, "arm")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let message = answer["editions"][0]["result"]["refused"]["message"]
        .as_str()
        .unwrap();
    assert!(message.contains("architecture `12`"), "{message}");
    assert_eq!(api.list().await, [] as [Value; 0]);
    assert_eq!(
        answer["winpe_base"]["imported"],
        list_of(&api, "winpe-bases").await[0]
    );
    assert_eq!(
        answer["boot_files"]["imported"],
        list_of(&api, "isos").await[0]
    );
}

async fn an_iso_without_some_of_its_files_says_which(tool: Tool) {
    let api = api(tool).await;
    let files = (&[PRO][..], &[][..], &["bootmgr"][..]);
    let iso = write_iso(&api, tool, &media(&api, tool, "install.wim", files));

    let (status, answer) = import(&api, &iso, &[(1, "pro")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["editions"][0]["result"]["imported"],
        api.list().await[0]
    );
    assert_eq!(
        answer["winpe_base"],
        json!({ "refused": { "message": "the ISO holds no `sources/boot.wim`" } })
    );
    let media = &answer["boot_files"]["imported"];
    assert_eq!(*media, list_of(&api, "isos").await[0]);
    assert_eq!(media["boot_files"].as_object().unwrap().len(), 1);
    assert_eq!(
        media["missing_boot_files"],
        json!([
            "boot/bcd",
            "boot/boot.sdi",
            "boot/etfsboot.com",
            "bootmgr.efi",
            "efi/boot/bootx64.efi",
            "efi/microsoft/boot/bcd",
            "efi/microsoft/boot/efisys.bin",
            "efi/microsoft/boot/efisys_noprompt.bin",
            "boot/fonts",
            "efi/microsoft/boot/fonts",
        ])
    );
}

async fn a_file_that_is_no_windows_iso_is_refused(tool: Tool) {
    let api = api(tool).await;
    let notes = api.dir.path().join("notes.iso");
    std::fs::write(&notes, "not an ISO\n").unwrap();
    let files = (&[][..], WINDOWS_11.1, WINDOWS_11.2);
    let no_editions = write_iso(&api, tool, &media(&api, tool, "install.wim", files));

    for (iso, found) in [
        (&notes, "Cannot open the file as archive"),
        (
            &no_editions,
            "holds no `sources/install.wim` and no `sources/install.esd`",
        ),
    ] {
        for (status, answer) in [
            editions(&api, iso).await,
            import(&api, iso, &[(1, "pro")]).await,
        ] {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
            assert_eq!(answer["refused"]["path"], "path");
            let message = answer["refused"]["message"].as_str().unwrap();
            assert!(message.contains(found), "{message}");
        }
    }
    assert_nothing_stored(&api).await;
}

#[tokio::test]
async fn a_failed_run_of_7_zip_answers_500_and_leaves_no_scratch_file() {
    for (marker, message) in [
        ("NOMEMORY", "the server could not list the ISO's files: "),
        ("FULLDISK", "the server could not extract the ISO's files: "),
    ] {
        let api = api(Tool::Fake).await;
        let media = media(&api, Tool::Fake, "install.wim", WINDOWS_11);
        std::fs::write(media.join(marker), "").unwrap();
        let iso = write_iso(&api, Tool::Fake, &media);

        for (status, answer) in [
            editions(&api, &iso).await,
            import(&api, &iso, &[(1, "pro")]).await,
        ] {
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
            let found = answer["failed"]["message"].as_str().unwrap();
            assert!(found.starts_with(message), "{found}");
            assert!(found.contains(". Its output: ERROR: "), "{found}");
        }
        assert_nothing_stored(&api).await;
    }
}

/// A client that closes the connection drops the call while 7-Zip runs.
#[tokio::test]
async fn a_dropped_import_leaves_no_scratch_file() {
    let api = api(Tool::Fake).await;
    let media = media(&api, Tool::Fake, "install.wim", WINDOWS_11);
    std::fs::write(media.join("HANG"), "").unwrap();
    let iso = write_iso(&api, Tool::Fake, &media);
    let folders = || {
        std::fs::read_dir(api.dir.path().join("content/tmp"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()
    };
    tokio::select! {
        answer = import(&api, &iso, &[(1, "pro")]) => panic!("{answer:?}"),
        () = wait_until(|| {
            folders().iter().any(|folder| folder.join("sources/install.wim").exists())
        }) => {}
    }
    wait_until(|| folders().is_empty()).await;
    assert_nothing_stored(&api).await;
}

async fn wait_until(done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed().as_secs() < 60, "it takes too long");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The files of a hostile ISO can name the same data, so that it extracts to
/// many times its size.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_iso_that_would_fill_the_disk_is_refused() {
    let api = api(Tool::Wimlib).await;
    let media = media(&api, Tool::Wimlib, "install.wim", WINDOWS_11);
    let font = media.join("boot/fonts/wgl4_boot.ttf");
    std::fs::write(&font, vec![7; 2_000_000]).unwrap();
    // genisoimage stores the data of hard links once.
    for number in 0..10 {
        let link = media.join(format!("boot/fonts/{number}.ttf"));
        std::fs::hard_link(&font, link).unwrap();
    }
    let iso = write_iso(&api, Tool::Wimlib, &media);
    assert!(std::fs::metadata(&iso).unwrap().len() < 10_000_000);

    for (status, answer) in [
        editions(&api, &iso).await,
        import(&api, &iso, &[(1, "pro")]).await,
    ] {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], "path");
        let message = answer["refused"]["message"].as_str().unwrap();
        assert!(message.contains("more than twice as many"), "{message}");
    }
    assert_nothing_stored(&api).await;
}

/// A link could name a file of the server's host, so the server follows none.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_link_or_a_folder_in_place_of_a_boot_file_counts_as_missing() {
    let api = api(Tool::Wimlib).await;
    let files = (WINDOWS_11.0, WINDOWS_11.1, &["bootmgr"][..]);
    let media = media(&api, Tool::Wimlib, "install.wim", files);
    std::fs::create_dir_all(media.join("boot/boot.sdi")).unwrap();
    std::fs::write(media.join("boot/boot.sdi/file"), "a file").unwrap();
    std::os::unix::fs::symlink("../bootmgr", media.join("boot/bcd")).unwrap();
    let iso = api.dir.path().join("links.iso");
    // Without `-J`, 7-Zip reads the links.
    let options = ["-as", "mkisofs", "-iso-level", "3", "-R"];
    run_iso_tool("xorriso", &options, &media, &iso);

    let (status, answer) = import(&api, &iso, &[(1, "pro")]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    let stored = &answer["boot_files"]["imported"];
    let files: Vec<&String> = stored["boot_files"].as_object().unwrap().keys().collect();
    assert_eq!(files, ["bootmgr"], "{answer}");
    let missing = stored["missing_boot_files"].as_array().unwrap();
    for path in ["boot/bcd", "boot/boot.sdi"] {
        assert!(missing.contains(&json!(path)), "{answer}");
    }
    assert_eq!(api.temporary_files(), 0);
}

#[tokio::test]
async fn a_missing_7_zip_answers_500_and_names_the_config_key() {
    let missing = "deployarr-no-such-tool".into();
    let api = Api::with_seven_zip(fake_wimlib_imagex(), missing).await;
    let media = media(&api, Tool::Fake, "install.wim", WINDOWS_11);
    let iso = write_iso(&api, Tool::Fake, &media);

    let (status, answer) = import(&api, &iso, &[(1, "pro")]).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    let message = answer["failed"]["message"].as_str().unwrap();
    assert!(message.contains("`seven_zip`"), "{message}");
    assert!(message.contains("`deployarr-no-such-tool`"), "{message}");
}

/// A crash leaves the scratch folder, and the next start deletes it.
#[tokio::test]
async fn the_next_start_deletes_a_scratch_folder() {
    let api = api(Tool::Fake).await;
    let dir = api.store.temp_folder();
    std::fs::create_dir(dir.path()).unwrap();
    std::fs::write(dir.path().join("install.wim"), "part of a WIM").unwrap();
    assert_eq!(api.temporary_files(), 1);
    Store::open(api.dir.path()).unwrap();
    assert_eq!(api.temporary_files(), 0);
}

#[tokio::test]
async fn a_wrong_request_is_refused_with_its_field() {
    let api = api(Tool::Fake).await;
    let media = media(&api, Tool::Fake, "install.wim", WINDOWS_11);
    let iso = write_iso(&api, Tool::Fake, &media);
    let uri = format!("{ADMIN}/isos/import");
    let pro = json!([{ "index": 1, "name": "pro" }]);
    for (iso, name, editions, path) in [
        (Path::new("windows.iso"), "media", &pro, "path"),
        (api.dir.path(), "media", &pro, "path"),
        (&iso, "", &pro, "name"),
        (&iso, "media", &json!([]), "editions"),
        (
            &iso,
            "media",
            &json!([{ "index": 1, "name": "a" }, { "index": 2, "name": "a" }]),
            "editions[1].name",
        ),
        (
            &iso,
            "media",
            &json!([{ "index": 3, "name": "a" }]),
            "editions[0].index",
        ),
    ] {
        let body = json!({ "path": iso, "name": name, "editions": editions });
        let (status, answer) = api.send(Method::POST, &uri, &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], path, "{answer}");
    }
    assert_nothing_stored(&api).await;
}

#[tokio::test]
async fn the_routes_answer_only_loopback_and_only_json() {
    let api = api(Tool::Fake).await;
    let body = json!({});
    for (method, path) in [
        (Method::GET, "isos"),
        (Method::POST, "isos/editions"),
        (Method::POST, "isos/import"),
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

#[tokio::test]
async fn an_import_that_times_out_on_the_write_lock_gives_a_clear_error() {
    let dir = TestDir::create("isos-lock-timeout");
    let pool = db::open(dir.path()).await.unwrap();
    let stored = times_out_then_succeeds(&pool, "store an ISO", async |pool| {
        let file = BootFile {
            sha256: crate::content::sha256_of(b"abc"),
            size: 3,
        };
        let files = [("bootmgr".to_owned(), file)].into();
        let path = "/srv/windows.iso".to_owned();
        insert(pool, "media", path, files, OffsetDateTime::UNIX_EPOCH).await
    })
    .await;
    assert_eq!(list(&pool).await.unwrap(), [stored]);
    pool.close().await;
}

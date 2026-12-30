//! Tests of the build, which send requests to the router. Each test in
//! [`with_each_tool`]'s list runs with the fake `wimlib-imagex`, and on Linux
//! also with the real one. Only the real one shows the data of the files.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use crate::drivers::DriverFolder;
use crate::os_images::tests::{
    ADMIN, Api, LOOPBACK, REMOTE, Tool, WINPE, with_each_tool, write_xml,
};
use crate::testing::{TestDir, fake_wimlib_imagex, times_out_then_succeeds};
use crate::tool::wimlib as wim_files;

const PASSWORD: &str = "hunter2-Sw0rdfish";
const EXE: &str = "agent.exe";
/// What each image holds in the agent's folder.
const AGENT: [&str; 2] = ["agent.toml", "deployarr-agent.exe"];

with_each_tool! {
    a_build_adds_the_agent_and_the_default_driver_set
    a_build_takes_the_classes_that_it_names_and_turns_f8_on
    a_recipe_gives_one_image_and_each_change_gives_another
    a_base_with_an_answer_file_at_its_root_is_refused
}

/// The agent files of a config file that also holds a password.
fn agent_files(dir: &Path) -> AgentFiles {
    std::fs::write(dir.join(EXE), "agent 1").unwrap();
    let config = format!(
        "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n\
         server_url = \"https://localhost:8443\"\nagent_exe = \"{EXE}\"\n\
         local_admin_password = \"{PASSWORD}\"\n"
    );
    crate::agent_files(&Config::parse(&config, dir).unwrap()).unwrap()
}

/// An API whose driver folder holds a package of each of five classes.
async fn api(program: PathBuf) -> Api {
    let api = Api::with_agent(program, agent_files).await;
    for (package, class) in [
        ("net/intel", "Net"),
        ("vmd", "SCSIAdapter"),
        ("ide", "hdc"),
        ("chipset", "System"),
        ("gpu", "Display"),
    ] {
        write_driver(&api, &format!("{package}/x64/driver.sys"), class);
        let inf = format!("[Version]\nClass={class}\n");
        write_driver(&api, &format!("{package}/driver.inf"), &inf);
    }
    scan(&api).await;
    api
}

fn write_driver(api: &Api, path: &str, text: &str) {
    let path = api.dir.path().join("drivers").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

async fn scan(api: &Api) {
    DriverFolder::new(Some(api.dir.path().join("drivers")))
        .scan(&api.pool, &api.store)
        .await
        .unwrap();
}

async fn import_base(api: &Api, file: &Path, name: &str) {
    let body = json!({ "path": file, "name": name });
    let uri = format!("{ADMIN}/winpe-bases/import");
    let (status, answer) = api.send(Method::POST, &uri, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// Imports a base that holds `files` and a file in `System32`.
async fn base_with(api: &Api, tool: Tool, name: &str, files: &[(&str, usize)]) {
    let file = api.dir.path().join(format!("{name}.wim"));
    let mut files = files.to_vec();
    files.push(("/Windows/System32/config.dat", 9));
    tool.write_files(&file, WINPE, &files);
    import_base(api, &file, name).await;
}

async fn send_build(api: &Api, body: &Value) -> (StatusCode, Value) {
    api.send(Method::POST, &format!("{ADMIN}/boot-images"), body)
        .await
}

async fn build_image(api: &Api, body: &Value) -> Value {
    let (status, answer) = send_build(api, body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

async fn images(api: &Api) -> Vec<Value> {
    let (status, list) = api
        .send(Method::GET, &format!("{ADMIN}/boot-images"), &Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    list.as_array().unwrap().clone()
}

/// The path of the blob that `image` names, after a check of its hash and
/// its size.
fn blob(api: &Api, image: &Value) -> PathBuf {
    let sha256 = image["sha256"].as_str().unwrap().parse().unwrap();
    let path = api.store.path(&sha256);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(sha256_of(&bytes), sha256);
    assert_eq!(image["size"], bytes.len());
    path
}

/// The entries of the agent's folder in `image`, by their paths in it.
async fn agent_folder(api: &Api, image: &Value) -> BTreeSet<String> {
    let program = api.importer().wimlib_imagex;
    let paths = wim_files::list(program, &blob(api, image), "/deployarr-agent")
        .await
        .unwrap();
    paths
        .iter()
        .map(|path| path.replace('\\', "/"))
        .filter_map(|path| Some(path.strip_prefix("/deployarr-agent/")?.to_owned()))
        // The real tool lists folders too.
        .filter(|path| path.contains('.') || path == "f8")
        .collect()
}

fn paths(packages: &[&str]) -> BTreeSet<String> {
    let drivers = packages.iter().flat_map(|package| {
        ["driver.inf", "x64/driver.sys"].map(|file| format!("drivers/{package}/{file}"))
    });
    AGENT.map(Into::into).into_iter().chain(drivers).collect()
}

async fn a_build_adds_the_agent_and_the_default_driver_set(tool: Tool) {
    let api = api(tool.program()).await;
    base_with(&api, tool, "adk", &[]).await;
    let base = api.dir.path().join("adk.wim");
    let base_blob = api.store.path(&sha256_of(&std::fs::read(&base).unwrap()));

    let image = build_image(&api, &json!({ "base": "adk" })).await;

    assert_eq!(
        agent_folder(&api, &image).await,
        paths(&["ide", "net/intel", "vmd"])
    );
    let program = api.importer().wimlib_imagex;
    for (path, held) in [
        ("/Windows/System32/winpeshl.ini", true),
        ("/Windows/System32/config.dat", true),
        ("/Unattend.xml", false),
        ("/Autounattend.xml", false),
    ] {
        let found = wim_files::exists(program, &blob(&api, &image), path).await;
        assert_eq!(found.unwrap(), held, "{path}");
    }
    assert_eq!(image["id"].as_str().unwrap().len(), 64);
    assert_eq!(image["base"], "adk");
    assert_eq!(image["driver_packages"], json!(["ide", "net/intel", "vmd"]));
    assert_eq!(image["f8"], false);
    assert!(image["built_at"].as_i64().unwrap() > 0);
    assert_eq!(images(&api).await, [image]);
    // The build left the stored base as it was.
    assert!(std::fs::read(base_blob).unwrap() == std::fs::read(base).unwrap());
    assert_eq!(api.temporary_files(), 0);
}

async fn a_build_takes_the_classes_that_it_names_and_turns_f8_on(tool: Tool) {
    let api = api(tool.program()).await;
    base_with(&api, tool, "adk", &[]).await;
    let body = json!({ "base": "adk", "driver_classes": ["net", "SYSTEM"], "f8": true });

    let image = build_image(&api, &body).await;

    let mut expected = paths(&["chipset", "net/intel"]);
    expected.insert("f8".to_owned());
    assert_eq!(agent_folder(&api, &image).await, expected);
    assert_eq!(image["driver_packages"], json!(["chipset", "net/intel"]));
    assert_eq!(image["f8"], true);

    let body = json!({ "base": "adk", "driver_classes": [] });
    let image = build_image(&api, &body).await;
    assert_eq!(agent_folder(&api, &image).await, paths(&[]));
}

async fn a_recipe_gives_one_image_and_each_change_gives_another(tool: Tool) {
    let api = api(tool.program()).await;
    base_with(&api, tool, "adk", &[]).await;
    let body = json!({ "base": "adk" });
    let first = build_image(&api, &body).await;
    let blobs = api.blobs();

    assert_eq!(build_image(&api, &body).await, first);
    // A package that the image does not hold is not in its recipe.
    write_driver(&api, "gpu/x64/driver.sys", "Display 2");
    scan(&api).await;
    assert_eq!(build_image(&api, &body).await, first);
    assert_eq!(images(&api).await, std::slice::from_ref(&first));
    // The driver file of the scan, and no image.
    assert_eq!(api.blobs(), blobs + 1);

    let mut ids = vec![first["id"].clone()];
    write_driver(&api, "vmd/x64/driver.sys", "SCSIAdapter 2");
    scan(&api).await;
    ids.push(build_image(&api, &body).await["id"].clone());
    std::fs::write(api.dir.path().join(EXE), "agent 2").unwrap();
    ids.push(build_image(&api, &body).await["id"].clone());
    let other = api.dir.path().join("other.wim");
    tool.write_files(&other, WINPE, &[("/Windows/other.txt", 9)]);
    import_base(&api, &other, "adk").await;
    ids.push(build_image(&api, &body).await["id"].clone());
    let body = json!({ "base": "adk", "f8": true });
    ids.push(build_image(&api, &body).await["id"].clone());

    let different: BTreeSet<&str> = ids.iter().filter_map(Value::as_str).collect();
    assert_eq!(different.len(), 5, "{ids:?}");
    assert_eq!(images(&api).await.len(), 5);
}

async fn a_base_with_an_answer_file_at_its_root_is_refused(tool: Tool) {
    let api = api(tool.program()).await;
    for (name, file) in [("mdt", "/unattend.xml"), ("auto", "/AutoUnattend.xml")] {
        base_with(&api, tool, name, &[(file, 9)]).await;
        let blobs = api.blobs();

        let (status, answer) = send_build(&api, &json!({ "base": name })).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(answer["refused"]["path"], "base");
        let message = answer["refused"]["message"].as_str().unwrap();
        assert!(message.contains("nattend.xml"), "{message}");
        assert_eq!(api.blobs(), blobs);
    }
    assert_eq!(images(&api).await, [] as [Value; 0]);
}

#[tokio::test]
async fn a_failed_tool_fails_the_build_with_its_output_and_stores_nothing() {
    for (marker, step, output) in [
        ("<FAIL/>", "export", "the export of a broken image failed"),
        (
            "<FULL/>",
            "add the files",
            "the update of a full disk failed",
        ),
    ] {
        let api = api(fake_wimlib_imagex()).await;
        let file = api.dir.path().join("base.wim");
        write_xml(&file, &[WINPE], marker);
        import_base(&api, &file, "adk").await;
        let blobs = api.blobs();

        let (status, answer) = send_build(&api, &json!({ "base": "adk" })).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
        let message = answer["failed"]["message"].as_str().unwrap();
        assert!(message.contains(step), "{message}");
        assert!(message.contains(output), "{message}");
        assert_eq!(images(&api).await, [] as [Value; 0]);
        assert_eq!(api.blobs(), blobs);
        assert_eq!(api.temporary_files(), 0);
    }
}

#[tokio::test]
async fn a_build_with_no_agent_or_no_server_url_names_the_config_key() {
    let no_url = |dir: &Path| {
        let config = "data_dir = \"data\"\nlisten = [\"127.0.0.1:0\"]\ncertificate_names = []\n";
        crate::agent_files(&Config::parse(config, dir).unwrap()).unwrap()
    };
    let no_exe = |dir: &Path| {
        let files = agent_files(dir);
        std::fs::remove_file(&files.exe).unwrap();
        files
    };
    for (api, key) in [
        (
            Api::with_agent(fake_wimlib_imagex(), no_url).await,
            "`server_url`",
        ),
        (
            Api::with_agent(fake_wimlib_imagex(), no_exe).await,
            "`agent_exe`",
        ),
    ] {
        base_with(&api, Tool::Fake, "adk", &[]).await;

        let (status, answer) = send_build(&api, &json!({ "base": "adk" })).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
        let message = answer["failed"]["message"].as_str().unwrap();
        assert!(message.contains(key), "{message}");
        assert_eq!(images(&api).await, [] as [Value; 0]);
    }
}

#[tokio::test]
async fn an_unknown_base_is_refused() {
    let api = api(fake_wimlib_imagex()).await;
    let (status, answer) = send_build(&api, &json!({ "base": "none" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["refused"]["path"], "base");
}

#[tokio::test]
async fn the_routes_answer_only_loopback_and_only_json() {
    let api = api(fake_wimlib_imagex()).await;
    let uri = format!("{ADMIN}/boot-images");
    let body = json!({ "base": "adk" });
    for method in [Method::GET, Method::POST] {
        let (status, _) = api
            .send_as(method, &uri, &body, REMOTE, "application/json")
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = api
        .send_as(Method::POST, &uri, &body, LOOPBACK, "text/plain")
        .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn a_build_that_times_out_on_the_write_lock_gives_a_clear_error() {
    let dir = TestDir::create("boot-images-lock-timeout");
    let pool = db::open(dir.path()).await.unwrap();
    let image = BootImage {
        id: sha256_of(b"recipe"),
        base: "adk".to_owned(),
        base_sha256: sha256_of(b"base"),
        driver_packages: ["net".to_owned()].into(),
        f8: true,
        sha256: sha256_of(b"image"),
        size: 5,
        built_at: 7,
    };
    times_out_then_succeeds(&pool, "store a boot image", async |pool| {
        insert(pool, &image).await
    })
    .await;
    assert_eq!(list(&pool).await.unwrap(), [image]);
    pool.close().await;
}

/// What only the real tool shows: the data of the files, and the header of
/// the image.
#[cfg(target_os = "linux")]
mod real {
    use super::*;
    use crate::os_images::tests::{PRO, capture, wimlib as run_wimlib};

    /// Extracts the first image of `image` to a new folder.
    fn extract(api: &Api, image: &Value) -> PathBuf {
        let folder = api.dir.path().join("extracted");
        let to = format!("--dest-dir={}", folder.display());
        run_wimlib(&["extract", blob(api, image).to_str().unwrap(), "1", &to]);
        folder
    }

    /// The lines of the header that `wimlib-imagex info` prints for `wim`.
    fn header(wim: &Path) -> BTreeMap<String, String> {
        run_wimlib(&["info", wim.to_str().unwrap(), "--header"])
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
            .collect()
    }

    /// Checks that `image` holds one image, that it is the boot image, and
    /// that its data is LZX and not solid.
    fn assert_bootable(api: &Api, image: &Value) {
        let wim = blob(api, image);
        let header = header(&wim);
        assert_eq!(header["Image Count"], "1");
        assert_eq!(header["Boot Index"], "1");
        // The version of a WIM that is not solid. A solid one has 0xe00.
        assert_eq!(header["Version"], "0x10d00");
        let info = run_wimlib(&["info", wim.to_str().unwrap()]);
        let lzx = |line: &str| line.starts_with("Compression:") && line.ends_with(" LZX");
        assert!(info.lines().any(lzx), "{info}");
    }

    #[tokio::test]
    async fn the_image_holds_the_data_of_each_file_and_no_password() {
        let api = api(Tool::Wimlib.program()).await;
        // The base's own file has another letter case.
        base_with(
            &api,
            Tool::Wimlib,
            "adk",
            &[("/Windows/System32/WinPEshl.ini", 9)],
        )
        .await;

        let image = build_image(&api, &json!({ "base": "adk", "f8": true })).await;

        let folder = extract(&api, &image);
        let read = |path: &str| std::fs::read_to_string(folder.join(path)).unwrap();
        assert_eq!(
            read("Windows/System32/winpeshl.ini"),
            "[LaunchApps]\r\n%SYSTEMDRIVE%\\deployarr-agent\\deployarr-agent.exe, winpe\r\n"
        );
        assert!(!folder.join("Windows/System32/WinPEshl.ini").exists());
        assert_eq!(read("Windows/System32/config.dat"), "xxxxxxxxx");
        assert_eq!(read("deployarr-agent/deployarr-agent.exe"), "agent 1");
        let config = agent_files(api.dir.path()).config.unwrap();
        assert_eq!(read("deployarr-agent/agent.toml"), config);
        assert!(config.contains("https://localhost:8443"), "{config}");
        assert_eq!(read("deployarr-agent/f8"), "");
        for (package, class) in [("net/intel", "Net"), ("vmd", "SCSIAdapter"), ("ide", "hdc")] {
            let package = format!("deployarr-agent/drivers/{package}");
            assert_eq!(read(&format!("{package}/x64/driver.sys")), class);
            assert!(read(&format!("{package}/driver.inf")).ends_with(&format!("Class={class}\n")));
        }
        // The config file holds the password, and the CA's key is beside its
        // certificate. The image gets neither.
        for path in [
            "Windows/System32/winpeshl.ini",
            "deployarr-agent/agent.toml",
        ] {
            let text = read(path);
            assert!(!text.contains(PASSWORD), "{path}");
            assert!(!text.contains("PRIVATE KEY"), "{path}");
            assert!(!text.contains("password"), "{path}");
        }
        let root: BTreeSet<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(root, ["Windows".into(), "deployarr-agent".into()].into());
    }

    /// The `boot.wim` of a Windows ISO starts Windows Setup, its image 2.
    #[tokio::test]
    async fn a_base_of_two_images_gives_its_first_image_and_starts_it() {
        let api = api(Tool::Wimlib.program()).await;
        let file = api.dir.path().join("boot.wim");
        capture(&file, &[WINPE, PRO], |edition, dir| {
            std::fs::write(dir.join("edition.txt"), edition.name).unwrap();
        });
        run_wimlib(&["info", file.to_str().unwrap(), "2", "--boot"]);
        assert_eq!(header(&file)["Boot Index"], "2");
        import_base(&api, &file, "iso").await;

        let image = build_image(&api, &json!({ "base": "iso" })).await;

        assert_bootable(&api, &image);
        let folder = extract(&api, &image);
        let edition = std::fs::read_to_string(folder.join("edition.txt")).unwrap();
        assert_eq!(edition, WINPE.name);
        assert!(folder.join("deployarr-agent/deployarr-agent.exe").exists());
    }

    /// The test helper writes a `.esd` file with solid LZMS compression.
    #[tokio::test]
    async fn a_solid_base_and_one_with_no_boot_index_each_give_a_bootable_lzx_image() {
        for (name, version) in [("solid.esd", "0xe00"), ("plain.wim", "0x10d00")] {
            let api = api(Tool::Wimlib.program()).await;
            let file = api.image(Tool::Wimlib, name, &[WINPE]);
            assert_eq!(header(&file)["Version"], version);
            assert_eq!(header(&file)["Boot Index"], "0");
            import_base(&api, &file, "base").await;

            let image = build_image(&api, &json!({ "base": "base" })).await;

            assert_bootable(&api, &image);
            assert!(extract(&api, &image).join("edition.txt").exists());
        }
    }
}

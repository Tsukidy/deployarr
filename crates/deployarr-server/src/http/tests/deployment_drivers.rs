use super::*;

const NET_INF: &str = "[Version]\r\nSignature=\"$WINDOWS NT$\"\r\nClass=Net\r\n";
const DISK_INF: &str = "[Version]\r\nSignature=\"$WINDOWS NT$\"\r\nClass=SCSIAdapter\r\n";

/// The packages `NetKVM/w11` and `viostor`.
const TWO_PACKAGES: &[(&str, &str)] = &[
    ("NetKVM/w11/netkvm.inf", NET_INF),
    ("NetKVM/w11/x64/netkvm.sys", "net driver"),
    ("viostor/viostor.inf", DISK_INF),
];

/// A server with the sequence `W11`, whose `apply_drivers` step can be
/// changed, and a driver folder.
struct Fixture {
    api: Api,
    dir: TestDir,
}

impl Fixture {
    /// A server that scanned a driver folder with `files`, and holds the
    /// records of [`PC_MAC`] and [`OTHER_MAC`]. `step` is the sequence's
    /// `apply_drivers` step, or `None` for a sequence without one.
    async fn new(label: &str, files: &[(&str, &str)], step: Option<Value>) -> Self {
        let api = Api::with_inputs(label, false, inputs_with_one_image()).await;
        let fixture = Self {
            api,
            dir: TestDir::create(label),
        };
        fixture.save_sequence(step).await;
        fixture.api.create_record_for(PC_MAC).await;
        fixture.api.create_record_for(OTHER_MAC).await;
        fixture.scan(files).await;
        fixture
    }

    /// Saves a version of `W11` that applies an image and then runs `step`.
    async fn save_sequence(&self, step: Option<Value>) {
        let mut document: Value = serde_json::from_str(&sequence_json("W11", "W11", 1)).unwrap();
        let children = document["root"]["children"].as_array_mut().unwrap();
        let mut image = children[0].clone();
        image["step"]["meta"]["id"] = json!("00000000-0000-4000-8000-000000000003");
        image["step"]["action"] = json!({ "apply_os_image": { "image": "win11-24h2-pro-x64" } });
        children.push(image);
        children.extend(step);
        let (status, answer) = self.api.save(&document.to_string()).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    /// Makes `files` the whole driver folder, and scans it.
    async fn scan(&self, files: &[(&str, &str)]) {
        let folder = self.dir.path().join("drivers");
        if folder.exists() {
            std::fs::remove_dir_all(&folder).unwrap();
        }
        std::fs::create_dir(&folder).unwrap();
        for (path, text) in files {
            let path = path
                .split('/')
                .fold(folder.clone(), |dir, name| dir.join(name));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        DriverFolder::new(Some(folder))
            .scan(&self.api.pool, &self.api.store)
            .await
            .unwrap();
    }
}

fn apply_drivers(selection: &str, enabled: bool) -> Option<Value> {
    Some(json!({ "step": {
        "meta": {
            "id": "00000000-0000-4000-8000-000000000004",
            "name": "Drivers",
            "enabled": enabled,
            "continue_on_error": false,
        },
        "run_in": "win_pe",
        "action": { "apply_drivers": { "selection": selection } },
    } }))
}

fn package(name: &str, files: &[(&str, &str)]) -> Value {
    let files: Vec<Value> = files
        .iter()
        .map(|(path, text)| {
            json!({
                "path": path,
                "sha256": content::sha256_of(text.as_bytes()).to_string(),
                "size": text.len(),
            })
        })
        .collect();
    json!({ "name": name, "files": files })
}

/// What an answer holds for [`TWO_PACKAGES`].
fn two_packages() -> Value {
    json!([
        package(
            "NetKVM/w11",
            &[("netkvm.inf", NET_INF), ("x64/netkvm.sys", "net driver")]
        ),
        package("viostor", &[("viostor.inf", DISK_INF)]),
    ])
}

#[tokio::test]
async fn an_apply_drivers_step_gets_every_package_for_each_selection() {
    let fixture = Fixture::new("http-drivers-selection", TWO_PACKAGES, None).await;
    for (selection, mac) in [
        ("auto", PC_MAC),
        ("profile", OTHER_MAC),
        ("profile_all", D_MAC),
    ] {
        fixture.save_sequence(apply_drivers(selection, true)).await;
        if mac == D_MAC {
            fixture.api.create_record_for(D_MAC).await;
        }
        let registered = fixture.api.registered(&[mac]).await;
        assert_eq!(registered["drivers"], two_packages(), "{selection}");
    }
}

#[tokio::test]
async fn a_program_without_an_enabled_apply_drivers_step_gets_no_packages() {
    let fixture = Fixture::new("http-drivers-none", TWO_PACKAGES, None).await;
    let without = fixture.api.registered(&[PC_MAC]).await;
    assert_eq!(without.get("drivers"), None);

    fixture.save_sequence(apply_drivers("auto", false)).await;
    let disabled = fixture.api.registered(&[OTHER_MAC]).await;
    assert_eq!(disabled.get("drivers"), None);
}

#[tokio::test]
async fn a_later_scan_changes_only_the_packages_of_new_deployments() {
    let fixture = Fixture::new(
        "http-drivers-later-scan",
        TWO_PACKAGES,
        apply_drivers("auto", true),
    )
    .await;
    let first = fixture.api.registered(&[PC_MAC]).await;

    fixture
        .scan(&[
            ("viostor/viostor.inf", DISK_INF),
            ("viostor/new.sys", "new"),
        ])
        .await;

    // The agent has made no call, so the same deployment answers again.
    let (status, again) = fixture.api.register(&[PC_MAC]).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let again = &again["registered"];
    assert_eq!(again["deployment_id"], first["deployment_id"]);
    assert_eq!(again["drivers"], two_packages());
    let new = fixture.api.registered(&[OTHER_MAC]).await;
    assert_eq!(
        new["drivers"],
        json!([package(
            "viostor",
            &[("new.sys", "new"), ("viostor.inf", DISK_INF)]
        )])
    );
    // A file that left the folder stays readable for the first deployment
    // only.
    let gone = content::sha256_of(b"net driver").to_string();
    for (registered, expected) in [(again, StatusCode::OK), (&new, StatusCode::NOT_FOUND)] {
        let (status, _) = fixture
            .api
            .blob_of(
                &registered["deployment_id"],
                &gone,
                Some(&bearer_of(registered)),
            )
            .await;
        assert_eq!(status, expected);
    }
}

#[tokio::test]
async fn a_drivers_file_downloads_with_the_deployments_own_credential() {
    let fixture = Fixture::new(
        "http-drivers-blob",
        TWO_PACKAGES,
        apply_drivers("auto", true),
    )
    .await;
    let mine = fixture.api.registered(&[PC_MAC]).await;
    let other = fixture.api.registered(&[OTHER_MAC]).await;
    let id = &mine["deployment_id"];
    let sha256 = mine["drivers"][0]["files"][1]["sha256"].as_str().unwrap();

    for refused in [None, Some(bearer_of(&other))] {
        let (status, _) = fixture.api.blob_of(id, sha256, refused.as_deref()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        fixture
            .api
            .blob_of(id, sha256, Some(&bearer_of(&mine)))
            .await,
        (StatusCode::OK, b"net driver".to_vec())
    );
}

#[tokio::test]
async fn a_folder_whose_only_inf_is_rejected_gives_no_package() {
    let fixture = Fixture::new(
        "http-drivers-rejected",
        &[
            ("disc/autorun.inf", "[autorun]\r\nopen=setup.exe\r\n"),
            ("disc/setup.exe", "setup"),
        ],
        apply_drivers("auto", true),
    )
    .await;

    let registered = fixture.api.registered(&[PC_MAC]).await;

    assert_eq!(registered.get("drivers"), None);
    assert!(
        registered["program"].to_string().contains("apply_drivers"),
        "{registered}"
    );
}

#[tokio::test]
async fn packages_that_cannot_be_stored_leave_no_deployment() {
    let fixture = Fixture::new(
        "http-drivers-transaction",
        TWO_PACKAGES,
        apply_drivers("auto", true),
    )
    .await;
    sqlx::query(
        "CREATE TRIGGER refuse BEFORE INSERT ON deployment_driver_files \
         WHEN NEW.package = 'viostor' BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&fixture.api.pool)
    .await
    .unwrap();

    let (status, _) = fixture.api.register(&[PC_MAC]).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fixture.api.deployments().await, []);
}

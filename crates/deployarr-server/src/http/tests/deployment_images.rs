use super::*;
use crate::os_images::tests::{Edition, PRO, Tool};
use crate::os_images::{Choice, Importer, Outcome};

const SERVER: Edition = Edition {
    name: "Windows Server 2025 Standard",
    edition_id: Some("ServerStandard"),
    installation_type: Some("Server"),
    ..PRO
};
const CUSTOM: Edition = Edition {
    name: "Custom",
    edition_id: None,
    ..PRO
};
const WINRE_SIZE: usize = 1000;
/// `winre.wim` and 250 MB.
const RECOVERY_SIZE: u64 = 262_145_000;

impl Api {
    /// Imports `edition` as the image `name`, with the fake `wimlib-imagex`.
    async fn import(&self, name: &str, edition: Edition, winre: bool) {
        let source = TestDir::create("http-images-source");
        let file = source.path().join("install.wim");
        let files: &[_] = if winre {
            &[("/Windows/System32/Recovery/winre.wim", WINRE_SIZE)]
        } else {
            &[]
        };
        Tool::Fake.write_files(&file, edition, files);
        let importer = Importer {
            pool: &self.pool,
            store: &self.store,
            wimlib_imagex: &Tool::Fake.program(),
        };
        let choice = Choice {
            index: 1,
            name: name.parse().unwrap(),
        };
        let done = importer
            .import(&file, &[choice], OffsetDateTime::now_utc())
            .await
            .unwrap();
        assert!(matches!(done[0].result, Outcome::Imported(_)), "{done:?}");
    }

    /// Saves the sequence `W11` with these steps, each a condition and an
    /// action, after its `partition_disk` step, and stores a record for each
    /// of [`PC_MAC`] and [`OTHER_MAC`].
    async fn pre_stage(&self, steps: &[(Value, Value)]) {
        let mut document: Value = serde_json::from_str(&sequence_json("W11", "W11", 1)).unwrap();
        let children = document["root"]["children"].as_array_mut().unwrap();
        for (at, (condition, action)) in steps.iter().enumerate() {
            let mut step = children[0].clone();
            step["step"]["meta"]["id"] = json!(format!("00000000-0000-4000-8000-1{at:011}"));
            step["step"]["meta"]["condition"] = condition.clone();
            step["step"]["action"] = action.clone();
            if action.get("run_powershell").is_some() {
                step["step"]["run_in"] = json!("full_os");
            }
            children.push(step);
        }
        let (status, answer) = self.save(&document.to_string()).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        self.create_record_for(PC_MAC).await;
        self.create_record_for(OTHER_MAC).await;
    }

    /// Downloads `range` of a deployment's blob.
    async fn blob_range(
        &self,
        registered: &Value,
        sha256: &str,
        range: &str,
    ) -> (StatusCode, Vec<u8>) {
        let id = registered["deployment_id"].as_str().unwrap();
        let request = Request::builder()
            .uri(format!("{AGENT_API}/deployments/{id}/blobs/{sha256}"))
            .header(header::AUTHORIZATION, bearer_of(registered))
            .header(header::RANGE, range)
            .body(Body::empty())
            .unwrap();
        self.agent(request).await
    }
}

fn apply(image: &str) -> (Value, Value) {
    (Value::Null, json!({ "apply_os_image": { "image": image } }))
}

/// The `check_readiness` step of an answer's program.
fn readiness(registered: &Value) -> ReadinessChecks {
    let program: Program = serde_json::from_value(registered["program"].clone()).unwrap();
    program
        .instrs()
        .iter()
        .find_map(|instr| match instr {
            Instr::Exec {
                action: BuiltinAction::CheckReadiness { checks },
                ..
            } => Some(checks.clone()),
            Instr::Enter { .. } | Instr::Exec { .. } => None,
        })
        .unwrap()
}

#[tokio::test]
async fn a_program_with_two_images_under_a_condition_gets_both() {
    let api = Api::new("http-images-two", false).await;
    api.import("server", SERVER, true).await;
    api.import("custom", CUSTOM, false).await;
    api.import("unused", PRO, true).await;
    let is_server = json!({ "var": { "name": "IsServer", "test": "exists" } });
    let not_server = json!({ "not": is_server });
    api.pre_stage(&[
        (is_server.clone(), apply("server").1),
        (not_server, apply("custom").1),
        // An image that two steps name is one entry.
        (is_server, apply("server").1),
    ])
    .await;
    let stored = crate::os_images::list(&api.pool).await.unwrap();
    let stored = |name: &str| {
        let image = stored.iter().find(|image| image.name.as_str() == name);
        image.unwrap()
    };

    let registered = api.registered(&[PC_MAC]).await;

    assert_eq!(
        registered["images"],
        json!([
            {
                "name": "server",
                "sha256": stored("server").sha256,
                "size": stored("server").size,
                "installation_type": "server",
                "build": 26100,
                "edition_id": "ServerStandard",
                "recovery_partition_size": RECOVERY_SIZE,
            },
            {
                "name": "custom",
                "sha256": stored("custom").sha256,
                "size": stored("custom").size,
                "installation_type": "client",
                "build": 26100,
                "edition_id": null,
                "recovery_partition_size": null,
            },
        ])
    );
    // The agent has made no call, so the same deployment answers again.
    let (status, again) = api.register(&[PC_MAC]).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        again["registered"]["deployment_id"],
        registered["deployment_id"]
    );
    assert_eq!(again["registered"]["images"], registered["images"]);
}

#[tokio::test]
async fn an_image_imported_again_or_deleted_changes_only_new_deployments() {
    let api = Api::new("http-images-again", false).await;
    api.import("current", PRO, true).await;
    api.pre_stage(&[
        (Value::Null, json!({ "check_readiness": {} })),
        apply("current"),
    ])
    .await;
    let first = api.registered(&[PC_MAC]).await;
    assert_eq!(first["images"][0]["edition_id"], "Professional");
    let defaults = ReadinessDefaults::default();
    assert_ne!(defaults.windows_11.disk, defaults.server.disk);
    assert_eq!(readiness(&first).disk, Some(defaults.windows_11.disk));

    api.import("current", SERVER, false).await;

    let second = api.registered(&[OTHER_MAC]).await;
    assert_eq!(second["images"][0]["name"], "current");
    assert_eq!(second["images"][0]["edition_id"], "ServerStandard");
    assert_eq!(second["images"][0]["recovery_partition_size"], Value::Null);
    assert_ne!(second["images"][0]["sha256"], first["images"][0]["sha256"]);
    // The plan takes the defaults of the new image's kind.
    assert_eq!(readiness(&second).disk, Some(defaults.server.disk));

    // The server offers no delete of an image yet.
    sqlx::query("DELETE FROM os_images")
        .execute(&api.pool)
        .await
        .unwrap();
    let (status, again) = api.register(&[PC_MAC]).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let again = &again["registered"];
    assert_eq!(again["images"], first["images"]);
    let sha256 = first["images"][0]["sha256"].as_str().unwrap();
    let (status, bytes) = api
        .blob_of(&again["deployment_id"], sha256, Some(&bearer_of(again)))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content::sha256_of(&bytes).to_string(), sha256);
}

#[tokio::test]
async fn an_image_downloads_in_ranges_with_the_deployments_own_credential() {
    let api = Api::new("http-images-blob", false).await;
    api.import("w11", PRO, true).await;
    api.pre_stage(&[apply("w11")]).await;
    let mine = api.registered(&[PC_MAC]).await;
    // The other PC's deployment has another image.
    api.import("w11", SERVER, true).await;
    let other = api.registered(&[OTHER_MAC]).await;
    let sha256 = mine["images"][0]["sha256"].as_str().unwrap();
    let size = mine["images"][0]["size"].as_u64().unwrap();

    let (status, mut whole) = api.blob_range(&mine, sha256, "bytes=0-99").await;
    assert_eq!((status, whole.len()), (StatusCode::PARTIAL_CONTENT, 100));
    let (status, rest) = api.blob_range(&mine, sha256, "bytes=100-").await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    whole.extend(rest);
    assert_eq!(whole.len() as u64, size);
    assert_eq!(content::sha256_of(&whole).to_string(), sha256);

    let others = bearer_of(&other);
    for refused in [None, Some(others.as_str())] {
        let (status, _) = api.blob_of(&mine["deployment_id"], sha256, refused).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = api
        .blob_of(&other["deployment_id"], sha256, Some(&others))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_program_that_names_a_missing_image_fails_the_deployment() {
    let api = Api::new("http-images-missing", false).await;
    api.import("w11", PRO, true).await;
    api.pre_stage(&[apply("w11")]).await;
    sqlx::query("DELETE FROM os_images")
        .execute(&api.pool)
        .await
        .unwrap();

    let (status, answer) = api.register(&[PC_MAC]).await;

    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let error = answer["failed"]["error"].as_str().unwrap();
    assert!(error.contains("the server holds no image `w11`"), "{error}");
}

#[tokio::test]
async fn images_that_cannot_be_stored_leave_no_deployment() {
    let api = Api::new("http-images-transaction", false).await;
    api.import("one", PRO, true).await;
    api.import("two", CUSTOM, true).await;
    let (status, _) = api.upload("scripts/append.ps1", APPEND, LOOPBACK_V4).await;
    assert_eq!(status, StatusCode::CREATED);
    let script = json!({ "run_powershell": { "script": "scripts/append.ps1", "args": [] } });
    api.pre_stage(&[apply("one"), apply("two"), (Value::Null, script)])
        .await;
    sqlx::query(
        "CREATE TRIGGER refuse BEFORE INSERT ON deployment_images \
         WHEN NEW.name = 'two' BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(&api.pool)
    .await
    .unwrap();

    let (status, _) = api.register(&[PC_MAC]).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(api.deployments().await, []);
    let rows: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM deployment_content) \
         + (SELECT count(*) FROM deployment_images)",
    )
    .fetch_one(&api.pool)
    .await
    .unwrap();
    assert_eq!(rows, 0);

    sqlx::query("DROP TRIGGER refuse")
        .execute(&api.pool)
        .await
        .unwrap();
    let registered = api.registered(&[PC_MAC]).await;
    assert_eq!(registered["manifest"].as_array().unwrap().len(), 1);
    assert_eq!(registered["images"].as_array().unwrap().len(), 2);
}

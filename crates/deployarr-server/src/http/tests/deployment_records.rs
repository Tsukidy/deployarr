use super::*;
use deployarr_core::store::{Sensitivity, SetSource, Vars};

const UNKNOWN: &str = "00000000-0000-4000-8000-0000000000ff";
const ROUTES: [&str; 3] = ["variables", "facts", "log"];

impl Api {
    /// Reads the route `route` under a registered deployment.
    async fn record(&self, registered: &Value, route: &str) -> (StatusCode, String) {
        let id = registered["deployment_id"].as_str().unwrap();
        self.get(&format!("/deployments/{id}/{route}")).await
    }

    /// Reads `route`, expects 200, and returns the JSON of the answer.
    async fn record_json(&self, registered: &Value, route: &str) -> Value {
        let (status, body) = self.record(registered, route).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    async fn send_log(&self, registered: &Value, log: &[u8]) {
        let bearer = bearer_of(registered);
        let id = &registered["deployment_id"];
        let (status, _) = self
            .report(Method::PUT, id, "log", log, None, Some(&bearer))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
}

#[tokio::test]
async fn the_variables_have_their_values_and_sources_while_and_after_the_deployment_runs() {
    let api = Api::with_record(
        "http-records-variables",
        r#"[{"name": "TimeZone", "value": "UTC"}]"#,
        json!([
            { "name": "OSDComputerName", "value": { "scalar": "PC-042" } },
            { "name": "Applications", "value": { "list": ["7zip", "Firefox"] } },
        ]),
    )
    .await;
    let registered = api.registered_with(&json!({ "make": "Contoso" })).await;
    let pre_staged = json!({ "lookup": "pre_staged" });
    let expected = json!([
        { "name": "Applications", "secret": false, "value": { "list": ["7zip", "Firefox"] },
          "source": pre_staged },
        { "name": "Make", "secret": false, "value": { "scalar": "Contoso" }, "source": "fact" },
        { "name": "OSDComputerName", "secret": false, "value": { "scalar": "PC-042" },
          "source": pre_staged },
        { "name": "TimeZone", "secret": false, "value": { "scalar": "UTC" },
          "source": "sequence_default" },
    ]);

    assert_eq!(api.record_json(&registered, "variables").await, expected);
    api.send_result(&registered, &json!("succeeded")).await;
    assert_eq!(api.reported(&registered).await.0, "succeeded");
    assert_eq!(api.record_json(&registered, "variables").await, expected);
}

#[tokio::test]
async fn the_facts_show_each_unknown_one_while_and_after_the_deployment_runs() {
    let api = Api::with_record("http-records-facts", "[]", json!([])).await;
    let mut sent = every_fact();
    sent["tpm_version"] = Value::Null;
    sent["disks"][0]["bus_type"] = Value::Null;
    let mut expected = sent.clone();
    // The agent leaves this one out, which also means unknown.
    sent.as_object_mut().unwrap().remove("sku");
    expected["sku"] = Value::Null;
    let expected = json!({ "facts": expected });
    let registered = api.registered_with(&sent).await;

    assert_eq!(api.record_json(&registered, "facts").await, expected);
    api.send_result(&registered, &json!({ "failed": { "reason": "x" } }))
        .await;
    assert_eq!(api.reported(&registered).await.0, "failed");
    assert_eq!(api.record_json(&registered, "facts").await, expected);
}

#[tokio::test]
async fn the_facts_are_null_when_the_agent_sent_none() {
    let api = Api::with_record("http-records-no-facts", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    assert_eq!(
        api.record_json(&registered, "facts").await,
        json!({ "facts": null })
    );
}

#[tokio::test]
async fn the_log_is_the_uploaded_bytes_and_404_before_the_upload() {
    let api = Api::with_record("http-records-log", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    let id = registered["deployment_id"].as_str().unwrap();
    let uri = format!("{ADMIN_API}/deployments/{id}/log");
    let (status, _) = api.record(&registered, "log").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The agent sends the end of a long log, which can start inside a
    // character.
    let running = b"\xA9 step 1\r\n";
    api.send_log(&registered, running).await;
    let answer = api.call(Method::GET, &uri, b"", LOOPBACK_V4).await;
    assert_eq!(answer, (StatusCode::OK, running.to_vec()));

    api.send_result(&registered, &json!("succeeded")).await;
    let whole = b"step 1\r\nstep 2\r\n";
    api.send_log(&registered, whole).await;
    let answer = api.call(Method::GET, &uri, b"", LOOPBACK_V4).await;
    assert_eq!(answer, (StatusCode::OK, whole.to_vec()));
}

#[tokio::test]
async fn no_answer_holds_a_secrets_value() {
    let api = Api::with_record("http-records-secret", "[]", json!([])).await;
    let registered = api.registered_with(&every_fact()).await;
    api.send_log(&registered, b"step 1\r\n").await;
    // The server sets one secret variable at most, so the test stores these
    // itself:
    // one that replaced an earlier value, and plain copies of both values.
    let mut vars = Vars::new();
    for (name, value, sensitivity) in [
        ("AdminPassword", "0ld-S3cret", Sensitivity::Secret),
        ("AdminPassword", "N3w-S3cret", Sensitivity::Secret),
        ("Copy", "old 0ld-S3cret, new N3w-S3cret", Sensitivity::Plain),
    ] {
        vars.set(name.parse().unwrap(), value, sensitivity, SetSource::Rule)
            .unwrap();
    }
    let copies = vec!["plain".to_owned(), "N3w-S3cret".to_owned()];
    vars.set(
        "Copies".parse().unwrap(),
        copies,
        Sensitivity::Plain,
        SetSource::Rule,
    )
    .unwrap();
    sqlx::query("UPDATE deployments SET variables = ?")
        .bind(serde_json::to_string(&vars).unwrap())
        .execute(&api.pool)
        .await
        .unwrap();

    assert_eq!(
        api.record_json(&registered, "variables").await,
        json!([
            { "name": "AdminPassword", "secret": true, "source": "rule" },
            { "name": "Copies", "secret": false, "value": { "list": ["plain", "████████"] },
              "source": "rule" },
            { "name": "Copy", "secret": false,
              "value": { "scalar": "old ████████, new ████████" }, "source": "rule" },
        ])
    );
    for ended in [false, true] {
        if ended {
            api.send_result(&registered, &json!("succeeded")).await;
        }
        for route in ROUTES {
            let (status, body) = api.record(&registered, route).await;
            assert_eq!(status, StatusCode::OK, "{route}");
            assert!(!body.contains("S3cret"), "{route}: {body}");
        }
    }
}

#[tokio::test]
async fn an_unknown_deployment_has_no_records() {
    let api = Api::with_record("http-records-unknown", "[]", json!([])).await;
    api.registered(&[PC_MAC]).await;
    for id in [UNKNOWN, "not-an-id"] {
        for route in ROUTES {
            let (status, _) = api.get(&format!("/deployments/{id}/{route}")).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{id} {route}");
        }
    }
}

#[tokio::test]
async fn the_record_routes_refuse_a_remote_client_by_default() {
    let api = Api::with_record("http-records-remote", "[]", json!([])).await;
    let registered = api.registered(&[PC_MAC]).await;
    api.send_log(&registered, b"step 1\r\n").await;
    let id = registered["deployment_id"].as_str().unwrap();
    for route in ROUTES {
        let path = format!("/deployments/{id}/{route}");
        for (from, expected) in [
            (LOOPBACK_V4, StatusCode::OK),
            (REMOTE_V4, StatusCode::FORBIDDEN),
            (REMOTE_V6, StatusCode::FORBIDDEN),
        ] {
            let (status, _) = api.send(Method::GET, &path, "", from).await;
            assert_eq!(status, expected, "{route} from {from}");
        }
    }
}

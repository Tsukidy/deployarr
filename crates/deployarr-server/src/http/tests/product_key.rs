use super::*;
use deployarr_core::store::Vars;

/// Microsoft's KMS client setup key for Windows 11 Pro.
const KEY: &str = "W269N-WFGWX-YVC9B-4J6C9-T83GX";
const READY: &str = r#"[{"name": "EndState", "value": "ReadyToUse"}]"#;

/// The sequence `W11` with one script step and these defaults, and with an
/// `activate_windows` step whose `enabled` is `activate`, or with none.
fn sequence(default_vars: &str, activate: Option<bool>) -> String {
    let mut sequence: Value =
        serde_json::from_str(&script_sequence_json("W11", default_vars)).unwrap();
    if let Some(enabled) = activate {
        let children = sequence["root"]["children"].as_array_mut().unwrap();
        children.push(json!({ "step": {
            "meta": {
                "id": "00000000-0000-4000-8000-000000000003",
                "name": "Activate",
                "enabled": enabled,
                "continue_on_error": false,
            },
            "run_in": "full_os",
            "action": { "activate_windows": { "online": false } },
        } }));
    }
    sequence.to_string()
}

/// The answer that asks for the key, with `error` as the server writes it.
fn asks(error: Option<&str>) -> Value {
    let mut answer = json!({ "prompt": { "spec": {
        "id": "product-key",
        "title": "Windows product key",
        "field": [{
            "key": "product_key",
            "label": "Type the product key from the PC's sticker, with a - between its five groups",
            "pattern": "[A-Za-z0-9]{5}(-[A-Za-z0-9]{5}){4}",
            "max_len": 29,
        }],
    } } });
    if let Some(error) = error {
        answer["prompt"]["error"] = json!(error);
    }
    answer
}

impl Api {
    /// An API whose record for [`PC_MAC`] has these variables, on
    /// [`sequence`].
    async fn activating(default_vars: &str, activate: Option<bool>, variables: Value) -> Self {
        let api = Self::with_record("http-product-key", default_vars, variables).await;
        let (status, answer) = api.save(&sequence(default_vars, activate)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        api
    }

    /// Registers from `environment` with this `answers` value.
    async fn answered_in(&self, environment: Option<&str>, answers: Value) -> (StatusCode, Value) {
        let mut body: Value = serde_json::from_str(&registration(&[PC_MAC])).unwrap();
        if let Some(environment) = environment {
            body["environment"] = json!(environment);
        }
        body["answers"] = answers;
        self.register_body(&body.to_string(), "application/json")
            .await
    }

    /// Registers from WinPE with this `answers` value.
    async fn answered(&self, answers: Value) -> (StatusCode, Value) {
        self.answered_in(Some("win_pe"), answers).await
    }

    /// Registers from WinPE with [`KEY`], and expects a new running
    /// deployment.
    async fn activated(&self) -> Value {
        let (status, answer) = self.answered(json!({ "product_key": KEY })).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        answer["registered"].clone()
    }

    /// Reads an admin route under a deployment that `answer` names.
    async fn admin(&self, answer: &Value, route: &str) -> Value {
        let id = answer["deployment_id"].as_str().unwrap();
        let (status, body) = self.get(&format!("/deployments/{id}/{route}")).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        serde_json::from_str(&body).unwrap()
    }
}

#[tokio::test]
async fn the_first_registration_gets_the_prompt_and_the_second_one_the_program() {
    // The record's own value never replaces the typed key.
    let record = json!([{ "name": "ProductKey", "value": { "scalar": "from the record" } }]);
    for variables in [json!([]), record] {
        let api = Api::activating(READY, Some(true), variables).await;

        let (status, answer) = api.register_in(Some("win_pe")).await;

        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer, asks(None));
        assert!(api.deployments().await.is_empty());

        let registered = api.activated().await;

        assert_eq!(registered["program"]["sequence_id"], "W11");
        let (value, source) = var(&registered, "ProductKey");
        assert_eq!(
            (value, source),
            (&json!({ "scalar": KEY }), &json!("prompt"))
        );
        assert_eq!(
            api.admin(&registered, "secrets").await,
            json!([{ "name": "ProductKey", "value": { "scalar": KEY }, "source": "prompt" }])
        );
        assert_eq!(api.deployments().await.len(), 1);

        // A repeat after a crash needs no answer again.
        let (status, again) = api.register_in(Some("win_pe")).await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(
            again["registered"]["deployment_id"],
            registered["deployment_id"]
        );
        assert_eq!(var(&again["registered"], "ProductKey").0, value);
    }
}

#[tokio::test]
async fn a_wrong_key_gets_the_prompt_again_with_an_error_and_stores_nothing() {
    let api = Api::activating(READY, Some(true), json!([])).await;
    let pattern = "The whole value must match the pattern [A-Za-z0-9]{5}(-[A-Za-z0-9]{5}){4}";
    let too_long = "The value has 30 characters, and at most 29 are allowed.";
    for (key, error) in [
        (KEY.replace('-', " "), pattern),
        (KEY.replace('-', ""), pattern),
        (KEY[..28].to_owned(), pattern),
        (String::new(), pattern),
        (format!("{KEY}X"), too_long),
    ] {
        let (status, answer) = api.answered(json!({ "product_key": key })).await;

        assert_eq!(status, StatusCode::OK, "{key}: {answer}");
        assert_eq!(answer, asks(Some(error)), "{key}");
        assert!(api.deployments().await.is_empty(), "{key}");
    }
}

#[tokio::test]
async fn an_answer_that_no_prompt_asks_for_is_refused_without_its_text() {
    let unknown = "an answer names a field that no prompt for this PC has";
    let form = "the answers are an object of a field's key and its text";
    let lower = KEY.to_lowercase().replace('-', "");
    for (activate, answers, message) in [
        (true, json!({ "order_no": KEY }), unknown),
        (
            true,
            json!({ "product_key": KEY, "order_no": "1" }),
            unknown,
        ),
        (true, json!({ lower.as_str(): "1" }), unknown),
        (false, json!({ "product_key": KEY }), unknown),
        (true, json!(KEY), form),
        (true, json!([KEY]), form),
        (true, json!({ KEY: "1" }), form),
        (true, json!({ "product_key": [KEY] }), form),
        (true, json!({ "product_key": { KEY: KEY } }), form),
    ] {
        let api = Api::activating(READY, activate.then_some(true), json!([])).await;

        let (status, answer) = api.answered(answers.clone()).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answers}");
        assert_eq!(
            answer,
            json!({ "unreadable": { "path": "answers", "message": message } }),
            "{answers}"
        );
        assert!(api.deployments().await.is_empty(), "{answers}");
    }
}

#[tokio::test]
async fn a_sequence_that_does_not_activate_gets_no_prompt() {
    for activate in [None, Some(false)] {
        let api = Api::activating(READY, activate, json!([])).await;

        let (status, answer) = api.register_in(Some("win_pe")).await;

        assert_eq!(status, StatusCode::CREATED, "{activate:?}: {answer}");
        assert!(answer["registered"].is_object(), "{activate:?}: {answer}");
    }
}

#[tokio::test]
async fn a_running_windows_fails_with_an_error_that_names_the_missing_key() {
    // An agent that names no environment counts as one in a running Windows.
    for environment in [Some("full_os"), None] {
        let api = Api::activating("[]", Some(true), json!([])).await;

        let (status, answer) = api.register_in(environment).await;

        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let error = answer["failed"]["error"].as_str().unwrap();
        assert!(
            error.contains("needs a product key in `ProductKey`"),
            "{error}"
        );
        let bad = json!({ "product_key": format!("{KEY}X") });
        let (status, again) = api.answered_in(environment, bad).await;
        assert_eq!((status, again), (StatusCode::OK, answer));
        assert_eq!(api.deployments().await.len(), 1);
    }
}

#[tokio::test]
async fn a_sequence_that_does_not_plan_fails_with_no_prompt() {
    let api = Api::activating(READY, Some(true), json!([])).await;
    // An add-on step saves with a warning, and nothing expands it.
    let mut document: Value = serde_json::from_str(&sequence(READY, Some(true))).unwrap();
    document["root"]["children"][0]["step"]["action"] = json!({ "add_on": {
        "addon": "acme.autopilot", "kind": "register", "config_version": 1, "config": {},
    } });
    let (status, answer) = api.save(&document.to_string()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");

    let (status, answer) = api.answered(json!({ "product_key": KEY })).await;

    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let error = answer["failed"]["error"].as_str().unwrap();
    assert!(error.contains("does not plan"), "{error}");
}

/// The engine redacts each event with the variables that the server sent, so
/// the test does the same before it reports.
#[tokio::test]
async fn no_error_event_or_admin_answer_but_the_secrets_holds_the_key() {
    // Defaults that copy the key, one into a variable whose error names its
    // value.
    let copies = r#"[{"name": "EndState", "value": "ReadyToUse"},
                     {"name": "OSDComputerName", "value": "%ProductKey%"}]"#;
    let api = Api::activating(copies, Some(true), json!([])).await;
    let (status, answer) = api.answered(json!({ "product_key": KEY })).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let error = answer["failed"]["error"].as_str().unwrap();
    assert!(error.contains("OSDComputerName"), "{error}");
    assert!(!answer.to_string().contains(KEY), "{answer}");

    api.save(&sequence(
        r#"[{"name": "EndState", "value": "ReadyToUse"},
            {"name": "Copy", "value": "key %ProductKey%"}]"#,
        Some(true),
    ))
    .await;
    let registered = api.activated().await;
    let vars: Vars = serde_json::from_value(registered["variables"].clone()).unwrap();
    assert!(!format!("{vars:?}").contains(&format!("\"{KEY}\"")));
    let line = format!("slmgr /ipk {KEY}");
    let redacted = vars.redactor().redact(&line).into_owned();
    let batch = log_batch(&[1], &redacted);
    assert_eq!(
        api.send_events(&registered, &batch).await,
        StatusCode::NO_CONTENT
    );
    api.send_result(&registered, &json!({ "failed": { "reason": redacted } }))
        .await;

    let mut paths = vec![
        "/deployments".to_owned(),
        "/pre-staged-records".to_owned(),
        "/task-sequences".to_owned(),
    ];
    for deployment in [&answer["failed"], &registered] {
        let id = deployment["deployment_id"].as_str().unwrap();
        paths.extend(
            ["events", "variables", "facts"].map(|route| format!("/deployments/{id}/{route}")),
        );
        let secrets = api.admin(deployment, "secrets").await;
        assert_eq!(secrets[0]["value"], json!({ "scalar": KEY }));
    }
    for path in paths {
        let (status, body) = api.get(&path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(!body.contains(KEY), "{path}: {body}");
    }
    let mut stream = api.stream("/deployments/stream", None).await;
    let (_, listed) = stream.next().await;
    assert!(!listed.to_string().contains(KEY), "{listed}");
}

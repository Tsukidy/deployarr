use super::*;
use deployarr_core::store::Vars;

const PASSWORD: &str = "hunter2-Sw0rdfish";
const READY: &str = r#"[{"name": "EndState", "value": "ReadyToUse"}]"#;
const CUSTOMER: &str = r#"[{"name": "EndState", "value": "CustomerOobe"}]"#;
/// The variable that an earlier build stored with the account's name.
const OLD: &str = "LocalAdminPassword";

impl Api {
    /// An API whose record for [`PC_MAC`] has these variables, on a sequence
    /// with these defaults, and whose config file holds `keys`.
    async fn with_account(keys: &str, default_vars: &str, variables: Value) -> Self {
        let mut api = Self::with_record("http-local-admin", default_vars, variables).await;
        api.restart(keys);
        api
    }

    /// The same server after a start with `keys` in its config file.
    fn restart(&mut self, keys: &str) {
        self.state.local_admin = testing::local_admin(keys);
        self.router = router(self.state.clone());
    }

    /// Registers from `environment`, expects `status`, and returns the
    /// answer.
    async fn answer_in(&self, environment: Option<&str>, status: StatusCode) -> Value {
        let (got, answer) = self.register_in(environment).await;
        assert_eq!(got, status, "{answer}");
        answer
    }

    /// Registers from WinPE, and expects a new running deployment.
    async fn planned(&self) -> Value {
        self.answer_in(Some("win_pe"), StatusCode::CREATED).await["registered"].clone()
    }

    /// Reads an admin route under a deployment that `answer` names, expects
    /// 200, and returns the body.
    async fn read(&self, answer: &Value, route: &str) -> String {
        let id = answer["deployment_id"].as_str().unwrap();
        let (status, body) = self.get(&format!("/deployments/{id}/{route}")).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        body
    }

    async fn secrets(&self, answer: &Value) -> Value {
        serde_json::from_str(&self.read(answer, "secrets").await).unwrap()
    }

    /// Registers from WinPE, and gives the stored deployment the form that an
    /// earlier build stored, with the account's password.
    async fn planned_by_an_earlier_build(&self) -> Value {
        let mut registered = self.planned().await;
        let variables = &mut registered["variables"];
        let vars = variables["vars"].as_array_mut().unwrap();
        let name = vars.iter().position(|var| var["name"] == "LocalAdminName");
        let [_, password] = old_account();
        vars.insert(name.unwrap() + 1, password);
        sqlx::query("UPDATE deployments SET variables = ?")
            .bind(variables.to_string())
            .execute(&self.pool)
            .await
            .unwrap();
        registered
    }
}

/// The variables of the local admin account in a `registered` answer, each
/// as the store writes it.
fn account(registered: &Value) -> Vec<Value> {
    let vars = registered["variables"]["vars"].as_array().unwrap();
    vars.iter()
        .filter(|var| var["name"] == "LocalAdminName" || var["name"] == OLD)
        .cloned()
        .collect()
}

/// What [`account`] gives for this name.
fn account_of(name: &str) -> [Value; 1] {
    [
        json!({ "name": "LocalAdminName", "value": { "scalar": name },
             "sensitivity": "plain", "source": "server" }),
    ]
}

/// What [`account`] gives for a deployment of an earlier build.
fn old_account() -> [Value; 2] {
    let [name] = account_of("LocalAdmin");
    [
        name,
        json!({ "name": OLD, "value": { "scalar": PASSWORD },
                "sensitivity": "secret", "source": "server" }),
    ]
}

#[tokio::test]
async fn a_ready_to_use_deployment_gets_its_program_and_no_password() {
    let api = Api::with_account("", READY, json!([])).await;
    let registered = api.planned().await;
    assert!(registered["program"].is_object(), "{registered}");
    assert_eq!(account(&registered), account_of("LocalAdmin"));
    assert_eq!(api.secrets(&registered).await, json!([]));
    let variables = api.read(&registered, "variables").await;
    assert!(variables.contains("LocalAdminName"), "{variables}");
    assert!(!variables.contains(OLD), "{variables}");
}

#[tokio::test]
async fn deployments_share_the_account_until_the_config_changes() {
    let mut api = Api::with_account("", READY, json!([])).await;
    let mut accounts = Vec::new();
    let mut deployments = Vec::new();
    for keys in ["", "", "local_admin_name = \"Help Desk\""] {
        api.restart(keys);
        let registered = api.planned().await;
        accounts.push(account(&registered));
        api.end(&registered["deployment_id"]).await;
        deployments.push(registered);
    }
    let old = account_of("LocalAdmin");
    assert_eq!(accounts, [old.clone(), old, account_of("Help Desk")]);
    // The first deployment still holds the account that it got.
    let variables = api.read(&deployments[0], "variables").await;
    assert!(variables.contains("\"LocalAdmin\""), "{variables}");
}

#[tokio::test]
async fn a_repeated_registration_answers_the_stored_account_after_the_config_changed() {
    let mut api = Api::with_account("", READY, json!([])).await;
    let first = api.planned().await;
    api.restart("local_admin_name = \"Other\"");
    let answer = api.answer_in(Some("win_pe"), StatusCode::OK).await;
    let again = &answer["registered"];
    assert_eq!(again["deployment_id"], first["deployment_id"]);
    assert_eq!(account(again), account_of("LocalAdmin"));
}

#[tokio::test]
async fn a_deployment_that_an_earlier_build_stored_with_the_password_still_reads() {
    let api = Api::with_account("", READY, json!([])).await;
    let first = api.planned_by_an_earlier_build().await;
    let answer = api.answer_in(Some("win_pe"), StatusCode::OK).await;
    let again = &answer["registered"];
    assert_eq!(again["deployment_id"], first["deployment_id"]);
    assert_eq!(account(again), old_account());
    // The PC's next deployment has no password.
    api.end(&again["deployment_id"]).await;
    let next = api.planned().await;
    assert_eq!(account(&next), account_of("LocalAdmin"));
    assert_eq!(api.secrets(&next).await, json!([]));
}

#[tokio::test]
async fn customer_oobe_and_a_running_windows_get_no_account() {
    for (defaults, environment) in [
        (CUSTOMER, Some("win_pe")),
        (READY, Some("full_os")),
        (READY, None),
        ("[]", Some("full_os")),
    ] {
        let api = Api::with_account("", defaults, json!([])).await;
        let answer = api.answer_in(environment, StatusCode::CREATED).await;
        let registered = &answer["registered"];
        assert!(
            registered.is_object(),
            "{defaults} {environment:?}: {answer}"
        );
        assert_eq!(account(registered), [] as [Value; 0], "{defaults}");
        assert_eq!(api.secrets(registered).await, json!([]));
    }
}

#[tokio::test]
async fn a_record_or_a_default_that_names_the_account_fails_the_deployment() {
    // Names ignore case.
    for spelled in ["LocalAdminName", "localadminname"] {
        for environment in [Some("win_pe"), Some("full_os"), None] {
            let in_record = json!([
                { "name": spelled, "value": { "scalar": PASSWORD } },
                { "name": "EndState", "value": { "scalar": "ReadyToUse" } },
            ]);
            let in_default = json!([
                { "name": "EndState", "value": "ReadyToUse" },
                { "name": spelled, "value": PASSWORD },
            ]);
            for (defaults, variables, place) in [
                ("[]".to_owned(), in_record, "the pre-staged record"),
                (in_default.to_string(), json!([]), "default_vars[1]"),
            ] {
                let api = Api::with_account("", &defaults, variables).await;
                let answer = api.answer_in(environment, StatusCode::CREATED).await;
                let error = format!(
                    "{place} sets `LocalAdminName`, and only the server sets it, from its config file"
                );
                assert_eq!(answer["failed"]["error"], error);
                let failed = &answer["failed"];
                assert!(!api.read(failed, "variables").await.contains(PASSWORD));
                assert_eq!(api.secrets(failed).await, json!([]));
            }
        }
    }
}

#[tokio::test]
async fn the_secrets_route_answers_the_password_to_loopback_only() {
    let api = Api::with_account("", READY, json!([])).await;
    let registered = api.planned_by_an_earlier_build().await;
    let id = registered["deployment_id"].as_str().unwrap();
    let expected = json!([{ "name": OLD, "value": { "scalar": PASSWORD },
                            "source": "server" }]);
    assert_eq!(api.secrets(&registered).await, expected);
    // Before the end and after it.
    api.send_result(&registered, &json!("succeeded")).await;
    assert_eq!(api.secrets(&registered).await, expected);

    let path = format!("/deployments/{id}/secrets");
    for from in [REMOTE_V4, REMOTE_V6] {
        let (status, body) = api.send(Method::GET, &path, "", from).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!body.contains(PASSWORD));
    }
    let request = Request::builder()
        .uri(format!("{ADMIN_API}{path}"))
        .body(Body::empty())
        .unwrap();
    let (_, headers, _) = api.agent_from(request, LOOPBACK_V4).await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    for unknown in ["00000000-0000-4000-8000-0000000000ff", "not-an-id"] {
        let (status, _) = api.get(&format!("/deployments/{unknown}/secrets")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let variables: Value = serde_json::from_str(&api.read(&registered, "variables").await).unwrap();
    let shown = |name: &str| {
        let all = variables.as_array().unwrap();
        all.iter().find(|var| var["name"] == name).cloned().unwrap()
    };
    assert_eq!(
        shown(OLD),
        json!({ "name": OLD, "secret": true, "source": "server" })
    );
    assert_eq!(
        shown("LocalAdminName"),
        json!({ "name": "LocalAdminName", "secret": false, "value": { "scalar": "LocalAdmin" },
                "source": "server" })
    );
}

/// A plan that fails after the check stores no account, and a changed name
/// does not make its repeat a new failure.
#[tokio::test]
async fn a_failed_plan_stores_no_account() {
    let mut api = Api::with_account("", READY, json!([])).await;
    sqlx::query("DELETE FROM content_library")
        .execute(&api.pool)
        .await
        .unwrap();
    let answer = api.answer_in(Some("win_pe"), StatusCode::CREATED).await;
    let variables = api.read(&answer["failed"], "variables").await;
    assert!(!variables.contains("LocalAdmin"), "{variables}");
    api.restart("local_admin_name = \"Other\"");
    let again = api.answer_in(Some("win_pe"), StatusCode::OK).await;
    assert_eq!(again, answer);
}

/// The engine redacts each event with the variables that the server sent, so
/// the test does the same before it reports.
#[tokio::test]
async fn no_event_and_no_admin_answer_but_the_secrets_holds_the_password() {
    let api = Api::with_account("", READY, json!([])).await;
    let registered = api.planned_by_an_earlier_build().await;
    let vars: Vars = serde_json::from_value(registered["variables"].clone()).unwrap();
    assert!(!format!("{vars:?}").contains(PASSWORD));
    let line = format!("net user LocalAdmin {PASSWORD}");
    let redacted = vars.redactor().redact(&line).into_owned();
    assert_eq!(redacted, "net user LocalAdmin ████████");
    let status = api
        .send_events(&registered, &log_batch(&[1], &redacted))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let reason = json!({ "failed": { "reason": redacted } });
    api.send_result(&registered, &reason).await;

    let id = registered["deployment_id"].as_str().unwrap();
    for path in [
        "/deployments".to_owned(),
        format!("/deployments/{id}/events"),
        format!("/deployments/{id}/variables"),
        format!("/deployments/{id}/facts"),
        "/check-inputs".to_owned(),
        "/pre-staged-records".to_owned(),
    ] {
        let (status, body) = api.get(&path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(!body.contains(PASSWORD), "{path}: {body}");
    }
    let mut stream = api.stream("/deployments/stream", None).await;
    let (_, listed) = stream.next().await;
    assert!(!listed.to_string().contains(PASSWORD), "{listed}");
}

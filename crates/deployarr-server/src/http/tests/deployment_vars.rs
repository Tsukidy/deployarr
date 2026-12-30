use super::*;

const END_STATE: &str = r#"[{"name": "EndState", "value": "ReadyToUse"}]"#;

impl Api {
    /// Registers [`PC_MAC`] with this `environment`, or with none named, and
    /// returns the answer.
    pub(super) async fn register_in(&self, environment: Option<&str>) -> (StatusCode, Value) {
        let mut body: Value = serde_json::from_str(&registration(&[PC_MAC])).unwrap();
        if let Some(environment) = environment {
            body["environment"] = json!(environment);
        }
        self.register_body(&body.to_string(), "application/json")
            .await
    }

    /// Registers from `environment`, and expects a running deployment.
    async fn assert_plans(&self, environment: Option<&str>, case: &str) {
        let (status, answer) = self.register_in(environment).await;
        assert_eq!(status, StatusCode::CREATED, "{case}: {answer}");
        assert!(answer["registered"].is_object(), "{case}: {answer}");
        assert_eq!(self.stored().await, [("running".to_owned(), None)]);
    }

    /// Registers from `environment` twice, and expects one Failed deployment
    /// with `error` in the store and in both answers.
    async fn assert_fails(&self, environment: Option<&str>, error: &str) {
        let (status, first) = self.register_in(environment).await;
        assert_eq!(status, StatusCode::CREATED, "{first}");
        assert_eq!(first["failed"]["error"], error);
        let (status, second) = self.register_in(environment).await;
        assert_eq!((status, &second), (StatusCode::OK, &first));
        assert_eq!(
            self.stored().await,
            [("failed".to_owned(), Some(error.to_owned()))]
        );
    }

    /// The state and the error of each stored deployment.
    async fn stored(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT state, error FROM deployments")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

/// A record's variable `name`.
fn one_var(name: &str, value: &str) -> Value {
    json!([{ "name": name, "value": { "scalar": value } }])
}

/// The defaults of a sequence that sets `name`.
fn one_default(name: &str, value: &str) -> String {
    json!([{ "name": name, "value": value }]).to_string()
}

#[tokio::test]
async fn each_end_state_plans_from_win_pe() {
    for value in ["ReadyToUse", "CustomerOobe"] {
        let api = Api::with_record("http-vars-end", "[]", one_var("EndState", value)).await;
        api.assert_plans(Some("win_pe"), value).await;
        let (_, environment) = api.stored_facts().await;
        assert_eq!(environment.as_deref(), Some("win_pe"));
    }
}

#[tokio::test]
async fn a_misspelled_end_state_fails_in_every_environment() {
    let error = r#"`EndState` accepts only `ReadyToUse`, `CustomerOobe`, not "ReadyForUse""#;
    for environment in [Some("win_pe"), Some("full_os"), None] {
        let api = Api::with_record(
            "http-vars-end-wrong",
            END_STATE,
            one_var("EndState", "ReadyForUse"),
        )
        .await;
        api.assert_fails(environment, error).await;
    }
}

#[tokio::test]
async fn an_unset_end_state_fails_from_win_pe_only() {
    let error =
        "`EndState` is not set, and a deployment from WinPE needs `ReadyToUse` or `CustomerOobe`";
    // An empty value counts as unset.
    for variables in [json!([]), one_var("EndState", "")] {
        let api = Api::with_record("http-vars-end-unset", "[]", variables.clone()).await;
        api.assert_fails(Some("win_pe"), error).await;
        for environment in [Some("full_os"), None] {
            let api = Api::with_record("http-vars-end-none", "[]", variables.clone()).await;
            api.assert_plans(environment, "no EndState").await;
        }
    }
}

#[tokio::test]
async fn the_join_profile_is_unset_or_workgroup() {
    for variables in [json!([]), one_var("JoinProfile", "Workgroup")] {
        let case = variables.to_string();
        let api = Api::with_record("http-vars-join", END_STATE, variables).await;
        api.assert_plans(Some("win_pe"), &case).await;
    }
    let variables = one_var("JoinProfile", "Head office");
    let api = Api::with_record("http-vars-join-wrong", END_STATE, variables).await;
    api.assert_fails(
        Some("win_pe"),
        r#"`JoinProfile` accepts only `Workgroup`, not "Head office""#,
    )
    .await;
}

#[tokio::test]
async fn an_oobe_variable_outside_its_set_fails() {
    let api = Api::with_record(
        "http-vars-oobe",
        END_STATE,
        one_var("HideEULAPage", "false"),
    )
    .await;
    api.assert_plans(Some("win_pe"), "HideEULAPage").await;
    for (name, value, error) in [
        (
            "HideWirelessSetupInOOBE",
            "yes",
            r#"`HideWirelessSetupInOOBE` accepts only `true`, `false`, not "yes""#,
        ),
        (
            "ProtectYourPC",
            "4",
            r#"`ProtectYourPC` accepts only `1`, `2`, `3`, not "4""#,
        ),
    ] {
        let api = Api::with_record("http-vars-oobe-wrong", END_STATE, one_var(name, value)).await;
        api.assert_fails(Some("win_pe"), error).await;
    }
}

#[tokio::test]
async fn a_value_that_a_default_sets_is_checked() {
    for (name, error) in [
        (
            "EndState",
            r#"`EndState` accepts only `ReadyToUse`, `CustomerOobe`, not "x""#,
        ),
        (
            "JoinProfile",
            r#"`JoinProfile` accepts only `Workgroup`, not "x""#,
        ),
        (
            "HideEULAPage",
            r#"`HideEULAPage` accepts only `true`, `false`, not "x""#,
        ),
        (
            "ProtectYourPC",
            r#"`ProtectYourPC` accepts only `1`, `2`, `3`, not "x""#,
        ),
    ] {
        let api = Api::with_record("http-vars-default", &one_default(name, "x"), json!([])).await;
        api.assert_fails(None, error).await;
    }
}

#[tokio::test]
async fn a_computer_name_that_windows_cannot_use_fails() {
    let error = "`OSDComputerName` is not a computer name that Windows can use, because it holds only digits: \"12345\"";
    let variables = one_var("OSDComputerName", "12345");
    let api = Api::with_record("http-vars-name", END_STATE, variables).await;
    api.assert_fails(Some("win_pe"), error).await;

    let defaults = json!([
        { "name": "EndState", "value": "ReadyToUse" },
        { "name": "Site", "value": "LONDON" },
        { "name": "OSDComputerName", "value": "%Site%-LAPTOP-042" },
    ]);
    let api = Api::with_record("http-vars-name-default", &defaults.to_string(), json!([])).await;
    let error = "`OSDComputerName` is not a computer name that Windows can use, because it has more than 15 bytes: \"LONDON-LAPTOP-042\"";
    api.assert_fails(Some("win_pe"), error).await;
}

#[tokio::test]
async fn an_asterisk_in_a_record_clears_a_default_computer_name() {
    let defaults = json!([
        { "name": "EndState", "value": "ReadyToUse" },
        { "name": "OSDComputerName", "value": "PC-042" },
    ]);
    let variables = one_var("OSDComputerName", "*");
    let api = Api::with_record("http-vars-name-random", &defaults.to_string(), variables).await;

    let (status, answer) = api.register_in(Some("win_pe")).await;

    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(
        var(&answer["registered"], "OSDComputerName").0,
        &json!({ "scalar": "*" })
    );
    assert_eq!(api.stored().await, [("running".to_owned(), None)]);
}

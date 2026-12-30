//! An add-on's `addon.toml`: how each table parses, and what the manifest
//! contributes, which permissions it needs, and which features it uses.
//!
//! `tests/form.rs` holds the unknown-key case of each field kind.

use std::collections::BTreeSet;

use deployarr_core::catalog::{Availability, Contributions};
use deployarr_core::form::FormSchema;
use deployarr_core::join::JoinStage;
use deployarr_core::manifest::{
    BaseUrl, ConnectionKind, HttpAuth, Manifest, Permission, SchemaPath, Schemas, SqlEngine,
};

/// A manifest that holds every table.
const MANIFEST: &str = r#"
id = "acme.everything"
version = "1.2.0-rc.1"
api_level = 0

[settings]
version = 3
schema = "schemas/settings.toml"

[data]
version = 2

[[connection]]
id = "orders"
label = "Order database"
kind = "sql"
engines = ["postgres", "mssql"]
multiple = true

[[connection]]
id = "graph"
label = "Microsoft Graph"
kind = "http"
base_url = "https://graph.microsoft.com/v1.0"
auth = "oauth2_client_credentials"

[[connection]]
id = "endpoint"
label = "Endpoint"
kind = "http"
auth = "hmac_sha256"

[[prompt]]
id = "order-number"
title = "Order number"

[[prompt.field]]
key = "order_no"
label = "Scan or type the order number"
max_len = 40

[[resolver]]
id = "by-serial"
label = "Serial number"
input = "identity"

[[resolver]]
id = "by-order"
label = "Order number"
input = { prompt = "order-number" }

[[step_kind]]
id = "register"
label = "Register"
run_in = "full_os"
config_version = 2
schema = "schemas/register.toml"

[[step_kind]]
id = "add-package"
label = "Add the package"
run_in = "either"
config_version = 1
schema = "schemas/empty.toml"

[[join_kind]]
id = "entra"
label = "Entra ID"
requires_end_state = ["CustomerOobe"]
config_version = 4
schema = "schemas/entra.toml"
stages = { offline_image = "add-package", full_os = "register" }

[[event]]
kind = "deployment.started"

[[event]]
kind = "deployment.finished"

[[job]]
id = "send"

[[action]]
id = "export"
label = "Export"
schema = "schemas/empty.toml"

[[importer]]
id = "ts-xml"
label = "MDT task sequence (ts.xml)"
extensions = ["xml"]

[[asset]]
path = "assets/scripts/register.ps1"
"#;

/// The schema files of [`MANIFEST`]. The settings form holds every field kind.
fn schemas() -> Schemas {
    [
        (
            "schemas/settings.toml",
            r#"
[[field]]
key = "text"
label = "Text"
kind = "text"

[[field]]
key = "integer"
label = "Integer"
kind = "integer"

[[field]]
key = "bool"
label = "Bool"
kind = "bool"

[[field]]
key = "choice"
label = "Choice"
kind = "choice"
options = ["a"]

[[field]]
key = "secret"
label = "Secret"
kind = "secret"

[[field]]
key = "rules"
label = "Rules"
kind = "list"

[[field.item]]
key = "connection"
label = "Connection"
kind = "connection_ref"
connection = "orders"

[[field.item]]
key = "statement"
label = "Statement"
kind = "sql_text"

[[field.item]]
key = "task_sequence"
label = "Task sequence"
kind = "task_sequence_ref"
"#,
        ),
        (
            "schemas/register.toml",
            "[[field]]\nkey = \"group_tag\"\nlabel = \"Group tag\"\nkind = \"template\"\n",
        ),
        (
            "schemas/entra.toml",
            "[[field]]\nkey = \"package\"\nlabel = \"Package\"\nkind = \"secret_file\"\nmax_bytes = 1024\n",
        ),
        ("schemas/empty.toml", ""),
    ]
    .into_iter()
    .map(|(path, text)| {
        let schema: FormSchema = toml::from_str(text).expect(path);
        (path.parse().unwrap(), schema)
    })
    .collect()
}

fn parse(text: &str) -> Result<Manifest, String> {
    toml::from_str(text).map_err(|error: toml::de::Error| error.message().to_owned())
}

fn everything() -> Manifest {
    parse(MANIFEST).expect("the manifest parses")
}

fn replace(from: &str, to: &str) -> String {
    assert!(MANIFEST.contains(from), "the manifest holds {from:?}");
    MANIFEST.replacen(from, to, 1)
}

#[test]
fn a_manifest_with_every_table_parses() {
    let manifest = everything();
    assert_eq!(manifest.id.as_str(), "acme.everything");
    assert_eq!(manifest.version.to_string(), "1.2.0-rc.1");
    assert_eq!(manifest.api_level, Some(0));
    assert_eq!(manifest.settings.as_ref().map(|s| s.version), Some(3));
    assert_eq!(manifest.data.as_ref().map(|d| d.version), Some(2));

    let connection = |id: &str| &manifest.connections[&id.parse().unwrap()];
    assert!(connection("orders").multiple);
    assert_eq!(
        connection("orders").kind,
        ConnectionKind::Sql {
            engines: BTreeSet::from([SqlEngine::Mssql, SqlEngine::Postgres]),
        }
    );
    assert!(!connection("graph").multiple);
    assert_eq!(
        connection("graph").kind,
        ConnectionKind::Http {
            base_url: Some("https://graph.microsoft.com/v1.0".parse().unwrap()),
            auth: HttpAuth::OAuth2ClientCredentials,
        }
    );

    let entra = &manifest.join_kinds[&"entra".parse().unwrap()];
    let step_kind = |stage| entra.stages.step_kind(stage).map(|id| id.as_str());
    assert_eq!(step_kind(JoinStage::OfflineImage), Some("add-package"));
    assert_eq!(step_kind(JoinStage::FullOs), Some("register"));

    let events: Vec<&str> = manifest.events.iter().map(|kind| kind.as_str()).collect();
    assert_eq!(events, ["deployment.finished", "deployment.started"]);
    assert!(manifest.jobs.contains(&"send".parse().unwrap()));
    assert!(manifest.actions.contains_key(&"export".parse().unwrap()));
    let assets: Vec<&str> = manifest.assets.iter().map(|path| path.as_str()).collect();
    assert_eq!(assets, ["assets/scripts/register.ps1"]);

    let paths: Vec<&str> = manifest
        .schema_paths()
        .into_iter()
        .map(SchemaPath::as_str)
        .collect();
    assert_eq!(
        paths,
        [
            "schemas/empty.toml",
            "schemas/entra.toml",
            "schemas/register.toml",
            "schemas/settings.toml",
        ]
    );
}

/// The API level, the settings, the data, and every contribution are
/// optional.
#[test]
fn a_manifest_needs_only_an_id_and_a_version() {
    let manifest = parse("id = \"acme.empty\"\nversion = \"1.0.0\"").expect("it parses");
    assert_eq!(manifest.api_level, None);
    assert_eq!(manifest.permissions(), []);
    assert_eq!(manifest.features(&Schemas::new()), Ok(BTreeSet::new()));
    assert_eq!(
        manifest.contributions(&Schemas::new(), Availability::Enabled),
        Ok(Contributions::default())
    );
    for text in ["id = \"acme.empty\"", "version = \"1.0.0\""] {
        assert!(parse(text).unwrap_err().contains("missing field"), "{text}");
    }
}

#[test]
fn every_table_refuses_an_unknown_key() {
    for (table, line) in [
        ("the manifest", "api_level = 0"),
        ("settings", "version = 3"),
        ("data", "version = 2"),
        ("sql connection", "engines = [\"postgres\", \"mssql\"]"),
        ("http connection", "auth = \"hmac_sha256\""),
        ("prompt", "title = \"Order number\""),
        ("prompt.field", "max_len = 40"),
        ("resolver", "input = \"identity\""),
        ("step_kind", "run_in = \"full_os\""),
        ("join_kind", "config_version = 4"),
        ("event", "kind = \"deployment.started\""),
        ("job", "id = \"send\""),
        ("action", "id = \"export\""),
        ("importer", "extensions = [\"xml\"]"),
        ("asset", "path = \"assets/scripts/register.ps1\""),
    ] {
        let text = replace(line, &format!("{line}\nallow_write = true"));
        let error = parse(&text).expect_err(table);
        assert!(
            error.contains("unknown field `allow_write`"),
            "{table}: {error}"
        );
    }
    let text = replace("stages = { ", "stages = { win_pe = \"register\", ");
    let error = parse(&text).expect_err("join_kind.stages");
    assert!(error.contains("unknown field `win_pe`"), "{error}");
    let error = parse(&format!("{MANIFEST}\n[[native]]\npath = \"x.dll\"\n"))
        .expect_err("an unknown table");
    assert!(error.contains("unknown field `native`"), "{error}");
}

#[test]
fn a_connection_takes_only_the_keys_of_its_kind() {
    for (from, to, message) in [
        (
            "kind = \"sql\"",
            "kind = \"sql\"\nbase_url = \"https://x.example\"",
            "the sql connection `orders` has the key `base_url`, which belongs to another kind",
        ),
        (
            "kind = \"sql\"",
            "kind = \"sql\"\nauth = \"basic\"",
            "the sql connection `orders` has the key `auth`, which belongs to another kind",
        ),
        (
            "kind = \"http\"",
            "kind = \"http\"\nengines = []",
            "the http connection `graph` has the key `engines`, which belongs to another kind",
        ),
        (
            "engines = [\"postgres\", \"mssql\"]",
            "",
            "the sql connection `orders` needs `engines`",
        ),
        (
            "engines = [\"postgres\", \"mssql\"]",
            "engines = []",
            "the sql connection `orders` needs `engines`",
        ),
        (
            "auth = \"hmac_sha256\"",
            "",
            "the http connection `endpoint` needs `auth`",
        ),
        (
            "kind = \"sql\"",
            "kind = \"ldap\"",
            "unknown variant `ldap`",
        ),
        ("\"mssql\"", "\"oracle\"", "unknown variant `oracle`"),
    ] {
        let error = parse(&replace(from, to)).expect_err(message);
        assert!(error.contains(message), "{message}: {error}");
    }
}

#[test]
fn a_manifest_refuses_tables_that_do_not_fit_together() {
    for (from, to, message) in [
        (
            "id = \"graph\"",
            "id = \"orders\"",
            "two `[[connection]]` tables declare `orders`",
        ),
        (
            "id = \"by-order\"",
            "id = \"by-serial\"",
            "two `[[resolver]]` tables declare `by-serial`",
        ),
        (
            "id = \"add-package\"",
            "id = \"register\"",
            "two `[[step_kind]]` tables declare `register`",
        ),
        (
            "deployment.started",
            "deployment.finished",
            "two `[[event]]` tables declare `deployment.finished`",
        ),
        (
            "{ prompt = \"order-number\" }",
            "{ prompt = \"order-no\" }",
            "reads the prompt `order-no`, which the manifest does not declare",
        ),
        (
            "offline_image = \"add-package\"",
            "offline_image = \"package\"",
            "names the step kind `package`, which the manifest does not declare",
        ),
        (
            "offline_image = \"add-package\"",
            "offline_image = \"register\"",
            "names the step kind `register` for the stage `offline_image`, where that step kind cannot run",
        ),
        (
            "stages = { offline_image = \"add-package\", full_os = \"register\" }",
            "stages = {}",
            "the join kind `entra` names no step kind",
        ),
    ] {
        let error = parse(&replace(from, to)).expect_err(message);
        assert!(error.contains(message), "{message}: {error}");
    }
}

#[test]
fn a_manifest_refuses_a_value_that_breaks_its_grammar() {
    for (from, to, message) in [
        ("acme.everything", "Acme.everything", "lower-case"),
        ("1.2.0-rc.1", "1.2", "unexpected end of input"),
        ("deployment.started", "started", "has no `.`"),
        (
            "schemas/settings.toml",
            "assets/settings.toml",
            "`schemas/`",
        ),
        (
            "schemas/settings.toml",
            "schemas/../addon.toml",
            "`schemas/`",
        ),
        (
            "schemas/settings.toml",
            "/schemas/settings.toml",
            "`schemas/`",
        ),
        ("schemas/settings.toml", "schemas/", "`schemas/`"),
        (
            "schemas/settings.toml",
            "schemas//settings.toml",
            "`schemas/`",
        ),
        ("assets/scripts/register.ps1", "assets", "`assets/`"),
        (
            "assets/scripts/register.ps1",
            "assets/C:/register.ps1",
            "`assets/`",
        ),
        (
            "assets/scripts/register.ps1",
            "assets/a\\nb.ps1",
            "`assets/`",
        ),
        (
            "schemas/settings.toml",
            "schemas/a\\u001Bb.toml",
            "`schemas/`",
        ),
        (
            "[\"xml\"]",
            "[\"x\\nml\"]",
            "file name extension \"x\\nml\"",
        ),
        ("[\"xml\"]", "[\".xml\"]", "file name extension \".xml\""),
        ("[\"xml\"]", "[\"\"]", "file name extension \"\""),
        ("[\"xml\"]", "[]", "at least one item"),
    ] {
        let error = parse(&replace(from, to)).expect_err(message);
        assert!(error.contains(message), "{to}: {error}");
    }
}

#[test]
fn a_base_url_shows_the_host_that_it_reaches() {
    for url in [
        "https://graph.microsoft.com/v1.0",
        "https://hooks.example:8443",
        "https://hooks.example/",
        "https://10.0.0.5:8443/hook",
    ] {
        assert!(url.parse::<BaseUrl>().is_ok(), "{url}");
    }
    for url in [
        "http://graph.microsoft.com",
        "graph.microsoft.com",
        "https://",
        "https:///v1.0",
        "https://:443",
        "https://hooks.example:",
        "https://hooks.example:+443",
        "https://hooks.example:65536",
        "https://hooks.example:443:8443",
        "https://hooks..example",
        "https://hooks.example&x=.attacker.example",
        "https://graph.microsoft.com%2Eattacker.example",
        "https://graph.microsoft.com@attacker.example",
        "https://graph.microsoft.com\\@attacker.example",
        "https://hooks.example/?key=1",
        "https://hooks.example/#a",
        "https://hooks.example/a b",
        "https://hooks.ex\u{e4}mple",
    ] {
        assert!(url.parse::<BaseUrl>().is_err(), "{url}");
    }
}

#[test]
fn a_manifest_and_its_schemas_give_the_contributions() {
    let expected: Contributions = serde_json::from_str(
        r#"{
  "step_kinds": {
    "register": {
      "label": "Register", "run_in": "full_os", "availability": "disabled",
      "config": {"current": 2, "versions": {"2": {"field": [{"key": "group_tag", "label": "Group tag", "kind": "template"}]}}}
    },
    "add-package": {
      "label": "Add the package", "run_in": "either", "availability": "disabled",
      "config": {"current": 1, "versions": {"1": {}}}
    }
  },
  "join_kinds": {
    "entra": {
      "label": "Entra ID", "availability": "disabled", "requires_end_state": ["CustomerOobe"],
      "config": {"current": 4, "versions": {"4": {"field": [{"key": "package", "label": "Package", "kind": "secret_file", "max_bytes": 1024}]}}}
    }
  },
  "resolvers": {
    "by-serial": {"label": "Serial number", "availability": "disabled", "input": "identity"},
    "by-order": {"label": "Order number", "availability": "disabled", "input": {"prompt": "order-number"}}
  },
  "prompts": {
    "order-number": {
      "id": "order-number", "title": "Order number",
      "field": [{"key": "order_no", "label": "Scan or type the order number", "max_len": 40}]
    }
  },
  "importers": {
    "ts-xml": {"label": "MDT task sequence (ts.xml)", "availability": "disabled", "extensions": ["xml"]}
  }
}"#,
    )
    .expect("the contributions parse");
    assert_eq!(
        everything().contributions(&schemas(), Availability::Disabled),
        Ok(expected)
    );
}

#[test]
fn a_schema_that_the_package_lacks_is_named() {
    let mut schemas = schemas();
    schemas.remove(&"schemas/register.toml".parse::<SchemaPath>().unwrap());
    let manifest = everything();
    let missing = manifest
        .contributions(&schemas, Availability::Enabled)
        .expect_err("a missing schema");
    assert_eq!(missing.path.as_str(), "schemas/register.toml");
    assert_eq!(manifest.features(&schemas), Err(missing));
}

#[test]
fn the_permissions_have_a_fixed_order() {
    let manifest = everything();
    let expected = vec![
        Permission::ChooseTaskSequence,
        Permission::RunCommands,
        Permission::Sql {
            connection: "orders".parse().unwrap(),
        },
        Permission::Http {
            connection: "endpoint".parse().unwrap(),
            base_url: None,
        },
        Permission::Http {
            connection: "graph".parse().unwrap(),
            base_url: Some("https://graph.microsoft.com/v1.0".parse().unwrap()),
        },
        Permission::Event {
            kind: "deployment.finished".parse().unwrap(),
        },
        Permission::Event {
            kind: "deployment.started".parse().unwrap(),
        },
    ];
    assert_eq!(manifest.permissions(), expected);

    // The same tables, last first. The keys above the first table stay there.
    let mut tables: Vec<&str> = MANIFEST.split("\n\n").collect();
    let keys = tables.remove(0);
    let prompt_field = tables
        .iter()
        .position(|table| table.starts_with("[[prompt.field]]"))
        .expect("the prompt's field");
    let field = tables.remove(prompt_field);
    let prompt = format!("{}\n\n{field}", tables[prompt_field - 1]);
    tables[prompt_field - 1] = &prompt;
    tables.reverse();
    let reversed = parse(&format!("{keys}\n\n{}", tables.join("\n\n"))).expect("it parses");
    assert_eq!(reversed.permissions(), expected);
    assert_eq!(reversed, manifest);
}

/// A step kind alone runs commands, and a label is no permission.
#[test]
fn a_permission_follows_from_its_table_alone() {
    let step_kind = concat!(
        "id = \"acme.one\"\nversion = \"1.0.0\"\n[[step_kind]]\nid = \"run\"\nlabel = \"Run\"\n",
        "run_in = \"win_pe\"\nconfig_version = 1\nschema = \"schemas/run.toml\"\n"
    );
    for text in [step_kind.to_owned(), step_kind.replace("Run", "Walk")] {
        assert_eq!(
            parse(&text).expect("it parses").permissions(),
            [Permission::RunCommands]
        );
    }
    let no_permission = concat!(
        "id = \"acme.one\"\nversion = \"1.0.0\"\n[[job]]\nid = \"send\"\n",
        "[[action]]\nid = \"export\"\nlabel = \"Export\"\nschema = \"schemas/export.toml\"\n",
        "[[asset]]\npath = \"assets/a.ps1\"\n"
    );
    assert_eq!(parse(no_permission).expect("it parses").permissions(), []);
}

#[test]
fn features_name_the_tables_and_field_kinds_in_use() {
    let manifest = parse(concat!(
        "id = \"acme.one\"\nversion = \"1.0.0\"\n",
        "[settings]\nversion = 1\nschema = \"schemas/settings.toml\"\n",
        "[[job]]\nid = \"send\"\n"
    ))
    .expect("it parses");
    let schema: FormSchema = toml::from_str(concat!(
        "[[field]]\nkey = \"rules\"\nlabel = \"Rules\"\nkind = \"list\"\n",
        "[[field.item]]\nkey = \"statement\"\nlabel = \"Statement\"\nkind = \"sql_text\"\n"
    ))
    .expect("the schema parses");
    let schemas = Schemas::from([("schemas/settings.toml".parse().unwrap(), schema)]);
    let features = manifest.features(&schemas).expect("the schema is there");
    assert_eq!(
        features.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "field:list",
            "field:sql_text",
            "table:job",
            "table:settings"
        ]
    );
}

/// [`MANIFEST`] uses every feature, so its list equals the level 0 row's.
#[test]
fn the_level_0_row_lists_every_manifest_feature() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../wit/levels.toml");
    let text = std::fs::read_to_string(path).expect("wit/levels.toml");
    let levels: toml::Table = toml::from_str(&text).expect("levels.toml parses");
    let row: BTreeSet<String> = levels["level"][0]["manifest_features"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|name| name.as_str().expect("a name").to_owned())
        .collect();
    let used = everything()
        .features(&schemas())
        .expect("the schemas are there");
    assert_eq!(used, row);
}

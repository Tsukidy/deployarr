//! An add-on's manifest, the `addon.toml` file of its package.
//!
//! The manifest declares what the add-on contributes, one table for each
//! contribution. [`Manifest`] parses through private structs that refuse an
//! unknown key in every table. A `[[connection]]` parses as a form field does:
//! through one flat struct that lists the keys of both kinds, and a conversion
//! that gives each kind only its own keys. See [`crate::form`] for the reason.
//!
//! The crate reads no files and no TOML. The caller parses the manifest with
//! `toml`, then parses each file that [`Manifest::schema_paths`] names into a
//! [`FormSchema`], and passes them to [`Manifest::contributions`] and
//! [`Manifest::features`]. [`Manifest::check_schemas`] checks them against the
//! manifest where a package enters.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::addon::{AddOnId, KIND_ID_MAX_LEN, KindId, PartError, check_part};
use crate::catalog::{
    Availability, ConfigSchemas, Contributions, ImporterInfo, JoinKindInfo, ResolverInfo,
    StepKindInfo,
};
use crate::end_state::EndState;
use crate::form::{FieldKind, FormSchema};
use crate::join::{JoinStage, stage_name};
use crate::lookup::ResolverInput;
use crate::non_empty::NonEmpty;
use crate::prompt::PromptSpec;
use crate::sequence::RunIn;
use crate::validated_string::validated_string;

/// The form schemas of a package, by the path that the manifest gives each.
pub type Schemas = BTreeMap<SchemaPath, FormSchema>;

/// What `addon.toml` declares.
///
/// Parsing checks the manifest as a whole. No two entries of one table have
/// the same ID, a resolver reads only a prompt that the manifest declares, and
/// a join kind names only step kinds that the manifest declares and that can
/// run at the stage.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "ManifestWire")]
pub struct Manifest {
    pub id: AddOnId,
    pub version: Version,
    /// The API level that the add-on needs. `cargo xtask addon pack` writes
    /// it, so an author's own file has none.
    pub api_level: Option<u32>,
    pub settings: Option<Settings>,
    pub data: Option<Data>,
    pub connections: BTreeMap<KindId, Connection>,
    pub prompts: BTreeMap<KindId, PromptSpec>,
    pub resolvers: BTreeMap<KindId, Resolver>,
    pub step_kinds: BTreeMap<KindId, StepKind>,
    pub join_kinds: BTreeMap<KindId, JoinKind>,
    pub events: BTreeSet<EventKind>,
    pub jobs: BTreeSet<KindId>,
    pub actions: BTreeMap<KindId, Action>,
    pub importers: BTreeMap<KindId, Importer>,
    pub assets: BTreeSet<AssetPath>,
}

/// The `[settings]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The version of the settings document's shape.
    pub version: u32,
    pub schema: SchemaPath,
}

/// The `[data]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// The version of what the add-on keeps in its store.
    pub version: u32,
}

/// A `[[connection]]` table. The admin fills the connection in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub label: String,
    /// Whether the admin can make more than one instance.
    pub multiple: bool,
    pub kind: ConnectionKind,
}

/// What a connection reaches, with the keys of its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionKind {
    Sql {
        /// The engines that the add-on works with, at least one.
        engines: BTreeSet<SqlEngine>,
    },
    Http {
        /// The base URL, when the manifest fixes it. With none, the admin
        /// types it.
        base_url: Option<BaseUrl>,
        auth: HttpAuth,
    },
}

/// A database engine that a `sql` connection can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SqlEngine {
    /// SQL Server.
    Mssql,
    Postgres,
    /// MySQL or MariaDB.
    Mysql,
}

/// How the host signs in on an `http` connection. The add-on never holds the
/// credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpAuth {
    Bearer,
    Basic,
    /// A key in a request header.
    Header,
    #[serde(rename = "oauth2_client_credentials")]
    OAuth2ClientCredentials,
    /// An HMAC-SHA256 signature of the body.
    HmacSha256,
}

/// A `[[resolver]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolver {
    pub label: String,
    pub input: ResolverInput,
}

/// A `[[step_kind]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepKind {
    pub label: String,
    pub run_in: RunIn,
    pub config_version: u32,
    /// The form of the config at `config_version`.
    pub schema: SchemaPath,
}

/// A `[[join_kind]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinKind {
    pub label: String,
    /// The end states that the join kind works with. Empty allows both.
    pub requires_end_state: Vec<EndState>,
    pub config_version: u32,
    /// The form of the join profile at `config_version`.
    pub schema: SchemaPath,
    pub stages: JoinStages,
}

/// The step kind that fills the join slot of each stage. It names at least
/// one. A stage with none expands to nothing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinStages {
    pub offline_image: Option<KindId>,
    pub full_os: Option<KindId>,
}

impl JoinStages {
    pub fn step_kind(&self, stage: JoinStage) -> Option<&KindId> {
        match stage {
            JoinStage::OfflineImage => self.offline_image.as_ref(),
            JoinStage::FullOs => self.full_os.as_ref(),
        }
    }
}

/// An `[[action]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    /// The form of the action's input.
    pub schema: SchemaPath,
}

/// An `[[importer]]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Importer {
    pub label: String,
    /// The file name extensions that the importer reads, each without its
    /// dot, such as `xml`.
    pub extensions: NonEmpty<String>,
}

impl Manifest {
    /// The path of every schema file that the manifest names.
    pub fn schema_paths(&self) -> BTreeSet<&SchemaPath> {
        self.settings
            .iter()
            .map(|settings| &settings.schema)
            .chain(self.step_kinds.values().map(|kind| &kind.schema))
            .chain(self.join_kinds.values().map(|kind| &kind.schema))
            .chain(self.actions.values().map(|action| &action.schema))
            .collect()
    }

    /// Checks every form that the manifest names against the manifest. Pure.
    ///
    /// A form may name only a connection that the manifest declares. The
    /// answer holds every problem, in the order of the schema paths and then
    /// of each form's fields.
    pub fn check_schemas(&self, schemas: &Schemas) -> Result<(), SchemaProblems> {
        let mut problems = Vec::new();
        for path in self.schema_paths() {
            match find(schemas, path) {
                Ok(schema) => self.check_fields(path, schema, "", &mut problems),
                Err(missing) => problems.push(SchemaProblem::Missing(missing)),
            }
        }
        match NonEmpty::try_from(problems) {
            Ok(problems) => Err(SchemaProblems(problems)),
            Err(_) => Ok(()),
        }
    }

    /// Checks the fields of one form or of one list's items. `lists` holds the
    /// key of each list around them, each with a `/` after it.
    fn check_fields(
        &self,
        path: &SchemaPath,
        schema: &FormSchema,
        lists: &str,
        problems: &mut Vec<SchemaProblem>,
    ) {
        for field in schema.fields() {
            match &field.kind {
                FieldKind::ConnectionRef { connection }
                    if !self.connections.contains_key(connection) =>
                {
                    problems.push(SchemaProblem::UnknownConnection {
                        schema: path.clone(),
                        field: format!("{lists}{}", field.key),
                        connection: connection.clone(),
                    });
                }
                FieldKind::List { item } => {
                    self.check_fields(path, item, &format!("{lists}{}/", field.key), problems);
                }
                _ => {}
            }
        }
    }

    /// What the add-on contributes to the [`crate::catalog::Catalog`], each
    /// entry with the availability that the host computed. Pure.
    ///
    /// Each step kind and join kind holds one schema, the one of its current
    /// config version.
    pub fn contributions(
        &self,
        schemas: &Schemas,
        availability: Availability,
    ) -> Result<Contributions, MissingSchema> {
        let config = |version: u32, path: &SchemaPath| {
            let schema = find(schemas, path)?.clone();
            Ok(
                ConfigSchemas::new(version, BTreeMap::from([(version, schema)]))
                    .expect("the map holds the current version"),
            )
        };
        let step_kinds = self.step_kinds.iter().map(|(id, kind)| {
            let info = StepKindInfo {
                label: kind.label.clone(),
                run_in: kind.run_in,
                availability,
                config: config(kind.config_version, &kind.schema)?,
            };
            Ok((id.clone(), info))
        });
        let join_kinds = self.join_kinds.iter().map(|(id, kind)| {
            let info = JoinKindInfo {
                label: kind.label.clone(),
                availability,
                requires_end_state: kind.requires_end_state.clone(),
                config: config(kind.config_version, &kind.schema)?,
            };
            Ok((id.clone(), info))
        });
        let resolvers = self.resolvers.iter().map(|(id, resolver)| {
            let info = ResolverInfo {
                label: resolver.label.clone(),
                availability,
                input: resolver.input.clone(),
            };
            (id.clone(), info)
        });
        let importers = self.importers.iter().map(|(id, importer)| {
            let info = ImporterInfo {
                label: importer.label.clone(),
                availability,
                extensions: importer.extensions.to_vec(),
            };
            (id.clone(), info)
        });
        Ok(Contributions {
            step_kinds: step_kinds.collect::<Result<_, _>>()?,
            join_kinds: join_kinds.collect::<Result<_, _>>()?,
            resolvers: resolvers.collect(),
            prompts: self.prompts.clone(),
            importers: importers.collect(),
        })
    }

    /// The permissions that the review dialog shows, in the order of
    /// [`Permission`]. Pure.
    ///
    /// The order does not depend on the order of the manifest's tables, so the
    /// host can take a digest of the list. A changed label changes no
    /// permission.
    pub fn permissions(&self) -> Vec<Permission> {
        let mut permissions = BTreeSet::new();
        if !self.resolvers.is_empty() {
            permissions.insert(Permission::ChooseTaskSequence);
        }
        // A join kind names a step kind, so this covers the join kinds too.
        if !self.step_kinds.is_empty() {
            permissions.insert(Permission::RunCommands);
        }
        for (id, connection) in &self.connections {
            permissions.insert(match &connection.kind {
                ConnectionKind::Sql { .. } => Permission::Sql {
                    connection: id.clone(),
                },
                ConnectionKind::Http { base_url, .. } => Permission::Http {
                    connection: id.clone(),
                    base_url: base_url.clone(),
                },
            });
        }
        for kind in &self.events {
            permissions.insert(Permission::Event { kind: kind.clone() });
        }
        permissions.into_iter().collect()
    }

    /// The manifest features that the add-on uses, as the `manifest_features`
    /// of a level in `wit/levels.toml` name them: `table:<name>` for a table
    /// of the manifest, and `field:<kind>` for a field kind in a schema that
    /// the manifest names. Pure.
    pub fn features(&self, schemas: &Schemas) -> Result<BTreeSet<String>, MissingSchema> {
        // A new table does not compile until it has a feature name here.
        let Self {
            id: _,
            version: _,
            api_level: _,
            settings,
            data,
            connections,
            prompts,
            resolvers,
            step_kinds,
            join_kinds,
            events,
            jobs,
            actions,
            importers,
            assets,
        } = self;
        let mut features: BTreeSet<String> = [
            ("settings", settings.is_some()),
            ("data", data.is_some()),
            ("connection", !connections.is_empty()),
            ("prompt", !prompts.is_empty()),
            ("resolver", !resolvers.is_empty()),
            ("step_kind", !step_kinds.is_empty()),
            ("join_kind", !join_kinds.is_empty()),
            ("event", !events.is_empty()),
            ("job", !jobs.is_empty()),
            ("action", !actions.is_empty()),
            ("importer", !importers.is_empty()),
            ("asset", !assets.is_empty()),
        ]
        .into_iter()
        .filter(|(_, used)| *used)
        .map(|(table, _)| format!("table:{table}"))
        .collect();
        for path in self.schema_paths() {
            add_field_kinds(find(schemas, path)?, &mut features);
        }
        Ok(features)
    }
}

fn find<'a>(schemas: &'a Schemas, path: &SchemaPath) -> Result<&'a FormSchema, MissingSchema> {
    schemas
        .get(path)
        .ok_or_else(|| MissingSchema { path: path.clone() })
}

fn add_field_kinds(schema: &FormSchema, features: &mut BTreeSet<String>) {
    for field in schema.fields() {
        features.insert(format!("field:{}", field.kind.name()));
        if let FieldKind::List { item } = &field.kind {
            add_field_kinds(item, features);
        }
    }
}

/// The caller passed no schema for a path that the manifest names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingSchema {
    pub path: SchemaPath,
}

impl fmt::Display for MissingSchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the manifest names the schema file `{}`, which the package does not hold",
            self.path
        )
    }
}

impl core::error::Error for MissingSchema {}

/// Why the forms of a package do not fit its manifest, at least one problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaProblems(NonEmpty<SchemaProblem>);

impl SchemaProblems {
    pub fn as_slice(&self) -> &[SchemaProblem] {
        &self.0
    }
}

impl fmt::Display for SchemaProblems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{problem}")?;
        }
        Ok(())
    }
}

impl core::error::Error for SchemaProblems {}

/// One problem that [`Manifest::check_schemas`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaProblem {
    Missing(MissingSchema),
    /// A `connection_ref` field names a connection that the manifest does not
    /// declare.
    UnknownConnection {
        schema: SchemaPath,
        /// The field's key, after the key of each list around it, such as
        /// `rules/connection`.
        field: String,
        connection: KindId,
    },
}

impl fmt::Display for SchemaProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(missing) => write!(f, "{missing}"),
            Self::UnknownConnection {
                schema,
                field,
                connection,
            } => write!(
                f,
                "the field `{field}` of the schema file `{schema}` names the connection `{connection}`, which the manifest does not declare"
            ),
        }
    }
}

impl core::error::Error for SchemaProblem {}

/// Something that the admin approves when they install an add-on.
///
/// The variants are in the order in which the review dialog lists them.
/// Prompts, jobs, actions, importers, assets, and the add-on's own data need
/// no permission.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Permission {
    /// Decide which task sequence a PC gets. A wrong match erases a PC.
    ChooseTaskSequence,
    /// Run commands on PCs as LocalSystem.
    RunCommands,
    /// Query the databases that the admin fills in for this connection.
    Sql { connection: KindId },
    /// Send requests on this connection, to the fixed base URL or to the ones
    /// that the admin types.
    Http {
        connection: KindId,
        base_url: Option<BaseUrl>,
    },
    /// Receive the deployment events of this kind.
    Event { kind: EventKind },
}

validated_string! {
    /// The kind of a deployment event, `<subject>.<event>`, such as
    /// `deployment.finished`. Each part has the grammar of a [`KindId`].
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    EventKind, EventKindError, check_event_kind
}

fn check_event_kind(text: &str) -> Result<(), EventKindError> {
    let (subject, event) = text.split_once('.').ok_or(EventKindError::NoDot)?;
    for part in [subject, event] {
        check_part(part, KIND_ID_MAX_LEN).map_err(EventKindError::Part)?;
    }
    Ok(())
}

/// Why the text is not an [`EventKind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKindError {
    /// The text has no `.` between the subject and the event.
    NoDot,
    Part(PartError),
}

impl fmt::Display for EventKindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDot => f.write_str(
                "an event kind is `<subject>.<event>`, such as `deployment.finished`, and this one has no `.`",
            ),
            Self::Part(problem) => write!(f, "a part of an event kind {problem}"),
        }
    }
}

impl core::error::Error for EventKindError {}

validated_string! {
    /// The path of a schema file in the package, such as
    /// `schemas/settings.toml`.
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    SchemaPath, PathError, check_schema_path
}

validated_string! {
    /// The path of an asset in the package, such as `assets/register.ps1`.
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    AssetPath, PathError, check_asset_path
}

fn check_schema_path(text: &str) -> Result<(), PathError> {
    check_path(text, "schemas")
}

fn check_asset_path(text: &str) -> Result<(), PathError> {
    check_path(text, "assets")
}

fn check_path(text: &str, folder: &'static str) -> Result<(), PathError> {
    let inside = text
        .strip_prefix(folder)
        .and_then(|rest| rest.strip_prefix('/'));
    let valid = inside.is_some_and(|rest| {
        rest.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && !part.contains(|c: char| matches!(c, '\\' | ':') || c.is_control())
        })
    });
    if valid {
        Ok(())
    } else {
        Err(PathError { folder })
    }
}

/// The text is not the path of a file in the package's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathError {
    pub folder: &'static str,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the path must name a file in `{}/`, with `/` between folders and no `.`, `..`, `\\`, `:`, or control character",
            self.folder
        )
    }
}

impl core::error::Error for PathError {}

validated_string! {
    /// The base URL that a manifest fixes for an `http` connection, such as
    /// `https://graph.microsoft.com/v1.0`.
    ///
    /// It is `https://`, a host, and an optional port and path. The host is a
    /// DNS name or an IPv4 address. The URL holds no user name, query, or
    /// fragment, so the text that the review dialog shows starts with the host
    /// that the connection reaches.
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    BaseUrl, BaseUrlError, check_base_url
}

fn check_base_url(text: &str) -> Result<(), BaseUrlError> {
    let rest = text.strip_prefix("https://").ok_or(BaseUrlError)?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    // A URL parser decodes `%2E` in a host to a dot, so a host holds no `%`.
    let host_is_valid = host.split('.').all(|label| {
        !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    });
    let port_is_valid = port.is_none_or(|port| {
        port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port != 0)
    });
    let path_is_valid = path
        .chars()
        .all(|c| c.is_ascii_graphic() && !matches!(c, '@' | '?' | '#' | '\\'));
    if host_is_valid && port_is_valid && path_is_valid {
        Ok(())
    } else {
        Err(BaseUrlError)
    }
}

/// The text is not a [`BaseUrl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseUrlError;

impl fmt::Display for BaseUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a base URL is `https://`, a host name or an IPv4 address, and an optional port and path, with no user name, query, fragment, or space",
        )
    }
}

impl core::error::Error for BaseUrlError {}

/// The manifest as it is written. A list is under its table's name, so
/// `addon.toml` holds one `[[step_kind]]` table per step kind.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestWire {
    id: AddOnId,
    version: Version,
    api_level: Option<u32>,
    settings: Option<Settings>,
    data: Option<Data>,
    #[serde(default)]
    connection: Vec<ConnectionWire>,
    #[serde(default)]
    prompt: Vec<PromptSpec>,
    #[serde(default)]
    resolver: Vec<ResolverWire>,
    #[serde(default)]
    step_kind: Vec<StepKindWire>,
    #[serde(default)]
    join_kind: Vec<JoinKindWire>,
    #[serde(default)]
    event: Vec<EventWire>,
    #[serde(default)]
    job: Vec<JobWire>,
    #[serde(default)]
    action: Vec<ActionWire>,
    #[serde(default)]
    importer: Vec<ImporterWire>,
    #[serde(default)]
    asset: Vec<AssetWire>,
}

/// A connection as it is written: the common keys, and every key of both
/// kinds.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectionWire {
    id: KindId,
    label: String,
    kind: ConnectionKindName,
    #[serde(default)]
    multiple: bool,
    engines: Option<Vec<SqlEngine>>,
    base_url: Option<BaseUrl>,
    auth: Option<HttpAuth>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ConnectionKindName {
    Sql,
    Http,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolverWire {
    id: KindId,
    label: String,
    input: ResolverInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepKindWire {
    id: KindId,
    label: String,
    run_in: RunIn,
    config_version: u32,
    schema: SchemaPath,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinKindWire {
    id: KindId,
    label: String,
    #[serde(default)]
    requires_end_state: Vec<EndState>,
    config_version: u32,
    schema: SchemaPath,
    stages: JoinStages,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventWire {
    kind: EventKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobWire {
    id: KindId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionWire {
    id: KindId,
    label: String,
    schema: SchemaPath,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImporterWire {
    id: KindId,
    label: String,
    extensions: NonEmpty<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetWire {
    path: AssetPath,
}

impl TryFrom<ManifestWire> for Manifest {
    type Error = ManifestError;

    fn try_from(wire: ManifestWire) -> Result<Self, ManifestError> {
        let ManifestWire {
            id,
            version,
            api_level,
            settings,
            data,
            connection,
            prompt,
            resolver,
            step_kind,
            join_kind,
            event,
            job,
            action,
            importer,
            asset,
        } = wire;

        let connections = connection
            .into_iter()
            .map(connection_of)
            .collect::<Result<Vec<_>, _>>()?;
        let prompts = prompt.into_iter().map(|spec| (spec.id().clone(), spec));
        let resolvers = resolver.into_iter().map(|wire| {
            let ResolverWire { id, label, input } = wire;
            (id, Resolver { label, input })
        });
        let step_kinds = step_kind.into_iter().map(|wire| {
            let StepKindWire {
                id,
                label,
                run_in,
                config_version,
                schema,
            } = wire;
            let kind = StepKind {
                label,
                run_in,
                config_version,
                schema,
            };
            (id, kind)
        });
        let join_kinds = join_kind.into_iter().map(|wire| {
            let JoinKindWire {
                id,
                label,
                requires_end_state,
                config_version,
                schema,
                stages,
            } = wire;
            let kind = JoinKind {
                label,
                requires_end_state,
                config_version,
                schema,
                stages,
            };
            (id, kind)
        });
        let actions = action.into_iter().map(|wire| {
            let ActionWire { id, label, schema } = wire;
            (id, Action { label, schema })
        });
        for ImporterWire { id, extensions, .. } in &importer {
            if let Some(extension) = extensions.iter().find(|text| {
                text.is_empty()
                    || text.contains(|c: char| matches!(c, '.' | '/' | '\\') || c.is_control())
            }) {
                return Err(ManifestError::Extension {
                    importer: id.clone(),
                    extension: extension.clone(),
                });
            }
        }
        let importers = importer.into_iter().map(|wire| {
            let ImporterWire {
                id,
                label,
                extensions,
            } = wire;
            (id, Importer { label, extensions })
        });

        let manifest = Self {
            id,
            version,
            api_level,
            settings,
            data,
            connections: unique("connection", connections)?,
            prompts: unique("prompt", prompts)?,
            resolvers: unique("resolver", resolvers)?,
            step_kinds: unique("step_kind", step_kinds)?,
            join_kinds: unique("join_kind", join_kinds)?,
            events: unique_set("event", event.into_iter().map(|wire| wire.kind))?,
            jobs: unique_set("job", job.into_iter().map(|wire| wire.id))?,
            actions: unique("action", actions)?,
            importers: unique("importer", importers)?,
            assets: unique_set("asset", asset.into_iter().map(|wire| wire.path))?,
        };
        manifest.check_references()?;
        Ok(manifest)
    }
}

impl Manifest {
    fn check_references(&self) -> Result<(), ManifestError> {
        for (id, resolver) in &self.resolvers {
            if let ResolverInput::Prompt(prompt) = &resolver.input
                && !self.prompts.contains_key(prompt)
            {
                return Err(ManifestError::UnknownPrompt {
                    resolver: id.clone(),
                    prompt: prompt.clone(),
                });
            }
        }
        for (id, join_kind) in &self.join_kinds {
            let stages = [JoinStage::OfflineImage, JoinStage::FullOs].map(|stage| {
                let step_kind = join_kind.stages.step_kind(stage)?;
                Some((stage, step_kind))
            });
            if stages.iter().all(Option::is_none) {
                return Err(ManifestError::NoStage {
                    join_kind: id.clone(),
                });
            }
            for (stage, step_kind) in stages.into_iter().flatten() {
                let Some(StepKind { run_in, .. }) = self.step_kinds.get(step_kind) else {
                    return Err(ManifestError::UnknownStepKind {
                        join_kind: id.clone(),
                        step_kind: step_kind.clone(),
                    });
                };
                if *run_in != RunIn::Either && *run_in != stage.run_in() {
                    return Err(ManifestError::StageRunIn {
                        join_kind: id.clone(),
                        stage,
                        step_kind: step_kind.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// The connection with the keys of its kind, or an error that names a key
/// that is missing or belongs to the other kind.
fn connection_of(wire: ConnectionWire) -> Result<(KindId, Connection), ManifestError> {
    let ConnectionWire {
        id,
        label,
        kind,
        multiple,
        engines,
        base_url,
        auth,
    } = wire;
    let error = |kind, key, problem| ManifestError::Connection {
        connection: id.clone(),
        kind,
        key,
        problem,
    };
    let kind = match kind {
        ConnectionKindName::Sql => {
            let other = [("base_url", base_url.is_some()), ("auth", auth.is_some())];
            if let Some((key, _)) = other.into_iter().find(|(_, set)| *set) {
                return Err(error("sql", key, KeyProblem::OtherKind));
            }
            let engines = engines.unwrap_or_default();
            if engines.is_empty() {
                return Err(error("sql", "engines", KeyProblem::Missing));
            }
            ConnectionKind::Sql {
                engines: engines.into_iter().collect(),
            }
        }
        ConnectionKindName::Http => {
            if engines.is_some() {
                return Err(error("http", "engines", KeyProblem::OtherKind));
            }
            let auth = auth.ok_or_else(|| error("http", "auth", KeyProblem::Missing))?;
            ConnectionKind::Http { base_url, auth }
        }
    };
    let connection = Connection {
        label,
        multiple,
        kind,
    };
    Ok((id, connection))
}

fn unique<T>(
    table: &'static str,
    entries: impl IntoIterator<Item = (KindId, T)>,
) -> Result<BTreeMap<KindId, T>, ManifestError> {
    let mut map = BTreeMap::new();
    for (id, entry) in entries {
        if map.contains_key(&id) {
            return Err(ManifestError::Duplicate {
                table,
                id: format!("{id}"),
            });
        }
        map.insert(id, entry);
    }
    Ok(map)
}

fn unique_set<T: Ord + fmt::Display>(
    table: &'static str,
    entries: impl IntoIterator<Item = T>,
) -> Result<BTreeSet<T>, ManifestError> {
    let mut set = BTreeSet::new();
    for entry in entries {
        if set.contains(&entry) {
            return Err(ManifestError::Duplicate {
                table,
                id: format!("{entry}"),
            });
        }
        set.insert(entry);
    }
    Ok(set)
}

/// Why a manifest whose tables parse is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// Two entries of one table have the same ID, event kind, or path.
    Duplicate { table: &'static str, id: String },
    /// A connection lacks a key of its kind, or has one of the other kind.
    Connection {
        connection: KindId,
        kind: &'static str,
        key: &'static str,
        problem: KeyProblem,
    },
    /// A resolver reads a prompt that the manifest does not declare.
    UnknownPrompt { resolver: KindId, prompt: KindId },
    /// A join kind names no step kind for any stage.
    NoStage { join_kind: KindId },
    /// A join kind names a step kind that the manifest does not declare.
    UnknownStepKind {
        join_kind: KindId,
        step_kind: KindId,
    },
    /// A join kind names a step kind that cannot run at the stage.
    StageRunIn {
        join_kind: KindId,
        stage: JoinStage,
        step_kind: KindId,
    },
    /// An importer's file name extension is empty, or holds a dot, a slash, or
    /// a control character.
    Extension { importer: KindId, extension: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyProblem {
    Missing,
    OtherKind,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate { table, id } => {
                write!(f, "two `[[{table}]]` tables declare `{id}`")
            }
            Self::Connection {
                connection,
                kind,
                key,
                problem: KeyProblem::Missing,
            } => write!(f, "the {kind} connection `{connection}` needs `{key}`"),
            Self::Connection {
                connection,
                kind,
                key,
                problem: KeyProblem::OtherKind,
            } => write!(
                f,
                "the {kind} connection `{connection}` has the key `{key}`, which belongs to another kind"
            ),
            Self::UnknownPrompt { resolver, prompt } => write!(
                f,
                "the resolver `{resolver}` reads the prompt `{prompt}`, which the manifest does not declare"
            ),
            Self::NoStage { join_kind } => {
                write!(f, "the join kind `{join_kind}` names no step kind")
            }
            Self::UnknownStepKind {
                join_kind,
                step_kind,
            } => write!(
                f,
                "the join kind `{join_kind}` names the step kind `{step_kind}`, which the manifest does not declare"
            ),
            Self::StageRunIn {
                join_kind,
                stage,
                step_kind,
            } => write!(
                f,
                "the join kind `{join_kind}` names the step kind `{step_kind}` for the stage `{}`, where that step kind cannot run",
                stage_name(*stage)
            ),
            Self::Extension {
                importer,
                extension,
            } => write!(
                f,
                "the importer `{importer}` has the file name extension {extension:?}. An extension is not empty and holds no dot, slash, or control character"
            ),
        }
    }
}

impl core::error::Error for ManifestError {}

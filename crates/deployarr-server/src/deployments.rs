//! Deployments: a registration matches a PC to its pre-staged record, and
//! the server creates and plans the deployment that the agent runs.
//!
//! A registration takes the PC's identity facts and optionally its other
//! facts. The server keeps the usable identity facts through
//! [`UsableIdentity`], matches their MAC addresses against the pre-staged
//! records, and builds the wipe authority with
//! [`WipeAuthority::from_pre_staged_match`]. It pins the latest version of
//! the record's task sequence, sets a variable for each other fact that is
//! one value, applies the record's variables and then the sequence's
//! defaults, checks the variables with [`check_deployment_vars`], plans the
//! program with no expansions, and freezes the content manifest and the OS
//! images that the program names. For a program
//! with an `apply_drivers` step it also freezes every driver package that the
//! latest scan of the driver folder stored. A default,
//! the check, the plan, or the manifest that fails stores the deployment as
//! Failed.
//!
//! A program that activates Windows needs the product key. A registration
//! from WinPE that holds none, or a wrong one, gets a prompt for it, and the
//! server stores nothing. One from a running Windows stores the deployment as
//! Failed.
//!
//! A `ReadyToUse` deployment from WinPE also gets the config's local admin
//! account's name as a variable, once it plans. Any deployment fails when its
//! record or a default names that variable.
//!
//! When the PC's latest deployment failed the same way from the same inputs
//! before the server planned it, the server stores nothing and answers that
//! deployment.
//!
//! A PC has at most one running deployment. A registration looks for a
//! running deployment whose PC reported the matched record's MAC address,
//! so it finds the PC's deployment also after an admin moved the PC's
//! record to another of its MAC addresses. A registration that finds one,
//! such as one that the agent sent again after a crash, answers that
//! deployment with a new credential while the agent has made no call with
//! the old one, and the old credential stops working. After the agent's
//! first call it answers that the deployment is running, with no
//! credential. When the PCs of two running deployments reported that MAC
//! address, the server cannot tell which PC registers, and answers that the
//! MAC address is ambiguous.
//!
//! Each deployment has a random [`Credential`]. The server stores only its
//! SHA-256, and [`authorize`] checks a credential against it and records
//! the agent's first call.
//!
//! An admin ends a running deployment whose agent is gone with
//! [`end_by_admin`]. Its credential then stops working, and the PC's next
//! registration plans a new deployment.
//!
//! The server keeps a bounded number of deployments for each MAC address.
//! When it stores a new one, it deletes the older ended ones in the same
//! transaction: all but the 10 newest and the newest Succeeded one.

mod images;

use std::collections::BTreeSet;

use anyhow::{Context, bail};
use deployarr_core::action::BuiltinAction;
use deployarr_core::agent_api::{
    AgentEnvironment, Credential, DeploymentResult, DriverFile, DriverPackage, Facts,
    FailedDeployment, ImageEntry, ManifestEntry, Registered, Registration, Sha256,
};
use deployarr_core::deployment::DeploymentId;
use deployarr_core::end_state::EndState;
use deployarr_core::lookup::{IdentityKind, UsableIdentity, WipeAuthority};
use deployarr_core::mac::MacAddress;
use deployarr_core::plan::{Expansions, plan};
use deployarr_core::program::{Instr, Program};
use deployarr_core::prompt::PromptSpec;
use deployarr_core::save::CheckInputs;
use deployarr_core::sequence::{AuthoredSequence, DefaultVars};
use deployarr_core::store::{Sensitivity, SetSource, Vars};
use deployarr_core::unattend::{LOCAL_ADMIN_NAME_VAR, check_deployment_vars, end_state};
use serde_json::json;
use sqlx::{SqliteConnection, SqliteExecutor, SqlitePool};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::config::LocalAdmin;
use crate::content::{self, ManifestError, sha256_of};
use crate::db;
use crate::http::{DEPLOYMENT_LIMIT, ENDED_DEPLOYMENTS_KEPT};
use crate::os_images;
use crate::pki;
use crate::pre_staged::{self, Record};
use crate::product_key::{self, PRODUCT_KEY_VAR, Refused};
use crate::reports;
use crate::sequences;

/// How many times a registration looks for a running deployment again when
/// another registration of the same PC created or ended one first.
const REGISTER_ATTEMPTS: usize = 8;

/// The statements that delete one deployment, in order. Each takes the
/// deployment's ID. A table with a foreign key to `deployments` needs its
/// own statement before the last one. Without it, a PC's registration fails
/// once the server has a deployment of that PC to delete.
const DELETE_DEPLOYMENT: [&str; 6] = [
    "DELETE FROM deployment_content WHERE deployment_id = ?",
    "DELETE FROM deployment_driver_files WHERE deployment_id = ?",
    "DELETE FROM deployment_images WHERE deployment_id = ?",
    "DELETE FROM deployment_events WHERE deployment_id = ?",
    "DELETE FROM deployment_logs WHERE deployment_id = ?",
    "DELETE FROM deployments WHERE id = ?",
];

/// The error of a deployment that an admin ended.
pub const ENDED_BY_ADMIN: &str = "an admin ended the deployment";

/// What a registration did.
#[derive(Debug)]
pub enum Outcome {
    /// It created a running deployment.
    Created(Registered),
    /// The PC already had a running deployment whose agent had made no call
    /// with its credential. The answer holds it with a new credential.
    Resumed(Registered),
    /// The PC already had a running deployment whose agent had made a call
    /// with its credential. It holds the deployment's ID, and no
    /// credential.
    Running(DeploymentId),
    /// It created a deployment and stored it as Failed.
    Failed(FailedDeployment),
    /// The plan failed as the latest deployment of the record's MAC address
    /// did, from the same task sequence, version, and variables, with the
    /// same error. That deployment also failed before the server planned
    /// it, so it never ran. It stored nothing, and holds that deployment.
    FailedAgain(FailedDeployment),
    /// The server needs the technician's answers to the prompt `spec`. `error`
    /// says why it refused the ones of this registration. It stored nothing.
    Prompt {
        spec: PromptSpec,
        error: Option<String>,
    },
    /// The registration answers a field that no prompt for the PC has. It
    /// stored nothing.
    UnknownAnswer,
    /// The deployment would store more than [`DEPLOYMENT_LIMIT`]. It created
    /// no deployment.
    TooLarge,
    /// No pre-staged record matches a usable MAC address, and it created no
    /// deployment.
    NoMatch,
    /// Records match more than one of the PC's MAC addresses, or the PCs of
    /// more than one running deployment reported the matched record's MAC
    /// address. It created no deployment and changed none.
    Ambiguous(Vec<MacAddress>),
}

/// Registers the PC that sent `registration`. Planning reads its readiness
/// defaults from `inputs`, the save check's inputs. It reads the images from
/// the database and not from `inputs`, so the blobs that it freezes are those
/// of the images that it planned with. A new `ReadyToUse` deployment from
/// WinPE gets the account of `local_admin`.
pub async fn register(
    pool: &SqlitePool,
    inputs: &CheckInputs,
    local_admin: &LocalAdmin,
    registration: &Registration,
    now: OffsetDateTime,
) -> anyhow::Result<Outcome> {
    // Blank values and placeholders, such as `00:00:00:00:00:00`, never
    // match, because two PCs could share them.
    let Some(identity) = UsableIdentity::from_gathered(&registration.identity) else {
        return Ok(Outcome::NoMatch);
    };
    let macs: BTreeSet<MacAddress> = identity
        .of_kind(IdentityKind::Mac)
        .filter_map(|fact| fact.value.parse().ok())
        .collect();
    let mut records = Vec::new();
    for mac in macs {
        if let Some(record) = pre_staged::find(pool, mac).await? {
            records.push(record);
        }
    }
    let record = match records.len() {
        0 => return Ok(Outcome::NoMatch),
        1 => records.remove(0),
        _ => {
            return Ok(Outcome::Ambiguous(
                records.into_iter().map(|record| record.mac).collect(),
            ));
        }
    };
    let authority = WipeAuthority::from_pre_staged_match(&identity, IdentityKind::Mac)
        .context("build the wipe authority of a pre-staged match")?;

    for _ in 0..REGISTER_ATTEMPTS {
        match running(pool, record.mac).await?.as_slice() {
            [] => {}
            [id] => match resume(pool, id).await? {
                Some(outcome) => return Ok(outcome),
                // The deployment ended, or its agent made its first call,
                // since the read. Look again.
                None => continue,
            },
            _ => return Ok(Outcome::Ambiguous(vec![record.mac])),
        }
        let planned =
            match plan_deployment(pool, inputs, local_admin, registration, &record).await? {
                Ok(planned) => planned,
                Err(outcome) => return Ok(outcome),
            };
        if let Err(error) = &planned.result
            && let Some(failed) = failed_again(pool, &record, &planned, error).await?
        {
            return Ok(Outcome::FailedAgain(failed));
        }
        if let Some(outcome) = insert(pool, registration, &record, &authority, planned, now).await?
        {
            return Ok(outcome);
        }
        // Another registration of the same PC created a running deployment
        // between the read and the insert. Answer that one.
    }
    bail!("other registrations of the PC kept changing its running deployment")
}

/// A deployment that the server planned, before it is stored.
struct Planned {
    sequence_version: u32,
    variables: Vars,
    result: Result<(Program, Vec<ManifestEntry>, Vec<ImageEntry>), String>,
}

/// Pins the latest version of the record's sequence, sets the variables of
/// the PC's facts, applies the record's variables, the typed product key, and
/// then the sequence's defaults, checks the variables, plans the program, and
/// freezes its manifest and its images. No record's variable or default
/// replaces a fact's variable. An error that the deployment's inputs cause
/// goes in `result`. An error that the server causes, such as a database
/// error, fails the call.
///
/// Only a deployment that plans gets the account of `local_admin`, so a
/// changed name does not make a repeated failure a new one.
///
/// The inner error is the outcome of a registration whose answers the server
/// asks for or refuses, and nothing is stored for it.
async fn plan_deployment(
    pool: &SqlitePool,
    inputs: &CheckInputs,
    local_admin: &LocalAdmin,
    registration: &Registration,
    record: &Record,
) -> anyhow::Result<Result<Planned, Outcome>> {
    let (sequence_version, document) = sequences::latest(pool, &record.task_sequence)
        .await?
        .with_context(|| {
            format!(
                "the server stores no task sequence `{}`, which the pre-staged record of {} names",
                record.task_sequence, record.mac
            )
        })?;
    let sequence = AuthoredSequence::from_json(&document).with_context(|| {
        format!(
            "the stored version {sequence_version} of `{}`",
            record.task_sequence
        )
    })?;
    let mut variables = registration
        .facts
        .as_ref()
        .map(Facts::vars)
        .unwrap_or_default();
    // One read gives the facts that the program is planned with and the blobs
    // that the deployment keeps, so an import at the same time cannot mix two
    // images. The expansions belong to each deployment. Planning reads no
    // variable, so it comes before the defaults, which can read the product
    // key.
    let stored_images = os_images::list(pool).await?;
    let program = plan(
        &sequence,
        &Expansions::new(),
        &os_images::facts(&stored_images),
        &inputs.readiness,
    );
    // A program that does not plan fails below, with no prompt.
    let typed = program.as_ref().map_or(Ok(None), |program| {
        product_key::typed(program, &registration.answers)
    });
    let product_key = match typed {
        Ok(key) => key,
        Err(Refused::UnknownField) => return Ok(Err(Outcome::UnknownAnswer)),
        Err(Refused::Ask { spec, error })
            if registration.environment == Some(AgentEnvironment::WinPe) =>
        {
            return Ok(Err(Outcome::Prompt { spec, error }));
        }
        Err(Refused::Ask { .. }) => {
            return Ok(Ok(Planned {
                sequence_version,
                variables,
                result: Err(format!(
                    "the task sequence activates Windows and needs a product key in `{PRODUCT_KEY_VAR}`, and only an agent in WinPE can ask the technician for it"
                )),
            }));
        }
    };
    let checked = match sets_local_admin(record, &sequence.default_vars) {
        Some(error) => Err(error),
        None => {
            record
                .apply(&mut variables)
                .with_context(|| format!("the stored variables of {}", record.mac))?;
            if let Some(key) = product_key {
                let name = PRODUCT_KEY_VAR.parse().context("a variable's name")?;
                variables.set(name, key, Sensitivity::Secret, SetSource::Prompt)?;
            }
            match sequence.default_vars.apply(&mut variables) {
                Ok(_) => check_deployment_vars(&variables, registration.environment)
                    .map_err(|error| error.to_string())
                    .and_then(|()| creates_local_admin(&variables, registration.environment)),
                Err(error) => Err(error.to_string()),
            }
        }
    };
    let creates_local_admin = match checked {
        Ok(creates) => creates,
        Err(error) => {
            return Ok(Ok(Planned {
                sequence_version,
                variables,
                result: Err(error),
            }));
        }
    };
    let program = match program {
        Ok(program) => program,
        Err(errors) => {
            return Ok(Ok(Planned {
                sequence_version,
                variables,
                result: Err(format!("the task sequence does not plan: {errors}")),
            }));
        }
    };
    let result = match content::manifest(pool, &program).await {
        Ok(manifest) => {
            let images = images::of_program(&program, &stored_images)?;
            Ok((program, manifest, images))
        }
        Err(error @ ManifestError::Unknown(_)) => Err(error.to_string()),
        Err(ManifestError::Library(error)) => return Err(error),
    };
    if result.is_ok() && creates_local_admin {
        let variable = LOCAL_ADMIN_NAME_VAR.parse().context("a variable's name")?;
        let name = local_admin.name.as_str();
        variables.set(variable, name, Sensitivity::Plain, SetSource::Server)?;
    }
    Ok(Ok(Planned {
        sequence_version,
        variables,
        result,
    }))
}

/// The error of a record or a sequence default that names the variable of the
/// local admin account, which only the server sets. `None` when neither names
/// it.
fn sets_local_admin(record: &Record, defaults: &DefaultVars) -> Option<String> {
    let reserved = |name: &str| name.eq_ignore_ascii_case(LOCAL_ADMIN_NAME_VAR);
    let place = if record
        .variables
        .iter()
        .any(|var| reserved(var.name.as_str()))
    {
        "the pre-staged record".to_owned()
    } else {
        let index = defaults
            .into_iter()
            .position(|default| reserved(default.name.as_str()))?;
        format!("default_vars[{index}]")
    };
    Some(format!(
        "{place} sets `{LOCAL_ADMIN_NAME_VAR}`, and only the server sets it, from its config file"
    ))
}

/// Whether the deployment creates the local admin account, which a
/// `ReadyToUse` deployment from WinPE does.
fn creates_local_admin(
    variables: &Vars,
    environment: Option<AgentEnvironment>,
) -> Result<bool, String> {
    let end_state = end_state(variables).map_err(|error| error.to_string())?;
    Ok(environment == Some(AgentEnvironment::WinPe) && end_state == Some(EndState::ReadyToUse))
}

/// The latest deployment of the record's MAC address, when it failed with
/// `error` before the server planned it and has the task sequence, version,
/// and variables that `planned` has. `None` otherwise, such as when the
/// latest deployment succeeded.
///
/// A deployment that failed while it ran is never the answer, even when the
/// agent's reason is the same text. Such a row has a program, because the
/// server stores one with every plan that succeeds, and an agent reports
/// only on a running deployment. A row that failed before the server
/// planned it has none.
///
/// The server plans every registration again before it looks, because the
/// content library is an input that the stored deployment does not record.
/// So an upload of the missing content takes effect at the next
/// registration. `created_at` holds whole seconds, so the row ID, which
/// grows with each insert, breaks a tie.
async fn failed_again(
    pool: &SqlitePool,
    record: &Record,
    planned: &Planned,
    error: &str,
) -> anyhow::Result<Option<FailedDeployment>> {
    type Latest = (String, String, bool, String, i64, Option<String>, String);
    let latest: Option<Latest> = sqlx::query_as(
        "SELECT id, state, program IS NULL, sequence_id, sequence_version, error, variables \
         FROM deployments WHERE mac = ? ORDER BY created_at DESC, rowid DESC LIMIT 1",
    )
    .bind(record.mac.to_string())
    .fetch_optional(pool)
    .await
    .context("read the latest deployment of a MAC address")?;
    let Some((id, state, unplanned, sequence_id, version, stored_error, variables)) = latest else {
        return Ok(None);
    };
    let same = state == "failed"
        && unplanned
        && sequence_id == record.task_sequence.as_str()
        && version == i64::from(planned.sequence_version)
        && stored_error.as_deref() == Some(error);
    if !same {
        return Ok(None);
    }
    let stored: serde_json::Value = serde_json::from_str(&variables)
        .with_context(|| format!("the stored variables of {id}"))?;
    if stored != serde_json::to_value(&planned.variables).context("write the variables")? {
        return Ok(None);
    }
    Ok(Some(FailedDeployment {
        deployment_id: DeploymentId(
            Uuid::try_parse(&id).with_context(|| format!("the stored deployment ID {id:?}"))?,
        ),
        error: error.to_owned(),
    }))
}

/// Stores a planned deployment with the facts that the registration holds
/// and a new credential, and deletes the older deployments of the record's
/// MAC address that [`delete_older`] names. Returns `None` when a deployment
/// of that MAC address is running.
async fn insert(
    pool: &SqlitePool,
    registration: &Registration,
    record: &Record,
    authority: &WipeAuthority,
    planned: Planned,
    now: OffsetDateTime,
) -> anyhow::Result<Option<Outcome>> {
    let id = new_id()?;
    let credential = new_credential()?;
    let (state, error, program, manifest, images) = match &planned.result {
        Ok((program, manifest, images)) => (
            "running",
            None,
            Some(program),
            manifest.as_slice(),
            images.as_slice(),
        ),
        Err(error) => ("failed", Some(error.as_str()), None, &[][..], &[][..]),
    };
    let program_json = program
        .map(serde_json::to_string)
        .transpose()
        .context("write the program")?;
    let variables = serde_json::to_string(&planned.variables).context("write the variables")?;
    let facts = registration
        .facts
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .context("write the facts")?;
    let authority = authority_json(authority).to_string();
    let stored = [
        Some(authority.as_str()),
        error,
        program_json.as_deref(),
        Some(variables.as_str()),
        facts.as_deref(),
    ];
    if stored.into_iter().flatten().map(str::len).sum::<usize>() > DEPLOYMENT_LIMIT {
        return Ok(Some(Outcome::TooLarge));
    }
    // One transaction, so a crash leaves the whole deployment or none. It
    // takes the write lock as it begins, so it waits for the lock only there.
    let mut write = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(db::write_error)
        .context("begin storing a deployment")?;
    if state == "failed" {
        // The unique index refuses only a second running deployment. A
        // Failed one beside a running one would pass the number of
        // deployments that one MAC address can have.
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM deployments WHERE mac = ? AND state = 'running')",
        )
        .bind(record.mac.to_string())
        .fetch_one(&mut *write)
        .await
        .context("look for a running deployment of a MAC address")?;
        if running {
            return Ok(None);
        }
    }
    let inserted = sqlx::query(
        "INSERT INTO deployments (id, mac, authority, sequence_id, sequence_version, state, \
         error, program, variables, credential_sha256, created_at, facts, environment) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(record.mac.to_string())
    .bind(authority)
    .bind(record.task_sequence.as_str())
    .bind(i64::from(planned.sequence_version))
    .bind(state)
    .bind(error)
    .bind(program_json)
    .bind(&variables)
    .bind(credential_hash(&credential).to_string())
    .bind(now.unix_timestamp())
    .bind(facts)
    .bind(registration.environment.map(AgentEnvironment::as_str))
    .execute(&mut *write)
    .await;
    match inserted {
        Ok(_) => {}
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => return Ok(None),
        Err(error) => return Err(error).context("store a deployment"),
    }
    for (position, entry) in manifest.iter().enumerate() {
        sqlx::query(
            "INSERT INTO deployment_content (deployment_id, position, content, sha256, size) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(i64::try_from(position).context("the manifest's length")?)
        .bind(entry.content.as_str())
        .bind(entry.sha256.to_string())
        .bind(i64::try_from(entry.size).context("the size of a manifest entry")?)
        .execute(&mut *write)
        .await
        .context("store a deployment's manifest")?;
    }
    images::insert(&mut write, &id.to_string(), images).await?;
    if program.is_some_and(applies_drivers) {
        // The blobs of an earlier scan stay in the content store, so each
        // frozen file keeps its blob.
        sqlx::query(
            "INSERT INTO deployment_driver_files (deployment_id, package, path, sha256, size) \
             SELECT ?, package, path, sha256, size FROM driver_package_files",
        )
        .bind(id.to_string())
        .execute(&mut *write)
        .await
        .context("store a deployment's driver packages")?;
    }
    let drivers = drivers(&mut *write, &id.to_string()).await?;
    delete_older(&mut write, record.mac, id).await?;
    write.commit().await.context("store a deployment")?;
    let Planned {
        variables, result, ..
    } = planned;
    Ok(Some(match result {
        Ok((program, manifest, images)) => Outcome::Created(Registered {
            deployment_id: DeploymentId(id),
            program,
            variables,
            manifest,
            drivers,
            images,
            credential,
        }),
        Err(error) => Outcome::Failed(FailedDeployment {
            deployment_id: DeploymentId(id),
            error,
        }),
    }))
}

/// Deletes the ended deployments of `mac` that are older than its
/// [`ENDED_DEPLOYMENTS_KEPT`] newest ended ones, except the newest Succeeded
/// one, which describes what the PC last got. `new` is the deployment that
/// the same transaction stored. It stays and does not count. A running
/// deployment always stays.
///
/// `created_at` holds whole seconds, so the row ID breaks a tie. A delete
/// never makes SQLite give a row ID again, because `new` holds the largest.
async fn delete_older(
    write: &mut SqliteConnection,
    mac: MacAddress,
    new: Uuid,
) -> anyhow::Result<()> {
    let ended: Vec<(String, bool)> = sqlx::query_as(
        "SELECT id, state = 'succeeded' FROM deployments \
         WHERE mac = ? AND state IN ('succeeded', 'failed') AND id <> ? \
         ORDER BY created_at DESC, rowid DESC",
    )
    .bind(mac.to_string())
    .bind(new.to_string())
    .fetch_all(&mut *write)
    .await
    .context("read the ended deployments of a MAC address")?;
    let newest_succeeded = ended.iter().position(|(_, succeeded)| *succeeded);
    for (place, (id, _)) in ended.iter().enumerate().skip(ENDED_DEPLOYMENTS_KEPT) {
        if Some(place) != newest_succeeded {
            delete(write, id).await?;
        }
    }
    Ok(())
}

/// Deletes the deployment `id` and each row that belongs to it. The blobs
/// that its manifest, its driver packages, and its images name stay in the
/// content store.
async fn delete(write: &mut SqliteConnection, id: &str) -> anyhow::Result<()> {
    for statement in DELETE_DEPLOYMENT {
        sqlx::query(statement)
            .bind(id)
            .execute(&mut *write)
            .await
            .with_context(|| format!("delete the old deployment {id}: {statement}"))?;
    }
    Ok(())
}

/// The IDs of the running deployments whose PC reported `mac`, the MAC
/// address of the record that a registration matched.
///
/// A deployment keeps the PC's usable MAC facts in its wipe authority, as
/// the agent sent them. They compare as [`MacAddress`] values, so case and
/// separator do not matter. A deployment matched through a record for
/// `mac` is among them, because its PC reported `mac`. The server reads
/// every running deployment, and there is one for each PC that deploys at
/// that moment.
async fn running(pool: &SqlitePool, mac: MacAddress) -> anyhow::Result<Vec<String>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, authority FROM deployments WHERE state = 'running'")
            .fetch_all(pool)
            .await
            .context("read the running deployments")?;
    let mut found = Vec::new();
    for (id, authority) in rows {
        let authority: serde_json::Value = serde_json::from_str(&authority)
            .with_context(|| format!("the stored wipe authority of {id}"))?;
        let facts = authority
            .pointer("/pre_staged_match/facts")
            .and_then(serde_json::Value::as_array);
        let reported = facts.into_iter().flatten().any(|fact| {
            fact["kind"] == "mac"
                && fact["value"]
                    .as_str()
                    .and_then(|value| value.parse::<MacAddress>().ok())
                    == Some(mac)
        });
        if reported {
            found.push(id);
        }
    }
    Ok(found)
}

/// The running deployment `id`. While its agent has made no call with its
/// credential, it is [`Outcome::Resumed`] with a new credential that
/// replaces the stored one. After that call it is [`Outcome::Running`].
/// `None` when it is no longer running, or when its agent made its first
/// call between the read and the credential's replacement, so the caller
/// looks again.
async fn resume(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<Outcome>> {
    let row: Option<(String, Option<String>, String, bool)> = sqlx::query_as(
        "SELECT id, program, variables, credential_used FROM deployments \
         WHERE id = ? AND state = 'running'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .context("read the PC's running deployment")?;
    let Some((id, program, variables, used)) = row else {
        return Ok(None);
    };
    let deployment_id = DeploymentId(
        Uuid::try_parse(&id).with_context(|| format!("the stored deployment ID {id:?}"))?,
    );
    if used {
        return Ok(Some(Outcome::Running(deployment_id)));
    }
    let credential = new_credential()?;
    let rotated = sqlx::query(
        "UPDATE deployments SET credential_sha256 = ? \
         WHERE id = ? AND state = 'running' AND credential_used = 0",
    )
    .bind(credential_hash(&credential).to_string())
    .bind(&id)
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("replace a deployment's credential")?;
    if rotated.rows_affected() == 0 {
        // The deployment ended, or its agent made its first call, between
        // the read and the update. The caller looks again.
        return Ok(None);
    }
    let program = program.with_context(|| format!("the running deployment {id} has no program"))?;
    Ok(Some(Outcome::Resumed(Registered {
        deployment_id,
        program: serde_json::from_str(&program)
            .with_context(|| format!("the stored program of {id}"))?,
        variables: serde_json::from_str(&variables)
            .with_context(|| format!("the stored variables of {id}"))?,
        manifest: manifest(pool, &id).await?,
        drivers: drivers(pool, &id).await?,
        images: images::read(pool, &id).await?,
        credential,
    })))
}

/// The manifest that the server froze for the deployment `id`.
async fn manifest(pool: &SqlitePool, id: &str) -> anyhow::Result<Vec<ManifestEntry>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT content, sha256, size FROM deployment_content WHERE deployment_id = ? \
         ORDER BY position",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .context("read a deployment's manifest")?;
    rows.into_iter()
        .map(|(content, sha256, size)| {
            Ok(ManifestEntry {
                content: content
                    .parse()
                    .with_context(|| format!("the stored content name {content:?} of {id}"))?,
                sha256: sha256
                    .parse()
                    .with_context(|| format!("the stored SHA-256 of `{content}` in {id}"))?,
                size: u64::try_from(size)
                    .with_context(|| format!("the stored size of `{content}` in {id}"))?,
            })
        })
        .collect()
}

/// Whether `program` has an `apply_drivers` step. The compiler drops a disabled
/// step. Until the driver library exists, no `selection` picks among the
/// packages, so the step gets each one.
fn applies_drivers(program: &Program) -> bool {
    program.instrs().iter().any(|instr| {
        matches!(
            instr,
            Instr::Exec {
                action: BuiltinAction::ApplyDrivers { .. },
                ..
            }
        )
    })
}

/// The driver packages that the server froze for the deployment `id`, by
/// name, each with its files by path.
async fn drivers(db: impl SqliteExecutor<'_>, id: &str) -> anyhow::Result<Vec<DriverPackage>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT package, path, sha256, size FROM deployment_driver_files \
         WHERE deployment_id = ? ORDER BY package, path",
    )
    .bind(id)
    .fetch_all(db)
    .await
    .context("read a deployment's driver packages")?;
    let mut packages: Vec<DriverPackage> = Vec::new();
    for (name, path, sha256, size) in rows {
        let file = DriverFile {
            path: path.parse().with_context(|| {
                format!("the stored path of the driver file `{name}/{path}` in {id}")
            })?,
            sha256: sha256.parse().with_context(|| {
                format!("the stored SHA-256 of the driver file `{name}/{path}` in {id}")
            })?,
            size: u64::try_from(size).with_context(|| {
                format!("the stored size of the driver file `{name}/{path}` in {id}")
            })?,
        };
        match packages.last_mut() {
            Some(package) if package.name.as_str() == name => package.files.push(file),
            _ => packages.push(DriverPackage {
                name: name.parse().with_context(|| {
                    format!("the stored name of the driver package {name:?} in {id}")
                })?,
                files: vec![file],
            }),
        }
    }
    Ok(packages)
}

/// A call that held its deployment's credential when [`authorize`] checked
/// it.
///
/// An admin can end the deployment after that check, while the server still
/// reads the call's body. So each write of a report matches both fields, and
/// writes nothing once the credential has stopped working.
#[derive(Debug, Clone, Copy)]
pub struct Caller {
    pub id: Uuid,
    /// The stored hash of the credential that the call holds.
    pub credential_sha256: Sha256,
}

/// The call that holds `credential`, when it is the credential of the
/// deployment `id`. A deployment that the server does not hold has no
/// credential.
///
/// The first call that the credential authorizes marks it used, so a later
/// registration of the PC cannot replace it.
pub async fn authorize(
    pool: &SqlitePool,
    id: Uuid,
    credential: &Credential,
) -> anyhow::Result<Option<Caller>> {
    let stored: Option<(String, bool)> =
        sqlx::query_as("SELECT credential_sha256, credential_used FROM deployments WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(pool)
            .await
            .context("read a deployment's credential hash")?;
    let Some((stored, used)) = stored else {
        return Ok(None);
    };
    let stored: Sha256 = stored
        .parse()
        .with_context(|| format!("the stored credential hash of {id}"))?;
    // Compare every byte, so the time taken does not say how many match.
    let given = credential_hash(credential);
    let differ = stored
        .as_bytes()
        .iter()
        .zip(given.as_bytes())
        .fold(0, |differ, (a, b)| differ | (a ^ b));
    if differ != 0 {
        return Ok(None);
    }
    if !used {
        // The update matches the hash too, so a registration or an admin
        // that replaced the credential since the read leaves this call
        // refused.
        let marked = sqlx::query(
            "UPDATE deployments SET credential_used = 1 \
             WHERE id = ? AND credential_sha256 = ?",
        )
        .bind(id.to_string())
        .bind(given.to_string())
        .execute(pool)
        .await
        .map_err(db::write_error)
        .context("record a deployment's first call")?;
        if marked.rows_affected() == 0 {
            return Ok(None);
        }
    }
    Ok(Some(Caller {
        id,
        credential_sha256: given,
    }))
}

/// Ends the deployment `id` as Failed, when it is still running, with the
/// error [`ENDED_BY_ADMIN`]. Returns how the deployment ended, which is its
/// earlier result when it had already ended. `None` when the server does not
/// hold it.
///
/// Its credential stops working in the same write, so no report can come
/// between the two. A deployment that had already ended keeps its
/// credential, because its agent can still send its log.
pub async fn end_by_admin(pool: &SqlitePool, id: Uuid) -> anyhow::Result<Option<DeploymentResult>> {
    // The hash of a credential that nobody gets, so no call matches it.
    let nobodys = credential_hash(&new_credential()?);
    let updated = sqlx::query(
        "UPDATE deployments SET state = 'failed', error = ?, credential_sha256 = ? \
         WHERE id = ? AND state = 'running'",
    )
    .bind(ENDED_BY_ADMIN)
    .bind(nobodys.to_string())
    .bind(id.to_string())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("end a deployment for an admin")?;
    if updated.rows_affected() == 1 {
        return Ok(Some(DeploymentResult::Failed {
            reason: ENDED_BY_ADMIN.to_owned(),
        }));
    }
    let stored: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT state, error FROM deployments WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(pool)
            .await
            .context("read a deployment's result")?;
    stored
        .map(|(state, error)| reports::stored_result(id, &state, error))
        .transpose()
}

/// Whether the manifest, a driver package, or an OS image of the deployment
/// `id` holds a blob with `sha256`.
pub async fn holds_blob(pool: &SqlitePool, id: Uuid, sha256: &Sha256) -> anyhow::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM deployment_content WHERE deployment_id = ?1 AND sha256 = ?2) \
         OR EXISTS (SELECT 1 FROM deployment_driver_files \
         WHERE deployment_id = ?1 AND sha256 = ?2) \
         OR EXISTS (SELECT 1 FROM deployment_images \
         WHERE deployment_id = ?1 AND sha256 = ?2)",
    )
    .bind(id.to_string())
    .bind(sha256.to_string())
    .fetch_one(pool)
    .await
    .context("look for a blob of a deployment")
}

/// The hash that the server stores for `credential`: the SHA-256 of its
/// text.
fn credential_hash(credential: &Credential) -> Sha256 {
    sha256_of(credential.expose().as_bytes())
}

/// The stored form of a wipe authority, such as
/// `{"pre_staged_match": {"facts": [{"kind": "mac", "value": "..."}]}}`.
fn authority_json(authority: &WipeAuthority) -> serde_json::Value {
    match authority {
        WipeAuthority::PreStagedMatch(matched) => {
            json!({ "pre_staged_match": { "facts": matched.facts() } })
        }
        WipeAuthority::IdentityMatch(matched) => {
            json!({ "identity_match": { "by": matched.by(), "facts": matched.facts() } })
        }
        WipeAuthority::TechnicianEntry(entry) => {
            json!({ "technician_entry": { "by": entry.by(), "prompt": entry.prompt() } })
        }
        WipeAuthority::ManualPick(pick) => {
            json!({ "manual_pick": { "task_sequence": pick.task_sequence() } })
        }
    }
}

/// A new version 4 UUID.
fn new_id() -> anyhow::Result<Uuid> {
    Ok(uuid::Builder::from_random_bytes(random_bytes()?).into_uuid())
}

fn new_credential() -> anyhow::Result<Credential> {
    Ok(Credential::from_random_bytes(random_bytes()?))
}

/// Random bytes from the TLS provider's secure random source.
fn random_bytes<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut bytes = [0; N];
    pki::provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("the secure random source failed"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestDir, script_sequence_json, times_out_then_succeeds};
    use axum::body::Body;
    use deployarr_core::agent_api::NumberedEvent;
    use deployarr_core::lookup::IdentityFact;
    use deployarr_core::prompt::Answers;
    use std::collections::BTreeMap;
    use std::time::Duration;

    /// The registration of a PC whose one identity fact is the MAC address
    /// `mac`.
    fn pc(mac: &str) -> Registration {
        Registration {
            identity: vec![IdentityFact {
                kind: IdentityKind::Mac,
                value: mac.into(),
            }],
            facts: None,
            environment: None,
            answers: Answers::default(),
        }
    }

    #[tokio::test]
    async fn registrations_at_the_same_time_leave_one_running_deployment() {
        let dir = TestDir::create("deployments-concurrent");
        let pool = db::open(dir.path()).await.unwrap();
        let store = content::Store::open(dir.path()).unwrap();
        let now = OffsetDateTime::now_utc();
        let sequence = AuthoredSequence::from_json(&script_sequence_json("W11", "[]")).unwrap();
        sequences::save(&pool, sequence, now).await.unwrap();
        let name = "scripts/append.ps1".parse().unwrap();
        content::upload(&pool, &store, &name, Body::from("1"), now)
            .await
            .unwrap();
        let record =
            pre_staged::parse(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#).unwrap();
        pre_staged::create(&pool, record).await.unwrap();

        let mut registrations = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let pool = pool.clone();
            registrations.spawn(async move {
                register(
                    &pool,
                    &CheckInputs::default(),
                    &LocalAdmin::default(),
                    &pc("00:15:5d:01:02:03"),
                    now,
                )
                .await
            });
        }
        let mut ids = BTreeSet::new();
        let mut created = 0;
        while let Some(outcome) = registrations.join_next().await {
            match outcome.unwrap().unwrap() {
                Outcome::Created(registered) => {
                    created += 1;
                    ids.insert(registered.deployment_id);
                }
                Outcome::Resumed(registered) => {
                    ids.insert(registered.deployment_id);
                }
                other => panic!("{other:?}"),
            }
        }

        assert_eq!((created, ids.len()), (1, 1));
        let stored: Vec<String> = sqlx::query_scalar("SELECT state FROM deployments")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(stored, ["running"]);
        pool.close().await;
    }

    /// The database of a server that holds the pre-staged record of the MAC
    /// address `00:15:5D:01:02:03`, whose task sequence plans.
    async fn pre_staged_pool(dir: &TestDir) -> SqlitePool {
        let pool = db::open(dir.path()).await.unwrap();
        let store = content::Store::open(dir.path()).unwrap();
        let now = OffsetDateTime::now_utc();
        let sequence = AuthoredSequence::from_json(&script_sequence_json("W11", "[]")).unwrap();
        sequences::save(&pool, sequence, now).await.unwrap();
        let name = "scripts/append.ps1".parse().unwrap();
        content::upload(&pool, &store, &name, Body::from("1"), now)
            .await
            .unwrap();
        let record =
            pre_staged::parse(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#).unwrap();
        pre_staged::create(&pool, record).await.unwrap();
        pool
    }

    /// Registers the PC of [`pre_staged_pool`].
    async fn register_pc(pool: &SqlitePool) -> anyhow::Result<Outcome> {
        let registration = pc("00:15:5D:01:02:03");
        let now = OffsetDateTime::now_utc();
        register(
            pool,
            &CheckInputs::default(),
            &LocalAdmin::default(),
            &registration,
            now,
        )
        .await
    }

    #[tokio::test]
    async fn a_registration_waits_for_a_held_write_lock() {
        let dir = TestDir::create("deployments-lock-wait");
        let pool = pre_staged_pool(&dir).await;
        let lock = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();

        let registration = tokio::spawn({
            let pool = pool.clone();
            async move { register_pc(&pool).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!registration.is_finished());
        lock.rollback().await.unwrap();

        let outcome = registration.await.unwrap().unwrap();
        assert!(matches!(outcome, Outcome::Created(_)), "{outcome:?}");
        pool.close().await;
    }

    #[tokio::test]
    async fn a_write_lock_held_past_the_busy_timeout_gives_a_clear_error() {
        let dir = TestDir::create("deployments-lock-timeout");
        let pool = pre_staged_pool(&dir).await;
        // The server's own options, with a busy timeout that the test can
        // wait out.
        let options = pool.connect_options().as_ref().clone();
        let quick = SqlitePool::connect_with(options.busy_timeout(Duration::from_millis(100)))
            .await
            .unwrap();

        // The first pass creates the deployment, and the second resumes it.
        for resumed in [false, true] {
            let lock = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            let error = register_pc(&quick).await.unwrap_err();
            lock.rollback().await.unwrap();
            let error = format!("{error:#}");
            assert!(error.contains("held the write lock"), "{error}");
            assert!(!error.contains("database is locked"), "{error}");

            // The failed registration changed nothing, so the next one does
            // its work.
            let outcome = register_pc(&quick).await.unwrap();
            assert_eq!(matches!(outcome, Outcome::Resumed(_)), resumed);
            assert_eq!(matches!(outcome, Outcome::Created(_)), !resumed);
        }
        quick.close().await;
        pool.close().await;
    }

    #[tokio::test]
    async fn only_the_deployments_credential_authorizes_it() {
        let dir = TestDir::create("deployments-authorize");
        let pool = db::open(dir.path()).await.unwrap();
        let store = content::Store::open(dir.path()).unwrap();
        let now = OffsetDateTime::now_utc();
        let sequence = AuthoredSequence::from_json(&script_sequence_json("W11", "[]")).unwrap();
        sequences::save(&pool, sequence, now).await.unwrap();
        let name = "scripts/append.ps1".parse().unwrap();
        content::upload(&pool, &store, &name, Body::from("1"), now)
            .await
            .unwrap();
        let record =
            pre_staged::parse(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#).unwrap();
        pre_staged::create(&pool, record).await.unwrap();

        let Outcome::Created(registered) = register(
            &pool,
            &CheckInputs::default(),
            &LocalAdmin::default(),
            &pc("00:15:5D:01:02:03"),
            now,
        )
        .await
        .unwrap() else {
            panic!("no deployment");
        };

        let id = registered.deployment_id.0;
        assert!(
            authorize(&pool, id, &registered.credential)
                .await
                .unwrap()
                .is_some()
        );
        let other = Credential::from_random_bytes([7; 32]);
        assert!(authorize(&pool, id, &other).await.unwrap().is_none());
        assert!(
            authorize(&pool, Uuid::nil(), &registered.credential)
                .await
                .unwrap()
                .is_none()
        );
        // The agent has made a call, so a repeated registration gets no new
        // credential, and the agent's credential keeps working.
        let again = register(
            &pool,
            &CheckInputs::default(),
            &LocalAdmin::default(),
            &pc("00:15:5D:01:02:03"),
            now,
        )
        .await
        .unwrap();
        assert!(
            matches!(again, Outcome::Running(running) if running.0 == id),
            "{again:?}"
        );
        assert!(
            authorize(&pool, id, &registered.credential)
                .await
                .unwrap()
                .is_some()
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn a_plan_failure_never_answers_a_deployment_that_failed_while_running() {
        let dir = TestDir::create("deployments-run-failure");
        let pool = db::open(dir.path()).await.unwrap();
        let store = content::Store::open(dir.path()).unwrap();
        let now = OffsetDateTime::now_utc();
        let sequence = AuthoredSequence::from_json(&script_sequence_json("W11", "[]")).unwrap();
        sequences::save(&pool, sequence, now).await.unwrap();
        let name: deployarr_core::action::ContentRef = "scripts/append.ps1".parse().unwrap();
        content::upload(&pool, &store, &name, Body::from("1"), now)
            .await
            .unwrap();
        let record =
            pre_staged::parse(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#).unwrap();
        pre_staged::create(&pool, record).await.unwrap();
        let registration = pc("00:15:5D:01:02:03");
        let inputs = CheckInputs::default();
        let Outcome::Created(ran) =
            register(&pool, &inputs, &LocalAdmin::default(), &registration, now)
                .await
                .unwrap()
        else {
            panic!("no deployment");
        };
        // The agent reports a failure whose reason is the text of the plan
        // error that comes next.
        let error = ManifestError::Unknown(name.clone()).to_string();
        let reason = DeploymentResult::Failed {
            reason: error.clone(),
        };
        let caller = authorize(&pool, ran.deployment_id.0, &ran.credential)
            .await
            .unwrap()
            .unwrap();
        reports::end(&pool, caller, &reason).await.unwrap();
        // The server offers no content delete yet, so the test removes the
        // file from the library itself, and the next plan fails.
        sqlx::query("DELETE FROM content_library WHERE name = ?")
            .bind(name.as_str())
            .execute(&pool)
            .await
            .unwrap();

        let planned = register(&pool, &inputs, &LocalAdmin::default(), &registration, now)
            .await
            .unwrap();

        let Outcome::Failed(failed) = planned else {
            panic!("{planned:?}");
        };
        assert_ne!(failed.deployment_id, ran.deployment_id);
        assert_eq!(failed.error, error);
        // A repeated plan failure still answers the deployment that failed
        // to plan.
        let again = register(&pool, &inputs, &LocalAdmin::default(), &registration, now)
            .await
            .unwrap();
        assert!(
            matches!(&again, Outcome::FailedAgain(repeat) if *repeat == failed),
            "{again:?}"
        );
        pool.close().await;
    }

    /// A server from before the path check could store such a package.
    #[tokio::test]
    async fn a_stored_driver_package_with_a_bad_path_gives_a_clear_error() {
        let dir = TestDir::create("deployments-bad-driver-path");
        let pool = pre_staged_pool(&dir).await;
        let Outcome::Created(registered) = register_pc(&pool).await.unwrap() else {
            panic!("no deployment");
        };
        let id = registered.deployment_id.0.to_string();
        for (package, path, named) in [
            ("lan", r"..\..\a.sys", r"`lan/..\..\a.sys`"),
            ("a:b", "a.sys", r#""a:b""#),
        ] {
            sqlx::query("DELETE FROM deployment_driver_files")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO deployment_driver_files (deployment_id, package, path, sha256, size) \
                 VALUES (?, ?, ?, ?, 1)",
            )
            .bind(&id)
            .bind(package)
            .bind(path)
            .bind("0".repeat(64))
            .execute(&pool)
            .await
            .unwrap();

            let error = register_pc(&pool).await.unwrap_err().to_string();

            assert!(error.contains(named), "{error}");
            assert!(error.contains(&id), "{error}");
        }
        pool.close().await;
    }

    #[tokio::test]
    async fn a_first_call_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("deployments-authorize-lock");
        let pool = pre_staged_pool(&dir).await;
        let Outcome::Created(registered) = register_pc(&pool).await.unwrap() else {
            panic!("no deployment");
        };

        let context = "record a deployment's first call";
        let authorized = times_out_then_succeeds(&pool, context, async |pool| {
            authorize(pool, registered.deployment_id.0, &registered.credential).await
        })
        .await;

        assert!(authorized.is_some());
        pool.close().await;
    }

    /// Registers the PC of [`pre_staged_pool`], stores an event and a log,
    /// ends the deployment as Failed, and returns a call of its agent.
    async fn run_and_fail(pool: &SqlitePool) -> Caller {
        let Outcome::Created(registered) = register_pc(pool).await.unwrap() else {
            panic!("no deployment");
        };
        let id = registered.deployment_id.0;
        let caller = authorize(pool, id, &registered.credential)
            .await
            .unwrap()
            .unwrap();
        let now = OffsetDateTime::now_utc();
        let recorded = reports::record_events(pool, caller, &one_event(), now).await;
        assert_eq!(recorded.unwrap(), reports::Recorded::Stored);
        assert!(reports::store_log(pool, caller, b"log", now).await.unwrap());
        assert_eq!(
            reports::end(pool, caller, &failure()).await.unwrap(),
            reports::Ended::Now
        );
        caller
    }

    fn one_event() -> Vec<NumberedEvent> {
        serde_json::from_str(
            r#"[{"number": 1, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "1"}}}]"#,
        )
        .unwrap()
    }

    fn failure() -> DeploymentResult {
        DeploymentResult::Failed {
            reason: "a step failed".to_owned(),
        }
    }

    /// How many rows of the deployment `id` each table holds that has a
    /// foreign key to `deployments`. The tables come from the database's
    /// schema, so a table that a later migration adds is among them.
    async fn rows_by_table(connection: &mut SqliteConnection, id: &str) -> BTreeMap<String, i64> {
        let keys: Vec<(String, String)> = sqlx::query_as(
            "SELECT t.name, k.\"from\" FROM sqlite_schema t \
             JOIN pragma_foreign_key_list(t.name) k \
             WHERE t.type = 'table' AND k.\"table\" = 'deployments' COLLATE NOCASE",
        )
        .fetch_all(&mut *connection)
        .await
        .unwrap();
        let mut rows = BTreeMap::new();
        for (table, column) in keys {
            let count = format!("SELECT count(*) FROM \"{table}\" WHERE \"{column}\" = ?");
            let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
                .bind(id)
                .fetch_one(&mut *connection)
                .await
                .unwrap();
            *rows.entry(table).or_default() += count;
        }
        rows
    }

    /// The tables that still hold a row of the deployment `id` after
    /// [`delete`]. It changes nothing.
    async fn left_behind(pool: &SqlitePool, id: &str) -> Vec<String> {
        let mut write = pool.begin().await.unwrap();
        // SQLite then checks the foreign keys at the commit, so the delete
        // goes on past a table that it does not cover, and the test can name
        // that table.
        sqlx::query("PRAGMA defer_foreign_keys = ON")
            .execute(&mut *write)
            .await
            .unwrap();
        delete(&mut write, id).await.unwrap();
        let rows = rows_by_table(&mut write, id).await;
        write.rollback().await.unwrap();
        rows.into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(table, _)| table)
            .collect()
    }

    #[tokio::test]
    async fn a_delete_covers_every_table_that_names_a_deployment() {
        let dir = TestDir::create("deployments-delete-tables");
        let pool = pre_staged_pool(&dir).await;
        let id = run_and_fail(&pool).await.id.to_string();
        // The test's program has no `apply_drivers` step and no
        // `apply_os_image` step.
        sqlx::query("INSERT INTO deployment_driver_files VALUES (?, 'net', 'net.inf', ?, 1)")
            .bind(&id)
            .bind("0".repeat(64))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO deployment_images \
             VALUES (?, 0, 'w11', ?, 1, 'client', 26100, NULL, NULL)",
        )
        .bind(&id)
        .bind("0".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
        let rows = rows_by_table(&mut pool.acquire().await.unwrap(), &id).await;
        assert!(rows.contains_key("deployment_logs"), "{rows:?}");
        let empty: Vec<&String> = rows
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(table, _)| table)
            .collect();
        assert!(
            empty.is_empty(),
            "store a row of the test's deployment in {empty:?}, so the test can check its delete"
        );

        let left = left_behind(&pool, &id).await;

        assert!(
            left.is_empty(),
            "`DELETE_DEPLOYMENT` needs a statement for each of {left:?}"
        );

        // The check finds a table that the delete does not cover.
        sqlx::query("CREATE TABLE later (deployment TEXT NOT NULL REFERENCES deployments (id))")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO later VALUES (?)")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(left_behind(&pool, &id).await, ["later"]);
        pool.close().await;
    }

    #[tokio::test]
    async fn the_deletes_order_is_the_creation_time_and_then_the_row() {
        let dir = TestDir::create("deployments-delete-order");
        let pool = pre_staged_pool(&dir).await;
        // Each row as its ID, its state, and its time, in the order of the
        // table's rows.
        let mut rows = vec![(1, "running", 1), (2, "succeeded", 5)];
        rows.extend((3..=13).map(|id| (id, "failed", 50)));
        rows.extend([(14, "succeeded", 6), (15, "failed", 7), (16, "failed", 90)]);
        for (id, state, created_at) in rows {
            sqlx::query(
                "INSERT INTO deployments (id, mac, authority, sequence_id, sequence_version, \
                 state, error, program, variables, credential_sha256, created_at) \
                 VALUES (?, '00:15:5D:01:02:03', '{}', 'W11', 1, ?, ?, '{}', '{}', ?, ?)",
            )
            .bind(Uuid::from_u128(id).to_string())
            .bind(state)
            .bind((state == "failed").then_some("a step failed"))
            .bind("0".repeat(64))
            .bind(created_at)
            .execute(&pool)
            .await
            .unwrap();
        }
        let mac = "00:15:5D:01:02:03".parse().unwrap();

        let mut write = pool.begin().await.unwrap();
        // The deployment 13 is the new one.
        delete_older(&mut write, mac, Uuid::from_u128(13))
            .await
            .unwrap();
        write.commit().await.unwrap();

        let left: Vec<String> = sqlx::query_scalar("SELECT id FROM deployments ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        // The 10 newest ended ones are 16 and 12 to 4, because 3 has the
        // same time in an earlier row. The running 1, the new 13, and 14,
        // the newest Succeeded one, stay too.
        let expected: Vec<String> = [1]
            .into_iter()
            .chain(4..=14)
            .chain([16])
            .map(|id| Uuid::from_u128(id).to_string())
            .collect();
        assert_eq!(left, expected);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_report_that_a_delete_overtakes_changes_nothing() {
        let dir = TestDir::create("deployments-delete-overtakes");
        let pool = pre_staged_pool(&dir).await;
        // The server checked the credential of each call before it deleted
        // the deployment, and writes the report after it.
        let caller = run_and_fail(&pool).await;
        for _ in 0..=ENDED_DEPLOYMENTS_KEPT {
            run_and_fail(&pool).await;
        }
        let now = OffsetDateTime::now_utc();

        assert_eq!(
            reports::record_events(&pool, caller, &one_event(), now)
                .await
                .unwrap(),
            reports::Recorded::Unauthorized
        );
        assert!(!reports::heartbeat(&pool, caller, now).await.unwrap());
        assert!(
            !reports::store_log(&pool, caller, b"late", now)
                .await
                .unwrap()
        );
        assert_eq!(
            reports::end(&pool, caller, &failure()).await.unwrap(),
            reports::Ended::Unauthorized
        );
        assert_eq!(end_by_admin(&pool, caller.id).await.unwrap(), None);

        let mut connection = pool.acquire().await.unwrap();
        let rows = rows_by_table(&mut connection, &caller.id.to_string()).await;
        assert!(rows.values().all(|count| *count == 0), "{rows:?}");
        drop(connection);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_plan_failure_is_not_stored_beside_a_running_deployment() {
        let dir = TestDir::create("deployments-failed-beside-running");
        let pool = pre_staged_pool(&dir).await;
        let registered = register_pc(&pool).await.unwrap();
        assert!(matches!(registered, Outcome::Created(_)), "{registered:?}");
        let registration = pc("00:15:5D:01:02:03");
        let mac = "00:15:5D:01:02:03".parse().unwrap();
        let record = pre_staged::find(&pool, mac).await.unwrap().unwrap();
        let identity = UsableIdentity::from_gathered(&registration.identity).unwrap();
        let authority = WipeAuthority::from_pre_staged_match(&identity, IdentityKind::Mac).unwrap();
        // Another registration of the same PC looked for a running
        // deployment before this one was stored, and its plan failed.
        let planned = Planned {
            sequence_version: 1,
            variables: Vars::default(),
            result: Err("the plan failed".to_owned()),
        };

        let now = OffsetDateTime::now_utc();
        let outcome = insert(&pool, &registration, &record, &authority, planned, now)
            .await
            .unwrap();

        assert!(outcome.is_none(), "{outcome:?}");
        let states: Vec<String> = sqlx::query_scalar("SELECT state FROM deployments")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(states, ["running"]);
        pool.close().await;
    }
}

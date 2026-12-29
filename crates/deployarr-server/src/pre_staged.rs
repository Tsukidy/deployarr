//! Pre-staged records: each names a PC by one MAC address, and the task
//! sequence and variables it deploys.
//!
//! The server keeps at most one record for each MAC address. A record names a
//! task sequence by ID, and the server refuses one whose sequence it does not
//! store. A record's variables reach a deployment with
//! `Source::Lookup(Resolver::PreStaged)` as their source.

use std::collections::BTreeSet;

use anyhow::Context;
use deployarr_core::lookup::Resolver;
use deployarr_core::mac::MacAddress;
use deployarr_core::sequence::TaskSequenceId;
use deployarr_core::store::{ReadOnlyError, Sensitivity, SetSource, Source, Value, Vars};
use deployarr_core::variable::SettableVarName;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::db;

/// One variable that a record sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordVar {
    pub name: SettableVarName,
    pub value: Value,
}

/// A pre-staged record, as the admin API reads and writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub mac: MacAddress,
    pub task_sequence: TaskSequenceId,
    /// No two name the same variable, in any case.
    #[serde(default)]
    pub variables: Vec<RecordVar>,
}

impl Record {
    /// Sets the record's variables in `vars`, each with the `PreStaged`
    /// lookup match as its source. Each value is plain, not secret. A
    /// variable that a gathered fact set keeps its value.
    pub fn apply(&self, vars: &mut Vars) -> Result<(), ReadOnlyError> {
        for var in &self.variables {
            let fact = vars
                .get(var.name.as_var_name())
                .is_some_and(|var| *var.source() == Source::Fact);
            if fact {
                continue;
            }
            vars.set(
                var.name.as_var_name().clone(),
                var.value.clone(),
                Sensitivity::Plain,
                SetSource::Lookup(Resolver::PreStaged),
            )?;
        }
        Ok(())
    }
}

/// Why the server refuses a record. Each names the field, such as
/// `variables[1].name`, and says what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub path: String,
    pub message: String,
}

/// What [`create`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    Stored(Record),
    /// The record breaks a rule, and the server stored nothing.
    Refused(Refusal),
    /// The server already holds a record for the MAC address.
    Exists(MacAddress),
}

/// Reads a record from the admin API's JSON. A record whose sequence the
/// server does not store passes here, and [`create`] refuses it.
pub fn parse(json: &str) -> Result<Record, Refusal> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let record: Record =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| Refusal {
            path: error.path().to_string(),
            message: error.inner().to_string(),
        })?;
    deserializer.end().map_err(|error| Refusal {
        path: ".".to_owned(),
        message: error.to_string(),
    })?;
    let mut seen = BTreeSet::new();
    for (index, var) in record.variables.iter().enumerate() {
        if !seen.insert(var.name.as_str().to_ascii_lowercase()) {
            return Err(Refusal {
                path: format!("variables[{index}].name"),
                message: format!("an earlier entry already sets `{}`, in any case", var.name),
            });
        }
    }
    Ok(record)
}

/// Stores `record`, unless its task sequence is not stored or a record for
/// its MAC address exists.
pub async fn create(pool: &SqlitePool, record: Record) -> anyhow::Result<Created> {
    // A task sequence is never removed, so it cannot go between this read and
    // the insert.
    let stored: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM task_sequence_versions WHERE sequence_id = ?)",
    )
    .bind(record.task_sequence.as_str())
    .fetch_one(pool)
    .await
    .context("check that the record's task sequence is stored")?;
    if !stored {
        return Ok(Created::Refused(Refusal {
            path: "task_sequence".to_owned(),
            message: format!(
                "the server stores no task sequence `{}`",
                record.task_sequence
            ),
        }));
    }
    let variables = serde_json::to_string(&record.variables).context("write the variables")?;
    let inserted = sqlx::query(
        "INSERT INTO pre_staged_records (mac, sequence_id, variables) VALUES (?, ?, ?)",
    )
    .bind(record.mac.to_string())
    .bind(record.task_sequence.as_str())
    .bind(&variables)
    .execute(pool)
    .await;
    match inserted {
        Ok(_) => Ok(Created::Stored(record)),
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            Ok(Created::Exists(record.mac))
        }
        Err(error) => Err(db::write_error(error)).context("store a pre-staged record"),
    }
}

type Row = (String, String, String);

fn from_row((mac, sequence, variables): Row) -> anyhow::Result<Record> {
    Ok(Record {
        mac: mac
            .parse()
            .with_context(|| format!("the stored MAC address {mac:?}"))?,
        task_sequence: sequence
            .parse()
            .with_context(|| format!("the stored task sequence ID {sequence:?} of {mac}"))?,
        variables: serde_json::from_str(&variables)
            .with_context(|| format!("the stored variables of {mac}"))?,
    })
}

/// Lists each record, by MAC address.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<Record>> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT mac, sequence_id, variables FROM pre_staged_records ORDER BY mac")
            .fetch_all(pool)
            .await
            .context("list the pre-staged records")?;
    rows.into_iter().map(from_row).collect()
}

/// The record for `mac`, or `None` when the server holds none.
pub async fn find(pool: &SqlitePool, mac: MacAddress) -> anyhow::Result<Option<Record>> {
    let row: Option<Row> =
        sqlx::query_as("SELECT mac, sequence_id, variables FROM pre_staged_records WHERE mac = ?")
            .bind(mac.to_string())
            .fetch_optional(pool)
            .await
            .context("read a pre-staged record")?;
    row.map(from_row).transpose()
}

/// Deletes the record for `mac`. Returns whether there was one.
pub async fn delete(pool: &SqlitePool, mac: MacAddress) -> anyhow::Result<bool> {
    let deleted = sqlx::query("DELETE FROM pre_staged_records WHERE mac = ?")
        .bind(mac.to_string())
        .execute(pool)
        .await
        .map_err(db::write_error)
        .context("delete a pre-staged record")?;
    Ok(deleted.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sequences;
    use crate::testing::{TestDir, sequence_json, times_out_then_succeeds};
    use deployarr_core::sequence::AuthoredSequence;
    use time::OffsetDateTime;

    #[test]
    fn a_record_that_sets_a_variable_twice_is_refused() {
        let refusal = parse(
            r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11",
                "variables": [
                    {"name": "OSDComputerName", "value": {"scalar": "A"}},
                    {"name": "osdcomputername", "value": {"scalar": "B"}}
                ]}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.path, "variables[1].name");
    }

    #[tokio::test]
    async fn a_stored_records_variables_come_back_from_the_pre_staged_match() {
        let dir = TestDir::create("pre-staged-vars");
        let pool = db::open(dir.path()).await.unwrap();
        let sequence = AuthoredSequence::from_json(&sequence_json("W11", "W11", 1)).unwrap();
        sequences::save(&pool, sequence, OffsetDateTime::now_utc())
            .await
            .unwrap();
        let record = parse(
            r#"{"mac": "00-15-5d-01-02-03", "task_sequence": "W11",
                "variables": [
                    {"name": "OSDComputerName", "value": {"scalar": "PC-042"}},
                    {"name": "Applications", "value": {"list": ["7zip", "Firefox"]}}
                ]}"#,
        )
        .unwrap();
        let created = create(&pool, record.clone()).await.unwrap();
        assert_eq!(created, Created::Stored(record));

        let mac = "00:15:5D:01:02:03".parse().unwrap();
        let stored = find(&pool, mac).await.unwrap().unwrap();
        let mut vars = Vars::new();
        stored.apply(&mut vars).unwrap();

        let found: Vec<(&str, &Value, &Source, bool)> = vars
            .iter()
            .map(|var| {
                (
                    var.name().as_str(),
                    var.value(),
                    var.source(),
                    var.is_secret(),
                )
            })
            .collect();
        let pre_staged = Source::Lookup(Resolver::PreStaged);
        assert_eq!(
            found,
            [
                (
                    "Applications",
                    &Value::List(vec!["7zip".into(), "Firefox".into()]),
                    &pre_staged,
                    false
                ),
                (
                    "OSDComputerName",
                    &Value::from("PC-042"),
                    &pre_staged,
                    false
                ),
            ]
        );
        assert_eq!(
            find(&pool, "00:15:5D:01:02:04".parse().unwrap())
                .await
                .unwrap(),
            None
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn a_create_or_delete_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("pre-staged-lock-timeout");
        let pool = db::open(dir.path()).await.unwrap();
        let sequence = AuthoredSequence::from_json(&sequence_json("W11", "W11", 1)).unwrap();
        sequences::save(&pool, sequence, OffsetDateTime::now_utc())
            .await
            .unwrap();
        let record = parse(r#"{"mac": "00:15:5D:01:02:03", "task_sequence": "W11"}"#).unwrap();

        let created = times_out_then_succeeds(&pool, "store a pre-staged record", async |pool| {
            create(pool, record.clone()).await
        })
        .await;
        assert_eq!(created, Created::Stored(record.clone()));

        let deleted = times_out_then_succeeds(&pool, "delete a pre-staged record", async |pool| {
            delete(pool, record.mac).await
        })
        .await;
        assert!(deleted);
        pool.close().await;
    }
}

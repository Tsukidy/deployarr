//! The saved versions of each task sequence.
//!
//! A save adds a version and never changes an earlier one. The versions of a
//! sequence count from 1, and each save takes the sequence's latest version
//! plus 1, whatever `version` the saved JSON holds. The stored document holds
//! the number that the server gave it.

use anyhow::{Context, bail};
use deployarr_core::save::SequenceSummary as Summary;
use deployarr_core::sequence::{AuthoredSequence, TaskSequenceId};
use sqlx::SqlitePool;
use time::OffsetDateTime;

use crate::db;

/// How many times a save retries when another save took its version number
/// first.
const SAVE_ATTEMPTS: usize = 16;

/// Stores `sequence` as the next version of its ID, and returns the version
/// number. The stored document holds that number as its `version`.
pub async fn save(
    pool: &SqlitePool,
    mut sequence: AuthoredSequence,
    saved_at: OffsetDateTime,
) -> anyhow::Result<u32> {
    for _ in 0..SAVE_ATTEMPTS {
        let latest: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(version) FROM task_sequence_versions WHERE sequence_id = ?",
        )
        .bind(sequence.id.as_str())
        .fetch_one(pool)
        .await
        .context("read the latest version of a task sequence")?;
        let version = match latest {
            None => 1,
            Some(latest) => u32::try_from(latest)
                .ok()
                .and_then(|latest| latest.checked_add(1))
                .with_context(|| format!("the latest version {latest} has no next version"))?,
        };
        sequence.version = version;
        let document = serde_json::to_string(&sequence).context("write the task sequence")?;
        let inserted = sqlx::query(
            "INSERT INTO task_sequence_versions (sequence_id, version, name, document, saved_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(sequence.id.as_str())
        .bind(i64::from(version))
        .bind(&sequence.name)
        .bind(&document)
        .bind(saved_at.unix_timestamp())
        .execute(pool)
        .await;
        match inserted {
            Ok(_) => return Ok(version),
            // Another save took this version number between the read and the
            // insert. Read the latest version again.
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {}
            Err(error) => {
                return Err(db::write_error(error)).context("store a task sequence version");
            }
        }
    }
    bail!("other saves of the task sequence took each version number that this save tried")
}

/// Lists each stored sequence with its latest version, by ID.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<Summary>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT sequence_id, name, version FROM task_sequence_versions AS saved \
         WHERE version = (SELECT MAX(version) FROM task_sequence_versions \
                          WHERE sequence_id = saved.sequence_id) \
         ORDER BY sequence_id",
    )
    .fetch_all(pool)
    .await
    .context("list the task sequences")?;
    rows.into_iter()
        .map(|(id, name, version)| {
            Ok(Summary {
                id: id
                    .parse()
                    .with_context(|| format!("the stored task sequence ID {id:?}"))?,
                name,
                latest_version: u32::try_from(version)
                    .with_context(|| format!("the stored version {version} of {id}"))?,
            })
        })
        .collect()
}

/// Returns the stored JSON of one version, or `None` when it is not stored.
pub async fn get(
    pool: &SqlitePool,
    id: &TaskSequenceId,
    version: u32,
) -> anyhow::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT document FROM task_sequence_versions WHERE sequence_id = ? AND version = ?",
    )
    .bind(id.as_str())
    .bind(i64::from(version))
    .fetch_optional(pool)
    .await
    .context("read a task sequence version")
}

/// Returns the latest version of a sequence and its stored JSON, or `None`
/// when the sequence is not stored.
pub async fn latest(
    pool: &SqlitePool,
    id: &TaskSequenceId,
) -> anyhow::Result<Option<(u32, String)>> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT version, document FROM task_sequence_versions WHERE sequence_id = ? \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(id.as_str())
    .fetch_optional(pool)
    .await
    .context("read the latest version of a task sequence")?;
    row.map(|(version, document)| {
        let version = u32::try_from(version)
            .with_context(|| format!("the stored version {version} of {id}"))?;
        Ok((version, document))
    })
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestDir, times_out_then_succeeds};

    fn sequence(id: &str, name: &str, version: u32) -> AuthoredSequence {
        AuthoredSequence::from_json(&crate::testing::sequence_json(id, name, version))
            .expect("the document parses")
    }

    #[tokio::test]
    async fn versions_count_from_one_whatever_the_document_says() {
        let dir = TestDir::create("sequences-numbering");
        let pool = db::open(dir.path()).await.unwrap();
        let now = OffsetDateTime::now_utc();

        assert_eq!(save(&pool, sequence("A", "A", 7), now).await.unwrap(), 1);
        assert_eq!(save(&pool, sequence("A", "A", 1), now).await.unwrap(), 2);
        assert_eq!(save(&pool, sequence("B", "B", 9), now).await.unwrap(), 1);

        let stored = get(&pool, &"A".parse().unwrap(), 2).await.unwrap().unwrap();
        assert_eq!(AuthoredSequence::from_json(&stored).unwrap().version, 2);
        assert_eq!(get(&pool, &"A".parse().unwrap(), 3).await.unwrap(), None);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_stored_version_cannot_be_updated() {
        let dir = TestDir::create("sequences-immutable");
        let pool = db::open(dir.path()).await.unwrap();
        save(&pool, sequence("A", "A", 1), OffsetDateTime::now_utc())
            .await
            .unwrap();

        let error = sqlx::query("UPDATE task_sequence_versions SET name = 'changed'")
            .execute(&pool)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("never changes"), "{error}");
        pool.close().await;
    }

    #[tokio::test]
    async fn saves_at_the_same_time_take_different_versions() {
        let dir = TestDir::create("sequences-concurrent");
        let pool = db::open(dir.path()).await.unwrap();
        let now = OffsetDateTime::now_utc();

        let mut saves = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let pool = pool.clone();
            saves.spawn(async move { save(&pool, sequence("A", "A", 1), now).await });
        }
        let mut versions = Vec::new();
        while let Some(saved) = saves.join_next().await {
            versions.push(saved.unwrap().unwrap());
        }
        versions.sort_unstable();

        assert_eq!(versions, (1..=8).collect::<Vec<u32>>());
        pool.close().await;
    }

    #[tokio::test]
    async fn a_save_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("sequences-lock-timeout");
        let pool = db::open(dir.path()).await.unwrap();

        let context = "store a task sequence version";
        let version = times_out_then_succeeds(&pool, context, async |pool| {
            save(pool, sequence("A", "A", 1), OffsetDateTime::now_utc()).await
        })
        .await;

        assert_eq!(version, 1);
        pool.close().await;
    }
}

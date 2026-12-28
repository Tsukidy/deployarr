//! What a deployment's agent reports: its events, its heartbeats, its
//! result, and its final CMTrace log.
//!
//! The HTTP routes check the deployment's credential first, so each function
//! here takes the ID of a deployment that the server holds.
//!
//! Each event carries a number that the agent gave it, and the server keeps
//! the first event that it stores under each number, so a batch that the
//! agent sends twice stores each event once. Succeeded and Failed are final:
//! the first result that the server records stays, and events, heartbeats,
//! and the log never change the state.

use anyhow::Context;
use deployarr_core::agent_api::{DeploymentResult, NumberedEvent};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::db;

/// Stores each event of a batch whose number the deployment `id` has not
/// stored yet, all in one transaction. An event under a number that the
/// server already holds is left out, and the stored one stays.
///
/// Fails when a number is above `i64::MAX`, the largest that SQLite stores,
/// and stores nothing then.
pub async fn record_events(
    pool: &SqlitePool,
    id: Uuid,
    events: &[NumberedEvent],
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    let mut write = pool.begin().await.context("begin storing events")?;
    for event in events {
        let number = i64::try_from(event.number)
            .with_context(|| format!("the event number {}", event.number))?;
        let json = serde_json::to_string(&event.event).context("write an event")?;
        sqlx::query(
            "INSERT INTO deployment_events (deployment_id, number, event, received_at) \
             VALUES (?, ?, ?, ?) ON CONFLICT (deployment_id, number) DO NOTHING",
        )
        .bind(id.to_string())
        .bind(number)
        .bind(json)
        .bind(now.unix_timestamp())
        .execute(&mut *write)
        .await
        .map_err(db::write_error)
        .context("store an event")?;
    }
    write.commit().await.context("store events")
}

/// Records `now` as the time of the deployment's last heartbeat.
pub async fn heartbeat(pool: &SqlitePool, id: Uuid, now: OffsetDateTime) -> anyhow::Result<()> {
    sqlx::query("UPDATE deployments SET last_heartbeat_at = ? WHERE id = ?")
        .bind(now.unix_timestamp())
        .bind(id.to_string())
        .execute(pool)
        .await
        .map_err(db::write_error)
        .context("record a heartbeat")?;
    Ok(())
}

/// What recording a deployment's result did.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The deployment was running, and the result is now its final state.
    Now,
    /// The deployment had already ended with this same result, so nothing
    /// changed.
    Already,
    /// The deployment had already ended with another result, which stays.
    Otherwise(DeploymentResult),
}

/// Records how the deployment `id` ended, when it is still running. A
/// deployment that has already ended keeps its result.
pub async fn end(pool: &SqlitePool, id: Uuid, result: &DeploymentResult) -> anyhow::Result<Ended> {
    let (state, error) = match result {
        DeploymentResult::Succeeded => ("succeeded", None),
        DeploymentResult::Failed { reason } => ("failed", Some(reason.as_str())),
    };
    // The update matches only a running deployment, so a final state never
    // changes, also for two results at the same time.
    let updated = sqlx::query(
        "UPDATE deployments SET state = ?, error = ? WHERE id = ? AND state = 'running'",
    )
    .bind(state)
    .bind(error)
    .bind(id.to_string())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("record a deployment's result")?;
    if updated.rows_affected() == 1 {
        return Ok(Ended::Now);
    }
    let (state, error): (String, Option<String>) =
        sqlx::query_as("SELECT state, error FROM deployments WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(pool)
            .await
            .context("read a deployment's result")?;
    let stored = match (state.as_str(), error) {
        ("succeeded", _) => DeploymentResult::Succeeded,
        ("failed", Some(reason)) => DeploymentResult::Failed { reason },
        _ => anyhow::bail!("the deployment {id} is {state:?} after its result was refused"),
    };
    Ok(if stored == *result {
        Ended::Already
    } else {
        Ended::Otherwise(stored)
    })
}

/// Stores `log` as the final CMTrace log of the deployment `id`. A later
/// upload replaces it.
pub async fn store_log(
    pool: &SqlitePool,
    id: Uuid,
    log: &[u8],
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO deployment_logs (deployment_id, log, received_at) VALUES (?, ?, ?) \
         ON CONFLICT (deployment_id) DO UPDATE SET log = excluded.log, \
         received_at = excluded.received_at",
    )
    .bind(id.to_string())
    .bind(log)
    .bind(now.unix_timestamp())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store a deployment's log")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sequences;
    use crate::testing::{TestDir, sequence_json, times_out_then_succeeds};
    use deployarr_core::sequence::AuthoredSequence;

    /// A server's database that holds one running deployment, and the
    /// deployment's ID.
    async fn running_deployment(dir: &TestDir) -> (SqlitePool, Uuid) {
        let pool = db::open(dir.path()).await.unwrap();
        let sequence = AuthoredSequence::from_json(&sequence_json("W11", "W11", 1)).unwrap();
        sequences::save(&pool, sequence, OffsetDateTime::now_utc())
            .await
            .unwrap();
        let id = Uuid::from_u128(1);
        sqlx::query(
            "INSERT INTO deployments (id, mac, authority, sequence_id, sequence_version, state, \
             program, variables, credential_sha256, created_at) \
             VALUES (?, '00:15:5D:01:02:03', '{}', 'W11', 1, 'running', '{}', '{}', ?, 0)",
        )
        .bind(id.to_string())
        .bind("0".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
        (pool, id)
    }

    #[tokio::test]
    async fn an_event_batch_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-events-lock");
        let (pool, id) = running_deployment(&dir).await;
        let events: Vec<NumberedEvent> = serde_json::from_str(
            r#"[{"number": 1, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "1"}}}]"#,
        )
        .unwrap();

        times_out_then_succeeds(&pool, "store an event", async |pool| {
            record_events(pool, id, &events, OffsetDateTime::now_utc()).await
        })
        .await;

        let stored: Vec<i64> = sqlx::query_scalar("SELECT number FROM deployment_events")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(stored, [1]);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_heartbeat_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-heartbeat-lock");
        let (pool, id) = running_deployment(&dir).await;

        times_out_then_succeeds(&pool, "record a heartbeat", async |pool| {
            heartbeat(pool, id, OffsetDateTime::now_utc()).await
        })
        .await;

        pool.close().await;
    }

    #[tokio::test]
    async fn a_result_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-result-lock");
        let (pool, id) = running_deployment(&dir).await;

        let ended = times_out_then_succeeds(&pool, "record a deployment's result", async |pool| {
            end(pool, id, &DeploymentResult::Succeeded).await
        })
        .await;

        assert_eq!(ended, Ended::Now);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_log_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-log-lock");
        let (pool, id) = running_deployment(&dir).await;

        times_out_then_succeeds(&pool, "store a deployment's log", async |pool| {
            store_log(pool, id, b"log", OffsetDateTime::now_utc()).await
        })
        .await;

        pool.close().await;
    }
}

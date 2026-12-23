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
    .context("store a deployment's log")?;
    Ok(())
}

//! What a deployment's agent reports: its events, its heartbeats, its
//! result, and its final CMTrace log.
//!
//! The HTTP routes check the deployment's credential first, so each function
//! here takes the [`Caller`] of that check. An admin can end the deployment
//! after the check, so each write matches the credential again, in the same
//! statement or transaction. Once the credential has stopped working, a
//! report changes nothing.
//!
//! Each event carries a number that the agent gave it, and the server keeps
//! the first event that it stores under each number, so a batch that the
//! agent sends twice stores each event once. Succeeded and Failed are final:
//! the first result that the server records stays, and events, heartbeats,
//! and the log never change the state.
//!
//! The server deletes old deployments, as [`crate::deployments`] says. The
//! credential of a deleted deployment no longer works, so a late report on
//! it changes nothing.

use anyhow::Context;
use deployarr_core::agent_api::{DeploymentResult, NumberedEvent};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::db;
use crate::deployments::Caller;
use crate::http::{DEPLOYMENT_EVENTS_LIMIT, EVENT_ROW_BYTES};

/// What recording a batch of events did.
#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The deployment now holds each event of the batch.
    Stored,
    /// The deployment's events would take more than
    /// [`DEPLOYMENT_EVENTS_LIMIT`], so none of the batch is stored.
    Full,
    /// The caller's credential no longer works, so nothing is stored.
    Unauthorized,
}

/// Stores each event of a batch whose number the caller's deployment has not
/// stored yet, all in one transaction. An event under a number that the
/// server already holds is left out, and the stored one stays. It counts
/// nothing toward [`DEPLOYMENT_EVENTS_LIMIT`], so a batch that the agent
/// sends again after a lost answer is never refused as [`Recorded::Full`].
///
/// Fails when a number is above `i64::MAX`, the largest that SQLite stores,
/// and stores nothing then.
pub async fn record_events(
    pool: &SqlitePool,
    caller: Caller,
    events: &[NumberedEvent],
    now: OffsetDateTime,
) -> anyhow::Result<Recorded> {
    // The transaction takes the write lock as it begins, so nobody ends the
    // deployment between the check and the commit.
    let mut write = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(db::write_error)
        .context("begin storing events")?;
    let works: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM deployments WHERE id = ? AND credential_sha256 = ?)",
    )
    .bind(caller.id.to_string())
    .bind(caller.credential_sha256.to_string())
    .fetch_one(&mut *write)
    .await
    .context("check a deployment's credential")?;
    if !works {
        return Ok(Recorded::Unauthorized);
    }
    let mut new = 0;
    for event in events {
        let number = i64::try_from(event.number)
            .with_context(|| format!("the event number {}", event.number))?;
        let json = serde_json::to_string(&event.event).context("write an event")?;
        let inserted = sqlx::query(
            "INSERT INTO deployment_events (deployment_id, number, event, received_at) \
             VALUES (?, ?, ?, ?) ON CONFLICT (deployment_id, number) DO NOTHING",
        )
        .bind(caller.id.to_string())
        .bind(number)
        .bind(json)
        .bind(now.unix_timestamp())
        .execute(&mut *write)
        .await
        .map_err(db::write_error)
        .context("store an event")?;
        new += inserted.rows_affected();
    }
    if new > 0 {
        let stored: i64 = sqlx::query_scalar(
            "SELECT sum(octet_length(event) + ?) FROM deployment_events WHERE deployment_id = ?",
        )
        .bind(i64::try_from(EVENT_ROW_BYTES).context("the bytes of an event's row")?)
        .bind(caller.id.to_string())
        .fetch_one(&mut *write)
        .await
        .context("measure a deployment's events")?;
        if usize::try_from(stored).context("the bytes of the events")? > DEPLOYMENT_EVENTS_LIMIT {
            write.rollback().await.context("leave out the events")?;
            return Ok(Recorded::Full);
        }
    }
    write.commit().await.context("store events")?;
    Ok(Recorded::Stored)
}

/// Records `now` as the time of the last heartbeat of the caller's
/// deployment. `false` when the caller's credential no longer works, and it
/// records nothing then.
pub async fn heartbeat(
    pool: &SqlitePool,
    caller: Caller,
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    let updated = sqlx::query(
        "UPDATE deployments SET last_heartbeat_at = ? WHERE id = ? AND credential_sha256 = ?",
    )
    .bind(now.unix_timestamp())
    .bind(caller.id.to_string())
    .bind(caller.credential_sha256.to_string())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("record a heartbeat")?;
    Ok(updated.rows_affected() == 1)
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
    /// The caller's credential no longer works, so nothing changed.
    Unauthorized,
}

/// Records how the caller's deployment ended, when it is still running. A
/// deployment that has already ended keeps its result.
pub async fn end(
    pool: &SqlitePool,
    caller: Caller,
    result: &DeploymentResult,
) -> anyhow::Result<Ended> {
    let (state, error) = match result {
        DeploymentResult::Succeeded => ("succeeded", None),
        DeploymentResult::Failed { reason } => ("failed", Some(reason.as_str())),
    };
    // The update matches only a running deployment, so a final state never
    // changes, also for two results at the same time.
    let updated = sqlx::query(
        "UPDATE deployments SET state = ?, error = ? \
         WHERE id = ? AND credential_sha256 = ? AND state = 'running'",
    )
    .bind(state)
    .bind(error)
    .bind(caller.id.to_string())
    .bind(caller.credential_sha256.to_string())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("record a deployment's result")?;
    if updated.rows_affected() == 1 {
        return Ok(Ended::Now);
    }
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT state, error FROM deployments WHERE id = ? AND credential_sha256 = ?",
    )
    .bind(caller.id.to_string())
    .bind(caller.credential_sha256.to_string())
    .fetch_optional(pool)
    .await
    .context("read a deployment's result")?;
    let Some((state, error)) = row else {
        return Ok(Ended::Unauthorized);
    };
    let stored = stored_result(caller.id, &state, error)?;
    Ok(if stored == *result {
        Ended::Already
    } else {
        Ended::Otherwise(stored)
    })
}

/// The result that the ended deployment `id` holds, from its stored state
/// and error.
pub fn stored_result(
    id: Uuid,
    state: &str,
    error: Option<String>,
) -> anyhow::Result<DeploymentResult> {
    match (state, error) {
        ("succeeded", _) => Ok(DeploymentResult::Succeeded),
        ("failed", Some(reason)) => Ok(DeploymentResult::Failed { reason }),
        _ => anyhow::bail!("the deployment {id} is {state:?} after its result was refused"),
    }
}

/// Stores `log` as the final CMTrace log of the caller's deployment. A later
/// upload replaces it. `false` when the caller's credential no longer works,
/// and it stores nothing then.
pub async fn store_log(
    pool: &SqlitePool,
    caller: Caller,
    log: &[u8],
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    let stored = sqlx::query(
        "INSERT INTO deployment_logs (deployment_id, log, received_at) \
         SELECT id, ?, ? FROM deployments WHERE id = ? AND credential_sha256 = ? \
         ON CONFLICT (deployment_id) DO UPDATE SET log = excluded.log, \
         received_at = excluded.received_at",
    )
    .bind(log)
    .bind(now.unix_timestamp())
    .bind(caller.id.to_string())
    .bind(caller.credential_sha256.to_string())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store a deployment's log")?;
    Ok(stored.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deployments::{ENDED_BY_ADMIN, end_by_admin};
    use crate::sequences;
    use crate::testing::{TestDir, sequence_json, times_out_then_succeeds};
    use deployarr_core::sequence::AuthoredSequence;

    /// A server's database that holds one running deployment, and a call
    /// that holds the deployment's credential.
    async fn running_deployment(dir: &TestDir) -> (SqlitePool, Caller) {
        let pool = db::open(dir.path()).await.unwrap();
        let sequence = AuthoredSequence::from_json(&sequence_json("W11", "W11", 1)).unwrap();
        sequences::save(&pool, sequence, OffsetDateTime::now_utc())
            .await
            .unwrap();
        let caller = Caller {
            id: Uuid::from_u128(1),
            credential_sha256: "0".repeat(64).parse().unwrap(),
        };
        sqlx::query(
            "INSERT INTO deployments (id, mac, authority, sequence_id, sequence_version, state, \
             program, variables, credential_sha256, created_at) \
             VALUES (?, '00:15:5D:01:02:03', '{}', 'W11', 1, 'running', '{}', '{}', ?, 0)",
        )
        .bind(caller.id.to_string())
        .bind(caller.credential_sha256.to_string())
        .execute(&pool)
        .await
        .unwrap();
        (pool, caller)
    }

    #[tokio::test]
    async fn an_event_batch_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-events-lock");
        let (pool, caller) = running_deployment(&dir).await;
        let events: Vec<NumberedEvent> = serde_json::from_str(
            r#"[{"number": 1, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "1"}}}]"#,
        )
        .unwrap();

        times_out_then_succeeds(&pool, "begin storing events", async |pool| {
            record_events(pool, caller, &events, OffsetDateTime::now_utc()).await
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
        let (pool, caller) = running_deployment(&dir).await;

        times_out_then_succeeds(&pool, "record a heartbeat", async |pool| {
            heartbeat(pool, caller, OffsetDateTime::now_utc()).await
        })
        .await;

        pool.close().await;
    }

    #[tokio::test]
    async fn a_result_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-result-lock");
        let (pool, caller) = running_deployment(&dir).await;

        let ended = times_out_then_succeeds(&pool, "record a deployment's result", async |pool| {
            end(pool, caller, &DeploymentResult::Succeeded).await
        })
        .await;

        assert_eq!(ended, Ended::Now);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_log_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-log-lock");
        let (pool, caller) = running_deployment(&dir).await;

        times_out_then_succeeds(&pool, "store a deployment's log", async |pool| {
            store_log(pool, caller, b"log", OffsetDateTime::now_utc()).await
        })
        .await;

        pool.close().await;
    }

    #[tokio::test]
    async fn a_report_that_an_admins_end_overtakes_changes_nothing() {
        let dir = TestDir::create("reports-overtaken");
        // The server checked the credential of each call before the admin
        // ended the deployment, and writes the report after it.
        let (pool, caller) = running_deployment(&dir).await;
        end_by_admin(&pool, caller.id).await.unwrap().unwrap();
        let now = OffsetDateTime::now_utc();
        let events: Vec<NumberedEvent> = serde_json::from_str(
            r#"[{"number": 1, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "1"}}}]"#,
        )
        .unwrap();

        assert_eq!(
            record_events(&pool, caller, &events, now).await.unwrap(),
            Recorded::Unauthorized
        );
        assert!(!heartbeat(&pool, caller, now).await.unwrap());
        assert!(!store_log(&pool, caller, b"log", now).await.unwrap());
        for result in [
            DeploymentResult::Succeeded,
            DeploymentResult::Failed {
                reason: ENDED_BY_ADMIN.to_owned(),
            },
        ] {
            let ended = end(&pool, caller, &result).await.unwrap();
            assert_eq!(ended, Ended::Unauthorized);
        }

        let stored: (String, String, Option<i64>, i64, i64) = sqlx::query_as(
            "SELECT state, error, last_heartbeat_at, \
             (SELECT count(*) FROM deployment_events), (SELECT count(*) FROM deployment_logs) \
             FROM deployments",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            stored,
            ("failed".to_owned(), ENDED_BY_ADMIN.to_owned(), None, 0, 0)
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn a_result_and_an_admins_end_at_the_same_time_leave_the_first_of_them() {
        for round in 0..10 {
            let dir = TestDir::create("reports-end-race");
            let (pool, caller) = running_deployment(&dir).await;

            let (reported, ended) = tokio::join!(
                end(&pool, caller, &DeploymentResult::Succeeded),
                end_by_admin(&pool, caller.id)
            );

            let ended = ended.unwrap().unwrap();
            match reported.unwrap() {
                Ended::Now => assert_eq!(ended, DeploymentResult::Succeeded, "round {round}"),
                Ended::Unauthorized => assert_eq!(
                    ended,
                    DeploymentResult::Failed {
                        reason: ENDED_BY_ADMIN.to_owned()
                    },
                    "round {round}"
                ),
                other => panic!("round {round}: {other:?}"),
            }
            // The admin's answer is what the server stores.
            assert_eq!(end_by_admin(&pool, caller.id).await.unwrap(), Some(ended));
            pool.close().await;
        }
    }

    #[tokio::test]
    async fn an_admins_end_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("reports-admin-end-lock");
        let (pool, caller) = running_deployment(&dir).await;

        let ended = times_out_then_succeeds(&pool, "end a deployment for an admin", async |pool| {
            end_by_admin(pool, caller.id).await
        })
        .await;

        assert!(matches!(ended, Some(DeploymentResult::Failed { .. })));
        pool.close().await;
    }
}

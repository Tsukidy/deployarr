//! What the admin API shows of deployments: the list, each deployment's
//! stored events, and the signals that wake its server-sent event streams.
//!
//! A [`DeploymentSummary`] gives a deployment's state, task sequence, pinned
//! version, current step, and last heartbeat. A [`StoredEvent`] is an event
//! that the agent sent, with its place in the server's store. That place
//! grows with each event that the server stores, so a stream that reconnects
//! with the last place it got reads each missed event once. Both types live
//! in `deployarr_core::monitor`, so the web UI reads what the server writes.
//!
//! [`Live`] holds two signals. The agent API marks a change after each write
//! that a stream shows, and each stream reads the database again then. A
//! stop ends every stream, so an open stream does not hold the stop for its
//! grace period.

use anyhow::Context;
use deployarr_core::agent_api::Event;
use deployarr_core::deployment::DeploymentId;
use deployarr_core::monitor::{CurrentStep, DeploymentState, DeploymentSummary, StoredEvent};
use sqlx::SqlitePool;
use tokio::sync::watch;
use uuid::Uuid;

type SummaryRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    i64,
    Option<String>,
    Option<i64>,
    i64,
);

/// Each deployment, newest first. `created_at` holds whole seconds, so the
/// row ID, which grows with each insert, breaks a tie.
///
/// A deployment that ended has no current step. An admin can end one whose
/// agent is gone in the middle of a step, which leaves no step end.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<DeploymentSummary>> {
    // The latest step event, by the agent's number, is a step start while
    // that step runs.
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT d.id, d.mac, d.state, d.error, d.sequence_id, d.sequence_version, \
         (SELECT e.event FROM deployment_events e WHERE d.state = 'running' \
          AND e.deployment_id = d.id AND (json_type(e.event, '$.step_start') IS NOT NULL \
           OR json_type(e.event, '$.step_end') IS NOT NULL) \
          ORDER BY e.number DESC LIMIT 1), \
         d.last_heartbeat_at, d.created_at \
         FROM deployments d ORDER BY d.created_at DESC, d.rowid DESC",
    )
    .fetch_all(pool)
    .await
    .context("list the deployments")?;
    rows.into_iter()
        .map(
            |(id, mac, state, error, task_sequence, version, step, heartbeat, created_at)| {
                let current_step = match step {
                    Some(step) => match serde_json::from_str(&step)
                        .with_context(|| format!("a stored event of {id}"))?
                    {
                        Event::StepStart { node, kind, .. } => Some(CurrentStep { node, kind }),
                        _ => None,
                    },
                    None => None,
                };
                Ok(DeploymentSummary {
                    id: DeploymentId(
                        Uuid::try_parse(&id)
                            .with_context(|| format!("the stored deployment ID {id:?}"))?,
                    ),
                    mac,
                    state: DeploymentState::from_name(&state)
                        .with_context(|| format!("the stored state {state:?} of {id}"))?,
                    error,
                    task_sequence: task_sequence.parse().with_context(|| {
                        format!("the stored task sequence ID {task_sequence:?} of {id}")
                    })?,
                    version: u32::try_from(version)
                        .with_context(|| format!("the stored version {version} of {id}"))?,
                    current_step,
                    last_heartbeat_at: heartbeat,
                    created_at,
                })
            },
        )
        .collect()
}

/// Whether the server holds the deployment `id`.
pub async fn exists(pool: &SqlitePool, id: Uuid) -> anyhow::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM deployments WHERE id = ?)")
        .bind(id.to_string())
        .fetch_one(pool)
        .await
        .context("read a deployment")
}

/// The stored events of the deployment `id` whose place is after `after`,
/// in the order that the server stored them. `None` reads them all.
///
/// The place is the event's `seq`, which grows with each stored event, as
/// the `0007` migration says. SQLite runs one write transaction at a time,
/// so an event that a read has not seen never gets a smaller place than one
/// it has seen. That migration also says that the server never deletes an
/// event. It now deletes whole deployments, so SQLite can give a place again
/// that a deleted deployment's event had. Within one deployment the place
/// still only grows, because its own events stay as long as it does.
pub async fn events(
    pool: &SqlitePool,
    id: Uuid,
    after: Option<i64>,
) -> anyhow::Result<Vec<StoredEvent>> {
    let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "SELECT seq, number, received_at, event FROM deployment_events \
         WHERE deployment_id = ? AND seq > ? ORDER BY seq",
    )
    .bind(id.to_string())
    .bind(after.unwrap_or(-1))
    .fetch_all(pool)
    .await
    .context("read a deployment's events")?;
    rows.into_iter()
        .map(|(seq, number, received_at, event)| {
            Ok(StoredEvent {
                seq,
                number,
                received_at,
                event: serde_json::from_str(&event)
                    .with_context(|| format!("the stored event {number} of {id}"))?,
            })
        })
        .collect()
}

/// The signals that the admin API's streams wait for. Clones share them.
#[derive(Clone)]
pub struct Live {
    changed: std::sync::Arc<watch::Sender<()>>,
    stopping: std::sync::Arc<watch::Sender<bool>>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            changed: std::sync::Arc::new(watch::Sender::new(())),
            stopping: std::sync::Arc::new(watch::Sender::new(false)),
        }
    }
}

impl Live {
    /// Wakes each stream after a write that the list or a deployment's
    /// events show. Call it after the write commits.
    pub fn mark_changed(&self) {
        self.changed.send_replace(());
    }

    /// Ends each stream, and each one that opens later.
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// A receiver that sees each change after this call.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// A receiver that sees the stop.
    pub fn stopping(&self) -> watch::Receiver<bool> {
        self.stopping.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::deployments::Caller;
    use crate::testing::TestDir;
    use deployarr_core::agent_api::NumberedEvent;
    use sqlx::migrate::Migrator;
    use sqlx::sqlite::SqliteConnectOptions;
    use time::OffsetDateTime;

    #[tokio::test]
    async fn the_seq_migration_keeps_each_event_in_the_order_it_was_stored() {
        let dir = TestDir::create("monitor-seq-migration");
        let id = Uuid::from_u128(1);
        // The database before the migration, with events stored out of
        // their numbers' order. The test writes no task sequence, so it
        // leaves the foreign keys off.
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join(db::FILE))
            .create_if_missing(true)
            .foreign_keys(false);
        let pool = SqlitePool::connect_with(options).await.unwrap();
        Migrator::with_migrations(
            db::MIGRATOR
                .iter()
                .filter(|migration| migration.version < 7)
                .cloned()
                .collect(),
        )
        .run(&pool)
        .await
        .unwrap();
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
        for number in [5, 2, 9] {
            let event = format!(
                r#"{{"log":{{"node":"00000000-0000-4000-8000-000000000002","severity":"info","text":"{number}"}}}}"#
            );
            sqlx::query(
                "INSERT INTO deployment_events (deployment_id, number, event, received_at) \
                 VALUES (?, ?, ?, 0)",
            )
            .bind(id.to_string())
            .bind(number)
            .bind(event)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;

        let pool = db::open(dir.path()).await.unwrap();

        let stored = events(&pool, id, None).await.unwrap();
        let numbers: Vec<i64> = stored.iter().map(|event| event.number).collect();
        assert_eq!(numbers, [5, 2, 9]);
        let seqs: Vec<i64> = stored.iter().map(|event| event.seq).collect();
        assert_eq!(seqs, [1, 2, 3]);
        // A number that the server holds is still stored once, and a new
        // event goes after the others.
        let again: Vec<NumberedEvent> = serde_json::from_str(
            r#"[{"number": 2, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "again"}}},
                {"number": 1, "event": {"log": {"node": "00000000-0000-4000-8000-000000000002", "severity": "info", "text": "1"}}}]"#,
        )
        .unwrap();
        let caller = Caller {
            id,
            credential_sha256: "0".repeat(64).parse().unwrap(),
        };
        crate::reports::record_events(&pool, caller, &again, OffsetDateTime::now_utc())
            .await
            .unwrap();
        let after = events(&pool, id, Some(3)).await.unwrap();
        assert_eq!(
            after
                .iter()
                .map(|event| (event.seq, event.number))
                .collect::<Vec<_>>(),
            [(4, 1)]
        );
        pool.close().await;
    }
}

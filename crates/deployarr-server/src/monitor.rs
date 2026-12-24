//! What the admin API shows of deployments: the list, each deployment's
//! stored events, and the signals that wake its server-sent event streams.
//!
//! A [`Summary`] gives a deployment's state, task sequence, pinned version,
//! current step, and last heartbeat. A [`StoredEvent`] is an event that the
//! agent sent, with its place in the server's store. That place grows with
//! each event that the server stores, so a stream that reconnects with the
//! last place it got reads each missed event once.
//!
//! [`Live`] holds two signals. The agent API marks a change after each write
//! that a stream shows, and each stream reads the database again then. A
//! stop ends every stream, so an open stream does not hold the stop for its
//! grace period.

use anyhow::Context;
use deployarr_core::action::ActionKind;
use deployarr_core::agent_api::Event;
use deployarr_core::sequence::NodeId;
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::watch;
use uuid::Uuid;

/// One deployment in the admin API's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// The deployment's ID.
    pub id: String,
    /// The MAC address of the pre-staged record that matched.
    pub mac: String,
    /// `running`, `succeeded`, or `failed`.
    pub state: String,
    /// Why a failed deployment failed. `None` in another state.
    pub error: Option<String>,
    /// The ID of the task sequence.
    pub task_sequence: String,
    /// The version of the task sequence that the deployment pins.
    pub version: i64,
    /// The step that runs, when the agent's latest step event is a step
    /// start. `None` before the first step starts, and after a step ends
    /// until the next one starts.
    pub current_step: Option<CurrentStep>,
    /// The time of the agent's last heartbeat, in seconds since the Unix
    /// epoch. `None` until the first one.
    pub last_heartbeat_at: Option<i64>,
    /// When the server created the deployment, in seconds since the Unix
    /// epoch.
    pub created_at: i64,
}

/// The step that a deployment runs, as its step start event names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CurrentStep {
    /// The step's node in the task sequence.
    pub node: NodeId,
    /// The step's action, such as `run_powershell`.
    pub kind: ActionKind,
}

/// An event that a deployment's agent sent, as the server stored it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoredEvent {
    /// The event's place in the server's store. It grows with each event
    /// that the server stores, for every deployment, and the streams send it
    /// as the event's ID.
    pub seq: i64,
    /// The number that the agent gave the event.
    pub number: i64,
    /// When the server stored the event, in seconds since the Unix epoch.
    pub received_at: i64,
    pub event: Event,
}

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
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<Summary>> {
    // The latest step event, by the agent's number, is a step start while
    // that step runs.
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT d.id, d.mac, d.state, d.error, d.sequence_id, d.sequence_version, \
         (SELECT e.event FROM deployment_events e WHERE e.deployment_id = d.id \
          AND (json_type(e.event, '$.step_start') IS NOT NULL \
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
                Ok(Summary {
                    id,
                    mac,
                    state,
                    error,
                    task_sequence,
                    version,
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
/// it has seen.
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
        crate::reports::record_events(&pool, id, &again, OffsetDateTime::now_utc())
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

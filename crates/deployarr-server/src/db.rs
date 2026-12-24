//! The server's SQLite database.
//!
//! The queries are plain strings that SQLite checks at run time, and the
//! migrations are embedded in the binary, so building needs no database.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

/// The database file's name in the data folder.
pub const FILE: &str = "deployarr.db";

/// The result code of a statement that waited the whole busy timeout for a
/// lock ([SQLite result codes](https://www.sqlite.org/rescode.html#busy)).
const SQLITE_BUSY: &str = "5";

/// How long a write waits for the database's write lock, which one
/// connection holds at a time. SQLite's waiting writers do not queue: each
/// one sleeps and tries again, so on a slow disk one of several can wait
/// much longer than a write takes.
///
/// It is half the 60 seconds that the agent waits for an answer, so an agent
/// whose request waits this long once still gets the server's answer.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// The migrations in `migrations/`, embedded at build time.
pub static MIGRATOR: Migrator = sqlx::migrate!();

/// Opens the database in `data_dir`, creates it if it is missing, and runs
/// every migration that it has not run yet.
pub async fn open(data_dir: &Path) -> anyhow::Result<SqlitePool> {
    let path = data_dir.join(FILE);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT);
    let pool = SqlitePool::connect_with(options)
        .await
        .with_context(|| format!("open the database {}", path.display()))?;
    MIGRATOR
        .run(&pool)
        .await
        .with_context(|| format!("migrate the database {}", path.display()))?;
    Ok(pool)
}

/// The error of a write that failed. When the write lock stayed held past
/// the busy timeout, it says so in place of SQLite's "database is locked".
pub fn write_error(error: sqlx::Error) -> anyhow::Error {
    let busy = error
        .as_database_error()
        .and_then(|error| error.code())
        .is_some_and(|code| code == SQLITE_BUSY);
    if busy {
        anyhow::anyhow!(
            "another connection held the write lock of the database for longer than the busy \
             timeout"
        )
    } else {
        error.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    async fn applied(pool: &SqlitePool) -> Vec<i64> {
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_second_open_of_the_same_database_succeeds() {
        let dir = TestDir::create("db-reopen");
        let first = open(dir.path()).await.unwrap();
        let expected: Vec<i64> = MIGRATOR.iter().map(|migration| migration.version).collect();
        assert!(!expected.is_empty());
        assert_eq!(applied(&first).await, expected);
        first.close().await;

        let second = open(dir.path()).await.unwrap();
        assert_eq!(applied(&second).await, expected);
        second.close().await;
    }

    #[tokio::test]
    async fn a_write_waits_30_seconds_for_the_write_lock() {
        let dir = TestDir::create("db-busy-timeout");
        let pool = open(dir.path()).await.unwrap();
        let millis: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(millis, 30_000);
        pool.close().await;
    }
}

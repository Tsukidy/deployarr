//! The server's SQLite database.
//!
//! The queries are plain strings that SQLite checks at run time, and the
//! migrations are embedded in the binary, so building needs no database.

use std::path::Path;

use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

/// The database file's name in the data folder.
pub const FILE: &str = "deployarr.db";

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
        .foreign_keys(true);
    let pool = SqlitePool::connect_with(options)
        .await
        .with_context(|| format!("open the database {}", path.display()))?;
    MIGRATOR
        .run(&pool)
        .await
        .with_context(|| format!("migrate the database {}", path.display()))?;
    Ok(pool)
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
}

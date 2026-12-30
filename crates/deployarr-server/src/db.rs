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
/// every migration that it has not run yet. On Linux only the server's own
/// user can read the database files.
pub async fn open(data_dir: &Path) -> anyhow::Result<SqlitePool> {
    let path = data_dir.join(FILE);
    #[cfg(unix)]
    make_files_private(&path)
        .with_context(|| format!("make the database {} private", path.display()))?;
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

/// Creates the database file at `path` with mode 0600 if it is missing, and
/// gives that mode to each database file that an earlier start left open to
/// other users. SQLite gives a new `-wal` or `-shm` file the mode of the
/// database file, but it reuses one that a crash left as it is.
#[cfg(unix)]
fn make_files_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    // Only a missing file is opened here. Closing a file drops every lock
    // that SQLite holds on it in this process.
    if !path.try_exists()? {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
    }
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let file = Path::new(&file);
        if file.try_exists()? {
            crate::pki::make_private(file, 0o600)?;
        }
    }
    Ok(())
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

    /// The three files as a crash leaves them: the `-wal` file holds a row
    /// that the database file does not hold yet.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_open_makes_the_files_that_a_crash_left_private_and_keeps_the_data() {
        use std::os::unix::fs::PermissionsExt;

        const FILES: [&str; 3] = ["deployarr.db", "deployarr.db-wal", "deployarr.db-shm"];
        let running = TestDir::create("db-mode-running");
        let pool = open(running.path()).await.unwrap();
        sqlx::query("CREATE TABLE kept (value TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO kept VALUES ('a row')")
            .execute(&pool)
            .await
            .unwrap();
        let crashed = TestDir::create("db-mode-crashed");
        for file in FILES {
            let copy = crashed.path().join(file);
            std::fs::copy(running.path().join(file), &copy).unwrap();
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        pool.close().await;

        let pool = open(crashed.path()).await.unwrap();

        for file in FILES {
            let mode = std::fs::metadata(crashed.path().join(file))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{file}");
        }
        let kept: String = sqlx::query_scalar("SELECT value FROM kept")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(kept, "a row");
        pool.close().await;
    }

    /// Linux refuses a change of the mode of a file in `/proc/self`, for
    /// `root` too.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_open_that_cannot_make_a_file_private_names_the_file() {
        for name in ["deployarr.db", "deployarr.db-wal"] {
            let dir = TestDir::create("db-mode-refused");
            let file = dir.path().join(name);
            std::os::unix::fs::symlink("/proc/self/status", &file).unwrap();
            let error = format!("{:#}", open(dir.path()).await.unwrap_err());
            let expected = format!("set the mode of {} to 600", file.display());
            assert!(error.contains(&expected), "{error}");
        }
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

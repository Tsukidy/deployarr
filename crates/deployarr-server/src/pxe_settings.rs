//! The PXE settings in the database. The admin API reads and replaces them,
//! and `AppState`'s `pxe_changed` wakes the PXE services after each change.
//!
//! They live here and not in the config file, because an admin changes them
//! on the web UI's PXE settings page while the server runs.

use anyhow::Context;
use deployarr_core::pxe::{Bounded, PxeSettings, UefiBootManager};
use sqlx::SqlitePool;

use crate::db;

type Row = (String, bool, String, i64, i64, i64, i64);

/// The stored settings, or [`PxeSettings::default`] when no change was ever
/// stored.
pub async fn read(pool: &SqlitePool) -> anyhow::Result<PxeSettings> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT interfaces, skip_port_67, uefi_boot_manager, bcd_block_size, bcd_window_size, \
         tftp_retransmit_secs, tftp_retries FROM pxe_settings",
    )
    .fetch_optional(pool)
    .await
    .context("read the PXE settings")?;
    let Some((interfaces, skip_port_67, uefi_boot_manager, block, window, retransmit, retries)) =
        row
    else {
        return Ok(PxeSettings::default());
    };
    Ok(PxeSettings {
        interfaces: serde_json::from_str(&interfaces).context("the stored PXE interfaces")?,
        skip_port_67,
        uefi_boot_manager: UefiBootManager::from_name(&uefi_boot_manager)
            .with_context(|| format!("the stored UEFI boot manager {uefi_boot_manager:?}"))?,
        bcd_block_size: bounded(block, "bcd_block_size")?,
        bcd_window_size: bounded(window, "bcd_window_size")?,
        tftp_retransmit_secs: bounded(retransmit, "tftp_retransmit_secs")?,
        tftp_retries: bounded(retries, "tftp_retries")?,
    })
}

/// The stored number `value` of `column`.
fn bounded<const MIN: u32, const MAX: u32>(
    value: i64,
    column: &str,
) -> anyhow::Result<Bounded<MIN, MAX>> {
    u32::try_from(value)
        .map_err(anyhow::Error::from)
        .and_then(|value| Ok(value.try_into()?))
        .with_context(|| format!("the stored PXE setting `{column}`"))
}

/// Replaces every setting. It is one statement, so a crash leaves the old
/// settings or the new ones.
pub async fn replace(pool: &SqlitePool, settings: &PxeSettings) -> anyhow::Result<()> {
    let interfaces =
        serde_json::to_string(&settings.interfaces).context("write the PXE interfaces")?;
    sqlx::query(
        "INSERT OR REPLACE INTO pxe_settings (id, interfaces, skip_port_67, uefi_boot_manager, \
         bcd_block_size, bcd_window_size, tftp_retransmit_secs, tftp_retries) \
         VALUES (1, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(interfaces)
    .bind(settings.skip_port_67)
    .bind(settings.uefi_boot_manager.as_str())
    .bind(settings.bcd_block_size.get())
    .bind(settings.bcd_window_size.get())
    .bind(settings.tftp_retransmit_secs.get())
    .bind(settings.tftp_retries.get())
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store the PXE settings")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestDir, times_out_then_succeeds};
    use sqlx::migrate::Migrator;
    use sqlx::sqlite::SqliteConnectOptions;

    fn changed() -> PxeSettings {
        PxeSettings {
            interfaces: ["00:15:5D:0A:0B:0C", "00:15:5D:0A:0B:0D"]
                .map(|mac| mac.parse().unwrap())
                .into(),
            skip_port_67: true,
            uefi_boot_manager: UefiBootManager::Signed2011,
            bcd_block_size: 32768.try_into().unwrap(),
            bcd_window_size: 32.try_into().unwrap(),
            tftp_retransmit_secs: 1.try_into().unwrap(),
            tftp_retries: 20.try_into().unwrap(),
        }
    }

    #[tokio::test]
    async fn an_older_database_gets_the_defaults_and_a_change_outlives_a_restart() {
        let dir = TestDir::create("pxe-settings-migration");
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join(db::FILE))
            .create_if_missing(true);
        let pool = SqlitePool::connect_with(options).await.unwrap();
        Migrator::with_migrations(
            db::MIGRATOR
                .iter()
                .filter(|migration| migration.version < 8)
                .cloned()
                .collect(),
        )
        .run(&pool)
        .await
        .unwrap();
        pool.close().await;

        let pool = db::open(dir.path()).await.unwrap();
        assert_eq!(read(&pool).await.unwrap(), PxeSettings::default());
        replace(&pool, &changed()).await.unwrap();
        pool.close().await;

        let pool = db::open(dir.path()).await.unwrap();
        assert_eq!(read(&pool).await.unwrap(), changed());
        replace(&pool, &PxeSettings::default()).await.unwrap();
        assert_eq!(read(&pool).await.unwrap(), PxeSettings::default());
        pool.close().await;
    }

    #[tokio::test]
    async fn a_change_that_times_out_on_the_write_lock_gives_a_clear_error() {
        let dir = TestDir::create("pxe-settings-lock");
        let pool = db::open(dir.path()).await.unwrap();
        times_out_then_succeeds(&pool, "store the PXE settings", async |pool| {
            replace(pool, &changed()).await
        })
        .await;
        assert_eq!(read(&pool).await.unwrap(), changed());
        pool.close().await;
    }
}

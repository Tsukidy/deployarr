//! The OS images that the server freezes for a deployment when it plans it,
//! in the `deployment_images` table.

use anyhow::Context;
use deployarr_core::action::BuiltinAction;
use deployarr_core::agent_api::ImageEntry;
use deployarr_core::program::{Instr, Program};
use sqlx::{SqliteConnection, SqlitePool};

use crate::os_images::{OsImage, read_type, stored_type};

/// Each image that an `apply_os_image` step of `program` names, once each, in
/// the order that the program first names it. `stored` holds the images that
/// `program` was planned with, so it holds each one.
pub(super) fn of_program(program: &Program, stored: &[OsImage]) -> anyhow::Result<Vec<ImageEntry>> {
    let mut entries: Vec<ImageEntry> = Vec::new();
    for instr in program.instrs() {
        let Instr::Exec {
            action: BuiltinAction::ApplyOsImage { image: name },
            ..
        } = instr
        else {
            continue;
        };
        if entries.iter().any(|entry| entry.name == *name) {
            continue;
        }
        let image = stored
            .iter()
            .find(|image| image.name == *name)
            .with_context(|| format!("the program names the image `{name}`, which did not plan"))?;
        entries.push(ImageEntry {
            name: image.name.clone(),
            sha256: image.sha256,
            size: image.size,
            installation_type: image.installation_type,
            build: image.build,
            edition_id: image.edition_id.clone(),
            recovery_partition_size: image.recovery_partition_size,
        });
    }
    Ok(entries)
}

/// Stores the images of the new deployment `id`.
pub(super) async fn insert(
    write: &mut SqliteConnection,
    id: &str,
    images: &[ImageEntry],
) -> anyhow::Result<()> {
    for (position, image) in images.iter().enumerate() {
        sqlx::query(
            "INSERT INTO deployment_images (deployment_id, position, name, sha256, size, \
             installation_type, build, edition_id, recovery_partition_size) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(i64::try_from(position).context("the number of images")?)
        .bind(image.name.as_str())
        .bind(image.sha256.to_string())
        .bind(i64::try_from(image.size).context("the size of an image")?)
        .bind(stored_type(image.installation_type))
        .bind(i64::from(image.build))
        .bind(&image.edition_id)
        .bind(
            image
                .recovery_partition_size
                .map(i64::try_from)
                .transpose()
                .context("the size of an image's Recovery partition")?,
        )
        .execute(&mut *write)
        .await
        .context("store a deployment's OS images")?;
    }
    Ok(())
}

/// The images that the server froze for the deployment `id`.
pub(super) async fn read(pool: &SqlitePool, id: &str) -> anyhow::Result<Vec<ImageEntry>> {
    type Row = (
        String,
        String,
        i64,
        String,
        i64,
        Option<String>,
        Option<i64>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT name, sha256, size, installation_type, build, edition_id, \
         recovery_partition_size FROM deployment_images WHERE deployment_id = ? \
         ORDER BY position",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .context("read a deployment's OS images")?;
    rows.into_iter()
        .map(
            |(name, sha256, size, installation_type, build, edition_id, recovery)| {
                let stored =
                    |what: &str| format!("the stored {what} of the image `{name}` in {id}");
                Ok(ImageEntry {
                    sha256: sha256.parse().with_context(|| stored("SHA-256"))?,
                    size: u64::try_from(size).with_context(|| stored("size"))?,
                    installation_type: read_type(&installation_type)
                        .with_context(|| stored("installation type"))?,
                    build: u32::try_from(build).with_context(|| stored("build"))?,
                    edition_id,
                    recovery_partition_size: recovery
                        .map(u64::try_from)
                        .transpose()
                        .with_context(|| stored("Recovery partition size"))?,
                    name: name.parse().with_context(|| stored("name"))?,
                })
            },
        )
        .collect()
}

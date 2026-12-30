//! The WinPE bases: the WIM files that the boot image builder starts from.
//!
//! The admin names a file on the server host by its path, as for an OS image.
//! The server checks its first image, copies the file into the content store
//! byte for byte, and stores a report of what the image holds. It reads the
//! report from the image's file list with `wimlib-imagex dir`, and mounts
//! nothing.
//!
//! An import writes the blob before the row, so a crash leaves no row
//! without its blob. The import can then run again.

pub(crate) mod routes;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Context;
use deployarr_core::agent_api::Sha256;
use serde::Serialize;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::io::AsyncWriteExt;
use tracing::info;

use crate::content::Blob;
use crate::db;
use crate::os_images::{ImportError, Importer, refuse};
use crate::tool::wimlib;

/// The boot manager that Microsoft signed with its 2023 certificate.
const BOOTMGFW_EX: &str = "/Windows/Boot/EFI_EX/bootmgfw_EX.efi";
/// The folder of the fonts that go with it.
const FONTS_EX: &str = "/Windows/Boot/Fonts_EX";
/// Where Windows keeps a manifest, `<identity>.mum`, for each of its packages.
const PACKAGES: &str = "/Windows/servicing/Packages";

/// A stored WinPE base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WinPeBase {
    pub name: String,
    /// Always `x64`. The server refuses any other.
    pub arch: &'static str,
    /// The version with its build, such as `10.0.26100`.
    pub version: String,
    pub report: Report,
    /// The blob in the content store: the imported file, byte for byte.
    pub sha256: Sha256,
    /// The size of that file in bytes.
    pub size: u64,
    /// In seconds since the Unix epoch.
    pub imported_at: i64,
}

/// What a base holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Whether the base holds `Windows\Boot\EFI_EX\bootmgfw_EX.efi`.
    pub bootmgfw_ex: bool,
    /// Whether the base holds `Windows\Boot\Fonts_EX`.
    pub fonts_ex: bool,
    /// The WinPE optional components, by the names of their CAB files in the
    /// ADK, such as `WinPE-WMI`.
    pub optional_components: BTreeSet<String>,
}

/// Imports the WIM file at `source` as the WinPE base `name`. A name that the
/// server holds then names the new base, and the old blob stays.
///
/// Dropping the call stops the import.
pub async fn import(
    importer: &Importer<'_>,
    source: &Path,
    name: &str,
    now: OffsetDateTime,
) -> Result<WinPeBase, ImportError> {
    import_with(importer, source, name, now, &mut || {}).await
}

/// [`import`] with a checkpoint at each point where a crash could stop it. A
/// test makes one panic.
async fn import_with(
    importer: &Importer<'_>,
    source: &Path,
    name: &str,
    now: OffsetDateTime,
    checkpoint: &mut (dyn FnMut() + Send),
) -> Result<WinPeBase, ImportError> {
    if name.is_empty() {
        return Err(refuse("name", "the name of a WinPE base is empty"));
    }
    let images = importer.read(source).await?;
    let image = images
        .iter()
        .find(|image| image.index == 1)
        .ok_or_else(|| refuse("path", "the file holds no image"))?;
    let build = image
        .classify()
        .and_then(|set| set.into_winpe_base())
        .map_err(|refusal| refuse("path", refusal.to_string()))?
        .build;

    checkpoint();
    let copy = importer.store.temp_file();
    copy_data(source, copy.path())
        .await
        .with_context(|| format!("copy {}", source.display()))?;
    checkpoint();
    // Nothing reads the data of the whole file before the boot image builder
    // does, so damage would show only there.
    wimlib::verify(importer.wimlib_imagex, copy.path())
        .await
        .map_err(|error| {
            if error.is::<wimlib::Damaged>() {
                refuse("path", format!("{error:#}"))
            } else {
                ImportError::Failed(error)
            }
        })?;
    let report = report(importer.wimlib_imagex, copy.path())
        .await
        .context("read what the WinPE base holds")?;
    checkpoint();
    let blob = importer
        .store
        .put_file(copy, || {
            checkpoint();
            Ok(())
        })
        .await
        .context("store the WinPE base")?;
    checkpoint();
    let base = insert(importer.pool, name, build, report, blob, now).await?;
    checkpoint();
    info!(name, sha256 = %base.sha256, "imported a WinPE base");
    Ok(base)
}

/// Copies the data of the file at `source` to the new file `copy`. The copy
/// does not take the source's permissions, because the store must be able to
/// write to it and delete it.
pub(crate) async fn copy_data(source: &Path, copy: &Path) -> std::io::Result<()> {
    let from = tokio::fs::File::open(source).await?;
    let mut from = tokio::io::BufReader::with_capacity(1024 * 1024, from);
    let mut to = tokio::fs::File::create_new(copy).await?;
    tokio::io::copy_buf(&mut from, &mut to).await?;
    to.flush().await
}

/// Reads what the first image of the WIM file at `wim` holds.
async fn report(wimlib_imagex: &Path, wim: &Path) -> anyhow::Result<Report> {
    let packages = wimlib::list(wimlib_imagex, wim, PACKAGES).await?;
    Ok(Report {
        bootmgfw_ex: wimlib::exists(wimlib_imagex, wim, BOOTMGFW_EX).await?,
        fonts_ex: wimlib::exists(wimlib_imagex, wim, FONTS_EX).await?,
        optional_components: packages
            .iter()
            .filter_map(|path| path.rsplit(['/', '\\']).next())
            .filter_map(optional_component)
            .collect(),
    })
}

/// The optional component whose package manifest has this file name, if it is
/// one.
///
/// The name of a manifest is `<name>~<key>~<arch>~<language>~<version>.mum`.
/// The package of a component is `WinPE-<component>-Package`, or
/// `Microsoft-Windows-WinPE-<component>-Package` for the fonts and the game
/// controllers. The packages of its languages have a language, and the packages
/// that it is made of have more text after `-Package`, such as
/// `WinPE-WMI-Package-admin`. `docs/architecture/boot-image.md` says where
/// these rules come from.
fn optional_component(file: &str) -> Option<String> {
    let mut identity = file.strip_suffix(".mum")?.split('~');
    let package = identity.next()?;
    let language = identity.nth(2)?;
    let name = package.strip_suffix("-Package")?;
    let name = match name.strip_prefix("Microsoft-Windows-") {
        Some(rest)
            if ["WinPE-Font", "WinPE-GamingPeripherals"]
                .iter()
                .any(|start| rest.starts_with(start)) =>
        {
            rest
        }
        Some(_) => return None,
        None => name,
    };
    (language.is_empty()
        && name.starts_with("WinPE-")
        && !name.to_ascii_lowercase().contains("-package"))
    .then(|| name.to_owned())
}

/// The base that a row and a finished import give.
fn base(
    name: String,
    build: u32,
    report: Report,
    sha256: Sha256,
    size: u64,
    imported_at: i64,
) -> WinPeBase {
    WinPeBase {
        name,
        // Each image of the WinPE set has this architecture and version.
        arch: "x64",
        version: format!("10.0.{build}"),
        report,
        sha256,
        size,
        imported_at,
    }
}

/// Stores the row of a base whose blob the content store holds.
async fn insert(
    pool: &SqlitePool,
    name: &str,
    build: u32,
    report: Report,
    blob: Blob,
    now: OffsetDateTime,
) -> anyhow::Result<WinPeBase> {
    let components = serde_json::to_string(&report.optional_components)?;
    let imported_at = now.unix_timestamp();
    sqlx::query(
        "INSERT INTO winpe_bases \
         (name, build, bootmgfw_ex, fonts_ex, optional_components, sha256, size, imported_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (name) DO UPDATE SET \
         build = excluded.build, bootmgfw_ex = excluded.bootmgfw_ex, \
         fonts_ex = excluded.fonts_ex, optional_components = excluded.optional_components, \
         sha256 = excluded.sha256, size = excluded.size, imported_at = excluded.imported_at",
    )
    .bind(name)
    .bind(i64::from(build))
    .bind(report.bootmgfw_ex)
    .bind(report.fonts_ex)
    .bind(components)
    .bind(blob.sha256.to_string())
    .bind(i64::try_from(blob.size).context("the size of the base")?)
    .bind(imported_at)
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store a WinPE base")?;
    Ok(base(
        name.to_owned(),
        build,
        report,
        blob.sha256,
        blob.size,
        imported_at,
    ))
}

/// A row of `winpe_bases`, in the order of its columns.
type Row = (String, i64, bool, bool, String, String, i64, i64);

/// Lists the stored bases, by name.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<WinPeBase>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT name, build, bootmgfw_ex, fonts_ex, optional_components, sha256, size, \
         imported_at FROM winpe_bases ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .context("list the WinPE bases")?;
    rows.into_iter()
        .map(
            |(name, build, bootmgfw_ex, fonts_ex, components, sha256, size, imported_at)| {
                let stored = |what: &str| format!("the stored {what} of the WinPE base `{name}`");
                let report = Report {
                    bootmgfw_ex,
                    fonts_ex,
                    optional_components: serde_json::from_str(&components)
                        .with_context(|| stored("optional components"))?,
                };
                let build = u32::try_from(build).with_context(|| stored("build"))?;
                let sha256 = sha256.parse().with_context(|| stored("SHA-256"))?;
                let size = u64::try_from(size).with_context(|| stored("size"))?;
                Ok(base(name, build, report, sha256, size, imported_at))
            },
        )
        .collect()
}

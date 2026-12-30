//! The boot images: each a `boot.wim` that starts the agent in WinPE.
//!
//! A build exports the first image of a stored WinPE base into a new file and
//! adds the agent, its files, and the WinPE driver set. The base itself never
//! changes. The hash of the build's recipe is the image's ID, so a second
//! build of one recipe answers the stored image.
//!
//! A build writes the blob before the row, so a crash leaves no row without
//! its blob. The build can then run again.

pub(crate) mod routes;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context;
use deployarr_core::agent_api::Sha256;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tracing::info;

use crate::content::{Blob, Store, sha256_of};
use crate::db;
use crate::drivers;
use crate::os_images::{EXPORT_LIMIT, ImportError, Importer, refuse};
use crate::tool::wimlib;
use crate::winpe_bases;

/// The agent's folder in the image. It is not `Deployarr`, because the agent
/// refuses a folder of that name that it did not create.
const AGENT_FOLDER: &str = "deployarr-agent";

/// Starts the agent as WinPE's shell. WinPE reads the file from `System32`.
const WINPESHL: &str =
    "[LaunchApps]\r\n%SYSTEMDRIVE%\\deployarr-agent\\deployarr-agent.exe, winpe\r\n";

/// The answer files that `wpeinit` would run from the image's root.
const ANSWER_FILES: [&str; 2] = ["/Unattend.xml", "/Autounattend.xml"];

/// The device classes of the WinPE driver set when a build names none.
const DRIVER_CLASSES: [&str; 3] = ["Net", "SCSIAdapter", "HDC"];

/// What a build takes of the agent.
#[derive(Debug, Clone, Default)]
pub struct AgentFiles {
    /// The agent's executable, `agent_exe` in the config file.
    pub exe: PathBuf,
    /// The text of the agent config file. `None` when the config file has no
    /// `server_url`.
    pub config: Option<String>,
}

/// What an admin asks a build for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRequest {
    /// The name of a stored WinPE base.
    pub base: String,
    /// The device classes whose driver packages the image holds, in place of
    /// Net, SCSIAdapter, and HDC.
    pub driver_classes: Option<Vec<String>>,
    /// Whether F8 opens a command prompt in WinPE.
    #[serde(default)]
    pub f8: bool,
}

/// A stored boot image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BootImage {
    /// The SHA-256 of the build's recipe.
    pub id: Sha256,
    /// The name of the base when the image was built.
    pub base: String,
    /// The blob of the base. A later import can give the name to another one.
    pub base_sha256: Sha256,
    /// The packages of the WinPE driver set, by their paths in the driver
    /// folder.
    pub driver_packages: BTreeSet<String>,
    pub f8: bool,
    /// The blob in the content store: the `boot.wim`.
    pub sha256: Sha256,
    /// The size of that file in bytes.
    pub size: u64,
    /// In seconds since the Unix epoch.
    pub built_at: i64,
}

/// The data of a file that a build adds.
enum Source {
    Bytes(Vec<u8>),
    /// A blob in the content store.
    Blob(Sha256),
}

/// The files that a build adds, each by its path in the image.
type Files = BTreeMap<String, Source>;

/// Builds a boot image, or answers the stored one that the same recipe gave.
///
/// Dropping the call stops the build.
pub async fn build(
    importer: &Importer<'_>,
    agent: &AgentFiles,
    request: &BuildRequest,
    now: OffsetDateTime,
) -> Result<BootImage, ImportError> {
    let base = winpe_bases::list(importer.pool)
        .await?
        .into_iter()
        .find(|base| base.name == request.base)
        .ok_or_else(|| {
            refuse(
                "base",
                format!("the server holds no WinPE base named `{}`", request.base),
            )
        })?;
    let classes = match &request.driver_classes {
        Some(classes) => classes.iter().map(String::as_str).collect(),
        None => DRIVER_CLASSES.to_vec(),
    };
    let drivers = drivers::files_of_classes(importer.pool, &classes).await?;
    let files = files(agent, &drivers, request.f8).await?;
    let id = recipe(base.sha256, &files)?;
    if let Some(image) = find(importer.pool, &id).await? {
        return Ok(image);
    }

    let base_path = importer.store.path(&base.sha256);
    for file in ANSWER_FILES {
        if wimlib::exists(importer.wimlib_imagex, &base_path, file)
            .await
            .context("look for an answer file in the WinPE base")?
        {
            return Err(refuse(
                "base",
                format!(
                    "the WinPE base holds `{file}`, which `wpeinit` would run. Import a base without it"
                ),
            ));
        }
    }
    let blob = write_image(importer, &base_path, &files).await?;
    let image = BootImage {
        id,
        base: base.name,
        base_sha256: base.sha256,
        driver_packages: drivers.into_iter().map(|file| file.package).collect(),
        f8: request.f8,
        sha256: blob.sha256,
        size: blob.size,
        built_at: now.unix_timestamp(),
    };
    insert(importer.pool, &image).await?;
    info!(id = %image.id, base = image.base, "built a boot image");
    // Another build of the same recipe can have stored its image first.
    Ok(find(importer.pool, &id)
        .await?
        .context("the stored boot image is gone")?)
}

/// The files that a build adds. [Start in WinPE] says where the agent looks
/// for its own.
///
/// [Start in WinPE]: https://github.com/Tsukidy/deployarr/blob/main/docs/architecture/agent.md#start-in-winpe
async fn files(
    agent: &AgentFiles,
    drivers: &[drivers::DriverFile],
    f8: bool,
) -> anyhow::Result<Files> {
    let config = agent.config.clone().context(crate::NO_SERVER_URL)?;
    let exe = tokio::fs::read(&agent.exe).await.with_context(|| {
        format!(
            "read the agent's executable {}, which `agent_exe` in the config file names",
            agent.exe.display()
        )
    })?;
    let mut files = Files::from([
        (
            "Windows/System32/winpeshl.ini".to_owned(),
            Source::Bytes(WINPESHL.into()),
        ),
        (
            format!("{AGENT_FOLDER}/deployarr-agent.exe"),
            Source::Bytes(exe),
        ),
        (
            format!("{AGENT_FOLDER}/agent.toml"),
            Source::Bytes(config.into()),
        ),
    ]);
    if f8 {
        files.insert(format!("{AGENT_FOLDER}/f8"), Source::Bytes(Vec::new()));
    }
    for file in drivers {
        let path = match file.package.as_str() {
            // The driver folder itself is the package.
            "." => format!("{AGENT_FOLDER}/drivers/{}", file.path),
            package => format!("{AGENT_FOLDER}/drivers/{package}/{}", file.path),
        };
        files.insert(path, Source::Blob(file.sha256));
    }
    Ok(files)
}

/// The hash of what makes a boot image: the base, and each added file with
/// its path.
fn recipe(base: Sha256, files: &Files) -> anyhow::Result<Sha256> {
    #[derive(Serialize)]
    struct Recipe<'a> {
        /// Goes up when the builder makes another image from the same files.
        builder: u32,
        base: Sha256,
        files: BTreeMap<&'a str, Sha256>,
    }
    let recipe = Recipe {
        builder: 1,
        base,
        files: files
            .iter()
            .map(|(path, source)| {
                let sha256 = match source {
                    Source::Bytes(bytes) => sha256_of(bytes),
                    Source::Blob(sha256) => *sha256,
                };
                (path.as_str(), sha256)
            })
            .collect(),
    };
    Ok(sha256_of(
        &serde_json::to_vec(&recipe).context("write the recipe")?,
    ))
}

/// Writes the image to a temporary file, checks it, and moves it into the
/// content store.
async fn write_image(importer: &Importer<'_>, base: &Path, files: &Files) -> anyhow::Result<Blob> {
    let folder = importer.store.temp_folder();
    lay_out(importer.store, folder.path(), files)
        .await
        .context("lay out the files of the boot image")?;
    let image = importer.store.temp_file();
    // The image 1 of a Windows ISO's `boot.wim` is WinPE, and its boot index
    // names image 2, Windows Setup. The export leaves image 2 out. The new
    // file is LZX and not solid, whatever the base is.
    wimlib::run(
        importer.wimlib_imagex,
        &[
            "export".as_ref(),
            base.as_ref(),
            "1".as_ref(),
            image.path().as_ref(),
            "--boot".as_ref(),
            "--compress=LZX".as_ref(),
        ],
        EXPORT_LIMIT,
    )
    .await
    .context("export the first image of the WinPE base")?;
    wimlib::add_folder(importer.wimlib_imagex, image.path(), folder.path())
        .await
        .context("add the files to the boot image")?;
    // An export from an LZX file copies the compressed data and does not
    // check it.
    wimlib::verify(importer.wimlib_imagex, image.path())
        .await
        .context("check the boot image")?;
    importer
        .store
        .put_file(image, || Ok(()))
        .await
        .context("store the boot image")
}

/// Writes each file below `folder`, at its path in the image.
async fn lay_out(store: &Store, folder: &Path, files: &Files) -> anyhow::Result<()> {
    for (path, source) in files {
        let target = folder.join(path);
        let write = async {
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            match source {
                Source::Bytes(bytes) => tokio::fs::write(&target, bytes).await,
                Source::Blob(sha256) => tokio::fs::copy(store.path(sha256), &target)
                    .await
                    .map(|_| ()),
            }
        };
        write.await.with_context(|| format!("write `{path}`"))?;
    }
    Ok(())
}

/// Stores the row of an image whose blob the content store holds. A row that
/// has its ID stays.
async fn insert(pool: &SqlitePool, image: &BootImage) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO boot_images \
         (id, base, base_sha256, driver_packages, f8, sha256, size, built_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO NOTHING",
    )
    .bind(image.id.to_string())
    .bind(&image.base)
    .bind(image.base_sha256.to_string())
    .bind(serde_json::to_string(&image.driver_packages)?)
    .bind(image.f8)
    .bind(image.sha256.to_string())
    .bind(i64::try_from(image.size).context("the size of the boot image")?)
    .bind(image.built_at)
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store a boot image")?;
    Ok(())
}

/// The stored image with this ID.
async fn find(pool: &SqlitePool, id: &Sha256) -> anyhow::Result<Option<BootImage>> {
    Ok(list(pool).await?.into_iter().find(|image| image.id == *id))
}

/// A row of `boot_images`, in the order of its columns.
type Row = (String, String, String, String, bool, String, i64, i64);

/// Lists the stored boot images, newest first.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<BootImage>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, base, base_sha256, driver_packages, f8, sha256, size, built_at \
         FROM boot_images ORDER BY built_at DESC, id",
    )
    .fetch_all(pool)
    .await
    .context("list the boot images")?;
    rows.into_iter()
        .map(
            |(id, base, base_sha256, driver_packages, f8, sha256, size, built_at)| {
                let stored = |what: &str| format!("the stored {what} of the boot image `{id}`");
                Ok(BootImage {
                    base_sha256: base_sha256
                        .parse()
                        .with_context(|| stored("base's SHA-256"))?,
                    driver_packages: serde_json::from_str(&driver_packages)
                        .with_context(|| stored("driver packages"))?,
                    sha256: sha256.parse().with_context(|| stored("SHA-256"))?,
                    size: u64::try_from(size).with_context(|| stored("size"))?,
                    id: id.parse().with_context(|| stored("ID"))?,
                    base,
                    f8,
                    built_at,
                })
            },
        )
        .collect()
}

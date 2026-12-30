//! The Windows ISOs: one import takes an ISO's editions, its `boot.wim` as a
//! WinPE base, and its boot files.
//!
//! The admin names an ISO on the server host by its path. 7-Zip lists its
//! files and extracts the ones that the import needs into a folder in the
//! content store's temporary folder. The editions and the base then import as
//! those of a WIM file do. The import deletes the folder when it ends or
//! fails, and the next start deletes the one that a crash left.

pub(crate) mod routes;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;
use deployarr_core::agent_api::Sha256;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tracing::{error, info};

use crate::content::{Store, TempFolder};
use crate::db;
use crate::os_images::{
    Choice, ImportError, Imported, Importer, Outcome, SourceEdition, check_choices, check_source,
    refuse,
};
use crate::tool::ToolError;
use crate::tool::seven_zip::{self, Entry};
use crate::winpe_bases::{self, WinPeBase};

/// Where an ISO holds its editions. An ISO has one of them.
const INSTALL_IMAGES: [&str; 2] = ["sources/install.wim", "sources/install.esd"];
/// Where an ISO holds WinPE.
const BOOT_WIM: &str = "sources/boot.wim";

/// The boot files that the server keeps, beside the fonts in
/// [`FONT_FOLDERS`]. `docs/architecture/os-images.md` lists what each one is.
const BOOT_FILES: [&str; 9] = [
    "boot/bcd",
    "boot/boot.sdi",
    "boot/etfsboot.com",
    "bootmgr",
    "bootmgr.efi",
    "efi/boot/bootx64.efi",
    "efi/microsoft/boot/bcd",
    "efi/microsoft/boot/efisys.bin",
    "efi/microsoft/boot/efisys_noprompt.bin",
];
/// The folders whose `.ttf` files the server keeps too.
const FONT_FOLDERS: [&str; 2] = ["boot/fonts", "efi/microsoft/boot/fonts"];

/// What an import of an ISO and a list of its editions use.
#[derive(Debug, Clone, Copy)]
pub struct IsoImporter<'a> {
    pub importer: Importer<'a>,
    /// The 7-Zip program.
    pub seven_zip: &'a Path,
}

/// What an import did with each part of an ISO. A part that is refused or
/// that fails does not stop the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IsoImport {
    /// In the order of the request.
    pub editions: Vec<Imported>,
    /// The base that the ISO's `boot.wim` gave.
    pub winpe_base: Outcome<WinPeBase>,
    /// The ISO with its boot files. It is never refused.
    pub boot_files: Outcome<Iso>,
}

/// An imported ISO with its boot files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Iso {
    pub name: String,
    /// The path on the server host that the import read.
    pub path: String,
    /// Each stored boot file by its path in the ISO, in lowercase and with
    /// `/`.
    pub boot_files: BTreeMap<String, BootFile>,
    /// Each boot file that the ISO lacks. A folder of fonts is in it when it
    /// holds no font.
    pub missing_boot_files: Vec<&'static str>,
    /// In seconds since the Unix epoch.
    pub imported_at: i64,
}

/// A blob in the content store that holds a boot file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootFile {
    pub sha256: Sha256,
    /// In bytes.
    pub size: u64,
}

/// The files of an ISO that the server reads, each as 7-Zip writes its path.
struct Files {
    install_image: String,
    boot_wim: Option<String>,
    /// By the path that [`Iso::boot_files`] uses.
    boot_files: BTreeMap<String, String>,
    /// The size of all of them in bytes.
    size: u64,
}

impl Files {
    /// Finds the files among the entries of an ISO, in any letter case. A
    /// folder or a link at the path of a file does not count as the file.
    fn find(entries: Vec<Entry>) -> Option<Self> {
        let mut by_path: BTreeMap<String, Entry> = BTreeMap::new();
        for mut entry in entries {
            let path = entry.path.replace('\\', "/").to_ascii_lowercase();
            // 7-Zip can extract each of two entries with one path.
            if let Some(other) = by_path.get(&path) {
                entry.size = entry.size.saturating_add(other.size);
                entry.is_file &= other.is_file;
            }
            by_path.insert(path, entry);
        }
        by_path.retain(|_, entry| entry.is_file);
        let mut size: u64 = 0;
        let mut take = |entry: Entry| {
            size = size.saturating_add(entry.size);
            entry.path
        };
        let install_image = INSTALL_IMAGES
            .iter()
            .find_map(|path| by_path.remove(*path))
            .map(&mut take)?;
        let boot_wim = by_path.remove(BOOT_WIM).map(&mut take);
        let boot_files = by_path
            .into_iter()
            .filter(|(path, _)| BOOT_FILES.contains(&path.as_str()) || font_folder(path).is_some())
            .map(|(path, entry)| (path, take(entry)))
            .collect();
        Some(Self {
            install_image,
            boot_wim,
            boot_files,
            size,
        })
    }
}

/// The folder in [`FONT_FOLDERS`] that the font at `path` is in, or `None`
/// when `path` is no boot font.
fn font_folder(path: &str) -> Option<&str> {
    let (folder, file) = path.rsplit_once('/')?;
    (FONT_FOLDERS.contains(&folder) && file.ends_with(".ttf")).then_some(folder)
}

impl IsoImporter<'_> {
    /// Lists the editions of the ISO at `source`. It extracts the whole
    /// `install.wim` or `install.esd`, because `wimlib-imagex` does not read
    /// a file inside an ISO.
    pub async fn editions(&self, source: &Path) -> Result<Vec<SourceEdition>, ImportError> {
        let files = self.files(source).await?;
        let dir = self.extract(source, &[&files.install_image]).await?;
        self.importer
            .editions(&dir.path().join(&files.install_image))
            .await
    }

    /// Imports the editions in `choices` as [`Importer::import`] does,
    /// `boot.wim` as the WinPE base `name`, and the boot files under `name`.
    /// An error means that it stored nothing.
    ///
    /// Dropping the call stops the import. What it stored before then stays.
    pub async fn import(
        &self,
        source: &Path,
        name: &str,
        choices: &[Choice],
        now: OffsetDateTime,
    ) -> Result<IsoImport, ImportError> {
        // The extraction takes long, so a wrong request ends before it.
        if name.is_empty() {
            return Err(refuse("name", "the name of an ISO is empty"));
        }
        check_choices(choices)?;
        let files = self.files(source).await?;
        let extracted: Vec<&str> = [&files.install_image]
            .into_iter()
            .chain(&files.boot_wim)
            .chain(files.boot_files.values())
            .map(String::as_str)
            .collect();
        let dir = self.extract(source, &extracted).await?;
        let dir = dir.path();

        // The editions come first, because an error here refuses the import.
        let editions = self
            .importer
            .import(&dir.join(&files.install_image), choices, now)
            .await?;
        let winpe_base = match &files.boot_wim {
            None => Outcome::Refused {
                message: format!("the ISO holds no `{BOOT_WIM}`"),
            },
            Some(boot_wim) => {
                let boot_wim = dir.join(boot_wim);
                match winpe_bases::import(&self.importer, &boot_wim, name, now).await {
                    Ok(base) => Outcome::Imported(base),
                    Err(ImportError::Refused(refusal)) => Outcome::Refused {
                        message: refusal.message,
                    },
                    Err(ImportError::Failed(error)) => failed(name, "WinPE base", &error),
                }
            }
        };
        let boot_files = match self
            .import_boot_files(source, dir, &files.boot_files, name, now)
            .await
        {
            Ok(iso) => {
                info!(name, "stored the boot files of an ISO");
                Outcome::Imported(iso)
            }
            Err(error) => failed(name, "boot files", &error),
        };
        Ok(IsoImport {
            editions,
            winpe_base,
            boot_files,
        })
    }

    /// Finds the files to read in the ISO at `source`.
    async fn files(&self, source: &Path) -> Result<Files, ImportError> {
        check_source(source).await?;
        let entries = seven_zip::list(self.seven_zip, source)
            .await
            .map_err(|error| match error.downcast_ref::<ToolError>() {
                Some(ToolError::Failed { status, .. }) if seven_zip::found_bad_file(*status) => {
                    refuse("path", format!("{error:#}"))
                }
                _ => {
                    ImportError::Failed(error.context("the server could not list the ISO's files"))
                }
            })?;
        let files = Files::find(entries).ok_or_else(|| {
            let [wim, esd] = INSTALL_IMAGES;
            refuse("path", format!("the ISO holds no `{wim}` and no `{esd}`"))
        })?;
        // Many files of a hostile ISO can name the same data, and would fill
        // the server's disk. The limit is twice the ISO's size, because a good
        // ISO can store two equal files once, such as the fonts.
        let iso_size = tokio::fs::metadata(source)
            .await
            .with_context(|| format!("read the size of {}", source.display()))?
            .len();
        if files.size > iso_size.saturating_mul(2) {
            return Err(refuse(
                "path",
                format!(
                    "the ISO has {iso_size} bytes, and the files to extract from it have {}, which is more than twice as many",
                    files.size
                ),
            ));
        }
        Ok(files)
    }

    /// Extracts `files` from the ISO at `source` into a new folder.
    async fn extract(&self, source: &Path, files: &[&str]) -> anyhow::Result<TempFolder> {
        let dir = self.importer.store.temp_folder();
        tokio::fs::create_dir(dir.path())
            .await
            .with_context(|| format!("create {}", dir.path().display()))?;
        seven_zip::extract(self.seven_zip, source, files, dir.path())
            .await
            .context("the server could not extract the ISO's files")?;
        Ok(dir)
    }

    /// Stores `files`, which were extracted to `dir`, and then the ISO's row.
    async fn import_boot_files(
        &self,
        source: &Path,
        dir: &Path,
        files: &BTreeMap<String, String>,
        name: &str,
        now: OffsetDateTime,
    ) -> anyhow::Result<Iso> {
        let mut boot_files = BTreeMap::new();
        for (path, extracted) in files {
            let file = store_file(self.importer.store, &dir.join(extracted))
                .await
                .with_context(|| format!("store the boot file `{path}`"))?;
            boot_files.insert(path.clone(), file);
        }
        let path = source.display().to_string();
        insert(self.importer.pool, name, path, boot_files, now).await
    }
}

/// The outcome of a part of the ISO `name` that failed.
fn failed<T>(name: &str, part: &str, error: &anyhow::Error) -> Outcome<T> {
    let message = format!("{error:#}");
    error!(
        name,
        part,
        error = message,
        "a part of an ISO import failed"
    );
    Outcome::Failed { message }
}

/// Puts a copy of the file at `path` in the store.
async fn store_file(store: &Store, path: &Path) -> anyhow::Result<BootFile> {
    let copy = store.temp_file();
    winpe_bases::copy_data(path, copy.path()).await?;
    let blob = store.put_file(copy, || Ok(())).await?;
    Ok(BootFile {
        sha256: blob.sha256,
        size: blob.size,
    })
}

/// The ISO that a row and a finished import give.
fn iso(
    name: String,
    path: String,
    boot_files: BTreeMap<String, BootFile>,
    imported_at: i64,
) -> Iso {
    let missing_files = BOOT_FILES
        .into_iter()
        .filter(|path| !boot_files.contains_key(*path));
    let missing_fonts = FONT_FOLDERS.into_iter().filter(|folder| {
        !boot_files
            .keys()
            .any(|path| font_folder(path) == Some(*folder))
    });
    Iso {
        missing_boot_files: missing_files.chain(missing_fonts).collect(),
        name,
        path,
        boot_files,
        imported_at,
    }
}

/// Stores the row of an ISO whose boot files the content store holds.
async fn insert(
    pool: &SqlitePool,
    name: &str,
    path: String,
    boot_files: BTreeMap<String, BootFile>,
    now: OffsetDateTime,
) -> anyhow::Result<Iso> {
    let imported_at = now.unix_timestamp();
    sqlx::query(
        "INSERT INTO isos (name, path, boot_files, imported_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT (name) DO UPDATE SET \
         path = excluded.path, boot_files = excluded.boot_files, \
         imported_at = excluded.imported_at",
    )
    .bind(name)
    .bind(&path)
    .bind(serde_json::to_string(&boot_files)?)
    .bind(imported_at)
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store an ISO")?;
    Ok(iso(name.to_owned(), path, boot_files, imported_at))
}

/// Lists the imported ISOs, by name.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<Iso>> {
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT name, path, boot_files, imported_at FROM isos ORDER BY name")
            .fetch_all(pool)
            .await
            .context("list the ISOs")?;
    rows.into_iter()
        .map(|(name, path, boot_files, imported_at)| {
            let boot_files = serde_json::from_str(&boot_files)
                .with_context(|| format!("the stored boot files of the ISO `{name}`"))?;
            Ok(iso(name, path, boot_files, imported_at))
        })
        .collect()
}

//! The driver packages of the one driver folder that the config file names.
//!
//! A scan reads the folder, puts each file of each package in the content
//! store, and replaces the stored packages with the ones it found. The server
//! scans at each start, and when an admin asks for it. The folder stands in
//! for the driver library until the library exists.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use axum::body::Body;
use futures_util::stream;
use serde::Serialize;
use sha2::Digest;
use sqlx::SqlitePool;
use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::content::{Blob, Sha256, Store};
use crate::db;

/// How many bytes of a file a scan reads at a time.
const CHUNK: usize = 64 * 1024;

/// The driver folder. The clones share one lock.
#[derive(Debug, Clone, Default)]
pub struct DriverFolder {
    /// `None` when the config file names no folder.
    dir: Option<PathBuf>,
    /// Held during a scan. Without it, an older scan could replace what a
    /// newer one stored.
    scanning: Arc<Mutex<()>>,
}

/// What the latest scan stored. The paths are relative to the driver folder,
/// split by `/`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Drivers {
    /// Each package, by path.
    pub packages: Vec<DriverPackage>,
    /// Each INF file that the class reader rejected, by path.
    pub rejected: Vec<RejectedInf>,
}

/// A stored driver package.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct DriverPackage {
    /// The package's folder. `.` is the driver folder itself.
    pub path: String,
    /// The device classes of the package's INF files, sorted, once each.
    pub classes: Vec<String>,
}

/// An INF file that the class reader rejected.
#[derive(Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct RejectedInf {
    pub path: String,
    pub reason: String,
}

impl DriverFolder {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            scanning: Arc::default(),
        }
    }

    /// Reads the folder, puts each file of each package in `store`, and
    /// replaces the stored packages and rejected INF files.
    ///
    /// A folder that is missing or holds no package leaves no packages, and
    /// logs a warning. After an error, the packages that an earlier scan
    /// stored stay.
    pub async fn scan(&self, pool: &SqlitePool, store: &Store) -> anyhow::Result<()> {
        let _scanning = self.scanning.lock().await;
        let mut found = match self.dir.clone() {
            Some(dir) => read(dir).await?,
            None => Found::default(),
        };
        for file in found.packages.values_mut().flat_map(|p| &mut p.files) {
            file.blob = keep(store, file)
                .await
                .with_context(|| format!("store the driver file {}", file.source.display()))?;
        }
        replace(pool, &found).await
    }
}

/// What a scan found in the driver folder.
#[derive(Debug, Default)]
struct Found {
    /// The packages, by their folder.
    packages: BTreeMap<String, FoundPackage>,
    rejected: Vec<RejectedInf>,
}

#[derive(Debug, Default)]
struct FoundPackage {
    files: Vec<FoundFile>,
    classes: Vec<String>,
}

#[derive(Debug)]
struct FoundFile {
    /// The path inside the package.
    path: String,
    /// The file on disk.
    source: PathBuf,
    blob: Blob,
}

/// Reads the folder `dir`, and logs what an admin needs to know about it.
async fn read(dir: PathBuf) -> anyhow::Result<Found> {
    let folder = dir.display().to_string();
    if !tokio::fs::try_exists(&dir)
        .await
        .with_context(|| format!("find the driver folder {folder}"))?
    {
        warn!(%folder, "the driver folder does not exist, so there are no driver packages");
        return Ok(Found::default());
    }
    let (found, skipped) = tokio::task::spawn_blocking(move || find(&dir))
        .await
        .context("the driver scan panicked")?
        .with_context(|| format!("scan the driver folder {folder}"))?;
    for path in skipped {
        warn!(path = %path.display(), "the driver scan skipped a link or a special file");
    }
    for RejectedInf { path, reason } in &found.rejected {
        warn!(inf = %path, %reason, "an INF file in the driver folder makes no package");
    }
    if found.packages.is_empty() {
        warn!(%folder, "the driver folder holds no driver package");
    } else {
        info!(%folder, packages = found.packages.len(), "read the driver folder");
    }
    Ok(found)
}

/// Finds the packages in `dir`, hashes their files, and returns them with
/// each link and special file that it skipped.
fn find(dir: &Path) -> anyhow::Result<(Found, Vec<PathBuf>)> {
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    list_files(dir, "", &mut files, &mut skipped)?;

    let mut found = Found::default();
    let mut classes = BTreeMap::new();
    for (path, source) in &files {
        if !is_inf(source) {
            continue;
        }
        let inf = std::fs::read(source).with_context(|| format!("read {}", source.display()))?;
        match deployarr_inf::class(&inf) {
            Ok(class) => {
                classes.insert(path.as_str(), class);
            }
            Err(reason) => found.rejected.push(RejectedInf {
                path: path.clone(),
                reason: reason.to_string(),
            }),
        }
    }
    let inf_folders: BTreeSet<&str> = classes
        .keys()
        .map(|path| path.rsplit_once('/').map_or("", |(folder, _)| folder))
        .collect();

    for (path, source) in &files {
        let Some(folder) = folders_above(path).find(|folder| inf_folders.contains(folder)) else {
            continue;
        };
        let (package, inside) = match folder {
            "" => (".", path.as_str()),
            _ => (folder, &path[folder.len() + 1..]),
        };
        let package = found.packages.entry(package.to_owned()).or_default();
        package.files.push(FoundFile {
            path: inside.to_owned(),
            blob: hash(source).with_context(|| format!("read {}", source.display()))?,
            source: source.clone(),
        });
        // Class names have no case.
        if let Some(class) = classes.get(path.as_str())
            && !package
                .classes
                .iter()
                .any(|known| known.eq_ignore_ascii_case(class))
        {
            package.classes.push(class.clone());
        }
    }
    for package in found.packages.values_mut() {
        package.classes.sort();
    }
    Ok((found, skipped))
}

/// Adds each file below `dir` to `files`, under its path with `prefix` before
/// it, and each link and special file, such as a pipe, to `skipped`. It
/// follows no link, because a link to a folder above it would never end.
fn list_files(
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, PathBuf>,
    skipped: &mut Vec<PathBuf>,
) -> anyhow::Result<()> {
    let context = || format!("list {}", dir.display());
    for entry in std::fs::read_dir(dir).with_context(context)? {
        let entry = entry.with_context(context)?;
        let source = entry.path();
        let name = entry.file_name();
        let name = name
            .to_str()
            .with_context(|| format!("the name of {} is not Unicode", source.display()))?;
        let path = format!("{prefix}{name}");
        let kind = entry.file_type().with_context(context)?;
        if kind.is_dir() {
            list_files(&source, &format!("{path}/"), files, skipped)?;
        } else if kind.is_file() {
            files.insert(path, source);
        } else {
            skipped.push(source);
        }
    }
    Ok(())
}

/// Each folder that holds `path`, from the driver folder, which is empty,
/// down.
fn folders_above(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").chain(path.match_indices('/').map(|(end, _)| &path[..end]))
}

fn is_inf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("inf"))
}

/// The SHA-256 and the size of the file at `path`.
fn hash(path: &Path) -> io::Result<Blob> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut size = 0;
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
        size += read as u64;
    }
    Ok(Blob {
        sha256: Sha256::from_bytes(hasher.finalize().into()),
        size,
    })
}

/// Puts `file` in the store, unless the store already holds its blob, so that
/// a scan of an unchanged folder writes no file. The file can change after it
/// was hashed, so the blob is the one that the store wrote.
async fn keep(store: &Store, file: &FoundFile) -> anyhow::Result<Blob> {
    if tokio::fs::try_exists(store.path(&file.blob.sha256)).await? {
        return Ok(file.blob);
    }
    let source = tokio::fs::File::open(&file.source).await?;
    let chunks = stream::try_unfold(source, |mut source| async move {
        let mut chunk = Vec::with_capacity(CHUNK);
        let read = source.read_buf(&mut chunk).await?;
        Ok::<_, io::Error>((read > 0).then_some((chunk, source)))
    });
    store.put(Body::from_stream(chunks)).await
}

/// Replaces every stored package and rejected INF file in one transaction, so
/// a crash leaves what the earlier scan stored or what this one found. The
/// transaction starts with a write, so it waits for the write lock there.
async fn replace(pool: &SqlitePool, found: &Found) -> anyhow::Result<()> {
    write_rows(pool, found)
        .await
        .map_err(db::write_error)
        .context("store the driver packages")
}

async fn write_rows(pool: &SqlitePool, found: &Found) -> sqlx::Result<()> {
    let mut write = pool.begin().await?;
    // The files of a package go with it.
    sqlx::query("DELETE FROM driver_packages")
        .execute(&mut *write)
        .await?;
    sqlx::query("DELETE FROM driver_rejected_infs")
        .execute(&mut *write)
        .await?;
    for (path, package) in &found.packages {
        sqlx::query("INSERT INTO driver_packages (path, classes) VALUES (?, ?)")
            .bind(path)
            .bind(serde_json::json!(package.classes).to_string())
            .execute(&mut *write)
            .await?;
        for file in &package.files {
            sqlx::query(
                "INSERT INTO driver_package_files (package, path, sha256, size) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(path)
            .bind(&file.path)
            .bind(file.blob.sha256.to_string())
            .bind(file.blob.size as i64)
            .execute(&mut *write)
            .await?;
        }
    }
    for RejectedInf { path, reason } in &found.rejected {
        sqlx::query("INSERT INTO driver_rejected_infs (path, reason) VALUES (?, ?)")
            .bind(path)
            .bind(reason)
            .execute(&mut *write)
            .await?;
    }
    write.commit().await
}

/// The packages and the rejected INF files that the latest scan stored.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Drivers> {
    let context = "list the driver packages";
    // One read transaction, so both lists come from the same scan.
    let mut read = pool.begin().await.context(context)?;
    let packages: Vec<(String, String)> =
        sqlx::query_as("SELECT path, classes FROM driver_packages ORDER BY path")
            .fetch_all(&mut *read)
            .await
            .context(context)?;
    let rejected = sqlx::query_as("SELECT path, reason FROM driver_rejected_infs ORDER BY path")
        .fetch_all(&mut *read)
        .await
        .context(context)?;
    read.commit().await.context(context)?;
    let packages = packages
        .into_iter()
        .map(|(path, classes)| {
            Ok(DriverPackage {
                classes: serde_json::from_str(&classes)
                    .with_context(|| format!("the stored classes of the driver package {path}"))?,
                path,
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(Drivers { packages, rejected })
}

#[cfg(test)]
mod tests;

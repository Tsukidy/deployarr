//! The driver packages of the one driver folder that the config file names.
//!
//! A scan reads the folder, puts each file of each package in the content
//! store, and replaces the stored packages with the ones it found. The server
//! scans at each start, and when an admin asks for it. The folder stands in
//! for the driver library until the library exists.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use axum::body::Body;
use deployarr_core::agent_api::DriverPackageName;
use deployarr_core::relative_path::{RelativePath, case_key};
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
    /// logs a warning. The scan leaves out a package with a path that is not
    /// safe on Windows, and logs a warning too. After an error, the packages
    /// that an earlier scan stored stay. Dropping the call stops the scan, and
    /// they stay then too.
    pub async fn scan(&self, pool: &SqlitePool, store: &Store) -> anyhow::Result<()> {
        let _scanning = self.scanning.lock().await;
        let found = match self.dir.clone() {
            Some(dir) => read(dir).await?,
            None => Found::default(),
        };
        let mut blobs = Vec::with_capacity(found.files.len());
        for FoundFile { source, .. } in &found.files {
            let blob = keep(store, source)
                .await
                .with_context(|| format!("store the driver file {}", source.display()))?;
            blobs.push(blob);
        }
        replace(pool, &found, &blobs).await
    }
}

/// What a scan found in the driver folder.
#[derive(Debug, Default)]
struct Found {
    /// The classes of each package, by its folder.
    packages: BTreeMap<String, Vec<String>>,
    /// Each file of each package.
    files: Vec<FoundFile>,
    rejected: Vec<RejectedInf>,
}

#[derive(Debug)]
struct FoundFile {
    /// The package's folder.
    package: String,
    /// The path inside the package.
    path: String,
    /// The file on disk.
    source: PathBuf,
}

/// A path that makes the scan leave out its package.
#[derive(Debug)]
struct UnsafePath {
    /// The package's folder.
    package: String,
    /// The package's folder, or the path of a file inside the package.
    path: String,
    reason: String,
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
    let scan = move || {
        let (mut found, skipped) = find(&dir)?;
        let unsafe_paths = leave_out_unsafe(&mut found);
        anyhow::Ok((found, skipped, unsafe_paths))
    };
    let (found, skipped, unsafe_paths) = tokio::task::spawn_blocking(scan)
        .await
        .context("the driver scan panicked")?
        .with_context(|| format!("scan the driver folder {folder}"))?;
    for path in skipped {
        warn!(path = %path.display(), "the driver scan skipped a link or a special file");
    }
    for UnsafePath {
        package,
        path,
        reason,
    } in unsafe_paths
    {
        // The debug form escapes a line break in a name.
        warn!(?package, ?path, %reason, "the driver scan left out a package with an unsafe path");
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

/// Finds the packages in `dir`, and returns them with each link and special
/// file that it skipped. It reads only the INF files, because nothing can
/// stop it before it ends.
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
        found.files.push(FoundFile {
            package: package.to_owned(),
            path: inside.to_owned(),
            source: source.clone(),
        });
        let known = found.packages.entry(package.to_owned()).or_default();
        // Class names have no case.
        if let Some(class) = classes.get(path.as_str())
            && !known.iter().any(|known| known.eq_ignore_ascii_case(class))
        {
            known.push(class.clone());
        }
    }
    for classes in found.packages.values_mut() {
        classes.sort();
    }
    Ok((found, skipped))
}

/// Removes each package that Windows cannot write safely, and returns the
/// paths that are why.
fn leave_out_unsafe(found: &mut Found) -> Vec<UnsafePath> {
    let unsafe_paths = unsafe_paths(found);
    let left_out: BTreeSet<&str> = unsafe_paths
        .iter()
        .map(|unsafe_path| unsafe_path.package.as_str())
        .collect();
    found
        .packages
        .retain(|package, _| !left_out.contains(package.as_str()));
    found
        .files
        .retain(|file| !left_out.contains(file.package.as_str()));
    unsafe_paths
}

/// Each path of a package or of its files that Windows does not allow, or that
/// clashes with another one there because the two differ only in case.
fn unsafe_paths(found: &Found) -> Vec<UnsafePath> {
    let mut unsafe_paths = Vec::new();
    let mut add = |package: &str, path: &str, reason: String| {
        unsafe_paths.push(UnsafePath {
            package: package.to_owned(),
            path: path.to_owned(),
            reason,
        });
    };

    let mut same_names: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for package in found.packages.keys() {
        same_names
            .entry(case_key(package))
            .or_default()
            .push(package);
    }
    for names in same_names.values() {
        for package in names {
            if let Err(error) = package.parse::<DriverPackageName>() {
                add(package, package, error.to_string());
            }
            if let Some(other) = names.iter().find(|other| *other != package) {
                let reason = format!("it differs only in case from the package {other:?}");
                add(package, package, reason);
            }
        }
    }

    // The folders and the files of each package, by their key.
    let mut folders = BTreeMap::new();
    for FoundFile { package, path, .. } in &found.files {
        for folder in folders_above(path).skip(1) {
            folders.insert((package, case_key(folder)), folder);
        }
    }
    let mut files = BTreeMap::new();
    for FoundFile { package, path, .. } in &found.files {
        if let Err(error) = path.parse::<RelativePath>() {
            add(package, path, error.to_string());
        }
        let key = (package, case_key(path));
        if let Some(folder) = folders.get(&key) {
            let reason = format!("it differs only in case from the folder {folder:?}");
            add(package, path, reason);
        }
        if let Some(other) = files.insert(key, path) {
            let reason = format!("it differs only in case from the file {other:?}");
            add(package, path, reason);
        }
    }
    unsafe_paths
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

/// The SHA-256 and the size of the file at `path`. It reads one chunk at a
/// time, so that a stop of the server does not wait for a large file.
async fn hash(path: &Path) -> io::Result<Blob> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = sha2::Sha256::new();
    let mut size = 0;
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = file.read(&mut chunk).await?;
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

/// Puts the file at `source` in the store, unless the store already holds its
/// blob, so that a scan of an unchanged folder writes no file. The file can
/// change after it was hashed, so the blob is the one that the store wrote.
async fn keep(store: &Store, source: &Path) -> anyhow::Result<Blob> {
    let blob = hash(source).await?;
    if tokio::fs::try_exists(store.path(&blob.sha256)).await? {
        return Ok(blob);
    }
    let source = tokio::fs::File::open(source).await?;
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
/// `blobs` holds the blob of each of `found.files`, in the same order.
async fn replace(pool: &SqlitePool, found: &Found, blobs: &[Blob]) -> anyhow::Result<()> {
    write_rows(pool, found, blobs)
        .await
        .map_err(db::write_error)
        .context("store the driver packages")
}

async fn write_rows(pool: &SqlitePool, found: &Found, blobs: &[Blob]) -> sqlx::Result<()> {
    let mut write = pool.begin().await?;
    // The files of a package go with it.
    sqlx::query("DELETE FROM driver_packages")
        .execute(&mut *write)
        .await?;
    sqlx::query("DELETE FROM driver_rejected_infs")
        .execute(&mut *write)
        .await?;
    for (path, classes) in &found.packages {
        sqlx::query("INSERT INTO driver_packages (path, classes) VALUES (?, ?)")
            .bind(path)
            .bind(serde_json::json!(classes).to_string())
            .execute(&mut *write)
            .await?;
    }
    for (file, blob) in found.files.iter().zip(blobs) {
        sqlx::query(
            "INSERT INTO driver_package_files (package, path, sha256, size) VALUES (?, ?, ?, ?)",
        )
        .bind(&file.package)
        .bind(&file.path)
        .bind(blob.sha256.to_string())
        .bind(blob.size as i64)
        .execute(&mut *write)
        .await?;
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

/// A file of a stored driver package.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DriverFile {
    /// The package's folder, as in [`DriverPackage::path`].
    pub(crate) package: String,
    /// The path inside the package, split by `/`.
    pub(crate) path: String,
    pub(crate) sha256: Sha256,
}

/// Each file of each stored package that holds an INF of one of `classes`.
/// Class names have no case.
pub(crate) async fn files_of_classes(
    pool: &SqlitePool,
    classes: &[&str],
) -> anyhow::Result<Vec<DriverFile>> {
    // One statement, so the classes and the files come from the same scan.
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT f.package, p.classes, f.path, f.sha256 FROM driver_package_files f \
         JOIN driver_packages p ON p.path = f.package ORDER BY f.package, f.path",
    )
    .fetch_all(pool)
    .await
    .context("list the files of the driver packages")?;
    let mut files = Vec::new();
    for (package, held, path, sha256) in rows {
        let held: Vec<String> = serde_json::from_str(&held)
            .with_context(|| format!("the stored classes of the driver package {package}"))?;
        if held
            .iter()
            .any(|held| classes.iter().any(|class| class.eq_ignore_ascii_case(held)))
        {
            files.push(DriverFile {
                sha256: sha256.parse().with_context(|| {
                    format!("the stored SHA-256 of `{path}` in the driver package {package}")
                })?,
                package,
                path,
            });
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests;

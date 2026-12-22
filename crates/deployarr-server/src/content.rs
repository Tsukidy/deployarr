//! The content store and the content library.
//!
//! The store keeps each file once, under its SHA-256, in `content/blobs/` in
//! the data folder. An upload writes a temporary file in `content/tmp/`,
//! flushes it, and renames it to its hash, so a crash leaves no partial blob.
//!
//! The library names the blobs. An admin uploads a file under a name, and
//! the library maps the name to the blob's SHA-256 and size. A `ContentRef`
//! in a task sequence is such a name. [`manifest`] turns the `ContentRef`s
//! of a program into hashes when a deployment is planned.

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use axum::body::Body;
use deployarr_core::action::{BuiltinAction, ContentRef};
use deployarr_core::program::{Instr, Program};
use http_body_util::BodyExt;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Digest;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::io::AsyncWriteExt;

use crate::pki::sync_dir;

/// The folder under the data folder that holds the content store.
pub const DIR: &str = "content";
const BLOBS: &str = "blobs";
const TMP: &str = "tmp";

/// A SHA-256 hash. It is written as 64 lowercase hex digits, the name of
/// its blob in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    /// The hash of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(sha2::Sha256::digest(bytes).into())
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// Text that is not 64 lowercase hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sha256Error;

impl fmt::Display for Sha256Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a SHA-256 is 64 lowercase hex digits")
    }
}

impl std::error::Error for Sha256Error {}

impl FromStr for Sha256 {
    type Err = Sha256Error;

    /// Accepts lowercase hex digits only, so each blob has one name.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return Err(Sha256Error);
        }
        let digit = |c: u8| match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            _ => Err(Sha256Error),
        };
        let mut hash = [0; 32];
        for (byte, [high, low]) in hash.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = digit(*high)? << 4 | digit(*low)?;
        }
        Ok(Self(hash))
    }
}

impl Serialize for Sha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A blob in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blob {
    pub sha256: Sha256,
    /// The size in bytes.
    pub size: u64,
}

/// The content store in a data folder.
#[derive(Debug, Clone)]
pub struct Store {
    blobs: PathBuf,
    tmp: PathBuf,
}

impl Store {
    /// Opens the store in `data_dir`, and creates its folders if they are
    /// missing. Deletes each temporary file that a crash during an upload
    /// left, so call it before the server takes uploads.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.join(DIR);
        let blobs = root.join(BLOBS);
        let tmp = root.join(TMP);
        std::fs::create_dir_all(&blobs)?;
        if tmp.try_exists()? {
            std::fs::remove_dir_all(&tmp)?;
        }
        std::fs::create_dir(&tmp)?;
        sync_dir(&root)?;
        Ok(Self { blobs, tmp })
    }

    /// The path of the blob with `sha256`, whether or not the store holds
    /// it.
    pub fn path(&self, sha256: &Sha256) -> PathBuf {
        self.blobs.join(sha256.to_string())
    }

    /// Writes `body` to the store, and returns its hash and size. When the
    /// store already holds the same bytes, it keeps the one blob.
    pub async fn put(&self, body: Body) -> anyhow::Result<Blob> {
        self.put_with(body, || Ok(())).await
    }

    /// [`Store::put`] with a checkpoint between the write and the rename.
    /// A test makes it fail to stop the upload there, as a crash would.
    async fn put_with(
        &self,
        body: Body,
        checkpoint: impl FnMut() -> io::Result<()>,
    ) -> anyhow::Result<Blob> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temp = self.tmp.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let result = match write_temp(&temp, body).await {
            Ok(blob) => self.commit(&temp, blob, checkpoint).await,
            Err(error) => Err(error),
        };
        if result.is_err() {
            // The next open deletes it if this fails.
            let _ = tokio::fs::remove_file(&temp).await;
        }
        result
    }

    /// Renames the whole temporary file `temp` to its hash.
    async fn commit(
        &self,
        temp: &Path,
        blob: Blob,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> anyhow::Result<Blob> {
        checkpoint()?;
        let target = self.path(&blob.sha256);
        if !target.try_exists()? {
            match tokio::fs::rename(temp, &target).await {
                Ok(()) => {
                    sync_dir(&self.blobs)?;
                    return Ok(blob);
                }
                // Another upload of the same bytes renamed its file into
                // place first. On Windows a rename over a blob that a
                // download holds open fails.
                Err(_) if target.try_exists()? => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("store the blob {}", blob.sha256));
                }
            }
        }
        tokio::fs::remove_file(temp)
            .await
            .context("delete the temporary file of a blob that the store holds")?;
        Ok(blob)
    }
}

/// Writes `body` to the new file `temp`, flushes it to disk, and returns
/// its hash and size.
async fn write_temp(temp: &Path, mut body: Body) -> anyhow::Result<Blob> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .await
        .with_context(|| format!("create {}", temp.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut size: u64 = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.context("read the upload")?;
        if let Ok(data) = frame.into_data() {
            hasher.update(&data);
            size += data.len() as u64;
            file.write_all(&data)
                .await
                .with_context(|| format!("write {}", temp.display()))?;
        }
    }
    file.flush().await?;
    file.sync_all()
        .await
        .with_context(|| format!("flush {}", temp.display()))?;
    Ok(Blob {
        sha256: Sha256(hasher.finalize().into()),
        size,
    })
}

/// Writes `body` to the store and names it `name` in the library. A name
/// that the library holds then names the new blob. The old blob stays.
pub async fn upload(
    pool: &SqlitePool,
    store: &Store,
    name: &ContentRef,
    body: Body,
    uploaded_at: OffsetDateTime,
) -> anyhow::Result<Blob> {
    let blob = store.put(body).await?;
    let size = i64::try_from(blob.size).context("the size of the upload")?;
    sqlx::query(
        "INSERT INTO content_library (name, sha256, size, uploaded_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT (name) DO UPDATE SET \
         sha256 = excluded.sha256, size = excluded.size, uploaded_at = excluded.uploaded_at",
    )
    .bind(name.as_str())
    .bind(blob.sha256.to_string())
    .bind(size)
    .bind(uploaded_at.unix_timestamp())
    .execute(pool)
    .await
    .context("name a file in the content library")?;
    Ok(blob)
}

/// One file of a deployment's content: the `ContentRef` that a step names,
/// and the blob that the library mapped it to when the deployment was
/// planned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestEntry {
    pub content: ContentRef,
    pub sha256: Sha256,
    pub size: u64,
}

/// Why [`manifest`] failed.
#[derive(Debug)]
pub enum ManifestError {
    /// The library holds no file under the name.
    Unknown(ContentRef),
    /// The library could not be read.
    Library(anyhow::Error),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(content) => write!(
                f,
                "the content library holds no file named `{content}`, which a step names"
            ),
            Self::Library(error) => write!(f, "read the content library: {error:#}"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Turns each `ContentRef` that `program` names into the hash and size of
/// the blob that the library maps it to now. The entries come in the order
/// that the program first names each one, once each.
pub async fn manifest(
    pool: &SqlitePool,
    program: &Program,
) -> Result<Vec<ManifestEntry>, ManifestError> {
    let library = |error| ManifestError::Library(anyhow::Error::from(error));
    // One read transaction, so an upload during the call cannot give two
    // entries from different states of the library.
    let mut read = pool.begin().await.map_err(library)?;
    let mut entries = Vec::new();
    for content in content_refs(program) {
        let row: Option<(String, i64)> =
            sqlx::query_as("SELECT sha256, size FROM content_library WHERE name = ?")
                .bind(content.as_str())
                .fetch_optional(&mut *read)
                .await
                .map_err(library)?;
        let Some((sha256, size)) = row else {
            return Err(ManifestError::Unknown(content.clone()));
        };
        let stored = |what: &str| {
            ManifestError::Library(anyhow::anyhow!(
                "the stored {what} of `{content}` is not valid"
            ))
        };
        entries.push(ManifestEntry {
            content: content.clone(),
            sha256: sha256.parse().map_err(|_| stored("SHA-256"))?,
            size: u64::try_from(size).map_err(|_| stored("size"))?,
        });
    }
    read.commit().await.map_err(library)?;
    Ok(entries)
}

/// Each `ContentRef` that a step of `program` names, once each, in the order
/// that the program first names it.
fn content_refs(program: &Program) -> Vec<&ContentRef> {
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for instr in program.instrs() {
        let Instr::Exec { action, .. } = instr else {
            continue;
        };
        let (script, files) = match action {
            BuiltinAction::RunCommand { files, .. } => (None, Some(files)),
            BuiltinAction::RunPowerShell { script, files, .. } => (Some(script), Some(files)),
            // Each action is named, so an action that gains a `ContentRef`
            // fails to build here until this match reads it.
            BuiltinAction::SetVariable { .. }
            | BuiltinAction::Restart { .. }
            | BuiltinAction::PartitionDisk { .. }
            | BuiltinAction::ApplyOsImage { .. }
            | BuiltinAction::ApplyDrivers { .. }
            | BuiltinAction::ApplyUnattend { .. }
            | BuiltinAction::InstallApplications { .. }
            | BuiltinAction::InstallUpdates { .. }
            | BuiltinAction::VerifyDrivers { .. }
            | BuiltinAction::EnableBitLocker { .. }
            | BuiltinAction::SuspendBitLocker { .. }
            | BuiltinAction::CheckReadiness { .. }
            | BuiltinAction::ActivateWindows { .. }
            | BuiltinAction::ServerCall { .. }
            | BuiltinAction::AddProvisioningPackage { .. } => (None, None),
        };
        let files = files.into_iter().flatten().map(|file| &file.content);
        for content in script.into_iter().chain(files) {
            if seen.insert(content) {
                refs.push(content);
            }
        }
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::testing::TestDir;
    use deployarr_core::action::ReadinessDefaults;
    use deployarr_core::image::Images;
    use deployarr_core::plan::{Expansions, plan};
    use deployarr_core::sequence::AuthoredSequence;

    /// The SHA-256 of `abc`, from FIPS 180-2, appendix B.1.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    const M1_SAMPLE: &str = include_str!("../../../tools/lab/m1/sequence.json");
    const M1_SCRIPT: &[u8] = include_bytes!("../../../tools/lab/m1/content/append.ps1");

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn program(document: &str) -> Program {
        let sequence = AuthoredSequence::from_json(document).unwrap();
        plan(
            &sequence,
            &Expansions::new(),
            &Images::new(),
            &ReadinessDefaults::default(),
        )
        .unwrap()
    }

    fn name(text: &str) -> ContentRef {
        text.parse().unwrap()
    }

    #[test]
    fn a_sha256_reads_and_writes_as_64_lowercase_hex_digits() {
        let hash = Sha256::of(b"abc");
        assert_eq!(hash.to_string(), ABC);
        assert_eq!(ABC.parse::<Sha256>(), Ok(hash));
        assert_eq!(serde_json::to_string(&hash).unwrap(), format!("\"{ABC}\""));
        for bad in [
            &ABC.to_uppercase(),
            &ABC[1..],
            &format!("{ABC}0"),
            &ABC.replace('a', "g"),
            "",
        ] {
            assert_eq!(bad.parse::<Sha256>(), Err(Sha256Error), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_store_writes_a_file_under_its_sha256() {
        let dir = TestDir::create("content-put");
        let store = Store::open(dir.path()).unwrap();

        let blob = store.put(Body::from("abc")).await.unwrap();

        assert_eq!(blob.sha256.to_string(), ABC);
        assert_eq!(blob.size, 3);
        let blobs = dir.path().join("content/blobs");
        assert_eq!(files_in(&blobs), [ABC]);
        assert_eq!(std::fs::read(blobs.join(ABC)).unwrap(), b"abc");
        assert_eq!(files_in(&dir.path().join("content/tmp")), [] as [&str; 0]);
    }

    #[tokio::test]
    async fn two_uploads_of_the_same_bytes_keep_one_blob() {
        let dir = TestDir::create("content-same");
        let store = Store::open(dir.path()).unwrap();

        let first = store.put(Body::from("abc")).await.unwrap();
        let second = store.put(Body::from("abc")).await.unwrap();
        let other = store.put(Body::from("abd")).await.unwrap();

        assert_eq!(first, second);
        assert_ne!(first.sha256, other.sha256);
        let mut expected = vec![ABC.to_owned(), other.sha256.to_string()];
        expected.sort();
        assert_eq!(files_in(&dir.path().join("content/blobs")), expected);
        assert_eq!(files_in(&dir.path().join("content/tmp")), [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_crash_between_the_write_and_the_rename_leaves_no_blob() {
        let dir = TestDir::create("content-crash");
        let store = Store::open(dir.path()).unwrap();
        let tmp = dir.path().join("content/tmp");

        let mut wrote = false;
        let crashed = store
            .put_with(Body::from("abc"), || {
                // The whole file is in the temporary folder, under another
                // name than the hash.
                assert_eq!(files_in(&tmp).len(), 1);
                assert_eq!(std::fs::read(tmp.join(&files_in(&tmp)[0])).unwrap(), b"abc");
                wrote = true;
                Err(io::Error::other("crash"))
            })
            .await;

        assert!(wrote);
        assert!(crashed.is_err());
        let path = store.path(&ABC.parse().unwrap());
        assert!(!path.exists());
        // A crash that stops the process leaves the temporary file. The next
        // open deletes it.
        std::fs::write(tmp.join("1-0"), b"ab").unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(files_in(&tmp), [] as [&str; 0]);
        assert!(!path.exists());

        let blob = store.put(Body::from("abc")).await.unwrap();

        assert_eq!(blob.sha256.to_string(), ABC);
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    }

    #[tokio::test]
    async fn the_manifest_maps_each_content_ref_of_the_m1_sample_to_its_hash() {
        let dir = TestDir::create("content-manifest");
        let pool = db::open(dir.path()).await.unwrap();
        let store = Store::open(dir.path()).unwrap();
        let program = program(M1_SAMPLE);

        let error = manifest(&pool, &program).await.unwrap_err();
        assert!(
            matches!(&error, ManifestError::Unknown(content) if content.as_str() == "append.ps1"),
            "{error}"
        );
        assert!(error.to_string().contains("`append.ps1`"), "{error}");

        let now = OffsetDateTime::now_utc();
        let blob = upload(
            &pool,
            &store,
            &name("append.ps1"),
            Body::from(M1_SCRIPT),
            now,
        )
        .await
        .unwrap();
        // The sample's two `run_powershell` steps name the same script, so the
        // manifest holds it once.
        assert_eq!(
            manifest(&pool, &program).await.unwrap(),
            [ManifestEntry {
                content: name("append.ps1"),
                sha256: Sha256::of(M1_SCRIPT),
                size: M1_SCRIPT.len() as u64,
            }]
        );
        assert_eq!(blob.sha256, Sha256::of(M1_SCRIPT));
        pool.close().await;
    }

    #[tokio::test]
    async fn the_manifest_reads_scripts_and_step_files_and_follows_the_latest_upload() {
        let dir = TestDir::create("content-manifest-files");
        let pool = db::open(dir.path()).await.unwrap();
        let store = Store::open(dir.path()).unwrap();
        let step = |id: u32, action: &str| {
            format!(
                r#"{{ "step": {{
                    "meta": {{ "id": "00000000-0000-4000-8000-00000000000{id}", "name": "Step {id}", "enabled": true, "continue_on_error": false }},
                    "run_in": "full_os",
                    "action": {action}
                }} }}"#
            )
        };
        let document = format!(
            r#"{{
                "schema_version": 1, "id": "FILES", "version": 1, "name": "Files", "default_vars": [],
                "root": {{
                    "meta": {{ "id": "00000000-0000-4000-8000-000000000001", "name": "Files", "enabled": true, "continue_on_error": false }},
                    "children": [{}, {}]
                }}
            }}"#,
            step(
                2,
                r#"{ "run_command": { "command": "cmd.exe /c type %_StepDir%\\a.txt", "working_dir": null,
                    "files": [{ "name": "a.txt", "content": "data/a.txt" }, { "name": "b.ps1", "content": "b.ps1" }] } }"#
            ),
            step(
                3,
                r#"{ "run_powershell": { "script": "b.ps1", "args": [],
                    "files": [{ "name": "c.txt", "content": "c.txt" }] } }"#
            ),
        );
        let program = program(&document);
        let now = OffsetDateTime::now_utc();
        for (file, bytes) in [("data/a.txt", "a"), ("b.ps1", "b"), ("c.txt", "c")] {
            upload(&pool, &store, &name(file), Body::from(bytes), now)
                .await
                .unwrap();
        }
        upload(&pool, &store, &name("b.ps1"), Body::from("b2"), now)
            .await
            .unwrap();

        let entries = manifest(&pool, &program).await.unwrap();

        let found: Vec<(&str, Sha256, u64)> = entries
            .iter()
            .map(|entry| (entry.content.as_str(), entry.sha256, entry.size))
            .collect();
        assert_eq!(
            found,
            [
                ("data/a.txt", Sha256::of(b"a"), 1),
                ("b.ps1", Sha256::of(b"b2"), 2),
                ("c.txt", Sha256::of(b"c"), 1),
            ]
        );
        // The blob that `b.ps1` named before stays in the store.
        assert!(store.path(&Sha256::of(b"b")).exists());
        pool.close().await;
    }
}

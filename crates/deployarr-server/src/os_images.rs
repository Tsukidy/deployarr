//! The OS images: the editions that an admin imports from a WIM or ESD file.
//!
//! The admin names a file on the server host by its path. `wimlib-imagex`
//! reads the file's XML, exports each chosen edition into its own WIM, and
//! verifies that WIM's data. The import also reads the size of `winre.wim`,
//! which gives the size of the Recovery partition. The content store then
//! keeps the WIM. The `os_images` table maps the name that the admin gives an
//! edition to its blob and its facts. An [`OsImageRef`] in a task sequence is
//! such a name.
//!
//! An import writes the blob before the row, so a crash leaves no row
//! without its blob. The import can then run again.

pub(crate) mod routes;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use deployarr_core::action::OsImageRef;
use deployarr_core::agent_api::Sha256;
use deployarr_core::image::{
    self, ImageFacts, ImageRefusal, ImageSet, ImageValues, Images, InstallationType,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tracing::{error, info};

use crate::content::{Blob, Store};
use crate::db;
use crate::pre_staged::Refusal;
use crate::tool::{ToolError, wimlib};

/// How long `wimlib-imagex info` may run. It reads only the file's header
/// and XML.
const INFO_LIMIT: Duration = Duration::from_secs(2 * 60);

/// How long the export of one edition may run. An export from an ESD file
/// compresses the whole edition again, which takes long on a slow host. The
/// limit only stops a tool that hangs.
pub(crate) const EXPORT_LIMIT: Duration = Duration::from_secs(4 * 60 * 60);

/// Where Windows keeps its recovery image.
const WINRE: &str = "/Windows/System32/Recovery/winre.wim";

/// What a Recovery partition holds beside `winre.wim`: the 250 MB of free
/// space that Windows needs to service it.
const RECOVERY_FREE_SPACE: u64 = 250 * 1024 * 1024;

/// What an import and a list of a file's editions use.
#[derive(Debug, Clone, Copy)]
pub struct Importer<'a> {
    pub pool: &'a SqlitePool,
    pub store: &'a Store,
    /// The `wimlib-imagex` program.
    pub wimlib_imagex: &'a Path,
}

/// One edition of a WIM or ESD file, with the values that the file's XML
/// gives, as the XML writes them. A value that the XML lacks is `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceEdition {
    /// The number that an import names the edition by. It counts from 1.
    pub index: u32,
    pub name: Option<String>,
    pub edition_id: Option<String>,
    pub installation_type: Option<String>,
    pub build: Option<String>,
    /// `ARCH`, such as `9` for x64.
    pub arch: Option<String>,
    /// Why the server does not import the edition, or `null` when it does.
    pub refusal: Option<String>,
}

/// One edition to import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// The edition's number in the file.
    pub index: u32,
    /// The name that the server stores the image under.
    pub name: OsImageRef,
}

/// What an import did with one chosen edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Imported {
    pub index: u32,
    pub name: OsImageRef,
    pub result: Outcome,
}

/// What became of a part of an import: an edition, or one of the other parts of
/// an [ISO](crate::isos).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome<T = OsImage> {
    /// The server stored the image.
    Imported(T),
    /// The edition is outside the installed set. The message is an
    /// [`ImageRefusal`]'s.
    Refused { message: String },
    /// The export, the check of the exported data, or the write of the image
    /// failed, and the server stored no row for it. The message holds the
    /// tool's output when the tool failed.
    Failed { message: String },
}

/// A stored image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OsImage {
    pub name: OsImageRef,
    /// `null` when the image has no edition ID. Such an image counts as
    /// Home.
    pub edition_id: Option<String>,
    pub installation_type: InstallationType,
    pub build: u32,
    /// The blob in the content store: a WIM that holds this edition alone.
    pub sha256: Sha256,
    /// The size of that WIM in bytes.
    pub size: u64,
    /// The size in bytes of the Recovery partition that the image needs, or
    /// `null` when the image has no `winre.wim` and so needs none.
    pub recovery_partition_size: Option<u64>,
    /// In seconds since the Unix epoch.
    pub imported_at: i64,
}

/// Why the server did not read or import a file at all.
#[derive(Debug)]
pub enum ImportError {
    /// What the admin sent is wrong, such as a path to no image file. Its
    /// `path` names the field of the request.
    Refused(Refusal),
    /// `wimlib-imagex` did not run or did not reach its end, or the server
    /// failed.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for ImportError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

pub(crate) fn refuse(path: impl Into<String>, message: impl Into<String>) -> ImportError {
    ImportError::Refused(Refusal {
        path: path.into(),
        message: message.into(),
    })
}

/// One `IMAGE` element of a file's XML.
#[derive(Debug)]
pub(crate) struct SourceImage {
    pub(crate) index: u32,
    name: Option<String>,
    arch: Option<String>,
    major: Option<String>,
    minor: Option<String>,
    build: Option<String>,
    installation_type: Option<String>,
    edition_id: Option<String>,
}

impl SourceImage {
    /// Whether the server imports the edition.
    fn check(&self) -> Result<image::Edition, ImageRefusal> {
        self.classify()?.into_edition()
    }

    /// The set that the image belongs to.
    pub(crate) fn classify(&self) -> Result<ImageSet, ImageRefusal> {
        ImageValues {
            arch: self.arch.as_deref(),
            major: self.major.as_deref(),
            minor: self.minor.as_deref(),
            build: self.build.as_deref(),
            installation_type: self.installation_type.as_deref(),
            edition_id: self.edition_id.as_deref(),
        }
        .classify()
    }
}

impl From<SourceImage> for SourceEdition {
    fn from(image: SourceImage) -> Self {
        Self {
            refusal: image.check().err().map(|refusal| refusal.to_string()),
            index: image.index,
            name: image.name,
            edition_id: image.edition_id,
            installation_type: image.installation_type,
            build: image.build,
            arch: image.arch,
        }
    }
}

impl Importer<'_> {
    /// Lists the editions of the WIM or ESD file at `source`, in the file's
    /// order.
    pub async fn editions(&self, source: &Path) -> Result<Vec<SourceEdition>, ImportError> {
        let images = self.read(source).await?;
        Ok(images.into_iter().map(Into::into).collect())
    }

    /// Imports each edition in `choices` from the WIM or ESD file at
    /// `source`, one after the other, and says what became of each one. An
    /// edition that is refused or that fails does not stop the others. A
    /// name that the server holds then names the new image, and the old
    /// blob stays.
    ///
    /// Dropping the call stops the import. Each image that it stored before
    /// then stays.
    pub async fn import(
        &self,
        source: &Path,
        choices: &[Choice],
        now: OffsetDateTime,
    ) -> Result<Vec<Imported>, ImportError> {
        self.import_with(source, choices, now, &mut || {}).await
    }

    /// [`Importer::import`] with a checkpoint at each point where a crash
    /// could stop it. A test makes one panic.
    async fn import_with(
        &self,
        source: &Path,
        choices: &[Choice],
        now: OffsetDateTime,
        checkpoint: &mut (dyn FnMut() + Send),
    ) -> Result<Vec<Imported>, ImportError> {
        check_choices(choices)?;
        let images = self.read(source).await?;
        let mut chosen = Vec::with_capacity(choices.len());
        for (at, choice) in choices.iter().enumerate() {
            let image = images
                .iter()
                .find(|image| image.index == choice.index)
                .ok_or_else(|| {
                    refuse(
                        format!("editions[{at}].index"),
                        format!("the file holds no edition {}", choice.index),
                    )
                })?;
            chosen.push((choice, image));
        }

        let mut done = Vec::with_capacity(chosen.len());
        for (choice, image) in chosen {
            let result = match image.check() {
                Err(refusal) => Outcome::Refused {
                    message: refusal.to_string(),
                },
                Ok(edition) => match self
                    .import_edition(source, choice, edition, now, checkpoint)
                    .await
                {
                    Ok(image) => {
                        info!(name = %image.name, sha256 = %image.sha256, "imported an OS image");
                        Outcome::Imported(image)
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        error!(name = %choice.name, error = message, "an OS image import failed");
                        Outcome::Failed { message }
                    }
                },
            };
            done.push(Imported {
                index: choice.index,
                name: choice.name.clone(),
                result,
            });
        }
        Ok(done)
    }

    /// Exports one edition, verifies the exported data, moves it into the
    /// content store, and then stores its row.
    async fn import_edition(
        &self,
        source: &Path,
        choice: &Choice,
        edition: image::Edition,
        now: OffsetDateTime,
        checkpoint: &mut (dyn FnMut() + Send),
    ) -> anyhow::Result<OsImage> {
        checkpoint();
        let exported = self.store.temp_file();
        // The WIM is LZX, whatever the source is, so an edition of a solid
        // LZMS ESD becomes an ordinary WIM.
        wimlib::run(
            self.wimlib_imagex,
            &[
                "export".as_ref(),
                source.as_ref(),
                choice.index.to_string().as_ref(),
                exported.path().as_ref(),
                "--compress=LZX".as_ref(),
            ],
            EXPORT_LIMIT,
        )
        .await
        .with_context(|| format!("export edition {}", choice.index))?;
        // An export from an LZX file copies the compressed data and does not
        // check it.
        wimlib::verify(self.wimlib_imagex, exported.path())
            .await
            .with_context(|| format!("check edition {}", choice.index))?;
        let recovery_partition_size = self
            .recovery_partition_size(exported.path())
            .await
            .with_context(|| format!("read the size of `winre.wim` in edition {}", choice.index))?;
        checkpoint();
        let blob = self
            .store
            .put_file(exported, || {
                checkpoint();
                Ok(())
            })
            .await
            .context("store the exported image")?;
        checkpoint();
        let image = insert(
            self.pool,
            &choice.name,
            edition,
            blob,
            recovery_partition_size,
            now,
        )
        .await?;
        checkpoint();
        Ok(image)
    }

    /// The size of the Recovery partition that the exported image at `wim`
    /// needs, or `None` when the image has no `winre.wim`.
    async fn recovery_partition_size(&self, wim: &Path) -> anyhow::Result<Option<u64>> {
        wimlib::file_size(self.wimlib_imagex, wim, WINRE)
            .await?
            .map(|size| {
                size.checked_add(RECOVERY_FREE_SPACE)
                    .context("the size is too large")
            })
            .transpose()
    }

    /// Reads the images that the XML of the file at `source` lists.
    pub(crate) async fn read(&self, source: &Path) -> Result<Vec<SourceImage>, ImportError> {
        check_source(source).await?;
        let xml = self.store.temp_file();
        let mut option = std::ffi::OsString::from("--extract-xml=");
        option.push(xml.path());
        wimlib::run(
            self.wimlib_imagex,
            &["info".as_ref(), source.as_ref(), &option],
            INFO_LIMIT,
        )
        .await
        .map_err(|error| match error.downcast_ref::<ToolError>() {
            Some(ToolError::Failed { status, .. }) if wimlib::found_bad_file(*status) => {
                refuse("path", format!("{error:#}"))
            }
            _ => ImportError::Failed(
                error.context("the server could not read the image file with `wimlib-imagex`"),
            ),
        })?;
        let bytes = tokio::fs::read(xml.path())
            .await
            .context("read the XML that `wimlib-imagex` wrote")?;
        parse_xml(&bytes).map_err(|error| {
            refuse(
                "path",
                format!("the XML of {} does not read: {error:#}", source.display()),
            )
        })
    }
}

/// Refuses the choices of an import when there are none or two have one name.
pub(crate) fn check_choices(choices: &[Choice]) -> Result<(), ImportError> {
    if choices.is_empty() {
        return Err(refuse("editions", "the import names no edition"));
    }
    let mut names = BTreeSet::new();
    for (at, choice) in choices.iter().enumerate() {
        if !names.insert(&choice.name) {
            return Err(refuse(
                format!("editions[{at}].name"),
                format!("two editions have the name `{}`", choice.name),
            ));
        }
    }
    Ok(())
}

/// Refuses a path that is not absolute or that names no file.
pub(crate) async fn check_source(source: &Path) -> Result<(), ImportError> {
    // The server's working folder means nothing to an admin. An absolute
    // path also never reads as an option of the tool.
    if !source.is_absolute() {
        return Err(refuse(
            "path",
            "the path of an image file on the server host is absolute",
        ));
    }
    match tokio::fs::metadata(source).await {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(refuse("path", format!("{} is no file", source.display()))),
        Err(error) => Err(refuse(
            "path",
            format!("the server cannot read {}: {error}", source.display()),
        )),
    }
}

/// Reads the `IMAGE` elements of a WIM's XML, which is UTF-16 with a byte
/// order mark.
fn parse_xml(bytes: &[u8]) -> anyhow::Result<Vec<SourceImage>> {
    let (units, rest) = bytes.as_chunks::<2>();
    anyhow::ensure!(rest.is_empty(), "it is not UTF-16");
    let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let text = String::from_utf16(&units).context("it is not UTF-16")?;
    let document = roxmltree::Document::parse(text.trim_start_matches('\u{feff}'))?;
    document
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("IMAGE"))
        .map(|image| {
            // The text of the element at `path` under the image.
            let value = |path: &[&str]| {
                path.iter()
                    .try_fold(image, |node, name| {
                        node.children().find(|child| child.has_tag_name(*name))
                    })
                    .map(|node| node.text().unwrap_or_default().to_owned())
            };
            Ok(SourceImage {
                index: image
                    .attribute("INDEX")
                    .and_then(|index| index.parse().ok())
                    .context("an `IMAGE` element has no `INDEX` number")?,
                name: value(&["NAME"]),
                arch: value(&["WINDOWS", "ARCH"]),
                major: value(&["WINDOWS", "VERSION", "MAJOR"]),
                minor: value(&["WINDOWS", "VERSION", "MINOR"]),
                build: value(&["WINDOWS", "VERSION", "BUILD"]),
                installation_type: value(&["WINDOWS", "INSTALLATIONTYPE"]),
                edition_id: value(&["WINDOWS", "EDITIONID"]),
            })
        })
        .collect()
}

/// The installation type as the table stores it, which is how its serde form
/// writes it.
fn stored_type(installation_type: InstallationType) -> &'static str {
    match installation_type {
        InstallationType::Client => "client",
        InstallationType::Server => "server",
        InstallationType::ServerCore => "server_core",
    }
}

fn read_type(text: &str) -> anyhow::Result<InstallationType> {
    [
        InstallationType::Client,
        InstallationType::Server,
        InstallationType::ServerCore,
    ]
    .into_iter()
    .find(|kind| stored_type(*kind) == text)
    .with_context(|| format!("the stored installation type {text:?}"))
}

/// Stores the row of an image whose blob the content store holds.
async fn insert(
    pool: &SqlitePool,
    name: &OsImageRef,
    edition: image::Edition,
    blob: Blob,
    recovery_partition_size: Option<u64>,
    now: OffsetDateTime,
) -> anyhow::Result<OsImage> {
    let image::Edition { facts, edition_id } = edition;
    let image = OsImage {
        name: name.clone(),
        edition_id,
        installation_type: facts.installation_type,
        build: facts.build,
        sha256: blob.sha256,
        size: blob.size,
        recovery_partition_size,
        imported_at: now.unix_timestamp(),
    };
    sqlx::query(
        "INSERT INTO os_images \
         (name, edition_id, installation_type, build, sha256, size, \
         recovery_partition_size, imported_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (name) DO UPDATE SET \
         edition_id = excluded.edition_id, installation_type = excluded.installation_type, \
         build = excluded.build, sha256 = excluded.sha256, size = excluded.size, \
         recovery_partition_size = excluded.recovery_partition_size, \
         imported_at = excluded.imported_at",
    )
    .bind(image.name.as_str())
    .bind(&image.edition_id)
    .bind(stored_type(image.installation_type))
    .bind(i64::from(image.build))
    .bind(image.sha256.to_string())
    .bind(i64::try_from(image.size).context("the size of the image")?)
    .bind(
        image
            .recovery_partition_size
            .map(i64::try_from)
            .transpose()
            .context("the size of the image's Recovery partition")?,
    )
    .bind(image.imported_at)
    .execute(pool)
    .await
    .map_err(db::write_error)
    .context("store an OS image")?;
    Ok(image)
}

/// A row of `os_images`, in the order of [`OsImage`]'s fields.
type Row = (
    String,
    Option<String>,
    String,
    i64,
    String,
    i64,
    Option<i64>,
    i64,
);

/// Lists the stored images, by name.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<OsImage>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT name, edition_id, installation_type, build, sha256, size, \
         recovery_partition_size, imported_at \
         FROM os_images ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .context("list the OS images")?;
    rows.into_iter()
        .map(
            |(name, edition_id, installation_type, build, sha256, size, recovery, imported_at)| {
                let stored = |what: &str| format!("the stored {what} of the OS image `{name}`");
                Ok(OsImage {
                    edition_id,
                    installation_type: read_type(&installation_type)
                        .with_context(|| stored("installation type"))?,
                    build: u32::try_from(build).with_context(|| stored("build"))?,
                    sha256: sha256.parse().with_context(|| stored("SHA-256"))?,
                    size: u64::try_from(size).with_context(|| stored("size"))?,
                    recovery_partition_size: recovery
                        .map(u64::try_from)
                        .transpose()
                        .with_context(|| stored("Recovery partition size"))?,
                    imported_at,
                    name: name.parse().with_context(|| stored("name"))?,
                })
            },
        )
        .collect()
}

/// The facts of each stored image, by name, as the save check and planning
/// read them.
pub async fn facts(pool: &SqlitePool) -> anyhow::Result<Images> {
    Ok(list(pool)
        .await?
        .into_iter()
        .map(|image| {
            let facts = ImageFacts {
                installation_type: image.installation_type,
                build: image.build,
            };
            (image.name, facts)
        })
        .collect())
}

/// Stores a row with `facts` and no blob, for the tests of what reads only an
/// image's facts.
#[cfg(test)]
pub(crate) async fn store_facts(pool: &SqlitePool, name: &OsImageRef, facts: ImageFacts) {
    let edition = image::Edition {
        facts,
        edition_id: None,
    };
    let blob = Blob {
        sha256: crate::content::sha256_of(b""),
        size: 0,
    };
    insert(pool, name, edition, blob, None, OffsetDateTime::UNIX_EPOCH)
        .await
        .expect("store an image's facts");
}

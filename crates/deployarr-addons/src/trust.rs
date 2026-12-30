//! Checks an uploaded package, a `.daddon` file. Every byte of it comes from
//! outside.
//!
//! The Package and signing section of `docs/architecture/add-ons.md` gives the
//! order of the checks and the reason for each cap.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Cursor, Read, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use deployarr_core::lifecycle::{PackageHash, PublicKey, Signer};
use deployarr_core::manifest::Manifest;
use sha2::{Digest, Sha256};
use zip::CompressionMethod;
use zip::ZipReadOptions;
use zip::read::{ArchiveOffset, Config, OwnedZipFileEntry};
use zip::result::ZipError;
// `ZipArchive` parses every entry before it gives their count, and keeps one of
// two entries with the same name.
use zip::unstable::read::ZipIterable;

#[cfg(test)]
mod tests;

/// The bytes of the whole `.daddon` file.
const FILE_BYTES: u64 = 32 << 20;
/// The bytes of `payload.zip.minisig`.
const SIGNATURE_BYTES: u64 = 4 << 10;
/// The bytes of the trusted comment, without its `trusted comment: ` prefix.
const TRUSTED_COMMENT_BYTES: usize = 512;
/// The entries of `payload.zip`, folders included.
const PAYLOAD_ENTRIES: usize = 1024;
/// The bytes of every entry of `payload.zip` together, unpacked.
const UNPACKED_BYTES: u64 = 64 << 20;
/// The bytes of `addon.toml`. The parsed text takes many times its size.
const MANIFEST_BYTES: u64 = 256 << 10;

const PAYLOAD: &str = "payload.zip";
const SIGNATURE: &str = "payload.zip.minisig";
const MANIFEST: &str = "addon.toml";
const COMPONENT: &str = "addon.wasm";

/// A package that passed every check of this module.
#[derive(Debug)]
pub struct Package {
    pub manifest: Manifest,
    pub signer: Signer,
    pub sha256: PackageHash,
    /// The bytes of `payload.zip`, which `sha256` names. The caller stores
    /// these bytes and never reads the file again.
    pub payload: Vec<u8>,
}

/// Reads one `.daddon` file and checks it. It blocks its thread while it
/// hashes and unpacks, and it writes nothing to disk.
///
/// `keys` are the keys that the signature is tried against, in any order. The
/// result names the key that made the signature. Whether that key is trusted
/// is not checked here.
pub fn read_package(file: impl Read, keys: &[PublicKey]) -> Result<Package, PackageError> {
    let mut bytes = Vec::new();
    file.take(FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(PackageError::Read)?;
    if bytes.len() as u64 > FILE_BYTES {
        return Err(PackageError::FileTooLarge);
    }

    let Envelope { payload, signature } = Envelope::open(&bytes)?;
    let signed = signature
        .map(|signature| Signed::verify(&payload, &signature, keys))
        .transpose()?;

    let sha256 = PackageHash(Sha256::digest(&payload).into());
    // The check against the trust bundle's revoked hashes goes here.

    let contents = Contents::open(&payload)?;
    let manifest = contents.manifest()?;
    if let Some(signed) = &signed {
        signed.check_comment(&manifest)?;
    }
    // The check of the key's scope goes here.

    contents.check_entries(&manifest)?;
    Ok(Package {
        manifest,
        signer: signed.map_or(Signer::Unsigned, |signed| Signer::Key(signed.key)),
        sha256,
        payload,
    })
}

/// The two entries of a `.daddon` file.
struct Envelope {
    payload: Vec<u8>,
    signature: Option<Vec<u8>>,
}

impl Envelope {
    fn open(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut zip = open_zip(bytes).map_err(PackageError::Envelope)?;
        let mut payload = None;
        let mut signature = None;
        // At most two entries pass, so a third one ends the loop.
        for entry in zip.files().map_err(PackageError::Envelope)? {
            let entry = OwnedZipFileEntry::from(entry.map_err(PackageError::Envelope)?);
            let name = String::from_utf8_lossy(entry.name_raw());
            let slot = match &*name {
                PAYLOAD => &mut payload,
                SIGNATURE => &mut signature,
                _ => return Err(PackageError::EnvelopeEntry(name.into_owned())),
            };
            if slot.is_some()
                || entry.encrypted()
                || entry.compression() != CompressionMethod::Stored
            {
                return Err(PackageError::EnvelopeEntry(name.into_owned()));
            }
            if name == SIGNATURE && entry.size() > SIGNATURE_BYTES {
                return Err(PackageError::SignatureTooLarge);
            }
            let mut content = Vec::new();
            copy_entry(&entry, bytes, &mut content).map_err(PackageError::Envelope)?;
            *slot = Some(content);
        }
        Ok(Self {
            payload: payload.ok_or(PackageError::NoPayload)?,
            signature,
        })
    }
}

/// What a good signature vouches for.
struct Signed {
    key: PublicKey,
    trusted_comment: String,
}

impl Signed {
    fn verify(payload: &[u8], signature: &[u8], keys: &[PublicKey]) -> Result<Self, PackageError> {
        let text = str::from_utf8(signature).map_err(|_| PackageError::SignatureFormat)?;
        let signature =
            minisign_verify::Signature::decode(text).map_err(|_| PackageError::SignatureFormat)?;
        if signature.trusted_comment().len() > TRUSTED_COMMENT_BYTES {
            return Err(PackageError::TrustedCommentTooLong);
        }
        let key_id = match algorithm_and_key_id(text) {
            Some(([b'E', b'D'], key_id)) => key_id,
            Some(([b'E', b'd'], _)) => return Err(PackageError::LegacySignature),
            _ => return Err(PackageError::SignatureFormat),
        };
        let key = keys
            .iter()
            .find(|key| {
                // `PublicKey` has no key ID, because the ID proves nothing.
                // `minisign-verify` asks for equal IDs, so the key gets the
                // signature's own.
                minisign_key(key, key_id)
                    .verify(payload, &signature, false)
                    .is_ok()
            })
            .ok_or(PackageError::BadSignature)?;
        Ok(Self {
            key: *key,
            trusted_comment: signature.trusted_comment().to_owned(),
        })
    }

    fn check_comment(&self, manifest: &Manifest) -> Result<(), PackageError> {
        let (id, version) = self
            .trusted_comment
            .strip_prefix("deployarr-addon id=")
            .and_then(|rest| rest.split_once(" version="))
            .ok_or(PackageError::TrustedCommentFormat)?;
        if id != manifest.id.to_string() {
            return Err(PackageError::OtherId {
                signed: id.to_owned(),
                manifest: manifest.id.to_string(),
            });
        }
        if version != manifest.version.to_string() {
            return Err(PackageError::OtherVersion {
                signed: version.to_owned(),
                manifest: manifest.version.to_string(),
            });
        }
        Ok(())
    }
}

/// The first 10 bytes that line 2 of a `.minisig` file encodes.
/// `minisign-verify` parses them and keeps them private.
fn algorithm_and_key_id(text: &str) -> Option<([u8; 2], [u8; 8])> {
    // 16 characters hold 12 bytes.
    let start = BASE64.decode(text.lines().nth(1)?.get(..16)?).ok()?;
    let (algorithm, rest) = start.split_first_chunk()?;
    Some((*algorithm, *rest.first_chunk()?))
}

fn minisign_key(key: &PublicKey, key_id: [u8; 8]) -> minisign_verify::PublicKey {
    let bytes = [b"Ed", &key_id[..], &key.0].concat();
    minisign_verify::PublicKey::from_base64(&BASE64.encode(bytes))
        .expect("42 bytes that start with `Ed` are a key")
}

/// The files of `payload.zip`.
struct Contents<'a> {
    payload: &'a [u8],
    entries: Vec<OwnedZipFileEntry>,
}

impl<'a> Contents<'a> {
    fn open(payload: &'a [u8]) -> Result<Self, PackageError> {
        let mut zip = open_zip(payload).map_err(PackageError::Payload)?;
        if zip.len() > PAYLOAD_ENTRIES {
            return Err(PackageError::TooManyEntries);
        }
        let entries = zip
            .files()
            .map_err(PackageError::Payload)?
            .map(|entry| entry.map(OwnedZipFileEntry::from))
            .collect::<Result<Vec<_>, _>>()
            .map_err(PackageError::Payload)?;
        // Entries that share their bytes would take the time of many files to
        // unpack, and an entry can take long and still unpack to nothing.
        let packed = entries.iter().fold(0_u64, |sum, entry| {
            sum.saturating_add(entry.compressed_size())
        });
        if packed > payload.len() as u64 {
            return Err(PackageError::Payload(ZipError::InvalidArchive(
                "its entries overlap".into(),
            )));
        }
        // `copy_entry` fails on an entry that unpacks to more than its size
        // here says.
        let unpacked = entries
            .iter()
            .fold(0_u64, |sum, entry| sum.saturating_add(entry.size()));
        if unpacked > UNPACKED_BYTES {
            return Err(PackageError::UnpackedTooLarge);
        }
        Ok(Self { payload, entries })
    }

    fn manifest(&self) -> Result<Manifest, PackageError> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.name_raw() == MANIFEST.as_bytes())
            .ok_or_else(|| PackageError::MissingFile(MANIFEST.to_owned()))?;
        if entry.encrypted() {
            return Err(PackageError::Encrypted(MANIFEST.to_owned()));
        }
        if entry.size() > MANIFEST_BYTES {
            return Err(PackageError::ManifestTooLarge);
        }
        let mut text = Vec::new();
        copy_entry(entry, self.payload, &mut text).map_err(PackageError::Payload)?;
        toml::from_slice(&text).map_err(PackageError::Manifest)
    }

    /// Checks the name and the kind of every entry, that every file the
    /// package needs is there, and that every entry unpacks to what its header
    /// says.
    fn check_entries(&self, manifest: &Manifest) -> Result<(), PackageError> {
        // Each path and whether it is a file, by the path in lower case,
        // because Windows takes two names that differ only in case for one. A
        // folder's path has no `/` at its end here, so a file and a folder of
        // one name are duplicates.
        let mut names = BTreeMap::new();
        for entry in &self.entries {
            let name = str::from_utf8(entry.name_raw()).map_err(|_| {
                PackageError::EntryName(String::from_utf8_lossy(entry.name_raw()).into_owned())
            })?;
            let (path, is_file) = match name.strip_suffix('/') {
                Some(folder) => (folder, false),
                None => (name, true),
            };
            check_path(path)?;
            if entry.encrypted() {
                return Err(PackageError::Encrypted(name.to_owned()));
            }
            if !is_plain(entry.external_attributes(), is_file) {
                return Err(PackageError::Link(name.to_owned()));
            }
            if names.insert(path.to_lowercase(), (path, is_file)).is_some() {
                return Err(PackageError::Duplicate(name.to_owned()));
            }
        }
        // `docs/a/b` needs a folder `docs/a`, so no file can have that name.
        for (key, (path, _)) in &names {
            let mut folders = key.match_indices('/').map(|(end, _)| &key[..end]);
            if folders.any(|folder| matches!(names.get(folder), Some((_, true)))) {
                return Err(PackageError::Duplicate((*path).to_owned()));
            }
        }

        let schemas = manifest.schema_paths();
        let needed = [COMPONENT]
            .into_iter()
            .chain(schemas.iter().map(|path| path.as_str()))
            .chain(manifest.assets.iter().map(|path| path.as_str()));
        for path in needed {
            if names.get(&path.to_lowercase()) != Some(&(path, true)) {
                return Err(PackageError::MissingFile(path.to_owned()));
            }
        }

        for entry in &self.entries {
            copy_entry(entry, self.payload, &mut io::sink()).map_err(PackageError::Payload)?;
        }
        Ok(())
    }
}

/// Checks a path in the payload, without the `/` at the end of a folder's
/// name. A `\` counts as a separator here, because Windows reads it as one.
fn check_path(path: &str) -> Result<(), PackageError> {
    let has_drive = matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    if path.starts_with(['/', '\\']) || has_drive {
        return Err(PackageError::AbsolutePath(path.to_owned()));
    }
    if path.split(['/', '\\']).any(|part| part == "..") {
        return Err(PackageError::ParentFolder(path.to_owned()));
    }
    // The manifest's paths follow the same rule.
    if path.split('/').any(|part| matches!(part, "" | "."))
        || path.contains(|c: char| matches!(c, '\\' | ':') || c.is_control())
    {
        return Err(PackageError::EntryName(path.to_owned()));
    }
    Ok(())
}

/// Whether an entry is the file or the folder that its name says, and not a
/// link, a device, or a pipe. The attributes hold the Unix mode in their high
/// half and the Windows attributes in their low half. Some tools write no
/// mode.
fn is_plain(attributes: u32, is_file: bool) -> bool {
    const FILE_TYPE: u32 = 0o170_000;
    const FILE: u32 = 0o100_000;
    const FOLDER: u32 = 0o040_000;
    const REPARSE_POINT: u32 = 0x400;
    let expected = if is_file { FILE } else { FOLDER };
    let file_type = (attributes >> 16) & FILE_TYPE;
    (file_type == 0 || file_type == expected) && attributes & REPARSE_POINT == 0
}

/// Opens a ZIP that starts at the first byte. Reading an entry's header also
/// checks it against the local one. Bytes that belong to no entry of the
/// directory are ignored.
fn open_zip(bytes: &[u8]) -> Result<ZipIterable<Cursor<&[u8]>>, ZipError> {
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    Ok(ZipIterable::try_new(Cursor::new(bytes), config)?.enforce_header_consistency(true))
}

/// Unpacks one entry of the ZIP `bytes`. It fails when the content does not
/// match the entry's CRC-32 or its size.
fn copy_entry(
    entry: &OwnedZipFileEntry,
    bytes: &[u8],
    into: &mut impl Write,
) -> Result<(), ZipError> {
    #[cfg(test)]
    tests::note_unpacked(entry);
    let mut bytes = Cursor::new(bytes);
    let mut content = entry
        .as_ref()
        .with_reader(&mut bytes, ZipReadOptions::new())?;
    // The reader itself fails when the content is longer.
    if io::copy(&mut content, into)? != entry.size() {
        return Err(ZipError::InvalidArchive(
            "an entry is smaller than its header says".into(),
        ));
    }
    Ok(())
}

/// Why a package is refused.
#[derive(Debug)]
pub enum PackageError {
    /// The upload failed, so this says nothing about the package.
    Read(io::Error),
    FileTooLarge,
    /// The `.daddon` file is not a ZIP that the host reads.
    Envelope(ZipError),
    /// An entry of the `.daddon` file is not one of its two, is there twice,
    /// or is not stored as it is.
    EnvelopeEntry(String),
    NoPayload,
    SignatureTooLarge,
    SignatureFormat,
    TrustedCommentTooLong,
    LegacySignature,
    /// None of the keys made this signature over this payload.
    BadSignature,
    /// `payload.zip` is not a ZIP that the host reads, or an entry does not
    /// unpack to what its header says.
    Payload(ZipError),
    TooManyEntries,
    UnpackedTooLarge,
    ManifestTooLarge,
    Manifest(toml::de::Error),
    TrustedCommentFormat,
    OtherId {
        signed: String,
        manifest: String,
    },
    OtherVersion {
        signed: String,
        manifest: String,
    },
    AbsolutePath(String),
    ParentFolder(String),
    /// Another name that no file of a package can have.
    EntryName(String),
    Link(String),
    Duplicate(String),
    Encrypted(String),
    MissingFile(String),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `{:?}` escapes the control characters of a name.
        match self {
            Self::Read(error) => write!(f, "cannot read the package: {error}"),
            Self::FileTooLarge => {
                write!(f, "the package is larger than {FILE_BYTES} bytes")
            }
            Self::Envelope(error) => write!(f, "the package is not a valid ZIP file: {error}"),
            Self::EnvelopeEntry(name) => write!(
                f,
                "the package holds {name:?}. It may hold only `{PAYLOAD}` and `{SIGNATURE}`, each once, stored, and not encrypted"
            ),
            Self::NoPayload => write!(f, "the package holds no `{PAYLOAD}`"),
            Self::SignatureTooLarge => {
                write!(f, "`{SIGNATURE}` is larger than {SIGNATURE_BYTES} bytes")
            }
            Self::SignatureFormat => {
                write!(f, "`{SIGNATURE}` is not a minisign Ed25519 signature")
            }
            Self::TrustedCommentTooLong => write!(
                f,
                "the signature's trusted comment is longer than {TRUSTED_COMMENT_BYTES} bytes"
            ),
            Self::LegacySignature => f.write_str(
                "the package has a legacy minisign signature. Sign it again with a prehashed one",
            ),
            Self::BadSignature => f.write_str(
                "no known key made the package's signature, or the package changed after it was signed",
            ),
            Self::Payload(error) => write!(f, "`{PAYLOAD}` is not a valid ZIP file: {error}"),
            Self::TooManyEntries => {
                write!(f, "`{PAYLOAD}` holds more than {PAYLOAD_ENTRIES} entries")
            }
            Self::UnpackedTooLarge => write!(
                f,
                "the files of `{PAYLOAD}` are larger than {UNPACKED_BYTES} bytes together"
            ),
            Self::ManifestTooLarge => {
                write!(f, "`{MANIFEST}` is larger than {MANIFEST_BYTES} bytes")
            }
            Self::Manifest(error) => write!(f, "`{MANIFEST}` is not valid: {error}"),
            Self::TrustedCommentFormat => f.write_str(
                "the signature's trusted comment is not `deployarr-addon id=<id> version=<semver>`",
            ),
            Self::OtherId { signed, manifest } => write!(
                f,
                "the package is signed as the add-on {signed:?}, and its manifest says {manifest:?}"
            ),
            Self::OtherVersion { signed, manifest } => write!(
                f,
                "the package is signed as version {signed:?}, and its manifest says {manifest:?}"
            ),
            Self::AbsolutePath(name) => {
                write!(f, "the entry {name:?} of `{PAYLOAD}` has an absolute path")
            }
            Self::ParentFolder(name) => {
                write!(f, "the entry {name:?} of `{PAYLOAD}` has a `..` in its path")
            }
            Self::EntryName(name) => write!(
                f,
                "the entry {name:?} of `{PAYLOAD}` has a name that no file of a package can have"
            ),
            Self::Link(name) => write!(
                f,
                "the entry {name:?} of `{PAYLOAD}` is a link or another special file"
            ),
            Self::Duplicate(name) => write!(
                f,
                "the entry {name:?} of `{PAYLOAD}` has the name of another entry. Upper and lower case count as the same"
            ),
            Self::Encrypted(name) => write!(f, "the entry {name:?} of `{PAYLOAD}` is encrypted"),
            Self::MissingFile(name) => write!(f, "`{PAYLOAD}` holds no file {name:?}"),
        }
    }
}

impl std::error::Error for PackageError {}

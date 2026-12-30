use std::cell::RefCell;
use std::process::Command;

use minisign::{KeyAlgorithm, KeyPair};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;

thread_local! {
    /// The name of each entry that [`copy_entry`] unpacked on this thread.
    static UNPACKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn note_unpacked(entry: &OwnedZipFileEntry) {
    let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
    UNPACKED.with_borrow_mut(|names| names.push(name));
}

const MANIFEST_TEXT: &str = r#"
id = "acme.join"
version = "1.2.0"

[settings]
version = 1
schema = "schemas/settings.toml"

[[asset]]
path = "assets/join.ps1"
"#;
const COMMENT: &str = "deployarr-addon id=acme.join version=1.2.0";

/// A good package's files. The folder entry and `docs/` are not in the
/// manifest.
const FILES: [(&str, &[u8]); 6] = [
    ("addon.toml", MANIFEST_TEXT.as_bytes()),
    ("addon.wasm", b"\0asm"),
    ("schemas/", b""),
    ("schemas/settings.toml", b""),
    ("assets/join.ps1", b"exit 0"),
    ("docs/readme.md", b"# Join"),
];

fn deflated() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

fn stored() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
}

fn write_files(zip: &mut ZipWriter<Cursor<Vec<u8>>>, files: &[(&str, &[u8])]) {
    for (name, content) in files {
        if let Some(folder) = name.strip_suffix('/') {
            zip.add_directory(folder, deflated()).unwrap();
        } else {
            zip.start_file(name, deflated()).unwrap();
            zip.write_all(content).unwrap();
        }
    }
}

/// A ZIP of `files` and then of what `more` writes.
fn zip_with(
    files: &[(&str, &[u8])],
    more: impl FnOnce(&mut ZipWriter<Cursor<Vec<u8>>>),
) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    write_files(&mut zip, files);
    more(&mut zip);
    zip.finish().unwrap().into_inner()
}

/// The payload of a good package and one more file, `docs/extra`.
fn payload_with_extra() -> Vec<u8> {
    zip_with(&FILES, |zip| write_files(zip, &[("docs/extra", b"extra")]))
}

/// The good payload without the file `name`.
fn payload_without(name: &str) -> Vec<u8> {
    let files: Vec<_> = FILES.into_iter().filter(|file| file.0 != name).collect();
    zip_with(&files, |_| ())
}

/// The good payload with another `addon.toml`.
fn payload_with_manifest(text: &str) -> Vec<u8> {
    let mut files = FILES;
    files[0].1 = text.as_bytes();
    zip_with(&files, |_| ())
}

/// Writes `new` over the bytes of the entry `name`, at `central` in its
/// central header and at `local` in its local one.
fn patch(zip: &mut [u8], name: &str, central: usize, local: usize, new: &[u8]) {
    let entry = ZipIterable::try_new(Cursor::new(&*zip), Config::default())
        .unwrap()
        .files()
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.name_raw() == name.as_bytes())
        .unwrap();
    let central = usize::try_from(entry.central_header_start()).unwrap() + central;
    let local = usize::try_from(entry.header_start()).unwrap() + local;
    zip[central..][..new.len()].copy_from_slice(new);
    zip[local..][..new.len()].copy_from_slice(new);
}

fn rename(zip: &mut [u8], name: &str, new: &[u8]) {
    assert_eq!(name.len(), new.len());
    patch(zip, name, 46, 30, new);
}

fn encrypt(zip: &mut [u8], name: &str) {
    patch(zip, name, 8, 6, &1_u16.to_le_bytes());
}

fn set_size(zip: &mut [u8], name: &str, size: u32) {
    patch(zip, name, 24, 22, &size.to_le_bytes());
}

struct Key(KeyPair);

impl Key {
    fn new() -> Self {
        Self(KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap())
    }

    fn public(&self) -> PublicKey {
        // The algorithm and the key ID take the first 10 bytes.
        PublicKey(self.0.pk.to_bytes()[10..].try_into().unwrap())
    }

    fn sign(&self, payload: &[u8], comment: &str) -> String {
        minisign::sign(Some(&self.0.pk), &self.0.sk, payload, Some(comment), None)
            .unwrap()
            .to_string()
    }
}

fn envelope(payload: &[u8], signature: Option<&str>) -> Vec<u8> {
    zip_with(&[], |zip| {
        zip.start_file(PAYLOAD, stored()).unwrap();
        zip.write_all(payload).unwrap();
        if let Some(signature) = signature {
            zip.start_file(SIGNATURE, stored()).unwrap();
            zip.write_all(signature.as_bytes()).unwrap();
        }
    })
}

/// Reads the unsigned package of `payload`.
fn read_unsigned(payload: &[u8]) -> Result<Package, PackageError> {
    read_package(&*envelope(payload, None), &[])
}

/// Reads `payload` with a good signature and `comment`.
fn read_signed(payload: &[u8], comment: &str) -> Result<Package, PackageError> {
    let key = Key::new();
    let file = envelope(payload, Some(&key.sign(payload, comment)));
    read_package(&*file, &[key.public()])
}

macro_rules! assert_refused {
    ($result:expr, $error:pat $(if $guard:expr)?) => {
        match $result {
            Err($error) $(if $guard)? => {}
            other => panic!("{other:?}"),
        }
    };
}

#[test]
fn a_signed_package_names_its_key() {
    let (key, other) = (Key::new(), Key::new());
    let payload = zip_with(&FILES, |_| ());
    let file = envelope(&payload, Some(&key.sign(&payload, COMMENT)));

    let package = read_package(&*file, &[other.public(), key.public()]).unwrap();

    assert_eq!(package.signer, Signer::Key(key.public()));
    assert_eq!(package.manifest.id.to_string(), "acme.join");
    assert_eq!(package.manifest.version.to_string(), "1.2.0");
    assert_eq!(package.sha256, PackageHash(Sha256::digest(&payload).into()));
    assert_eq!(package.payload, payload);
}

#[test]
fn an_unsigned_package_has_no_signer() {
    let payload = zip_with(&FILES, |_| ());
    let package = read_unsigned(&payload).unwrap();
    assert_eq!(package.signer, Signer::Unsigned);
    assert_eq!(package.sha256, PackageHash(Sha256::digest(&payload).into()));
}

// ----------------------------------------------------------------- signature

#[test]
fn a_changed_byte_is_refused() {
    let key = Key::new();
    let mut payload = zip_with(&FILES, |_| ());
    let signature = key.sign(&payload, COMMENT);
    let last = payload.len() - 1;
    for at in [0, last / 2, last] {
        payload[at] ^= 1;
        let file = envelope(&payload, Some(&signature));
        assert_refused!(
            read_package(&*file, &[key.public()]),
            PackageError::BadSignature
        );
        payload[at] ^= 1;
    }
}

#[test]
fn a_signature_of_an_unknown_key_is_refused() {
    let payload = zip_with(&FILES, |_| ());
    let file = envelope(&payload, Some(&Key::new().sign(&payload, COMMENT)));
    for keys in [vec![], vec![Key::new().public()]] {
        assert_refused!(read_package(&*file, &keys), PackageError::BadSignature);
    }
}

#[test]
fn an_edited_trusted_comment_is_refused() {
    let key = Key::new();
    let payload = payload_with_manifest(&MANIFEST_TEXT.replace("1.2.0", "9.9.9"));
    let signature = key.sign(&payload, COMMENT).replace("1.2.0", "9.9.9");
    let file = envelope(&payload, Some(&signature));
    assert_refused!(
        read_package(&*file, &[key.public()]),
        PackageError::BadSignature
    );
}

#[test]
fn a_trusted_comment_for_another_package_is_refused() {
    let payload = zip_with(&FILES, |_| ());
    assert_refused!(
        read_signed(&payload, "deployarr-addon id=acme.other version=1.2.0"),
        PackageError::OtherId { signed, manifest }
            if signed == "acme.other" && manifest == "acme.join"
    );
    // SemVer precedence ignores build metadata, and this check does not.
    for version in ["1.2.1", "1.2.0+build", "1.2.0 "] {
        assert_refused!(
            read_signed(&payload, &format!("deployarr-addon id=acme.join version={version}")),
            PackageError::OtherVersion { signed, manifest }
                if signed == version && manifest == "1.2.0"
        );
    }
    for comment in [
        "",
        "timestamp:1\tfile:payload.zip\thashed",
        "deployarr-addon id=acme.join",
    ] {
        assert_refused!(
            read_signed(&payload, comment),
            PackageError::TrustedCommentFormat
        );
    }
}

#[test]
fn a_legacy_signature_is_refused() {
    // The test vector of `minisign-verify` for the file `test`. The tools of
    // today make no legacy signature.
    const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const LEGACY: &str = "untrusted comment: signature from minisign secret key
RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=
trusted comment: timestamp:1555779966\tfile:test
QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";
    // It is a good signature, so only its kind is wrong.
    minisign_verify::PublicKey::from_base64(KEY)
        .unwrap()
        .verify(
            b"test",
            &minisign_verify::Signature::decode(LEGACY).unwrap(),
            true,
        )
        .unwrap();

    let key = PublicKey(BASE64.decode(KEY).unwrap()[10..].try_into().unwrap());
    assert_refused!(
        read_package(&*envelope(b"test", Some(LEGACY)), &[key]),
        PackageError::LegacySignature
    );
}

#[test]
fn text_that_is_no_signature_is_refused() {
    let payload = zip_with(&FILES, |_| ());
    let good = Key::new().sign(&payload, COMMENT);
    let first_lines = good.lines().take(3).collect::<Vec<_>>().join("\n");
    for text in [
        "",
        "\n\n\n\n",
        &first_lines,
        &good.replace("\nRU", "\n\u{e9}U"),
    ] {
        assert_refused!(
            read_package(&*envelope(&payload, Some(text)), &[]),
            PackageError::SignatureFormat
        );
    }
}

// ---------------------------------------------------------------------- caps

#[test]
fn a_file_over_its_cap_is_refused() {
    // The reader has no end, so the check reads no more than it must.
    assert_refused!(read_package(io::repeat(0), &[]), PackageError::FileTooLarge);
}

#[test]
fn a_signature_over_its_cap_is_refused() {
    let payload = zip_with(&FILES, |_| ());
    let key = Key::new();
    let mut signature = key.sign(&payload, COMMENT);
    let cap = usize::try_from(SIGNATURE_BYTES).unwrap();
    signature.extend(std::iter::repeat_n('\n', cap - signature.len()));
    read_package(&*envelope(&payload, Some(&signature)), &[key.public()]).unwrap();
    signature.push('\n');
    assert_refused!(
        read_package(&*envelope(&payload, Some(&signature)), &[key.public()]),
        PackageError::SignatureTooLarge
    );
}

#[test]
fn a_trusted_comment_over_its_cap_is_refused() {
    let payload = zip_with(&FILES, |_| ());
    // The one at the cap goes on to the next check.
    assert_refused!(
        read_signed(&payload, &"x".repeat(TRUSTED_COMMENT_BYTES)),
        PackageError::TrustedCommentFormat
    );
    assert_refused!(
        read_signed(&payload, &"x".repeat(TRUSTED_COMMENT_BYTES + 1)),
        PackageError::TrustedCommentTooLong
    );
}

#[test]
fn an_entry_count_over_its_cap_is_refused() {
    let with_entries = |count: usize| {
        zip_with(&FILES, |zip| {
            for number in FILES.len()..count {
                zip.start_file(format!("docs/{number}"), stored()).unwrap();
            }
        })
    };
    read_unsigned(&with_entries(PAYLOAD_ENTRIES)).unwrap();
    assert_refused!(
        read_unsigned(&with_entries(PAYLOAD_ENTRIES + 1)),
        PackageError::TooManyEntries
    );
}

#[test]
fn a_manifest_over_its_cap_is_refused() {
    let with_len = |len: u64| {
        let mut text = MANIFEST_TEXT.to_owned();
        let len = usize::try_from(len).unwrap();
        text.extend(std::iter::repeat_n('\n', len - text.len()));
        payload_with_manifest(&text)
    };
    read_unsigned(&with_len(MANIFEST_BYTES)).unwrap();
    assert_refused!(
        read_unsigned(&with_len(MANIFEST_BYTES + 1)),
        PackageError::ManifestTooLarge
    );
}

/// A good payload and `megabytes` more files of 1 MiB. Each takes about 1 KB
/// in the ZIP.
fn bomb(megabytes: u64) -> Vec<u8> {
    let zeros = vec![0; 1 << 20];
    let one = zip_with(&[("zeros", &zeros)], |_| ());
    let mut one = zip::ZipArchive::new(Cursor::new(one)).unwrap();
    zip_with(&FILES, |zip| {
        for number in 0..megabytes {
            let zeros = one.by_index_raw(0).unwrap();
            zip.raw_copy_file_rename(zeros, format!("docs/{number}"))
                .unwrap();
        }
    })
}

#[test]
fn a_payload_that_unpacks_past_its_cap_is_refused() {
    let payload = bomb(UNPACKED_BYTES >> 20);
    assert!(payload.len() < 1 << 20);
    UNPACKED.take();
    assert_refused!(read_unsigned(&payload), PackageError::UnpackedTooLarge);
    assert_eq!(UNPACKED.take(), [PAYLOAD]);
}

#[test]
fn an_entry_larger_than_its_header_says_is_refused() {
    let mut payload = bomb(1);
    set_size(&mut payload, "docs/0", 10);
    let error = read_unsigned(&payload).unwrap_err();
    assert!(matches!(error, PackageError::Payload(_)), "{error:?}");
    assert!(
        error.to_string().contains("larger than its declared"),
        "{error}"
    );
}

#[test]
fn an_entry_smaller_than_its_header_says_is_refused() {
    let mut payload = payload_with_extra();
    set_size(&mut payload, "docs/extra", 6);
    let error = read_unsigned(&payload).unwrap_err();
    assert!(matches!(error, PackageError::Payload(_)), "{error:?}");
    assert!(error.to_string().contains("smaller"), "{error}");
}

/// A deflate stream can hold megabytes that unpack to nothing. Many entries
/// that share them would take minutes to unpack, within every cap.
#[test]
fn entries_that_share_their_bytes_are_refused() {
    let mut payload = payload_with_extra();
    let all = u32::try_from(payload.len()).unwrap();
    patch(&mut payload, "docs/extra", 20, 18, &all.to_le_bytes());
    UNPACKED.take();
    let error = read_unsigned(&payload).unwrap_err();
    assert!(matches!(error, PackageError::Payload(_)), "{error:?}");
    assert!(error.to_string().contains("overlap"), "{error}");
    assert_eq!(UNPACKED.take(), [PAYLOAD]);
}

#[test]
fn a_bad_signature_is_refused_before_anything_is_unpacked() {
    let key = Key::new();
    let payload = bomb(UNPACKED_BYTES >> 20);
    let file = envelope(&payload, Some(&Key::new().sign(&payload, COMMENT)));
    UNPACKED.take();
    assert_refused!(
        read_package(&*file, &[key.public()]),
        PackageError::BadSignature
    );
    // Both are stored entries of the `.daddon` file, and neither is a file of
    // the payload.
    assert_eq!(UNPACKED.take(), [PAYLOAD, SIGNATURE]);
}

// ------------------------------------------------------------------- entries

#[test]
fn an_absolute_path_is_refused() {
    for name in ["/ocs/extra", "\\ocs\\extra", "C:\\s/extra", "c:cs/extra"] {
        let mut payload = payload_with_extra();
        rename(&mut payload, "docs/extra", name.as_bytes());
        assert_refused!(
            read_unsigned(&payload),
            PackageError::AbsolutePath(found) if found == name
        );
    }
}

#[test]
fn a_path_to_a_parent_folder_is_refused() {
    let payload = zip_with(&FILES, |zip| write_files(zip, &[("../x", b"out")]));
    assert_refused!(
        read_unsigned(&payload),
        PackageError::ParentFolder(name) if name == "../x"
    );
    for name in ["docs/../ab", "docs\\..\\a", "docs/abc/.."] {
        let mut payload = zip_with(&FILES, |zip| write_files(zip, &[("docs/extra1", b"")]));
        let padded = format!("{name:x<11}");
        // The name keeps its length, so only the last one ends in `..`.
        let padded = if name.ends_with("..") { name } else { &padded };
        rename(&mut payload, "docs/extra1", padded.as_bytes());
        assert_refused!(
            read_unsigned(&payload),
            PackageError::ParentFolder(found) if found == padded
        );
    }
}

#[test]
fn another_bad_name_is_refused() {
    let names: [&[u8]; 6] = [
        b"docs//xtra",
        b"docs/./tra",
        b"docs\\extra",
        b"docs/a:tra",
        b"docs/a\ntra",
        b"docs/\xff\xfftra",
    ];
    for name in names {
        let mut payload = payload_with_extra();
        rename(&mut payload, "docs/extra", name);
        assert_refused!(read_unsigned(&payload), PackageError::EntryName(_));
    }
}

#[test]
fn a_link_is_refused() {
    let payload = zip_with(&FILES, |zip| {
        zip.add_symlink("docs/link", "../../etc/passwd", stored())
            .unwrap();
    });
    assert_refused!(
        read_unsigned(&payload),
        PackageError::Link(name) if name == "docs/link"
    );

    // A pipe, a folder with a file's name, and a Windows reparse point. The
    // system that made the entry is patched to FAT, so nothing depends on it.
    for attributes in [0o010_644 << 16, 0o040_755 << 16, 0x400_u32] {
        let mut payload = zip_with(&FILES, |zip| {
            zip.start_file("docs/link", stored().external_attributes(attributes))
                .unwrap();
        });
        let entry = ZipIterable::try_new(Cursor::new(&*payload), Config::default())
            .unwrap()
            .files()
            .unwrap()
            .last()
            .unwrap()
            .unwrap();
        assert_eq!(entry.external_attributes(), attributes);
        payload[usize::try_from(entry.central_header_start()).unwrap() + 5] = 0;
        assert_refused!(
            read_unsigned(&payload),
            PackageError::Link(name) if name == "docs/link"
        );
    }
}

#[test]
fn a_duplicate_entry_is_refused() {
    let mut payload = payload_with_extra();
    rename(&mut payload, "docs/extra", b"addon.wasm");
    assert_refused!(
        read_unsigned(&payload),
        PackageError::Duplicate(name) if name == "addon.wasm"
    );

    // A file and a folder of one name.
    let payload = zip_with(&FILES, |zip| {
        write_files(zip, &[("docs/readme.md/", b"")]);
    });
    assert_refused!(
        read_unsigned(&payload),
        PackageError::Duplicate(name) if name == "docs/readme.md/"
    );

    // Windows takes each of these for a file of the good package, or needs a
    // folder where that file is.
    for name in ["Addon.toml", "docs/README.md", "Docs/Readme.md/x"] {
        let payload = zip_with(&FILES, |zip| write_files(zip, &[(name, b"")]));
        assert_refused!(
            read_unsigned(&payload),
            PackageError::Duplicate(found) if found == name
        );
    }
}

#[test]
fn an_encrypted_entry_is_refused() {
    for name in ["docs/extra", "addon.toml"] {
        let mut payload = payload_with_extra();
        encrypt(&mut payload, name);
        assert_refused!(
            read_unsigned(&payload),
            PackageError::Encrypted(found) if found == name
        );
    }
}

#[test]
fn a_missing_file_is_refused() {
    for name in [
        "addon.toml",
        "addon.wasm",
        "schemas/settings.toml",
        "assets/join.ps1",
    ] {
        assert_refused!(
            read_unsigned(&payload_without(name)),
            PackageError::MissingFile(missing) if missing == name
        );
    }

    let files: Vec<_> = FILES
        .into_iter()
        .map(|(name, content)| match name {
            "assets/join.ps1" => ("assets/join.ps1/", &b""[..]),
            _ => (name, content),
        })
        .collect();
    assert_refused!(
        read_unsigned(&zip_with(&files, |_| ())),
        PackageError::MissingFile(missing) if missing == "assets/join.ps1"
    );
}

#[test]
fn a_manifest_that_does_not_parse_is_refused() {
    let unknown_key = MANIFEST_TEXT.replace("version = 1\n", "version = 1\nextra = true\n");
    for text in ["", "id = ", &unknown_key] {
        assert_refused!(
            read_unsigned(&payload_with_manifest(text)),
            PackageError::Manifest(_)
        );
    }
}

#[test]
fn a_local_header_that_differs_is_refused() {
    let mut payload = payload_with_extra();
    let local = payload
        .windows(10)
        .position(|name| name == b"docs/extra")
        .unwrap();
    payload[local..][..10].copy_from_slice(b"docs/other");
    assert_refused!(read_unsigned(&payload), PackageError::Payload(_));
}

// ------------------------------------------------------------------ envelope

#[test]
fn an_envelope_holds_two_stored_entries_only() {
    let payload = zip_with(&FILES, |_| ());
    let with = |name: &str, options| {
        zip_with(&[], |zip| {
            zip.start_file(PAYLOAD, stored()).unwrap();
            zip.write_all(&payload).unwrap();
            zip.start_file(name, options).unwrap();
            zip.write_all(&payload).unwrap();
        })
    };
    let mut duplicate = with("payload.zap", stored());
    rename(&mut duplicate, "payload.zap", PAYLOAD.as_bytes());
    let mut encrypted = envelope(&payload, None);
    encrypt(&mut encrypted, PAYLOAD);
    for (file, name) in [
        (with("readme.md", stored()), "readme.md"),
        (with(SIGNATURE, deflated()), SIGNATURE),
        (duplicate, PAYLOAD),
        (encrypted, PAYLOAD),
    ] {
        assert_refused!(
            read_package(&*file, &[]),
            PackageError::EnvelopeEntry(found) if found == name
        );
    }

    assert_refused!(
        read_package(&*zip_with(&[], |_| ()), &[]),
        PackageError::NoPayload
    );
    let mut prefixed = b"MZ".to_vec();
    prefixed.extend(envelope(&payload, None));
    for file in [&b""[..], b"not a ZIP", &prefixed] {
        assert_refused!(read_package(file, &[]), PackageError::Envelope(_));
    }
}

#[test]
fn a_failed_upload_is_not_the_packages_fault() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("the connection closed"))
        }
    }
    assert_refused!(read_package(Broken, &[]), PackageError::Read(_));
}

// ---------------------------------------------------------------------- disk

/// Runs this module's other tests in a process whose working folder and
/// temporary folder are empty, and finds them empty afterwards. The folders
/// above take what `../x` would write.
#[test]
fn no_check_writes_a_file() {
    let root = std::env::temp_dir().join(format!("deployarr-trust-test-{}", std::process::id()));
    let folder = root.join("a").join("b");
    std::fs::create_dir_all(&folder).unwrap();

    // The name of a test starts after the crate's name.
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([module, "--skip", "no_check_writes_a_file"])
        .current_dir(&folder)
        .envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, &folder)))
        .output()
        .unwrap();
    let found = [&root, &root.join("a"), &folder].map(|folder| -> Vec<_> {
        let entries = std::fs::read_dir(folder).unwrap();
        entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    });
    std::fs::remove_dir_all(&root).unwrap();

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("a_signed_package_names_its_key ... ok"),
        "{text}"
    );
    assert_eq!(found, [vec!["a".to_owned()], vec!["b".to_owned()], vec![]]);
}

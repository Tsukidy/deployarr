//! The private CA and the server certificate that it signs.
//!
//! Each of the two lives in its own folder under the data folder's `pki`
//! folder: `ca` and `server`, each with `cert.pem` and `key.pem`. A folder is
//! written whole under a `.new` name and then renamed into place, so a crash
//! at any point leaves either no folder or a whole one. A later start removes
//! a `.new` folder that a crash left behind.
//!
//! The CA is never replaced, because each boot image carries its
//! certificate. The server certificate is replaced when it does not cover
//! every name, when the CA does not verify it, or when it expires within
//! [`RENEW_BEFORE`].

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, bail};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SanType,
};
use rustls::RootCertStore;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use time::{Duration, OffsetDateTime};
use tracing::{info, warn};

/// How long the CA certificate is valid.
pub const CA_VALIDITY: Duration = Duration::days(20 * 365 + 5);
/// How long a server certificate is valid. 825 days is the most that Apple
/// platforms accept for a TLS server certificate.
pub const SERVER_VALIDITY: Duration = Duration::days(825);
/// A start replaces a server certificate that expires within this time.
pub const RENEW_BEFORE: Duration = Duration::days(30);
/// Each certificate starts this long before it is made, so a PC whose
/// clock runs behind still accepts it.
pub const BACKDATE: Duration = Duration::days(1);

const CA_DIR: &str = "ca";
const SERVER_DIR: &str = "server";
const CERT_FILE: &str = "cert.pem";
const KEY_FILE: &str = "key.pem";

/// The certificates that the HTTPS listener uses.
pub struct Pki {
    /// The CA certificate in PEM form, as boot images and agents get it.
    pub ca_cert_pem: String,
    /// The CA certificate.
    pub ca_cert: CertificateDer<'static>,
    /// The server certificate, signed by the CA.
    pub server_cert: CertificateDer<'static>,
    /// The server certificate's private key.
    pub server_key: PrivateKeyDer<'static>,
}

/// The names that every server certificate covers besides the configured
/// ones, because the admin API answers only loopback by default.
pub(crate) fn loopback_names() -> [ServerName<'static>; 3] {
    [
        ServerName::try_from("localhost").expect("a DNS name"),
        ServerName::try_from("127.0.0.1").expect("an IP address"),
        ServerName::try_from("::1").expect("an IP address"),
    ]
}

/// A step that creating a certificate folder has finished. The real start
/// passes one that does nothing. A test passes one that fails at a chosen
/// step, which leaves the files as a crash at that step would.
pub(crate) type Checkpoint<'a> = &'a mut dyn FnMut() -> io::Result<()>;

/// Creates the CA and the server certificate under `dir` if they are
/// missing, or reuses them.
pub fn ensure(
    dir: &Path,
    names: &[ServerName<'static>],
    now: OffsetDateTime,
) -> anyhow::Result<Pki> {
    ensure_with(dir, names, now, &mut || Ok(()))
}

/// Creates the CA under `dir` if it is missing, and returns its certificate
/// in PEM form.
pub fn ensure_ca(dir: &Path, now: OffsetDateTime) -> anyhow::Result<String> {
    create_pki_dir(dir)?;
    Ok(ensure_ca_with(dir, now, &mut || Ok(()))?.cert_pem)
}

pub(crate) fn ensure_with(
    dir: &Path,
    names: &[ServerName<'static>],
    now: OffsetDateTime,
    checkpoint: Checkpoint<'_>,
) -> anyhow::Result<Pki> {
    create_pki_dir(dir)?;
    let ca = ensure_ca_with(dir, now, checkpoint)?;
    let mut all_names = loopback_names().to_vec();
    for name in names {
        if !all_names.contains(name) {
            all_names.push(name.clone());
        }
    }
    let (server_cert, server_key) = ensure_server_with(dir, &ca, &all_names, now, checkpoint)?;
    Ok(Pki {
        ca_cert_pem: ca.cert_pem,
        ca_cert: ca.cert,
        server_cert,
        server_key,
    })
}

struct Ca {
    cert_pem: String,
    cert: CertificateDer<'static>,
    key: KeyPair,
}

fn ensure_ca_with(
    dir: &Path,
    now: OffsetDateTime,
    checkpoint: Checkpoint<'_>,
) -> anyhow::Result<Ca> {
    let path = dir.join(CA_DIR);
    if !exists(&path)? {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let cert = ca_params(now).self_signed(&key)?;
        write_folder(
            dir,
            CA_DIR,
            &[
                (CERT_FILE, cert.pem().as_bytes(), false),
                (KEY_FILE, key.serialize_pem().as_bytes(), true),
            ],
            checkpoint,
        )?;
        info!(path = %path.display(), "created the private CA");
    }
    // A CA folder that does not load stops the start. A new CA would leave
    // every boot image that carries the old one unable to connect.
    load_ca(&path).with_context(|| {
        format!(
            "load the private CA from {}. Restore the folder from a backup",
            path.display()
        )
    })
}

fn load_ca(path: &Path) -> anyhow::Result<Ca> {
    let cert_pem = fs::read_to_string(path.join(CERT_FILE))?;
    let cert = CertificateDer::from_pem_slice(cert_pem.as_bytes())?;
    let key = KeyPair::from_pem(&fs::read_to_string(path.join(KEY_FILE))?)?;
    Ok(Ca {
        cert_pem,
        cert,
        key,
    })
}

fn ensure_server_with(
    dir: &Path,
    ca: &Ca,
    names: &[ServerName<'static>],
    now: OffsetDateTime,
    checkpoint: Checkpoint<'_>,
) -> anyhow::Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
    let path = dir.join(SERVER_DIR);
    if exists(&path)? {
        match load_server(&path) {
            Ok(loaded) => {
                if verifies(ca, &loaded.0, names, now)?
                    && verifies(ca, &loaded.0, names, now + RENEW_BEFORE)?
                {
                    return Ok(loaded);
                }
                info!("the server certificate misses a name, is not from the CA, or expires soon");
            }
            Err(error) => warn!(%error, "the server certificate does not load"),
        }
    }

    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let issuer = Issuer::from_ca_cert_der(&ca.cert, &ca.key)?;
    let cert = server_params(names, now).signed_by(&key, &issuer)?;
    write_folder(
        dir,
        SERVER_DIR,
        &[
            (CERT_FILE, cert.pem().as_bytes(), false),
            (KEY_FILE, key.serialize_pem().as_bytes(), true),
        ],
        checkpoint,
    )?;
    let loaded = load_server(&path)?;
    if !verifies(ca, &loaded.0, names, now)? {
        bail!(
            "the new server certificate does not verify against the CA. The CA's key may not match its certificate"
        );
    }
    info!(path = %path.display(), "issued a server certificate");
    Ok(loaded)
}

fn load_server(path: &Path) -> anyhow::Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
    let cert = CertificateDer::from_pem_file(path.join(CERT_FILE))?;
    let key = PrivateKeyDer::from_pem_file(path.join(KEY_FILE))?;
    // A key that does not match the certificate would fail every handshake.
    let signing_key = provider().key_provider.load_private_key(key.clone_key())?;
    rustls::sign::CertifiedKey::new(vec![cert.clone()], signing_key).keys_match()?;
    Ok((cert, key))
}

/// Whether a client that trusts only `ca` accepts `cert` for every one of
/// `names` at the time `at`.
fn verifies(
    ca: &Ca,
    cert: &CertificateDer<'_>,
    names: &[ServerName<'static>],
    at: OffsetDateTime,
) -> anyhow::Result<bool> {
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert.clone())?;
    let verifier =
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider()).build()?;
    let seconds = u64::try_from(at.unix_timestamp()).context("the clock is before 1970")?;
    let at = UnixTime::since_unix_epoch(std::time::Duration::from_secs(seconds));
    Ok(names.iter().all(|name| {
        verifier
            .verify_server_cert(cert, &[], name, &[], at)
            .is_ok()
    }))
}

/// The TLS provider. Each config names it, so the build never depends on
/// which provider a process default would pick.
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn ca_params(now: OffsetDateTime) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "deployarr CA");
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params.not_before = now - BACKDATE;
    params.not_after = now + CA_VALIDITY;
    params
}

fn server_params(names: &[ServerName<'static>], now: OffsetDateTime) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "deployarr server");
    params.subject_alt_names = names.iter().map(san).collect();
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;
    params.not_before = now - BACKDATE;
    params.not_after = now + SERVER_VALIDITY;
    params
}

fn san(name: &ServerName<'static>) -> SanType {
    match name {
        ServerName::DnsName(dns) => SanType::DnsName(
            dns.as_ref()
                .try_into()
                .expect("a DNS name that rustls accepts is ASCII"),
        ),
        ServerName::IpAddress(ip) => SanType::IpAddress((*ip).into()),
        _ => unreachable!("ServerName has only DNS and IP forms"),
    }
}

/// Writes `files` into the folder `name` under `parent`, so that a crash
/// leaves either the old folder, no folder, or the whole new one. Each
/// file is `(name, contents, secret)`.
fn write_folder(
    parent: &Path,
    name: &str,
    files: &[(&str, &[u8], bool)],
    checkpoint: Checkpoint<'_>,
) -> io::Result<()> {
    let staging = parent.join(format!("{name}.new"));
    let target = parent.join(name);
    if exists(&staging)? {
        fs::remove_dir_all(&staging)?;
    }
    create_private_dir(&staging)?;
    checkpoint()?;
    for (file, contents, secret) in files {
        let mut handle = create_file(&staging.join(file), *secret)?;
        checkpoint()?;
        handle.write_all(contents)?;
        handle.sync_all()?;
        drop(handle);
        checkpoint()?;
    }
    sync_dir(&staging)?;
    if exists(&target)? {
        fs::remove_dir_all(&target)?;
        sync_dir(parent)?;
        checkpoint()?;
    }
    fs::rename(&staging, &target)?;
    checkpoint()?;
    sync_dir(parent)
}

/// Creates `dir` and any missing parent, and makes the entry of `dir`
/// durable, so a power loss after the CA is made cannot drop the folder
/// that holds it.
fn create_pki_dir(dir: &Path) -> io::Result<()> {
    create_private_dir_all(dir)?;
    match dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => sync_dir(parent),
        _ => Ok(()),
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    path.try_exists()
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// On Windows the folder inherits the data folder's permissions.
#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

#[cfg(unix)]
pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
}

#[cfg(not(unix))]
pub(crate) fn create_private_dir_all(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// Whether the mode of `path` gives the group or other users any right.
/// Always `false` on Windows, where the server does not check.
#[cfg(unix)]
pub(crate) fn others_have_rights(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(fs::metadata(path)?.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
pub(crate) fn others_have_rights(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

/// Gives `path` the mode `mode` when its own mode gives the group or other
/// users any right. The error names `path`.
#[cfg(unix)]
pub(crate) fn make_private(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if others_have_rights(path)? {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("set the mode of {} to {mode:o}: {error}", path.display()),
            )
        })?;
    }
    Ok(())
}

/// On Windows the files inherit the data folder's permissions.
#[cfg(not(unix))]
pub(crate) fn make_private(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

fn create_file(path: &Path, secret: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if secret { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = secret;
    options.open(path)
}

/// Makes a folder's entries durable. Windows offers no such call on a
/// folder, and NTFS journals renames.
#[cfg(unix)]
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::TestDir;

    fn names(list: &[&str]) -> Vec<ServerName<'static>> {
        list.iter()
            .map(|name| ServerName::try_from(*name).unwrap().to_owned())
            .collect()
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn read(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap()
    }

    #[test]
    fn the_first_start_creates_both_and_a_later_start_reuses_both() {
        let dir = TestDir::create("pki-reuse");
        let first = ensure(dir.path(), &names(&["deploy.example.lan"]), now()).unwrap();
        let ca_file = read(&dir.path().join("ca").join(CERT_FILE));
        let server_file = read(&dir.path().join("server").join(CERT_FILE));
        let second = ensure(dir.path(), &names(&["deploy.example.lan"]), now()).unwrap();
        assert_eq!(first.ca_cert, second.ca_cert);
        assert_eq!(first.server_cert, second.server_cert);
        assert_eq!(ca_file, read(&dir.path().join("ca").join(CERT_FILE)));
        assert_eq!(
            server_file,
            read(&dir.path().join("server").join(CERT_FILE))
        );
    }

    #[test]
    fn the_server_certificate_covers_the_configured_and_loopback_names() {
        let dir = TestDir::create("pki-names");
        let configured = names(&["deploy.example.lan", "192.0.2.10"]);
        let pki = ensure(dir.path(), &configured, now()).unwrap();
        let ca = load_ca(&dir.path().join("ca")).unwrap();
        let all = [configured, loopback_names().to_vec()].concat();
        assert!(verifies(&ca, &pki.server_cert, &all, now()).unwrap());
        assert!(!verifies(&ca, &pki.server_cert, &names(&["other.example.lan"]), now()).unwrap());
    }

    #[test]
    fn a_new_name_replaces_the_server_certificate_and_keeps_the_ca() {
        let dir = TestDir::create("pki-rename");
        let first = ensure(dir.path(), &names(&["a.example.lan"]), now()).unwrap();
        let second = ensure(dir.path(), &names(&["b.example.lan"]), now()).unwrap();
        assert_eq!(first.ca_cert, second.ca_cert);
        assert_ne!(first.server_cert, second.server_cert);
        let ca = load_ca(&dir.path().join("ca")).unwrap();
        assert!(verifies(&ca, &second.server_cert, &names(&["b.example.lan"]), now()).unwrap());
    }

    #[test]
    fn a_server_certificate_near_its_end_is_replaced() {
        let dir = TestDir::create("pki-renew");
        let made = now();
        let first = ensure(dir.path(), &[], made).unwrap();
        let early = ensure(
            dir.path(),
            &[],
            made + SERVER_VALIDITY - RENEW_BEFORE - Duration::days(1),
        )
        .unwrap();
        assert_eq!(first.server_cert, early.server_cert);
        let late = ensure(
            dir.path(),
            &[],
            made + SERVER_VALIDITY - RENEW_BEFORE + Duration::days(1),
        )
        .unwrap();
        assert_eq!(first.ca_cert, late.ca_cert);
        assert_ne!(first.server_cert, late.server_cert);
    }

    #[test]
    fn a_damaged_ca_stops_the_start_and_is_not_replaced() {
        let dir = TestDir::create("pki-damaged");
        ensure(dir.path(), &[], now()).unwrap();
        let key = dir.path().join("ca").join(KEY_FILE);
        fs::write(&key, b"not a key").unwrap();
        assert!(ensure(dir.path(), &[], now()).is_err());
        assert_eq!(read(&key), b"not a key");
    }

    #[test]
    fn a_damaged_server_certificate_is_replaced() {
        let dir = TestDir::create("pki-server-damaged");
        let first = ensure(dir.path(), &[], now()).unwrap();
        fs::write(dir.path().join("server").join(KEY_FILE), b"not a key").unwrap();
        let second = ensure(dir.path(), &[], now()).unwrap();
        assert_eq!(first.ca_cert, second.ca_cert);
        assert_ne!(first.server_cert, second.server_cert);
    }

    #[test]
    fn ensure_ca_returns_the_ca_that_ensure_uses() {
        let dir = TestDir::create("pki-ca-only");
        let pem = ensure_ca(dir.path(), now()).unwrap();
        let pki = ensure(dir.path(), &[], now()).unwrap();
        assert_eq!(pem, pki.ca_cert_pem);
        assert_eq!(pem, ensure_ca(dir.path(), now()).unwrap());
    }

    /// Counts the checkpoints of a run that does not crash.
    pub(crate) fn checkpoints(run: impl FnOnce(Checkpoint<'_>)) -> usize {
        let mut count = 0;
        run(&mut || {
            count += 1;
            Ok(())
        });
        count
    }

    /// A checkpoint that fails at the `stop`th call, counted from 0, as a
    /// crash at that step would stop the process.
    pub(crate) fn crash_at(stop: usize) -> impl FnMut() -> io::Result<()> {
        let mut calls = 0;
        move || {
            let call = calls;
            calls += 1;
            if call == stop {
                Err(io::Error::other("crash"))
            } else {
                Ok(())
            }
        }
    }

    /// The state of a certificate folder after a crash: absent, or whole.
    /// A whole folder returns its certificate file.
    pub(crate) fn none_or_whole(folder: &Path) -> Option<Vec<u8>> {
        if !folder.exists() {
            return None;
        }
        let cert = read(&folder.join(CERT_FILE));
        CertificateDer::from_pem_slice(&cert).expect("a whole certificate");
        let key = fs::read_to_string(folder.join(KEY_FILE)).unwrap();
        KeyPair::from_pem(&key).expect("a whole key");
        Some(cert)
    }

    #[test]
    fn a_crash_while_replacing_the_server_certificate_keeps_the_ca() {
        let before = TestDir::create("pki-replace-count");
        ensure(before.path(), &names(&["a.example.lan"]), now()).unwrap();
        let total = checkpoints(|checkpoint| {
            ensure_with(before.path(), &names(&["b.example.lan"]), now(), checkpoint).unwrap();
        });
        // Created the folder, created and wrote two files, removed the old
        // folder, and renamed the new one.
        assert_eq!(total, 7);
        for stop in 0..total {
            let dir = TestDir::create("pki-replace-crash");
            let first = ensure(dir.path(), &names(&["a.example.lan"]), now()).unwrap();
            let crashed = ensure_with(
                dir.path(),
                &names(&["b.example.lan"]),
                now(),
                &mut crash_at(stop),
            );
            assert!(crashed.is_err(), "stop {stop}");
            assert!(
                none_or_whole(&dir.path().join("ca")).is_some(),
                "stop {stop}"
            );
            none_or_whole(&dir.path().join("server"));
            let after = ensure(dir.path(), &names(&["b.example.lan"]), now()).unwrap();
            assert_eq!(first.ca_cert, after.ca_cert, "stop {stop}");
        }
    }
}

//! The server's config file, parsed into typed values where it enters.

use std::fmt;
use std::fs::File as OpenFile;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use deployarr_core::action::{KindDefaults, ReadinessChecks, ReadinessDefaults};
use deployarr_core::agent_api::ServerUrl;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Deserializer};

use crate::pki::loopback_names;

/// The settings that the config file gives.
#[derive(Debug, Clone)]
pub struct Config {
    /// The folder that holds the database and the certificates. A relative
    /// path in the file is relative to the folder of the file.
    pub data_dir: PathBuf,
    /// Each address that the HTTPS listener binds.
    pub listen: Vec<SocketAddr>,
    /// The DNS names and IP addresses that the server certificate covers,
    /// besides the loopback names that it always covers.
    pub certificate_names: Vec<ServerName<'static>>,
    /// Whether the admin API and the web UI answer a client at any address.
    /// Off by default, so they answer only `127.0.0.1` and `::1`.
    pub admin_allow_remote: bool,
    /// The folder of the web UI's files, which `cargo xtask ui` writes. A
    /// relative path in the file is relative to the folder of the file.
    /// When the file leaves it out, it is the folder `ui` beside the
    /// server's executable.
    pub ui_dir: PathBuf,
    /// The folder whose driver packages the server reads. A relative path in
    /// the file is relative to the folder of the file. `None` when the file
    /// leaves it out, and the server then has no driver packages.
    pub driver_dir: Option<PathBuf>,
    /// The URL that agents use to reach the server, such as
    /// `https://deploy.example.lan:8443`, written without a path. The agent
    /// config file holds it. Its host is a name that the server certificate
    /// covers.
    pub server_url: Option<ServerUrl>,
    /// The readiness defaults of each image kind. A check that the file
    /// leaves out keeps the value that the server ships with.
    pub readiness: ReadinessDefaults,
    /// The `wimlib-imagex` program, which reads and exports OS images. A
    /// relative path in the file is relative to the folder of the file.
    /// When the file leaves it out, it is the bare name `wimlib-imagex`,
    /// which the operating system looks up.
    pub wimlib_imagex: PathBuf,
    /// The 7-Zip program, which reads the files of a Windows ISO. A relative
    /// path in the file is relative to the folder of the file. When the file
    /// leaves it out, it is the bare name `7z`, which the operating system
    /// looks up.
    pub seven_zip: PathBuf,
    /// The agent's executable, which a boot image build adds to the image. A
    /// relative path in the file is relative to the folder of the file. When
    /// the file leaves it out, it is `deployarr-agent.exe` beside the server's
    /// executable.
    pub agent_exe: PathBuf,
    /// The local admin account of each `ReadyToUse` deployment from WinPE.
    pub local_admin: LocalAdmin,
    /// Whether every user of the host can read the file that [`Config::load`]
    /// read. Always `false` on Windows, where the server does not check.
    pub readable_by_all: bool,
}

/// The local admin account that the config file gives. Every PC shares its
/// password until M9.
#[derive(Debug, Clone)]
pub struct LocalAdmin {
    /// `LocalAdmin` when the file leaves out `local_admin_name`.
    pub name: String,
    /// `None` when the file leaves out `local_admin_password`. A `ReadyToUse`
    /// deployment from WinPE then fails.
    pub password: Option<Password>,
}

impl Default for LocalAdmin {
    fn default() -> Self {
        Self {
            name: "LocalAdmin".to_owned(),
            password: None,
        }
    }
}

/// The local admin password. Its `Debug` output leaves the value out.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// The password in clear text.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<secret>")
    }
}

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // The error of a value that is not text would quote the value.
        String::deserialize(deserializer)
            .map(Self)
            .map_err(|_| serde::de::Error::custom("expected text in quotes"))
    }
}

/// The file as TOML gives it, before the checks.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    data_dir: PathBuf,
    listen: Vec<SocketAddr>,
    certificate_names: Vec<String>,
    #[serde(default)]
    admin_allow_remote: bool,
    ui_dir: Option<PathBuf>,
    driver_dir: Option<PathBuf>,
    server_url: Option<String>,
    #[serde(default)]
    readiness: ReadinessTables,
    wimlib_imagex: Option<PathBuf>,
    seven_zip: Option<PathBuf>,
    agent_exe: Option<PathBuf>,
    local_admin_name: Option<String>,
    local_admin_password: Option<Password>,
}

/// The `readiness` table: for each image kind, the checks that the file
/// sets.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReadinessTables {
    windows_11: ReadinessChecks,
    windows_10: ReadinessChecks,
    server: ReadinessChecks,
}

impl Config {
    /// Reads and checks the config file at `path`.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let (text, readable_by_all) =
            read(path).with_context(|| format!("read the config file {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(""));
        let config = Self::parse(&text, base)
            .with_context(|| format!("check the config file {}", path.display()))?;
        Ok(Self {
            readable_by_all,
            ..config
        })
    }

    /// Parses config text. A relative `data_dir`, `ui_dir`, `driver_dir`,
    /// `wimlib_imagex`, `seven_zip`, or `agent_exe` is joined to `base`.
    pub fn parse(text: &str, base: &Path) -> anyhow::Result<Self> {
        let file: File = toml::from_str(text).map_err(|error| parse_error(error, text))?;
        if file.listen.is_empty() {
            bail!("`listen` names no address");
        }
        let mut certificate_names = Vec::with_capacity(file.certificate_names.len());
        for name in file.certificate_names {
            let parsed = ServerName::try_from(name.clone()).map_err(|_| {
                anyhow::anyhow!(
                    "`certificate_names` holds {name:?}, which is not a DNS name or an IP address"
                )
            })?;
            certificate_names.push(parsed);
        }
        let server_url = file
            .server_url
            .map(|url| check_server_url(&url, &certificate_names))
            .transpose()?;
        Ok(Self {
            data_dir: base.join(file.data_dir),
            listen: file.listen,
            certificate_names,
            admin_allow_remote: file.admin_allow_remote,
            ui_dir: match file.ui_dir {
                Some(dir) => base.join(dir),
                None => beside_the_server("ui")?,
            },
            driver_dir: file.driver_dir.map(|dir| base.join(dir)),
            server_url,
            readiness: readiness_defaults(file.readiness),
            wimlib_imagex: program(file.wimlib_imagex, base, "wimlib-imagex"),
            seven_zip: program(file.seven_zip, base, "7z"),
            agent_exe: match file.agent_exe {
                Some(path) => base.join(path),
                None => beside_the_server("deployarr-agent.exe")?,
            },
            local_admin: check_local_admin(file.local_admin_name, file.local_admin_password)?,
            readable_by_all: false,
        })
    }
}

/// The program that a key names, or the bare name `default` when the file
/// leaves the key out.
fn program(path: Option<PathBuf>, base: &Path, default: &str) -> PathBuf {
    match path {
        // The `.` keeps a file beside the config file from reading as a bare
        // name when `base` is empty.
        Some(path) => Path::new(".").join(base).join(path),
        None => PathBuf::from(default),
    }
}

/// The text of the file at `path`, and whether every user of the host can
/// read the file.
fn read(path: &Path) -> std::io::Result<(String, bool)> {
    let file = OpenFile::open(path)?;
    #[cfg(unix)]
    let readable_by_all = {
        use std::os::unix::fs::PermissionsExt;
        file.metadata()?.permissions().mode() & 0o004 != 0
    };
    #[cfg(not(unix))]
    let readable_by_all = false;
    Ok((std::io::read_to_string(file)?, readable_by_all))
}

/// The error of a file that does not parse as [`File`]. It gives the line's
/// number and the key. It leaves out the text of the line, which `error`
/// itself would print, because the line can hold the password.
fn parse_error(mut error: toml::de::Error, text: &str) -> anyhow::Error {
    let line = error
        .span()
        .and_then(|span| text.as_bytes().get(..span.start))
        .map(|before| before.iter().filter(|byte| **byte == b'\n').count() + 1);
    error.set_input(None);
    let message = error.to_string().trim_end().replace('\n', " ");
    match line {
        Some(line) => anyhow::anyhow!("line {line}: {message}"),
        None => anyhow::anyhow!(message),
    }
}

/// The names that Windows does not take for a new account: its built-in
/// accounts, and the one that the unattend file's `Name` setting reserves.
const RESERVED_NAMES: [&str; 6] = [
    "Administrator",
    "DefaultAccount",
    "Guest",
    "HelpAssistant",
    "NONE",
    "WDAGUtilityAccount",
];

/// Checks the local admin account against the rules that
/// `docs/architecture/server.md` lists under Config file. No error quotes a
/// value, because an admin can put the password under the wrong key.
fn check_local_admin(
    name: Option<String>,
    password: Option<Password>,
) -> anyhow::Result<LocalAdmin> {
    let name = name.unwrap_or_else(|| LocalAdmin::default().name);
    if !(1..=20).contains(&name.encode_utf16().count()) {
        bail!("`local_admin_name` has 1 to 20 characters");
    }
    if name
        .chars()
        .any(|c| no_xml_text(c) || "\"/\\[]:;|=,+*?<>@%".contains(c))
    {
        bail!(
            "`local_admin_name` holds a character that Windows does not take in an account's name"
        );
    }
    if name.ends_with('.') || name.chars().all(|c| c == '.' || c == ' ') {
        bail!("`local_admin_name` ends with a period or holds only spaces");
    }
    if RESERVED_NAMES
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
    {
        bail!("`local_admin_name` is a name that Windows reserves, such as `Administrator`");
    }
    if let Some(Password(password)) = &password {
        if password.is_empty() {
            bail!("`local_admin_password` is empty");
        }
        if password.chars().any(no_xml_text) {
            bail!("`local_admin_password` holds a control character");
        }
    }
    Ok(LocalAdmin { name, password })
}

/// Whether `c` is a control character, or one of the two others that the
/// unattend file cannot hold, because XML 1.0 has no form for them.
fn no_xml_text(c: char) -> bool {
    c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}')
}

/// Reads `url` as a [`ServerUrl`], `https://` and a host with an optional
/// port, and checks that the server certificate covers the host.
fn check_server_url(
    url: &str,
    certificate_names: &[ServerName<'static>],
) -> anyhow::Result<ServerUrl> {
    let parsed: ServerUrl = url
        .parse()
        .map_err(|error| anyhow::anyhow!("`server_url` holds {url:?}. {error}"))?;
    let host = parsed.host();
    let covered = ServerName::try_from(host).is_ok_and(|name| {
        certificate_names
            .iter()
            .chain(&loopback_names())
            .any(|covered| same_name(covered, &name))
    });
    if !covered {
        bail!(
            "the host {host:?} of `server_url` is not in `certificate_names`, so an agent would refuse the server certificate"
        );
    }
    Ok(parsed)
}

/// The shipped readiness defaults, with each check that the file sets in
/// place of the shipped one.
fn readiness_defaults(tables: ReadinessTables) -> ReadinessDefaults {
    let shipped = ReadinessDefaults::default();
    ReadinessDefaults {
        windows_11: kind_defaults(tables.windows_11, shipped.windows_11),
        windows_10: kind_defaults(tables.windows_10, shipped.windows_10),
        server: kind_defaults(tables.server, shipped.server),
    }
}

fn kind_defaults(set: ReadinessChecks, shipped: KindDefaults) -> KindDefaults {
    KindDefaults {
        memory: set.memory.unwrap_or(shipped.memory),
        disk: set.disk.unwrap_or(shipped.disk),
        processor: set.processor.unwrap_or(shipped.processor),
        uefi: set.uefi.unwrap_or(shipped.uefi),
        tpm_2_0: set.tpm_2_0.unwrap_or(shipped.tpm_2_0),
        secure_boot: set.secure_boot.unwrap_or(shipped.secure_boot),
    }
}

/// Whether two names are the same, ignoring the case of a DNS name.
fn same_name(a: &ServerName<'_>, b: &ServerName<'_>) -> bool {
    match (a, b) {
        (ServerName::DnsName(a), ServerName::DnsName(b)) => {
            a.as_ref().eq_ignore_ascii_case(b.as_ref())
        }
        (ServerName::IpAddress(a), ServerName::IpAddress(b)) => a == b,
        _ => false,
    }
}

/// The path of `name` in the folder of the server's executable.
fn beside_the_server(name: &str) -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("find the server's executable")?;
    let folder = exe.parent().context("find the executable's folder")?;
    Ok(folder.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use deployarr_core::action::{CheckMode, DiskCheck, MemoryCheck, ProcessorCheck};

    const REQUIRED: &str = "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = []\n";

    #[test]
    fn a_file_with_no_readiness_table_keeps_the_shipped_defaults() {
        let config = Config::parse(REQUIRED, Path::new("")).unwrap();
        assert_eq!(config.readiness, ReadinessDefaults::default());
    }

    #[test]
    fn a_readiness_table_changes_only_the_check_that_it_sets() {
        for (kind, defaults_of) in [
            (
                "windows_11",
                (|defaults| &mut defaults.windows_11)
                    as fn(&mut ReadinessDefaults) -> &mut KindDefaults,
            ),
            ("windows_10", |defaults| &mut defaults.windows_10),
            ("server", |defaults| &mut defaults.server),
        ] {
            let text = format!(
                "{REQUIRED}[readiness.{kind}]\nmemory = {{ min_mib = 8192, mode = \"warn\" }}\n"
            );
            let config = Config::parse(&text, Path::new("")).unwrap();
            let mut expected = ReadinessDefaults::default();
            defaults_of(&mut expected).memory = MemoryCheck {
                min_mib: 8192,
                mode: CheckMode::Warn,
            };
            assert_eq!(config.readiness, expected, "{kind}");
        }
    }

    #[test]
    fn a_readiness_table_sets_every_check() {
        let text = format!(
            "{REQUIRED}[readiness.server]\n\
             memory = {{ min_mib = 512, mode = \"warn\" }}\n\
             disk = {{ min_gb = 60, mode = \"fail\" }}\n\
             processor = {{ min_cores = 4, mode = \"off\" }}\n\
             uefi = \"fail\"\ntpm_2_0 = \"off\"\nsecure_boot = \"fail\"\n"
        );
        let config = Config::parse(&text, Path::new("")).unwrap();
        assert_eq!(
            config.readiness,
            ReadinessDefaults {
                server: KindDefaults {
                    memory: MemoryCheck {
                        min_mib: 512,
                        mode: CheckMode::Warn,
                    },
                    disk: DiskCheck {
                        min_gb: 60,
                        mode: CheckMode::Fail,
                    },
                    processor: ProcessorCheck {
                        min_cores: 4,
                        mode: CheckMode::Off,
                    },
                    uefi: CheckMode::Fail,
                    tpm_2_0: CheckMode::Off,
                    secure_boot: CheckMode::Fail,
                },
                ..ReadinessDefaults::default()
            }
        );
    }

    #[test]
    fn a_wrong_readiness_table_is_refused_with_its_key() {
        for (table, key) in [
            ("[readiness.windows_12]\n", "windows_12"),
            ("[readiness.server]\ntpm = \"warn\"\n", "tpm"),
            ("[readiness.server]\nuefi = \"skip\"\n", "uefi"),
            (
                "[readiness.server.disk]\nmin_gb = 64\nmode = \"fail\"\nmin_mib = 1\n",
                "min_mib",
            ),
            (
                "[readiness.windows_11.memory]\nmode = \"fail\"\nmin_mib = \"4096\"\n",
                "min_mib",
            ),
            (
                "[readiness.windows_11.disk]\nmode = \"fail\"\nmin_gb = 64.5\n",
                "min_gb",
            ),
            (
                "[readiness.windows_11.processor]\nmode = \"fail\"\nmin_cores = -1\n",
                "min_cores",
            ),
            (
                "[readiness.windows_11]\nmemory = { mode = \"fail\" }\n",
                "min_mib",
            ),
            (
                "[readiness.windows_11]\nmemory = { min_mib = 1 }\n",
                "`mode`",
            ),
            (
                "[readiness.windows_11]\ndisk = { mode = \"fail\" }\n",
                "min_gb",
            ),
            ("[readiness.windows_11]\ndisk = { min_gb = 1 }\n", "`mode`"),
            (
                "[readiness.windows_11]\nprocessor = { mode = \"fail\" }\n",
                "min_cores",
            ),
            (
                "[readiness.windows_11]\nprocessor = { min_cores = 1 }\n",
                "`mode`",
            ),
        ] {
            let error = Config::parse(&format!("{REQUIRED}{table}"), Path::new("")).unwrap_err();
            assert!(error.to_string().contains(key), "{table}: {error}");
        }
    }

    #[test]
    fn a_whole_file_parses_into_typed_values() {
        let config = Config::parse(
            r#"
            data_dir = "data"
            listen = ["0.0.0.0:8443", "[::1]:8443"]
            certificate_names = ["deploy.example.lan", "192.0.2.10", "2001:db8::10"]
            "#,
            Path::new("etc"),
        )
        .unwrap();
        assert_eq!(config.data_dir, Path::new("etc").join("data"));
        assert_eq!(
            config.listen,
            [
                "0.0.0.0:8443".parse::<SocketAddr>().unwrap(),
                "[::1]:8443".parse().unwrap()
            ]
        );
        assert_eq!(
            config.certificate_names,
            [
                ServerName::try_from("deploy.example.lan")
                    .unwrap()
                    .to_owned(),
                ServerName::try_from("192.0.2.10").unwrap().to_owned(),
                ServerName::try_from("2001:db8::10").unwrap().to_owned(),
            ]
        );
    }

    #[test]
    fn the_admin_api_answers_only_loopback_unless_the_file_opens_it() {
        let base = "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = []\n";
        let closed = Config::parse(base, Path::new("")).unwrap();
        assert!(!closed.admin_allow_remote);
        let open =
            Config::parse(&format!("{base}admin_allow_remote = true\n"), Path::new("")).unwrap();
        assert!(open.admin_allow_remote);
    }

    #[test]
    fn the_ui_folder_is_beside_the_executable_unless_the_file_names_one() {
        let base = "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = []\n";
        let default = Config::parse(base, Path::new("etc")).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(default.ui_dir, exe.parent().unwrap().join("ui"));
        let named = Config::parse(&format!("{base}ui_dir = \"web\"\n"), Path::new("etc")).unwrap();
        assert_eq!(named.ui_dir, Path::new("etc").join("web"));
    }

    #[test]
    fn the_agent_s_executable_is_beside_the_server_s_unless_the_file_names_one() {
        let default = Config::parse(REQUIRED, Path::new("etc")).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(default.agent_exe, exe.with_file_name("deployarr-agent.exe"));
        let text = format!("{REQUIRED}agent_exe = \"bin/agent.exe\"\n");
        let named = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(named.agent_exe, Path::new("etc").join("bin/agent.exe"));
    }

    #[test]
    fn a_tool_is_looked_up_by_name_unless_the_file_gives_its_path() {
        let default = Config::parse(REQUIRED, Path::new("etc")).unwrap();
        assert_eq!(default.wimlib_imagex, Path::new("wimlib-imagex"));
        assert_eq!(default.seven_zip, Path::new("7z"));
        let absolute = std::env::temp_dir().join("wimlib-imagex");
        for (base, path, expected) in [
            ("etc", Path::new("bin/wim"), Path::new("./etc/bin/wim")),
            // Not the bare name, which the operating system would look up.
            ("", Path::new("wim"), Path::new("./wim")),
            ("etc", &absolute, &absolute),
        ] {
            let text = format!("{REQUIRED}wimlib_imagex = {path:?}\nseven_zip = {path:?}\n");
            let config = Config::parse(&text, Path::new(base)).unwrap();
            assert_eq!(config.wimlib_imagex, expected);
            assert_eq!(config.seven_zip, expected);
        }
    }

    #[test]
    fn the_file_names_one_driver_folder_or_none() {
        let config = Config::parse(REQUIRED, Path::new("etc")).unwrap();
        assert_eq!(config.driver_dir, None);
        let text = format!("{REQUIRED}driver_dir = \"drivers\"\n");
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(config.driver_dir, Some(Path::new("etc").join("drivers")));
    }

    /// The config that the systemd unit's header describes.
    #[cfg(unix)]
    #[test]
    fn the_systemd_config_keeps_its_absolute_folders() {
        let text = "data_dir = \"/var/lib/deployarr\"\nlisten = [\"127.0.0.1:8443\"]\n\
                    certificate_names = []\nui_dir = \"/usr/local/share/deployarr/ui\"\n";
        let config = Config::parse(text, Path::new("/etc/deployarr")).unwrap();
        assert_eq!(config.data_dir, Path::new("/var/lib/deployarr"));
        assert_eq!(config.ui_dir, Path::new("/usr/local/share/deployarr/ui"));
    }

    #[test]
    fn an_absolute_data_dir_stays_as_written() {
        let absolute = std::env::temp_dir().join("deployarr-data");
        let text = format!(
            "data_dir = {:?}\nlisten = [\"127.0.0.1:8443\"]\ncertificate_names = []\n",
            absolute.to_str().unwrap()
        );
        let config = Config::parse(&text, Path::new("etc")).unwrap();
        assert_eq!(config.data_dir, absolute);
    }

    #[test]
    fn the_server_url_names_a_host_that_the_certificate_covers() {
        let base = "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\n\
                    certificate_names = [\"Deploy.Example.lan\", \"192.0.2.10\", \"2001:db8::10\"]\n";
        let config = Config::parse(base, Path::new("")).unwrap();
        assert_eq!(config.server_url, None);
        for (url, stored) in [
            (
                "https://deploy.example.lan:8443",
                "https://deploy.example.lan:8443",
            ),
            ("https://DEPLOY.example.lan/", "https://DEPLOY.example.lan"),
            ("https://192.0.2.10:8443/", "https://192.0.2.10:8443"),
            ("https://[2001:db8::10]:8443", "https://[2001:db8::10]:8443"),
            ("https://localhost:8443", "https://localhost:8443"),
            ("https://[::1]:8443", "https://[::1]:8443"),
        ] {
            let config =
                Config::parse(&format!("{base}server_url = {url:?}\n"), Path::new("")).unwrap();
            assert_eq!(
                config.server_url.as_ref().map(ServerUrl::as_str),
                Some(stored),
                "{url}"
            );
        }
        for url in [
            "http://deploy.example.lan:8443",
            "https://deploy.example.lan:8443/api",
            "https://deploy.example.lan:8443?x=1",
            "https://user@deploy.example.lan:8443",
            "deploy.example.lan:8443",
            "https://other.example.lan:8443",
            "https://192.0.2.11:8443",
            "not a url",
            "",
        ] {
            let error =
                Config::parse(&format!("{base}server_url = {url:?}\n"), Path::new("")).unwrap_err();
            assert!(error.to_string().contains("server_url"), "{url}: {error}");
        }
    }

    #[test]
    fn a_file_with_no_listen_address_is_refused() {
        let error = Config::parse(
            "data_dir = \"d\"\nlisten = []\ncertificate_names = []\n",
            Path::new(""),
        )
        .unwrap_err();
        assert!(error.to_string().contains("listen"), "{error}");
    }

    #[test]
    fn a_name_that_is_neither_dns_nor_ip_is_refused() {
        let error = Config::parse(
            "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = [\"not a name\"]\n",
            Path::new(""),
        )
        .unwrap_err();
        assert!(error.to_string().contains("not a name"), "{error}");
    }

    #[test]
    fn an_unknown_or_missing_key_is_refused() {
        for text in [
            "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\ncertificate_names = []\nport = 1\n",
            "data_dir = \"d\"\nlisten = [\"127.0.0.1:1\"]\n",
            "data_dir = \"d\"\nlisten = [\"not an address\"]\ncertificate_names = []\n",
        ] {
            assert!(Config::parse(text, Path::new("")).is_err(), "{text}");
        }
    }

    const PASSWORD: &str = "hunter2-Sw0rdfish";

    /// The config with these lines after the required keys.
    fn with_keys(keys: &str) -> anyhow::Result<Config> {
        Config::parse(&format!("{REQUIRED}{keys}\n"), Path::new(""))
    }

    #[test]
    fn the_local_admin_has_a_default_name_and_no_default_password() {
        let default = with_keys("").unwrap().local_admin;
        assert_eq!(default.name, "LocalAdmin");
        assert_eq!(default.password, None);

        let keys =
            format!("local_admin_name = \"Help Desk\"\nlocal_admin_password = \"{PASSWORD}\"");
        let set = with_keys(&keys).unwrap().local_admin;
        assert_eq!(set.name, "Help Desk");
        assert_eq!(set.password.unwrap().expose(), PASSWORD);
    }

    #[test]
    fn a_local_admin_name_that_windows_does_not_accept_is_refused() {
        for name in [
            "Administrator",
            "ADMINISTRATOR",
            "Guest",
            "none",
            "",
            "  ",
            "...",
            "admin.",
            "a/b",
            "a\\b",
            "a@b",
            "a%b",
            "a\"b",
            "a\tb",
            "a\u{ffff}b",
            "abcdefghijklmnopqrstu",
        ] {
            let name = toml::Value::from(name).to_string();
            let error = with_keys(&format!("local_admin_name = {name}")).unwrap_err();
            assert!(
                error.to_string().contains("local_admin_name"),
                "{name}: {error}"
            );
        }
        for name in ["abcdefghijklmnopqrst", "Jos\u{e9}", "it-admin_1"] {
            let config = with_keys(&format!("local_admin_name = \"{name}\"")).unwrap();
            assert_eq!(config.local_admin.name, name);
        }
    }

    #[test]
    fn an_empty_password_or_one_with_a_control_character_is_refused() {
        for escape in [
            "\\n", "\\t", "\\r", "\\u0000", "\\u007F", "\\u0085", "\\uFFFE",
        ] {
            let keys = format!("local_admin_password = \"{PASSWORD}{escape}\"");
            let error = format!("{:?}", with_keys(&keys).unwrap_err());
            assert!(error.contains("local_admin_password"), "{escape}: {error}");
            assert!(!error.contains(PASSWORD), "{escape}: {error}");
        }
        let error = with_keys("local_admin_password = \"\"").unwrap_err();
        assert!(error.to_string().contains("is empty"), "{error}");
    }

    /// The errors name the line and hold nothing of its value.
    #[test]
    fn an_error_about_the_file_never_holds_the_password() {
        for (keys, expected) in [
            // A misspelled key.
            (
                "local_admin_pasword = \"PASSWORD\"".to_owned(),
                "local_admin_pasword",
            ),
            (
                "local_admin_password = \"PASSWORD\"\nlocal_admin_nam = \"x\"".to_owned(),
                "local_admin_nam",
            ),
            // A misspelled key on the line of the password.
            (
                "readiness = { local_admin_password = \"PASSWORD\" }".to_owned(),
                "local_admin_password",
            ),
            // The value of another type.
            (
                "local_admin_password = [\"PASSWORD\"]".to_owned(),
                "in `local_admin_password`",
            ),
            (
                "local_admin_password = { PASSWORD = 1 }".to_owned(),
                "in `local_admin_password`",
            ),
            (
                "local_admin_password = 20261230".to_owned(),
                "in `local_admin_password`",
            ),
            (
                "local_admin_password = 2026-12-30".to_owned(),
                "in `local_admin_password`",
            ),
            (
                "local_admin_password = 20261230202612302026123020261230".to_owned(),
                "line 4",
            ),
            // Text that TOML does not parse.
            ("local_admin_password = PASSWORD".to_owned(), "line 4"),
            ("local_admin_password = \"PASSWORD".to_owned(), "line 4"),
            (
                "local_admin_password = \"a\"PASSWORD\"".to_owned(),
                "line 4",
            ),
            ("local_admin_password = \"\\PASSWORD\"".to_owned(), "line 4"),
            (
                "local_admin_password = \"\\qPASSWORD\"".to_owned(),
                "line 4",
            ),
            ("local_admin_password: PASSWORD".to_owned(), "line 4"),
            ("local_admin_password \"PASSWORD\"".to_owned(), "line 4"),
            (
                "local_admin_password = \"PASSWORD\"\nlocal_admin_password = \"PASSWORD\""
                    .to_owned(),
                "line 5",
            ),
            // The password under the other key.
            (
                "local_admin_name = \"PASSWORD!@\"".to_owned(),
                "local_admin_name",
            ),
        ] {
            let keys = keys.replace("PASSWORD", PASSWORD);
            let error = with_keys(&keys).unwrap_err();
            let error = format!("{error:#} {error:?}");
            assert!(error.contains(expected), "{keys}: {error}");
            for secret in [PASSWORD, "hunter2", "20261230", "2026-12-30"] {
                assert!(!error.contains(secret), "{keys}: {error}");
            }
        }
    }

    #[test]
    fn the_debug_text_of_the_config_masks_the_password() {
        let config = with_keys(&format!("local_admin_password = \"{PASSWORD}\"")).unwrap();
        for text in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(text.contains("<secret>"), "{text}");
            assert!(!text.contains(PASSWORD), "{text}");
        }
    }
}

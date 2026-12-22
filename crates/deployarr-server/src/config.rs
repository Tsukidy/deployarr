//! The server's config file, parsed into typed values where it enters.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use axum::http::Uri;
use rustls::pki_types::ServerName;
use serde::Deserialize;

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
    /// The URL that agents use to reach the server, such as
    /// `https://deploy.example.lan:8443`, written without a path. The agent
    /// config file holds it. Its host is a name that the server certificate
    /// covers.
    pub server_url: Option<String>,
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
    server_url: Option<String>,
}

impl Config {
    /// Reads and checks the config file at `path`.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read the config file {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(""));
        Self::parse(&text, base)
            .with_context(|| format!("check the config file {}", path.display()))
    }

    /// Parses config text. A relative `data_dir` or `ui_dir` is joined to
    /// `base`.
    pub fn parse(text: &str, base: &Path) -> anyhow::Result<Self> {
        let file: File = toml::from_str(text)?;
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
                None => default_ui_dir()?,
            },
            server_url,
        })
    }
}

/// Checks that `url` is `https://` and a host with an optional port, and
/// that the server certificate covers the host. Returns it without a
/// trailing `/`.
fn check_server_url(
    url: &str,
    certificate_names: &[ServerName<'static>],
) -> anyhow::Result<String> {
    let form = "`server_url` is `https://` and a host with an optional port, such as `https://deploy.example.lan:8443`";
    let uri: Uri = url
        .parse()
        .map_err(|_| anyhow::anyhow!("`server_url` holds {url:?}. {form}"))?;
    let authority = match (uri.scheme_str(), uri.authority()) {
        (Some("https"), Some(authority))
            if !authority.as_str().contains('@')
                && matches!(uri.path(), "" | "/")
                && uri.query().is_none()
                && !url.ends_with('?') =>
        {
            authority
        }
        _ => bail!("`server_url` holds {url:?}. {form}"),
    };
    let host = authority.host();
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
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
    Ok(format!("https://{authority}"))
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

/// The folder `ui` beside the server's executable.
fn default_ui_dir() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("find the server's executable")?;
    let folder = exe.parent().context("find the executable's folder")?;
    Ok(folder.join("ui"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(config.server_url.as_deref(), Some(stored), "{url}");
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
}

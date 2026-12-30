//! The serde forms of the agent API, which the server writes and the agent
//! reads, so both share these types: the registration and its answer, the
//! content manifest, the deployment's credential, its events and result,
//! and the agent config file.
//!
//! The agent registers with a [`Registration`], which holds the PC's
//! identity facts, and optionally its other [`Facts`]. The server answers
//! with a [`RegisterAnswer`]. A [`Registered`] answer holds the deployment's
//! ID, its program, its variables, its content [`ManifestEntry`]s, its
//! [`DriverPackage`]s, its OS images as [`ImageEntry`]s, and its
//! [`Credential`], which the agent sends with each later call on the agent
//! API.
//!
//! While the deployment runs, the agent sends its events in an
//! [`EventBatch`], a heartbeat every [`HEARTBEAT_INTERVAL_SECS`], and at the
//! end its [`DeploymentResult`].
//!
//! The agent reads its [`AgentConfig`] file, which holds the [`ServerUrl`]
//! and the [`CaCertificate`] that it trusts.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::net::{Ipv4Addr, Ipv6Addr};
use core::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::action::{ActionKind, ContentRef, OsImageRef};
use crate::deployment::DeploymentId;
use crate::image::InstallationType;
use crate::lookup::IdentityFact;
use crate::program::Program;
use crate::prompt::{Answers, PromptSpec};
use crate::relative_path::{RelativePath, RelativePathError, check_relative_path};
use crate::sequence::NodeId;
use crate::store::Vars;
use crate::validated_string::validated_string;

mod facts;

pub use facts::{
    Adapter, AgentEnvironment, ChassisType, Device, Disk, Facts, FirmwareType, TpmVersion,
};

/// A SHA-256 hash. It is written as 64 lowercase hex digits, the name of its
/// blob in the server's content store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    /// The hash whose bytes are `bytes`. The crate does no hashing, so the
    /// caller hashes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(f, &self.0)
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

impl core::error::Error for Sha256Error {}

impl FromStr for Sha256 {
    type Err = Sha256Error;

    /// Accepts lowercase hex digits only, so each blob has one name.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse_hex(text).map(Self).ok_or(Sha256Error)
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

/// One file of a deployment's content: the `ContentRef` that a step names,
/// and the blob that the server's content library mapped it to when the
/// server planned the deployment.
///
/// It is written as `{"content", "sha256", "size"}`, where `size` counts
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    pub content: ContentRef,
    pub sha256: Sha256,
    pub size: u64,
}

/// An OS image that an `apply_os_image` step of the program names, as the
/// server held it when it planned the deployment. The agent downloads the
/// image as one blob.
///
/// It is written as `{"name", "sha256", "size", "installation_type", "build",
/// "edition_id", "recovery_partition_size"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageEntry {
    /// The name in the step. No two images of a deployment have the same
    /// name.
    pub name: OsImageRef,
    /// The blob, a WIM that holds this edition alone.
    pub sha256: Sha256,
    /// The size of that WIM in bytes.
    pub size: u64,
    pub installation_type: InstallationType,
    /// The build in the image's XML, such as 26100.
    pub build: u32,
    /// `None`, written as `null`, when the image has no edition ID. Such an
    /// image counts as Home.
    pub edition_id: Option<String>,
    /// The size in bytes of the Recovery partition that the image needs.
    /// `None`, written as `null`, when the server holds no size for it, such
    /// as for an image with no `winre.wim`.
    pub recovery_partition_size: Option<u64>,
}

/// A driver package that the server froze for a deployment, with each of its
/// files. The agent downloads each file as one blob.
///
/// It is written as `{"name", "files": [{"path", "sha256", "size"}]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverPackage {
    /// The server's scan stores no two packages whose names differ only in
    /// case.
    pub name: DriverPackageName,
    /// The package's files, by path.
    pub files: Vec<DriverFile>,
}

validated_string! {
    /// The name of a [`DriverPackage`]: its folder in the server's driver
    /// folder, as a [`RelativePath`], or `.` for the driver folder itself.
    #[derive(PartialEq, Eq, Hash)]
    DriverPackageName, RelativePathError, check_driver_package_name
}

fn check_driver_package_name(text: &str) -> Result<(), RelativePathError> {
    if text == "." {
        return Ok(());
    }
    check_relative_path(text)
}

/// One file of a [`DriverPackage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverFile {
    /// The path inside the package. The server's scan stores no package with
    /// two paths that clash on Windows because they differ only in case.
    pub path: RelativePath,
    pub sha256: Sha256,
    /// The size in bytes.
    pub size: u64,
}

/// The secret that proves a call on the agent API comes from the
/// deployment's own agent.
///
/// It is 32 random bytes, written as 64 lowercase hex digits. The server
/// makes one for each deployment, returns it once in the registration's
/// answer, and keeps only its SHA-256. The agent sends it in the
/// `Authorization` header as `Bearer <credential>`.
///
/// Its `Debug` output leaves the value out, so a log line that prints it
/// with `{:?}` does not leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential([u8; 32]);

impl Credential {
    /// The credential whose bytes are `bytes`. The crate does no I/O, so the
    /// caller gathers the random bytes.
    pub const fn from_random_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The text that the agent sends, 64 lowercase hex digits.
    pub fn expose(&self) -> String {
        use core::fmt::Write;

        let mut text = String::with_capacity(64);
        for byte in self.0 {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential(..)")
    }
}

/// Text that is not a credential's 64 lowercase hex digits. It holds none of
/// the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialError;

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a deployment's credential is 64 lowercase hex digits")
    }
}

impl core::error::Error for CredentialError {}

impl FromStr for Credential {
    type Err = CredentialError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse_hex(text).map(Self).ok_or(CredentialError)
    }
}

impl Serialize for Credential {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.expose())
    }
}

impl<'de> Deserialize<'de> for Credential {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// What the agent sends to register: the PC's identity facts, and optionally
/// its other facts, the environment that the agent runs in, and what the
/// technician typed at the prompt of a [`RegisterAnswer::Prompt`].
///
/// It is written as `{"identity": [{"kind": "mac", "value":
/// "00:15:5D:01:02:03"}]}`. In M2 the server matches only the `mac` facts
/// against its pre-staged records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub identity: Vec<IdentityFact>,
    /// `None` when the agent gathers no other facts, as M2's agent does. The
    /// field is then left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<Facts>,
    /// `None` when the agent does not say, as M2's agent does. The field is
    /// then left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<AgentEnvironment>,
    /// The technician's answers to the prompt that the server sent. Empty in
    /// the first registration, and the field is then left out. Its `Debug`
    /// text holds no answer.
    #[serde(default, skip_serializing_if = "Answers::is_empty")]
    pub answers: Answers,
}

/// The server's answer to a [`Registration`].
///
/// It is written in serde's externally tagged form, such as
/// `{"registered": {...}}`, `{"failed": {...}}`, `"no_match"`,
/// `{"ambiguous": {"macs": [...]}}`, `{"running": {"deployment_id"}}`,
/// `{"prompt": {"spec": {...}, "error"}}`, or
/// `{"unreadable": {"path", "message"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegisterAnswer {
    /// The PC has a running deployment. The agent runs its program.
    Registered(Registered),
    /// The server created the deployment and stored it as Failed before the
    /// PC's disk changed, such as when a sequence default fails. A
    /// registration that fails the same way from the same inputs gets the
    /// same deployment again.
    Failed(FailedDeployment),
    /// No pre-staged record matches a usable fact, and the server created no
    /// deployment.
    NoMatch,
    /// Records match more than one of the PC's MAC addresses, and the server
    /// created no deployment.
    Ambiguous {
        /// Each MAC address that a record matches, as the server writes it.
        macs: Vec<String>,
    },
    /// The PC has a running deployment whose agent has already made a call
    /// with its credential. The server sends no new credential, so the
    /// agent keeps the one it stored.
    Running { deployment_id: DeploymentId },
    /// The server needs typed input before it can plan, and created no
    /// deployment. The agent shows the prompt and registers again with the
    /// [`Answers`].
    Prompt {
        spec: PromptSpec,
        /// Why the server refused the answers of this registration. `None`,
        /// and left out, when it held none. It holds no answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The registration's JSON does not parse, or it answers a field that no
    /// prompt has. `path` names the field.
    Unreadable { path: String, message: String },
}

/// A running deployment, as the server sends it to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    /// The ID that the server gave the deployment, a version 4 UUID.
    pub deployment_id: DeploymentId,
    /// The compiled program of the task sequence version that the server
    /// pinned.
    pub program: Program,
    /// The variables that the server applied: the PC's facts, the pre-staged
    /// record's variables, then the sequence's defaults.
    pub variables: Vars,
    /// Each `ContentRef` of the program, with the blob that the server froze
    /// for it.
    pub manifest: Vec<ManifestEntry>,
    /// The driver packages that the server froze for the program's
    /// `apply_drivers` step, by name. Empty for a program with no such step.
    /// An empty list is left out, so an agent that does not know the field
    /// reads the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drivers: Vec<DriverPackage>,
    /// Each OS image that the program's `apply_os_image` steps name, once
    /// each, in the order that the program first names it. Empty for a
    /// program with no such step. An empty list is left out, as in `drivers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageEntry>,
    pub credential: Credential,
}

/// A deployment that the server stored as Failed when it created it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailedDeployment {
    pub deployment_id: DeploymentId,
    /// Why it failed. It holds no variable's value.
    pub error: String,
}

/// How often the agent sends a heartbeat while it runs a deployment, in
/// seconds. The server records the time of the last one.
pub const HEARTBEAT_INTERVAL_SECS: u64 = 60;

/// A batch of a deployment's events, as the agent sends them.
///
/// It is written as `{"events": [{"number": 1, "event": {...}}]}`. Each
/// event carries the number that the agent gave it, so the server stores a
/// batch that the agent sends twice once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventBatch {
    pub events: Vec<NumberedEvent>,
}

/// An event with the number that the agent gave it. No two events of one
/// deployment have the same number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberedEvent {
    pub number: u64,
    pub event: Event,
}

/// Something that happened in a deployment: a step start, a step end, or a
/// log line, as the engine reports them.
///
/// It is written in serde's externally tagged form, such as
/// `{"step_start": {"node", "kind", "templates"}}`, `{"step_end": {"node",
/// "end"}}`, or `{"log": {"node", "severity", "text"}}`. The engine redacts
/// every text before the agent sends it, so no event holds a secret value.
///
/// The agent shortens the text of an event that is too large to send, and
/// marks it with `"truncated": true`. The field is written only then, so an
/// event without it, such as each one stored before the field existed, reads
/// as whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// A step whose condition holds starts. A second start for a node is
    /// the same step starting again, such as after a crash.
    StepStart {
        node: NodeId,
        kind: ActionKind,
        /// The step's templates before substitution.
        templates: Vec<String>,
        /// Whether the agent left out the end of `templates`.
        #[serde(default, skip_serializing_if = "core::ops::Not::not")]
        truncated: bool,
    },
    /// A step ends.
    StepEnd { node: NodeId, end: StepEnd },
    /// A line of text about a step or a group.
    Log {
        node: NodeId,
        severity: Severity,
        text: String,
        /// Whether the agent left out the end of `text`.
        #[serde(default, skip_serializing_if = "core::ops::Not::not")]
        truncated: bool,
    },
}

/// How a step ended. It is written as `"succeeded"`, `{"failed":
/// {"reason"}}`, or `{"reboot": {"rerun"}}`. A failure's reason that the agent
/// shortened carries `"truncated": true`, as [`Event`] says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StepEnd {
    Succeeded,
    /// The step failed. `reason` is the failure's message.
    Failed {
        reason: String,
        /// Whether the agent left out the end of `reason`.
        #[serde(default, skip_serializing_if = "core::ops::Not::not")]
        truncated: bool,
    },
    /// The step asked for a reboot. With `rerun` false the step succeeded.
    /// With `rerun` true it runs again after the reboot.
    Reboot {
        rerun: bool,
    },
}

/// How serious a log line is: CMTrace's line types 1, 2, and 3. It is
/// written as `"info"`, `"warning"`, or `"error"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// How a deployment ended, as the agent reports it. Both are final, so the
/// server keeps the first result that it records.
///
/// It is written as `"succeeded"` or `{"failed": {"reason"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum DeploymentResult {
    Succeeded,
    /// The deployment failed. `reason` says why, redacted as the events
    /// are.
    Failed {
        reason: String,
    },
}

/// The agent config file: how the agent reaches the server, and the CA
/// certificate that it trusts.
///
/// The server writes it as TOML, `deployarr-agent install` copies it onto the
/// PC, and M3's boot image carries the same file. Reading the file checks
/// both values, so a file that someone edited by hand or another tool wrote
/// is refused when it breaks a rule.
///
/// ```toml
/// server_url = "https://deploy.example.lan:8443"
/// ca_certificate = """
/// -----BEGIN CERTIFICATE-----
/// ...
/// -----END CERTIFICATE-----
/// """
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// The server's URL. The agent API's routes are under it.
    pub server_url: ServerUrl,
    /// The server's private CA certificate. The agent trusts it and nothing
    /// else.
    pub ca_certificate: CaCertificate,
}

/// The URL that agents use to reach the server: `https://` and a host with
/// an optional port, such as `https://deploy.example.lan:8443`.
///
/// The host is a DNS name, an IPv4 address, or an IPv6 address in brackets.
/// The URL has no path, query, fragment, or user info. A trailing `/` is
/// allowed and dropped, so the text is always `https://` and the host and
/// port. The server also checks that its certificate covers the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUrl(String);

impl ServerUrl {
    /// The URL, `https://` and the host with its optional port.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host, without the brackets of an IPv6 address.
    pub fn host(&self) -> &str {
        let authority = &self.0[HTTPS.len()..];
        match authority.strip_prefix('[') {
            Some(bracketed) => bracketed
                .split_once(']')
                .map_or(bracketed, |(host, _)| host),
            None => authority
                .split_once(':')
                .map_or(authority, |(host, _)| host),
        }
    }
}

const HTTPS: &str = "https://";

impl fmt::Display for ServerUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Text that is not `https://` and a host with an optional port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerUrlError;

impl fmt::Display for ServerUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a server URL is `https://` and a host with an optional port, with no path, \
             such as `https://deploy.example.lan:8443`",
        )
    }
}

impl core::error::Error for ServerUrlError {}

impl FromStr for ServerUrl {
    type Err = ServerUrlError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let rest = text.strip_prefix(HTTPS).ok_or(ServerUrlError)?;
        let authority = rest.strip_suffix('/').unwrap_or(rest);
        let (host_ok, port) = match authority.strip_prefix('[') {
            Some(bracketed) => {
                let (host, port) = bracketed.split_once(']').ok_or(ServerUrlError)?;
                (host.parse::<Ipv6Addr>().is_ok(), port)
            }
            None => {
                let (host, port) =
                    authority.split_at(authority.find(':').unwrap_or(authority.len()));
                (host.parse::<Ipv4Addr>().is_ok() || is_dns_name(host), port)
            }
        };
        let port_ok = port.is_empty()
            || port.strip_prefix(':').is_some_and(|digits| {
                !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && digits.parse::<u16>().is_ok()
            });
        if host_ok && port_ok {
            Ok(Self(format!("{HTTPS}{authority}")))
        } else {
            Err(ServerUrlError)
        }
    }
}

/// Whether `host` is a DNS name: dot-separated labels of ASCII letters,
/// digits, and hyphens, none empty or longer than 63, and none that starts
/// or ends with a hyphen.
fn is_dns_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Serialize for ServerUrl {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ServerUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A CA certificate in PEM form: one `CERTIFICATE` block, with only base64
/// text between its `BEGIN` and `END` lines.
///
/// The crate does no X.509 parsing, so the agent's TLS library checks the
/// certificate itself when it loads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaCertificate(String);

impl CaCertificate {
    /// The PEM text, as the file holds it.
    pub fn pem(&self) -> &str {
        &self.0
    }
}

const PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";
const PEM_END: &str = "-----END CERTIFICATE-----";

/// Text that is not one PEM `CERTIFICATE` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaCertificateError;

impl fmt::Display for CaCertificateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a CA certificate is one PEM block from `-----BEGIN CERTIFICATE-----` \
             to `-----END CERTIFICATE-----`",
        )
    }
}

impl core::error::Error for CaCertificateError {}

impl FromStr for CaCertificate {
    type Err = CaCertificateError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let body = text
            .trim()
            .strip_prefix(PEM_BEGIN)
            .and_then(|rest| rest.strip_suffix(PEM_END))
            .ok_or(CaCertificateError)?;
        let base64 = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
        let is_block = body.bytes().any(base64)
            && body
                .bytes()
                .all(|b| base64(b) || matches!(b, b'\r' | b'\n'));
        if is_block {
            Ok(Self(text.into()))
        } else {
            Err(CaCertificateError)
        }
    }
}

impl Serialize for CaCertificate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CaCertificate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    for byte in bytes {
        write!(f, "{byte:02x}")?;
    }
    Ok(())
}

/// Reads 32 bytes from 64 lowercase hex digits.
fn parse_hex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0; 32];
    for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Some(bytes)
}

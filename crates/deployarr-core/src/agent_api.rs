//! The serde forms of the agent API, which the server writes and the agent
//! reads, so both share these types: the registration and its answer, the
//! content manifest, the deployment's credential, and the agent config file.
//!
//! The agent registers with a [`Registration`], which holds the PC's
//! identity facts. The server answers with a [`RegisterAnswer`]. A
//! [`Registered`] answer holds the deployment's ID, its program, its
//! variables, its content [`ManifestEntry`]s, and its [`Credential`], which
//! the agent sends with each later call on the agent API.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::action::ContentRef;
use crate::lookup::IdentityFact;
use crate::program::Program;
use crate::store::Vars;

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

/// What the agent sends to register: the PC's identity facts.
///
/// It is written as `{"identity": [{"kind": "mac", "value":
/// "00:15:5D:01:02:03"}]}`. In M2 the server matches only the `mac` facts
/// against its pre-staged records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub identity: Vec<IdentityFact>,
}

/// The server's answer to a [`Registration`].
///
/// It is written in serde's externally tagged form, such as
/// `{"registered": {...}}`, `{"failed": {...}}`, `"no_match"`,
/// `{"ambiguous": {"macs": [...]}}`, or `{"unreadable": {"path",
/// "message"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegisterAnswer {
    /// The PC has a running deployment. The agent runs its program.
    Registered(Registered),
    /// The server created the deployment and stored it as Failed before the
    /// PC's disk changed, such as when a sequence default fails.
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
    /// The registration's JSON does not parse. `path` names the field.
    Unreadable { path: String, message: String },
}

/// A running deployment, as the server sends it to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    /// The ID that the server gave the deployment, a version 4 UUID.
    #[serde(deserialize_with = "crate::guid::deserialize")]
    pub deployment_id: Uuid,
    /// The compiled program of the task sequence version that the server
    /// pinned.
    pub program: Program,
    /// The variables that the server applied: the pre-staged record's, then
    /// the sequence's defaults.
    pub variables: Vars,
    /// Each `ContentRef` of the program, with the blob that the server froze
    /// for it.
    pub manifest: Vec<ManifestEntry>,
    pub credential: Credential,
}

/// A deployment that the server stored as Failed when it created it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailedDeployment {
    #[serde(deserialize_with = "crate::guid::deserialize")]
    pub deployment_id: Uuid,
    /// Why it failed. It holds no variable's value.
    pub error: String,
}

/// The agent config file: how the agent reaches the server, and the CA
/// certificate that it trusts.
///
/// The server writes it as TOML, `deployarr-agent install` copies it onto the
/// PC, and M3's boot image carries the same file.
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
    /// The server's URL, such as `https://deploy.example.lan:8443`. The agent
    /// API's routes are under it.
    pub server_url: String,
    /// The server's private CA certificate in PEM form. The agent trusts it
    /// and nothing else.
    pub ca_certificate: String,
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

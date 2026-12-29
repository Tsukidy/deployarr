//! The set that an image belongs to, the facts that the server stores with each
//! OS image, the image kind that they give, and the image that makes a sequence
//! count as Server.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::action::{Action, BuiltinAction, OsImageRef};
use crate::sequence::{AuthoredSequence, Group, Node};

/// An edition's installation type, from the `INSTALLATIONTYPE` element of the
/// image's XML. Only the types of the installed set have a value. The server
/// refuses an edition with any other type.
///
/// It is written in snake case: `client`, `server`, or `server_core`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationType {
    /// `Client`.
    Client,
    /// `Server`.
    Server,
    /// `Server Core`.
    ServerCore,
}

impl InstallationType {
    /// Reads the text of the `INSTALLATIONTYPE` element. Any text but
    /// `Client`, `Server`, or `Server Core` has no installation type, and so
    /// no image kind.
    pub fn from_xml(text: &str) -> Option<Self> {
        match text {
            "Client" => Some(Self::Client),
            "Server" => Some(Self::Server),
            "Server Core" => Some(Self::ServerCore),
            _ => None,
        }
    }

    /// Whether an edition of this type is a Server image: `Server` or
    /// `Server Core`.
    pub fn is_server(self) -> bool {
        match self {
            Self::Server | Self::ServerCore => true,
            Self::Client => false,
        }
    }

    /// The text of the `INSTALLATIONTYPE` element.
    pub fn as_xml(self) -> &'static str {
        match self {
            Self::Client => "Client",
            Self::Server => "Server",
            Self::ServerCore => "Server Core",
        }
    }
}

impl fmt::Display for InstallationType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_xml())
    }
}

/// One of the three kinds that each edition of the installed set belongs to.
/// The kind picks the defaults of the readiness check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImageKind {
    /// `Client` at build 22000 or later.
    Windows11,
    /// `Client` below build 22000.
    Windows10,
    /// `Server` or `Server Core`.
    Server,
}

impl ImageKind {
    /// The build of Windows 11 version 21H2, the first Windows 11 release.
    pub const FIRST_WINDOWS_11_BUILD: u32 = 22000;

    /// The kind of an edition with this installation type and build. The
    /// build is the one in the image's XML.
    pub fn of(installation_type: InstallationType, build: u32) -> Self {
        match installation_type {
            InstallationType::Server | InstallationType::ServerCore => Self::Server,
            InstallationType::Client if build >= Self::FIRST_WINDOWS_11_BUILD => Self::Windows11,
            InstallationType::Client => Self::Windows10,
        }
    }
}

impl fmt::Display for ImageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Windows11 => "Windows 11",
            Self::Windows10 => "Windows 10",
            Self::Server => "Server",
        })
    }
}

/// What the server stores with an exported image that the rules read.
///
/// It is written as `{"installation_type": "client", "build": 26100}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageFacts {
    pub installation_type: InstallationType,
    /// The build in the image's XML, such as 26100.
    pub build: u32,
}

impl ImageFacts {
    pub fn kind(&self) -> ImageKind {
        ImageKind::of(self.installation_type, self.build)
    }
}

/// The values that the server reads from one `IMAGE` element of a WIM's XML, as
/// the XML writes them. A value that the element lacks is `None`.
///
/// [`ImageValues::classify`] decides which set the image belongs to. The rules
/// are in `docs/architecture/supported-windows-releases.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageValues<'a> {
    /// `ARCH`.
    pub arch: Option<&'a str>,
    /// `MAJOR` under `VERSION`.
    pub major: Option<&'a str>,
    /// `MINOR` under `VERSION`.
    pub minor: Option<&'a str>,
    /// `BUILD` under `VERSION`.
    pub build: Option<&'a str>,
    /// `INSTALLATIONTYPE`.
    pub installation_type: Option<&'a str>,
    /// `EDITIONID`. No set needs it.
    pub edition_id: Option<&'a str>,
}

/// The `ARCH` of an x64 image, `PROCESSOR_ARCHITECTURE_AMD64`.
const X64_ARCH: u32 = 9;
/// The version that each image in either set reports.
const MAJOR: u32 = 10;
const MINOR: u32 = 0;
/// The `INSTALLATIONTYPE` of a WinPE image.
const WINPE_TYPE: &str = "WindowsPE";

impl ImageValues<'_> {
    /// Decides whether the image is an edition of the installed set or a WinPE
    /// base. Any other image is refused. Pure.
    pub fn classify(&self) -> Result<ImageSet, ImageRefusal> {
        self.check().map_err(|reason| {
            let found = |value: Option<&str>| value.unwrap_or("(missing)").to_string();
            ImageRefusal {
                arch: found(self.arch),
                version: [self.major, self.minor, self.build].map(found).join("."),
                installation_type: found(self.installation_type),
                reason,
            }
        })
    }

    fn check(&self) -> Result<ImageSet, RefusalReason> {
        let text = self
            .installation_type
            .ok_or(RefusalReason::Missing(ImageValue::InstallationType))?;
        // `None` is the WinPE set.
        let installation_type = match InstallationType::from_xml(text) {
            None if text == WINPE_TYPE => None,
            None => return Err(RefusalReason::InstallationType),
            found => found,
        };
        let arch = number(ImageValue::Arch, self.arch)?;
        let major = number(ImageValue::Major, self.major)?;
        let minor = number(ImageValue::Minor, self.minor)?;
        let build = number(ImageValue::Build, self.build)?;

        if arch != X64_ARCH {
            return Err(RefusalReason::Arch);
        }
        if (major, minor) != (MAJOR, MINOR) {
            return Err(RefusalReason::Version);
        }
        let first_build = match installation_type {
            Some(InstallationType::Client) => 10240,
            Some(InstallationType::Server | InstallationType::ServerCore) => 14393,
            None => 26100,
        };
        if build < first_build {
            return Err(RefusalReason::Build { first_build });
        }
        Ok(match installation_type {
            Some(installation_type) => ImageSet::Edition(Edition {
                facts: ImageFacts {
                    installation_type,
                    build,
                },
                edition_id: self.edition_id.filter(|id| !id.is_empty()).map(Into::into),
            }),
            None => ImageSet::WinPeBase(WinPeBase { build }),
        })
    }
}

fn number(value: ImageValue, text: Option<&str>) -> Result<u32, RefusalReason> {
    text.ok_or(RefusalReason::Missing(value))?
        .parse()
        .map_err(|_| RefusalReason::NotANumber(value))
}

/// The set that an image belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSet {
    /// The image is in the installed set, so a deployment can install it.
    Edition(Edition),
    /// The image is in the WinPE set.
    WinPeBase(WinPeBase),
}

impl ImageSet {
    /// The edition, for a caller that imports OS images. A WinPE base is
    /// refused with the values that it has.
    pub fn into_edition(self) -> Result<Edition, ImageRefusal> {
        match self {
            Self::Edition(edition) => Ok(edition),
            Self::WinPeBase(base) => Err(ImageRefusal::wrong_set(
                base.build,
                WINPE_TYPE,
                RefusalReason::NotAnEdition,
            )),
        }
    }

    /// The WinPE base, for a caller that imports one. An edition is refused
    /// with the values that it has.
    pub fn into_winpe_base(self) -> Result<WinPeBase, ImageRefusal> {
        match self {
            Self::WinPeBase(base) => Ok(base),
            Self::Edition(Edition { facts, .. }) => Err(ImageRefusal::wrong_set(
                facts.build,
                facts.installation_type.as_xml(),
                RefusalReason::NotAWinPeBase,
            )),
        }
    }
}

/// An edition of the installed set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edition {
    pub facts: ImageFacts,
    /// The text of the `EDITIONID` element, or `None` when the image has no
    /// such element or an empty one.
    pub edition_id: Option<String>,
}

/// An image of the WinPE set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinPeBase {
    /// The build in the image's XML, such as 26100.
    pub build: u32,
}

/// Why an image is refused, with the values that were found, as the image's XML
/// writes them. A value that the XML lacks is `(missing)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRefusal {
    pub arch: String,
    /// The version with its build, such as `10.0.26100`.
    pub version: String,
    pub installation_type: String,
    pub reason: RefusalReason,
}

impl ImageRefusal {
    /// The refusal of an image that is in the other set, so its architecture
    /// and version are the ones that both sets need.
    fn wrong_set(build: u32, installation_type: &str, reason: RefusalReason) -> Self {
        Self {
            arch: X64_ARCH.to_string(),
            version: format!("{MAJOR}.{MINOR}.{build}"),
            installation_type: installation_type.into(),
            reason,
        }
    }
}

impl fmt::Display for ImageRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The values come from the image, so their control characters are
        // escaped.
        write!(
            f,
            "the image has architecture `{}`, version `{}`, and installation type `{}`, and {}",
            self.arch.escape_debug(),
            self.version.escape_debug(),
            self.installation_type.escape_debug(),
            self.reason
        )
    }
}

impl core::error::Error for ImageRefusal {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// The image has no such value, and the check needs it.
    Missing(ImageValue),
    /// The value's text is not a number that the check can read.
    NotANumber(ImageValue),
    /// No set names the installation type.
    InstallationType,
    /// The image is not x64.
    Arch,
    /// The version is not 10.0.
    Version,
    /// The build is below the first build of the set that the installation type
    /// picks.
    Build { first_build: u32 },
    /// The caller asked for an edition, and the image is a WinPE base.
    NotAnEdition,
    /// The caller asked for a WinPE base, and the image is an edition.
    NotAWinPeBase,
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(value) => write!(f, "its `{value}` value is missing"),
            Self::NotANumber(value) => write!(f, "its `{value}` value is not a valid number"),
            Self::InstallationType => f.write_str(
                "deployarr supports only the installation types `Client`, `Server`, `Server Core`, and `WindowsPE`",
            ),
            Self::Arch => write!(f, "deployarr supports only architecture {X64_ARCH}, which is x64"),
            Self::Version => write!(f, "deployarr supports only version {MAJOR}.{MINOR}"),
            Self::Build { first_build } => write!(
                f,
                "an image of this installation type needs build {first_build} or later"
            ),
            Self::NotAnEdition => {
                f.write_str("it is a WinPE image, not a Windows edition to install")
            }
            Self::NotAWinPeBase => f.write_str("it is a Windows edition, not a WinPE base"),
        }
    }
}

/// A value of the image's XML that the check needs, by its element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageValue {
    Arch,
    Major,
    Minor,
    Build,
    InstallationType,
}

impl fmt::Display for ImageValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Arch => "ARCH",
            Self::Major => "MAJOR",
            Self::Minor => "MINOR",
            Self::Build => "BUILD",
            Self::InstallationType => "INSTALLATIONTYPE",
        })
    }
}

/// The facts of the images that a sequence's `ApplyOsImage` steps name, by the
/// name that the step holds.
pub type Images = BTreeMap<OsImageRef, ImageFacts>;

/// The images that the sequence's kept `ApplyOsImage` steps name, in document
/// order. A step is kept when it is enabled and inside no disabled group, as
/// the program keeps it. Conditions pick a step only at run time, so a step
/// behind a condition counts. An add-on may not return `ApplyOsImage`, so the
/// authored sequence holds every such step that a deployment can run.
pub fn kept_images(sequence: &AuthoredSequence) -> Vec<&OsImageRef> {
    let mut found = Vec::new();
    collect_kept_images(&sequence.root, &mut found);
    found
}

fn collect_kept_images<'a>(group: &'a Group<Action>, found: &mut Vec<&'a OsImageRef>) {
    if !group.meta.enabled {
        return;
    }
    for child in &group.children {
        match child {
            Node::Group(group) => collect_kept_images(group, found),
            Node::Step(step) if step.meta.enabled => {
                if let Action::Builtin(BuiltinAction::ApplyOsImage { image }) = &step.action {
                    found.push(image);
                }
            }
            Node::Step(_) => {}
        }
    }
}

/// The image that makes a sequence count as Server, for the Server rules on
/// join profiles and `EnableBitLocker`. A sequence counts as Server when a
/// kept `ApplyOsImage` step names an image whose installation type is
/// `Server` or `Server Core`. A disabled step, or one inside a disabled group,
/// does not count.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServerImage {
    /// The first such image, in document order.
    pub image: OsImageRef,
    pub installation_type: InstallationType,
}

impl ServerImage {
    /// The first image of `named` whose facts give a Server installation type,
    /// or `None` when there is none. An image with no facts has an unknown
    /// installation type, so it does not count. `validate` and `plan` fail the
    /// kept `ApplyOsImage` step that names it with
    /// [`crate::plan::Rule::UnknownImage`].
    pub fn find<'a>(
        named: impl IntoIterator<Item = &'a OsImageRef>,
        images: &Images,
    ) -> Option<Self> {
        named.into_iter().find_map(|image| {
            let facts = images.get(image)?;
            facts.installation_type.is_server().then(|| Self {
                image: image.clone(),
                installation_type: facts.installation_type,
            })
        })
    }

    /// The image that makes the sequence count as Server, from its
    /// [`kept_images`], or `None` when the sequence does not count as Server.
    pub fn of(sequence: &AuthoredSequence, images: &Images) -> Option<Self> {
        Self::find(kept_images(sequence), images)
    }
}

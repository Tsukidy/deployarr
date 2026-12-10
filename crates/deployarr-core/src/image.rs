//! The facts that the server stores with each OS image, and the image kind
//! that they give.

use alloc::collections::BTreeMap;
use core::fmt;

use crate::action::OsImageRef;

/// An edition's installation type, from the `INSTALLATIONTYPE` element of the
/// image's XML. Only the types of the installed set have a value. The server
/// refuses an edition with any other type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// The facts of the images that a sequence's `ApplyOsImage` steps name, by the
/// name that the step holds.
pub type Images = BTreeMap<OsImageRef, ImageFacts>;

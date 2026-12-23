//! The facts that the server stores with each OS image, the image kind that
//! they give, and the image that makes a sequence count as Server.

use alloc::collections::BTreeMap;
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

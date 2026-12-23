//! [`ContentFolder`], the content source of M1: a folder beside the sequence
//! file. [`Content`] says where a deployment's content comes from.
//!
//! `docs/architecture/agent.md#agent` holds the rules. A deployment that the
//! server sent reads its content from the server's download behind the same
//! [`ContentSource`] trait, through [`crate::server::ServerContent`]. The
//! local-file mode stays beside it.

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use deployarr_core::action::ContentRef;
use deployarr_engine::ContentSource;

/// Where a deployment's content comes from, which the command line of `run`
/// and of the service names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// The folder that each `ContentRef` names a file in, for a deployment
    /// that `install <sequence file>` created.
    Folder(PathBuf),
    /// The server that sent the deployment, for a deployment that
    /// `install --config <agent config file>` created. The agent config file
    /// and the file with the credential and the manifest are at the fixed
    /// paths in the Deployarr folder.
    Server,
}

/// The folder that holds a sequence's content, `content` beside the sequence
/// file. A [`ContentRef`] is the path of a file in it, relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentFolder {
    dir: PathBuf,
}

impl ContentFolder {
    /// The name of the content folder beside the sequence file.
    pub const NAME: &str = "content";

    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The content folder beside `sequence`, the path of a sequence file.
    pub fn beside(sequence: &Path) -> Self {
        let parent = sequence.parent().unwrap_or_else(|| Path::new(""));
        Self::new(parent.join(Self::NAME))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl ContentSource for ContentFolder {
    /// Reads the file that `content` names in the folder.
    ///
    /// A `ContentRef` with a `..` part, a root, or a drive names no file in
    /// the folder, so it fails with [`io::ErrorKind::NotFound`] before the
    /// agent reads anything, as a file that is missing does.
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>> {
        let relative = Path::new(content.as_str());
        let inside = relative
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        if !inside {
            return Err(io::Error::new(io::ErrorKind::NotFound, OutsideFolder));
        }
        std::fs::read(self.dir.join(relative))
    }
}

/// A `ContentRef` names a path outside the content folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutsideFolder;

impl fmt::Display for OutsideFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the path leaves the content folder, so the folder holds no such file")
    }
}

impl std::error::Error for OutsideFolder {}

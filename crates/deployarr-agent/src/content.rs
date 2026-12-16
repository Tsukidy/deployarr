//! [`ContentFolder`], the content source of M1: a folder beside the sequence
//! file.
//!
//! `docs/architecture/agent.md#agent` holds the rules. M2 replaces the folder
//! with the server's download behind the same [`ContentSource`] trait.

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use deployarr_core::action::ContentRef;
use deployarr_engine::ContentSource;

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

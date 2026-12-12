use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where the engine keeps the state file and the journal.
///
/// A save is three writes: [`Storage::write_temp`], [`Storage::flush_temp`],
/// and [`Storage::replace_state`]. A crash at any of them leaves either the
/// old state file or the new one, because only the rename changes the state
/// file. [`crate::load`] never reads the temporary file.
///
/// Each write is a method of its own, so a test can stop a save at any of
/// them with [`crate::fake::FakeStorage`]. The agent uses [`FileStorage`].
pub trait Storage {
    /// The state file's bytes, or `None` when there is no state file.
    ///
    /// # Errors
    ///
    /// Any error other than a missing state file.
    fn read_state(&mut self) -> io::Result<Option<Vec<u8>>>;

    /// Writes `bytes` to the temporary file, and replaces anything it held.
    ///
    /// # Errors
    ///
    /// Any error from the write.
    fn write_temp(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Flushes the temporary file to the disk.
    ///
    /// # Errors
    ///
    /// Any error from the flush.
    fn flush_temp(&mut self) -> io::Result<()>;

    /// Renames the temporary file over the state file.
    ///
    /// # Errors
    ///
    /// Any error from the rename.
    fn replace_state(&mut self) -> io::Result<()>;

    /// Appends `bytes` to the journal, and flushes it to the disk.
    ///
    /// # Errors
    ///
    /// Any error from the write or the flush.
    fn append_journal(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// The journal's bytes, empty when there is no journal.
    ///
    /// # Errors
    ///
    /// Any error other than a missing journal.
    fn read_journal(&mut self) -> io::Result<Vec<u8>>;
}

/// [`Storage`] in files in a folder that the caller gives.
///
/// The folder holds `state.json`, the temporary file `state.json.tmp`, and the
/// journal `journal.jsonl`. The caller creates the folder.
#[derive(Debug)]
pub struct FileStorage {
    dir: PathBuf,
    temp: Option<File>,
}

impl FileStorage {
    pub const STATE: &str = "state.json";
    pub const TEMP: &str = "state.json.tmp";
    pub const JOURNAL: &str = "journal.jsonl";

    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            temp: None,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Reads a file, with `None` when it does not exist.
fn read_if_exists(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Storage for FileStorage {
    fn read_state(&mut self) -> io::Result<Option<Vec<u8>>> {
        read_if_exists(&self.dir.join(Self::STATE))
    }

    fn write_temp(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.temp = None;
        let mut file = File::create(self.dir.join(Self::TEMP))?;
        file.write_all(bytes)?;
        self.temp = Some(file);
        Ok(())
    }

    fn flush_temp(&mut self) -> io::Result<()> {
        match &self.temp {
            Some(file) => file.sync_all(),
            None => Err(io::Error::other("no temporary state file is open")),
        }
    }

    fn replace_state(&mut self) -> io::Result<()> {
        // Windows cannot rename a file that is still open.
        self.temp = None;
        // On Windows, `fs::rename` replaces the state file if it exists.
        fs::rename(self.dir.join(Self::TEMP), self.dir.join(Self::STATE))
    }

    fn append_journal(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(Self::JOURNAL))?;
        file.write_all(bytes)?;
        file.sync_data()
    }

    fn read_journal(&mut self) -> io::Result<Vec<u8>> {
        Ok(read_if_exists(&self.dir.join(Self::JOURNAL))?.unwrap_or_default())
    }
}

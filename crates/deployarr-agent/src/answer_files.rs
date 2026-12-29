//! The answer files that Windows Setup can find on the PC's disk, which the
//! agent deletes at the end of a deployment.
//!
//! `docs/architecture/end-state.md#answer-files` lists the files and holds
//! the rules. An answer file can hold a password, so no log line and no error
//! holds a file's text.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use deployarr_core::evaluate::{Hive, RegKey, RegValue};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::RegDeleteKeyValueW;
use windows::core::HSTRING;

use crate::deployment::windows_directory;
use crate::probe::registry;

#[cfg(test)]
mod tests;

/// The value of the `Setup` key that names an answer file.
const VALUE: &str = "UnattendFile";

/// Where the answer files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The Windows folder, such as `C:\Windows`.
    windows: PathBuf,
    /// The root of the system drive, such as `C:\`.
    system_drive: PathBuf,
    /// The registry key with the `UnattendFile` value.
    setup: RegKey,
}

impl Places {
    /// The places of the running Windows, with the key
    /// `HKEY_LOCAL_MACHINE\SYSTEM\Setup`.
    ///
    /// # Errors
    ///
    /// Any error from `GetSystemWindowsDirectoryW`.
    pub fn system() -> io::Result<Self> {
        let windows = windows_directory()?;
        Ok(Self {
            system_drive: windows.ancestors().last().unwrap_or(&windows).to_owned(),
            windows,
            setup: RegKey::parse(&format!("{}\\SYSTEM\\Setup", Hive::LocalMachine.name()))
                .expect("the key starts with a hive"),
        })
    }

    /// The files that the agent deletes at fixed paths.
    fn files(&self) -> [PathBuf; 7] {
        let panther = self.windows.join("Panther");
        let override_folder = panther.join("Unattend");
        [
            panther.join("Unattend.xml"),
            panther.join("Autounattend.xml"),
            override_folder.join("Unattend.xml"),
            override_folder.join("Autounattend.xml"),
            self.windows.join(r"System32\Sysprep\Unattend.xml"),
            self.system_drive.join("Unattend.xml"),
            self.system_drive.join("Autounattend.xml"),
        ]
    }

    /// The `UnattendFile` value's full name, for an error.
    fn value_name(&self) -> PathBuf {
        PathBuf::from(format!(
            "{}\\{}\\{VALUE}",
            self.setup.hive().name(),
            self.setup.path()
        ))
    }
}

/// Deletes every answer file that Windows Setup can find in `places`,
/// whether or not deployarr wrote it, and returns the deleted files. It
/// deletes the file that the `UnattendFile` value names only when that file is
/// on the system drive, and then the value. `log` gets a line that names each
/// deleted file, and none that holds a file's text.
///
/// A file or a value that is already gone is not an error, so the call can
/// run again after a crash. One that cannot be deleted does not keep the
/// others from being deleted.
///
/// # Errors
///
/// A [`DeleteError`] that names each file that could not be deleted. The
/// `UnattendFile` value stays when the file that it names stays, so the next
/// call finds the file again.
pub fn delete(places: &Places, log: &mut dyn FnMut(&str)) -> Result<Vec<PathBuf>, DeleteError> {
    let mut deletes = Deletes::default();
    deletes.named_file_and_value(places, log);
    for file in places.files() {
        deletes.file(file, log);
    }
    if deletes.failed.is_empty() {
        Ok(deletes.deleted)
    } else {
        Err(DeleteError(deletes.failed))
    }
}

/// What [`delete`] deleted so far, and what it could not delete.
#[derive(Default)]
struct Deletes {
    deleted: Vec<PathBuf>,
    failed: Vec<(PathBuf, io::Error)>,
}

impl Deletes {
    /// Deletes `file`, and says whether it is gone.
    fn file(&mut self, file: PathBuf, log: &mut dyn FnMut(&str)) -> bool {
        match remove(&file) {
            Ok(true) => {
                log(&format!("Deleted the answer file {}", file.display()));
                self.deleted.push(file);
                true
            }
            Ok(false) => true,
            Err(error) => {
                self.failed.push((file, error));
                false
            }
        }
    }

    /// Deletes the file that the `UnattendFile` value names, when it is on the
    /// system drive, and then the value.
    fn named_file_and_value(&mut self, places: &Places, log: &mut dyn FnMut(&str)) {
        let named = match read_value(places) {
            Ok(Some(named)) => named,
            Ok(None) => return,
            Err(error) => return self.failed.push((places.value_name(), error)),
        };
        match on_drive(&named, &places.system_drive) {
            Ok(true) => {
                if !self.file(named, log) {
                    return;
                }
            }
            Ok(false) => log(&format!(
                "The {VALUE} value names no file on the system drive, so the agent deletes only the value"
            )),
            Err(error) => return self.failed.push((named, error)),
        }
        match delete_value(&places.setup) {
            Ok(()) => log(&format!("Deleted the {VALUE} value")),
            Err(error) => self.failed.push((places.value_name(), error)),
        }
    }
}

/// The answer files, or the `UnattendFile` value, that could not be deleted,
/// each with the reason.
#[derive(Debug)]
pub struct DeleteError(Vec<(PathBuf, io::Error)>);

impl fmt::Display for DeleteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cannot delete an answer file")?;
        for (index, (path, error)) in self.0.iter().enumerate() {
            let separator = if index == 0 { ": " } else { "; " };
            write!(f, "{separator}{}: {error}", path.display())?;
        }
        Ok(())
    }
}

impl std::error::Error for DeleteError {}

/// Deletes the file `path`, and says whether it was there. A read-only file
/// goes too, because a file that was copied from an ISO is read-only.
fn remove(path: &Path) -> io::Result<bool> {
    let result = match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let mut permissions = fs::symlink_metadata(path)?.permissions();
            if !permissions.readonly() {
                return Err(error);
            }
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "on Windows this clears only the read-only attribute"
            )]
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions)?;
            fs::remove_file(path)
        }
        result => result,
    };
    match result {
        Ok(()) => Ok(true),
        Err(error) if names_no_file(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Whether `error` says that a path names no file: the file or its folder is
/// missing, or no file can have such a name.
fn names_no_file(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename
    )
}

/// Whether the full path `file` is on the drive whose root is `drive`.
///
/// It compares the drive letters first, so it never touches another drive.
/// Then it resolves the file's folder, because a folder on the system drive
/// can be a junction or a mounted volume that leads to another drive.
fn on_drive(file: &Path, drive: &Path) -> io::Result<bool> {
    let same_letter = match (letter(file), letter(drive)) {
        (Some(file), Some(drive)) => file.eq_ignore_ascii_case(&drive),
        _ => false,
    };
    let Some(folder) = file.parent().filter(|_| same_letter && file.has_root()) else {
        return Ok(false);
    };
    match folder.canonicalize() {
        Ok(folder) => Ok(folder.starts_with(drive.canonicalize()?)),
        // The file is gone with its folder.
        Err(error) if names_no_file(&error) => Ok(true),
        Err(error) => Err(error),
    }
}

/// The drive letter that `path` starts with.
fn letter(path: &Path) -> Option<u8> {
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => None,
        },
        _ => None,
    }
}

/// The text of the `UnattendFile` value, or `None` when there is no value. A
/// value that is not text names no file, so it reads as an empty path.
fn read_value(places: &Places) -> io::Result<Option<PathBuf>> {
    let value = registry::value(&places.setup, VALUE).map_err(io::Error::other)?;
    Ok(value.map(|value| match value {
        RegValue::Sz(text) | RegValue::ExpandSz(text) => PathBuf::from(text),
        _ => PathBuf::new(),
    }))
}

/// Deletes the `UnattendFile` value of the key `setup`. A value that is
/// already gone is not an error.
fn delete_value(setup: &RegKey) -> io::Result<()> {
    // SAFETY: the hive is a predefined key, and both strings are
    // NUL-terminated and outlive the call.
    let status = unsafe {
        RegDeleteKeyValueW(
            registry::root(setup.hive()),
            &HSTRING::from(setup.path()),
            &HSTRING::from(VALUE),
        )
    };
    match status {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        error => Err(io::Error::from_raw_os_error(error.0.cast_signed())),
    }
}

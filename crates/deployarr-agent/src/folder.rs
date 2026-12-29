//! The agent's protected folders, `<system drive>\Deployarr` and the log
//! folder: the agent creates each with a DACL that grants only SYSTEM and
//! Administrators, and refuses one that is already there with any other
//! owner or DACL, or that is a reparse point. It also refuses `state` and
//! `scripts` in `<system drive>\Deployarr` when one is a reparse point.
//!
//! `docs/architecture/agent.md#agent` holds the rule.

use std::ffi::c_void;
use std::fmt;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce,
    GetSecurityDescriptorControl, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, FILE_ALL_ACCESS,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

#[cfg(test)]
mod tests;

/// The SID of LocalSystem, the account that the agent's service runs as.
const SYSTEM: &str = "S-1-5-18";

/// The SID of the Administrators group.
const ADMINISTRATORS: &str = "S-1-5-32-544";

/// The security descriptor that [`ensure`] gives a folder, in SDDL.
///
/// Administrators owns the folder. The DACL is protected, so the folder
/// inherits no ACE from its parent. It grants full control to SYSTEM and to
/// Administrators, and to nobody else. Both ACEs are inherited by subfolders
/// and files.
const SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// The type of an access-allowed ACE. The `windows` crate defines
/// `ACCESS_ALLOWED_ACE_TYPE` under a feature that the agent does not enable.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// Why a folder failed [`ensure`] or [`refuse_reparse_point`].
#[derive(Debug)]
pub struct FolderError {
    pub path: PathBuf,
    pub reason: Reason,
}

/// The reason in a [`FolderError`].
#[derive(Debug)]
pub enum Reason {
    /// The folder could not be created.
    Create(io::Error),
    /// The folder's attributes or security could not be read.
    Read(io::Error),
    /// The path names a file, not a folder.
    NotFolder,
    /// The path is a reparse point, such as a junction or a symbolic link.
    ReparsePoint,
    /// The folder's owner, as a SID, is neither SYSTEM nor Administrators.
    Owner(String),
    /// The folder's DACL is not the protected DACL that [`ensure`] gives.
    Dacl,
}

impl fmt::Display for FolderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.display();
        match &self.reason {
            Reason::Create(error) => write!(f, "cannot create {path}: {error}"),
            Reason::Read(error) => write!(f, "cannot read the security of {path}: {error}"),
            Reason::NotFolder => write!(f, "{path} is a file, not a folder"),
            Reason::ReparsePoint => write!(
                f,
                "{path} is a reparse point, such as a junction or a symbolic link, so the agent does not use it"
            ),
            Reason::Owner(owner) => write!(
                f,
                "{path} is owned by {owner}, not by SYSTEM or Administrators, so the agent does not use it"
            ),
            Reason::Dacl => write!(
                f,
                "the DACL of {path} is not the protected DACL that grants full control only to SYSTEM and Administrators, so the agent does not use it"
            ),
        }
    }
}

impl std::error::Error for FolderError {}

/// Creates the folder `path` with the protected DACL that grants full
/// control only to SYSTEM and Administrators, or checks the folder when it is
/// already there. Its parent must exist.
///
/// A folder that is already there passes when it is not a reparse point, its
/// owner is SYSTEM or Administrators, and its DACL is that protected DACL. So
/// a folder that this function made earlier passes. The function also checks
/// a folder that it has just made.
///
/// The caller runs as SYSTEM or as an elevated administrator, because the
/// new folder's owner is Administrators.
///
/// # Errors
///
/// A [`FolderError`] that names the folder and the reason.
pub fn ensure(path: &Path) -> Result<(), FolderError> {
    let fail = |reason| FolderError {
        path: path.to_owned(),
        reason,
    };
    match create(path, SDDL) {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
        Err(error) => return Err(fail(Reason::Create(error.into()))),
    }
    let security = Security::read(path).map_err(|error| fail(Reason::Read(error)))?;
    if security.reparse_point {
        return Err(fail(Reason::ReparsePoint));
    }
    if !security.folder {
        return Err(fail(Reason::NotFolder));
    }
    if security.owner != SYSTEM && security.owner != ADMINISTRATORS {
        return Err(fail(Reason::Owner(security.owner)));
    }
    if !security.is_protected_dacl() {
        return Err(fail(Reason::Dacl));
    }
    Ok(())
}

/// Refuses `path` when it is there and is a reparse point, such as a junction
/// or a symbolic link. The check does not follow the link, and it creates and
/// changes nothing. A path that is absent passes.
///
/// It is for a folder inside one that [`ensure`] accepted. Such a folder
/// inherits its DACL, so [`ensure`] would refuse it, and this check reads
/// neither its owner nor its DACL.
///
/// # Errors
///
/// A [`FolderError`] that names the path, with [`Reason::ReparsePoint`], or
/// with [`Reason::Read`] when the path's attributes cannot be read.
pub fn refuse_reparse_point(path: &Path) -> Result<(), FolderError> {
    let reason = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Reason::Read(error),
        Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => {
            Reason::ReparsePoint
        }
        Ok(_) => return Ok(()),
    };
    Err(FolderError {
        path: path.to_owned(),
        reason,
    })
}

/// Creates the folder `path` with the security descriptor `sddl`.
fn create(path: &Path, sddl: &str) -> windows::core::Result<()> {
    let descriptor = security_descriptor(sddl)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>())
            .expect("the structure's size fits in a u32"),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let path = HSTRING::from(path);
    // SAFETY: `path` is NUL-terminated, and `attributes` and the descriptor
    // it points to outlive the call.
    unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&raw const attributes)) }
}

/// The security descriptor that `sddl` describes.
fn security_descriptor(sddl: &str) -> windows::core::Result<LocalMemory> {
    let sddl = HSTRING::from(sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is NUL-terminated and outlives the call, and
    // `descriptor` is a valid place for the result.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }?;
    Ok(LocalMemory(descriptor.0))
}

/// Memory that Windows allocated with `LocalAlloc`. Dropping it frees it.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: Windows allocated the memory with `LocalAlloc`, and nothing
        // else frees it. `LocalFree` returns the handle only when it fails,
        // and then there is nothing to do.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// An access-allowed or other ACE of a DACL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ace {
    /// The ACE type, such as [`ACCESS_ALLOWED_ACE_TYPE`].
    kind: u8,
    flags: u8,
    mask: u32,
    /// The SID as text, such as `S-1-5-18`.
    sid: String,
}

/// What the agent checks about a file or folder, read from one handle that
/// does not follow a reparse point.
#[derive(Debug)]
struct Security {
    folder: bool,
    reparse_point: bool,
    /// The owner's SID as text.
    owner: String,
    /// Whether the DACL is protected, so it inherits no ACE.
    protected: bool,
    /// The DACL's ACEs in order. `None` for a NULL DACL, which grants
    /// everyone full access.
    aces: Option<Vec<Ace>>,
}

impl Security {
    fn read(path: &Path) -> io::Result<Self> {
        let name = HSTRING::from(path);
        // SAFETY: `name` is NUL-terminated and outlives the call. Backup
        // semantics open a folder, and the reparse point flag opens a
        // junction or a link itself rather than its target.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                (READ_CONTROL | FILE_READ_ATTRIBUTES).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }?;
        // SAFETY: `CreateFileW` succeeded, so the handle is open, and nothing
        // else owns it.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let raw = HANDLE(handle.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open, and `info` is a valid place for the
        // result.
        unsafe { GetFileInformationByHandle(raw, &raw mut info) }?;
        let mut owner = PSID::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the handle is open with `READ_CONTROL`, and each pointer is
        // a valid place for its result.
        let status = unsafe {
            GetSecurityInfo(
                raw,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&raw mut owner),
                None,
                Some(&raw mut dacl),
                None,
                Some(&raw mut descriptor),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status.0.cast_signed()));
        }
        // The owner and the DACL point into the descriptor, which lives until
        // the end of this function.
        let _descriptor = LocalMemory(descriptor.0);
        let mut control = 0_u16;
        let mut revision = 0_u32;
        // SAFETY: the descriptor is valid, and both pointers are valid places
        // for the results.
        unsafe { GetSecurityDescriptorControl(descriptor, &raw mut control, &raw mut revision) }?;
        // SAFETY: the owner SID is valid and lies in the descriptor.
        let owner = unsafe { sid_text(owner) }?;
        let aces = if dacl.is_null() {
            None
        } else {
            // SAFETY: the DACL is valid and lies in the descriptor.
            Some(unsafe { aces(dacl) }?)
        };
        Ok(Self {
            folder: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
            reparse_point: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
            owner,
            protected: control & SE_DACL_PROTECTED.0 != 0,
            aces,
        })
    }

    /// Whether the DACL is protected and holds exactly one ACE for SYSTEM
    /// and one for Administrators, each allowing full control to the folder,
    /// its subfolders, and its files, in either order.
    fn is_protected_dacl(&self) -> bool {
        let Some(aces) = &self.aces else {
            return false;
        };
        let full = |ace: &Ace, sid: &str| {
            ace.kind == ACCESS_ALLOWED_ACE_TYPE
                && u32::from(ace.flags) == (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE).0
                && ace.mask == FILE_ALL_ACCESS.0
                && ace.sid == sid
        };
        self.protected
            && match aces.as_slice() {
                [a, b] => {
                    (full(a, SYSTEM) && full(b, ADMINISTRATORS))
                        || (full(a, ADMINISTRATORS) && full(b, SYSTEM))
                }
                _ => false,
            }
    }
}

/// The ACEs of `dacl` in order. The SID of an ACE that is not an
/// access-allowed ACE is left empty.
///
/// # Safety
///
/// `dacl` points to a valid ACL.
unsafe fn aces(dacl: *const ACL) -> io::Result<Vec<Ace>> {
    // SAFETY: the caller passes a valid ACL.
    let count = unsafe { (*dacl).AceCount };
    let mut aces = Vec::with_capacity(usize::from(count));
    for index in 0..u32::from(count) {
        let mut ace: *mut c_void = std::ptr::null_mut();
        // SAFETY: the ACL is valid, the index is below its count, and `ace`
        // is a valid place for the result.
        unsafe { GetAce(dacl, index, &raw mut ace) }?;
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: every ACE starts with an `ACE_HEADER`.
        let header = unsafe { (*ace).Header };
        let (mask, sid) = if header.AceType == ACCESS_ALLOWED_ACE_TYPE {
            // SAFETY: an access-allowed ACE holds a mask and then its SID,
            // which starts at `SidStart` and lies in the ACL.
            let (mask, sid) = unsafe { ((*ace).Mask, PSID((&raw mut (*ace).SidStart).cast())) };
            // SAFETY: the SID is valid and lies in the ACL.
            (mask, unsafe { sid_text(sid) }?)
        } else {
            (0, String::new())
        };
        aces.push(Ace {
            kind: header.AceType,
            flags: header.AceFlags,
            mask,
            sid,
        });
    }
    Ok(aces)
}

/// The text form of `sid`, such as `S-1-5-18`.
///
/// # Safety
///
/// `sid` points to a valid SID.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the caller passes a valid SID, and `text` is a valid place for
    // the result.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }?;
    let _free = LocalMemory(text.0.cast());
    // SAFETY: the call succeeded, so `text` is a NUL-terminated string.
    unsafe { text.to_string() }.map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

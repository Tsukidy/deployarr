//! File and folder reads for `file` and `folder` conditions.
//!
//! Each function passes the path to Windows exactly as it receives it. It
//! adds no `\\?\` prefix and resolves no relative path itself.

use deployarr_core::condition::FileVersion;
use deployarr_core::evaluate::ProbeError;
use time::OffsetDateTime;
use windows::Win32::Foundation::{
    ERROR_BAD_EXE_FORMAT, ERROR_BAD_FORMAT, ERROR_FILE_INVALID, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_DATA, ERROR_PATH_NOT_FOUND, ERROR_RESOURCE_DATA_NOT_FOUND,
    ERROR_RESOURCE_LANG_NOT_FOUND, ERROR_RESOURCE_NAME_NOT_FOUND, ERROR_RESOURCE_TYPE_NOT_FOUND,
    FILETIME,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesExW, GetFileAttributesW, GetFileExInfoStandard,
    INVALID_FILE_ATTRIBUTES, VS_VERSION_INFO, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::Win32::System::LibraryLoader::{
    FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW,
    LoadResource, LockResource, SizeofResource,
};
use windows::core::{PCWSTR, WIN32_ERROR};

use super::{Module, api_error, wide, win32_error};

/// The `dwSignature` of every `VS_FIXEDFILEINFO`.
const FIXED_FILE_INFO_SIGNATURE: u32 = 0xFEEF_04BD;

/// 100-nanosecond intervals from 1601-01-01, where a `FILETIME` starts, to
/// 1970-01-01, where a Unix time starts.
const FILETIME_UNIX_EPOCH: i128 = 116_444_736_000_000_000;

/// The attributes of the file or folder at `path` from `GetFileAttributesW`,
/// or `None` when nothing is there.
///
/// Only `ERROR_FILE_NOT_FOUND` and `ERROR_PATH_NOT_FOUND` mean that nothing
/// is there. Any other error, such as `ERROR_ACCESS_DENIED` or
/// `ERROR_NOT_READY` for a drive with no disc, means the agent cannot tell.
pub(super) fn attributes(path: &str) -> Result<Option<u32>, ProbeError> {
    let path = wide(path)?;
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(path.as_ptr())) };
    if attributes != INVALID_FILE_ATTRIBUTES {
        return Ok(Some(attributes));
    }
    match WIN32_ERROR::from_thread() {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        error => Err(win32_error(error)),
    }
}

/// Whether `attributes` are a folder's. A link to a folder is a folder.
pub(super) fn is_folder(attributes: u32) -> bool {
    attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

/// The file version in the `VS_FIXEDFILEINFO` of a file's version resource.
/// This is the version in four 16-bit fields, not the `FileVersion` string,
/// which a file can write in any form.
///
/// The agent loads the file as data with `LoadLibraryExW` and reads its
/// `RT_VERSION` resource itself. It does not call `GetFileVersionInfoW`. In
/// the Windows CI job, that call gives a test executable with no manifest a
/// major and minor version of 6.2 for `kernel32.dll` on a Windows that is
/// 10.0, while the resource read here gives 10.0. The cause is the missing
/// `supportedOS` entry for Windows 10. The test `tests/os_version.rs` shows
/// it, and the agent's manifest declares that entry. See
/// `docs/architecture/agent.md#agent`.
///
/// A file with no version resource answers `None`. That covers a file that
/// is not a Windows image, such as a text file or an empty file.
pub(super) fn version(path: &str) -> Result<Option<FileVersion>, ProbeError> {
    let path = wide(path)?;
    // SAFETY: `path` is NUL-terminated and outlives the call. The flags map
    // the file as data, so none of its code runs.
    let loaded = unsafe {
        LoadLibraryExW(
            PCWSTR(path.as_ptr()),
            None,
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
    };
    let module = match loaded {
        Ok(module) => Module(module),
        Err(error)
            if NOT_AN_IMAGE
                .iter()
                .any(|code| code.to_hresult() == error.code()) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(api_error(&error)),
    };
    // SAFETY: the module is loaded, and both names are integer resource IDs,
    // which `FindResourceW` takes in place of a string.
    let resource = unsafe {
        FindResourceW(
            Some(module.0),
            PCWSTR(core::ptr::without_provenance(VS_VERSION_INFO as usize)),
            PCWSTR(core::ptr::without_provenance(RT_VERSION)),
        )
    };
    if resource.is_invalid() {
        return match WIN32_ERROR::from_thread() {
            ERROR_RESOURCE_DATA_NOT_FOUND
            | ERROR_RESOURCE_TYPE_NOT_FOUND
            | ERROR_RESOURCE_NAME_NOT_FOUND
            | ERROR_RESOURCE_LANG_NOT_FOUND => Ok(None),
            error => Err(win32_error(error)),
        };
    }
    // SAFETY: `resource` is a resource of the loaded module.
    let size = unsafe { SizeofResource(Some(module.0), resource) };
    // SAFETY: as above.
    let handle =
        unsafe { LoadResource(Some(module.0), resource) }.map_err(|error| api_error(&error))?;
    // SAFETY: `handle` is the loaded resource.
    let data = unsafe { LockResource(handle) };
    if data.is_null() {
        return Err(win32_error(ERROR_INVALID_DATA));
    }
    // SAFETY: the resource's `size` bytes start at `data` and stay mapped
    // while `module` is loaded, which outlives `block`.
    let block = unsafe { core::slice::from_raw_parts(data.cast::<u8>(), size as usize) };
    Ok(fixed_file_version(block))
}

/// The errors with which `LoadLibraryExW` refuses a file that is not a
/// Windows image, such as a text file or an empty file.
const NOT_AN_IMAGE: [WIN32_ERROR; 3] = [ERROR_BAD_EXE_FORMAT, ERROR_BAD_FORMAT, ERROR_FILE_INVALID];

/// The resource type of a version resource, `RT_VERSION` in `winuser.h`.
const RT_VERSION: usize = 16;

/// The key at the start of every version resource, with its NUL.
const VERSION_INFO_KEY: &str = "VS_VERSION_INFO\0";

/// Where the `VS_FIXEDFILEINFO` starts in a version resource: after the
/// `wLength`, `wValueLength`, and `wType` fields, the 16-unit key, and the
/// padding to a 32-bit boundary.
const FIXED_INFO_OFFSET: usize = 40;

/// The size of a `VS_FIXEDFILEINFO`.
const FIXED_INFO_SIZE: usize = 52;

/// Reads the file version from the `VS_FIXEDFILEINFO` at the start of a
/// version resource, the `VS_VERSIONINFO` structure. A block that does not
/// hold one answers `None`.
fn fixed_file_version(block: &[u8]) -> Option<FileVersion> {
    let u16_at = |offset: usize| {
        block
            .get(offset..offset + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |offset: usize| {
        block
            .get(offset..offset + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let key_matches = VERSION_INFO_KEY
        .encode_utf16()
        .enumerate()
        .all(|(index, unit)| u16_at(6 + 2 * index) == Some(unit));
    if !key_matches || usize::from(u16_at(2)?) < FIXED_INFO_SIZE {
        return None;
    }
    if u32_at(FIXED_INFO_OFFSET)? != FIXED_FILE_INFO_SIGNATURE {
        return None;
    }
    let [major, minor] = halves(u32_at(FIXED_INFO_OFFSET + 8)?);
    let [build, revision] = halves(u32_at(FIXED_INFO_OFFSET + 12)?);
    Some(FileVersion {
        major,
        minor,
        build,
        revision,
    })
}

/// The high and the low 16 bits of `number`.
fn halves(number: u32) -> [u16; 2] {
    let [a, b, c, d] = number.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

/// The last write time of the file or folder at `path`, from
/// `GetFileAttributesExW`, which reads a folder without opening it.
pub(super) fn modified(path: &str) -> Result<OffsetDateTime, ProbeError> {
    let path = wide(path)?;
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: `path` is NUL-terminated, `data` is the structure that
    // `GetFileExInfoStandard` fills, and both outlive the call.
    unsafe {
        GetFileAttributesExW(
            PCWSTR(path.as_ptr()),
            GetFileExInfoStandard,
            (&raw mut data).cast(),
        )
    }
    .map_err(|error| api_error(&error))?;
    from_filetime(data.ftLastWriteTime)
}

/// A `FILETIME`, which counts 100-nanosecond intervals in UTC from
/// 1601-01-01, as a moment in UTC.
///
/// # Errors
///
/// `ERROR_INVALID_DATA` for a time after the year 9999, which
/// [`OffsetDateTime`] cannot hold.
fn from_filetime(time: FILETIME) -> Result<OffsetDateTime, ProbeError> {
    let intervals = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let nanoseconds = (i128::from(intervals) - FILETIME_UNIX_EPOCH) * 100;
    OffsetDateTime::from_unix_timestamp_nanos(nanoseconds)
        .map_err(|_| win32_error(ERROR_INVALID_DATA))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version resource with the key, the value length, and the fixed
    /// part, and no string or variable parts after it.
    fn block(key: &str, value_length: u16, signature: u32, ms: u32, ls: u32) -> Vec<u8> {
        let mut block = Vec::new();
        block.extend_from_slice(&0_u16.to_le_bytes());
        block.extend_from_slice(&value_length.to_le_bytes());
        block.extend_from_slice(&0_u16.to_le_bytes());
        block.extend(key.encode_utf16().flat_map(u16::to_le_bytes));
        block.resize(FIXED_INFO_OFFSET, 0);
        block.extend_from_slice(&signature.to_le_bytes());
        block.extend_from_slice(&0x0001_0000_u32.to_le_bytes());
        block.extend_from_slice(&ms.to_le_bytes());
        block.extend_from_slice(&ls.to_le_bytes());
        block.resize(FIXED_INFO_OFFSET + FIXED_INFO_SIZE, 0);
        block
    }

    #[test]
    fn fixed_file_version_reads_the_four_fields() {
        let block = block(
            VERSION_INFO_KEY,
            52,
            FIXED_FILE_INFO_SIGNATURE,
            0x000a_0000,
            0x4a65_0001,
        );
        assert_eq!(
            fixed_file_version(&block),
            Some(FileVersion {
                major: 10,
                minor: 0,
                build: 19045,
                revision: 1,
            })
        );
    }

    #[test]
    fn fixed_file_version_needs_the_key_the_signature_and_the_fixed_part() {
        let signature = FIXED_FILE_INFO_SIGNATURE;
        assert_eq!(
            fixed_file_version(&block("VS_VERSION_INFX\0", 52, signature, 1, 1)),
            None
        );
        assert_eq!(
            fixed_file_version(&block(VERSION_INFO_KEY, 0, signature, 1, 1)),
            None
        );
        assert_eq!(
            fixed_file_version(&block(VERSION_INFO_KEY, 52, 0, 1, 1)),
            None
        );
        let whole = block(VERSION_INFO_KEY, 52, signature, 1, 1);
        assert_eq!(fixed_file_version(&whole[..FIXED_INFO_OFFSET + 12]), None);
        assert_eq!(fixed_file_version(&[]), None);
    }
}

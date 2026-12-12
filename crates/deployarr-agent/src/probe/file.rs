//! File and folder reads for `file` and `folder` conditions.
//!
//! Each function passes the path to Windows exactly as it receives it. It
//! adds no `\\?\` prefix and resolves no relative path itself.

use core::ffi::c_void;

use deployarr_core::condition::FileVersion;
use deployarr_core::evaluate::ProbeError;
use time::OffsetDateTime;
use windows::Win32::Foundation::{
    ERROR_BAD_EXE_FORMAT, ERROR_BAD_FORMAT, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA,
    ERROR_PATH_NOT_FOUND, ERROR_RESOURCE_DATA_NOT_FOUND, ERROR_RESOURCE_LANG_NOT_FOUND,
    ERROR_RESOURCE_NAME_NOT_FOUND, ERROR_RESOURCE_TYPE_NOT_FOUND, FILETIME,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, GetFileAttributesExW, GetFileAttributesW, GetFileExInfoStandard,
    GetFileVersionInfoSizeW, GetFileVersionInfoW, INVALID_FILE_ATTRIBUTES, VS_FIXEDFILEINFO,
    VerQueryValueW, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows::core::{PCWSTR, WIN32_ERROR, w};

use super::{api_error, wide, win32_error};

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

/// The file version in the `VS_FIXEDFILEINFO` of a file's version resource,
/// from `GetFileVersionInfoW` and `VerQueryValueW`. This is the version in
/// four 16-bit fields, not the `FileVersion` string, which a file can write
/// in any form.
///
/// A file with no version resource answers `None`. That covers a file that
/// is not a Windows image, such as a text file.
pub(super) fn version(path: &str) -> Result<Option<FileVersion>, ProbeError> {
    let path = wide(path)?;
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None) };
    if size == 0 {
        return match WIN32_ERROR::from_thread() {
            ERROR_RESOURCE_DATA_NOT_FOUND
            | ERROR_RESOURCE_TYPE_NOT_FOUND
            | ERROR_RESOURCE_NAME_NOT_FOUND
            | ERROR_RESOURCE_LANG_NOT_FOUND
            | ERROR_BAD_FORMAT
            | ERROR_BAD_EXE_FORMAT => Ok(None),
            error => Err(win32_error(error)),
        };
    }
    let mut data = vec![0_u8; size as usize];
    // SAFETY: `path` is NUL-terminated, `data` holds `size` bytes, and both
    // outlive the call.
    unsafe { GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, data.as_mut_ptr().cast()) }
        .map_err(|error| api_error(&error))?;
    let mut fixed: *mut c_void = core::ptr::null_mut();
    let mut length = 0_u32;
    // SAFETY: `data` holds the version resource that `GetFileVersionInfoW`
    // wrote, and `fixed` and `length` are valid places for the answer.
    let found = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            w!("\\"),
            &raw mut fixed,
            &raw mut length,
        )
    };
    if !found.as_bool() || fixed.is_null() || (length as usize) < size_of::<VS_FIXEDFILEINFO>() {
        return Ok(None);
    }
    // SAFETY: `VerQueryValueW` pointed `fixed` at `length` bytes inside
    // `data`, which is still alive, and `length` covers a whole
    // `VS_FIXEDFILEINFO`. The read does not assume alignment.
    let fixed = unsafe { fixed.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if fixed.dwSignature != FIXED_FILE_INFO_SIGNATURE {
        return Ok(None);
    }
    let [major, minor] = halves(fixed.dwFileVersionMS);
    let [build, revision] = halves(fixed.dwFileVersionLS);
    Ok(Some(FileVersion {
        major,
        minor,
        build,
        revision,
    }))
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

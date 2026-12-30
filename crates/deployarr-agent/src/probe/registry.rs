//! Registry reads for `registry` conditions.
//!
//! The agent is a 64-bit process, so it reads the 64-bit registry view.

use deployarr_core::evaluate::{Hive, ProbeError, RegKey, RegValue};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_MORE_DATA, ERROR_SUCCESS,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_CONFIG, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_QUERY_VALUE,
    REG_DWORD, REG_EXPAND_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
    RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::core::PCWSTR;

use super::{last_error, wide, win32_error};

/// The predefined key that `hive` names.
pub(crate) fn root(hive: Hive) -> HKEY {
    match hive {
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        Hive::CurrentUser => HKEY_CURRENT_USER,
        Hive::CurrentConfig => HKEY_CURRENT_CONFIG,
        Hive::Users => HKEY_USERS,
    }
}

/// Opens the key with `KEY_QUERY_VALUE`, the least access that
/// `RegOpenKeyExW` checks. `ERROR_FILE_NOT_FOUND` means the key is missing.
pub(super) fn key_exists(key: &RegKey) -> Result<bool, ProbeError> {
    let path = wide(key.path())?;
    let mut handle = HKEY::default();
    // SAFETY: `path` is NUL-terminated and outlives the call, and `handle` is
    // a valid place for the opened key.
    let status = unsafe {
        RegOpenKeyExW(
            root(key.hive()),
            PCWSTR(path.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &raw mut handle,
        )
    };
    match status {
        ERROR_SUCCESS => {
            // SAFETY: `handle` is the key that the call above opened, and
            // nothing else uses it. Closing a key that was only read cannot
            // lose data, so its result does not change the answer.
            let _ = unsafe { RegCloseKey(handle) };
            Ok(true)
        }
        ERROR_FILE_NOT_FOUND => Ok(false),
        error => Err(win32_error(error)),
    }
}

/// The value, or `None` when the key or the value is missing.
pub(crate) fn value(key: &RegKey, name: &str) -> Result<Option<RegValue>, ProbeError> {
    data(key, name)?
        .map(|(reg_type, data)| decode(reg_type, &data))
        .transpose()
}

/// Reads the value's type and data with `RegGetValueW`, which opens the key
/// and reads the value in one call. `ERROR_FILE_NOT_FOUND` means the key or
/// the value is missing.
pub(crate) fn data(
    key: &RegKey,
    name: &str,
) -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, ProbeError> {
    let path = wide(key.path())?;
    let name = wide(name)?;
    let mut data = vec![0_u8; 256];
    let mut reg_type = REG_VALUE_TYPE::default();
    loop {
        let mut size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        // SAFETY: `path` and `name` are NUL-terminated, `data` holds `size`
        // bytes, and all of them outlive the call.
        let status = unsafe {
            RegGetValueW(
                root(key.hive()),
                PCWSTR(path.as_ptr()),
                PCWSTR(name.as_ptr()),
                // `RRF_NOEXPAND` keeps a `REG_EXPAND_SZ` value's type, so
                // `expand` below expands it.
                RRF_RT_ANY | RRF_NOEXPAND,
                Some(&raw mut reg_type),
                Some(data.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        match status {
            ERROR_SUCCESS => {
                data.truncate(size as usize);
                return Ok(Some((reg_type, data)));
            }
            // The value is larger than `data`, or grew since the last call.
            // `size` is the size it needs now.
            ERROR_MORE_DATA => {
                let needed = (size as usize).max(data.len() * 2);
                data.resize(needed, 0);
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            error => return Err(win32_error(error)),
        }
    }
}

/// Turns a value's type and data into a [`RegValue`].
fn decode(reg_type: REG_VALUE_TYPE, data: &[u8]) -> Result<RegValue, ProbeError> {
    let invalid = || win32_error(ERROR_INVALID_DATA);
    Ok(match reg_type {
        REG_DWORD => RegValue::Dword(u32::from_le_bytes(data.try_into().map_err(|_| invalid())?)),
        REG_QWORD => RegValue::Qword(u64::from_le_bytes(data.try_into().map_err(|_| invalid())?)),
        REG_SZ => RegValue::Sz(String::from_utf16_lossy(&text_units(data))),
        REG_EXPAND_SZ => RegValue::ExpandSz(expand(&text_units(data))?),
        other => RegValue::Other(other.0),
    })
}

/// The UTF-16 units of a string value, up to its first NUL. Windows reads a
/// string value as a C string, which ends at the first NUL. An odd last byte
/// is not a whole unit, so it is dropped.
fn text_units(data: &[u8]) -> Vec<u16> {
    let (pairs, _odd_byte) = data.as_chunks::<2>();
    pairs
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&unit| unit != 0)
        .collect()
}

/// Expands the `%Name%` references in a `REG_EXPAND_SZ` value with
/// `ExpandEnvironmentStringsW`, as MDT does before it compares one
/// (`TsCore!0x1801a6bec`).
fn expand(units: &[u16]) -> Result<String, ProbeError> {
    let source: Vec<u16> = units.iter().copied().chain([0]).collect();
    let mut buffer = vec![0_u16; source.len().max(256)];
    loop {
        // SAFETY: `source` is NUL-terminated and outlives the call, and the
        // binding passes `buffer`'s length with it.
        let needed =
            unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) };
        if needed == 0 {
            return Err(last_error());
        }
        // `needed` counts the terminating NUL.
        let needed = needed as usize;
        if needed <= buffer.len() {
            buffer.truncate(needed - 1);
            return Ok(String::from_utf16_lossy(&buffer));
        }
        buffer.resize(needed, 0);
    }
}

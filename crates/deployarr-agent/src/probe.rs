//! [`WindowsProbe`], which answers a condition's questions about the machine
//! that the agent runs on.
//!
//! Every [`ProbeError`] holds an HRESULT. A Win32 error code becomes the
//! HRESULT that `HRESULT_FROM_WIN32` gives, such as `0x80070005` for
//! `ERROR_ACCESS_DENIED`. A COM or WMI error keeps its HRESULT. No error
//! holds the text of a path, a key, a value name, or a query, because that
//! text can hold a secret.
//!
//! `installed_msi` and `wmi_has_rows` work only in the full OS. In base WinPE
//! the first fails because WinPE has no `msi.dll`, and the second because it
//! has no WMI. Both return an error there, never false.

use deployarr_core::condition::{FileVersion, MsiProduct};
use deployarr_core::evaluate::{Probe, ProbeError, RegKey, RegValue, WmiError};
use time::OffsetDateTime;
use windows::Win32::Foundation::{E_FAIL, ERROR_INVALID_PARAMETER, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::{PCSTR, WIN32_ERROR};

mod file;
mod msi;
pub(crate) mod registry;
mod wmi;

#[cfg(test)]
pub(crate) mod tests;

/// The [`Probe`] that reads the running Windows.
///
/// It uses every path, key, value name, namespace, and query exactly as it
/// receives it. It does not trim, expand, or change the case of any of them.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsProbe;

impl Probe for WindowsProbe {
    /// Reads the variable with `GetEnvironmentVariableW`, through
    /// [`std::env::var_os`]. A name that Windows cannot look up, such as one
    /// that holds NUL, answers `None`. A value that is not valid UTF-16 has
    /// each bad unit replaced with U+FFFD.
    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    }

    fn registry_key_exists(&self, key: &RegKey) -> Result<bool, ProbeError> {
        registry::key_exists(key)
    }

    fn registry_value(&self, key: &RegKey, name: &str) -> Result<Option<RegValue>, ProbeError> {
        registry::value(key, name)
    }

    fn file_exists(&self, path: &str) -> Result<bool, ProbeError> {
        Ok(file::attributes(path)?.is_some_and(|attributes| !file::is_folder(attributes)))
    }

    fn folder_exists(&self, path: &str) -> Result<bool, ProbeError> {
        Ok(file::attributes(path)?.is_some_and(file::is_folder))
    }

    fn file_version(&self, path: &str) -> Result<Option<FileVersion>, ProbeError> {
        file::version(path)
    }

    fn modified(&self, path: &str) -> Result<OffsetDateTime, ProbeError> {
        file::modified(path)
    }

    fn installed_msi(&self, product: &MsiProduct) -> Result<bool, ProbeError> {
        msi::installed(product)
    }

    fn wmi_has_rows(&self, namespace: &str, query: &str) -> Result<bool, WmiError> {
        wmi::has_rows(namespace, query)
    }
}

/// The error for a Win32 error code. A failed call that set no code gets
/// `E_FAIL`, so the error never reads as success.
fn win32_error(code: WIN32_ERROR) -> ProbeError {
    match code {
        WIN32_ERROR(0) => ProbeError::new(E_FAIL.0),
        code => ProbeError::new(code.to_hresult().0),
    }
}

/// The error for the calling thread's last Win32 error code.
fn last_error() -> ProbeError {
    win32_error(WIN32_ERROR::from_thread())
}

/// The error for a failed call that returns a `windows::core::Error`.
fn api_error(error: &windows::core::Error) -> ProbeError {
    match error.code().0 {
        0 => ProbeError::new(E_FAIL.0),
        code => ProbeError::new(code),
    }
}

/// `text` as a NUL-terminated UTF-16 string.
///
/// # Errors
///
/// `ERROR_INVALID_PARAMETER` when `text` holds a NUL. Windows would read only
/// the text before it, and so answer for a different path or name.
fn wide(text: &str) -> Result<Vec<u16>, ProbeError> {
    if text.contains('\0') {
        return Err(win32_error(ERROR_INVALID_PARAMETER));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}

/// The type that `GetProcAddress` gives every export.
pub(crate) type Export = unsafe extern "system" fn() -> isize;

/// A module that `LoadLibraryExW` loaded, as code or as data. Dropping it
/// unloads the module.
pub(crate) struct Module(pub(crate) HMODULE);

impl Module {
    /// The address of the export `name`.
    pub(crate) fn proc_address(&self, name: PCSTR) -> Result<Export, ProbeError> {
        // SAFETY: the module is loaded, and `name` is a NUL-terminated
        // literal.
        unsafe { GetProcAddress(self.0, name) }.ok_or_else(last_error)
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module is loaded, and the owner drops it only after
        // the function pointers that came from it. Unloading a module that
        // was only read from cannot lose data, so the result is not needed.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

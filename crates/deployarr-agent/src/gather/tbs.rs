//! The TPM version that TPM Base Services (TBS) gives.
//!
//! Base WinPE has no `tbs.dll`, and `cargo xtask agent-imports` rejects it in
//! the import table and in the delay-load import table. So the agent loads it
//! at run time, as `probe::msi` loads `msi.dll`.

use std::io;

use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

use crate::probe::{Export, Module};

/// `TPM_DEVICE_INFO` of `tbs.h`.
#[repr(C)]
#[derive(Default)]
struct DeviceInfo {
    struct_version: u32,
    tpm_version: u32,
    tpm_interface_type: u32,
    tpm_imp_revision: u32,
}

/// `TBS_RESULT Tbsi_GetDeviceInfo(UINT32 Size, PVOID Info)`
type GetDeviceInfo = unsafe extern "system" fn(u32, *mut DeviceInfo) -> u32;

/// The `tpmVersion` that `Tbsi_GetDeviceInfo` gives.
///
/// # Errors
///
/// The error of the load of `tbs.dll`, which it takes only from `System32`,
/// or of its export, or the TBS error of the call. The text names which.
pub(super) fn tpm_version() -> io::Result<u32> {
    // SAFETY: the name is a NUL-terminated literal, and the flags ask for a
    // normal load from `System32`.
    let module = unsafe { LoadLibraryExW(w!("tbs.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map(Module)
        .map_err(|error| {
            io::Error::other(format!("tbs.dll does not load: {}", io::Error::from(error)))
        })?;
    let export = module
        .proc_address(s!("Tbsi_GetDeviceInfo"))
        .map_err(|error| io::Error::other(format!("Tbsi_GetDeviceInfo does not load: {error}")))?;
    // SAFETY: Microsoft documents the export with the signature of this type.
    let get_device_info = unsafe { core::mem::transmute::<Export, GetDeviceInfo>(export) };
    let mut info = DeviceInfo::default();
    // SAFETY: `info` holds as many bytes as the size says, and `module` keeps
    // the function loaded.
    let result = unsafe { get_device_info(size_of::<DeviceInfo>() as u32, &raw mut info) };
    // `TBS_SUCCESS` is 0.
    if result != 0 {
        return Err(io::Error::other(format!(
            "Tbsi_GetDeviceInfo returned the TBS error {result:#010x}"
        )));
    }
    Ok(info.tpm_version)
}

#[cfg(test)]
mod tests {
    /// The full OS that runs the test has `tbs.dll`, so the call is made. The
    /// PC need not have a TPM.
    #[test]
    fn the_call_is_made() {
        match super::tpm_version() {
            Ok(version) => assert!(version <= 2, "{version}"),
            Err(error) => assert!(
                error.to_string().contains("returned the TBS error"),
                "{error}"
            ),
        }
    }
}

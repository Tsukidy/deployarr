//! Enabling a privilege that the process's token holds.

use std::io;

use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID, WIN32_ERROR};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

/// Enables the privilege `name`, such as `SE_SHUTDOWN_NAME`, in the
/// process's token. LocalSystem and administrators hold most privileges,
/// disabled. Returns `false` when the token does not hold the privilege, so
/// it stays off.
///
/// # Errors
///
/// Any error from the calls that look up and enable the privilege.
pub(crate) fn enable(name: PCWSTR) -> io::Result<bool> {
    let mut luid = LUID::default();
    // SAFETY: `name` is a NUL-terminated literal, and `luid` is a valid place
    // for the result.
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &raw mut luid) }?;
    let mut token = HANDLE::default();
    // SAFETY: the process handle is the pseudo handle of this process, and
    // `token` is a valid place for the opened token.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &raw mut token) }?;
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` is open with `TOKEN_ADJUST_PRIVILEGES`, and
    // `privileges` outlives the call. The previous state is not needed.
    let adjusted =
        unsafe { AdjustTokenPrivileges(token, false, Some(&raw const privileges), 0, None, None) };
    // The call succeeds with this code when the token does not hold the
    // privilege. The next call can change the code, so it is read first.
    let held = WIN32_ERROR::from_thread() != ERROR_NOT_ALL_ASSIGNED;
    // SAFETY: the call above opened `token`, and nothing else closes it.
    let _ = unsafe { CloseHandle(token) };
    adjusted?;
    Ok(held)
}

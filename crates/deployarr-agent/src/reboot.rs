//! Restarting Windows for a step: the marker that the restart clears, and
//! the restart itself.
//!
//! The agent saves the run's state, then writes the marker, then restarts
//! Windows. At start it refuses to resume while the marker exists.
//! `docs/architecture/agent.md#agent` and
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` hold
//! the rules. The [`Reboot`] trait lets the tests check that order without
//! restarting Windows.

use std::io;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, LUID, WIN32_ERROR,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW,
    RegOpenKeyExW,
};
use windows::Win32::System::Shutdown::{
    InitiateShutdownW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_APPLICATION,
    SHTDN_REASON_MINOR_INSTALLATION, SHUTDOWN_FORCE_OTHERS, SHUTDOWN_FORCE_SELF, SHUTDOWN_RESTART,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PCWSTR};

#[cfg(test)]
mod tests;

/// The marker that a restart clears, and the restart.
///
/// [`WindowsReboot`] is the real one. Tests use a fake that records the
/// order of the calls.
pub trait Reboot {
    /// Whether the marker exists, so Windows has not restarted since the
    /// agent wrote it.
    ///
    /// # Errors
    ///
    /// Any error from reading the marker.
    fn marker_exists(&mut self) -> io::Result<bool>;

    /// Writes the marker. The next restart of Windows clears it.
    ///
    /// # Errors
    ///
    /// Any error from writing the marker.
    fn write_marker(&mut self) -> io::Result<()>;

    /// Asks Windows to restart now. It returns once Windows has started to
    /// restart.
    ///
    /// # Errors
    ///
    /// Any error from asking for the restart.
    fn reboot(&mut self) -> io::Result<()>;
}

/// The marker key, under `HKEY_LOCAL_MACHINE`.
pub const MARKER_KEY: &str = r"SOFTWARE\Deployarr\PendingReboot";

/// The [`Reboot`] of the running Windows. The marker is a volatile registry
/// key, and the restart is `InitiateShutdownW`.
#[derive(Debug)]
pub struct WindowsReboot {
    root: HKEY,
    key: HSTRING,
}

impl WindowsReboot {
    /// The marker `HKLM\SOFTWARE\Deployarr\PendingReboot`.
    pub fn new() -> Self {
        Self {
            root: HKEY_LOCAL_MACHINE,
            key: HSTRING::from(MARKER_KEY),
        }
    }

    /// A marker at `key` under `root`, for tests.
    #[cfg(test)]
    fn at(root: HKEY, key: &str) -> Self {
        Self {
            root,
            key: HSTRING::from(key),
        }
    }
}

impl Default for WindowsReboot {
    fn default() -> Self {
        Self::new()
    }
}

/// The I/O error for a Win32 error code.
fn win32(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code.0.cast_signed())
}

impl Reboot for WindowsReboot {
    /// Opens the key with `KEY_QUERY_VALUE`. `ERROR_FILE_NOT_FOUND` means the
    /// key is missing.
    fn marker_exists(&mut self) -> io::Result<bool> {
        let mut handle = HKEY::default();
        // SAFETY: `self.key` is NUL-terminated and outlives the call, and
        // `handle` is a valid place for the opened key.
        let status =
            unsafe { RegOpenKeyExW(self.root, &self.key, None, KEY_QUERY_VALUE, &raw mut handle) };
        match status {
            ERROR_SUCCESS => {
                // SAFETY: the call above opened `handle`, and nothing else
                // uses it. Closing a key that was only opened loses nothing.
                let _ = unsafe { RegCloseKey(handle) };
                Ok(true)
            }
            ERROR_FILE_NOT_FOUND => Ok(false),
            error => Err(win32(error)),
        }
    }

    /// Creates the key with `REG_OPTION_VOLATILE`, so Windows keeps it in
    /// memory only, and a restart clears it. The call also creates each
    /// missing key above it as volatile.
    fn write_marker(&mut self) -> io::Result<()> {
        let mut handle = HKEY::default();
        // SAFETY: `self.key` is NUL-terminated and outlives the call, and
        // `handle` is a valid place for the new key.
        let status = unsafe {
            RegCreateKeyExW(
                self.root,
                &self.key,
                None,
                PCWSTR::null(),
                REG_OPTION_VOLATILE,
                KEY_QUERY_VALUE,
                None,
                &raw mut handle,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32(status));
        }
        // SAFETY: the call above opened `handle`, and nothing else uses it.
        // The key holds no value, so closing it loses nothing.
        let _ = unsafe { RegCloseKey(handle) };
        Ok(())
    }

    /// Enables `SeShutdownPrivilege`, and calls `InitiateShutdownW` to
    /// restart at once. It logs off every session by force, the agent's own
    /// too, so a logged-on user cannot stop the restart.
    fn reboot(&mut self) -> io::Result<()> {
        enable_shutdown_privilege()?;
        // SAFETY: the call takes no pointers: a null machine name is this
        // PC, and a null message shows none.
        let status = unsafe {
            InitiateShutdownW(
                PCWSTR::null(),
                PCWSTR::null(),
                0,
                SHUTDOWN_RESTART | SHUTDOWN_FORCE_OTHERS | SHUTDOWN_FORCE_SELF,
                SHTDN_REASON_MAJOR_APPLICATION
                    | SHTDN_REASON_MINOR_INSTALLATION
                    | SHTDN_REASON_FLAG_PLANNED,
            )
        };
        match WIN32_ERROR(status) {
            ERROR_SUCCESS => Ok(()),
            error => Err(win32(error)),
        }
    }
}

/// Enables `SeShutdownPrivilege` in the process's token. LocalSystem and
/// administrators hold it, disabled. When the token does not hold it,
/// `InitiateShutdownW` fails with `ERROR_ACCESS_DENIED`.
fn enable_shutdown_privilege() -> io::Result<()> {
    let mut luid = LUID::default();
    // SAFETY: the name is a NUL-terminated literal, and `luid` is a valid
    // place for the result.
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &raw mut luid) }?;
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
    // SAFETY: the call above opened `token`, and nothing else closes it.
    let _ = unsafe { CloseHandle(token) };
    adjusted.map_err(io::Error::from)
}

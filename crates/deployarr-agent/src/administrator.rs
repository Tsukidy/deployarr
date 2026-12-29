//! The built-in Administrator account, which the agent turns off at the end
//! of a deployment.
//!
//! `docs/architecture/end-state.md#built-in-administrator-account` holds the
//! rules. The agent finds the account by its relative ID, not by its name,
//! because the account can be renamed. It uses the network management
//! functions in `netapi32.dll`, not WMI.

use std::fmt;
use std::io;

use deployarr_core::end_state::EndState;
use deployarr_core::image::InstallationType;
use windows::Win32::Foundation::ERROR_MORE_DATA;
use windows::Win32::NetworkManagement::NetManagement::{
    FILTER_NORMAL_ACCOUNT, MAX_PREFERRED_LENGTH, NERR_Success, NetApiBufferFree, NetUserEnum,
    NetUserSetInfo, UF_ACCOUNTDISABLE, USER_ACCOUNT_FLAGS, USER_INFO_20, USER_INFO_1008,
};
use windows::core::{HSTRING, PCWSTR};

#[cfg(test)]
mod tests;

/// The relative ID of the built-in Administrator account. Its SID is
/// `S-1-5-21-<machine>-500`, whatever its name is.
const ADMINISTRATOR_RID: u32 = 500;

/// Whether a deployment turns off the built-in Administrator account.
///
/// Every deployment does, except one that leaves a Server image for the
/// customer's OOBE, which sets that account's password.
pub fn turns_off(end_state: EndState, installation_type: InstallationType) -> bool {
    match end_state {
        EndState::ReadyToUse => true,
        EndState::CustomerOobe => !installation_type.is_server(),
    }
}

/// Turns off the built-in Administrator account and reads its state back. An
/// account that is already off is not an error, so the call can run again
/// after a crash.
///
/// # Errors
///
/// An [`AccountError`] when the account cannot be found, read, or changed, or
/// when it is still on after the change.
pub fn turn_off() -> Result<(), AccountError> {
    turn_off_account(ADMINISTRATOR_RID, disable)
}

/// [`turn_off`] for the local account with the relative ID `rid`, with
/// `disable` as the call that changes the account.
fn turn_off_account(
    rid: u32,
    disable: impl FnOnce(&Account) -> io::Result<()>,
) -> Result<(), AccountError> {
    let account = find(rid)?;
    if !account.is_on() {
        return Ok(());
    }
    disable(&account).map_err(AccountError::Change)?;
    if find(rid)?.is_on() {
        return Err(AccountError::StillOn(rid));
    }
    Ok(())
}

/// Why the account is not turned off.
#[derive(Debug)]
pub enum AccountError {
    /// The local accounts could not be read.
    Read(io::Error),
    /// No local account has this relative ID.
    NotFound(u32),
    /// Windows refused to turn the account off.
    Change(io::Error),
    /// Windows reported no error, and the account with this relative ID is
    /// still on.
    StillOn(u32),
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the local accounts: {error}"),
            Self::NotFound(rid) => write!(f, "no local account has the relative ID {rid}"),
            Self::Change(error) => {
                write!(
                    f,
                    "cannot turn off the built-in Administrator account: {error}"
                )
            }
            Self::StillOn(rid) => write!(
                f,
                "the built-in Administrator account, with the relative ID {rid}, is still on after the agent turned it off"
            ),
        }
    }
}

impl std::error::Error for AccountError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) | Self::Change(error) => Some(error),
            Self::NotFound(_) | Self::StillOn(_) => None,
        }
    }
}

/// A local account, as `NetUserEnum` lists it at level 20.
struct Account {
    name: HSTRING,
    flags: USER_ACCOUNT_FLAGS,
}

impl Account {
    fn is_on(&self) -> bool {
        self.flags.0 & UF_ACCOUNTDISABLE.0 == 0
    }
}

/// The local account with the relative ID `rid`.
fn find(rid: u32) -> Result<Account, AccountError> {
    let mut resume = 0;
    loop {
        let mut buffer = std::ptr::null_mut();
        let (mut read, mut total) = (0, 0);
        // SAFETY: a null server name is this PC. The other pointers are valid
        // places for the call's results.
        let status = unsafe {
            NetUserEnum(
                PCWSTR::null(),
                20,
                FILTER_NORMAL_ACCOUNT,
                &raw mut buffer,
                MAX_PREFERRED_LENGTH,
                &raw mut read,
                &raw mut total,
                Some(&raw mut resume),
            )
        };
        let page = NetBuffer(buffer);
        if status != NERR_Success && status != ERROR_MORE_DATA.0 {
            return Err(AccountError::Read(net_error(status)));
        }
        if let Some(account) = page.account(read, rid) {
            return Ok(account);
        }
        // A page with no account would repeat forever.
        if status == NERR_Success || read == 0 {
            return Err(AccountError::NotFound(rid));
        }
    }
}

/// Sets `UF_ACCOUNTDISABLE` on `account` and keeps its other flags.
fn disable(account: &Account) -> io::Result<()> {
    let info = USER_INFO_1008 {
        usri1008_flags: USER_ACCOUNT_FLAGS(account.flags.0 | UF_ACCOUNTDISABLE.0),
    };
    // SAFETY: a null server name is this PC. The name is NUL-terminated, and
    // `info` is the structure that level 1008 names. Both outlive the call.
    let status = unsafe {
        NetUserSetInfo(
            PCWSTR::null(),
            &account.name,
            1008,
            (&raw const info).cast(),
            None,
        )
    };
    if status == NERR_Success {
        Ok(())
    } else {
        Err(net_error(status))
    }
}

/// The error for a network management function's status, which is a Win32
/// error code or an `NERR` code.
fn net_error(status: u32) -> io::Error {
    io::Error::from_raw_os_error(status.cast_signed())
}

/// A buffer that `NetUserEnum` allocated, or null. Dropping it frees it.
struct NetBuffer(*mut u8);

impl NetBuffer {
    /// The account with the relative ID `rid` among the buffer's `count`
    /// entries.
    fn account(&self, count: u32, rid: u32) -> Option<Account> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: `NetUserEnum` wrote `count` entries of level 20 at the
        // start of the buffer, which it aligned for them.
        let entries =
            unsafe { std::slice::from_raw_parts(self.0.cast::<USER_INFO_20>(), count as usize) };
        let entry = entries.iter().find(|entry| entry.usri20_user_id == rid)?;
        // SAFETY: the name points to a NUL-terminated string in the buffer.
        let name = unsafe { entry.usri20_name.to_hstring() };
        Some(Account {
            name,
            flags: entry.usri20_flags,
        })
    }
}

impl Drop for NetBuffer {
    fn drop(&mut self) {
        // SAFETY: `NetUserEnum` allocated the buffer, and nothing uses it
        // after this. Freeing a null buffer does nothing.
        unsafe { NetApiBufferFree(Some(self.0.cast())) };
    }
}

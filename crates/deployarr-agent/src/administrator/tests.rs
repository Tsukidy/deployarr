//! Tests that read the built-in Administrator account of the Windows that
//! runs them, and turn off a local account that they create. No test changes
//! the built-in account. They need an administrator, which the CI runner is.

use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use deployarr_core::end_state::EndState;
use deployarr_core::image::InstallationType;
use windows::Win32::NetworkManagement::NetManagement::{
    NERR_Success, NetUserAdd, NetUserDel, UF_SCRIPT, USER_INFO_1, USER_PRIV_USER,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::{ADMINISTRATOR_RID, AccountError, disable, find, turn_off_account, turns_off};

/// Held by each test that lists the accounts, because `NetUserEnum` can fail
/// with `NERR_UserNotFound` when another test deletes its account meanwhile.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The output of a Windows PowerShell command, without the line end.
fn powershell(command: &str) -> String {
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        // PowerShell 7 sets this to its own modules, which Windows
        // PowerShell cannot load.
        .env_remove("PSModulePath")
        .output()
        .expect("start Windows PowerShell");
    assert!(
        output.status.success(),
        "{command} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A local account that is on. Dropping it deletes it.
struct TestAccount {
    name: HSTRING,
    rid: u32,
}

impl TestAccount {
    fn create(label: &str) -> Self {
        // A local account's name holds at most 20 characters.
        let name = HSTRING::from(format!("dpl-{label}-{}", std::process::id()));
        let mut random = [0_u8; 16];
        // SAFETY: `random` is a valid place for the random bytes.
        unsafe {
            windows::Win32::Security::Cryptography::BCryptGenRandom(
                None,
                &mut random,
                windows::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        }
        .ok()
        .expect("make a password");
        let password = HSTRING::from(format!("Aa1!{:x}", u128::from_le_bytes(random)));
        let info = USER_INFO_1 {
            usri1_name: PWSTR(name.as_ptr().cast_mut()),
            usri1_password: PWSTR(password.as_ptr().cast_mut()),
            usri1_password_age: 0,
            usri1_priv: USER_PRIV_USER,
            usri1_home_dir: PWSTR::null(),
            usri1_comment: PWSTR::null(),
            usri1_flags: UF_SCRIPT,
            usri1_script_path: PWSTR::null(),
        };
        // SAFETY: a null server name is this PC, and `info` is the structure
        // that level 1 names. The call only reads it and its strings, which
        // outlive the call.
        let status = unsafe { NetUserAdd(PCWSTR::null(), 1, (&raw const info).cast(), None) };
        assert_eq!(status, NERR_Success, "create the account {name:?}");
        let mut account = Self { name, rid: 0 };
        account.rid = powershell(&format!(
            "(Get-LocalUser -Name '{}').SID.Value.Split('-')[-1]",
            account.name.to_string_lossy()
        ))
        .parse()
        .expect("the SID ends with a relative ID");
        account
    }

    /// Whether the account is on, as `Get-LocalUser` reads it.
    fn enabled(&self) -> String {
        powershell(&format!(
            "(Get-LocalUser -Name '{}').Enabled",
            self.name.to_string_lossy()
        ))
    }
}

impl Drop for TestAccount {
    fn drop(&mut self) {
        // SAFETY: a null server name is this PC, and the name is
        // NUL-terminated.
        unsafe { NetUserDel(PCWSTR::null(), &self.name) };
    }
}

#[test]
fn only_a_customer_oobe_on_a_server_image_leaves_the_account_on() {
    use EndState::{CustomerOobe, ReadyToUse};
    use InstallationType::{Client, Server, ServerCore};

    for (end_state, installation_type, expected) in [
        (ReadyToUse, Client, true),
        (ReadyToUse, Server, true),
        (ReadyToUse, ServerCore, true),
        (CustomerOobe, Client, true),
        (CustomerOobe, Server, false),
        (CustomerOobe, ServerCore, false),
    ] {
        assert_eq!(
            turns_off(end_state, installation_type),
            expected,
            "{end_state:?} on {installation_type}"
        );
    }
}

#[test]
fn the_built_in_account_is_found_by_its_relative_id_and_its_state_is_read() {
    let _serial = serial();
    let account = find(ADMINISTRATOR_RID).expect("find the built-in account");
    let expected = powershell(
        "Get-LocalUser | Where-Object { $_.SID.Value -like 'S-1-5-21-*-500' } | ForEach-Object { $_.Name; $_.Enabled }",
    );
    let expected: Vec<_> = expected.lines().map(str::trim).collect();
    let state = if account.is_on() { "True" } else { "False" };
    assert_eq!([account.name.to_string_lossy().as_str(), state], *expected);
}

#[test]
fn an_account_is_turned_off_once_and_a_second_run_changes_nothing() {
    let _serial = serial();
    let account = TestAccount::create("off");
    assert_eq!(account.enabled(), "True");
    let before = find(account.rid).expect("find the account");
    assert!(before.is_on());
    assert_eq!(before.name, account.name);

    turn_off_account(account.rid, disable).expect("turn the account off");
    assert_eq!(account.enabled(), "False");
    let after = find(account.rid).expect("find the account again");
    assert!(!after.is_on());
    // Only the one flag changed.
    assert_eq!(after.flags.0, before.flags.0 | 2);

    turn_off_account(account.rid, |_| {
        panic!("the agent changed an account that is already off")
    })
    .expect("an account that is off is not an error");
}

#[test]
fn an_account_that_is_still_on_after_the_call_is_an_error() {
    let _serial = serial();
    let account = TestAccount::create("on");
    let error = turn_off_account(account.rid, |_| Ok(())).expect_err("the account is still on");
    assert!(matches!(error, AccountError::StillOn(_)), "{error:?}");
    assert_eq!(account.enabled(), "True");
}

#[test]
fn a_relative_id_that_no_account_has_is_an_error() {
    let _serial = serial();
    let error = turn_off_account(u32::MAX, disable).expect_err("no account has the ID");
    assert!(
        matches!(error, AccountError::NotFound(u32::MAX)),
        "{error:?}"
    );
}

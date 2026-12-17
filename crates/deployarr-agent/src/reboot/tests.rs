//! Tests of the volatile marker key, under `HKEY_CURRENT_USER`, on the
//! Windows that runs them. CI runs them on its Windows job. No test restarts
//! Windows.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_OPTION_NON_VOLATILE, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW,
};
use windows::core::{HSTRING, PCWSTR};

use super::{Reboot, WindowsReboot};

/// `ERROR_CHILD_MUST_BE_VOLATILE`: a key under a volatile key must be
/// volatile too.
const ERROR_CHILD_MUST_BE_VOLATILE: WIN32_ERROR = WIN32_ERROR(1021);

/// A key under `HKCU\Software` that no other test run uses. Dropping it
/// deletes it and every key under it.
struct TestKey(String);

impl TestKey {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        Self(format!(
            r"Software\deployarr-reboot-test-{}-{nanos}",
            std::process::id()
        ))
    }
}

impl Drop for TestKey {
    fn drop(&mut self) {
        // SAFETY: the path is NUL-terminated and outlives the call.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0)) };
    }
}

#[test]
fn the_marker_is_a_volatile_key_that_exists_once_written() {
    let test = TestKey::new();
    let marker = format!(r"{}\Deployarr\PendingReboot", test.0);
    let mut reboot = WindowsReboot::at(HKEY_CURRENT_USER, &marker);
    assert!(!reboot.marker_exists().expect("read the marker"));
    reboot.write_marker().expect("write the marker");
    assert!(reboot.marker_exists().expect("read the marker"));
    // Writing it again is no error.
    reboot.write_marker().expect("write the marker again");

    // Windows refuses a stable key under a volatile one, so the marker is
    // volatile, and a restart clears it.
    assert_eq!(
        create_stable(&format!(r"{marker}\Stable")),
        ERROR_CHILD_MUST_BE_VOLATILE
    );
}

#[test]
fn the_marker_creates_its_missing_parent_as_volatile() {
    let test = TestKey::new();
    let parent = format!(r"{}\Deployarr", test.0);
    let marker = format!(r"{parent}\PendingReboot");
    let mut parent_key = WindowsReboot::at(HKEY_CURRENT_USER, &parent);
    assert!(!parent_key.marker_exists().expect("read the parent"));
    WindowsReboot::at(HKEY_CURRENT_USER, &marker)
        .write_marker()
        .expect("write the marker");
    assert!(parent_key.marker_exists().expect("read the parent"));

    // A stable key beside the marker is refused, so the marker created its
    // parent volatile, and a restart clears the parent too.
    assert_eq!(
        create_stable(&format!(r"{parent}\Stable")),
        ERROR_CHILD_MUST_BE_VOLATILE
    );
}

/// Creates the stable key `path` under `HKEY_CURRENT_USER`, and returns the
/// status of the call.
fn create_stable(path: &str) -> WIN32_ERROR {
    let key = HSTRING::from(path);
    let mut handle = HKEY::default();
    // SAFETY: `key` is NUL-terminated and outlives the call, and `handle`
    // is a valid place for the new key.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &key,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_QUERY_VALUE,
            None,
            &raw mut handle,
            None,
        )
    };
    if status == ERROR_SUCCESS {
        // SAFETY: the call above opened `handle`, and nothing else uses it.
        let _ = unsafe { RegCloseKey(handle) };
    }
    status
}

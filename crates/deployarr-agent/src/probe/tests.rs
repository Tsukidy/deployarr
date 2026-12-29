//! Tests that read the Windows that runs them. CI runs them on its Windows
//! job.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use deployarr_core::condition::MsiProduct;
use deployarr_core::evaluate::{Probe, ProbeError, RegKey, RegValue, WmiError};
use time::OffsetDateTime;
use uuid::Uuid;
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    KEY_WRITE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

use super::WindowsProbe;

/// `HRESULT_FROM_WIN32(ERROR_INVALID_PARAMETER)`.
const INVALID_PARAMETER: i32 = 0x8007_0057_u32.cast_signed();

/// A name that no other test run uses at the same time.
fn unique_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    format!(
        "deployarr-probe-test-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn key(text: &str) -> RegKey {
    RegKey::parse(text).expect("the test key starts with a hive")
}

fn system_root() -> String {
    std::env::var("SystemRoot").expect("Windows sets SystemRoot")
}

/// A registry key under `HKEY_CURRENT_USER\Software` that the test creates
/// and deletes, with its subtree, when it drops.
pub(crate) struct TestKey {
    path: String,
    handle: HKEY,
}

impl TestKey {
    pub(crate) fn create() -> Self {
        let path = format!("Software\\{}", unique_name());
        let mut handle = HKEY::default();
        let path_units = wide(&path);
        // SAFETY: `path_units` is NUL-terminated, and `handle` is a valid
        // place for the new key.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path_units.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &raw mut handle,
                None,
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "create HKCU\\{path}");
        Self { path, handle }
    }

    pub(crate) fn set(&self, name: &str, reg_type: REG_VALUE_TYPE, data: &[u8]) {
        let name_units = wide(name);
        // SAFETY: the key is open for writing, and `name_units` is
        // NUL-terminated.
        let status = unsafe {
            RegSetValueExW(
                self.handle,
                PCWSTR(name_units.as_ptr()),
                None,
                reg_type,
                Some(data),
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "set {name}");
    }

    pub(crate) fn set_text(&self, name: &str, reg_type: REG_VALUE_TYPE, text: &str) {
        let bytes: Vec<u8> = wide(text)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        self.set(name, reg_type, &bytes);
    }

    /// The key's full name, as a `registry` condition writes it.
    pub(crate) fn full_name(&self) -> String {
        format!("HKEY_CURRENT_USER\\{}", self.path)
    }
}

impl Drop for TestKey {
    fn drop(&mut self) {
        let path_units = wide(&self.path);
        // SAFETY: the key is open, and `path_units` is NUL-terminated.
        unsafe {
            let _ = RegCloseKey(self.handle);
            // With a subkey, `RegDeleteTreeW` deletes the subkey too.
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path_units.as_ptr()));
        }
    }
}

#[test]
fn env_var_reads_the_process_environment() {
    let probe = WindowsProbe;
    assert_eq!(probe.env_var("SystemRoot"), Some(system_root()));
    assert_eq!(probe.env_var("DEPLOYARR_NO_SUCH_VARIABLE_649"), None);
    assert_eq!(probe.env_var("A=B"), None);
    assert_eq!(probe.env_var("A\0B"), None);
}

#[test]
fn registry_key_exists_reads_a_key_that_the_test_creates() {
    let probe = WindowsProbe;
    let test_key = TestKey::create();
    assert_eq!(
        probe.registry_key_exists(&key(&test_key.full_name())),
        Ok(true)
    );
    let missing = format!("{}\\Missing", test_key.full_name());
    assert_eq!(probe.registry_key_exists(&key(&missing)), Ok(false));
    let in_missing = format!("{}\\Missing\\Deeper", test_key.full_name());
    assert_eq!(probe.registry_key_exists(&key(&in_missing)), Ok(false));
    // The same path under each other hive is missing, so only
    // `HKEY_CURRENT_USER` reads the current user's hive.
    for hive in ["HKEY_LOCAL_MACHINE", "HKEY_CURRENT_CONFIG", "HKEY_USERS"] {
        let elsewhere = format!("{hive}\\{}", test_key.path);
        assert_eq!(
            probe.registry_key_exists(&key(&elsewhere)),
            Ok(false),
            "{elsewhere}"
        );
    }
}

#[test]
fn registry_key_exists_reads_every_hive() {
    let probe = WindowsProbe;
    for name in [
        "HKEY_LOCAL_MACHINE\\SOFTWARE",
        "HKEY_CURRENT_USER\\Software",
        "HKEY_CURRENT_CONFIG\\System",
        "HKEY_USERS\\.DEFAULT",
        // An empty path names the hive's root key.
        "HKEY_LOCAL_MACHINE\\",
        "HKEY_USERS\\",
    ] {
        assert_eq!(probe.registry_key_exists(&key(name)), Ok(true), "{name}");
    }
    let missing = format!("HKEY_LOCAL_MACHINE\\SOFTWARE\\{}", unique_name());
    assert_eq!(probe.registry_key_exists(&key(&missing)), Ok(false));
}

#[test]
fn registry_key_exists_tells_the_hives_apart() {
    let probe = WindowsProbe;
    // Only `HKEY_LOCAL_MACHINE` holds `HARDWARE`, and only `HKEY_USERS` holds
    // `.DEFAULT`. With the test key under `HKEY_CURRENT_USER`, this shows
    // that each hive reads its own root key and no other.
    for (name, exists) in [
        ("HKEY_LOCAL_MACHINE\\HARDWARE", true),
        ("HKEY_CURRENT_USER\\HARDWARE", false),
        ("HKEY_CURRENT_CONFIG\\HARDWARE", false),
        ("HKEY_USERS\\HARDWARE", false),
        ("HKEY_USERS\\.DEFAULT", true),
        ("HKEY_LOCAL_MACHINE\\.DEFAULT", false),
        ("HKEY_CURRENT_USER\\.DEFAULT", false),
        ("HKEY_CURRENT_CONFIG\\.DEFAULT", false),
    ] {
        assert_eq!(probe.registry_key_exists(&key(name)), Ok(exists), "{name}");
    }
}

#[test]
fn registry_value_reads_each_type() {
    let probe = WindowsProbe;
    let test_key = TestKey::create();
    test_key.set("Dword", REG_DWORD, &0x1234_5678_u32.to_le_bytes());
    test_key.set("Qword", REG_QWORD, &0x1234_5678_9abc_def0_u64.to_le_bytes());
    test_key.set_text("Sz", REG_SZ, "Contoso 1.0");
    test_key.set_text("ExpandSz", REG_EXPAND_SZ, "%SystemRoot%\\System32");
    test_key.set_text("Empty", REG_SZ, "");
    test_key.set("Binary", REG_BINARY, &[1, 2, 3]);
    let reg_key = key(&test_key.full_name());

    let read = |name: &str| probe.registry_value(&reg_key, name);
    assert_eq!(read("Dword"), Ok(Some(RegValue::Dword(0x1234_5678))));
    assert_eq!(
        read("Qword"),
        Ok(Some(RegValue::Qword(0x1234_5678_9abc_def0)))
    );
    assert_eq!(read("Sz"), Ok(Some(RegValue::Sz("Contoso 1.0".into()))));
    assert_eq!(
        read("ExpandSz"),
        Ok(Some(RegValue::ExpandSz(format!(
            "{}\\System32",
            system_root()
        ))))
    );
    assert_eq!(read("Empty"), Ok(Some(RegValue::Sz(String::new()))));
    assert_eq!(read("Binary"), Ok(Some(RegValue::Other(REG_BINARY.0))));
    assert_eq!(read("Missing"), Ok(None));
}

#[test]
fn registry_value_reads_a_long_string() {
    let probe = WindowsProbe;
    let test_key = TestKey::create();
    let long = "x".repeat(5000);
    test_key.set_text("Long", REG_SZ, &long);
    assert_eq!(
        probe.registry_value(&key(&test_key.full_name()), "Long"),
        Ok(Some(RegValue::Sz(long)))
    );
}

#[test]
fn registry_value_in_a_missing_key_is_missing() {
    let probe = WindowsProbe;
    let missing = format!("HKEY_CURRENT_USER\\Software\\{}", unique_name());
    assert_eq!(probe.registry_value(&key(&missing), "Value"), Ok(None));
}

#[test]
fn registry_reads_fail_on_a_nul() {
    let probe = WindowsProbe;
    let error = ProbeError::new(INVALID_PARAMETER);
    assert_eq!(
        probe.registry_key_exists(&key("HKEY_CURRENT_USER\\A\0B")),
        Err(error)
    );
    assert_eq!(
        probe.registry_value(&key("HKEY_CURRENT_USER\\Software"), "A\0B"),
        Err(error)
    );
}

/// A folder under the temporary folder that the test creates and deletes
/// when it drops.
struct TestFolder(PathBuf);

impl TestFolder {
    fn create() -> Self {
        let path = std::env::temp_dir().join(unique_name());
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }

    fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).expect("write the test file");
        path
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(path: &Path) -> &str {
    path.to_str().expect("the test path is UTF-8")
}

/// `time` as an [`OffsetDateTime`].
fn date_time(time: SystemTime) -> OffsetDateTime {
    let since = time.duration_since(UNIX_EPOCH).expect("after 1970");
    let nanos = i128::try_from(since.as_nanos()).expect("fits in i128");
    OffsetDateTime::from_unix_timestamp_nanos(nanos).expect("in range")
}

#[test]
fn file_and_folder_checks_read_what_the_test_creates() {
    let probe = WindowsProbe;
    let folder = TestFolder::create();
    let file = folder.file("probe.txt", b"deployarr");
    let folder_path = text(&folder.0);
    let file_path = text(&file);

    assert_eq!(probe.file_exists(file_path), Ok(true));
    assert_eq!(probe.folder_exists(file_path), Ok(false));
    assert_eq!(probe.folder_exists(folder_path), Ok(true));
    assert_eq!(probe.file_exists(folder_path), Ok(false));

    let missing = folder.0.join("missing.txt");
    assert_eq!(probe.file_exists(text(&missing)), Ok(false));
    assert_eq!(probe.folder_exists(text(&missing)), Ok(false));
    let in_missing = folder.0.join("missing").join("file.txt");
    assert_eq!(probe.file_exists(text(&in_missing)), Ok(false));
    assert_eq!(probe.folder_exists(text(&in_missing)), Ok(false));
}

#[test]
fn modified_reads_the_last_write_time() {
    let probe = WindowsProbe;
    let folder = TestFolder::create();
    let file = folder.file("probe.txt", b"deployarr");
    let written = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|handle| handle.set_modified(written))
        .expect("set the file's last write time");
    assert_eq!(probe.modified(text(&file)), Ok(date_time(written)));

    let folder_written = std::fs::metadata(&folder.0)
        .and_then(|metadata| metadata.modified())
        .expect("read the folder's last write time");
    assert_eq!(
        probe.modified(text(&folder.0)),
        Ok(date_time(folder_written))
    );
}

#[test]
fn file_version_reads_a_system_file() {
    let probe = WindowsProbe;
    let kernel32 = format!("{}\\System32\\kernel32.dll", system_root());
    let version = probe
        .file_version(&kernel32)
        .expect("read the version")
        .expect("kernel32.dll has a version resource");
    // Windows 10, Windows 11, and Windows Server 2016 and later are 10.0.
    assert_eq!((version.major, version.minor), (10, 0), "{version:?}");
    assert!(version.build >= 10240, "{version:?}");
}

#[test]
fn file_version_of_a_file_without_a_version_resource_is_none() {
    let probe = WindowsProbe;
    let folder = TestFolder::create();
    let text_file = folder.file("probe.txt", b"deployarr");
    assert_eq!(probe.file_version(text(&text_file)), Ok(None));
    let empty_file = folder.file("empty.txt", b"");
    assert_eq!(probe.file_version(text(&empty_file)), Ok(None));
}

#[test]
fn file_reads_fail_on_a_nul() {
    let probe = WindowsProbe;
    let error = ProbeError::new(INVALID_PARAMETER);
    assert_eq!(probe.file_exists("C:\\A\0B"), Err(error));
    assert_eq!(probe.folder_exists("C:\\A\0B"), Err(error));
    assert_eq!(probe.file_version("C:\\A\0B"), Err(error));
    assert_eq!(probe.modified("C:\\A\0B"), Err(error));
}

#[test]
fn wmi_query_with_rows_is_true() {
    let probe = WindowsProbe;
    assert_eq!(
        probe.wmi_has_rows("root\\cimv2", "SELECT * FROM Win32_OperatingSystem"),
        Ok(true)
    );
}

#[test]
fn wmi_query_without_rows_is_false() {
    let probe = WindowsProbe;
    assert_eq!(
        probe.wmi_has_rows(
            "root\\cimv2",
            "SELECT * FROM Win32_OperatingSystem WHERE Caption = 'deployarr no such system'"
        ),
        Ok(false)
    );
}

#[test]
fn wmi_namespace_that_does_not_exist_is_a_namespace_error() {
    let probe = WindowsProbe;
    let result = probe.wmi_has_rows(
        "root\\deployarr_no_such_namespace",
        "SELECT * FROM Win32_OperatingSystem",
    );
    assert!(matches!(result, Err(WmiError::Namespace(_))), "{result:?}");
}

#[test]
fn wmi_query_of_a_class_that_does_not_exist_is_a_query_error() {
    let probe = WindowsProbe;
    let result = probe.wmi_has_rows("root\\cimv2", "SELECT * FROM Deployarr_NoSuchClass");
    assert!(matches!(result, Err(WmiError::Query(_))), "{result:?}");
}

/// The subkey names of `path` under `root`. A missing key has none.
fn subkeys(root: HKEY, path: &str) -> Vec<String> {
    let Some(handle) = open(root, path) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0_u16; 256];
        let mut length = 256_u32;
        // SAFETY: the key is open, and `name` holds `length` units.
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &raw mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        assert_eq!(status, ERROR_SUCCESS, "enumerate {path}");
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    // SAFETY: the key is open, and nothing else uses it.
    let _ = unsafe { RegCloseKey(handle) };
    names
}

/// The value names under `path` under `root`. A missing key has none.
fn value_names(root: HKEY, path: &str) -> Vec<String> {
    let Some(handle) = open(root, path) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = vec![0_u16; 16_384];
        let mut length = 16_384_u32;
        // SAFETY: the key is open, and `name` holds `length` units.
        let status = unsafe {
            RegEnumValueW(
                handle,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &raw mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        assert_eq!(status, ERROR_SUCCESS, "enumerate the values of {path}");
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    // SAFETY: the key is open, and nothing else uses it.
    let _ = unsafe { RegCloseKey(handle) };
    names
}

fn open(root: HKEY, path: &str) -> Option<HKEY> {
    let path = wide(path);
    let mut handle = HKEY::default();
    // SAFETY: `path` is NUL-terminated, and `handle` is a valid place for
    // the opened key.
    let status = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(path.as_ptr()),
            None,
            KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
            &raw mut handle,
        )
    };
    (status == ERROR_SUCCESS).then_some(handle)
}

/// The GUID that Windows Installer writes in its registry as a packed GUID,
/// 32 hex digits with each field's digits in reverse order.
fn unpack(packed: &str) -> Option<Uuid> {
    if packed.len() != 32 || !packed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let reversed = |range: core::ops::Range<usize>| packed[range].chars().rev().collect::<String>();
    let mut text = format!(
        "{}-{}-{}-",
        reversed(0..8),
        reversed(8..12),
        reversed(12..16)
    );
    for (index, start) in (16..32).step_by(2).enumerate() {
        if index == 2 {
            text.push('-');
        }
        text.push_str(&reversed(start..start + 2));
    }
    Uuid::parse_str(&text).ok()
}

/// The packed ProductCodes of the products that Windows Installer installed
/// for the machine. Each has an `InstallProperties` key under the
/// `LocalSystem` user's data.
fn machine_products() -> Vec<String> {
    const PRODUCTS: &str =
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\UserData\\S-1-5-18\\Products";
    subkeys(HKEY_LOCAL_MACHINE, PRODUCTS)
        .into_iter()
        .filter(|packed| {
            open(
                HKEY_LOCAL_MACHINE,
                &format!("{PRODUCTS}\\{packed}\\InstallProperties"),
            )
            .map(|handle| {
                // SAFETY: the key is open, and nothing else uses it.
                let _ = unsafe { RegCloseKey(handle) };
            })
            .is_some()
        })
        .collect()
}

#[test]
fn installed_msi_finds_an_installed_product_by_its_product_code() {
    let probe = WindowsProbe;
    let products = machine_products();
    let packed = products
        .first()
        .expect("the test needs a product that Windows Installer installed for the machine");
    let code = unpack(packed).expect("a packed GUID");
    assert_eq!(
        probe.installed_msi(&MsiProduct::ProductCode(code)),
        Ok(true),
        "{code}"
    );
}

#[test]
fn installed_msi_finds_an_installed_product_by_its_upgrade_code() {
    const UPGRADE_CODES: &str = "SOFTWARE\\Classes\\Installer\\UpgradeCodes";
    let probe = WindowsProbe;
    let products = machine_products();
    let upgrade_code = subkeys(HKEY_LOCAL_MACHINE, UPGRADE_CODES)
        .into_iter()
        .find(|packed| {
            value_names(HKEY_LOCAL_MACHINE, &format!("{UPGRADE_CODES}\\{packed}"))
                .iter()
                .any(|product| products.contains(product))
        })
        .expect("the test needs a product for the machine that has an UpgradeCode");
    let code = unpack(&upgrade_code).expect("a packed GUID");
    assert_eq!(
        probe.installed_msi(&MsiProduct::UpgradeCode(code)),
        Ok(true),
        "{code}"
    );
}

#[test]
fn installed_msi_does_not_find_a_product_that_is_not_installed() {
    let probe = WindowsProbe;
    let code = Uuid::from_u128(0x6a4c_2f7e_0b1d_4e3a_9c58_d0e1_f2a3_b649);
    assert_eq!(
        probe.installed_msi(&MsiProduct::ProductCode(code)),
        Ok(false)
    );
    assert_eq!(
        probe.installed_msi(&MsiProduct::UpgradeCode(code)),
        Ok(false)
    );
}

#[test]
fn unpack_reads_a_packed_guid() {
    // Windows Installer packs {12345678-ABCD-EF01-2345-6789ABCDEF01} so.
    assert_eq!(
        unpack("87654321DCBA10FE32547698BADCFE10"),
        Uuid::parse_str("12345678-ABCD-EF01-2345-6789ABCDEF01").ok()
    );
}

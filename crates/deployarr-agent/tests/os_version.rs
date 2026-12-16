//! Whether the agent's manifest changes the Windows version that the version
//! APIs report.
//!
//! The test executable links without the manifest that the build script gives
//! `deployarr-agent.exe`. The test reads the version in its own process, then
//! copies its executable, adds the same manifest to the copy as a resource,
//! and runs the copy to read the version the same way. CI runs it on its
//! Windows job.
//!
//! `docs/architecture/agent.md#agent` gives the rule and the result.

#![cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_agent::probe::WindowsProbe;
use deployarr_core::evaluate::Probe;
use windows::Win32::Storage::FileSystem::{
    FILE_VER_GET_NEUTRAL, GetFileVersionInfoExW, GetFileVersionInfoSizeExW,
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::LibraryLoader::{
    BeginUpdateResourceW, EndUpdateResourceW, FindResourceW, UpdateResourceW,
};
use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
use windows::core::{PCWSTR, w};

/// The manifest that the build script embeds in `deployarr-agent.exe`.
const MANIFEST: &[u8] = include_bytes!("../deployarr-agent.manifest");

/// The resource type of a manifest, `RT_MANIFEST` in `winuser.h`.
const RT_MANIFEST: usize = 24;

/// The resource ID of an executable's manifest,
/// `CREATEPROCESS_MANIFEST_RESOURCE_ID` in `winuser.h`.
const MANIFEST_ID: usize = 1;

/// The language of the copy's manifest resource, US English, which is the
/// language `link.exe` gives an embedded manifest.
const MANIFEST_LANGUAGE: u16 = 0x0409;

/// Set in the copy's environment, so the test reports and returns.
const CHILD_VAR: &str = "DEPLOYARR_OS_VERSION_CHILD";

/// The start of the line on which the copy prints its report.
const REPORT_PREFIX: &str = "deployarr-os-version-report:";

/// This test's name, which the copy runs with `--exact`.
const TEST_NAME: &str = "version_apis_report_the_real_version_only_with_the_manifest";

/// The major and minor version that each read gives in one process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Report {
    /// Whether the process's executable holds a manifest resource.
    manifest: bool,
    /// `GetVersionExW`.
    get_version_ex: (u32, u32),
    /// `GetFileVersionInfoW` on `kernel32.dll`.
    file_version_info: (u32, u32),
    /// `GetFileVersionInfoExW` with `FILE_VER_GET_NEUTRAL` on `kernel32.dll`.
    file_version_info_neutral: (u32, u32),
    /// The agent's probe, which reads the `RT_VERSION` resource of
    /// `kernel32.dll` itself.
    version_resource: (u32, u32),
}

impl Report {
    fn read() -> Self {
        let kernel32 = format!(
            "{}\\System32\\kernel32.dll",
            std::env::var("SystemRoot").expect("Windows sets SystemRoot")
        );
        let probed = WindowsProbe
            .file_version(&kernel32)
            .expect("read the version resource")
            .expect("kernel32.dll has a version resource");
        Self {
            manifest: has_manifest(),
            get_version_ex: get_version_ex(),
            file_version_info: file_version_info(&kernel32, false),
            file_version_info_neutral: file_version_info(&kernel32, true),
            version_resource: (u32::from(probed.major), u32::from(probed.minor)),
        }
    }

    fn line(&self) -> String {
        let pair = |(major, minor): (u32, u32)| format!("{major}.{minor}");
        format!(
            "{REPORT_PREFIX} {} {} {} {} {}",
            u8::from(self.manifest),
            pair(self.get_version_ex),
            pair(self.file_version_info),
            pair(self.file_version_info_neutral),
            pair(self.version_resource),
        )
    }

    /// The report in a line of the copy's output. The test harness can put
    /// its own text before it on the same line.
    fn parse(line: &str) -> Option<Self> {
        let start = line.find(REPORT_PREFIX)? + REPORT_PREFIX.len();
        let mut fields = line[start..].split_whitespace();
        let manifest = match fields.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let mut pair = || -> Option<(u32, u32)> {
            let (major, minor) = fields.next()?.split_once('.')?;
            Some((major.parse().ok()?, minor.parse().ok()?))
        };
        let report = Self {
            manifest,
            get_version_ex: pair()?,
            file_version_info: pair()?,
            file_version_info_neutral: pair()?,
            version_resource: pair()?,
        };
        fields.next().is_none().then_some(report)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// An integer resource ID or type, which the resource functions take in
/// place of a string.
fn int_resource(id: usize) -> PCWSTR {
    PCWSTR(core::ptr::without_provenance(id))
}

/// Whether the executable of this process holds a manifest resource.
fn has_manifest() -> bool {
    // SAFETY: both names are integer resource IDs, and no module means the
    // executable of this process.
    let resource =
        unsafe { FindResourceW(None, int_resource(MANIFEST_ID), int_resource(RT_MANIFEST)) };
    !resource.is_invalid()
}

fn get_version_ex() -> (u32, u32) {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is an `OSVERSIONINFOW` whose size field is set.
    unsafe { GetVersionExW(&mut info) }.expect("GetVersionExW");
    (info.dwMajorVersion, info.dwMinorVersion)
}

/// The file version in the `VS_FIXEDFILEINFO` that `GetFileVersionInfoW`
/// gives, or `GetFileVersionInfoExW` with `FILE_VER_GET_NEUTRAL` when
/// `neutral` is set.
fn file_version_info(path: &str, neutral: bool) -> (u32, u32) {
    let path = wide(path);
    let path = PCWSTR(path.as_ptr());
    let mut handle = 0;
    // SAFETY: `path` is NUL-terminated and outlives the calls.
    let size = unsafe {
        if neutral {
            GetFileVersionInfoSizeExW(FILE_VER_GET_NEUTRAL, path, &mut handle)
        } else {
            GetFileVersionInfoSizeW(path, Some(&mut handle))
        }
    };
    assert_ne!(size, 0, "the version information has a size");
    let mut block = vec![0_u8; size as usize];
    // SAFETY: `block` holds `size` bytes, and `path` is as above.
    unsafe {
        if neutral {
            GetFileVersionInfoExW(
                FILE_VER_GET_NEUTRAL,
                path,
                None,
                size,
                block.as_mut_ptr().cast(),
            )
        } else {
            GetFileVersionInfoW(path, None, size, block.as_mut_ptr().cast())
        }
    }
    .expect("read the version information");
    let mut fixed: *mut c_void = core::ptr::null_mut();
    let mut length = 0_u32;
    // SAFETY: `block` holds the version information that the call above
    // wrote, and `\` names its `VS_FIXEDFILEINFO`.
    let found = unsafe { VerQueryValueW(block.as_ptr().cast(), w!("\\"), &mut fixed, &mut length) };
    assert!(
        found.as_bool(),
        "the version information has a VS_FIXEDFILEINFO"
    );
    assert!(length as usize >= size_of::<VS_FIXEDFILEINFO>());
    // SAFETY: `fixed` points to a `VS_FIXEDFILEINFO` inside `block`, which
    // is still alive. The read does not assume its alignment.
    let fixed = unsafe { fixed.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    (fixed.dwFileVersionMS >> 16, fixed.dwFileVersionMS & 0xFFFF)
}

/// A folder that no other test run uses. Dropping it deletes it.
struct TestDir(PathBuf);

impl TestDir {
    fn create() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "deployarr-os-version-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create the test folder");
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies this test's executable into `folder` and adds the agent's manifest
/// to the copy.
fn manifested_copy(folder: &Path) -> PathBuf {
    let copy = folder.join("os-version-manifested.exe");
    std::fs::copy(
        std::env::current_exe().expect("the test's executable"),
        &copy,
    )
    .expect("copy the test's executable");
    let path = wide(copy.to_str().expect("the temp folder is valid UTF-8"));
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let update = unsafe { BeginUpdateResourceW(PCWSTR(path.as_ptr()), false) }
        .expect("open the copy for a resource update");
    // SAFETY: `update` is open, both names are integer resource IDs, and
    // `MANIFEST` holds `len` bytes.
    let added = unsafe {
        UpdateResourceW(
            update,
            int_resource(RT_MANIFEST),
            int_resource(MANIFEST_ID),
            MANIFEST_LANGUAGE,
            Some(MANIFEST.as_ptr().cast()),
            MANIFEST.len() as u32,
        )
    };
    // SAFETY: `update` is open. The update is discarded when the add failed.
    let written = unsafe { EndUpdateResourceW(update, added.is_err()) };
    added.expect("add the manifest to the copy");
    written.expect("write the copy's resources");
    copy
}

#[test]
fn version_apis_report_the_real_version_only_with_the_manifest() {
    let own = Report::read();
    if std::env::var_os(CHILD_VAR).is_some() {
        println!("{}", own.line());
        return;
    }

    let folder = TestDir::create();
    let copy = manifested_copy(&folder.0);
    let output = Command::new(&copy)
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_VAR, "1")
        .output()
        .expect("run the copy");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "the copy failed: {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let manifested = stdout
        .lines()
        .find_map(Report::parse)
        .unwrap_or_else(|| panic!("the copy printed no report:\n{stdout}"));

    let reports = format!("without the manifest: {own:?}\nwith the manifest: {manifested:?}");
    assert!(!own.manifest, "{reports}");
    assert!(manifested.manifest, "{reports}");
    // Windows 10, Windows 11, and Windows Server 2016 and later are 10.0.
    let real = (10, 0);
    assert_eq!(own.version_resource, real, "{reports}");
    assert_eq!(
        manifested,
        Report {
            manifest: true,
            get_version_ex: real,
            file_version_info: real,
            file_version_info_neutral: real,
            version_resource: real,
        },
        "{reports}"
    );
    assert_eq!(own.get_version_ex, (6, 2), "{reports}");
    assert_eq!(own.file_version_info, (6, 2), "{reports}");
}

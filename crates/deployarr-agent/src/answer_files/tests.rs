//! Tests that delete answer files in a test folder on the Windows that runs
//! them. Folders stand for the Windows folder and the system drive, and a
//! key under `HKEY_CURRENT_USER` for the `Setup` key.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use deployarr_core::evaluate::RegKey;
use windows::Win32::System::Registry::{REG_DWORD, REG_SZ};

use super::{Places, VALUE, delete, read_value};
use crate::probe::tests::TestKey;
use crate::testing::TestDir;

/// The text of each answer file, which no log line or error may hold.
const SECRET: &str = "hunter2-answer";

/// The files that the Answer files section lists, under the system drive.
const LISTED: [&str; 7] = [
    r"Autounattend.xml",
    r"Unattend.xml",
    r"Windows\Panther\Autounattend.xml",
    r"Windows\Panther\Unattend.xml",
    r"Windows\Panther\Unattend\Autounattend.xml",
    r"Windows\Panther\Unattend\Unattend.xml",
    r"Windows\System32\Sysprep\Unattend.xml",
];

/// Files beside the listed ones, which must stay.
const OTHERS: [&str; 9] = [
    r"Users\Unattend.xml",
    r"Windows\Panther\setupact.log",
    r"Windows\Panther\unattend-original.xml",
    r"Windows\Panther\Unattend\notes.txt",
    r"Windows\System32\Sysprep\Autounattend.xml",
    r"Windows\System32\Sysprep\sysprep.exe",
    r"Windows\System32\Unattend.xml",
    r"Windows\Unattend.xml",
    r"unattend.xml.bak",
];

/// Folders that stand for the system drive, with the Windows folder in it, and
/// for another drive, and a key that stands for the `Setup` key.
struct Pc {
    dir: TestDir,
    key: TestKey,
    places: Places,
}

impl Pc {
    /// A PC with none of the listed files, and every other one.
    fn new() -> Self {
        let dir = TestDir::create("answer-files");
        let drive = dir.file("drive");
        let key = TestKey::create();
        let places = Places {
            windows: drive.join("Windows"),
            system_drive: drive,
            setup: RegKey::parse(&key.full_name()).expect("the key starts with a hive"),
        };
        for folder in [
            r"drive\Users",
            r"drive\Windows\Panther\Unattend",
            r"drive\Windows\System32\Sysprep",
            "other",
        ] {
            fs::create_dir_all(dir.file(folder)).expect("make a folder");
        }
        let pc = Self { dir, key, places };
        for file in OTHERS {
            pc.write(file);
        }
        fs::write(pc.dir.file(r"other\Unattend.xml"), SECRET).expect("write the other file");
        pc
    }

    fn path(&self, file: &str) -> PathBuf {
        self.places.system_drive.join(file)
    }

    fn write(&self, file: &str) {
        fs::write(self.path(file), SECRET).expect("write a file");
    }

    fn name_file(&self, file: &Path) {
        self.key.set_text(
            VALUE,
            REG_SZ,
            file.to_str().expect("the temp folder is valid UTF-8"),
        );
    }

    fn has_value(&self) -> bool {
        read_value(&self.places).expect("read the value").is_some()
    }

    /// Runs [`delete`], and checks that neither the log nor an error holds a
    /// file's text. Returns the files, or the error's text, and the log.
    fn delete(&self) -> (Result<Vec<PathBuf>, String>, Vec<String>) {
        let mut log = Vec::new();
        let result = delete(&self.places, &mut |line| log.push(line.to_owned()))
            .map_err(|error| error.to_string());
        let text = format!("{result:?} {log:?}");
        assert!(!text.contains(SECRET), "{text}");
        (result, log)
    }

    /// Every file in the test folder, sorted, relative to the folder.
    fn files(&self) -> Vec<String> {
        fn add(dir: &Path, root: &Path, files: &mut Vec<String>) {
            for entry in fs::read_dir(dir).expect("read a folder") {
                let path = entry.expect("read an entry").path();
                if fs::symlink_metadata(&path)
                    .expect("read an entry's type")
                    .is_dir()
                {
                    add(&path, root, files);
                } else if path.is_file() {
                    let name = path.strip_prefix(root).expect("the file is in the folder");
                    files.push(name.to_string_lossy().into_owned());
                }
            }
        }
        let mut files = Vec::new();
        add(self.dir.path(), self.dir.path(), &mut files);
        files.sort();
        files
    }

    /// Checks that every file that the agent must not delete is there, and
    /// of the others only `left`.
    fn assert_files(&self, left: &[&str]) {
        let mut expected: Vec<_> = OTHERS
            .iter()
            .chain(left)
            .map(|file| format!(r"drive\{file}"))
            .chain([r"other\Unattend.xml".to_owned()])
            .collect();
        expected.sort();
        assert_eq!(self.files(), expected);
    }
}

fn sorted(mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    files.sort();
    files
}

#[test]
fn every_listed_file_goes_and_no_other_file_does() {
    let pc = Pc::new();
    for file in LISTED {
        pc.write(file);
    }
    pc.write(r"Users\named.xml");
    pc.name_file(&pc.path(r"Users\named.xml"));

    let (result, log) = pc.delete();
    let deleted = sorted(result.expect("every file goes"));
    let expected = sorted(
        LISTED
            .iter()
            .chain(&[r"Users\named.xml"])
            .map(|file| pc.path(file))
            .collect(),
    );
    assert_eq!(deleted, expected);
    pc.assert_files(&[]);
    assert!(!pc.has_value(), "the value is still there");
    for file in &deleted {
        let line = format!("Deleted the answer file {}", file.display());
        assert!(log.contains(&line), "{log:?}");
    }
    assert_eq!(log.len(), deleted.len() + 1, "{log:?}");
    assert!(
        log.contains(&"Deleted the UnattendFile value".to_owned()),
        "{log:?}"
    );

    // A second run finds nothing.
    let (result, log) = pc.delete();
    assert_eq!(result, Ok(Vec::new()));
    assert!(log.is_empty(), "{log:?}");
    pc.assert_files(&[]);
}

#[test]
fn a_run_with_no_files_and_no_folders_succeeds() {
    let pc = Pc::new();
    assert_eq!(pc.delete(), (Ok(Vec::new()), Vec::new()));
    pc.assert_files(&[]);

    fs::remove_dir_all(&pc.places.windows).expect("delete the Windows folder");
    assert_eq!(pc.delete(), (Ok(Vec::new()), Vec::new()));
}

#[test]
fn a_file_that_is_held_open_is_an_error_and_the_others_go() {
    let pc = Pc::new();
    for file in LISTED {
        pc.write(file);
    }
    let held = LISTED[3];
    let handle = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(pc.path(held))
        .expect("hold the file open");

    let (result, _) = pc.delete();
    let error = result.expect_err("the held file cannot go");
    assert!(
        error.contains(&pc.path(held).display().to_string()),
        "{error}"
    );
    assert!(
        !error.contains(&pc.path(LISTED[4]).display().to_string()),
        "{error}"
    );
    pc.assert_files(&[held]);

    drop(handle);
    let (result, _) = pc.delete();
    assert_eq!(result, Ok(vec![pc.path(held)]));
    pc.assert_files(&[]);
}

/// The value stays with the file that it names, so the next run finds the
/// file again.
#[test]
fn a_named_file_that_is_held_open_keeps_the_value() {
    let pc = Pc::new();
    let named = pc.path(r"Users\named.xml");
    pc.write(r"Users\named.xml");
    pc.name_file(&named);
    let handle = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&named)
        .expect("hold the file open");
    let error = pc.delete().0.expect_err("the held file cannot go");
    assert!(error.contains(&named.display().to_string()), "{error}");
    assert!(pc.has_value(), "the value is gone");

    drop(handle);
    assert_eq!(pc.delete().0, Ok(vec![named]));
    assert!(!pc.has_value(), "the value is still there");
    pc.assert_files(&[]);
}

#[test]
fn a_read_only_file_goes() {
    let pc = Pc::new();
    pc.write(LISTED[0]);
    let path = pc.path(LISTED[0]);
    let mut permissions = fs::metadata(&path)
        .expect("read the attributes")
        .permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).expect("make the file read-only");
    assert_eq!(pc.delete().0, Ok(vec![path]));
    pc.assert_files(&[]);
}

/// A value that names a file on another drive, or nothing on the system
/// drive, deletes only the value.
#[test]
fn a_value_that_names_a_file_off_the_system_drive_deletes_only_the_value() {
    let pc = Pc::new();
    // A folder on the system drive that leads to another drive.
    let link = pc.path("link");
    let output = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(pc.dir.file("other"))
        .output()
        .expect("run mklink");
    assert!(output.status.success(), "mklink /J failed");

    // The other folder, as a drive with its own letter.
    let drive = SubstDrive::create(&pc.dir.file("other"));
    let on_other_drive = drive.root().join("Unattend.xml");
    assert!(on_other_drive.is_file(), "{}", on_other_drive.display());

    for named in [
        on_other_drive,
        pc.dir.file(r"other\Unattend.xml"),
        link.join("Unattend.xml"),
        pc.path(r"..\other\Unattend.xml"),
        PathBuf::from("Unattend.xml"),
        PathBuf::from(r"\\localhost\share\Unattend.xml"),
        PathBuf::new(),
    ] {
        pc.name_file(&named);
        let (result, log) = pc.delete();
        assert_eq!(result, Ok(Vec::new()), "{}", named.display());
        assert_eq!(
            log,
            [
                "The UnattendFile value names no file on the system drive, so the agent deletes only the value",
                "Deleted the UnattendFile value",
            ],
            "{}",
            named.display()
        );
        assert!(!pc.has_value(), "{}", named.display());
        pc.assert_files(&[]);
    }

    pc.key.set(VALUE, REG_DWORD, &1_u32.to_le_bytes());
    assert_eq!(pc.delete().0, Ok(Vec::new()));
    assert!(!pc.has_value(), "the value that is not text is still there");
}

/// A value that names a file on the system drive that is already gone, with or
/// without its folder.
#[test]
fn a_value_that_names_a_missing_file_deletes_the_value() {
    let pc = Pc::new();
    for named in [r"Users\gone.xml", r"gone\gone.xml", "Users\\a?b.xml"] {
        pc.name_file(&pc.path(named));
        let (result, log) = pc.delete();
        assert_eq!(result, Ok(Vec::new()), "{named}");
        assert_eq!(log, ["Deleted the UnattendFile value"], "{named}");
        assert!(!pc.has_value(), "{named}");
    }
    pc.assert_files(&[]);
}

/// The value can name one of the files at a fixed path, and the function
/// returns it once.
#[test]
fn a_value_that_names_a_listed_file_deletes_it_once() {
    let pc = Pc::new();
    pc.write(LISTED[3]);
    pc.name_file(&pc.path(LISTED[3]));
    assert_eq!(pc.delete().0, Ok(vec![pc.path(LISTED[3])]));
    pc.assert_files(&[]);
}

#[test]
fn the_places_of_the_running_windows_are_the_fixed_paths() {
    let places = Places::system().expect("read the Windows folder");
    let windows = PathBuf::from(std::env::var("SystemRoot").expect("Windows sets SystemRoot"));
    let drive = format!(
        "{}\\",
        std::env::var("SystemDrive").expect("Windows sets SystemDrive")
    );
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    assert_eq!(lower(&places.windows), lower(&windows));
    assert_eq!(lower(&places.system_drive), drive.to_lowercase());
    assert_eq!(
        places.value_name(),
        Path::new(r"HKEY_LOCAL_MACHINE\SYSTEM\Setup\UnattendFile")
    );
}

/// A drive letter that stands for a folder, from `subst.exe`. Dropping it
/// frees the letter.
struct SubstDrive(String);

impl SubstDrive {
    fn create(folder: &Path) -> Self {
        let letter = ('G'..='Z')
            .rev()
            .map(|letter| format!("{letter}:"))
            .find(|drive| !Path::new(&format!("{drive}\\")).exists())
            .expect("a free drive letter");
        let output = Command::new("subst.exe")
            .arg(&letter)
            .arg(folder)
            .output()
            .expect("run subst");
        assert!(output.status.success(), "subst failed");
        Self(letter)
    }

    fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}\\", self.0))
    }
}

impl Drop for SubstDrive {
    fn drop(&mut self) {
        let _ = Command::new("subst.exe").args([&self.0, "/d"]).output();
    }
}

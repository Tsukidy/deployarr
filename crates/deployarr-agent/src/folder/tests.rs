//! Tests of the protected folders on the Windows that runs them. CI runs them
//! on its Windows job, as an administrator.

use std::path::Path;
use std::process::Command;

use windows::Win32::Security::{CONTAINER_INHERIT_ACE, INHERITED_ACE, OBJECT_INHERIT_ACE};
use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

use super::{
    ACCESS_ALLOWED_ACE_TYPE, ADMINISTRATORS, Ace, FolderError, Reason, SDDL, SYSTEM, Security,
    create, ensure, refuse_reparse_point,
};
use crate::testing::TestDir;

/// The ACE flags of each ACE that [`ensure`] gives a folder.
fn inheritable() -> u8 {
    u8::try_from((OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE).0).expect("ACE flags fit in a u8")
}

/// An ACE that allows full control to `sid` with `flags`.
fn full(sid: &str, flags: u8) -> Ace {
    Ace {
        kind: ACCESS_ALLOWED_ACE_TYPE,
        flags,
        mask: FILE_ALL_ACCESS.0,
        sid: sid.to_owned(),
    }
}

/// The ACEs of `security`, sorted, so that their order does not matter.
fn sorted(security: &Security) -> Vec<Ace> {
    let mut aces = security.aces.clone().expect("the DACL is not NULL");
    aces.sort_by(|a, b| a.sid.cmp(&b.sid));
    aces
}

/// The SID of the account that runs the test, from `whoami`.
fn user_sid() -> String {
    let output = Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .expect("run whoami");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).expect("whoami writes UTF-8");
    // The line is `"<domain>\<user>","<SID>"`.
    text.trim()
        .rsplit(',')
        .next()
        .expect("whoami writes a SID")
        .trim_matches('"')
        .to_owned()
}

fn refused(path: &Path) -> FolderError {
    let error = ensure(path).expect_err("the folder is refused");
    assert_eq!(error.path, path);
    error
}

#[test]
fn ensure_makes_both_folders_with_a_protected_dacl_for_system_and_administrators() {
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    let log = dir.file("log");
    ensure(&root).expect("make the Deployarr folder");
    ensure(&log).expect("make the log folder");
    for folder in [&root, &log] {
        let security = Security::read(folder).expect("read the folder's security");
        assert!(security.folder, "{security:?}");
        assert!(!security.reparse_point, "{security:?}");
        assert_eq!(security.owner, ADMINISTRATORS, "{security:?}");
        assert!(security.protected, "{security:?}");
        assert_eq!(
            sorted(&security),
            [
                full(SYSTEM, inheritable()),
                full(ADMINISTRATORS, inheritable())
            ]
        );
        assert!(security.is_protected_dacl(), "{security:?}");
    }
}

#[test]
fn a_subfolder_and_a_file_in_it_inherit_the_access_of_the_folder() {
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    ensure(&root).expect("make the Deployarr folder");
    let state = root.join("state");
    std::fs::create_dir(&state).expect("make the state folder");
    let file = state.join("state.json");
    std::fs::write(&file, "{}").expect("write a file in the state folder");
    let inherited = u8::try_from(INHERITED_ACE.0).expect("ACE flags fit in a u8");

    let folder = Security::read(&state).expect("read the state folder's security");
    assert_eq!(
        sorted(&folder),
        [
            full(SYSTEM, inheritable() | inherited),
            full(ADMINISTRATORS, inheritable() | inherited)
        ]
    );
    let file = Security::read(&file).expect("read the file's security");
    assert!(!file.folder, "{file:?}");
    assert_eq!(
        sorted(&file),
        [full(SYSTEM, inherited), full(ADMINISTRATORS, inherited)]
    );
}

#[test]
fn ensure_accepts_a_folder_that_it_made_earlier() {
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    ensure(&root).expect("make the folder");
    std::fs::write(root.join("kept.txt"), "kept").expect("write a file in the folder");
    ensure(&root).expect("accept the folder");
    assert_eq!(
        std::fs::read_to_string(root.join("kept.txt")).expect("read the file"),
        "kept"
    );
}

#[test]
fn ensure_refuses_a_folder_with_an_extra_ace() {
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    // Authenticated Users may also change the folder.
    create(&root, &format!("{SDDL}(A;OICI;FA;;;AU)")).expect("make the folder");
    let error = refused(&root);
    assert!(matches!(error.reason, Reason::Dacl), "{error:?}");
    assert!(error.to_string().contains("DACL"), "{error}");
}

#[test]
fn ensure_refuses_a_folder_with_an_inherited_dacl() {
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    std::fs::create_dir(&root).expect("make the folder");
    let error = refused(&root);
    // An elevated administrator's folder is owned by Administrators, and
    // another account's by that account.
    assert!(
        matches!(error.reason, Reason::Dacl | Reason::Owner(_)),
        "{error:?}"
    );
}

#[test]
fn ensure_refuses_a_folder_owned_by_another_account() {
    let user = user_sid();
    assert!(user != SYSTEM && user != ADMINISTRATORS, "{user}");
    let dir = TestDir::create("folder");
    let root = dir.file("Deployarr");
    // The DACL is the right one, and only the owner is wrong.
    create(&root, &SDDL.replacen("O:BA", &format!("O:{user}"), 1)).expect("make the folder");
    let error = refused(&root);
    assert!(
        matches!(&error.reason, Reason::Owner(owner) if *owner == user),
        "{error:?}"
    );
    assert!(error.to_string().contains("owned by"), "{error}");
}

#[test]
fn ensure_refuses_a_junction_to_a_protected_folder() {
    let dir = TestDir::create("folder");
    let target = dir.file("target");
    ensure(&target).expect("make the target folder");
    let link = dir.file("Deployarr");
    let output = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .expect("run mklink");
    assert!(output.status.success(), "{output:?}");
    let error = refused(&link);
    assert!(matches!(error.reason, Reason::ReparsePoint), "{error:?}");
    assert!(error.to_string().contains("reparse point"), "{error}");
}

#[test]
fn ensure_refuses_a_file() {
    let dir = TestDir::create("folder");
    let file = dir.file("Deployarr");
    std::fs::write(&file, "").expect("write the file");
    let error = refused(&file);
    assert!(matches!(error.reason, Reason::NotFolder), "{error:?}");
}

/// The folder has the ACL that it inherits, which [`ensure`] refuses.
#[test]
fn the_reparse_point_check_accepts_a_folder_and_an_absent_path_and_creates_nothing() {
    let dir = TestDir::create("folder");
    let folder = dir.file("state");
    refuse_reparse_point(&folder).expect("accept an absent folder");
    assert!(!folder.exists(), "the check made the folder");
    std::fs::create_dir(&folder).expect("make the folder");
    refuse_reparse_point(&folder).expect("accept the folder");
}

#[test]
fn the_reparse_point_check_refuses_a_symbolic_link_with_and_without_its_target() {
    let dir = TestDir::create("folder");
    let target = dir.file("target");
    std::fs::create_dir(&target).expect("make the target folder");
    let link = dir.file("state");
    std::os::windows::fs::symlink_dir(&target, &link).expect("make a folder link");
    for _ in 0..2 {
        let error = refuse_reparse_point(&link).expect_err("the link is refused");
        assert_eq!(error.path, link);
        assert!(matches!(error.reason, Reason::ReparsePoint), "{error:?}");
        // The second pass checks a link whose target is gone.
        let _ = std::fs::remove_dir(&target);
    }
}

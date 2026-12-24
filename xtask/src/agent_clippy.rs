//! `cargo xtask agent-clippy`: runs clippy on `deployarr-agent` for Windows.
//! On another host, a stub takes the place of the MSVC tools that build
//! scripts such as `aws-lc-sys`'s call, so the run checks the code and cannot
//! link it.

use std::path::Path;
use std::process::{Command, ExitStatus};

use crate::ui::workspace_root;

/// The target that the agent ships for.
const TARGET: &str = "x86_64-pc-windows-msvc";

/// The variables that name the C compiler, the C++ compiler, and the archiver
/// for [`TARGET`].
const TOOL_VARIABLES: [&str; 3] = [
    "CC_x86_64_pc_windows_msvc",
    "CXX_x86_64_pc_windows_msvc",
    "AR_x86_64_pc_windows_msvc",
];

/// Fails when `libdir`, the folder of the target's standard library, is
/// missing.
fn check_target(libdir: &Path) -> Result<(), String> {
    if libdir.is_dir() {
        return Ok(());
    }
    Err(format!(
        "the {TARGET} target is not installed. Run `rustup target add {TARGET}`."
    ))
}

/// The clippy command. `stub` replaces the MSVC tools when it is given.
fn clippy(root: &Path, stub: Option<&Path>) -> Command {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(root).args([
        "clippy",
        "--package",
        "deployarr-agent",
        "--all-targets",
        "--target",
        TARGET,
        "--",
        "-D",
        "warnings",
    ]);
    if let Some(stub) = stub {
        command.envs(TOOL_VARIABLES.map(|name| (name, stub)));
    }
    command
}

/// Runs clippy and returns its exit status.
pub fn run() -> Result<ExitStatus, String> {
    let root = workspace_root();
    let output = Command::new("rustc")
        .current_dir(&root)
        .args(["--print", "target-libdir", "--target", TARGET])
        .output()
        .map_err(|e| format!("cannot run rustc: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "rustc could not name the library folder of {TARGET}: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        ));
    }
    let libdir = String::from_utf8_lossy(&output.stdout);
    check_target(Path::new(libdir.trim_end()))?;

    let stub = root.join("xtask").join("msvc-stub.sh");
    clippy(&root, (!cfg!(windows)).then_some(stub.as_path()))
        .status()
        .map_err(|e| format!("cannot run cargo: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_target_names_the_rustup_command() {
        let missing = workspace_root().join("no-such-target-libdir");
        let message = check_target(&missing).unwrap_err();
        assert!(
            message.contains("rustup target add x86_64-pc-windows-msvc"),
            "{message}"
        );
    }

    #[test]
    fn an_installed_target_passes() {
        assert_eq!(check_target(&workspace_root()), Ok(()));
    }

    #[test]
    fn only_a_given_stub_replaces_the_msvc_tools() {
        let root = workspace_root();
        assert_eq!(clippy(&root, None).get_envs().count(), 0);
        let stub = Path::new("stub");
        let command = clippy(&root, Some(stub));
        let mut set: Vec<_> = command.get_envs().collect();
        set.sort();
        let mut expected = TOOL_VARIABLES.map(|name| (name.as_ref(), Some(stub.as_os_str())));
        expected.sort();
        assert_eq!(set, expected);
    }

    #[cfg(unix)]
    #[test]
    fn the_stub_creates_each_output_as_an_empty_file() {
        let dir = std::env::temp_dir().join(format!("xtask-msvc-stub-{}", std::process::id()));
        let path = |name: &str| dir.join("a folder").join(name).display().to_string();
        let status = Command::new(workspace_root().join("xtask").join("msvc-stub.sh"))
            .args(["-c", "in.c", "-o", &path("o.obj")])
            .arg(format!("-Fo{}", path("dash-fo.obj")))
            .arg(format!("/Fo{}", path("slash-fo.obj")))
            .arg(format!("-out:{}", path("dash-out.lib")))
            .arg(format!("/OUT:{}", path("slash-out.lib")))
            .status()
            .expect("the stub runs");
        let mut created: Vec<_> = std::fs::read_dir(dir.join("a folder"))
            .expect("the stub creates the folder")
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, entry.metadata().unwrap().len())
            })
            .collect();
        created.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(status.success());
        let expected = [
            "dash-fo.obj",
            "dash-out.lib",
            "o.obj",
            "slash-fo.obj",
            "slash-out.lib",
        ];
        assert_eq!(created, expected.map(|name| (name.to_owned(), 0)));
    }
}

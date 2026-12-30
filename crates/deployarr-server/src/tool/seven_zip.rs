//! The runs of 7-Zip, which reads the files of a Windows ISO.
//!
//! Each run has `-spd`, so 7-Zip takes `*` and `?` in a path as they are.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use super::ToolError;

/// How long `7z l` may run. It reads only the ISO's file system.
const LIST_LIMIT: Duration = Duration::from_secs(2 * 60);

/// How long `7z x` may run. It copies several GB, which takes long from a
/// slow disk. The limit only stops a tool that hangs.
const EXTRACT_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The paths of the files and folders in the ISO at `iso`, as 7-Zip writes
/// them. It separates the parts of a path with `\` on Windows and with `/`
/// elsewhere.
pub(crate) async fn list(program: &Path, iso: &Path) -> anyhow::Result<Vec<String>> {
    let args: [&OsStr; 7] = [
        "l".as_ref(),
        "-ba".as_ref(),
        "-slt".as_ref(),
        "-spd".as_ref(),
        "-sccUTF-8".as_ref(),
        "--".as_ref(),
        iso.as_ref(),
    ];
    let output = super::read(program, &args, &[], LIST_LIMIT)
        .await
        .map_err(explain)?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter_map(|line| line.strip_prefix("Path = "))
        .map(Into::into)
        .collect())
}

/// Extracts `files`, which are paths that [`list`] gave, from the ISO at `iso`
/// into the folder `dir`. Each file keeps its path.
pub(crate) async fn extract(
    program: &Path,
    iso: &Path,
    files: &[&str],
    dir: &Path,
) -> anyhow::Result<()> {
    let mut output = OsString::from("-o");
    output.push(dir);
    let mut args: Vec<&OsStr> = vec![
        "x".as_ref(),
        "-y".as_ref(),
        "-bd".as_ref(),
        "-spd".as_ref(),
        &output,
        "--".as_ref(),
        iso.as_ref(),
    ];
    args.extend(files.iter().map(OsStr::new));
    super::run(program, &args, EXTRACT_LIMIT)
        .await
        .map_err(explain)
}

/// Whether a `7z l` that ended with `status` found a fault with the file. Exit
/// code 2 is 7-Zip's fatal error: a file that is no archive, that is cut
/// short, or that it cannot read. The other codes say nothing about the file,
/// such as 8 for too little memory.
pub(crate) fn found_bad_file(status: ExitStatus) -> bool {
    status.code() == Some(2)
}

/// Adds what the admin can do about a tool that does not start.
fn explain(error: ToolError) -> anyhow::Error {
    match error {
        ToolError::Start { .. } => anyhow::Error::from(error).context(
            "install 7-Zip, or set `seven_zip` in the config file to the path of its program `7z`",
        ),
        _ => error.into(),
    }
}

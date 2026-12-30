//! The runs of 7-Zip, which reads the files of a Windows ISO.
//!
//! Each run has `-spd`, so 7-Zip takes `*` and `?` in a path as they are.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use anyhow::Context;

use super::ToolError;

/// How long `7z l` may run. It reads only the ISO's file system.
const LIST_LIMIT: Duration = Duration::from_secs(2 * 60);

/// How long `7z x` may run. It copies several GB, which takes long from a
/// slow disk. The limit only stops a tool that hangs.
const EXTRACT_LIMIT: Duration = Duration::from_secs(60 * 60);

/// What an ISO holds at one path.
pub(crate) struct Entry {
    /// As 7-Zip writes it. It separates the parts of a path with `\` on
    /// Windows and with `/` elsewhere.
    pub(crate) path: String,
    /// In bytes. 7-Zip extracts no more than this. A folder has 0.
    pub(crate) size: u64,
    /// Whether it is a file, and no folder or symbolic link.
    pub(crate) is_file: bool,
}

/// The files, folders, and links in the ISO at `iso`.
pub(crate) async fn list(program: &Path, iso: &Path) -> anyhow::Result<Vec<Entry>> {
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
    let mut entries: Vec<Entry> = Vec::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        if key == "Path" {
            entries.push(Entry {
                path: value.to_owned(),
                size: 0,
                is_file: true,
            });
            continue;
        }
        // The lines of an entry follow its path.
        let Some(entry) = entries.last_mut() else {
            continue;
        };
        match (key, value) {
            ("Folder", "+") => entry.is_file = false,
            ("Symbolic Link" | "Size", "") => {}
            ("Symbolic Link", _) => entry.is_file = false,
            ("Size", size) => {
                entry.size = size
                    .parse()
                    .with_context(|| format!("7-Zip gives the size {size:?}"))?;
            }
            _ => {}
        }
    }
    Ok(entries)
}

/// Extracts `files`, which are paths of files that [`list`] gave, from the ISO at `iso`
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

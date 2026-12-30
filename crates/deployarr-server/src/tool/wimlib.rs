//! The runs of `wimlib-imagex` that more than one part of the server needs.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use anyhow::Context;

use super::ToolError;

/// How long `wimlib-imagex dir` may run. It reads only the file's header, its
/// lists, and the folder tree of one image.
const DIR_LIMIT: Duration = Duration::from_secs(2 * 60);

/// On Linux, wimlib tells upper from lower case without this.
const IGNORE_CASE: [(&str, &str); 1] = [("WIMLIB_IMAGEX_IGNORE_CASE", "1")];

/// How long `wimlib-imagex update` may run. It compresses only the files that
/// it adds. The limit only stops a tool that hangs.
const UPDATE_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The exit code of `wimlib-imagex` when the image holds nothing at a path,
/// `WIMLIB_ERR_PATH_DOES_NOT_EXIST`.
const NO_SUCH_PATH: i32 = 49;

/// How long `wimlib-imagex verify` may run. It reads and decompresses the
/// whole file, which takes about a minute for 5 GB on 4 CPUs plus the time to
/// read the disk. The limit only stops a tool that hangs.
const VERIFY_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The exit code of `wimlib-imagex` when it had no memory,
/// `WIMLIB_ERR_NOMEM`.
const NO_MEMORY: i32 = 39;

/// The exit codes of `wimlib-imagex verify` that say nothing about the data:
/// it had no memory, or could not open or read the file. The last two are
/// `WIMLIB_ERR_OPEN` and `WIMLIB_ERR_READ`.
const NOT_CHECKED: [i32; 3] = [NO_MEMORY, 47, 50];

/// Runs a command of the `wimlib-imagex` at `program`. A [`ToolError`] in the
/// error says how the run failed.
pub(crate) async fn run(program: &Path, args: &[&OsStr], limit: Duration) -> anyhow::Result<()> {
    // wimlib 1.14 takes `--quiet` only after the command's name.
    let args: Vec<&OsStr> = args.iter().copied().chain(["--quiet".as_ref()]).collect();
    super::run(program, &args, limit).await.map_err(explain)
}

/// Adds what the admin can do about a tool that does not start.
fn explain(error: ToolError) -> anyhow::Error {
    match error {
        ToolError::Start { .. } => anyhow::Error::from(error).context(
            "install wimlib, or set `wimlib_imagex` in the config file to the path of `wimlib-imagex`",
        ),
        _ => error.into(),
    }
}

/// The size in bytes of the file at `path` in the first image of the WIM file
/// at `wim`, or `None` when the image holds nothing there. The tool finds
/// `path` whatever its letter case is, as Windows does.
pub(crate) async fn file_size(
    program: &Path,
    wim: &Path,
    path: &str,
) -> anyhow::Result<Option<u64>> {
    let Some(entry) = dir(program, wim, path, &["--one-file-only", "--detailed"]).await? else {
        return Ok(None);
    };
    // The file's own data comes first, before its named streams.
    entry
        .lines()
        .find_map(|line| line.strip_prefix("Uncompressed size")?.split_once('='))
        .and_then(|(_, size)| size.trim().strip_suffix(" bytes")?.parse().ok())
        .map(Some)
        .with_context(|| format!("`wimlib-imagex dir` gave no size for `{path}`: {entry}"))
}

/// Whether the first image of the WIM file at `wim` holds a file or a folder at
/// `path`, in any letter case.
pub(crate) async fn exists(program: &Path, wim: &Path, path: &str) -> anyhow::Result<bool> {
    Ok(dir(program, wim, path, &["--one-file-only"])
        .await?
        .is_some())
}

/// The path of each file and folder at and below `path`, in any letter case,
/// in the first image of the WIM file at `wim`. Empty when the image holds
/// nothing there. The tool separates the parts of a path with `\` on Windows
/// and with `/` elsewhere.
pub(crate) async fn list(program: &Path, wim: &Path, path: &str) -> anyhow::Result<Vec<String>> {
    let paths = dir(program, wim, path, &[]).await?.unwrap_or_default();
    Ok(paths.lines().map(Into::into).collect())
}

/// What `wimlib-imagex dir` writes about `path` in the first image of the WIM
/// file at `wim`, or `None` when the image holds nothing there.
async fn dir(
    program: &Path,
    wim: &Path,
    path: &str,
    options: &[&str],
) -> anyhow::Result<Option<String>> {
    let path = format!("--path={path}");
    let mut args: Vec<&OsStr> = vec!["dir".as_ref(), wim.as_ref(), "1".as_ref(), path.as_ref()];
    args.extend(options.iter().map(OsStr::new));
    match super::read(program, &args, &IGNORE_CASE, DIR_LIMIT).await {
        Ok(output) => Ok(Some(String::from_utf8_lossy(&output).into_owned())),
        Err(ToolError::Failed { status, .. }) if status.code() == Some(NO_SUCH_PATH) => Ok(None),
        Err(error) => Err(explain(error)),
    }
}

/// Adds what `folder` holds to the root of the first image of the WIM file at
/// `wim`. A file replaces the one at its path, in any letter case, and a
/// folder of the image keeps its own attributes and its other files.
pub(crate) async fn add_folder(program: &Path, wim: &Path, folder: &Path) -> anyhow::Result<()> {
    // The tool reads the command itself and has no escape for a quote.
    let quote = if folder.to_string_lossy().contains('"') {
        "'"
    } else {
        "\""
    };
    // The files take no permissions from the server's own folder.
    let mut command = OsString::from("--command=add --no-acls ");
    command.push(quote);
    command.push(folder);
    command.push(quote);
    command.push(" /");
    let args = [
        "update".as_ref(),
        wim.as_ref(),
        "1".as_ref(),
        command.as_ref(),
        "--quiet".as_ref(),
    ];
    super::read(program, &args, &IGNORE_CASE, UPDATE_LIMIT)
        .await
        .map_err(explain)?;
    Ok(())
}

/// The check of an image ran to its end and found damaged data. It is in the
/// error of [`verify`] then, and only then.
#[derive(Debug)]
pub(crate) struct Damaged;

impl fmt::Display for Damaged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the image data is damaged, so copy or download the source file again")
    }
}

/// Checks the data of the WIM file at `wim` against the SHA-1 values that the
/// file holds for it. The error holds [`Damaged`] only when the tool ran to its
/// end and found the data so.
pub(crate) async fn verify(program: &Path, wim: &Path) -> anyhow::Result<()> {
    verify_within(program, wim, VERIFY_LIMIT).await
}

async fn verify_within(program: &Path, wim: &Path, limit: Duration) -> anyhow::Result<()> {
    run(program, &["verify".as_ref(), wim.as_ref()], limit)
        .await
        .map_err(|error| match error.downcast_ref::<ToolError>() {
            Some(ToolError::Failed { status, .. }) if found_damage(*status) => {
                error.context(Damaged)
            }
            _ => error.context("check the image data"),
        })
}

/// Whether a `verify` that ended with `status` found damaged data.
fn found_damage(status: ExitStatus) -> bool {
    own_code(status).is_some_and(|code| !NOT_CHECKED.contains(&code))
}

/// Whether an `info` that ended with `status` found a fault with the file. A
/// file that the tool could not open or read counts, because another path or
/// other permissions cure that.
pub(crate) fn found_bad_file(status: ExitStatus) -> bool {
    own_code(status).is_some_and(|code| code != NO_MEMORY)
}

/// The exit code of a failed run when it can be one of wimlib's own. A signal
/// gives no exit code: `systemctl stop` sends one to the tool too. On Windows,
/// a tool that something stopped has a code outside this range. Code 127 means
/// that a shared library is missing, and 255 that the tool could not write its
/// output.
fn own_code(status: ExitStatus) -> Option<i32> {
    status.code().filter(|code| (1..=126).contains(code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestDir, fake_wimlib_imagex};

    /// The message of a check by the fake tool of an image that holds
    /// `marker`.
    async fn failed_check(marker: &str, limit: Duration) -> String {
        let dir = TestDir::create("wimlib-verify");
        let wim = dir.path().join("image.wim");
        let xml: Vec<u8> = format!("\u{feff}<WIM>{marker}</WIM>")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&wim, xml).unwrap();
        let error = verify_within(&fake_wimlib_imagex(), &wim, limit)
            .await
            .unwrap_err();
        format!("{error:#}")
    }

    /// The fake tool never ends its check of an image that holds `<HANG/>`.
    #[tokio::test]
    async fn a_check_past_its_limit_does_not_call_the_data_damaged() {
        let message = failed_check("<HANG/>", Duration::from_secs(3)).await;
        assert!(message.contains("time limit of 3s"), "{message}");
        assert!(!message.contains("damaged"), "{message}");
    }

    /// Only a check that ran to its end says something about the data. A stop
    /// of the server's systemd unit ends the tool with a signal, for one.
    #[tokio::test]
    async fn a_check_that_did_not_end_does_not_call_the_data_damaged() {
        for marker in ["<CRASH/>", "<NOMEMORY/>"] {
            let message = failed_check(marker, Duration::from_secs(60)).await;
            assert!(message.contains("check the image data: "), "{message}");
            assert!(message.contains(" failed with "), "{message}");
            assert!(!message.contains("damaged"), "{message}");
        }
    }
}

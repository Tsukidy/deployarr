//! The runs of `wimlib-imagex` that more than one part of the server needs.

use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use super::ToolError;

/// How long `wimlib-imagex verify` may run. It reads and decompresses the
/// whole file, which takes about a minute for 5 GB on 4 CPUs plus the time to
/// read the disk. The limit only stops a tool that hangs.
const VERIFY_LIMIT: Duration = Duration::from_secs(60 * 60);

/// The exit codes of `wimlib-imagex verify` that say nothing about the data:
/// it had no memory, or could not open or read the file. They are
/// `WIMLIB_ERR_NOMEM`, `WIMLIB_ERR_OPEN`, and `WIMLIB_ERR_READ`.
const NOT_CHECKED: [i32; 3] = [39, 47, 50];

/// Runs a command of the `wimlib-imagex` at `program`. A [`ToolError`] in the
/// error says how the run failed.
pub(crate) async fn run(program: &Path, args: &[&OsStr], limit: Duration) -> anyhow::Result<()> {
    // wimlib 1.14 takes `--quiet` only after the command's name.
    let args: Vec<&OsStr> = args.iter().copied().chain(["--quiet".as_ref()]).collect();
    match super::run(program, &args, limit).await {
        Ok(()) => Ok(()),
        Err(error @ ToolError::Start { .. }) => Err(anyhow::Error::from(error).context(
            "install wimlib, or set `wimlib_imagex` in the config file to the path of `wimlib-imagex`",
        )),
        Err(error) => Err(error.into()),
    }
}

/// Checks the data of the WIM file at `wim` against the SHA-1 values that the
/// file holds for it. The error says that the data is damaged only when the
/// tool ran to its end and found it so.
pub(crate) async fn verify(program: &Path, wim: &Path) -> anyhow::Result<()> {
    verify_within(program, wim, VERIFY_LIMIT).await
}

async fn verify_within(program: &Path, wim: &Path, limit: Duration) -> anyhow::Result<()> {
    run(program, &["verify".as_ref(), wim.as_ref()], limit)
        .await
        .map_err(|error| match error.downcast_ref::<ToolError>() {
            Some(ToolError::Failed { status, .. }) if found_damage(*status) => error
                .context("the image data is damaged, so copy or download the source file again"),
            _ => error.context("check the image data"),
        })
}

/// Whether a `verify` that ended with `status` found damaged data. A signal
/// gives no exit code: `systemctl stop` sends one to the tool too. On Windows,
/// a tool that something stopped has a code outside wimlib's own range.
fn found_damage(status: ExitStatus) -> bool {
    status
        .code()
        .is_some_and(|code| (1..128).contains(&code) && !NOT_CHECKED.contains(&code))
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

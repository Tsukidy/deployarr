//! The runs of `wimlib-imagex` that more than one part of the server needs.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use super::ToolError;

/// How long `wimlib-imagex verify` may run. It reads and decompresses the
/// whole file, which takes about a minute for 5 GB on 4 CPUs plus the time to
/// read the disk. The limit only stops a tool that hangs.
const VERIFY_LIMIT: Duration = Duration::from_secs(60 * 60);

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
/// file holds for it. The error says that the data is damaged when the tool
/// ran to its end and found it so, and then it holds a
/// [`ToolError::Failed`].
pub(crate) async fn verify(program: &Path, wim: &Path) -> anyhow::Result<()> {
    verify_within(program, wim, VERIFY_LIMIT).await
}

async fn verify_within(program: &Path, wim: &Path, limit: Duration) -> anyhow::Result<()> {
    run(program, &["verify".as_ref(), wim.as_ref()], limit)
        .await
        .map_err(|error| match error.downcast_ref::<ToolError>() {
            Some(ToolError::Failed { .. }) => error
                .context("the image data is damaged, so copy or download the source file again"),
            _ => error.context("check the image data"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestDir, fake_wimlib_imagex};

    /// The fake tool never ends its check of an image that holds `<HANG/>`.
    #[tokio::test]
    async fn a_check_past_its_limit_does_not_call_the_data_damaged() {
        let dir = TestDir::create("wimlib-verify");
        let wim = dir.path().join("slow.wim");
        let xml: Vec<u8> = "\u{feff}<WIM><HANG/></WIM>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&wim, xml).unwrap();
        let error = verify_within(&fake_wimlib_imagex(), &wim, Duration::from_secs(3))
            .await
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("time limit of 3s"), "{message}");
        assert!(!message.contains("damaged"), "{message}");
    }
}

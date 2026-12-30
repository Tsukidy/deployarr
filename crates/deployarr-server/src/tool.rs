//! Runs an external tool, such as `wimlib-imagex`.
//!
//! A tool gets its arguments as a list. No shell reads them, so a file name
//! cannot add an argument or a command. Each run has a time limit, and the
//! error of a run that fails holds the end of the tool's output.

pub(crate) mod seven_zip;
pub(crate) mod wimlib;

use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

/// How much of the end of each output stream an error holds, in bytes.
const OUTPUT_LIMIT: usize = 4 * 1024;

/// Why a tool's run failed.
#[derive(Debug)]
pub enum ToolError {
    /// The tool did not start, such as when it is not installed.
    Start { program: PathBuf, error: io::Error },
    /// The tool ended with an exit code other than 0, or a signal ended it.
    Failed {
        program: PathBuf,
        status: ExitStatus,
        /// The end of its standard error, then of its standard output.
        output: String,
    },
    /// The tool ran past the time limit, and was stopped.
    TimedOut {
        program: PathBuf,
        limit: Duration,
        /// As in [`ToolError::Failed`].
        output: String,
    },
    /// The server lost track of the running tool.
    Wait { program: PathBuf, error: io::Error },
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let output = match self {
            Self::Start { program, error } => {
                return write!(f, "could not start `{}`: {error}", program.display());
            }
            Self::Wait { program, error } => {
                return write!(f, "could not wait for `{}`: {error}", program.display());
            }
            Self::Failed {
                program,
                status,
                output,
            } => {
                write!(f, "`{}` failed with {status}", program.display())?;
                output
            }
            Self::TimedOut {
                program,
                limit,
                output,
            } => {
                write!(
                    f,
                    "`{}` ran past its time limit of {limit:?}",
                    program.display()
                )?;
                output
            }
        };
        if output.is_empty() {
            f.write_str(" and wrote no output")
        } else {
            write!(f, ". Its output: {output}")
        }
    }
}

impl std::error::Error for ToolError {}

/// Runs `program` with `args`, and waits until it ends or `limit` passes. A
/// program with no folder in its path is looked up as the operating system
/// does. A run that is dropped before it ends stops the tool.
pub async fn run(program: &Path, args: &[&OsStr], limit: Duration) -> Result<(), ToolError> {
    execute(program, args, &[], limit, OUTPUT_LIMIT).await?;
    Ok(())
}

/// [`run`] with the environment variables `envs` added. Returns all that the
/// tool wrote to its standard output.
pub async fn read(
    program: &Path,
    args: &[&OsStr],
    envs: &[(&str, &str)],
    limit: Duration,
) -> Result<Vec<u8>, ToolError> {
    execute(program, args, envs, limit, usize::MAX).await
}

/// Runs a tool, and returns the last `keep` bytes of its standard output.
async fn execute(
    program: &Path,
    args: &[&OsStr],
    envs: &[(&str, &str)],
    limit: Duration,
    keep: usize,
) -> Result<Vec<u8>, ToolError> {
    let start = |error| ToolError::Start {
        program: program.to_owned(),
        error,
    };
    let wait = |error| ToolError::Wait {
        program: program.to_owned(),
        error,
    };
    let mut child = Command::new(program)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(start)?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let ended = tokio::time::timeout(limit, async {
        // Reads both streams while it waits, so a full pipe never blocks the
        // tool.
        tokio::try_join!(
            child.wait(),
            keep_tail(&mut stdout, &mut out, keep),
            keep_tail(&mut stderr, &mut err, OUTPUT_LIMIT),
        )
    })
    .await;
    let status = match ended {
        Ok(ended) => Some(ended.map_err(wait)?.0),
        Err(_) => {
            // Waits for the end too, so the tool holds no file open when
            // this returns.
            child.kill().await.map_err(wait)?;
            None
        }
    };
    if status.is_some_and(|status| status.success()) {
        return Ok(out);
    }
    out.drain(..out.len().saturating_sub(OUTPUT_LIMIT));
    let program = program.to_owned();
    let output = [err, out]
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Err(match status {
        Some(status) => ToolError::Failed {
            program,
            status,
            output,
        },
        None => ToolError::TimedOut {
            program,
            limit,
            output,
        },
    })
}

/// Reads `stream` to its end, and keeps the last `keep` bytes in `tail`.
async fn keep_tail(
    stream: &mut (impl AsyncRead + Unpin),
    tail: &mut Vec<u8>,
    keep: usize,
) -> io::Result<()> {
    while stream.read_buf(tail).await? > 0 {
        tail.drain(..tail.len().saturating_sub(keep));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::fake_wimlib_imagex;

    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_missing_tool_is_named_in_the_error() {
        let missing = Path::new("deployarr-no-such-tool");
        let error = run(missing, &[], MINUTE).await.unwrap_err();
        assert!(
            matches!(&error, ToolError::Start { error, .. } if error.kind() == io::ErrorKind::NotFound),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("`deployarr-no-such-tool`"),
            "{error}"
        );
    }

    /// The fake tool's `fail` command writes each argument on its own line,
    /// so the test also shows that no shell reads them.
    #[tokio::test]
    async fn a_failed_tool_s_error_holds_its_output_and_its_arguments_stay_whole() {
        let args = [
            "fail",
            "two words",
            "$(id)",
            "%PATH%",
            "a;b&c|d>e",
            "*",
            "",
            "\"q\"",
        ];
        let error = run(
            &fake_wimlib_imagex(),
            &args.map(OsStr::new),
            Duration::from_secs(60),
        )
        .await
        .unwrap_err();
        let ToolError::Failed { status, output, .. } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(status.code(), Some(3));
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(
            lines,
            [
                "[ERROR] the fake tool failed",
                "<two words>",
                "<$(id)>",
                "<%PATH%>",
                "<a;b&c|d>e>",
                "<*>",
                "<>",
                "<\"q\">"
            ]
        );
        assert!(error.to_string().contains(output), "{error}");
    }

    #[tokio::test]
    async fn a_tool_that_writes_much_output_ends_and_keeps_only_the_end() {
        let (tool, flood) = (fake_wimlib_imagex(), ["flood".as_ref()]);
        for error in [
            run(&tool, &flood, MINUTE).await.unwrap_err(),
            read(&tool, &flood, &[], MINUTE).await.unwrap_err(),
        ] {
            let ToolError::Failed { output, .. } = &error else {
                panic!("{error:?}");
            };
            assert!(output.len() <= OUTPUT_LIMIT);
            assert!(output.ends_with("the last line"), "{output}");
        }
    }

    #[tokio::test]
    async fn a_tool_that_runs_past_the_limit_is_stopped() {
        let limit = Duration::from_secs(3);
        let started = std::time::Instant::now();
        let error = run(&fake_wimlib_imagex(), &["sleep".as_ref()], limit)
            .await
            .unwrap_err();
        // The fake tool sleeps for 10 minutes.
        assert!(started.elapsed() < MINUTE);
        assert!(
            matches!(&error, ToolError::TimedOut { output, .. } if output == "sleeping"),
            "{error:?}"
        );
        assert!(error.to_string().contains("3s"), "{error}");
    }
}

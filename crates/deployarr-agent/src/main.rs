//! The `deployarr-agent` command.
//!
//! - `deployarr-agent install <sequence file>` creates a deployment of the
//!   sequence, and installs and starts the `DeployarrAgent` service, which
//!   runs it with the content in the `content` folder beside the file.
//! - `deployarr-agent service <content folder>` is the service's command line.
//! - `deployarr-agent run <content folder>` runs the same deployment in the
//!   console. A second agent for a deployment that an agent is running stops
//!   with an error. When a step asks for a restart, it restarts Windows, as
//!   the service does.
//! - `deployarr-agent var get <name>` and `var set [--secret] <name>
//!   <value>` read and set a task sequence variable. A step's process runs
//!   them. `var set [--secret] <name> -` reads the value from standard
//!   input.

#[cfg(all(
    target_arch = "x86_64",
    target_os = "windows",
    target_env = "msvc",
    not(target_feature = "crt-static")
))]
compile_error!(
    "deployarr-agent must link the static C runtime. A RUSTFLAGS environment variable replaces the flags in .cargo/config.toml, so add -C target-feature=+crt-static to it."
);

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
mod windows_main {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use deployarr_agent::content::ContentFolder;
    use deployarr_agent::deployment::{self, Ended, Paths};
    use deployarr_agent::reboot::WindowsReboot;
    use deployarr_agent::service;

    const USAGE: &str = "usage:
  deployarr-agent install <sequence file>
  deployarr-agent run <content folder>
  deployarr-agent service <content folder>
  deployarr-agent var get <name>
  deployarr-agent var set [--secret] <name> <value>
  deployarr-agent var set [--secret] <name> -";

    pub fn main() -> ExitCode {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let result = match args.as_slice() {
            // `deployarr-agent var get` and `var set`, which a step's process
            // runs.
            [command, rest @ ..] if command == "var" => return deployarr_agent::var::run_cli(rest),
            [command, path] if command == "install" => install(Path::new(path)),
            [command, path] if command == "run" => run(Path::new(path)),
            [command, path] if command == "service" => service::dispatch(PathBuf::from(path))
                .map_err(|error| format!("cannot run as the {} service: {error}", service::NAME)),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        };
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("deployarr-agent: {message}");
                ExitCode::FAILURE
            }
        }
    }

    fn install(sequence: &Path) -> Result<(), String> {
        let sequence = std::path::absolute(sequence)
            .map_err(|error| format!("cannot find the sequence file: {error}"))?;
        let paths = Paths::system().map_err(|error| error.to_string())?;
        let content = ContentFolder::beside(&sequence);
        let exe = std::env::current_exe()
            .map_err(|error| format!("cannot find the agent's own file: {error}"))?;
        let id = deployment::create(&sequence, &paths).map_err(|error| error.to_string())?;
        if let Err(error) = service::install(&exe, content.dir()) {
            // Without the service, the state file would only stop the next
            // install.
            let _ = deployment::remove(&paths);
            return Err(format!(
                "cannot install the {} service: {error}",
                service::NAME
            ));
        }
        println!(
            "Created deployment {}, and started the {} service to run it.",
            id.0,
            service::NAME
        );
        Ok(())
    }

    fn run(content: &Path) -> Result<(), String> {
        let content = std::path::absolute(content)
            .map_err(|error| format!("cannot find the content folder: {error}"))?;
        let paths = Paths::system().map_err(|error| error.to_string())?;
        match deployment::run(&content, &paths, &mut WindowsReboot::new())
            .map_err(|error| error.to_string())?
        {
            Ended::Finished(id) => println!("Deployment {} finished.", id.0),
            Ended::Restarting(id) => println!(
                "Deployment {} restarts Windows, and goes on after the restart.",
                id.0
            ),
        }
        Ok(())
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
fn main() -> std::process::ExitCode {
    windows_main::main()
}

#[cfg(not(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc")))]
fn main() {
    eprintln!("deployarr-agent runs only on x86_64-pc-windows-msvc");
    std::process::exit(1);
}

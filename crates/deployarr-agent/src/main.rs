//! The `deployarr-agent` command.
//!
//! - `deployarr-agent install <sequence file>` creates a deployment of the
//!   sequence, and installs and starts the `DeployarrAgent` service, which
//!   runs it with the content in the `content` folder beside the file.
//! - `deployarr-agent service <content folder>` is the service's command line.
//! - `deployarr-agent run <content folder>` runs the same deployment in the
//!   console. A second agent for a deployment that an agent is running stops
//!   with an error. When a step asks for a restart, it restarts Windows, as
//!   the service does. At the end of the run, it deletes or changes the
//!   service as the service does.
//! - `deployarr-agent remove` deletes the `DeployarrAgent` service and the
//!   Deployarr folder, either of which may be gone already. It refuses while
//!   the service is running.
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
    use deployarr_agent::service::{self, WindowsService};

    const USAGE: &str = "usage:
  deployarr-agent install <sequence file>
  deployarr-agent run <content folder>
  deployarr-agent remove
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
            [command] if command == "remove" => remove(),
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
            // Without the service, the Deployarr folder would only stop the
            // next install.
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
        match deployment::run(
            &content,
            &paths,
            &mut WindowsReboot::new(),
            &mut WindowsService,
        )
        .map_err(|error| error.to_string())?
        {
            Ended::Finished(id) => println!(
                "Deployment {} finished. The {} service, if it was installed, and the Deployarr folder are deleted.",
                id.0,
                service::NAME
            ),
            Ended::Restarting(id) => println!(
                "Deployment {} restarts Windows, and goes on after the restart.",
                id.0
            ),
        }
        Ok(())
    }

    /// Deletes the service and then the Deployarr folder. With the service
    /// gone first, a crash between the two leaves only the folder, which the
    /// next `remove` deletes.
    fn remove() -> Result<(), String> {
        let paths = Paths::system().map_err(|error| error.to_string())?;
        let running = service::is_running()
            .map_err(|error| format!("cannot query the {} service: {error}", service::NAME))?;
        if running {
            return Err(format!(
                "the {} service is running, and it accepts no stop request, so the agent does not remove it. Run remove again after the service stops.",
                service::NAME
            ));
        }
        service::delete()
            .map_err(|error| format!("cannot delete the {} service: {error}", service::NAME))?;
        deployment::remove(&paths).map_err(|error| {
            format!(
                "the {} service is gone, but the agent cannot delete {}: {error}",
                service::NAME,
                paths.root.display()
            )
        })?;
        println!(
            "Removed the {} service and {}, where they were present.",
            service::NAME,
            paths.root.display()
        );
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

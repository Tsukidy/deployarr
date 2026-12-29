//! The `deployarr-server` command.

use std::future::Future;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::pin::pin;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use deployarr_server::Config;
use tracing::info;
use tracing_subscriber::EnvFilter;

/// The deployarr deployment server.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The config file.
    #[arg(long, short)]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the server and serve HTTPS until a listener fails, or until
    /// SIGTERM or Ctrl+C stops it.
    Serve,
    /// Run under the Windows service control manager. The service's command
    /// line runs this.
    #[cfg(windows)]
    Service,
    /// Print the private CA's certificate in PEM form. Creates the CA first
    /// if the data folder has none.
    CaCert,
    /// Write the agent config file, which holds the config's `server_url`
    /// and the CA certificate. Creates the CA first if the data folder has
    /// none.
    AgentConfig {
        /// The file to write. A file there is replaced.
        output: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    match cli.command {
        // A service has no standard error, so its log goes to the Event Log,
        // which records the time itself. The log starts before the service
        // loads the config file, so a file that does not load shows there.
        #[cfg(windows)]
        Command::Service => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(deployarr_server::service::event_log::EventLog::open())
            .with_ansi(false)
            .without_time()
            .init(),
        // The log goes to standard error, so `ca-cert` prints only the PEM.
        Command::Serve | Command::CaCert | Command::AgentConfig { .. } => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .with_ansi(std::io::stderr().is_terminal())
            .init(),
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Command::Serve => {
            let config = Config::load(&cli.config)?;
            tokio::runtime::Runtime::new()?.block_on(async {
                let mut stop = pin!(stop_signal()?);
                // The start waits for the driver scan, which can take
                // minutes. A crash at any point of a start is safe, and so
                // is a stop there.
                let server = tokio::select! {
                    server = deployarr_server::start(&config) => server?,
                    () = &mut stop => return Ok(()),
                };
                server.run_until(stop).await
            })
        }
        // The service loads the config file itself, so that a file that does
        // not load reports a failed start to the service control manager.
        #[cfg(windows)]
        Command::Service => deployarr_server::service::run(cli.config),
        Command::CaCert => {
            let config = Config::load(&cli.config)?;
            print!("{}", deployarr_server::ca_cert_pem(&config)?);
            Ok(())
        }
        Command::AgentConfig { output } => {
            let config = Config::load(&cli.config)?;
            deployarr_server::write_agent_config(&config, &output)?;
            info!(file = %output.display(), "wrote the agent config file");
            Ok(())
        }
    }
}

/// Finishes on SIGTERM, which `systemctl stop` sends, or on SIGINT.
#[cfg(unix)]
fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => info!("received SIGTERM"),
            _ = interrupt.recv() => info!("received SIGINT"),
        }
    })
}

/// Finishes on Ctrl+C.
#[cfg(windows)]
fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        ctrl_c.recv().await;
        info!("received Ctrl+C");
    })
}

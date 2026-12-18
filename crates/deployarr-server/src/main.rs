//! The `deployarr-server` command.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use deployarr_server::Config;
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
    /// Start the server and serve HTTPS until it stops.
    Serve,
    /// Print the private CA's certificate in PEM form. Creates the CA first
    /// if the data folder has none.
    CaCert,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // The log goes to standard error, so `ca-cert` prints only the PEM.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let config = Config::load(&cli.config)?;
    match cli.command {
        Command::Serve => tokio::runtime::Runtime::new()?
            .block_on(async { deployarr_server::start(&config).await?.run().await }),
        Command::CaCert => {
            print!("{}", deployarr_server::ca_cert_pem(&config)?);
            Ok(())
        }
    }
}

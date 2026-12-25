mod agent_clippy;
mod agent_imports;
mod agent_manifest;
#[cfg(test)]
mod test_pe;
mod ui;

use std::path::PathBuf;

const USAGE: &str = "Usage: cargo xtask <command>

Commands:
  agent-clippy         Run clippy on deployarr-agent for x86_64-pc-windows-msvc, on any host.
                       It does not link or run tests, so a pass is not a Windows build
  agent-imports <exe>  Fail if the executable imports a DLL that base WinPE, Windows 10
                       build 10240, or Windows Server 2016 build 14393 lacks
  agent-manifest <exe> Fail if the executable embeds no manifest that declares Windows 10
                       in supportedOS
  ui [--out <dir>]     Build deployarr-ui for wasm32 into <dir>, which it empties first.
                       The default is the folder `ui` in cargo's target folder
  help                 Print this message";

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None | Some("help" | "-h" | "--help") => println!("{USAGE}"),
        Some("agent-clippy") => {
            if args.next().is_some() {
                eprintln!("agent-clippy takes no argument\n\n{USAGE}");
                std::process::exit(2);
            }
            match agent_clippy::run() {
                // A signal leaves no code.
                Ok(status) => std::process::exit(status.code().unwrap_or(1)),
                Err(message) => {
                    eprintln!("{message}");
                    std::process::exit(1);
                }
            }
        }
        Some("agent-imports") => {
            let (Some(exe), None) = (args.next(), args.next()) else {
                eprintln!("agent-imports takes one argument, the executable\n\n{USAGE}");
                std::process::exit(2);
            };
            if let Err(message) = agent_imports::run(&PathBuf::from(exe)) {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        Some("agent-manifest") => {
            let (Some(exe), None) = (args.next(), args.next()) else {
                eprintln!("agent-manifest takes one argument, the executable\n\n{USAGE}");
                std::process::exit(2);
            };
            if let Err(message) = agent_manifest::run(&PathBuf::from(exe)) {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        Some("ui") => {
            let out = match (args.next().as_deref(), args.next(), args.next()) {
                (None, None, None) => ui::target_dir().join("ui"),
                (Some("--out"), Some(dir), None) => PathBuf::from(dir),
                _ => {
                    eprintln!("ui takes no argument, or --out and a folder\n\n{USAGE}");
                    std::process::exit(2);
                }
            };
            if let Err(message) = ui::run(&out) {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        Some(other) => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

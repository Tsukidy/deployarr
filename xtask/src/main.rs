mod agent_imports;
mod agent_manifest;
#[cfg(test)]
mod test_pe;

use std::path::PathBuf;

const USAGE: &str = "Usage: cargo xtask <command>

Commands:
  agent-imports <exe>  Fail if the executable imports a DLL that base WinPE, Windows 10
                       build 10240, or Windows Server 2016 build 14393 lacks
  agent-manifest <exe> Fail if the executable embeds no manifest that declares Windows 10
                       in supportedOS
  help                 Print this message";

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None | Some("help" | "-h" | "--help") => println!("{USAGE}"),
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
        Some(other) => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

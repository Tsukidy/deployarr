mod agent_imports;

use std::path::PathBuf;

const USAGE: &str = "Usage: cargo xtask <command>

Commands:
  agent-imports <exe>  Fail if the executable imports a DLL that base WinPE, Windows 10
                       build 10240, or Windows Server 2016 build 14393 lacks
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
        Some(other) => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

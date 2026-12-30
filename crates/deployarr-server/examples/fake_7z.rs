//! A stand-in for 7-Zip that the server's tests run where it is not
//! installed, such as on Windows CI. `cargo test` builds each example.
//!
//! Its ISO is a JSON object that maps the path of each file to its bytes. It
//! takes only the command lines that the server writes, and fails on any
//! other:
//!
//! - `l -ba -slt -spd -sccUTF-8 -- <iso>`
//! - `x -y -bd -spd -o<folder> -- <iso> <path>...`
//!
//! An `l` of an ISO that holds a file `NOMEMORY` ends with the code that 7-Zip
//! has for that. An `x` of an ISO that holds a file `FULLDISK` extracts the
//! first file and then fails. One of an ISO that holds a file `HANG` extracts
//! the first file, keeps it open, and runs for 10 minutes.

use std::collections::BTreeMap;
use std::path::{MAIN_SEPARATOR_STR, Path};
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["l", "-ba", "-slt", "-spd", "-sccUTF-8", "--", iso] => list(iso),
        ["x", "-y", "-bd", "-spd", folder, "--", iso, paths @ ..] => {
            match folder.strip_prefix("-o") {
                Some(folder) => extract(iso, Path::new(folder), paths),
                None => Err(format!("unknown option {folder}")),
            }
        }
        _ => Err(format!("unknown command line {args:?}")),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ERROR: {error}");
            ExitCode::from(2)
        }
    }
}

/// The files of an ISO, by their paths with the separator of the OS, as the
/// real tool writes them.
fn read(iso: &str) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let bytes = std::fs::read(iso).map_err(|error| format!("{iso}: {error}"))?;
    let files: BTreeMap<String, Vec<u8>> = serde_json::from_slice(&bytes)
        .map_err(|_| format!("{iso} : Cannot open the file as archive"))?;
    Ok(files
        .into_iter()
        .map(|(path, bytes)| (path.replace('/', MAIN_SEPARATOR_STR), bytes))
        .collect())
}

fn list(iso: &str) -> Result<(), String> {
    let files = read(iso)?;
    if files.contains_key("NOMEMORY") {
        eprintln!("ERROR: Can't allocate required memory!");
        std::process::exit(8);
    }
    for (path, bytes) in files {
        println!("Path = {path}\nFolder = -\nSize = {}\n", bytes.len());
    }
    Ok(())
}

fn extract(iso: &str, folder: &Path, paths: &[&str]) -> Result<(), String> {
    let files = read(iso)?;
    for path in paths {
        let bytes = files.get(*path).ok_or("the server names a listed file")?;
        let output = folder.join(path);
        std::fs::create_dir_all(output.parent().expect("a file in the folder"))
            .and_then(|()| std::fs::write(&output, bytes))
            .map_err(|error| format!("{}: {error}", output.display()))?;
        if files.contains_key("FULLDISK") {
            return Err("No space left on device".to_owned());
        }
        if files.contains_key("HANG") {
            let mut open = std::fs::OpenOptions::new();
            open.write(true);
            // As the real tool on Windows, which shares the file only for
            // reading, so nothing deletes it until the tool ends.
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut open, 1);
            let _open = open.open(&output);
            std::thread::sleep(Duration::from_secs(10 * 60));
        }
    }
    Ok(())
}

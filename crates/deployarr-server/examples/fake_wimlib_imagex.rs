//! A stand-in for `wimlib-imagex` that the server's tests run where wimlib
//! is not installed, such as on Windows CI. `cargo test` builds each example.
//!
//! Its image file is the XML of a WIM alone, in UTF-16 with a byte order
//! mark, as a WIM holds it. It takes only the command lines that the server
//! writes, and fails on any other:
//!
//! - `info <file> --extract-xml=<file> --quiet`
//! - `export <file> <index> <new file> --compress=LZX --quiet`
//! - the same `export` with `--boot` before `--compress=LZX`
//! - `update <file> 1 "--command=add --no-acls \"<folder>\" /" --quiet`
//! - `verify <file> --quiet`
//! - `dir <file> 1 --path=<path>`, with `--one-file-only`, or with
//!   `--one-file-only --detailed`
//!
//! An export of an image whose XML holds `<FAIL/>` writes part of the new
//! file and fails. An `update` of an image whose XML holds `<FULL/>` fails. A
//! `verify` of a file that holds `<DAMAGED/>` fails, and one
//! of a file that holds `<HANG/>` runs for 10 minutes. With `<CRASH/>` it ends
//! with no exit code of its own, and with `<NOMEMORY/>` with the code that
//! wimlib has for that. An `info` of a file that holds `<INFO-CRASH/>` ends with
//! no exit code of its own, and one of a file that holds
//! `<INFO-EXIT CODE="<code>"/>` with that code. An image holds the files that its XML lists as
//! `<FILE PATH="<path>" SIZE="<bytes>"/>`, and a `dir` of an image whose XML
//! holds `<UNREADABLE/>` fails. The commands `fail`, `flood`, and `sleep`
//! serve the tests of the module that runs a tool.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["info", image, option, "--quiet"] => match option.strip_prefix("--extract-xml=") {
            Some(output) => info(image, output),
            None => Err(format!("unknown option {option}")),
        },
        ["export", image, index, output, "--compress=LZX", "--quiet"] => {
            export(image, index, output)
        }
        [
            "export",
            image,
            index,
            output,
            "--boot",
            "--compress=LZX",
            "--quiet",
        ] => export(image, index, output),
        ["update", image, "1", command, "--quiet"] => update(image, command),
        ["verify", image, "--quiet"] => verify(image),
        ["dir", image, "1", path, options @ ..] => {
            match path.strip_prefix("--path=").map(|path| find(image, path)) {
                Some(Ok(found)) if found.is_empty() => {
                    eprintln!("ERROR: The path does not exist in the WIM image.");
                    return ExitCode::from(49);
                }
                Some(Ok(found)) => list(&found, options),
                Some(Err(error)) => Err(error),
                None => Err(format!("unknown option {path}")),
            }
        }
        ["fail", rest @ ..] => {
            for arg in rest {
                println!("<{arg}>");
            }
            Err("the fake tool failed".to_owned())
        }
        ["flood"] => {
            for line in 0..100_000 {
                println!("line {line}");
            }
            println!("the last line");
            return ExitCode::from(3);
        }
        ["sleep"] => {
            println!("sleeping");
            std::thread::sleep(Duration::from_secs(600));
            Ok(())
        }
        _ => Err(format!("unknown command line {args:?}")),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("[ERROR] {error}");
            ExitCode::from(3)
        }
    }
}

fn read(image: &str) -> Result<String, String> {
    let bytes = std::fs::read(image).map_err(|error| format!("{image}: {error}"))?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    String::from_utf16(&units)
        .ok()
        .and_then(|text| text.strip_prefix("\u{feff}<WIM>").map(str::to_owned))
        .ok_or_else(|| format!("\"{image}\": Invalid magic characters in header"))
}

fn write(output: &str, xml: &str) -> Result<(), String> {
    let bytes: Vec<u8> = format!("\u{feff}<WIM>{xml}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::File::create_new(output)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| format!("{output}: {error}"))
}

fn info(image: &str, output: &str) -> Result<(), String> {
    let xml = read(image)?;
    if xml.contains("<INFO-CRASH/>") {
        eprintln!("[ERROR] the fake info crashes");
        std::process::abort();
    }
    if let Some((_, rest)) = xml.split_once("<INFO-EXIT CODE=\"") {
        let code = rest.split_once('"').ok_or("a code with no end")?.0;
        let code = code.parse().map_err(|error| format!("{code}: {error}"))?;
        eprintln!("[ERROR] the fake info ends with code {code}");
        std::process::exit(code);
    }
    write(output, &xml)
}

fn export(image: &str, index: &str, output: &str) -> Result<(), String> {
    let xml = read(image)?;
    let start = format!("<IMAGE INDEX=\"{index}\">");
    let edition = xml
        .split_once(&start)
        .and_then(|(_, rest)| rest.split_once("</IMAGE>"))
        .map(|(edition, _)| edition)
        .ok_or_else(|| format!("\"{index}\" is not a valid image in \"{image}\""))?;
    write(
        output,
        &format!("<IMAGE INDEX=\"1\">{edition}</IMAGE></WIM>"),
    )?;
    if edition.contains("<FAIL/>") {
        return Err("the export of a broken image failed".to_owned());
    }
    Ok(())
}

/// Adds the path and the size of each file below the folder that `command`
/// names.
fn update(image: &str, command: &str) -> Result<(), String> {
    let xml = read(image)?;
    if xml.contains("<FULL/>") {
        return Err("the update of a full disk failed".to_owned());
    }
    let folder = command
        .strip_prefix("--command=add --no-acls \"")
        .and_then(|rest| rest.strip_suffix("\" /"))
        .ok_or_else(|| format!("unknown option {command}"))?;
    let mut files = String::new();
    add(Path::new(folder), "", &mut files).map_err(|error| format!("{folder}: {error}"))?;
    let (edition, rest) = xml.split_once("</IMAGE>").ok_or("no image")?;
    std::fs::remove_file(image).map_err(|error| format!("{image}: {error}"))?;
    write(image, &format!("{edition}{files}</IMAGE>{rest}"))
}

fn add(folder: &Path, prefix: &str, files: &mut String) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            add(&entry.path(), &path, files)?;
        } else {
            let size = entry.metadata()?.len();
            *files += &format!("<FILE PATH=\"{path}\" SIZE=\"{size}\"/>");
        }
    }
    Ok(())
}

/// Each file or folder at and below `path` in the first image, with the size of
/// a file. As the real tool does on Linux, it compares the letter case unless
/// `WIMLIB_IMAGEX_IGNORE_CASE` is 1.
fn find(image: &str, path: &str) -> Result<Vec<(String, String)>, String> {
    let xml = read(image)?;
    let edition = xml.split("</IMAGE>").next().unwrap_or_default();
    if edition.contains("<UNREADABLE/>") {
        return Err("the folder tree of a broken image does not read".to_owned());
    }
    let ignore_case = std::env::var("WIMLIB_IMAGEX_IGNORE_CASE").is_ok_and(|value| value == "1");
    let same = |a: &str, b: &str| a == b || ignore_case && a.eq_ignore_ascii_case(b);
    let mut found = Vec::new();
    for file in edition.split("<FILE PATH=\"").skip(1) {
        let (file, rest) = file.split_once("\" SIZE=\"").ok_or("a file with no size")?;
        let size = rest.split_once('"').ok_or("a size with no end")?.0;
        if same(file, path) {
            found.push((file.to_owned(), size.to_owned()));
        } else if let Some((folder, rest)) = file.split_at_checked(path.len())
            && same(folder, path)
            && rest.starts_with('/')
        {
            if found.is_empty() {
                found.push((folder.to_owned(), "0".to_owned()));
            }
            found.push((file.to_owned(), size.to_owned()));
        }
    }
    Ok(found)
}

fn list(found: &[(String, String)], options: &[&str]) -> Result<(), String> {
    // The real tool writes the separator of its OS.
    let native = |path: &str| {
        if cfg!(windows) {
            path.replace('/', "\\")
        } else {
            path.to_owned()
        }
    };
    match (options, found) {
        ([], _) => {
            for (path, _) in found {
                println!("{}", native(path));
            }
        }
        (["--one-file-only"], [(path, _), ..]) => println!("{}", native(path)),
        (["--one-file-only", "--detailed"], [(path, size), ..]) => {
            println!("Full Path           = \"{}\"", native(path));
            println!("\tUnnamed data stream:");
            println!("Uncompressed size = {size} bytes");
            println!("Compressed size   = 1 bytes");
        }
        _ => return Err(format!("unknown options {options:?}")),
    }
    Ok(())
}

fn verify(image: &str) -> Result<(), String> {
    let xml = read(image)?;
    if xml.contains("<HANG/>") {
        std::thread::sleep(Duration::from_secs(600));
    }
    if xml.contains("<CRASH/>") {
        std::process::abort();
    }
    if xml.contains("<NOMEMORY/>") {
        std::process::exit(39);
    }
    if xml.contains("<DAMAGED/>") {
        return Err(format!("\"{image}\" failed verification!"));
    }
    Ok(())
}

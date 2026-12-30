//! A stand-in for `wimlib-imagex` that the server's tests run where wimlib
//! is not installed, such as on Windows CI. `cargo test` builds each example.
//!
//! Its image file is the XML of a WIM alone, in UTF-16 with a byte order
//! mark, as a WIM holds it. It takes only the command lines that the server
//! writes, and fails on any other:
//!
//! - `info <file> --extract-xml=<file> --quiet`
//! - `export <file> <index> <new file> --compress=LZX --quiet`
//! - `verify <file> --quiet`
//! - `dir <file> 1 --path=<path> --one-file-only --detailed`
//!
//! An export of an image whose XML holds `<FAIL/>` writes part of the new
//! file and fails. A `verify` of a file that holds `<DAMAGED/>` fails, and one
//! of a file that holds `<HANG/>` runs for 10 minutes. With `<CRASH/>` it ends
//! with no exit code of its own, and with `<NOMEMORY/>` with the code that
//! wimlib has for that. An image holds the files that its XML lists as
//! `<FILE PATH="<path>" SIZE="<bytes>"/>`, and a `dir` of an image whose XML
//! holds `<UNREADABLE/>` fails. The commands `fail`, `flood`, and `sleep`
//! serve the tests of the module that runs a tool.

use std::io::Write;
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
        ["verify", image, "--quiet"] => verify(image),
        ["dir", image, "1", path, "--one-file-only", "--detailed"] => {
            match path.strip_prefix("--path=").map(|path| find(image, path)) {
                Some(Ok(Some((path, size)))) => {
                    println!("Full Path           = \"{path}\"");
                    println!("\tUnnamed data stream:");
                    println!("Uncompressed size = {size} bytes");
                    println!("Compressed size   = 1 bytes");
                    Ok(())
                }
                Some(Ok(None)) => {
                    eprintln!("ERROR: The path does not exist in the WIM image.");
                    return ExitCode::from(49);
                }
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
    write(output, &read(image)?)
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

/// The path and the size of the file at `path` in the first image. As the real
/// tool does on Linux, it compares the letter case unless
/// `WIMLIB_IMAGEX_IGNORE_CASE` is 1.
fn find(image: &str, path: &str) -> Result<Option<(String, String)>, String> {
    let xml = read(image)?;
    let edition = xml.split("</IMAGE>").next().unwrap_or_default();
    if edition.contains("<UNREADABLE/>") {
        return Err("the folder tree of a broken image does not read".to_owned());
    }
    let ignore_case = std::env::var("WIMLIB_IMAGEX_IGNORE_CASE").is_ok_and(|value| value == "1");
    Ok(edition
        .split("<FILE PATH=\"")
        .skip(1)
        .filter_map(|file| {
            let (found, rest) = file.split_once("\" SIZE=\"")?;
            Some((found.to_owned(), rest.split_once('"')?.0.to_owned()))
        })
        .find(|(found, _)| found == path || ignore_case && found.eq_ignore_ascii_case(path)))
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

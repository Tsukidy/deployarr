//! The relative paths that are safe to write on Windows.

use deployarr_core::relative_path::{RelativePath, RelativePathError, case_key};

fn error(path: &str) -> RelativePathError {
    match path.parse::<RelativePath>() {
        Ok(_) => panic!("{path:?} must not parse"),
        Err(error) => error,
    }
}

#[test]
fn a_name_that_windows_allows_parses_and_keeps_its_text() {
    for path in [
        "a.sys",
        "x64/w11/netkvm.sys",
        "Intel Wi-Fi 7/Größe.inf",
        "驱动/🚀.sys",
        ".temp/.gitkeep",
        " a.sys",
        "a..b",
        // Only the part before the first dot can name a device.
        "nulls/COM0/COM10/console.txt/a.nul/conin",
    ] {
        let parsed: RelativePath = path.parse().unwrap();
        assert_eq!(parsed.as_str(), path);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), path);
    }
}

#[test]
fn an_empty_path_and_an_empty_part_are_refused() {
    for path in ["", "/", "/a", "//server/share", "a//b", "a/"] {
        assert_eq!(error(path), RelativePathError::EmptyPart, "{path:?}");
    }
}

#[test]
fn a_part_that_ends_in_a_dot_or_a_space_is_refused() {
    for part in [".", "..", "...", "a.", "a.sys.", " ", "a ", "a.sys "] {
        for path in [part.to_owned(), format!("x64/{part}"), format!("{part}/b")] {
            assert_eq!(
                error(&path),
                RelativePathError::EndsWithDotOrSpace { part: part.into() },
                "{path:?}"
            );
        }
    }
}

#[test]
fn a_character_that_windows_forbids_is_refused() {
    let symbols = ['\\', ':', '<', '>', '"', '|', '?', '*'];
    for found in ('\0'..='\u{1f}').chain(symbols) {
        for path in [format!("{found}a"), format!("x64/a{found}b/c")] {
            assert_eq!(error(&path), RelativePathError::InvalidChar { found });
        }
    }
    for path in [r"..\..\a.sys", r"\a", r"C:\a", "c:x.sys", "a.sys:stream"] {
        assert!(
            matches!(error(path), RelativePathError::InvalidChar { .. }),
            "{path:?}"
        );
    }
}

#[test]
fn a_name_that_windows_reserves_is_refused() {
    let numbered = ["COM", "LPT"]
        .into_iter()
        .flat_map(|port| "123456789¹²³".chars().map(move |n| format!("{port}{n}")));
    let names = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].map(str::to_owned);
    for name in names.into_iter().chain(numbered) {
        for part in [
            name.clone(),
            name.to_ascii_lowercase(),
            format!("{name}.txt"),
            format!("{name}.tar.gz"),
            format!("{name} .txt"),
        ] {
            for path in [part.clone(), format!("x64/{part}"), format!("{part}/b")] {
                assert_eq!(
                    error(&path),
                    RelativePathError::Reserved { part: part.clone() },
                    "{path:?}"
                );
            }
        }
    }
}

#[test]
fn paths_that_differ_only_in_case_have_one_key() {
    for (left, right) in [
        ("X64/A.sys", "x64/a.SYS"),
        ("Größe", "GRÖßE"),
        ("🚀σ", "🚀Σ"),
    ] {
        assert_eq!(case_key(left), case_key(right));
    }
    for (left, right) in [("a", "b"), ("ß", "SS"), ("a/b", "ab")] {
        assert_ne!(case_key(left), case_key(right));
    }
}

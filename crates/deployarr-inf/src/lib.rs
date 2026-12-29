//! Reads Windows driver INF files.
//!
//! [`class`] returns the device setup class of an INF. The crate does no I/O,
//! so the caller reads the file. The syntax comes from Microsoft's pages on
//! the [general syntax rules] and the [Version section].
//!
//! [general syntax rules]: https://learn.microsoft.com/en-us/windows-hardware/drivers/install/general-syntax-rules-for-inf-files
//! [Version section]: https://learn.microsoft.com/en-us/windows-hardware/drivers/install/inf-version-section

#![forbid(unsafe_code)]

mod standard_classes;

use std::error::Error;
use std::fmt;

use uuid::Uuid;

/// Why an INF file gives no device class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassError {
    /// The file has no `[Version]` section.
    NoVersionSection,
    /// The `[Version]` section has neither a `Class` nor a `ClassGUID` value.
    NoClass,
    /// The `[Version]` section has no `Class` value, and its `ClassGUID`
    /// value, which this holds, is not the GUID of a standard class.
    UnknownClassGuid(String),
}

impl fmt::Display for ClassError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoVersionSection => f.write_str("the INF file has no [Version] section"),
            Self::NoClass => {
                f.write_str("the INF file's [Version] section has neither Class nor ClassGUID")
            }
            Self::UnknownClassGuid(guid) => write!(
                f,
                "the INF file's [Version] section has no Class, and its ClassGUID {guid:?} is not \
                 the GUID of a standard device class"
            ),
        }
    }
}

impl Error for ClassError {}

/// The device class of the INF file whose bytes are `inf`, such as `Net`.
///
/// It is the value of `Class` in `[Version]` as the file writes it. Class
/// names have no case, so compare it with
/// [`eq_ignore_ascii_case`](str::eq_ignore_ascii_case). A `%token%` is not
/// replaced. When the file has only `ClassGUID`, it is the name of the
/// standard class with that GUID.
///
/// The bytes are UTF-16 with a byte order mark, UTF-8, or ASCII. In a file of
/// another ASCII-based code page, each byte that is not UTF-8 reads as U+FFFD.
///
/// # Errors
///
/// A [`ClassError`] when the file names no class.
pub fn class(inf: &[u8]) -> Result<String, ClassError> {
    let text = decode(inf);
    let mut has_version = false;
    let mut in_version = false;
    let mut class = None;
    let mut class_guid = None;
    // Sections with the same name count as one section, so a second
    // `[Version]` is read too. The first value of a key counts.
    for line in text.split(['\r', '\n']) {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[') {
            let name = header.split(']').next().unwrap_or_default().trim();
            in_version = name.eq_ignore_ascii_case("Version");
            has_version |= in_version;
        } else if in_version && let Some((key, values)) = line.split_once('=') {
            let key = key.trim();
            if key.eq_ignore_ascii_case("Class") {
                class = class.or_else(|| first_value(values));
            } else if key.eq_ignore_ascii_case("ClassGUID") {
                class_guid = class_guid.or_else(|| first_value(values));
            }
        }
    }
    match (class, class_guid) {
        (Some(class), _) => Ok(class),
        (None, Some(guid)) => Uuid::try_parse(&guid)
            .ok()
            .and_then(standard_classes::name)
            .map(str::to_owned)
            .ok_or(ClassError::UnknownClassGuid(guid)),
        (None, None) if has_version => Err(ClassError::NoClass),
        (None, None) => Err(ClassError::NoVersionSection),
    }
}

/// The text of `inf`, by its byte order mark. Without one, it is UTF-8, which
/// ASCII is a part of.
fn decode(inf: &[u8]) -> String {
    let utf_16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, _) = bytes.as_chunks();
        let units: Vec<u16> = pairs.iter().copied().map(unit).collect();
        String::from_utf16_lossy(&units)
    };
    match inf {
        [0xFF, 0xFE, rest @ ..] => utf_16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf_16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(inf).into_owned(),
    }
}

/// The first of an entry's values, which commas separate. `None` when it is
/// blank.
///
/// A semicolon starts a comment. Inside double quotes, a semicolon and a comma
/// are text, and two double quotes are one.
fn first_value(values: &str) -> Option<String> {
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = values.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.next_if_eq(&'"').is_some() => value.push('"'),
            '"' => quoted = !quoted,
            ';' | ',' if !quoted => break,
            _ => value.push(c),
        }
    }
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

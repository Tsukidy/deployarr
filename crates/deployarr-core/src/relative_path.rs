//! A relative path that is safe to join to a folder on Windows.

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;

use crate::action::is_reserved_file_name;
use crate::evaluate::upper_case;
use crate::validated_string::validated_string;

validated_string! {
    /// A path below a folder, split by `/`, such as `x64/netkvm.sys`. Windows
    /// can write each of its parts as a file or a folder of that name, so the
    /// path never leaves the folder that it is joined to.
    ///
    /// No part is empty, so the path is not absolute. No part ends in a dot or
    /// a space, so none is `.` or `..`, and none is a name that Windows
    /// reserves for a device, such as `NUL` or `nul.txt`. No part holds `\`,
    /// `:`, `<`, `>`, `"`, `|`, `?`, `*`, or a character below U+0020. The
    /// rules are those of Microsoft's [Naming files] page, and the reserved
    /// names `CONIN$` and `CONOUT$` are from its page on [DOS device names].
    /// Every other name is allowed, such as one with a space or an umlaut.
    ///
    /// Two paths can still differ only in case, and then name one file on
    /// Windows. [`case_key`] finds them.
    ///
    /// [Naming files]: https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file
    /// [DOS device names]: https://learn.microsoft.com/en-us/windows/win32/devnotes/rtlisdosdevicename_u
    #[derive(PartialEq, Eq, Hash)]
    RelativePath, RelativePathError, check_relative_path
}

pub(crate) fn check_relative_path(text: &str) -> Result<(), RelativePathError> {
    text.split('/').try_for_each(check_part)
}

fn check_part(part: &str) -> Result<(), RelativePathError> {
    if part.is_empty() {
        return Err(RelativePathError::EmptyPart);
    }
    if let Some(found) = part
        .chars()
        .find(|&c| c < ' ' || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(RelativePathError::InvalidChar { found });
    }
    if part.ends_with(['.', ' ']) {
        return Err(RelativePathError::EndsWithDotOrSpace {
            part: part.to_owned(),
        });
    }
    if is_reserved_file_name(part) {
        return Err(RelativePathError::Reserved {
            part: part.to_owned(),
        });
    }
    Ok(())
}

/// Why text is not a [`RelativePath`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelativePathError {
    /// The path is empty, starts or ends with `/`, or holds `//`.
    EmptyPart,
    InvalidChar {
        found: char,
    },
    /// The part is `.` or `..`, or another name that ends so.
    EndsWithDotOrSpace {
        part: String,
    },
    Reserved {
        part: String,
    },
}

impl fmt::Display for RelativePathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPart => f.write_str(
                "a relative path must not be empty, start or end with `/`, or hold `//`",
            ),
            Self::InvalidChar { found } => {
                write!(f, "Windows allows no {found:?} in the name of a file")
            }
            Self::EndsWithDotOrSpace { part } => write!(
                f,
                "a name in a relative path must not end in a dot or a space, as {part:?} does"
            ),
            Self::Reserved { part } => write!(
                f,
                "Windows reserves the name {part:?} for a device, with or without an extension"
            ),
        }
    }
}

impl core::error::Error for RelativePathError {}

/// `path` in upper case. Two paths with the same key name one file on Windows.
///
/// It uses the upper case map that `Like` uses. That NTFS maps each letter the
/// same way is inferred.
pub fn case_key(path: &str) -> String {
    path.chars().map(upper_case::upper_char).collect()
}

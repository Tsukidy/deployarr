//! The unattend file that Windows Setup reads on a deployed PC, rendered from
//! the built-in template.
//!
//! `docs/architecture/end-state.md` says what the template holds and why.

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;

use crate::end_state::EndState;
use crate::store::{Value, Var, Vars};
use crate::variable::VarName;

/// The variable that names the PC, as in MDT.
pub const COMPUTER_NAME_VAR: &str = "OSDComputerName";

/// The variables that hide an OOBE page, in the order that the file writes
/// them. Each one has the name of its setting.
const HIDE_VARS: [&str; 5] = [
    "HideEULAPage",
    "HideLocalAccountScreen",
    "HideOEMRegistrationScreen",
    "HideOnlineAccountScreens",
    "HideWirelessSetupInOOBE",
];
const PROTECT_YOUR_PC_VAR: &str = "ProtectYourPC";

/// The workgroup of the built-in `Workgroup` join profile.
const WORKGROUP: &str = "WORKGROUP";

/// The name of Windows' built-in Administrator account on an English image.
const BUILT_IN_ADMINISTRATOR: &str = "Administrator";

/// The local admin account that a `ReadyToUse` deployment creates. It has no
/// `Debug`, because it holds the PC's password.
#[derive(Clone, Copy)]
pub struct LocalAdmin<'a> {
    pub name: &'a str,
    pub password: &'a str,
}

/// Renders the built-in unattend template for x64 Windows. Pure.
///
/// The specialize pass names the PC, when `OSDComputerName` is set, and joins
/// the built-in `Workgroup` profile. The oobeSystem pass follows `end_state`.
/// For `ReadyToUse` it holds the Ready-to-use OOBE settings and creates
/// `admin`. For `CustomerOobe` it only starts audit mode, and the file does
/// not hold `admin`. An empty variable counts as unset, so its setting takes
/// the default.
///
/// The text holds the admin password in `ReadyToUse`, so it is a secret.
///
/// # Errors
///
/// An [`UnattendError`] when a variable or the account cannot go into the file.
pub fn render(
    vars: &Vars,
    end_state: EndState,
    admin: LocalAdmin<'_>,
) -> Result<String, UnattendError> {
    let mut xml = Xml::new();
    xml.open("settings pass=\"specialize\"");
    if let Some(name) = text(vars, COMPUTER_NAME_VAR)? {
        xml.open_component("Microsoft-Windows-Shell-Setup");
        xml.element("ComputerName", COMPUTER_NAME_VAR, name)?;
        xml.close("component");
    }
    xml.open_component("Microsoft-Windows-UnattendedJoin");
    xml.open("Identification");
    xml.element("JoinWorkgroup", "the workgroup", WORKGROUP)?;
    xml.close("Identification");
    xml.close("component");
    xml.close("settings");

    xml.open("settings pass=\"oobeSystem\"");
    match end_state {
        EndState::ReadyToUse => ready_to_use(&mut xml, vars, admin)?,
        EndState::CustomerOobe => {
            xml.open_component("Microsoft-Windows-Deployment");
            xml.open("Reseal");
            xml.element("Mode", "the reseal mode", "Audit")?;
            xml.close("Reseal");
            xml.close("component");
        }
    }
    xml.close("settings");
    xml.close("unattend");
    Ok(xml.text)
}

fn ready_to_use(xml: &mut Xml, vars: &Vars, admin: LocalAdmin<'_>) -> Result<(), UnattendError> {
    if admin.name.eq_ignore_ascii_case(BUILT_IN_ADMINISTRATOR) {
        return Err(UnattendError::BuiltInAdministrator);
    }

    let user_locale = text(vars, "UserLocale")?.unwrap_or("en-US");
    xml.open_component("Microsoft-Windows-International-Core");
    for (setting, variable, default) in [
        ("InputLocale", "KeyboardLocale", "0409:00000409"),
        ("SystemLocale", "SystemLocale", user_locale),
        ("UILanguage", "UILanguage", "en-US"),
        ("UserLocale", "UserLocale", user_locale),
    ] {
        let value = text(vars, variable)?.unwrap_or(default);
        xml.element(setting, variable, value)?;
    }
    xml.close("component");

    xml.open_component("Microsoft-Windows-Shell-Setup");
    xml.open("OOBE");
    for variable in HIDE_VARS {
        xml.element(variable, variable, hide(vars, variable)?)?;
    }
    xml.element(
        PROTECT_YOUR_PC_VAR,
        PROTECT_YOUR_PC_VAR,
        protect_your_pc(vars)?,
    )?;
    xml.close("OOBE");
    xml.open("UserAccounts");
    xml.open("LocalAccounts");
    xml.open("LocalAccount wcm:action=\"add\"");
    xml.open("Password");
    xml.element("Value", "the local admin password", admin.password)?;
    xml.element("PlainText", "the password format", "true")?;
    xml.close("Password");
    // Setup reads this English name on an image of any language.
    xml.element("Group", "the local admin group", "Administrators")?;
    xml.element("Name", "the local admin account's name", admin.name)?;
    xml.close("LocalAccount");
    xml.close("LocalAccounts");
    xml.close("UserAccounts");
    xml.close("component");
    Ok(())
}

/// Checks the variables that take only fixed values: `true` or `false` for
/// each `Hide` variable, and `1`, `2`, or `3` for `ProtectYourPC`. An unset or
/// empty variable passes, because its setting takes the default. Pure. The
/// server calls it before the disk changes, and [`render`] checks the same
/// values again, because a step can set a variable.
pub fn check_oobe_vars(vars: &Vars) -> Result<(), UnattendError> {
    for variable in HIDE_VARS {
        hide(vars, variable)?;
    }
    protect_your_pc(vars).map(|_| ())
}

fn hide<'a>(vars: &'a Vars, variable: &'static str) -> Result<&'a str, UnattendError> {
    one_of(vars, variable, &["true", "false"], "true")
}

fn protect_your_pc(vars: &Vars) -> Result<&str, UnattendError> {
    one_of(vars, PROTECT_YOUR_PC_VAR, &["1", "2", "3"], "3")
}

fn one_of<'a>(
    vars: &'a Vars,
    variable: &'static str,
    allowed: &'static [&'static str],
    default: &'static str,
) -> Result<&'a str, UnattendError> {
    match text(vars, variable)? {
        None => Ok(default),
        Some(value) if allowed.contains(&value) => Ok(value),
        Some(value) => Err(UnattendError::Value {
            variable,
            value: (!is_secret(vars, variable)).then(|| value.to_owned()),
            allowed,
        }),
    }
}

/// The variable's text, or `None` when it is unset or empty.
fn text<'a>(vars: &'a Vars, variable: &'static str) -> Result<Option<&'a str>, UnattendError> {
    match vars.get(&var_name(variable)).map(Var::value) {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(Value::Scalar(text)) => Ok(Some(text)),
        Some(Value::List(_)) => Err(UnattendError::List { variable }),
    }
}

fn is_secret(vars: &Vars, variable: &'static str) -> bool {
    vars.get(&var_name(variable)).is_some_and(Var::is_secret)
}

fn var_name(variable: &'static str) -> VarName {
    variable
        .parse()
        .expect("the names in this module are valid")
}

/// Why [`check_oobe_vars`] or [`render`] failed. No variant holds a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnattendError {
    /// The variable holds a value that its setting does not take. `value` is
    /// `None` when the variable is secret.
    Value {
        variable: &'static str,
        value: Option<String>,
        allowed: &'static [&'static str],
    },
    /// The variable holds a list, and its setting takes one text.
    List { variable: &'static str },
    /// A value holds a character that XML 1.0 cannot hold, such as a null.
    /// `what` is the variable's name, or says which part of the account it is.
    Character { what: &'static str },
    /// The local admin account has the name of the built-in Administrator
    /// account.
    BuiltInAdministrator,
}

impl fmt::Display for UnattendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value {
                variable,
                value,
                allowed,
            } => {
                write!(f, "`{variable}` accepts only ")?;
                for (index, allowed) in allowed.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "`{allowed}`")?;
                }
                match value {
                    Some(value) => write!(f, ", not {value:?}"),
                    None => f.write_str(", and its secret value is not one of them"),
                }
            }
            Self::List { variable } => write!(
                f,
                "`{variable}` holds a list, and the unattend file needs one text"
            ),
            Self::Character { what } => {
                write!(f, "{what} holds a character that an XML file cannot hold")
            }
            Self::BuiltInAdministrator => write!(
                f,
                "the local admin account cannot have the name of the built-in {BUILT_IN_ADMINISTRATOR} account"
            ),
        }
    }
}

impl core::error::Error for UnattendError {}

/// The file's text so far. Tag names come only from this module, so only an
/// element's text is escaped.
struct Xml {
    text: String,
    depth: usize,
}

impl Xml {
    fn new() -> Self {
        Self {
            text: "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<unattend xmlns=\"urn:schemas-microsoft-com:unattend\" xmlns:wcm=\"http://schemas.microsoft.com/WMIConfig/2002/State\">\n".into(),
            depth: 1,
        }
    }

    fn indent(&mut self) {
        for _ in 0..self.depth {
            self.text.push_str("  ");
        }
    }

    fn open(&mut self, tag: &str) {
        self.indent();
        self.text.extend(["<", tag, ">\n"]);
        self.depth += 1;
    }

    /// Opens a component of x64 Windows.
    fn open_component(&mut self, name: &str) {
        self.indent();
        self.text.extend(["<component name=\"", name, "\" processorArchitecture=\"amd64\" publicKeyToken=\"31bf3856ad364e35\" language=\"neutral\" versionScope=\"nonSxS\">\n"]);
        self.depth += 1;
    }

    fn close(&mut self, tag: &str) {
        self.depth -= 1;
        self.indent();
        self.text.extend(["</", tag, ">\n"]);
    }

    /// Writes an element with only text. An error names the text as `what`.
    fn element(&mut self, tag: &str, what: &'static str, text: &str) -> Result<(), UnattendError> {
        self.indent();
        self.text.extend(["<", tag, ">"]);
        for c in text.chars() {
            match c {
                '&' => self.text.push_str("&amp;"),
                '<' => self.text.push_str("&lt;"),
                '>' => self.text.push_str("&gt;"),
                // An XML parser reads a bare carriage return as a line feed.
                '\r' => self.text.push_str("&#13;"),
                '\t' | '\n' => self.text.push(c),
                '\0'..' ' | '\u{fffe}' | '\u{ffff}' => {
                    return Err(UnattendError::Character { what });
                }
                _ => self.text.push(c),
            }
        }
        self.text.extend(["</", tag, ">\n"]);
        Ok(())
    }
}

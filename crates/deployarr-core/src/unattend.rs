//! The unattend file that Windows Setup reads on a deployed PC, rendered from
//! the built-in template.
//!
//! `docs/architecture/end-state.md` says what the template holds and why.

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;

use crate::agent_api::AgentEnvironment;
use crate::end_state::EndState;
use crate::join::JOIN_PROFILE_VAR;
use crate::store::{Value, Var, Vars};
use crate::variable::VarName;

/// The variable that names the PC, as in MDT.
pub const COMPUTER_NAME_VAR: &str = "OSDComputerName";

/// The longest computer name that Windows takes, in bytes of UTF-8, which is
/// the file's encoding.
const COMPUTER_NAME_MAX_BYTES: usize = 15;

/// The variable that sets the PC's time zone, as in MDT.
const TIME_ZONE_VAR: &str = "TimeZoneName";

/// The variable that holds a deployment's [`EndState`].
const END_STATE_VAR: &str = "EndState";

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

/// The variable that names the local admin account of a `ReadyToUse`
/// deployment. The server sets it, and refuses a record or a sequence default
/// that names it.
pub const LOCAL_ADMIN_NAME_VAR: &str = "LocalAdminName";

/// The secret variable that holds the local admin account's password. The
/// server sets it, by the rule of [`LOCAL_ADMIN_NAME_VAR`].
pub const LOCAL_ADMIN_PASSWORD_VAR: &str = "LocalAdminPassword";

/// The local admin account that a `ReadyToUse` deployment creates. It has no
/// `Debug`, because it holds the PC's password.
#[derive(Clone, Copy)]
pub struct LocalAdmin<'a> {
    pub name: &'a str,
    pub password: &'a str,
}

/// Renders the built-in unattend template for x64 Windows. Pure.
///
/// The specialize pass names the PC, when `OSDComputerName` is set, sets its
/// time zone, when `TimeZoneName` is set, and joins the built-in `Workgroup`
/// profile. It does not check that Windows knows the zone. The oobeSystem pass follows `end_state`.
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
    let computer_name = computer_name(vars)?;
    let time_zone = text(vars, TIME_ZONE_VAR)?;
    if computer_name.is_some() || time_zone.is_some() {
        xml.open_component("Microsoft-Windows-Shell-Setup");
        if let Some(name) = computer_name {
            xml.element("ComputerName", COMPUTER_NAME_VAR, name)?;
        }
        if let Some(zone) = time_zone {
            xml.element("TimeZone", TIME_ZONE_VAR, zone)?;
        }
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

/// The end state that the `EndState` variable holds, or `None` when it is
/// unset or empty. Pure.
///
/// # Errors
///
/// An [`UnattendError`] when it holds anything but `ReadyToUse` or
/// `CustomerOobe`.
pub fn end_state(vars: &Vars) -> Result<Option<EndState>, UnattendError> {
    if text(vars, END_STATE_VAR)?.is_none() {
        return Ok(None);
    }
    let allowed = &["ReadyToUse", "CustomerOobe"];
    Ok(Some(
        match one_of(vars, END_STATE_VAR, allowed, "ReadyToUse")? {
            "CustomerOobe" => EndState::CustomerOobe,
            _ => EndState::ReadyToUse,
        },
    ))
}

/// Checks the variables that decide the unattend file and the end of a
/// deployment. Pure. The server calls it with the deployment's variables,
/// after the sequence's defaults and before the disk changes.
///
/// - `EndState` is `ReadyToUse` or `CustomerOobe`. It can be unset or empty
///   unless the PC registered from WinPE. A deployment from a running Windows
///   has no unattend file and no finish action, and `None`, an agent that does
///   not name its environment, counts as one.
/// - `JoinProfile` is unset, empty, or `Workgroup`, the only profile until M8.
///   That profile passes for every image.
/// - The variables of [`check_oobe_vars`] pass that check.
///
/// # Errors
///
/// An [`UnattendError`] that names the first variable that fails, with its
/// value unless that is a list, is secret, or holds a secret's value.
pub fn check_deployment_vars(
    vars: &Vars,
    environment: Option<AgentEnvironment>,
) -> Result<(), UnattendError> {
    if end_state(vars)?.is_none() && environment == Some(AgentEnvironment::WinPe) {
        return Err(UnattendError::NoEndState);
    }
    one_of(vars, JOIN_PROFILE_VAR, &["Workgroup"], "Workgroup")?;
    check_oobe_vars(vars)
}

/// Checks the variables whose values have a rule. `OSDComputerName` is a name
/// that Windows can use, or `*`, which makes Windows create a random name.
/// Each `Hide` variable is `true` or `false`, and `ProtectYourPC` is `1`, `2`,
/// or `3`. An unset or empty variable passes, because its setting takes the
/// default or is left out. Pure. The server calls it before the disk changes,
/// and [`render`] checks the values that it writes again, because a step can
/// set a variable.
pub fn check_oobe_vars(vars: &Vars) -> Result<(), UnattendError> {
    computer_name(vars)?;
    for variable in HIDE_VARS {
        hide(vars, variable)?;
    }
    protect_your_pc(vars).map(|_| ())
}

/// The computer name, or `None` when it is unset or empty.
///
/// The rule is the one on Microsoft's `ComputerName` page, which
/// `docs/architecture/end-state.md` links. The characters that the page bars
/// are the space and all ASCII punctuation except `-` and `_`. The check also
/// refuses every character that [`Xml::element`] refuses, so such a name fails
/// before the disk changes.
fn computer_name(vars: &Vars) -> Result<Option<&str>, UnattendError> {
    let Some(name) = text(vars, COMPUTER_NAME_VAR)? else {
        return Ok(None);
    };
    let barred = |c: char| {
        c.is_whitespace() || c.is_control() || (c.is_ascii_punctuation() && !matches!(c, '-' | '_'))
    };
    let reason = if name == "*" {
        return Ok(Some(name));
    } else if name.len() > COMPUTER_NAME_MAX_BYTES {
        "it has more than 15 bytes"
    } else if name.contains(barred) {
        "it holds white space, a control character, or ASCII punctuation other than `-` and `_`"
    } else if name.contains(['\u{fffe}', '\u{ffff}']) {
        "it holds a character that an XML file cannot hold"
    } else if name.bytes().all(|byte| byte.is_ascii_digit()) {
        "it holds only digits"
    } else {
        return Ok(Some(name));
    };
    Err(UnattendError::Name {
        variable: COMPUTER_NAME_VAR,
        reason,
        value: shown(vars, COMPUTER_NAME_VAR, name),
    })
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
            value: shown(vars, variable, value),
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

/// The value for an error, or `None` when the variable is secret or its value
/// holds a secret's value. A sequence default can copy a secret into a plain
/// variable through `%Name%`.
fn shown(vars: &Vars, variable: &'static str, value: &str) -> Option<String> {
    let secret = vars.get(&var_name(variable)).is_some_and(Var::is_secret)
        || vars.redactor().redact(value) != value;
    (!secret).then(|| value.to_owned())
}

fn var_name(variable: &'static str) -> VarName {
    variable
        .parse()
        .expect("the names in this module are valid")
}

/// Why [`check_deployment_vars`], [`check_oobe_vars`], or [`render`] failed.
/// No variant holds a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnattendError {
    /// The variable holds a value that its setting does not take. `value` is
    /// `None` when the variable is secret or its value holds a secret's value.
    Value {
        variable: &'static str,
        value: Option<String>,
        allowed: &'static [&'static str],
    },
    /// The variable holds a computer name that Windows cannot use. `reason`
    /// says which rule the name breaks. `value` is `None` as for
    /// [`Value`](Self::Value).
    Name {
        variable: &'static str,
        reason: &'static str,
        value: Option<String>,
    },
    /// The PC registered from WinPE, and `EndState` is unset or empty.
    NoEndState,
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
            Self::Name {
                variable,
                reason,
                value,
            } => {
                write!(
                    f,
                    "`{variable}` is not a computer name that Windows can use, because {reason}"
                )?;
                match value {
                    Some(value) => write!(f, ": {value:?}"),
                    None => f.write_str(". Its value is secret"),
                }
            }
            Self::NoEndState => write!(
                f,
                "`{END_STATE_VAR}` is not set, and a deployment from WinPE needs `ReadyToUse` or `CustomerOobe`"
            ),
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

//! The firmware type and the Secure Boot state, with the second read that
//! each one has.

use std::io;

use deployarr_core::agent_api::FirmwareType;

/// The Win32 code `ERROR_INVALID_FUNCTION`, which a BIOS PC gives for every
/// read of a UEFI variable.
const ERROR_INVALID_FUNCTION: i32 = 1;
/// The Win32 code `ERROR_PRIVILEGE_NOT_HELD`.
const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;

/// The GUID that MDT passes with an empty name to learn whether the firmware
/// has UEFI variables at all.
const NO_NAMESPACE: &str = "{00000000-0000-0000-0000-000000000000}";
/// `EFI_GLOBAL_VARIABLE`, the namespace of `SecureBoot`.
const GLOBAL_VARIABLE: &str = "{8be4df61-93ca-11d2-aa0d-00e098032b8c}";

/// The reads of Windows that the firmware facts need.
pub trait Firmware {
    /// The answer of `GetFirmwareType`. `None` when it says unknown.
    ///
    /// # Errors
    ///
    /// The error of the call.
    fn firmware_type(&self) -> io::Result<Option<FirmwareType>>;

    /// Enables `SeSystemEnvironmentPrivilege`, which
    /// [`variable`](Self::variable) needs.
    ///
    /// # Errors
    ///
    /// Any error, also when the process does not hold the privilege.
    fn enable_privilege(&self) -> io::Result<()>;

    /// Reads a UEFI variable with `GetFirmwareEnvironmentVariableW`.
    ///
    /// # Errors
    ///
    /// The Win32 error of the call.
    fn variable(&self, name: &str, namespace: &str) -> io::Result<Vec<u8>>;

    /// The `UEFISecureBootEnabled` value of the registry, or `None` when it
    /// is missing.
    ///
    /// # Errors
    ///
    /// Any error from the read, and a value that is not a `REG_DWORD`.
    fn secure_boot_value(&self) -> io::Result<Option<u32>>;
}

/// The firmware type, from `GetFirmwareType` or else from MDT's check.
///
/// The check reads a UEFI variable with an empty name. A BIOS PC gives
/// `ERROR_INVALID_FUNCTION`, and UEFI firmware gives any other error. Without
/// the privilege, a BIOS PC can give `ERROR_PRIVILEGE_NOT_HELD` and look like
/// UEFI, so the type is unknown then.
pub(super) fn firmware_type(
    firmware: &impl Firmware,
    log: &mut dyn FnMut(&str),
) -> Option<FirmwareType> {
    match firmware.firmware_type() {
        Ok(Some(known)) => return Some(known),
        Ok(None) => log(
            "GetFirmwareType does not know the firmware type. The agent checks for UEFI variables.",
        ),
        Err(error) => log(&format!(
            "GetFirmwareType failed: {error}. The agent checks for UEFI variables."
        )),
    }
    if let Err(error) = firmware.enable_privilege() {
        log(&format!(
            "Unknown fact: cannot read the firmware type, because SeSystemEnvironmentPrivilege cannot be enabled: {error}"
        ));
        return None;
    }
    match firmware.variable("", NO_NAMESPACE) {
        Ok(_) => Some(FirmwareType::Uefi),
        Err(error) => match error.raw_os_error() {
            Some(ERROR_INVALID_FUNCTION) => Some(FirmwareType::Bios),
            Some(code) if code != ERROR_PRIVILEGE_NOT_HELD => Some(FirmwareType::Uefi),
            _ => {
                log(&format!(
                    "Unknown fact: cannot read the firmware type with GetFirmwareEnvironmentVariableW: {error}"
                ));
                None
            }
        },
    }
}

/// Whether Secure Boot is on, from the registry or else from the `SecureBoot`
/// UEFI variable. A value other than 0 and 1 counts as a failed read. `None`
/// when both reads fail.
pub(super) fn secure_boot(firmware: &impl Firmware, log: &mut dyn FnMut(&str)) -> Option<bool> {
    let registry = match firmware.secure_boot_value() {
        Ok(Some(0)) => return Some(false),
        Ok(Some(1)) => return Some(true),
        Ok(Some(other)) => format!("holds {other}"),
        Ok(None) => "is missing".to_owned(),
        Err(error) => format!("cannot be read: {error}"),
    };
    log(&format!(
        "The registry value UEFISecureBootEnabled {registry}. The agent reads the SecureBoot UEFI variable."
    ));
    let variable = firmware
        .enable_privilege()
        .map_err(|error| format!("SeSystemEnvironmentPrivilege cannot be enabled: {error}"))
        .and_then(|()| {
            firmware
                .variable("SecureBoot", GLOBAL_VARIABLE)
                .map_err(|error| error.to_string())
        });
    let reason = match variable.as_deref() {
        Ok([0]) => return Some(false),
        Ok([1]) => return Some(true),
        Ok(other) => format!("it holds {other:?}"),
        Err(error) => error.clone(),
    };
    log(&format!(
        "Unknown fact: cannot read the Secure Boot state from the SecureBoot UEFI variable: {reason}"
    ));
    None
}

//! WMI queries for `wmi` conditions, through COM.
//!
//! The agent calls WMI only in the full OS. Base WinPE has no WMI, so there
//! `CoCreateInstance` or `ConnectServer` fails, and the query returns a
//! [`WmiError::Namespace`].

use deployarr_core::evaluate::{ProbeError, WmiError};
use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BSTR, IUnknown, PCWSTR};

use super::{api_error, win32_error};

/// Whether `query` returns at least one row in `namespace`.
///
/// Opening the namespace or setting its security fails with
/// [`WmiError::Namespace`]. Running the query or reading its first row fails
/// with [`WmiError::Query`].
pub(super) fn has_rows(namespace: &str, query: &str) -> Result<bool, WmiError> {
    let namespace = bstr(namespace).map_err(WmiError::Namespace)?;
    let query = bstr(query).map_err(WmiError::Query)?;
    // Each local below drops before `_com`, which a later binding would not.
    let _com = Com::initialize().map_err(WmiError::Namespace)?;
    let services = connect(&namespace).map_err(WmiError::Namespace)?;
    first_row(&services, &query).map_err(WmiError::Query)
}

/// `text` as a `BSTR`.
///
/// # Errors
///
/// `ERROR_INVALID_PARAMETER` when `text` holds a NUL. WMI would read only the
/// text before it.
fn bstr(text: &str) -> Result<BSTR, ProbeError> {
    if text.contains('\0') {
        return Err(win32_error(ERROR_INVALID_PARAMETER));
    }
    Ok(BSTR::from(text))
}

/// COM on the calling thread, for as long as the value lives.
struct Com {
    /// Whether `drop` calls `CoUninitialize`, which balances only a
    /// `CoInitializeEx` call that succeeded.
    uninitialize: bool,
}

impl Com {
    /// Joins the calling thread to the multithreaded apartment.
    ///
    /// A thread that is already in a single-threaded apartment stays there.
    /// `CoInitializeEx` then returns `RPC_E_CHANGED_MODE`, and COM still
    /// works on the thread.
    fn initialize() -> Result<Self, ProbeError> {
        // SAFETY: the call takes no pointers, and `drop` balances it.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self {
                uninitialize: false,
            });
        }
        result.ok().map_err(|error| api_error(&error))?;
        Ok(Self { uninitialize: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: this balances the `CoInitializeEx` call that succeeded
            // in `initialize`, and every COM object of the call has dropped.
            unsafe { CoUninitialize() };
        }
    }
}

/// Connects to `namespace` on this PC, as written, and lets WMI impersonate
/// the agent's user, which WMI needs to read most classes.
fn connect(namespace: &BSTR) -> Result<IWbemServices, ProbeError> {
    // SAFETY: COM is initialized on this thread, and `WbemLocator` names an
    // in-process class that implements `IWbemLocator`.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| api_error(&error))?;
    let none = BSTR::new();
    // SAFETY: every argument is a valid `BSTR` or null, as the method allows.
    let services = unsafe { locator.ConnectServer(namespace, &none, &none, &none, 0, &none, None) }
        .map_err(|error| api_error(&error))?;
    impersonate((&services).into()).map_err(|error| api_error(&error))?;
    Ok(services)
}

/// Sets the security of a WMI proxy to `RPC_C_IMP_LEVEL_IMPERSONATE`, as
/// Microsoft's WMI client examples do.
///
/// COM keeps the security of each interface's proxy apart, so `proxy` must be
/// the interface that later calls use, seen as its `IUnknown` base without a
/// `QueryInterface` call. The proxy that `QueryInterface` returns for
/// `IUnknown` is another proxy, and its security would not apply.
fn impersonate(proxy: &IUnknown) -> windows::core::Result<()> {
    // SAFETY: `proxy` is a live COM object, and the null and default
    // arguments ask COM to pick the principal name and the credentials.
    unsafe {
        CoSetProxyBlanket(
            proxy,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
}

/// Runs `query` in WQL and reads at most one row.
///
/// `WBEM_FLAG_RETURN_IMMEDIATELY` makes `ExecQuery` return before WMI runs
/// the query, so a bad query can fail at `Next` instead. Both are query
/// failures.
fn first_row(services: &IWbemServices, query: &BSTR) -> Result<bool, ProbeError> {
    // SAFETY: both strings are valid `BSTR`s, and no context object is passed.
    let rows: IEnumWbemClassObject = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            query,
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .map_err(|error| api_error(&error))?;
    // The enumerator is a proxy of its own, so it gets the same security.
    // When this fails, `Next` reports the failure that matters.
    let _ = impersonate((&rows).into());
    let mut row: [Option<IWbemClassObject>; 1] = [None];
    let mut returned = 0_u32;
    // SAFETY: `row` holds one slot, and `returned` is a valid place for the
    // count.
    unsafe { rows.Next(WBEM_INFINITE, &mut row, &raw mut returned) }
        .ok()
        .map_err(|error| api_error(&error))?;
    Ok(returned > 0)
}

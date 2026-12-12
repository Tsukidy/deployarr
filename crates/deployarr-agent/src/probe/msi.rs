//! The installed-MSI check for `installed_msi` conditions.
//!
//! Base WinPE has no `msi.dll`, and `cargo xtask agent-imports` rejects a
//! module that base WinPE lacks in the import table and in the delay-load
//! import table. So the agent loads `msi.dll` at run time with
//! `LoadLibraryExW` and finds its functions with `GetProcAddress`. In WinPE
//! the load fails, and the check returns the load's error.
//!
//! MDT checks a ProductCode or an UpgradeCode with `MsiGetProductInfoW` and
//! `MsiEnumRelatedProductsW` (`TsCore!0x1801a8800`). The agent asks:
//!
//! - A ProductCode is installed when `MsiQueryProductStateW` returns
//!   `INSTALLSTATE_DEFAULT`, which Microsoft documents as "The product is
//!   installed for the current user". A product installed for the machine
//!   returns it too, which a Windows CI test checks.
//! - An UpgradeCode is installed when `MsiEnumRelatedProductsW` lists a
//!   product with that UpgradeCode whose state is `INSTALLSTATE_DEFAULT`. The
//!   function lists advertised products as well as installed ones.
//!
//! So a product that is only advertised (`INSTALLSTATE_ADVERTISED`), or
//! installed for a different user (`INSTALLSTATE_ABSENT`), is not installed.

use deployarr_core::condition::MsiProduct;
use deployarr_core::evaluate::ProbeError;
use windows::Win32::Foundation::{
    E_UNEXPECTED, ERROR_BAD_CONFIGURATION, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_ITEMS,
    ERROR_SUCCESS, FreeLibrary, HMODULE,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR, PWSTR, WIN32_ERROR, s, w};

use super::{api_error, last_error, win32_error};

/// `INSTALLSTATE` values that `MsiQueryProductStateW` returns, from `msi.h`.
const INSTALLSTATE_BADCONFIG: i32 = -6;
const INSTALLSTATE_INVALIDARG: i32 = -2;
const INSTALLSTATE_UNKNOWN: i32 = -1;
const INSTALLSTATE_ADVERTISED: i32 = 1;
const INSTALLSTATE_ABSENT: i32 = 2;
const INSTALLSTATE_DEFAULT: i32 = 5;

/// The UTF-16 units of a braced GUID, such as
/// `{12345678-1234-1234-1234-123456789ABC}`, with its terminating NUL.
const GUID_UNITS: usize = 39;

/// `INSTALLSTATE MsiQueryProductStateW(LPCWSTR szProduct)`
type QueryProductState = unsafe extern "system" fn(PCWSTR) -> i32;

/// `UINT MsiEnumRelatedProductsW(LPCWSTR lpUpgradeCode, DWORD dwReserved,
/// DWORD iProductIndex, LPWSTR lpProductBuf)`
type EnumRelatedProducts = unsafe extern "system" fn(PCWSTR, u32, u32, PWSTR) -> u32;

/// Whether `product` is installed.
pub(super) fn installed(product: &MsiProduct) -> Result<bool, ProbeError> {
    let msi = Msi::load()?;
    let code = code_units(product);
    match product {
        MsiProduct::ProductCode(_) => msi.product_installed(&code),
        MsiProduct::UpgradeCode(_) => {
            for index in 0..=u32::MAX {
                let mut product_code = [0_u16; GUID_UNITS];
                // SAFETY: `code` is NUL-terminated, and `product_code` holds
                // the 39 units that the function writes.
                let status = unsafe {
                    (msi.enum_related_products)(
                        PCWSTR(code.as_ptr()),
                        0,
                        index,
                        PWSTR(product_code.as_mut_ptr()),
                    )
                };
                match WIN32_ERROR(status) {
                    ERROR_SUCCESS => {
                        if msi.product_installed(&product_code)? {
                            return Ok(true);
                        }
                    }
                    ERROR_NO_MORE_ITEMS => return Ok(false),
                    error => return Err(win32_error(error)),
                }
            }
            Ok(false)
        }
    }
}

/// The product's ProductCode or UpgradeCode as Windows Installer writes a
/// GUID: upper case, in braces, and NUL-terminated.
fn code_units(product: &MsiProduct) -> [u16; GUID_UNITS] {
    let (MsiProduct::ProductCode(code) | MsiProduct::UpgradeCode(code)) = product;
    let mut text = [0_u8; GUID_UNITS - 1];
    let text = code.braced().encode_upper(&mut text);
    let mut units = [0_u16; GUID_UNITS];
    for (unit, byte) in units.iter_mut().zip(text.bytes()) {
        *unit = u16::from(byte);
    }
    units
}

/// `msi.dll`, loaded at run time, and the two functions that the check
/// calls.
struct Msi {
    query_product_state: QueryProductState,
    enum_related_products: EnumRelatedProducts,
    /// Unloads the module when the functions above die with `self`.
    _module: Module,
}

impl Msi {
    /// Loads `msi.dll` from `System32` only, so no file in the current
    /// folder or on `PATH` can stand in for it.
    fn load() -> Result<Self, ProbeError> {
        // SAFETY: the name is a NUL-terminated literal, and the flags ask for
        // a normal load from `System32`.
        let module = unsafe { LoadLibraryExW(w!("msi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map(Module)
            .map_err(|error| api_error(&error))?;
        let query_product_state = module.proc_address(s!("MsiQueryProductStateW"))?;
        let enum_related_products = module.proc_address(s!("MsiEnumRelatedProductsW"))?;
        // SAFETY: Windows Installer documents both exports with the
        // signatures of these types.
        let (query_product_state, enum_related_products) = unsafe {
            (
                core::mem::transmute::<Export, QueryProductState>(query_product_state),
                core::mem::transmute::<Export, EnumRelatedProducts>(enum_related_products),
            )
        };
        Ok(Self {
            query_product_state,
            enum_related_products,
            _module: module,
        })
    }

    /// Whether the product with this NUL-terminated ProductCode is installed.
    fn product_installed(&self, product_code: &[u16; GUID_UNITS]) -> Result<bool, ProbeError> {
        // SAFETY: `product_code` is NUL-terminated and outlives the call.
        let state = unsafe { (self.query_product_state)(PCWSTR(product_code.as_ptr())) };
        match state {
            INSTALLSTATE_DEFAULT => Ok(true),
            INSTALLSTATE_UNKNOWN | INSTALLSTATE_ADVERTISED | INSTALLSTATE_ABSENT => Ok(false),
            INSTALLSTATE_BADCONFIG => Err(win32_error(ERROR_BAD_CONFIGURATION)),
            INSTALLSTATE_INVALIDARG => Err(win32_error(ERROR_INVALID_PARAMETER)),
            // `MsiQueryProductStateW` documents no other state.
            _ => Err(ProbeError::new(E_UNEXPECTED.0)),
        }
    }
}

/// The type that `GetProcAddress` gives every export.
type Export = unsafe extern "system" fn() -> isize;

/// A module that `LoadLibraryExW` loaded. Dropping it unloads the module.
struct Module(HMODULE);

impl Module {
    /// The address of the export `name`.
    fn proc_address(&self, name: PCSTR) -> Result<Export, ProbeError> {
        // SAFETY: the module is loaded, and `name` is a NUL-terminated
        // literal.
        unsafe { GetProcAddress(self.0, name) }.ok_or_else(last_error)
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module is loaded, and the owner drops it only after
        // the function pointers that came from it. Unloading a module that
        // was only read from cannot lose data, so the result is not needed.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

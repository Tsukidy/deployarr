//! The scan of the present devices with SetupAPI.

use std::io;

use deployarr_core::agent_api::Device;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_PROB, CR_SUCCESS, DIGCF_ALLCLASSES,
    DIGCF_PRESENT, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_COMPATIBLEIDS,
    SPDRP_HARDWAREID, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_NO_MORE_ITEMS,
};
use windows::Win32::System::Registry::REG_MULTI_SZ;
use windows::core::PCWSTR;

use super::windows::multi_sz;
use super::{DeviceStatus, ScannedDevice};

/// The UTF-16 units of the longest device instance ID, `MAX_DEVICE_ID_LEN`,
/// with room for its NUL.
const INSTANCE_ID_UNITS: usize = 201;

/// Every present device of every class, in the order that SetupAPI lists
/// them.
///
/// # Errors
///
/// Any error that stops the scan, also partway. So a failed scan never looks
/// like a PC with no devices, or with only some of them.
pub(super) fn scan() -> io::Result<Vec<ScannedDevice>> {
    // SAFETY: the call takes no class, no enumerator, and no window.
    let set = unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
    }
    .map(DeviceSet)?;
    let mut devices = Vec::new();
    for index in 0.. {
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the set is open, and `info` holds its own size.
        match unsafe { SetupDiEnumDeviceInfo(set.0, index, &raw mut info) } {
            Ok(()) => devices.push(set.device(&info)?),
            Err(error) if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(devices)
}

/// A device information set. Dropping it frees it.
struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: the set is open, and nothing uses it after this. A set that
        // was only read cannot lose data, so the result is not needed.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

impl DeviceSet {
    fn device(&self, info: &SP_DEVINFO_DATA) -> io::Result<ScannedDevice> {
        Ok(ScannedDevice {
            instance_id: self.instance_id(info)?,
            ids: Device {
                hardware_ids: self.ids(info, SPDRP_HARDWAREID)?,
                compatible_ids: self.ids(info, SPDRP_COMPATIBLEIDS)?,
            },
            status: status(info.DevInst),
        })
    }

    fn instance_id(&self, info: &SP_DEVINFO_DATA) -> io::Result<String> {
        let mut units = [0_u16; INSTANCE_ID_UNITS];
        // SAFETY: the set is open, `info` is one of its devices, and the
        // binding passes `units` with its length.
        unsafe { SetupDiGetDeviceInstanceIdW(self.0, info, Some(&mut units), None) }?;
        let len = units.iter().position(|&unit| unit == 0);
        Ok(String::from_utf16_lossy(
            &units[..len.unwrap_or(units.len())],
        ))
    }

    /// The IDs in the list `property` of a device. The list is empty when the
    /// device does not have the property, which gives `ERROR_INVALID_DATA`.
    fn ids(
        &self,
        info: &SP_DEVINFO_DATA,
        property: SETUP_DI_REGISTRY_PROPERTY,
    ) -> io::Result<Vec<String>> {
        let mut data = vec![0_u8; 1024];
        loop {
            let mut data_type = 0;
            let mut size = 0;
            // SAFETY: the set is open, `info` is one of its devices, the
            // binding passes `data` with its length, and the other two are
            // valid places for the results.
            let result = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    self.0,
                    info,
                    property,
                    Some(&raw mut data_type),
                    Some(&mut data),
                    Some(&raw mut size),
                )
            };
            match result {
                Ok(()) if data_type != REG_MULTI_SZ.0 => {
                    return Err(io::Error::other(format!(
                        "a device's list of IDs has the registry type {data_type}"
                    )));
                }
                Ok(()) => {
                    data.truncate(size as usize);
                    let (pairs, _odd_byte) = data.as_chunks::<2>();
                    let units: Vec<u16> = pairs.iter().map(|&p| u16::from_le_bytes(p)).collect();
                    return Ok(multi_sz(&units));
                }
                Err(error) if error.code() == ERROR_INVALID_DATA.to_hresult() => {
                    return Ok(Vec::new());
                }
                // `size` now holds the size that the list needs.
                Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                    data.resize((size as usize).max(data.len() * 2), 0);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// The status of the device with the instance handle `instance`, or the `CR_`
/// code of the failed call.
fn status(instance: u32) -> Result<DeviceStatus, u32> {
    let mut flags = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: `flags` and `problem` are valid places for the results.
    let result = unsafe { CM_Get_DevNode_Status(&raw mut flags, &raw mut problem, instance, 0) };
    if result != CR_SUCCESS {
        return Err(result.0);
    }
    Ok(DeviceStatus {
        flags: flags.0,
        problem: problem.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Windows that runs the test has devices with hardware IDs and with
    /// compatible IDs, and one that has started.
    #[test]
    fn the_scan_lists_the_present_devices() {
        let devices = scan().expect("the scan");
        assert!(devices.iter().all(|device| !device.instance_id.is_empty()));
        assert!(devices.iter().any(|d| !d.ids.hardware_ids.is_empty()));
        assert!(devices.iter().any(|d| !d.ids.compatible_ids.is_empty()));
        // `DN_STARTED`.
        assert!(
            devices
                .iter()
                .any(|d| d.status.is_ok_and(|status| status.flags & 0x8 != 0)),
            "{devices:?}"
        );
    }
}

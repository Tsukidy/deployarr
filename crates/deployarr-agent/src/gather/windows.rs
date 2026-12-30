//! The reads behind [`Readings`].

use std::arch::x86_64::__cpuid;
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;

use deployarr_core::agent_api::FirmwareType;
use deployarr_core::evaluate::{Hive, RegKey, RegValue};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NOT_ALL_ASSIGNED, HANDLE};
use windows::Win32::Security::SE_SYSTEM_ENVIRONMENT_NAME;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    GET_LENGTH_INFORMATION, GUID_DEVINTERFACE_DISK, IOCTL_DISK_GET_LENGTH_INFO,
    IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY,
    StorageDeviceProperty,
};
use windows::Win32::System::SystemInformation::{
    FIRMWARE_TYPE, FirmwareTypeBios, FirmwareTypeUefi, GetFirmwareType,
    GetLogicalProcessorInformationEx, GetPhysicallyInstalledSystemMemory, GetSystemFirmwareTable,
    RSMB, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::WindowsProgramming::GetFirmwareEnvironmentVariableW;
use windows::core::{HSTRING, PCWSTR};

use super::{
    DiskReads, Firmware, Gathered, Leaf, ReadDisk, Readings, StorageDevice, devices, hypervisor,
    tbs,
};
use crate::probe::registry;
use crate::{mac, privilege};

/// Gathers the facts of the PC that the agent runs on. A read that fails
/// leaves its facts unknown, and `log` gets a line with the reason.
pub fn gather(log: &mut dyn FnMut(&str)) -> Gathered {
    read().assemble(log)
}

fn read() -> Readings<WindowsFirmware> {
    Readings {
        smbios: smbios_table(),
        hypervisor: hypervisor(cpuid),
        adapters: mac::adapters(),
        firmware: WindowsFirmware,
        memory_kib: memory_kib(),
        processor_cores: processor_cores(),
        disks: disks(),
        devices: devices::scan(),
        tbs: tbs::tpm_version(),
    }
}

fn cpuid(leaf: u32) -> Leaf {
    let registers = __cpuid(leaf);
    Leaf {
        ebx: registers.ebx,
        ecx: registers.ecx,
        edx: registers.edx,
    }
}

/// The raw SMBIOS table, behind the header that Windows puts before it.
fn smbios_table() -> io::Result<Vec<u8>> {
    let mut table = Vec::new();
    loop {
        // SAFETY: the binding passes the buffer with its length.
        let size = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut table)) } as usize;
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        // A size above the buffer's is the size that the table needs, and
        // the buffer is not written.
        if size <= table.len() {
            table.truncate(size);
            return Ok(table);
        }
        table.resize(size, 0);
    }
}

/// The [`Firmware`] of the PC that the agent runs on.
#[derive(Debug, Clone, Copy)]
struct WindowsFirmware;

impl Firmware for WindowsFirmware {
    fn firmware_type(&self) -> io::Result<Option<FirmwareType>> {
        let mut firmware = FIRMWARE_TYPE::default();
        // SAFETY: `firmware` is a valid place for the result.
        unsafe { GetFirmwareType(&raw mut firmware) }?;
        // The names of the `windows` crate are not upper case, so a `match`
        // on them would warn.
        Ok(if firmware == FirmwareTypeBios {
            Some(FirmwareType::Bios)
        } else if firmware == FirmwareTypeUefi {
            Some(FirmwareType::Uefi)
        } else {
            None
        })
    }

    fn enable_privilege(&self) -> io::Result<()> {
        if privilege::enable(SE_SYSTEM_ENVIRONMENT_NAME)? {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(
                ERROR_NOT_ALL_ASSIGNED.0.cast_signed(),
            ))
        }
    }

    fn variable(&self, name: &str, namespace: &str) -> io::Result<Vec<u8>> {
        let name = HSTRING::from(name);
        let namespace = HSTRING::from(namespace);
        let mut data = vec![0_u8; 64];
        // SAFETY: both strings are NUL-terminated, and `data` holds 64
        // writable bytes. All of them outlive the call.
        let size = unsafe {
            GetFirmwareEnvironmentVariableW(&name, &namespace, Some(data.as_mut_ptr().cast()), 64)
        };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        data.truncate(size as usize);
        Ok(data)
    }

    fn secure_boot_value(&self) -> io::Result<Option<u32>> {
        let key = RegKey::parse(&format!(
            r"{}\SYSTEM\CurrentControlSet\Control\SecureBoot\State",
            Hive::LocalMachine.name()
        ))
        .expect("the key starts with a hive");
        match registry::value(&key, "UEFISecureBootEnabled").map_err(io::Error::other)? {
            Some(RegValue::Dword(value)) => Ok(Some(value)),
            Some(_) => Err(io::Error::other("it is not a REG_DWORD")),
            None => Ok(None),
        }
    }
}

fn memory_kib() -> io::Result<u64> {
    let mut kib = 0;
    // SAFETY: `kib` is a valid place for the result.
    unsafe { GetPhysicallyInstalledSystemMemory(&raw mut kib) }?;
    Ok(kib)
}

/// The number of processor cores in every processor group.
fn processor_cores() -> io::Result<u32> {
    // `u64` units keep the buffer aligned for the structure.
    let mut buffer: Vec<u64> = Vec::new();
    loop {
        let mut size = u32::try_from(buffer.len() * 8).unwrap_or(u32::MAX);
        let first = buffer
            .as_mut_ptr()
            .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        // SAFETY: `first` points to `size` writable bytes, aligned for the
        // structure.
        let result = unsafe {
            GetLogicalProcessorInformationEx(RelationProcessorCore, Some(first), &raw mut size)
        };
        let needed = (size as usize).div_ceil(8);
        match result {
            Ok(()) => {
                buffer.truncate(needed);
                return Ok(count_entries(&buffer));
            }
            // `size` now holds the size that the list needs.
            Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                buffer.resize(needed.max(buffer.len() + 1), 0);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// How many `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` structures `buffer`
/// holds. Each starts with its `Relationship` and its `Size`, which are 32
/// bits each, and its size is a multiple of 8 bytes.
fn count_entries(mut buffer: &[u64]) -> u32 {
    let mut count = 0;
    while let Some(&first) = buffer.first() {
        let units = ((first >> 32) as usize / 8).max(1);
        buffer = buffer.get(units..).unwrap_or_default();
        count += 1;
    }
    count
}

/// Every present disk, also one that Windows holds offline. The list of
/// device interfaces has no CD drive, which has its own interface class.
fn disks() -> io::Result<Vec<ReadDisk>> {
    Ok(disk_paths()?
        .into_iter()
        .map(|path| ReadDisk {
            reads: File::open(&path).map(|disk| DiskReads {
                number: disk_number(&disk),
                device: storage_device(&disk),
                size_bytes: disk_length(&disk),
            }),
            path,
        })
        .collect())
}

/// The path of each present disk's device interface, which opens the disk.
fn disk_paths() -> io::Result<Vec<String>> {
    let class = GUID_DEVINTERFACE_DISK;
    let class = &raw const class;
    loop {
        let mut len = 0;
        // SAFETY: `len` is a valid place for the result, and `class` points
        // to a GUID that outlives the call.
        let result = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &raw mut len,
                class,
                PCWSTR::null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        config_result("CM_Get_Device_Interface_List_SizeW", result)?;
        let mut list = vec![0_u16; len as usize];
        // SAFETY: the binding passes `list` with its length, and `class`
        // points to a GUID that outlives the call.
        let result = unsafe {
            CM_Get_Device_Interface_ListW(
                class,
                PCWSTR::null(),
                &mut list,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        // A disk that arrived between the two calls makes the list longer.
        if result == CR_BUFFER_SMALL {
            continue;
        }
        config_result("CM_Get_Device_Interface_ListW", result)?;
        return Ok(multi_sz(&list));
    }
}

/// The error for a `CR_` code of the configuration manager.
fn config_result(function: &str, result: CONFIGRET) -> io::Result<()> {
    if result == CR_SUCCESS {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{function} returned the CR_ code {:#04x}",
        result.0
    )))
}

/// The strings of a list in which each string ends with a NUL and the last
/// one is followed by an empty one.
pub(super) fn multi_sz(units: &[u16]) -> Vec<String> {
    units
        .split(|&unit| unit == 0)
        .take_while(|text| !text.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// Reads the bus type and the removable flag with
/// `IOCTL_STORAGE_QUERY_PROPERTY`.
fn storage_device(disk: &File) -> io::Result<StorageDevice> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    // The descriptor's text follows its fixed part. A buffer that holds only
    // the fixed part leaves the text out.
    let mut descriptor = STORAGE_DEVICE_DESCRIPTOR::default();
    let returned = io_control(
        disk,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&query),
        &mut descriptor,
    )?;
    if returned < std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawPropertiesLength) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(StorageDevice {
        bus_type: descriptor.BusType.0.cast_unsigned(),
        removable: descriptor.RemovableMedia != 0,
    })
}

/// Reads the disk number, which `diskpart` selects the disk by.
fn disk_number(disk: &File) -> io::Result<u32> {
    let mut number = STORAGE_DEVICE_NUMBER::default();
    let returned = io_control(
        disk,
        IOCTL_STORAGE_GET_DEVICE_NUMBER,
        None::<&()>,
        &mut number,
    )?;
    if returned < size_of::<STORAGE_DEVICE_NUMBER>() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // Windows gives this value to each physical path of a multipath disk.
    if number.DeviceNumber == u32::MAX {
        return Err(io::Error::other("Windows gives the disk no number"));
    }
    Ok(number.DeviceNumber)
}

/// Reads the disk's length in bytes. A card reader with no card gives
/// `ERROR_NOT_READY`.
fn disk_length(disk: &File) -> io::Result<u64> {
    let mut length = GET_LENGTH_INFORMATION::default();
    let returned = io_control(disk, IOCTL_DISK_GET_LENGTH_INFO, None::<&()>, &mut length)?;
    if returned < size_of::<GET_LENGTH_INFORMATION>() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    u64::try_from(length.Length).map_err(io::Error::other)
}

/// Sends `code` to the disk with `input`, and returns how many bytes of
/// `output` it wrote.
fn io_control<I, O: PlainOutput>(
    disk: &File,
    code: u32,
    input: Option<&I>,
    output: &mut O,
) -> io::Result<usize> {
    let mut returned = 0;
    // SAFETY: the handle is open for the call. `input` and `output` are valid
    // for the sizes passed with them, and any bytes are a valid `O`.
    unsafe {
        DeviceIoControl(
            HANDLE(disk.as_raw_handle()),
            code,
            input.map(|input| std::ptr::from_ref(input).cast()),
            input.map_or(0, |_| size_of::<I>() as u32),
            Some(std::ptr::from_mut(output).cast()),
            size_of::<O>() as u32,
            Some(&raw mut returned),
            None,
        )
    }?;
    Ok(returned as usize)
}

/// A structure of integers, for which any bytes are a valid value.
trait PlainOutput {}
impl PlainOutput for STORAGE_DEVICE_DESCRIPTOR {}
impl PlainOutput for GET_LENGTH_INFORMATION {}
impl PlainOutput for STORAGE_DEVICE_NUMBER {}

#[cfg(test)]
mod tests {
    use deployarr_core::agent_api::Facts;
    use deployarr_core::lookup::IdentityKind;
    use deployarr_smbios::Smbios;

    use super::super::firmware;
    use super::*;

    fn gather_with_log() -> (Gathered, Vec<String>) {
        let mut lines = Vec::new();
        let gathered = gather(&mut |line| lines.push(line.to_owned()));
        (gathered, lines)
    }

    /// The Windows that runs the test has an adapter with a MAC address. The
    /// log names each VM signal that reads true, and no other.
    #[test]
    fn the_pc_gives_its_facts() {
        let (gathered, lines) = gather_with_log();
        assert!(
            gathered
                .identity
                .iter()
                .any(|fact| fact.kind == IdentityKind::Mac),
            "{gathered:?}"
        );
        let present = hypervisor(cpuid).is_some();
        let table = smbios_table().expect("GetSystemFirmwareTable");
        let bit = Smbios::parse(&table).expect("parse").virtual_machine;
        assert_eq!(gathered.facts.is_vm, Some(present || bit));
        let names = |signal: &str| lines.iter().any(|line| line.contains(signal));
        assert_eq!(names("CPUID leaf 1"), present, "{lines:?}");
        assert_eq!(names("SMBIOS type 0"), bit, "{lines:?}");
        assert!(gathered.facts.chassis_type.is_some(), "{lines:?}");
        assert!(gathered.facts.hypervisor_vendor.is_some());
    }

    /// CI runs the tests as administrator, so every disk opens.
    #[test]
    fn the_hardware_facts_are_in_range() {
        let (gathered, lines) = gather_with_log();
        let Facts {
            firmware_type,
            secure_boot,
            memory_mib,
            processor_cores,
            adapters,
            disks,
            devices,
            ..
        } = gathered.facts;
        assert!(firmware_type.is_some(), "{lines:?}");
        // A BIOS PC has neither the registry value nor the UEFI variable.
        assert!(
            secure_boot.is_some() || firmware_type == Some(FirmwareType::Bios),
            "{lines:?}"
        );
        assert!(memory_mib.is_some_and(|mib| mib > 0), "{lines:?}");
        assert!(processor_cores.is_some_and(|cores| cores >= 1), "{lines:?}");
        let adapters = adapters.expect("the adapters");
        assert!(
            adapters.iter().any(|adapter| adapter.mac.is_some()
                && adapter.description.as_ref().is_some_and(|d| !d.is_empty())),
            "{adapters:?}"
        );
        let disks = disks.expect("the disks");
        assert!(
            disks.iter().any(|disk| {
                disk.number.is_some()
                    && disk.size_bytes.is_some_and(|size| size > 0)
                    && disk.bus_type.is_some()
                    && disk.removable.is_some()
            }),
            "{disks:?} {lines:?}"
        );
        let devices = devices.expect("the devices");
        assert!(
            devices.iter().any(|device| !device.hardware_ids.is_empty()),
            "{lines:?}"
        );
        // The runner need not have a TPM, but the log always names the source.
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("The TPM version is")),
            "{lines:?}"
        );
    }

    /// The fallback on the real firmware gives the type that
    /// `GetFirmwareType` gives.
    #[test]
    fn the_fallback_agrees_with_get_firmware_type() {
        struct NoFirmwareType;
        impl Firmware for NoFirmwareType {
            fn firmware_type(&self) -> io::Result<Option<FirmwareType>> {
                Ok(None)
            }
            fn enable_privilege(&self) -> io::Result<()> {
                WindowsFirmware.enable_privilege()
            }
            fn variable(&self, name: &str, namespace: &str) -> io::Result<Vec<u8>> {
                WindowsFirmware.variable(name, namespace)
            }
            fn secure_boot_value(&self) -> io::Result<Option<u32>> {
                WindowsFirmware.secure_boot_value()
            }
        }
        let mut lines = Vec::new();
        let fallback = firmware::firmware_type(&NoFirmwareType, &mut |line| {
            lines.push(line.to_owned());
        });
        let expected = WindowsFirmware.firmware_type().expect("GetFirmwareType");
        assert_eq!(fallback, expected, "{lines:?}");
    }

    #[test]
    fn a_disk_that_does_not_open_gives_the_windows_error() {
        let error = File::open(r"\\?\deployarr#no#such#disk").expect_err("no such disk");
        assert!(error.raw_os_error().is_some(), "{error}");
    }

    #[test]
    fn entries_count_by_their_size() {
        assert_eq!(count_entries(&[]), 0);
        let core = 48_u64 << 32;
        assert_eq!(
            count_entries(&[core, 1, 2, 3, 4, 5, core, 1, 2, 3, 4, 5]),
            2
        );
    }

    #[test]
    fn a_list_ends_at_its_empty_string() {
        let list: Vec<u16> = "one\0two\0\0rest\0".encode_utf16().collect();
        assert_eq!(multi_sz(&list), ["one", "two"]);
        assert!(multi_sz(&[0]).is_empty());
    }
}

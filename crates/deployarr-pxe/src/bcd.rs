//! The two BCD stores that the PXE server serves, with the admin's TFTP sizes.
//!
//! `bcdedit` wrote both stores, and a BCD store is a registry hive. See
//! `docs/architecture/pxe.md#bcd` for the elements and for how to build the
//! stores again.

use std::fmt;
use std::ops::{Range, RangeInclusive};

static UEFI: &[u8] = include_bytes!("../bcd/uefi.bcd");
static BIOS: &[u8] = include_bytes!("../bcd/bios.bcd");

/// The ranges that `tools/bcd/New-BcdStores.ps1` accepts too.
const BLOCK_SIZES: RangeInclusive<u16> = 512..=32768;
const WINDOW_SIZES: RangeInclusive<u16> = 1..=32;

/// The identifier of `{ramdiskoptions}`.
const RAMDISK_OPTIONS: &str = "{ae5534e0-a924-466c-b836-758539a3ee3a}";
/// `ramdisktftpblocksize`.
const BLOCK_SIZE_ELEMENT: &str = "35000007";
/// `ramdisktftpwindowsize`.
const WINDOW_SIZE_ELEMENT: &str = "35000008";

/// The template for each firmware type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Template {
    Uefi,
    Bios,
}

impl Template {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Uefi => UEFI,
            Self::Bios => BIOS,
        }
    }
}

/// Why [`store`] returned no store.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreError {
    BlockSize(u16),
    WindowSize(u16),
    /// The template holds no 8-byte value for this element of
    /// `{ramdiskoptions}`.
    Element(&'static str),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlockSize(size) => write!(
                f,
                "the TFTP block size must be from {} to {}, not {size}",
                BLOCK_SIZES.start(),
                BLOCK_SIZES.end()
            ),
            Self::WindowSize(size) => write!(
                f,
                "the TFTP window size must be from {} to {}, not {size}",
                WINDOW_SIZES.start(),
                WINDOW_SIZES.end()
            ),
            Self::Element(element) => write!(
                f,
                "the BCD template holds no 8-byte value for element {element} of {{ramdiskoptions}}"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

/// The bytes of a template with the TFTP block and window size that its boot
/// manager requests. No other byte differs from the template.
pub fn store(template: Template, block_size: u16, window_size: u16) -> Result<Vec<u8>, StoreError> {
    if !BLOCK_SIZES.contains(&block_size) {
        return Err(StoreError::BlockSize(block_size));
    }
    if !WINDOW_SIZES.contains(&window_size) {
        return Err(StoreError::WindowSize(window_size));
    }
    let mut bytes = template.bytes().to_vec();
    set_integer(&mut bytes, BLOCK_SIZE_ELEMENT, block_size)?;
    set_integer(&mut bytes, WINDOW_SIZE_ELEMENT, window_size)?;
    Ok(bytes)
}

/// Writes a value over the data of an integer element of `{ramdiskoptions}`.
fn set_integer(bytes: &mut [u8], element: &'static str, value: u16) -> Result<(), StoreError> {
    let value = u64::from(value).to_le_bytes();
    let data = Hive(bytes)
        .element(RAMDISK_OPTIONS, element)
        .filter(|data| data.len() == value.len())
        .ok_or(StoreError::Element(element))?;
    bytes[data].copy_from_slice(&value);
    Ok(())
}

/// A registry hive file. The methods read as much of the format as the
/// templates use, and return `None` for anything else.
struct Hive<'a>(&'a [u8]);

impl<'a> Hive<'a> {
    /// The file offset of the first hive bin, which cell offsets count from.
    const BINS: usize = 0x1000;

    /// The file range of an element's data.
    fn element(&self, object: &str, element: &str) -> Option<Range<usize>> {
        let mut key = self.root()?;
        for name in ["Objects", object, "Elements", element] {
            key = self.subkey(key, name)?;
        }
        self.value(key, "Element")
    }

    /// The file offset of the root key.
    fn root(&self) -> Option<usize> {
        if self.0.get(..4)? != b"regf" {
            return None;
        }
        self.key(self.u32(0x24)?)
    }

    fn subkey(&self, key: usize, name: &str) -> Option<usize> {
        self.subkeys(key)?
            .into_iter()
            .find_map(|(subkey, offset)| (subkey == name.as_bytes()).then_some(offset))
    }

    /// The name and the file offset of each subkey.
    fn subkeys(&self, key: usize) -> Option<Vec<(&'a [u8], usize)>> {
        if self.u32(key + 0x14)? == 0 {
            return Some(Vec::new());
        }
        let list = self.cell(self.u32(key + 0x1c)?)?.start;
        // `lf` and `lh` lists differ only in the hash that follows each offset.
        if !matches!(self.0.get(list..list + 2)?, b"lf" | b"lh") {
            return None;
        }
        (0..usize::from(self.u16(list + 2)?))
            .map(|index| {
                let subkey = self.key(self.u32(list + 4 + 8 * index)?)?;
                let length = usize::from(self.u16(subkey + 0x48)?);
                let name = subkey + 0x4c;
                Some((self.0.get(name..name + length)?, subkey))
            })
            .collect()
    }

    /// The file range of a value's data.
    fn value(&self, key: usize, name: &str) -> Option<Range<usize>> {
        let list = self.cell(self.u32(key + 0x28)?)?.start;
        for index in 0..self.u32(key + 0x24)? as usize {
            let value = self.cell(self.u32(list + 4 * index)?)?.start;
            if self.0.get(value..value + 2)? != b"vk" {
                return None;
            }
            let length = usize::from(self.u16(value + 2)?);
            if self.0.get(value + 0x14..value + 0x14 + length)? != name.as_bytes() {
                continue;
            }
            let size = self.u32(value + 4)?;
            // The top bit marks up to 4 bytes of data in the value's own
            // offset field. Longer data has its own cell.
            let field = if size >> 31 == 1 {
                value + 8..value + 12
            } else {
                self.cell(self.u32(value + 8)?)?
            };
            let data = field.start..field.start + (size & 0x7fff_ffff) as usize;
            return (data.end <= field.end).then_some(data);
        }
        None
    }

    /// The file offset of the key in the cell at `offset`.
    fn key(&self, offset: u32) -> Option<usize> {
        let key = self.cell(offset)?.start;
        (self.0.get(key..key + 2)? == b"nk").then_some(key)
    }

    /// The file range of an allocated cell's content, after its size field.
    fn cell(&self, offset: u32) -> Option<Range<usize>> {
        let start = Self::BINS + offset as usize;
        // The size counts its own field. It is negative in an allocated cell.
        let size = self.u32(start)?.cast_signed();
        let end = start + size.unsigned_abs() as usize;
        (size <= -4 && end <= self.0.len()).then_some(start + 4..end)
    }

    fn u16(&self, at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(self.0.get(at..at + 2)?.try_into().ok()?))
    }

    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.0.get(at..at + 4)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const TEMPLATES: [Template; 2] = [Template::Uefi, Template::Bios];
    const BOOTMGR: &str = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}";

    fn data<'a>(bytes: &'a [u8], object: &str, element: &str) -> &'a [u8] {
        &bytes[Hive(bytes).element(object, element).unwrap()]
    }

    fn integer(bytes: &[u8], element: &str) -> u64 {
        u64::from_le_bytes(data(bytes, RAMDISK_OPTIONS, element).try_into().unwrap())
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// An object's type, and the data of each of its elements.
    type Object = (Vec<u8>, BTreeMap<String, Vec<u8>>);

    /// Every object, by identifier.
    fn objects(bytes: &[u8]) -> BTreeMap<String, Object> {
        let hive = Hive(bytes);
        let text = |name: &[u8]| String::from_utf8(name.to_vec()).unwrap();
        let objects = hive.subkey(hive.root().unwrap(), "Objects").unwrap();
        hive.subkeys(objects)
            .unwrap()
            .into_iter()
            .map(|(object, key)| {
                let description = hive.subkey(key, "Description").unwrap();
                let kind = bytes[hive.value(description, "Type").unwrap()].to_vec();
                let elements = hive
                    .subkeys(hive.subkey(key, "Elements").unwrap())
                    .unwrap()
                    .into_iter()
                    .map(|(element, key)| {
                        let data = bytes[hive.value(key, "Element").unwrap()].to_vec();
                        (text(element), data)
                    })
                    .collect();
                (text(object), (kind, elements))
            })
            .collect()
    }

    #[test]
    fn the_default_sizes_return_the_template() {
        for template in TEMPLATES {
            assert_eq!(store(template, 1456, 8).unwrap(), template.bytes());
        }
    }

    #[test]
    fn other_sizes_change_only_the_two_data_cells() {
        for template in TEMPLATES {
            let original = template.bytes();
            let cells = [BLOCK_SIZE_ELEMENT, WINDOW_SIZE_ELEMENT]
                .map(|element| Hive(original).element(RAMDISK_OPTIONS, element).unwrap());
            assert_eq!(cells.clone().map(|cell| cell.len()), [8, 8]);
            for (block, window) in [(512, 1), (1456, 32), (4096, 8), (32768, 32)] {
                let bytes = store(template, block, window).unwrap();
                assert_eq!(integer(&bytes, BLOCK_SIZE_ELEMENT), u64::from(block));
                assert_eq!(integer(&bytes, WINDOW_SIZE_ELEMENT), u64::from(window));
                assert_eq!(bytes.len(), original.len());
                for (at, (new, old)) in bytes.iter().zip(original).enumerate() {
                    assert!(
                        new == old || cells.iter().any(|cell| cell.contains(&at)),
                        "{template:?} with {block} and {window} differs at {at}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_size_outside_its_range_is_refused() {
        for template in TEMPLATES {
            for size in [0, 1, 511, 32769, u16::MAX] {
                assert_eq!(store(template, size, 8), Err(StoreError::BlockSize(size)));
            }
            for size in [0, 33, u16::MAX] {
                assert_eq!(
                    store(template, 1456, size),
                    Err(StoreError::WindowSize(size))
                );
            }
        }
        assert_eq!(
            StoreError::BlockSize(511).to_string(),
            "the TFTP block size must be from 512 to 32768, not 511"
        );
        assert_eq!(
            StoreError::WindowSize(33).to_string(),
            "the TFTP window size must be from 1 to 32, not 33"
        );
    }

    /// The elements in `docs/architecture/pxe.md#bcd`. Neither store holds
    /// any other, such as `BootMenuPolicy` (`250000c2`) or `16000074`.
    #[test]
    fn the_templates_hold_the_elements_of_the_design() {
        for (template, loader, winload) in [
            (
                Template::Uefi,
                "{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e01}",
                r"\windows\system32\boot\winload.efi",
            ),
            (
                Template::Bios,
                "{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e02}",
                r"\windows\system32\boot\winload.exe",
            ),
        ] {
            let objects = objects(template.bytes());
            assert_eq!(objects.len(), 3);
            let object = |id: &str, kind: u32, expected: &[(&str, Vec<u8>)]| {
                let (found, elements) = &objects[id];
                assert_eq!(*found, kind.to_le_bytes(), "the type of {id}");
                let names: Vec<_> = elements.keys().map(String::as_str).collect();
                let expected_names: Vec<_> = expected.iter().map(|(name, _)| *name).collect();
                assert_eq!(names, expected_names, "the elements of {id}");
                for (name, value) in expected {
                    assert_eq!(elements[*name], *value, "{template:?} {id} {name}");
                }
            };
            let string = |text: &str| utf16(&format!("{text}\0"));
            let integer = |value: u64| value.to_le_bytes().to_vec();

            object(
                BOOTMGR,
                0x1010_0002,
                &[
                    ("12000004", string("deployarr boot manager")),
                    ("1200004a", string(r"\boot\fonts")),
                    ("23000003", string(loader)),
                    // A list of strings ends with a second NUL.
                    ("24000001", string(&format!("{loader}\0"))),
                    ("25000004", integer(30)),
                ],
            );

            // `ramdisksdidevice` is `boot`, device type 5 in a 0x48-byte
            // device after the 16 bytes of its options object, which are 0.
            let mut boot_device = vec![0; 0x58];
            boot_device[0x10] = 5;
            boot_device[0x18] = 0x48;
            object(
                RAMDISK_OPTIONS,
                0x3000_0000,
                &[
                    ("12000004", string("deployarr WinPE")),
                    ("31000003", boot_device),
                    ("32000004", string(r"\boot\boot.sdi")),
                    (BLOCK_SIZE_ELEMENT, integer(1456)),
                    (WINDOW_SIZE_ELEMENT, integer(8)),
                ],
            );

            // A device element starts with the GUID of its options object.
            let device = data(template.bytes(), loader, "11000001").to_vec();
            let ramdisk_options: [u8; 16] = [
                0xe0, 0x34, 0x55, 0xae, 0x24, 0xa9, 0x6c, 0x46, 0xb8, 0x36, 0x75, 0x85, 0x39, 0xa3,
                0xee, 0x3a,
            ];
            assert!(device.starts_with(&ramdisk_options));
            assert!(device.ends_with(&string(r"\boot\x64\boot.wim")));
            object(
                loader,
                0x1020_0003,
                &[
                    ("11000001", device.clone()),
                    ("12000002", string(winload)),
                    ("12000004", string("deployarr WinPE")),
                    ("21000001", device),
                    ("22000002", string(r"\windows")),
                    ("26000010", vec![1]),
                    ("26000022", vec![1]),
                ],
            );
        }
    }

    #[test]
    fn a_data_cell_of_another_size_is_refused() {
        let mut bytes = UEFI.to_vec();
        let hive = Hive(&bytes);
        let mut key = hive.root().unwrap();
        for name in ["Objects", RAMDISK_OPTIONS, "Elements", BLOCK_SIZE_ELEMENT] {
            key = hive.subkey(key, name).unwrap();
        }
        let list = hive.cell(hive.u32(key + 0x28).unwrap()).unwrap().start;
        let value = hive.cell(hive.u32(list).unwrap()).unwrap().start;
        // 4 is another size than an integer's 8, and 64 is longer than the
        // cell.
        for size in [4, 64] {
            bytes[value + 4] = size;
            let before = bytes.clone();
            assert_eq!(
                set_integer(&mut bytes, BLOCK_SIZE_ELEMENT, 4096),
                Err(StoreError::Element(BLOCK_SIZE_ELEMENT))
            );
            assert_eq!(bytes, before);
        }
    }

    #[test]
    fn a_file_that_is_no_whole_hive_has_no_element() {
        for bytes in [&b""[..], &UEFI[1..], &UEFI[..0x1000], &UEFI[..6000]] {
            assert_eq!(Hive(bytes).element(RAMDISK_OPTIONS, "35000007"), None);
        }
    }
}

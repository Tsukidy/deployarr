//! Reads a PC's identity, chassis, and virtual machine facts from its SMBIOS
//! table.
//!
//! [`Smbios::parse`] takes the bytes that
//! `GetSystemFirmwareTable('RSMB')` returns. The crate does no I/O, so the
//! caller reads the table. The structure types, offsets, and values come from
//! the SMBIOS specification, [DSP0134 3.7.0].
//!
//! Values are what the firmware holds. A placeholder such as
//! `To Be Filled By O.E.M.` is not dropped here.
//!
//! [DSP0134 3.7.0]: https://www.dmtf.org/sites/default/files/standards/documents/DSP0134_3.7.0.pdf

#![forbid(unsafe_code)]

use std::error::Error;
use std::fmt;

use uuid::Uuid;

/// The bytes before the structures in Windows' `RawSMBIOSData`: the calling
/// method, the major and minor version, the DMI revision, and the length of
/// the structures as a little-endian `u32`.
const HEADER_LEN: usize = 8;

/// The facts that deployarr reads from an SMBIOS table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Smbios {
    /// The first type 1 structure.
    pub system: System,
    /// The first type 2 structure.
    pub baseboard: Baseboard,
    /// Every type 3 structure that holds a Type byte, in table order.
    pub chassis: Vec<Chassis>,
    /// Whether the type 0 structure says that the table describes a virtual
    /// machine. A clear bit does not say that the PC is a physical one.
    pub virtual_machine: bool,
}

/// The SMBIOS type 1 structure. A value that the table does not hold is
/// `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct System {
    pub serial: Option<String>,
    /// Firmware sets it to all `0` or all `F` digits when the PC has no UUID.
    pub uuid: Option<Uuid>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub sku: Option<String>,
}

/// The SMBIOS type 2 structure. A value that the table does not hold is
/// `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Baseboard {
    pub serial: Option<String>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

/// One SMBIOS type 3 structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chassis {
    pub serial: Option<String>,
    /// The chassis type without the lock bit, such as 3 for a desktop.
    pub chassis_type: u8,
}

/// The form factor flags. More than one can be true.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormFactor {
    pub laptop: bool,
    pub desktop: bool,
    pub server: bool,
}

/// The bytes are too short to hold the header that Windows puts before the
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingHeader {
    /// How many bytes there were.
    pub len: usize,
}

impl fmt::Display for MissingHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the SMBIOS data has {} bytes, and its header alone needs {HEADER_LEN}",
            self.len
        )
    }
}

impl Error for MissingHeader {}

impl Smbios {
    /// Reads the bytes that `GetSystemFirmwareTable('RSMB')` returns.
    ///
    /// The structures end at the end marker, at the end of the bytes, or at
    /// the first structure that is broken or runs past the end. The facts of
    /// the structures before that point are kept.
    ///
    /// # Errors
    ///
    /// [`MissingHeader`] when `data` is shorter than the header.
    pub fn parse(data: &[u8]) -> Result<Self, MissingHeader> {
        let Some((header, table)) = data.split_first_chunk::<HEADER_LEN>() else {
            return Err(MissingHeader { len: data.len() });
        };
        let [_, _, _, _, length @ ..] = *header;
        let length = usize::try_from(u32::from_le_bytes(length)).unwrap_or(usize::MAX);
        let mut rest = &table[..table.len().min(length)];

        let mut bios = None;
        let mut system = None;
        let mut baseboard = None;
        let mut chassis = Vec::new();
        while let Some((structure, after)) = Structure::split_from(rest) {
            match structure.kind() {
                0 => bios = bios.or(Some(structure)),
                1 => system = system.or(Some(structure)),
                2 => baseboard = baseboard.or(Some(structure)),
                3 => chassis.extend(Chassis::read(&structure)),
                127 => break,
                _ => {}
            }
            rest = after;
        }

        Ok(Self {
            system: system.map(|s| System::read(&s)).unwrap_or_default(),
            baseboard: baseboard.map(|s| Baseboard::read(&s)).unwrap_or_default(),
            chassis,
            // Bit 4 of BIOS Characteristics Extension Byte 2.
            virtual_machine: bios
                .and_then(|s| s.byte(0x13))
                .is_some_and(|byte| byte & 0x10 != 0),
        })
    }

    /// The type of the first chassis that is not a docking station or a
    /// peripheral chassis.
    pub fn chassis_type(&self) -> Option<u8> {
        self.pc_chassis_types().next()
    }

    /// The flags that the chassis types set, by MDT's lists. A docking
    /// station and a peripheral chassis set none.
    pub fn form_factor(&self) -> FormFactor {
        let mut flags = FormFactor::default();
        for chassis_type in self.pc_chassis_types() {
            match chassis_type {
                8..=11 | 14 | 18 | 30..=32 => flags.laptop = true,
                3..=7 | 13 | 15 | 16 | 35 | 36 => flags.desktop = true,
                23 | 28 => flags.server = true,
                _ => {}
            }
        }
        flags
    }

    /// Each chassis type except 12 (Docking Station) and 21 (Peripheral
    /// Chassis).
    fn pc_chassis_types(&self) -> impl Iterator<Item = u8> {
        self.chassis
            .iter()
            .map(|chassis| chassis.chassis_type)
            .filter(|chassis_type| !matches!(chassis_type, 12 | 21))
    }
}

impl System {
    fn read(structure: &Structure<'_>) -> Self {
        Self {
            serial: structure.string(0x07),
            // The first three fields are little-endian (DSP0134 3.7.0,
            // 7.2.1).
            uuid: structure
                .formatted
                .get(0x08..0x18)
                .and_then(|bytes| bytes.try_into().ok())
                .map(Uuid::from_bytes_le),
            manufacturer: structure.string(0x04),
            product: structure.string(0x05),
            sku: structure.string(0x19),
        }
    }
}

impl Baseboard {
    fn read(structure: &Structure<'_>) -> Self {
        Self {
            serial: structure.string(0x07),
            manufacturer: structure.string(0x04),
            product: structure.string(0x05),
        }
    }
}

impl Chassis {
    /// `None` when the structure is too short to hold the Type byte.
    fn read(structure: &Structure<'_>) -> Option<Self> {
        Some(Self {
            serial: structure.string(0x07),
            // Bit 7 flags a chassis lock.
            chassis_type: structure.byte(0x05)? & 0x7F,
        })
    }
}

/// One structure of the table.
struct Structure<'a> {
    /// The formatted area, which starts with the 4-byte structure header.
    formatted: &'a [u8],
    /// The strings, each ended by a NUL byte except the last.
    strings: &'a [u8],
}

impl<'a> Structure<'a> {
    /// Splits the first structure off `table`. `None` when `table` holds no
    /// whole structure.
    fn split_from(table: &'a [u8]) -> Option<(Self, &'a [u8])> {
        let length = usize::from(*table.get(1)?);
        if length < 4 {
            return None;
        }
        let (formatted, rest) = table.split_at_checked(length)?;
        // Two NUL bytes end the string set, also when it has no string.
        let end = rest.windows(2).position(|pair| pair == [0, 0])?;
        let structure = Self {
            formatted,
            strings: &rest[..end],
        };
        Some((structure, &rest[end + 2..]))
    }

    fn kind(&self) -> u8 {
        self.formatted[0]
    }

    /// The byte at `offset`, or `None` when the structure is too short.
    fn byte(&self, offset: usize) -> Option<u8> {
        self.formatted.get(offset).copied()
    }

    /// The string whose 1-based index is at `offset`.
    ///
    /// `None` for index 0, which means no string, and for an index past the
    /// string set. A string that is not UTF-8 also gives `None`. Replacing
    /// its bad bytes could give two PCs with different serials the same text.
    fn string(&self, offset: usize) -> Option<String> {
        let index = usize::from(self.byte(offset)?).checked_sub(1)?;
        let bytes = self.strings.split(|&byte| byte == 0).nth(index)?;
        let text = str::from_utf8(bytes).ok()?;
        (!text.is_empty()).then(|| text.to_owned())
    }
}

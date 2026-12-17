//! A minimal 64-bit PE file for the tests.

/// The RVA of the file's one section.
pub const SECTION_RVA: u32 = 0x1000;

/// A 64-bit PE file with one section, named `name`, that holds `section`.
/// Each `(index, offset, size)` in `dirs` sets the data directory at `index`
/// to `size` bytes at `offset` in the section.
pub fn pe64(name: &[u8], section: &[u8], dirs: &[(usize, usize, usize)]) -> Vec<u8> {
    const SECTION_OFFSET: usize = 0x200;
    let mut pe = vec![0u8; SECTION_OFFSET];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    pe[0x40..0x44].copy_from_slice(b"PE\0\0");
    let coff = 0x44;
    pe[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
    pe[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
    let opt = coff + 20;
    pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
    pe[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes());
    pe[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes());
    pe[opt + 56..opt + 60].copy_from_slice(&0x3000u32.to_le_bytes());
    pe[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes());
    pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    let table = opt + 112;
    for &(index, offset, size) in dirs {
        let at = table + index * 8;
        pe[at..at + 4].copy_from_slice(&(SECTION_RVA + offset as u32).to_le_bytes());
        pe[at + 4..at + 8].copy_from_slice(&(size as u32).to_le_bytes());
    }
    let header = opt + 240;
    pe[header..header + name.len()].copy_from_slice(name);
    pe[header + 8..header + 12].copy_from_slice(&(section.len() as u32).to_le_bytes());
    pe[header + 12..header + 16].copy_from_slice(&SECTION_RVA.to_le_bytes());
    pe[header + 16..header + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
    pe[header + 20..header + 24].copy_from_slice(&(SECTION_OFFSET as u32).to_le_bytes());
    pe.extend_from_slice(section);
    pe
}

//! `cargo xtask agent-manifest`: checks that an executable embeds an
//! application manifest that declares Windows 10 in `supportedOS`.
//! `docs/architecture/agent.md` gives the rule.

use std::path::Path;

use object::LittleEndian as LE;
use object::pe::RT_MANIFEST;
use object::read::pe::{PeFile64, ResourceDirectoryEntryData, ResourceDirectoryTable};

/// The `supportedOS` ID of Windows 10 and Windows 11.
pub const WINDOWS_10: &str = "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}";

/// The resource ID of the manifest that Windows reads for an executable,
/// `CREATEPROCESS_MANIFEST_RESOURCE_ID` in `winuser.h`.
const MANIFEST_ID: u16 = 1;

/// The entry with the integer ID `id` in a resource table.
fn entry<'data>(
    data: object::read::pe::ResourceDirectory<'data>,
    table: &ResourceDirectoryTable<'data>,
    id: u16,
) -> Result<Option<ResourceDirectoryEntryData<'data>>, String> {
    let read_err = |e: object::Error| format!("cannot read the resource table: {e}");
    for e in table.entries {
        if e.name_or_id().id() == Some(id) {
            return e.data(data).map(Some).map_err(read_err);
        }
    }
    Ok(None)
}

/// The bytes of the executable's manifest resource, `RT_MANIFEST` with ID 1,
/// in its first language. `None` when the file has no such resource.
pub fn read_manifest(data: &[u8]) -> Result<Option<&[u8]>, String> {
    let pe = PeFile64::parse(data).map_err(|e| format!("not a 64-bit PE file: {e}"))?;
    let read_err = |e: object::Error| format!("cannot read the resource table: {e}");
    let sections = pe.section_table();
    let Some(resources) = pe
        .data_directories()
        .resource_directory(data, &sections)
        .map_err(read_err)?
    else {
        return Ok(None);
    };
    let root = resources.root().map_err(read_err)?;
    let Some(ResourceDirectoryEntryData::Table(types)) = entry(resources, &root, RT_MANIFEST)?
    else {
        return Ok(None);
    };
    let Some(ResourceDirectoryEntryData::Table(languages)) = entry(resources, &types, MANIFEST_ID)?
    else {
        return Ok(None);
    };
    let Some(first) = languages.entries.first() else {
        return Ok(None);
    };
    let ResourceDirectoryEntryData::Data(found) = first.data(resources).map_err(read_err)? else {
        return Err("the manifest resource is a table, not data".to_owned());
    };
    let bytes = sections
        .pe_data_at(data, found.offset_to_data.get(LE))
        .and_then(|bytes| bytes.get(..found.size.get(LE) as usize))
        .ok_or("the manifest resource points outside the file's sections")?;
    Ok(Some(bytes))
}

/// The `Id` of each `supportedOS` element in a manifest, lower-cased. An
/// element name may carry a namespace prefix, and an attribute value may use
/// either quote.
pub fn supported_os_ids(manifest: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for tag in manifest.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or_default();
        let (name, attributes) = tag
            .split_once(|c: char| c.is_ascii_whitespace())
            .unwrap_or((tag, ""));
        let local = name.rsplit_once(':').map_or(name, |(_, local)| local);
        if local != "supportedOS" {
            continue;
        }
        let mut rest = attributes;
        while let Some((key, after)) = rest.split_once('=') {
            let after = after.trim_start();
            let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                break;
            };
            let Some((value, tail)) = after[1..].split_once(quote) else {
                break;
            };
            if key.trim() == "Id" {
                ids.push(value.trim().to_ascii_lowercase());
            }
            rest = tail;
        }
    }
    ids
}

/// The check's output: a summary line when the manifest declares Windows 10,
/// and otherwise an error that says what is missing.
pub fn report(path: &Path, data: &[u8]) -> Result<String, String> {
    let Some(manifest) = read_manifest(data)? else {
        return Err(format!(
            "{} has no manifest resource (RT_MANIFEST with ID 1)",
            path.display()
        ));
    };
    let manifest = std::str::from_utf8(manifest)
        .map_err(|e| format!("{}: the manifest is not UTF-8: {e}", path.display()))?;
    let manifest = manifest.trim_start_matches('\u{feff}');
    if supported_os_ids(manifest).iter().any(|id| id == WINDOWS_10) {
        return Ok(format!(
            "{}: the manifest declares Windows 10 in supportedOS",
            path.display()
        ));
    }
    Err(format!(
        "{}: the manifest declares no supportedOS with the Windows 10 ID {WINDOWS_10}:\n{manifest}",
        path.display()
    ))
}

pub fn run(path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    println!("{}", report(path, &data)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_pe::{SECTION_RVA, pe64};

    /// The manifest that the agent's build script embeds.
    const AGENT_MANIFEST: &str =
        include_str!("../../crates/deployarr-agent/deployarr-agent.manifest");

    /// One resource table with one entry, which points at `target`. A
    /// table's entry sets the high bit of its offset.
    fn table(id: u16, target: usize, is_table: bool) -> Vec<u8> {
        let mut out = vec![0u8; 16];
        out[14..16].copy_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&u32::from(id).to_le_bytes());
        let flag = if is_table { 0x8000_0000 } else { 0 };
        out.extend_from_slice(&(target as u32 | flag).to_le_bytes());
        out
    }

    /// A PE file whose `.rsrc` section holds `bytes` as the resource with
    /// type `kind` and ID `id`, in language US English.
    fn pe_with_resource(kind: u16, id: u16, bytes: &[u8]) -> Vec<u8> {
        let mut section = Vec::new();
        section.extend(table(kind, 24, true));
        section.extend(table(id, 48, true));
        section.extend(table(0x0409, 72, false));
        let data_at = 88;
        section.extend_from_slice(&(SECTION_RVA + data_at).to_le_bytes());
        section.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        section.extend_from_slice(&[0u8; 8]);
        assert_eq!(section.len(), data_at as usize);
        section.extend_from_slice(bytes);
        let len = section.len();
        pe64(b".rsrc", &section, &[(2, 0, len)])
    }

    fn manifest_with(ids: &[&str]) -> String {
        let entries: String = ids
            .iter()
            .map(|id| format!("<supportedOS Id=\"{id}\"/>"))
            .collect();
        format!(
            "<assembly><compatibility><application>{entries}</application></compatibility></assembly>"
        )
    }

    #[test]
    fn accepts_the_agent_manifest() {
        let pe = pe_with_resource(RT_MANIFEST, 1, AGENT_MANIFEST.as_bytes());
        assert_eq!(read_manifest(&pe).unwrap(), Some(AGENT_MANIFEST.as_bytes()));
        report(Path::new("agent.exe"), &pe).unwrap();
    }

    #[test]
    fn accepts_a_manifest_with_a_bom_and_other_ids() {
        let text = format!(
            "\u{feff}{}",
            manifest_with(&[
                "{1f676c76-80e1-4239-95bb-83d0f6d0da78}",
                "{8E0F7A12-BFB3-4FE8-B9A5-48FD50A15A9A}"
            ])
        );
        let pe = pe_with_resource(RT_MANIFEST, 1, text.as_bytes());
        report(Path::new("agent.exe"), &pe).unwrap();
    }

    #[test]
    fn rejects_a_manifest_without_windows_10() {
        // Windows 8.1 only.
        let text = manifest_with(&["{1f676c76-80e1-4239-95bb-83d0f6d0da78}"]);
        let pe = pe_with_resource(RT_MANIFEST, 1, text.as_bytes());
        let error = report(Path::new("agent.exe"), &pe).unwrap_err();
        assert!(error.contains(WINDOWS_10), "{error}");
    }

    #[test]
    fn rejects_a_file_without_a_manifest() {
        let no_resources = pe64(b".text", &[0u8; 16], &[]);
        assert_eq!(read_manifest(&no_resources).unwrap(), None);
        assert!(report(Path::new("agent.exe"), &no_resources).is_err());
        // A manifest with ID 2 is a DLL's, which Windows does not read for
        // an executable.
        let wrong_id = pe_with_resource(RT_MANIFEST, 2, AGENT_MANIFEST.as_bytes());
        assert_eq!(read_manifest(&wrong_id).unwrap(), None);
        // A version resource is not a manifest.
        let wrong_type = pe_with_resource(16, 1, AGENT_MANIFEST.as_bytes());
        assert_eq!(read_manifest(&wrong_type).unwrap(), None);
    }

    #[test]
    fn reads_ids_with_a_prefix_and_either_quote() {
        let text = "<c:supportedOS a = 'x' Id = '{ABC}' /><supportedOSX Id=\"{no}\"/>\
                    <supportedOS\n Id=\"{def}\"></supportedOS>";
        assert_eq!(supported_os_ids(text), ["{abc}", "{def}"]);
    }
}

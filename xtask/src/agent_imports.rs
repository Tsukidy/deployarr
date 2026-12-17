use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use object::LittleEndian as LE;
use object::read::pe::PeFile64;

/// Builds a `(label, file, text)` entry for a list file under `docs/research/`.
macro_rules! research_list {
    ($label:literal, $file:literal) => {
        (
            $label,
            $file,
            include_str!(concat!("../../docs/research/", $file)),
        )
    };
}

/// The lists the check reads, base WinPE's first. The Agent page,
/// `docs/architecture/agent.md`, describes them.
const LISTS: [(&str, &str, &str); 3] = [
    research_list!("base WinPE", "winpe-10.1.26100.9457-x64-dlls.txt"),
    research_list!(
        "Windows 10 build 10240",
        "windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt"
    ),
    research_list!(
        "Windows Server 2016 build 14393",
        "windows-server-2016-eval-14393-refresh-x64-dlls.txt"
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Import,
    DelayLoad,
}

impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Table::Import => "import table",
            Table::DelayLoad => "delay-load import table",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedModule {
    pub name: String,
    pub table: Table,
}

pub struct AllowList {
    exact: HashSet<String>,
    api_set_prefixes: HashSet<String>,
}

fn is_api_set(lowered: &str) -> bool {
    lowered.starts_with("api-") || lowered.starts_with("ext-")
}

fn api_set_prefix(lowered: &str) -> &str {
    lowered
        .rsplit_once('-')
        .map_or(lowered, |(prefix, _)| prefix)
}

impl AllowList {
    pub fn parse(text: &str) -> Self {
        let mut exact = HashSet::new();
        let mut api_set_prefixes = HashSet::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let lowered = line.to_ascii_lowercase();
            if is_api_set(&lowered) {
                api_set_prefixes.insert(api_set_prefix(&lowered).to_owned());
            }
            exact.insert(lowered);
        }
        Self {
            exact,
            api_set_prefixes,
        }
    }

    /// Base WinPE's list.
    #[cfg(test)]
    pub fn bundled() -> Self {
        Self::parse(LISTS[0].2)
    }

    pub fn accepts(&self, import: &str) -> bool {
        let lowered = import.to_ascii_lowercase();
        if is_api_set(&lowered) {
            self.api_set_prefixes.contains(api_set_prefix(&lowered))
        } else {
            self.exact.contains(&lowered)
        }
    }
}

/// The imports that one list lacks.
#[cfg(test)]
pub fn rejected<'a>(list: &AllowList, imports: &'a [ImportedModule]) -> Vec<&'a ImportedModule> {
    imports.iter().filter(|i| !list.accepts(&i.name)).collect()
}

/// An allow list with the name and file that the check's output gives it.
pub struct NamedList {
    pub label: &'static str,
    pub file: &'static str,
    pub list: AllowList,
}

/// Base WinPE's list and the full-OS lists of the oldest supported releases.
pub fn bundled_lists() -> Vec<NamedList> {
    LISTS
        .iter()
        .map(|&(label, file, text)| NamedList {
            label,
            file,
            list: AllowList::parse(text),
        })
        .collect()
}

/// An import that one or more lists lack, with the labels of those lists.
#[derive(Debug, PartialEq, Eq)]
pub struct Rejection<'a> {
    pub import: &'a ImportedModule,
    pub lacking: Vec<&'static str>,
}

pub fn rejections<'a>(lists: &[NamedList], imports: &'a [ImportedModule]) -> Vec<Rejection<'a>> {
    imports
        .iter()
        .filter_map(|import| {
            let lacking: Vec<_> = lists
                .iter()
                .filter(|l| !l.list.accepts(&import.name))
                .map(|l| l.label)
                .collect();
            (!lacking.is_empty()).then_some(Rejection { import, lacking })
        })
        .collect()
}

fn join_labels(labels: &[&str]) -> String {
    match labels {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// The check's output: a summary line when every list accepts every import,
/// and otherwise an error that names each rejected module, its table, and the
/// lists that lack it.
pub fn report(
    path: &Path,
    lists: &[NamedList],
    imports: &[ImportedModule],
) -> Result<String, String> {
    let bad = rejections(lists, imports);
    if bad.is_empty() {
        let labels: Vec<_> = lists.iter().map(|l| l.label).collect();
        return Ok(format!(
            "{}: all {} imported modules are in {}",
            path.display(),
            imports.len(),
            join_labels(&labels)
        ));
    }
    let mut msg = format!(
        "{} imports {} module(s) that a list lacks:",
        path.display(),
        bad.len()
    );
    for r in bad {
        msg.push_str(&format!(
            "\n  {:?} in the {} is missing from {}",
            r.import.name,
            r.import.table,
            join_labels(&r.lacking)
        ));
    }
    msg.push_str("\nThe lists are:");
    for l in lists {
        msg.push_str(&format!("\n  {}: docs/research/{}", l.label, l.file));
    }
    Err(msg)
}

pub fn read_imports(data: &[u8]) -> Result<Vec<ImportedModule>, String> {
    let pe = PeFile64::parse(data).map_err(|e| format!("not a 64-bit PE file: {e}"))?;
    let mut out = Vec::new();
    let read_err = |what: &str, e: object::Error| format!("cannot read the {what}: {e}");
    if let Some(table) = pe.import_table().map_err(|e| read_err("import table", e))? {
        let mut descriptors = table
            .descriptors()
            .map_err(|e| read_err("import table", e))?;
        while let Some(d) = descriptors
            .next()
            .map_err(|e| read_err("import table", e))?
        {
            let name = table
                .name(d.name.get(LE))
                .map_err(|e| read_err("import table", e))?;
            out.push(ImportedModule {
                name: String::from_utf8_lossy(name).into_owned(),
                table: Table::Import,
            });
        }
    }
    if let Some(table) = pe
        .delay_load_import_table()
        .map_err(|e| read_err("delay-load import table", e))?
    {
        let mut descriptors = table
            .descriptors()
            .map_err(|e| read_err("delay-load import table", e))?;
        while let Some(d) = descriptors
            .next()
            .map_err(|e| read_err("delay-load import table", e))?
        {
            let name = table
                .name(d.dll_name_rva.get(LE))
                .map_err(|e| read_err("delay-load import table", e))?;
            out.push(ImportedModule {
                name: String::from_utf8_lossy(name).into_owned(),
                table: Table::DelayLoad,
            });
        }
    }
    Ok(out)
}

pub fn run(path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let imports = read_imports(&data)?;
    println!("{}", report(path, &bundled_lists(), &imports)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> AllowList {
        AllowList::parse(
            "kernel32.dll\napi-ms-win-core-synch-l1-2-1.dll\next-ms-win-ntuser-window-l1-1-4.dll\n",
        )
    }

    #[test]
    fn matching_rule() {
        let cases = [
            ("kernel32.dll", true, "plain module hit"),
            ("KERNEL32.DLL", true, "case folding of a plain module"),
            ("comctl32.dll", false, "plain module miss"),
            ("kernel32", false, "plain module needs the exact name"),
            (
                "api-ms-win-core-synch-l1-2-1.dll",
                true,
                "api set, same number",
            ),
            (
                "api-ms-win-core-synch-l1-2-0.dll",
                true,
                "api set, lower last number",
            ),
            (
                "API-MS-Win-Core-Synch-L1-2-0.DLL",
                true,
                "api set, case folding",
            ),
            (
                "api-ms-win-core-synch-l1-1-0.dll",
                false,
                "api set, different version stem",
            ),
            ("api-ms-win-core-nothere-l1-1-0.dll", false, "api set miss"),
            (
                "ext-ms-win-ntuser-window-l1-1-0.dll",
                true,
                "ext set resolves through its prefix",
            ),
            (
                "ext-ms-win-ntuser-window-l1-1-4.dll",
                true,
                "ext set, same number",
            ),
            ("ext-ms-win-other-l1-1-0.dll", false, "ext set miss"),
        ];
        let list = list();
        for (name, want, why) in cases {
            assert_eq!(list.accepts(name), want, "{name}: {why}");
        }
    }

    #[test]
    fn bundled_list_has_the_documented_entries() {
        let list = AllowList::bundled();
        assert!(list.accepts("kernel32.dll"));
        assert!(list.accepts("api-ms-win-core-synch-l1-2-0.dll"));
        assert!(!list.accepts("comctl32.dll"));
    }

    #[test]
    fn rejected_reports_name_and_table() {
        let imports = vec![
            ImportedModule {
                name: "kernel32.dll".into(),
                table: Table::Import,
            },
            ImportedModule {
                name: "comctl32.dll".into(),
                table: Table::DelayLoad,
            },
        ];
        let bad = rejected(&list(), &imports);
        assert_eq!(bad, vec![&imports[1]]);
    }

    fn minimal_pe(imports: &[&str], delay_loads: &[&str]) -> Vec<u8> {
        const SECTION_RVA: u32 = 0x1000;
        const SECTION_OFFSET: usize = 0x200;
        let import_len = (imports.len() + 1) * 20;
        let delay_len = (delay_loads.len() + 1) * 32;
        let mut section = vec![0u8; import_len + delay_len];
        let mut names = Vec::new();
        let mut name_rva = |name: &str| {
            let rva = SECTION_RVA + (import_len + delay_len + names.len()) as u32;
            names.extend_from_slice(name.as_bytes());
            names.push(0);
            rva
        };
        for (i, name) in imports.iter().enumerate() {
            let rva = name_rva(name);
            section[i * 20 + 12..i * 20 + 16].copy_from_slice(&rva.to_le_bytes());
        }
        for (i, name) in delay_loads.iter().enumerate() {
            let rva = name_rva(name);
            let at = import_len + i * 32;
            section[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
            section[at + 4..at + 8].copy_from_slice(&rva.to_le_bytes());
        }
        section.extend_from_slice(&names);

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
        let dirs = opt + 112;
        let mut dir = |index: usize, rva: u32, size: usize| {
            let at = dirs + index * 8;
            pe[at..at + 4].copy_from_slice(&rva.to_le_bytes());
            pe[at + 4..at + 8].copy_from_slice(&(size as u32).to_le_bytes());
        };
        dir(1, SECTION_RVA, import_len);
        dir(13, SECTION_RVA + import_len as u32, delay_len);
        let header = opt + 240;
        pe[header..header + 6].copy_from_slice(b".idata");
        pe[header + 8..header + 12].copy_from_slice(&(section.len() as u32).to_le_bytes());
        pe[header + 12..header + 16].copy_from_slice(&SECTION_RVA.to_le_bytes());
        pe[header + 16..header + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
        pe[header + 20..header + 24].copy_from_slice(&(SECTION_OFFSET as u32).to_le_bytes());
        pe.extend_from_slice(&section);
        pe
    }

    #[test]
    fn reads_both_tables_in_a_pe_file() {
        let pe = minimal_pe(
            &["KERNEL32.dll", "comctl32.dll"],
            &["bcrypt.dll", "tbs.dll"],
        );
        let imports = read_imports(&pe).unwrap();
        let got: Vec<_> = imports.iter().map(|i| (i.name.as_str(), i.table)).collect();
        assert_eq!(
            got,
            [
                ("KERNEL32.dll", Table::Import),
                ("comctl32.dll", Table::Import),
                ("bcrypt.dll", Table::DelayLoad),
                ("tbs.dll", Table::DelayLoad),
            ]
        );
        let bad: Vec<_> = rejected(&AllowList::bundled(), &imports)
            .iter()
            .map(|i| (i.name.as_str(), i.table))
            .collect();
        assert_eq!(
            bad,
            [
                ("comctl32.dll", Table::Import),
                ("tbs.dll", Table::DelayLoad)
            ]
        );
    }

    #[test]
    fn non_pe_input_is_an_error() {
        assert!(read_imports(b"not a pe").is_err());
    }

    fn import(name: &str, table: Table) -> ImportedModule {
        ImportedModule {
            name: name.into(),
            table,
        }
    }

    #[test]
    fn bundled_lists_are_base_winpe_then_the_full_os_lists() {
        let labels: Vec<_> = bundled_lists().iter().map(|l| l.label).collect();
        assert_eq!(
            labels,
            [
                "base WinPE",
                "Windows 10 build 10240",
                "Windows Server 2016 build 14393"
            ]
        );
    }

    #[test]
    fn full_os_lists_reject_names_that_base_winpe_has() {
        let imports = vec![
            import("kernel32.dll", Table::Import),
            import("api-ms-win-core-synch-l1-2-0.dll", Table::Import),
            import("win32u.dll", Table::Import),
            import("fveapi.dll", Table::DelayLoad),
            import("cimfs.dll", Table::Import),
        ];
        let winpe = AllowList::bundled();
        for i in &imports {
            assert!(winpe.accepts(&i.name), "base WinPE has {}", i.name);
        }
        let lists = bundled_lists();
        let got: Vec<_> = rejections(&lists, &imports)
            .into_iter()
            .map(|r| (r.import.name.as_str(), r.lacking))
            .collect();
        assert_eq!(
            got,
            [
                ("win32u.dll", vec!["Windows 10 build 10240"]),
                ("fveapi.dll", vec!["Windows Server 2016 build 14393"]),
                (
                    "cimfs.dll",
                    vec!["Windows 10 build 10240", "Windows Server 2016 build 14393"]
                ),
            ]
        );
    }

    #[test]
    fn report_names_each_module_its_table_and_the_lists_that_lack_it() {
        let named = |label, text| NamedList {
            label,
            file: "test.txt",
            list: AllowList::parse(text),
        };
        let lists = [
            named("one", "a.dll\nb.dll\n"),
            named("two", "a.dll\n"),
            named("three", "a.dll\n"),
        ];
        let path = Path::new("agent.exe");
        let ok = [import("A.dll", Table::Import)];
        assert_eq!(
            report(path, &lists, &ok).unwrap(),
            "agent.exe: all 1 imported modules are in one, two, and three"
        );
        let bad = [
            import("a.dll", Table::Import),
            import("b.dll", Table::DelayLoad),
            import("c.dll", Table::Import),
        ];
        assert_eq!(
            report(path, &lists, &bad).unwrap_err(),
            "agent.exe imports 2 module(s) that a list lacks:\n  \
             \"b.dll\" in the delay-load import table is missing from two and three\n  \
             \"c.dll\" in the import table is missing from one, two, and three\n\
             The lists are:\n  \
             one: docs/research/test.txt\n  \
             two: docs/research/test.txt\n  \
             three: docs/research/test.txt"
        );
    }
}

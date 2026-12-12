# WinPE add-on 10.1.26100.9457 reference

This page records which DLLs and API sets base WinPE x64 provides. The source is the Windows PE add-on for the Windows ADK 10.1.26100.9457. `deployarr-agent` runs in base WinPE, so a module it imports must match a name in [winpe-10.1.26100.9457-x64-dlls.txt](winpe-10.1.26100.9457-x64-dlls.txt) by the rule in [The list file](#the-list-file). The CI check reads that file. Use this page when you add an import to the agent. The page also records which letters `PathMatchSpecW` matches in any case in this image, in [PathMatchSpecW letter case](#pathmatchspecw-letter-case), what it returns for an empty pattern, in [PathMatchSpecW with an empty pattern](#pathmatchspecw-with-an-empty-pattern), and how it handles wildcards and `;`, in [PathMatchSpecW wildcard rules](#pathmatchspecw-wildcard-rules). It records what the `PROCESS` environment of `WScript.Shell` does with an empty name and a name that holds `=`, in [Process environment names](#process-environment-names), and which units `GetStringTypeW` classes as letters or digits, in [GetStringTypeW letters and digits](#getstringtypew-letters-and-digits). It records whether an INF file in the image names a virtio device ID, in [Virtio drivers](#virtio-drivers).

## Sources

- The setup program is `adkwinpesetup.exe` from `https://go.microsoft.com/fwlink/?linkid=2289981`. The link redirects to `https://download.microsoft.com/download/a4a79e7a-f085-41c4-aebf-2538fd000790/adkwinpeaddons/adkwinpesetup.exe`. The file is 1,951,784 bytes, and its SHA-256 is `d4de67acc83de253ccc941dd0590808d83726bdd8ea768a374a7beaff7949d6a`. The server reported a last-modified date of 2026-09-22.
- Microsoft's ADK download page, `https://learn.microsoft.com/en-us/windows-hardware/get-started/adk-install`, lists the link as the add-on for ADK 10.1.26100.9457 (September 2026). The page says this ADK supports Windows 11 26H2, 25H2, and 24H2, all earlier supported versions of Windows 10 and 11, Windows Server 2025, and Windows Server 2022.
- The setup program is a WiX Burn bundle. `7z` unpacked its manifest, whose `Registration` version is `10.1.26100.9457`. The manifest's `package_WindowsPEwimsDesktopEditions_x86_en_us` package holds `Windows PE wims (DesktopEditions)-x86_en-us.msi` and two CABs.
- The manifest gives no download URLs. Each payload downloads from the setup program's folder plus its `FilePath`, with backslashes turned into slashes and the result percent-encoded. An example is `Installers/a6296c5a6eec9ca02b431ed0461b952d.cab`. The SHA-1 of each download matched the manifest's `Hash`.
- The MSI's `File` table has two `winpe.wim` rows. The row installed under `Windows Preinstallation Environment\amd64\en-us` is in `a6296c5a6eec9ca02b431ed0461b952d.cab`, which is 338,097,556 bytes with SHA-1 `054936166468ba70637f181a5626cfb8ec62b4af`.
- The x64 `winpe.wim` is 340,134,390 bytes, the size the `File` table gives. Its SHA-256 is `fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197`. Every finding on this page comes from this file, except the `WinPE-SecureStartup` package in [tbs.dll](#tbsdll) and the `WinPE-Scripting` package in [Process environment names](#process-environment-names).
- The manifest's `package_WindowsPEOptionalPackagesDesktopEditions_x86_en_us` package holds `Windows PE Optional Packages (DesktopEditions)-x86_en-us.msi` and four CABs. Its `File` table has two `WinPE-Scripting.cab` rows. The row installed under `Windows Preinstallation Environment\amd64\WinPE_OCs` is in `9722214af0ab8aa9dffb6cfdafd937b7.cab`, which is 334,509,606 bytes with SHA-1 `f6d32f0081386aa9039c8ab4a9623f81b0686d63`. The x64 `WinPE-Scripting.cab` is 17,117,978 bytes, and its SHA-256 is `0466e98cfcb76720ce65eda089c0d290f6c925406a01ffff03a2542ff04b5cdd`. The names of its two package manifests end in version 10.0.26100.1. It holds `wshom.ocx` and no copy of `kernel32.dll`, `KernelBase.dll`, or `ntdll.dll`.
- The WIM's XML describes one image, `Microsoft Windows PE (amd64)`, with edition `WindowsPE`, version 10.0.26100.1, and branch `ge_release`. The XML gives a creation date of 2024-04-01.
- All 3,772 component manifests under `Windows\WinSxS\Manifests` have version 10.0.26100.1. The September 2026 add-on therefore ships the 24H2 image with no cumulative update applied (inferred from those versions).
- 7-Zip 23.01 read the CABs and the WIM. msitools 0.103 read the MSI tables.
- `tools/re/winpe/reproduce.sh` repeats the download, the checks, and the lists. See [WinPE in `tools/re/README.md`](../../tools/re/README.md#winpe). Two parsers written separately produced the same list file, byte for byte, with SHA-256 `d7bd783a0a3a046bbbe9eacccbdee82ca875f950e1cc1768e257f29a5f25fe66`.
- `tools/re/virtio-inf/reproduce.sh` repeats the search in [Virtio drivers](#virtio-drivers) on the same `winpe.wim`. See [Virtio INF search in `tools/re/README.md`](../../tools/re/README.md#virtio-inf-search).

## Modules in System32

- The top level of `Windows\System32` holds 802 files that end in `.dll` and one that ends in `.drv`. The list counts all 803 as modules.
- The `.drv` file is `winspool.drv`. Its PE header marks it as a DLL, and its file description is "Windows Spooler Driver". The API set schema names it as the default host of 3 API sets, so Windows loads it as a user-mode module (inferred from the schema).
- `ncpa.cpl` and `kmddsp.tsp` are DLLs by their PE headers too. Their file descriptions are "Network Connections Control-Panel Stub" and "TAPI Kernel-Mode Service Provider". The list leaves them out, because programs load such files by path, not through an import table (inferred from those roles).
- The list also leaves out the 4 `.sys` files at the top of `System32`, and every subfolder. `System32\downlevel` holds 112 more DLLs.
- The list records files that are present. It does not check that a listed module loads in user mode, or that the module's own imports are present.
- [winpe-10.1.26100.9457-system32-dlls.txt](winpe-10.1.26100.9457-system32-dlls.txt) names each module in the case the image stores it. It holds one name per line, sorted by lower-case name, with LF line ends. `tools/re/winpe/reproduce.sh` writes the same file as `system32-dlls.txt`.

### tbs.dll

- The image has no `tbs.dll` anywhere. It does have the TPM driver, as `Windows\System32\drivers\tpm.sys` and `Windows\INF\tpm.inf`.
- `tbs.dll` ships in the `WinPE-SecureStartup` optional component. The add-on's amd64 `WinPE_OCs\WinPE-SecureStartup.cab` is 897,767 bytes, with SHA-256 `f8ae41b03360411752169f02cf29225e60a2212e5709c7572e5b6901efa03e74`. It holds `tbs.dll` and `tbs.sys` from `amd64_microsoft-windows-tpm-tbs_31bf3856ad364e35_10.0.26100.1_none_ebab7d55e0e0e8ac`.
- The package's `update.mum` names `WinPE-WMI-Package` in its `parent` element. DISM therefore needs `WinPE-WMI` in the image before it adds `WinPE-SecureStartup` (inferred from the `parent` element).
- That CAB comes from `9722214af0ab8aa9dffb6cfdafd937b7.cab` of `Windows PE Optional Packages (DesktopEditions)-x86_en-us.msi`. Its SHA-1, `f6d32f0081386aa9039c8ab4a9623f81b0686d63`, matched the manifest. The rerun script does not fetch the optional components.

Base WinPE's `tpm.inf` binds these hardware IDs to the TPM driver:

| Hardware IDs | Device description | Citation |
| --- | --- | --- |
| `ACPI\PNP0C31`, `*PNP0C31` | Trusted Platform Module 1.2 | `tpm.inf:36-38`, `tpm.inf:209` |
| `ACPI\BCM0101` | Trusted Platform Module 1.2 (with Port IO) | `tpm.inf:40-41`, `tpm.inf:211` |
| `ACPI\BCM0102` | Trusted Platform Module 1.2 | `tpm.inf:40-42`, `tpm.inf:209` |
| `ACPI\FTPM0101`, `*FTPM0101` | Trusted Platform Module 2.0 (Simulator-backed) | `tpm.inf:44-46`, `tpm.inf:214` |
| `ACPI\MSFT0101`, `*MSFT0101`, `{36DEAA79-C5DD-447C-95E6-B3859589291A}\TrEETPM`, `{1F75CF6D-F709-4C0C-8BCB-0CDCA1289DDD}\TrEETPM` | Trusted Platform Module 2.0 | `tpm.inf:48-52`, `tpm.inf:215` |

### Functions the architecture names

The architecture names these functions. `Tbsi_GetDeviceInfo` cannot run, because `tbs.dll` is missing. Each of the others is exported by name:

| DLL | Functions | Named in |
| --- | --- | --- |
| `kernel32.dll` | `GetSystemFirmwareTable`, `GetFirmwareType`, `GetFirmwareEnvironmentVariableW`, `GetPhysicallyInstalledSystemMemory`, `GetLogicalProcessorInformationEx`, `SetThreadExecutionState` | [Agent](../architecture/agent.md#agent) |
| `IPHLPAPI.DLL` | `GetAdaptersAddresses` | [Agent](../architecture/agent.md#agent) |
| `advapi32.dll` | `RegLoadKeyW` | [Handoff from WinPE to the new OS](../architecture/agent.md#handoff-from-winpe-to-the-new-os) |
| `cfgmgr32.dll` | `CM_Get_DevNode_Status` | [Injection and verification](../architecture/drivers.md#injection-and-verification) |
| `kernel32.dll` | `LoadLibraryExW` | [TPM version](../architecture/agent.md#tpm-version) |
| `setupapi.dll` | `SetupDiGetDeviceRegistryPropertyW` | [TPM version](../architecture/agent.md#tpm-version) |
| `netapi32.dll` | `DsRoleGetPrimaryDomainInformation`, `DsRoleFreeMemory` | [Directory join](../architecture/directory-join.md#directory-join) |
| `ole32.dll` | `CoCreateInstance` | [How the agent reaches BitLocker](../architecture/bitlocker.md#how-the-agent-reaches-bitlocker), [Windows Update](../architecture/windows-update.md#windows-update) |
| `oleaut32.dll` | `SysAllocString`, `VariantClear` | [Windows Update](../architecture/windows-update.md#windows-update) |

This table lists five more mechanisms. For three of them, the architecture names no function. For the other two, [TPM version](../architecture/agent.md#tpm-version) names one function each, `SetupDiGetDeviceRegistryPropertyW` for SetupAPI device enumeration and `LoadLibraryExW` for loading `tbs.dll`. The first table lists both. This page checked a usual function for each mechanism. Except for those two, the choice of function is this page's, not the architecture's:

| Mechanism | DLL | Functions |
| --- | --- | --- |
| `IOCTL_STORAGE_QUERY_PROPERTY` | `kernel32.dll` | `DeviceIoControl` |
| SetupAPI device enumeration | `setupapi.dll` | `SetupDiGetClassDevsW`, `SetupDiEnumDeviceInfo`, `SetupDiGetDeviceRegistryPropertyW` |
| Enabling `SeSystemEnvironmentPrivilege` | `advapi32.dll` | `OpenProcessToken`, `LookupPrivilegeValueW`, `AdjustTokenPrivileges` |
| Reading `UEFISecureBootEnabled` | `advapi32.dll` | `RegGetValueW` |
| Loading `tbs.dll` at run time | `kernel32.dll` | `LoadLibraryExW` |

A short reader of each DLL's export table checked these names. The rerun script does not repeat it. An export shows that a function exists, not that it works in WinPE. The M3 lab tests that.

### Exports with code and forwarders

An entry in a DLL's export address table either holds the address of the function's code or is a forwarder. A forwarder points to a string that names another DLL and a function in it, so the function is "simultaneously imported and exported" ([PE Format](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#export-address-table)). `cargo xtask agent-imports` reads only the module names in the agent's own import tables, so it does not check a forwarder's target module.

A second read of the export tables checked seven functions from the first table in [Functions the architecture names](#functions-the-architecture-names). Code means that the entry holds an address in the DLL's `.text` section:

| DLL | Function | Export |
| --- | --- | --- |
| `netapi32.dll` | `DsRoleGetPrimaryDomainInformation` | Forwarder to `DSROLE.DsRoleGetPrimaryDomainInformation` |
| `netapi32.dll` | `DsRoleFreeMemory` | Forwarder to `DSROLE.DsRoleFreeMemory` |
| `ole32.dll` | `CoCreateInstance` | Forwarder to `api-ms-win-core-com-l1-1-0.CoCreateInstance` |
| `oleaut32.dll` | `SysAllocString` | Code |
| `oleaut32.dll` | `VariantClear` | Code |
| `kernel32.dll` | `LoadLibraryExW` | Code |
| `setupapi.dll` | `SetupDiGetDeviceRegistryPropertyW` | Code |

- Each forwarder string names its target module without `.dll`. With `.dll` added, both targets pass the rule in [The list file](#the-list-file). The list holds `dsrole.dll`. `api-ms-win-core-com-l1-1-0.dll` matches the list entry `api-ms-win-core-com-l1-1-3.dll` by that rule.
- The API set schema names `combase.dll` as the default host of `api-ms-win-core-com-l1-1-3`. The entry maps no importing module to another host. The list holds `combase.dll`.
- The target modules export these functions with code. `dsrole.dll` exports `DsRoleGetPrimaryDomainInformation` and `DsRoleFreeMemory`, and `combase.dll` exports `CoCreateInstance`.
- Two of these exports with code are a single jump through the DLL's own import table. `kernel32.dll`'s `LoadLibraryExW` jumps to the `LoadLibraryExW` that it imports from `api-ms-win-core-libraryloader-l1-2-0.dll`. `dsrole.dll`'s `DsRoleFreeMemory` jumps to the `LocalFree` that it imports from `api-ms-win-core-heap-l2-1-0.dll`. Both API sets resolve, and the schema names `kernelbase.dll` as the default host of both. `kernelbase.dll` exports `LoadLibraryExW` with code.
- `llvm-readobj` 18.1.3 read the export tables with `--coff-exports`. A short reader written with the Python standard library read them again and found the section of each address. Both gave the same ordinals, the same addresses for the exports with code, and the same forwarder strings. `rz-bin` 0.7.4 with `-E` gave the same ordinals, and the same addresses for the exports with code. GNU `objdump` 2.42 disassembled the two single-jump exports, and `llvm-readobj --coff-imports` gave the import behind each jump. The rerun script does not repeat these reads.

The DLLs come from `Windows\System32` in the `winpe.wim` that [Sources](#sources) describes:

| DLL | Bytes | SHA-256 |
| --- | --- | --- |
| `netapi32.dll` | 117,160 | `854ca03638be71ce504e0e5040cdcb16569dbcaf1a76a4a0e8a60536f898fa39` |
| `dsrole.dll` | 55,072 | `336517fd56e2b4e4ee524a8d4d1121173224fe7f142af18739e23c10f3453551` |
| `ole32.dll` | 1,674,832 | `fda2ee5887922cb9ca97a146ad708c8b56cedfcfc25c0d019ec7c625a136573d` |
| `combase.dll` | 3,654,152 | `506a2e3ee3ac3f5b094b71ba0bb5e9db332e8d5ce071c35984725fe60516bf9c` |
| `oleaut32.dll` | 885,624 | `d5b2274f3cbfa58a5bfcff9d2b22920a64e9df523c9054bc13404fc1149e9eb6` |
| `kernel32.dll` | 827,784 | `e1593f34c26f7ef8e0b8e564c9d3de4bfc78379d6251fa4da150422771822cc9` |
| `KernelBase.dll` | 3,827,720 | `833b9c0f5c79b413992d2e441fffef58a55a0d1df63197d89c52d785538dfaff` |
| `setupapi.dll` | 4,749,136 | `4b039cfd96979696add00ca64f294285b33857d477d199d495141fef83d5f4f8` |

## API sets

- `Windows\System32\apisetschema.dll` holds API set schema version 6 in its `.apiset` section. The schema has 974 entries. 363 names start with `api-` and 611 start with `ext-`.
- 577 entries resolve, because their default host is a module in the list. 316 of them are `api-` sets and 261 are `ext-` sets. The schema stores each of their names in lower case. [winpe-10.1.26100.9457-x64-dlls.txt](winpe-10.1.26100.9457-x64-dlls.txt) names each one with `.dll` added.
- 397 entries do not resolve. 135 have no host. 44 have a kernel-mode `.sys` host, such as `win32kfull.sys`. 218 name one of 153 DLLs that `System32` lacks, such as `comctl32.dll` and `twinapi.appcore.dll`. The image keeps `comctl32.dll` only under `WinSxS`.
- Six entries map to a different host for one importing module. `api-ms-win-core-io-l1-1-1` maps to `kernel32.dll`, except for imports from `kernel32.dll` itself, which map to `kernelbase.dll`. The list follows the default host.
- Each entry stores a full versioned name, such as `api-ms-win-core-synch-l1-2-1`. In all 974 entries, the hashed length ends at the last hyphen, as in `api-ms-win-core-synch-l1-2`. Each of the 974 values in the schema's hash table is the hash of that prefix, and none is the hash of a full name.
- The loader therefore ignores the last number when it matches an import (inferred from the hashed length and the hash table). An import of `api-ms-win-core-synch-l1-2-0.dll` resolves through the entry stored as `api-ms-win-core-synch-l1-2-1`.
- `kernel32.dll` relies on the same rule. It forwards `GetLogicalProcessorInformationEx` to `api-ms-win-core-sysinfo-l1-1-0`, and the schema stores only `api-ms-win-core-sysinfo-l1-1-1`. Microsoft's API set pages do not state the rule.

## The list file

- [winpe-10.1.26100.9457-x64-dlls.txt](winpe-10.1.26100.9457-x64-dlls.txt) holds 1,380 names, one per line, in lower case, sorted, with LF line ends. They are the 803 modules and the 577 resolvable API sets, each API set with `.dll` added.
- To check one import name against the list:
  1. Lower-case the import name.
  2. If it starts with `api-` or `ext-`, cut it at its last hyphen. Accept it when an `api-` or `ext-` list entry, cut the same way, is equal.
  3. Otherwise, accept it only when the list holds the same name.
- `cargo xtask agent-imports <exe>` applies these steps to the import table and the delay-load import table of an executable. It lists each rejected name with the table it came from. The Windows CI job runs it on the release build of `deployarr-agent`.
- The check covers module names only. A module that resolves can still lack a function. For example, an API set import whose last number is higher than the stored one resolves to a host that may lack the newer functions (inferred). A stricter check rejects such an import. The M3 lab covers functions.
- The list covers the image as Microsoft ships it. A boot image built from another add-on, or serviced with a cumulative update, needs its own page and list.

## PathMatchSpecW letter case

MDT's Variable condition matches `Like` with `PathMatchSpecW`. It passes the variable's value as `pszFile` and the expanded Value as `pszSpec` (`TsCore!0x1801aa078`, see [Conditions](mdt-8450-binaries.md#conditions) in the MDT 8450 binaries reference). This section records which letters `PathMatchSpecW` in this image matches in any case. It covers letter case only, not the [wildcard rules](#pathmatchspecw-wildcard-rules). For an empty pattern, see [PathMatchSpecW with an empty pattern](#pathmatchspecw-with-an-empty-pattern).

The image checked is the `winpe.wim` in [Sources](#sources), version 10.0.26100.1. Other Windows builds were not checked, and neither was a full Windows install.

### Where the function lives

- `shlwapi.dll` exports `PathMatchSpecW` with code at `shlwapi!0x18000d4a0`. That code is a single jump through the import slot `shlwapi!0x180037330`, which imports `PathMatchSpecW` from `api-ms-win-core-shlwapi-legacy-l1-1-0.dll`.
- The API set schema names `kernelbase.dll` as the default host of `api-ms-win-core-shlwapi-legacy-l1-1`. `tools/re/winpe/reproduce.sh` writes this row to `apisets.tsv`.
- `KernelBase.dll` exports `PathMatchSpecW` with code at `KernelBase!0x1800d4dd0`. It copies the pattern, cuts the copy at each `;`, and passes each part with the text and a flags value of 0 to `KernelBase!0x18001b890` (`KernelBase!0x1800d4e8b`, `KernelBase!0x1800d4eaa`).
- Microsoft's [`PathMatchSpecW`](https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-pathmatchspecw) page says nothing about letter case.

### How the matcher compares one character

- `KernelBase!0x18001b890` treats `?` and `*` in the pattern as wildcards (`KernelBase!0x18001b930`, `KernelBase!0x18001b939`). For any other pattern unit, it maps the pattern unit and the text unit through `LCMapStringEx`, one call each (`KernelBase!0x18001b97a`, `KernelBase!0x18001b9d1`). It compares the two results and fails the match when they differ (`KernelBase!0x18001b9de` to `KernelBase!0x18001b9e1`). The text and the pattern are UTF-16, so each step takes one UTF-16 unit.
- Each call passes a null locale name, flags `0x200`, one unit as the source, and the same buffer, one unit long, as the destination (`KernelBase!0x18001b942` to `KernelBase!0x18001b975`, `KernelBase!0x18001b998` to `KernelBase!0x18001b9cc`). That `0x200` is `LCMAP_UPPERCASE` and a null name is `LOCALE_NAME_USER_DEFAULT` is inferred from the values in Wine's [`include/winnls.h`](https://github.com/wine-mirror/wine/blob/master/include/winnls.h), because this page does not analyze the Windows SDK header.
- Microsoft's [`LCMapStringEx`](https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-lcmapstringex) page says that `LCMAP_LINGUISTIC_CASING` means "Use linguistic rules for casing, instead of file system rules (default)". The matcher does not set it.
- So a pattern unit other than `?` and `*` matches a text unit when `LCMapStringEx` upper-cases both to the same unit. One more step can then require an exact match. See [A step for double-byte code pages](#a-step-for-double-byte-code-pages).

### How LCMapStringEx upper-cases one unit

With these arguments, `LCMapStringEx` (`KernelBase!0x18001a080`) can take a short path that maps each unit in a loop (`KernelBase!0x18001a48e` to `KernelBase!0x18001a4b4`, `KernelBase!0x18001b706` to `KernelBase!0x18001b746`):

- `a` to `z` become `A` to `Z`.
- Every other unit below U+00C0 stays as it is.
- A unit from U+00C0 up goes through a three-level table `t`, as `unit + t[t[t[unit >> 8] + ((unit >> 4) & 0xf)] + (unit & 0xf)]`, with 16-bit wraparound. `t` is the pointer at `KernelBase!0x1803548f0`. When that pointer is null, the unit stays as it is.

`LCMapStringEx` takes this path only when all of these hold:

- Apart from `0x800` and `0x40000000`, the flags are `0x100` or `0x200` alone (`KernelBase!0x18001a10d`, `KernelBase!0x18001a167`, `KernelBase!0x18001a19b` to `KernelBase!0x18001a1a7`). `PathMatchSpecW`'s call passes no version information and no sort handle. The matcher stores `r14` in both argument slots (`KernelBase!0x18001b942`, `KernelBase!0x18001b956`, `KernelBase!0x18001b998`, `KernelBase!0x18001b9b2`), and `r14` is zeroed at `KernelBase!0x18001b8c6`. Every path to the two calls passes that instruction. The matcher writes `r14` again only in its epilogue (`KernelBase!0x18001b925`), and the x64 calling convention keeps `r14` across the calls it makes. So the call goes straight on past the tests at `KernelBase!0x18001a175` and `KernelBase!0x18001a17e`. Two other routes also reach the short path. A call with version information whose first 32-bit value is `0x20` or `0xc` joins it at `KernelBase!0x18001a19b`, and the checks below then read the caller's structure in place of the locale record (`KernelBase!0x18001a76f` to `KernelBase!0x18001a77e`). Any other size fails (`KernelBase!0x18001a784` to `KernelBase!0x18001a794`). A call with a sort handle, a null locale name, and no version information joins it at `KernelBase!0x18001a187` (`KernelBase!0x18001abce` to `KernelBase!0x18001abda`). A sort handle with a locale name or version information fails (`KernelBase!0x18001a844`).
- On the route through `KernelBase!0x18001a194`, the path reads the locale record at `KernelBase!0x180353228`. With a null locale name, it skips a lookup by name (`KernelBase!0x18001a256` to `KernelBase!0x18001a25d`). A check at `KernelBase!0x18001a1bb` to `KernelBase!0x18001a1ca` XORs the record's field at `+4` with the 32-bit value at `KernelBase!0x18035322c`. On `PathMatchSpecW`'s call, and on any call that passes `KernelBase!0x18001a194`, that value is the same field, so the check always passes.
- The record's fields at `+0x10` and `+0x18` are null (`KernelBase!0x18001a1d6` to `KernelBase!0x18001a1de`, `KernelBase!0x18001a24f`). The code reads these two fields only when the record's first 32-bit value is at least `0x20` (`KernelBase!0x18001a1cc` to `KernelBase!0x18001a1d0`). Otherwise it reads the two 64-bit values at `KernelBase!0x180267248` instead, and both are zero in the file (`KernelBase!0x18001ae30` to `KernelBase!0x18001ae37`). The record's first 32-bit value is `0x20` in the file.
- The source holds no unit from U+D800 to U+DFFF, unless the top byte of the record's field at `+4` is 1 (`KernelBase!0x18001a263` to `KernelBase!0x18001a2b4`).

Otherwise `LCMapStringEx` calls `KernelBase!0x180017ff0` and then a function that the returned object points to, with flag `0x01000000` flipped (`KernelBase!0x18001a1e0` to `KernelBase!0x18001a243`). Wine's `winnls.h` names that flag `LCMAP_LINGUISTIC_CASING`. This page does not record that path, or which user locales take it. So the result for a lone surrogate unit, and for a user locale whose record fails the checks, is not recorded.

The short path also tests the 32-bit value at `KernelBase!0x1803549f0` twice. Each test that finds it 0 runs code that writes the record's fields at `+4` and `+8` and then sets the value to 1. That the value says whether the record is initialized is inferred from this pattern.

- `KernelBase!0x18001a187` to `KernelBase!0x18001a18e` jumps to `KernelBase!0x18001a799` when the value is 0. That code passes the lock at `KernelBase!0x180354920` to the import slot `KernelBase!0x180261048`, which the import table names `ntdll!RtlAcquireSRWLockExclusive` (`KernelBase!0x18001a799`, `KernelBase!0x18001a7c0`). If the value is still 0 (`KernelBase!0x18001a7cc` to `KernelBase!0x18001a7d3`), it calls `KernelBase!0x180019ab0` and, when that returns non-zero, `KernelBase!0x180016af0` (`KernelBase!0x18001a7d5` to `KernelBase!0x18001a7f2`). It writes one value to `KernelBase!0x18035322c` and `KernelBase!0x180353230`, the record's fields at `+4` and `+8` (`KernelBase!0x18001a802`, `KernelBase!0x18001a808`). It sets the value at `KernelBase!0x1803549f0` to 1 (`KernelBase!0x18001a80e` to `KernelBase!0x18001a813`). Then it passes the lock to the import slot `KernelBase!0x180261050`, `ntdll!RtlReleaseSRWLockExclusive` (`KernelBase!0x18001a819`, `KernelBase!0x18001a820`), and jumps back to `KernelBase!0x18001a194` (`KernelBase!0x18001a82c`).
- `KernelBase!0x18001a1ae` to `KernelBase!0x18001a1b5` jumps to `KernelBase!0x18001a4df` when the value is 0. That code runs the same steps through the same two import slots (`KernelBase!0x18001a4df` to `KernelBase!0x18001a562`). It writes the two fields at `KernelBase!0x18001a542` and `KernelBase!0x18001a548`, and the value at `KernelBase!0x18001a54e`. Then it jumps to the XOR check at `KernelBase!0x18001a1bb` (`KernelBase!0x18001a567`).

The test at `KernelBase!0x18001a1ae` adds no condition to the short path on `PathMatchSpecW`'s call:

- On that call, `KernelBase!0x18001a1ae` runs only after the test at `KernelBase!0x18001a187` found the value non-zero, or after the code at `KernelBase!0x18001a799` found it non-zero or set it under the lock. The instructions from `KernelBase!0x18001a194` to `KernelBase!0x18001a1a9` store nothing and call nothing.
- Only the version-information route from `KernelBase!0x18001a76f` reaches `KernelBase!0x18001a1ae` without passing the first test. A full `objdump` disassembly of `KernelBase.dll` shows four direct jumps into `KernelBase!0x18001a194` to `KernelBase!0x18001a1bb`, at `KernelBase!0x18001a567`, `KernelBase!0x18001a775`, `KernelBase!0x18001a77e`, and `KernelBase!0x18001a82c`. `PathMatchSpecW`'s call does not take that route.
- If the test did find the value 0, its code would run the same initialization and return to the XOR check. On this call that check compares the field at `KernelBase!0x18035322c` with itself, so it passes either way.
- `objdump` shows 25 instructions that write `KernelBase!0x1803549f0`, all `xchg`, from `KernelBase!0x180012e8d` to `KernelBase!0x1800ca905`. Each sits between calls through `KernelBase!0x180261048` and `KernelBase!0x180261050`, after writes to `KernelBase!0x18035322c` and `KernelBase!0x180353230`. Twenty of them store the constant 1. Two, at `KernelBase!0x18001b3bf` and `KernelBase!0x18001b457`, store a register only after a test finds the value 0 (`KernelBase!0x18001b378`, `KernelBase!0x18001b416`). The other three, at `KernelBase!0x1800176a4`, `KernelBase!0x180045fe2`, and `KernelBase!0x180046595`, store a register after a test against another register, and this page does not trace either register. The search covers only instructions that name the address. So that no code clears a non-zero value is inferred. The previous point does not rest on it.

The surrogate condition reads the top byte of the record's field at `+4`, and these initializations write that field. This page traces the value only part of the way:

- When `KernelBase!0x180019ab0` or `KernelBase!0x180016af0` returns 0, both initializations in `LCMapStringEx` write `0x1ff`. That value is `ebx`, which `KernelBase!0x18001a170` sets to `0x100`, ORed with `0xff` (`KernelBase!0x18001a7f8` to `KernelBase!0x18001a7fd`, `KernelBase!0x18001a534` to `KernelBase!0x18001a537`). That the two calls leave `ebx` unchanged is inferred from the x64 calling convention, which makes `rbx` non-volatile. The top byte of `0x1ff` is 0, so the short path then requires a source with no unit from U+D800 to U+DFFF.
- When `KernelBase!0x180016af0` returns non-zero, they write the 32-bit field at `+4` of the stack structure that both calls receive, ORed with `0xff` (`KernelBase!0x18001abc6`, `KernelBase!0x18001a7fd`, `KernelBase!0x18001aae7`, `KernelBase!0x18001a537`). This page does not trace `KernelBase!0x180016af0`, so it does not record that top byte.
- When one of the other 23 writes set the value first, the field holds what that code wrote. This page does not trace those values.

### Where the case table comes from

- `KernelBase!0x1800fa638` sets the pointers at `KernelBase!0x1803548f0` and `KernelBase!0x1803548f8` to null (`KernelBase!0x1800fa657`). When the byte at `KernelBase!0x180355a18` is zero and the 16-bit field at offset `0x350` of the PEB is not zero, it calls `NtGetNlsSectionPtr` with section type 14 (`KernelBase!0x1800fa649` to `KernelBase!0x1800fa687`). The call goes through the import slot at `KernelBase!0x180260d88`, which holds `ntdll!NtGetNlsSectionPtr`. On success it stores the section's address plus 4 at `KernelBase!0x1803548f0`. It stores the address plus 4 plus twice the section's second 16-bit word at `KernelBase!0x1803548f8` (`KernelBase!0x1800fa697` to `KernelBase!0x1800fa6b3`).
- Wine's [`include/winternl.h`](https://github.com/wine-mirror/wine/blob/master/include/winternl.h) names the 64-bit PEB's field at `0x350` `UseCaseMapping`. This page does not record what sets that field or the byte at `KernelBase!0x180355a18`. `KernelBase!0x1800fa49c` calls `KernelBase!0x1800fa638` (`KernelBase!0x1800fa4cc`). This page does not trace when that runs.
- `ntoskrnl.exe` maps NLS section type 14 to the file `\SystemRoot\System32\l_intl.nls` (`ntoskrnl!0x1408ea70a` to `ntoskrnl!0x1408ea71b`, `ntoskrnl!0x1408ea85d`). It maps the same type to the section name `\NLS\NlsSectionCASE` (`ntoskrnl!0x1408ec2b9` to `ntoskrnl!0x1408ec2d0`). That `NtGetNlsSectionPtr` reaches these two functions, and that the section starts at the file's first byte, is inferred. This page did not trace the path from the system call, and the layout below fits that reading.
- `Windows\System32\l_intl.nls` starts with the 16-bit words 1 and `0x9f1`. Read with the offsets above, the table at byte 4 maps `x` to `X`, `ä` to `Ä`, and `σ` to `Σ`. The table at byte `4 + 2 * 0x9f1` maps `X`, `Ä`, and `Σ` to `x`, `ä`, and `σ`.

### What it matches

A short Python reader applied the loop to every unit from U+0000 to U+FFFF, with the first table in `l_intl.nls`. This measurement assumes that `LCMapStringEx` takes the short path and that the table pointer is set.

- The loop changes 973 units. 26 of them are `a` to `z`, and 947 are other units. The table maps `a` to `z` to `A` to `Z` and changes no other unit below U+00C0, so the loop gives the table's result for every unit. The reader also compared the loop with the table for every unit, and they agree.
- Each upper case form maps to itself, and no two units map to the same other unit. So each changed unit matches its own upper case form in any case, which gives 973 pairs.
- With the table pointer null, the loop changes only `a` to `z`. Then only `A` to `Z` match `a` to `z` in any case (`KernelBase!0x18001a493` to `KernelBase!0x18001a4a3`, `KernelBase!0x18001b717` to `KernelBase!0x18001b71a`).

| Pair | Upper case of each unit | Match |
| --- | --- | --- |
| `X` (U+0058) with `x` (U+0078) | U+0058, U+0058 | Yes |
| `Ä` (U+00C4) with `ä` (U+00E4) | U+00C4, U+00C4 | Yes |
| `Σ` (U+03A3) with `σ` (U+03C3) | U+03A3, U+03A3 | Yes |
| `Σ` (U+03A3) with `ς` (U+03C2) | U+03A3, U+03C2 | No |
| `Ÿ` (U+0178) with `ÿ` (U+00FF) | U+0178, U+0178 | Yes |
| `ẞ` (U+1E9E) with `ß` (U+00DF) | U+1E9E, U+00DF | No |
| `I` (U+0049) with `ı` (U+0131) | U+0049, U+0131 | No |
| `İ` (U+0130) with `i` (U+0069) | U+0130, U+0049 | No |
| `K` (U+212A, Kelvin sign) with `k` (U+006B) | U+212A, U+004B | No |

A [Rust](https://www.rust-lang.org/) 1.99.1 program read the same map and compared it with a rule that matches two characters when they are equal or when `char::to_lowercase` gives the same text for both. Over every character from U+0000 to U+FFFF except U+D800 to U+DFFF:

- 973 pairs match under both rules.
- 215 pairs match only under the `to_lowercase` rule. Examples are `K` and `k` with the Kelvin sign U+212A, `ω` with the ohm sign U+2126, `ß` with `ẞ`, the title case letters such as `ǅ` (U+01C5) with `ǆ` (U+01C6), Georgian Mkhedruli with Mtavruli, such as U+10D0 with U+1C90, and Cherokee capitals with Cherokee small letters, such as U+13A0 with U+AB70.
- No pair matches only under the `l_intl.nls` map.
- 947 pairs match under the `l_intl.nls` map but not when only `A` to `Z` match `a` to `z`.

### A step for double-byte code pages

After two units match, `KernelBase!0x18001b890` moves to the next unit when the 32-bit value at `KernelBase!0x18035321c` is `0xfde9` (`KernelBase!0x18001b9e7`). Otherwise it reads the pointer at `KernelBase!0x180354930`. When that pointer is null, it calls `KernelBase!0x180017dfc` with 2 and moves on (`KernelBase!0x18001ba70` to `KernelBase!0x18001ba82`). `KernelBase!0x180017dfc` jumps through the import slot at `KernelBase!0x180260a10`, which holds `ntdll!RtlSetLastWin32Error`. That this call sets the last error to 2 is inferred from that import's name. Otherwise it reads a table pointer at offset `0x30` of that structure. A null table moves on too. With a table, it looks up the low byte of the pattern unit as written. A zero entry moves on (`KernelBase!0x18001b9f3` to `KernelBase!0x18001ba1d`). Each of these moves on takes both pointers on one UTF-16 unit (`KernelBase!0x18001ba08`, `KernelBase!0x18001ba0c`, `KernelBase!0x18001ba7a`, `KernelBase!0x18001ba7e`).

A non-zero entry takes both pointers on two UTF-16 units. The matcher holds the text pointer in `rbx` and the pattern pointer in `rdi` (`KernelBase!0x18001b8a5`, `KernelBase!0x18001b8a8`). It runs these steps:

1. The text unit must equal the pattern unit exactly, or the matcher returns FALSE (`KernelBase!0x18001ba1f` to `KernelBase!0x18001ba25`).
2. It reads the next pattern unit (`KernelBase!0x18001ba2b`). It moves both pointers on one unit (`KernelBase!0x18001ba2f`, `KernelBase!0x18001ba33`).
3. The text unit there must equal that pattern unit exactly, or the matcher returns FALSE (`KernelBase!0x18001ba37` to `KernelBase!0x18001ba3c`).
4. On equal, it jumps back to `KernelBase!0x18001ba08` (`KernelBase!0x18001ba3a`). That code moves both pointers on one more unit (`KernelBase!0x18001ba08`, `KernelBase!0x18001ba0c`) and jumps to the top of the loop (`KernelBase!0x18001ba10`). The loop reads the text unit and the pattern unit again (`KernelBase!0x18001b8c9`, `KernelBase!0x18001b8cc`).

In that case the two units match only in the same letter case.

The step does not test for the end of either string. When the next text unit and the next pattern unit are both 0, step 3 finds them equal, and step 4 moves both pointers past their terminators. The loop then reads the unit after each terminator (`KernelBase!0x18001b8c9`, `KernelBase!0x18001b8cc`). This happens when the marked pattern unit is the last unit of the part, and the text unit that matched it is the last unit of the text. When only one of the next units is 0, step 3 returns FALSE.

What follows the pattern's terminator depends on where the part ends. `PathMatchSpecW` calls `KernelBase!0x1800463e0` with the pattern, adds one to the result, and calls `KernelBase!0x180044ca0` with flags `0x40` and twice that many bytes (`KernelBase!0x1800d4e0f` to `KernelBase!0x1800d4e21`). KernelBase's export table names the two callees `lstrlenW` and `LocalAlloc`. The function copies the pattern into the buffer that the second call returns, one unit at a time, and writes a 0 after the last unit it copies (`KernelBase!0x1800d4e37` to `KernelBase!0x1800d4e78`). That the buffer holds exactly the pattern and one 0 is inferred from those names.

- A part that a `;` ended has its terminator where the `;` was (`KernelBase!0x1800d4e9c`). The unit after it is the first unit of the next part, or the copy's last 0 when the `;` was the pattern's last unit.
- After the last part, the unit after its terminator lies past the end of the buffer (inferred, from the size that the function asks `LocalAlloc` for). This page does not record what the heap holds there.
- What follows the text's terminator is the caller's memory. This page does not record it.

So in this case the result of `PathMatchSpecW` depends on memory that this page does not record. This page also does not record whether a read there can fault. When the units after both terminators are 0, the loop returns TRUE (`KernelBase!0x18001b8cf` to `KernelBase!0x18001b8d7`, `KernelBase!0x18001ba4f`).

That `0xfde9` is code page 65001 (UTF-8), and that the table marks the lead bytes of a double-byte ANSI code page, is inferred from the shape of the code. This page does not record what the structure and the table hold, which code page base WinPE uses, or which code pages give a non-zero entry.

### Files and tools

The files come from the `winpe.wim` in [Sources](#sources). `KernelBase.dll` is in the table in [Exports with code and forwarders](#exports-with-code-and-forwarders).

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `Windows\System32\shlwapi.dll` | 389,784 | `be1ed2d419ef9e0306b354be8900b4992a63fb60e395821b517174393632eb6b` |
| `Windows\System32\l_intl.nls` | 9,926 | `f8e9574c1c2ee28c669e903f5faf86ac24476f692076340b23881b4d0c82112b` |
| `Windows\System32\ntoskrnl.exe` | 12,543,280 | `1cc3b103b25333ee2b79363bb898832a93576befd2e3a29817bd34cf7a3a102b` |

7-Zip 23.01 took the files from the WIM. `rz-bin` 0.7.4 read the export and import tables. `rizin` 0.7.4 and GNU `objdump` 2.42 disassembled the code. `tools/re/winpe/reproduce.sh` writes the same map as the Python reader, unit for unit, with `tools/re/winpe/case_map.py`. It does not repeat the disassembly, and the Python reader and the Rust program are not in the repository.

## PathMatchSpecW with an empty pattern

MDT's Variable condition passes the variable's value to `PathMatchSpecW` as `pszFile` and the expanded Value as `pszSpec`. It stores the return value as the result (`TsCore!0x1801aa078`, `TsCore!0x1801aa07e`, see [Conditions](mdt-8450-binaries.md#conditions) in the MDT 8450 binaries reference). MDT checks for an empty Value only before the six comparisons, so Like reaches this call with an empty pattern. This section records what `PathMatchSpecW` in this image returns when the pattern is empty as a whole, and when one part between `;` characters is empty. The other wildcard rules are in [PathMatchSpecW wildcard rules](#pathmatchspecw-wildcard-rules).

The image checked is the `winpe.wim` in [Sources](#sources), version 10.0.26100.1. Other Windows builds were not checked, and neither was a full Windows install.

### Null pointers and an empty pattern

- `PathMatchSpecW` (`KernelBase!0x1800d4dd0`) takes `pszFile` in `rcx` and `pszSpec` in `rdx`. It sets `ebx` to 0 at the start (`KernelBase!0x1800d4de9`) and returns `ebx` (`KernelBase!0x1800d4ed2`). `SHLWAPI.dll`'s `PathMatchSpecW` reaches this code, as [Where the function lives](#where-the-function-lives) says.
- A null `pszSpec` (`KernelBase!0x1800d4df1`) or a null `pszFile` (`KernelBase!0x1800d4dfa`) jumps to the return at `KernelBase!0x1800d4ecd` with `ebx` still 0. So a null pointer gives FALSE.
- Next, `KernelBase!0x1800d4e03` compares the first unit of `pszSpec` with `bx`, which is 0. When the pattern is empty, it jumps to `KernelBase!0x1800d4eeb`, which sets `ebx` to 1 and jumps to the return. So an empty `pszSpec` gives TRUE for any `pszFile` that is not null, the empty text included. The function does not read the text on this path.
- This check comes before the copy of the pattern and the cut at each `;` (`KernelBase!0x1800d4e0c` onward). So it covers only a pattern that is empty as a whole.

### An empty part after the cut

- After the cut, `PathMatchSpecW` passes each part with the text to the matcher `KernelBase!0x18001b890` (`KernelBase!0x1800d4eaa`). It stops at the first part that matches, and returns TRUE when a part matched (`KernelBase!0x1800d4eb1` to `KernelBase!0x1800d4ebe`, `KernelBase!0x1800d4ec8` to `KernelBase!0x1800d4eca`). A part that the cut leaves empty, as in the pattern `;` or `a;`, goes to the matcher like any other part.
- The matcher reads the first unit of the text and the first unit of the pattern. When both are 0, it returns TRUE (`KernelBase!0x18001b8cf` to `KernelBase!0x18001b8d7`, `KernelBase!0x18001ba4f`). When the text unit is not 0 and the pattern unit is 0, it returns FALSE (`KernelBase!0x18001b92b` to `KernelBase!0x18001b92e`, `KernelBase!0x18001b912`). So an empty part matches only empty text.

| `pszFile` | `pszSpec` | Result |
| --- | --- | --- |
| `abc` | empty | TRUE |
| empty | empty | TRUE |
| `abc` | `;` | FALSE |
| empty | `;` | TRUE |
| `abc` or empty | null | FALSE |

So `abc` does not match the pattern `;`, but it does match an empty pattern.

### What MDT passes

- MDT chooses `rdx` (`pszSpec`) as the address `rsp+0x1b0`, or as the pointer stored there when the 64-bit value at `rsp+0x1c8` is at least 8 (`TsCore!0x1801aa04c` to `TsCore!0x1801aa05d`). It chooses `rcx` (`pszFile`) the same way from `rsp+0x1d0` and `rsp+0x1e8` (`TsCore!0x1801aa03e`, `TsCore!0x1801aa066` to `TsCore!0x1801aa06f`).
- Neither pointer can be null. This is inferred from the shape of the code. The shape matches an MSVC `std::wstring`, which keeps up to 7 units and a terminator in an 8-unit buffer inside the object, and its capacity at offset `0x18`. With a capacity of at least 8, the object holds a pointer to a heap buffer instead. The function's cleanup frees the pointer at `rsp+0x1b0` only when the value at `rsp+0x1c8` is at least 8 (`TsCore!0x1801aa222` to `TsCore!0x1801aa235`). This page does not trace where the heap buffers come from.
- So on this image, MDT's Variable Like against a Value that expands to empty text is TRUE for every variable value. An unset variable is included, because the reference says that an unset variable and an empty one look the same ([Conditions](mdt-8450-binaries.md#conditions)). This result is inferred, because it rests on the pointers that cannot be null.

### Files and tools for the empty pattern

`KernelBase.dll` comes from the `winpe.wim` in [Sources](#sources), and it is in the table in [Exports with code and forwarders](#exports-with-code-and-forwarders). `TsCore.dll` is the x64 copy at `Microsoft Deployment Toolkit/Templates/Distribution/Tools/x64/TsCore.dll` in the MDT 8450 installer that [Sources](mdt-8450-binaries.md#sources) in the MDT 8450 binaries reference names. `msiextract` from msitools 0.103 unpacked it. It is 2,863,008 bytes, and its SHA-256 is `d0665be2469d52b2078c0153b82322da60fe98f0b5ef9912d01423901fda6bf6`.

7-Zip 23.01 took `KernelBase.dll` from the WIM. GNU `objdump` 2.42 disassembled the code of both files. `rz-bin` 0.7.4 read the import table of `TsCore.dll`, whose slot `TsCore!0x1802b5a08` imports `PathMatchSpecW` from `SHLWAPI.dll`. `tools/re/winpe/reproduce.sh` does not repeat the disassembly.

## PathMatchSpecW wildcard rules

MDT's Variable condition passes the variable's value to `PathMatchSpecW` as `pszFile` and the expanded Value as `pszSpec`. It stores the return value as the result (`TsCore!0x1801aa078`, `TsCore!0x1801aa07e`, see [Conditions](mdt-8450-binaries.md#conditions) in the MDT 8450 binaries reference). This section records how `PathMatchSpecW` in this image handles `;`, spaces at the start of a pattern, `?`, `*`, and the end of the text. Letter case is in [PathMatchSpecW letter case](#pathmatchspecw-letter-case). An empty pattern, an empty part after the cut, and the pointers that MDT passes are in [PathMatchSpecW with an empty pattern](#pathmatchspecw-with-an-empty-pattern).

The image checked is the `winpe.wim` in [Sources](#sources), version 10.0.26100.1. Other Windows builds were not checked, and neither was a full Windows install.

The matcher `KernelBase!0x18001b890` keeps the text in `rbx`, the pattern in `rdi`, and the flags in `esi` (`KernelBase!0x18001b8a2` to `KernelBase!0x18001b8a8`). Each step below reads one UTF-16 unit.

### The cut at each semicolon

- `PathMatchSpecW` (`KernelBase!0x1800d4dd0`) walks its copy of the pattern to the next `;` or to the end (`KernelBase!0x1800d4e86` to `KernelBase!0x1800d4e95`). It writes a 0 over the `;` (`KernelBase!0x1800d4e9c`). It passes the part, the text, and flags 0 to the matcher (`KernelBase!0x1800d4ea4` to `KernelBase!0x1800d4eaa`).
- When the part does not match and a `;` ended it, the function goes on with the unit after that `;` (`KernelBase!0x1800d4eb5` to `KernelBase!0x1800d4ebe`). It stops when a part matches or when the last part does not. It returns TRUE when the last part it tried matched (`KernelBase!0x1800d4eb1` to `KernelBase!0x1800d4eb3`, `KernelBase!0x1800d4ec8` to `KernelBase!0x1800d4eca`).
- So a pattern with `;` matches when any one part matches. The walk compares each unit only with `;`, so the cut has no escape, and no part holds a `;`. A `;` in the text can therefore match only `?` or `*`. For example, the text `a;b` does not match the pattern `a;b`, because neither `a` nor `b` matches it.
- An empty part matches only empty text, as [An empty part after the cut](#an-empty-part-after-the-cut) says.

### Spaces at the start of a pattern

- When bit `0x10000` of the flags is clear, the matcher skips every U+0020 at the start of the pattern (`KernelBase!0x18001b8b5` to `KernelBase!0x18001b8c0`, `KernelBase!0x18001ba60` to `KernelBase!0x18001ba6e`). It skips no other unit, such as a tab. `PathMatchSpecW` passes flags 0, so the matcher skips them at the start of every part. For example, the text `b` matches the pattern `a; b`.
- The matcher calls itself after a `*` with the pattern one unit on (`KernelBase!0x18001baa9` to `KernelBase!0x18001bab3`). It calls itself after a `*.` with the pattern two units on (`KernelBase!0x18001bae8` to `KernelBase!0x18001baf2`). Each call passes the same flags, so spaces right after `*` or `*.` are skipped too. For example, the text `ab` matches the pattern `a* b`.
- A space anywhere else in the pattern is compared like any other unit. So the text ` ab` does not match the pattern ` ab`. The matcher skips the pattern's space, and then compares the pattern's `a` with the text's space.
- Microsoft's [`PathMatchSpecExW`](https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-pathmatchspecexw) page lists `PMSF_DONT_STRIP_SPACES` as `0x00010000`. It says "If PMSF_NORMAL is used, don't ignore leading spaces in the string pointed to by pszSpec." That the matcher's bit `0x10000` is this flag is inferred from the value and the behavior, because this page does not trace `PathMatchSpecExW`.

### A question mark takes one UTF-16 unit

- When the text unit is not 0 and the pattern unit is `?`, the matcher moves both on by one unit, 2 bytes (`KernelBase!0x18001b930` to `KernelBase!0x18001b933`, `KernelBase!0x18001ba08` to `KernelBase!0x18001ba10`).
- A character above U+FFFF is two units in UTF-16. So the text `A` followed by U+10400 does not match the pattern `a?`, and it does match `a??`.

### The end of the text

When the text unit is 0 (`KernelBase!0x18001b8cf` to `KernelBase!0x18001b8d2`), the matcher reads the rest of the pattern:

- An empty rest returns TRUE (`KernelBase!0x18001b8d4` to `KernelBase!0x18001b8d7`).
- A rest that starts with a unit other than `*` or `?` returns FALSE (`KernelBase!0x18001b8dd` to `KernelBase!0x18001b8e0`, `KernelBase!0x18001ba87` to `KernelBase!0x18001ba90`).
- After that `*` or `?`, the end of the pattern returns TRUE (`KernelBase!0x18001b8e6` to `KernelBase!0x18001b8ed`). Any unit other than `.` returns FALSE (`KernelBase!0x18001b8f3` to `KernelBase!0x18001b8f7`).
- After the `.`, the matcher needs `*` or `?` (`KernelBase!0x18001b8f9` to `KernelBase!0x18001b901`, `KernelBase!0x18001bb0d` to `KernelBase!0x18001bb17`), and then the end of the pattern (`KernelBase!0x18001b907` to `KernelBase!0x18001b90c`). Anything else returns FALSE.

So once the text is used up, the rest of the pattern matches only when it is empty, `*`, `?`, `*.*`, `*.?`, `?.*`, or `?.?`. A `?` can therefore match no unit at the end of the text. The text `ab` matches the pattern `ab?`, and empty text matches `?`. Any other rest fails, `**` and `??` included. So `a` does not match `a**`, and empty text does not match `**`.

### A star before the end of the text

When the text unit is not 0 and the pattern unit is `*` (`KernelBase!0x18001b939` to `KernelBase!0x18001b93c`), the matcher reads the next pattern unit:

- A `*` that ends the pattern returns TRUE (`KernelBase!0x18001ba46` to `KernelBase!0x18001ba4f`).
- A `*.*` that ends the pattern returns TRUE whatever the rest of the text holds (`KernelBase!0x18001ba95` to `KernelBase!0x18001ba99`, `KernelBase!0x18001bac6` to `KernelBase!0x18001bacb`, `KernelBase!0x18001bb00` to `KernelBase!0x18001bb05`). So the text `ab` matches the pattern `*.*`, though it holds no `.`.
- Any other `*.`, one that ends the pattern included, walks the text. After each `.` in the text, it matches the text after that `.` against the pattern after the `*.` (`KernelBase!0x18001bad0` to `KernelBase!0x18001bafb`). It returns TRUE at the first match, and FALSE at the end of the text. So `a.b.c` matches `*.c`. And `a.` matches `*.?`, because the rest `?` then meets the end of the text.
- Any other `*` matches the pattern after the `*` against the text from each unit on, starting at the current one (`KernelBase!0x18001baa0` to `KernelBase!0x18001bac4`). It returns TRUE at the first match. It returns FALSE when it reaches the end of the text, without trying the rest of the pattern there (`KernelBase!0x18001baa0` to `KernelBase!0x18001baa3`). So a pattern whose rest after a `*` is only spaces, such as `a* `, never matches. The call after the `*` skips the spaces and leaves an empty pattern, which matches only empty text. The loop never makes that call at the end of the text, and the end of the text rejects `*` followed by a space.

### Example pairs

The MDT column follows the steps above. The deployarr column is what `like` in `crates/deployarr-core/src/evaluate.rs` returns on `main` at commit `56a1b0f`. A text or pattern in code font keeps its spaces, so ` ab` starts with a space and `a ` ends with one.

| Text (`pszFile`) | Pattern (`pszSpec`) | MDT | deployarr | Step |
| --- | --- | --- | --- | --- |
| `A` and U+10400 | `a?` | FALSE | TRUE | [`?`](#a-question-mark-takes-one-utf-16-unit) |
| `A` and U+10400 | `a??` | TRUE | FALSE | [`?`](#a-question-mark-takes-one-utf-16-unit) |
| `ab` | `ab?` | TRUE | FALSE | [End of the text](#the-end-of-the-text) |
| empty | `?` | TRUE | FALSE | [End of the text](#the-end-of-the-text) |
| `ab` | `ab??` | FALSE | FALSE | [End of the text](#the-end-of-the-text) |
| `a` | `a**` | FALSE | TRUE | [End of the text](#the-end-of-the-text) |
| empty | `**` | FALSE | TRUE | [End of the text](#the-end-of-the-text) |
| empty | `?.?` | TRUE | FALSE | [End of the text](#the-end-of-the-text) |
| `a.` | `*.?` | TRUE | FALSE | [`*.`](#a-star-before-the-end-of-the-text) and [end of the text](#the-end-of-the-text) |
| `a.b` | `*.*` | TRUE | TRUE | [`*.*`](#a-star-before-the-end-of-the-text) |
| `ab` | `*.*` | TRUE | FALSE | [`*.*`](#a-star-before-the-end-of-the-text) |
| `a.b.c` | `*.c` | TRUE | TRUE | [`*.`](#a-star-before-the-end-of-the-text) |
| `ab` | `a* b` | TRUE | FALSE | [Spaces](#spaces-at-the-start-of-a-pattern) |
| ` ab` | ` ab` | FALSE | TRUE | [Spaces](#spaces-at-the-start-of-a-pattern) |
| `a ` | `a* ` | FALSE | TRUE | [Spaces](#spaces-at-the-start-of-a-pattern) |
| `b` | `a; b` | TRUE | FALSE | [Cut](#the-cut-at-each-semicolon) and [spaces](#spaces-at-the-start-of-a-pattern) |
| `b` | `a;b` | TRUE | FALSE | [Cut](#the-cut-at-each-semicolon) |
| `a;b` | `a;b` | FALSE | TRUE | [Cut](#the-cut-at-each-semicolon) |
| `abc` | `;` | FALSE | FALSE | [Cut](#the-cut-at-each-semicolon) and [an empty part](#an-empty-part-after-the-cut) |

### Files and tools for the wildcard rules

`KernelBase.dll` comes from the `winpe.wim` in [Sources](#sources), with the SHA-256 that the table in [Exports with code and forwarders](#exports-with-code-and-forwarders) gives. GNU `objdump` 2.42 disassembled `KernelBase!0x1800d4dd0` to `KernelBase!0x1800d4ef0` and `KernelBase!0x18001b890` to `KernelBase!0x18001bb17`. A Python model of `PathMatchSpecW` and the matcher, written from that listing, gave the same MDT column. A scratch test in a copy of `main` at commit `56a1b0f`, built with Rust 1.99.1, gave the deployarr column. Neither is in the repository, and `tools/re/winpe/reproduce.sh` does not repeat the disassembly.

## Process environment names

MDT's Set Task Sequence Variable step sets the variable in the script's own process environment too, with `oEnv(sVariable) = sNew`, where `oEnv` is the `PROCESS` environment of `WScript.Shell` (see [Where the script stores the variable](mdt-8456.md#where-the-script-stores-the-variable) in the MDT 8456 reference). The script passes the name as the step gives it, with no trim. This section records what that assignment does with an empty name and with a name that holds `=`.

The image checked is the `winpe.wim` in [Sources](#sources), version 10.0.26100.1, with `wshom.ocx` from the `WinPE-Scripting` package that [Sources](#sources) names. Other Windows builds were not checked, and neither was a full Windows install.

### The PROCESS environment object

- `wshom.ocx` serves `WScript.Shell`. Its type library, resource `TYPELIB` 1, describes the interfaces `IWshShell` and `IWshEnvironment`. `IWshShell` puts the get method of `Environment` at vtable offset 64. `IWshEnvironment` gives `Item` the member ID 0, with its get method at offset 56 and its put method at offset 64. It puts `Remove` at offset 96.
- `wshom!0x18000615c` turns the environment type into a number, with no regard to ASCII case. `SYSTEM` is 0, `USER` is 1, `VOLATILE` is 2, and `PROCESS` is 3. `wshom!0x18000cc90` calls it (`wshom!0x18000ccaf`), and for 3 builds an object whose vtable is at `wshom!0x1800138e8` (`wshom!0x18000cd44`). The vtable at `wshom!0x180013028` holds `wshom!0x18000cc90` at offset 64, where `IWshShell` puts the get method of `Environment`.
- The vtable at `wshom!0x1800138e8` holds `wshom!0x18000ce40` at offset 56 and `wshom!0x18000d570` at offset 64. `Remove` (`wshom!0x18000c6b0`) calls the method at offset 64 with a null value (`wshom!0x18000c6bd` to `wshom!0x18000c6c7`), which fits a put method that deletes the variable.
- The object's `Invoke` (`wshom!0x1800037f0`) passes the call to the method at offset 88 of its `ITypeInfo` (`wshom!0x180003899` to `wshom!0x1800038a5`). That this method is `ITypeInfo::Invoke`, which calls the put method at the offset the type library gives, is inferred from the order of the `ITypeInfo` methods. So VBScript's `oEnv(sVariable) = sNew` most likely reaches `wshom!0x18000d570` with the name and the value (inferred, because this page did not trace `vbscript.dll` or `oleaut32.dll`).

### What the put method does

- `wshom!0x18000d570` uses an empty string when the name is null (`wshom!0x18000d578` to `wshom!0x18000d582`). When the byte at `wshom!0x180019bf0` is not 0, it passes the name and the value to `SetEnvironmentVariableW` (`wshom!0x18000d586` to `wshom!0x18000d591`). When that call returns FALSE, the method returns the value of `GetLastError`, made into an HRESULT the way `HRESULT_FROM_WIN32` does it (`wshom!0x18000d59d` to `wshom!0x18000d5c3`, [HRESULT_FROM_WIN32 macro](https://learn.microsoft.com/en-us/windows/win32/api/winerror/nf-winerror-hresult_from_win32)). When the call returns TRUE, the method returns 0.
- `wshom!0x180002bf0` sets that byte to 1 when `GetVersionExA` reports a `dwPlatformId` of 2 (`wshom!0x180002c57`, `wshom!0x180002c81`, `wshom!0x180002cb2`). Microsoft's page names 2 `VER_PLATFORM_WIN32_NT` ([OSVERSIONINFOA](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-osversioninfoa)). `wshom!0x180002ba0` calls `wshom!0x180002bf0` when its second argument is 1 (`wshom!0x180002bb8`), which fits a `DllMain` that runs when the DLL loads. So WinPE takes the `SetEnvironmentVariableW` path (inferred). This page does not record the other path, `wshom!0x18000d6b4`.
- `kernel32.dll`'s `SetEnvironmentVariableW` (`kernel32!0x180045f30`) is a single jump through its import from `api-ms-win-core-processenvironment-l1-1-0.dll`. The API set schema names `kernelbase.dll` as the default host of `api-ms-win-core-processenvironment-l1-1`.
- `KernelBase.dll` exports `SetEnvironmentVariableW` with code at `KernelBase!0x18010ea90`. It counts the units of the name with `wcslen`, and those of the value, or 0 for a null value. It passes the name, the value, and both counts to `ntdll!RtlSetEnvironmentVar` with a null environment (`KernelBase!0x18010eaa5` to `KernelBase!0x18010eadb`). When the returned status is negative, it passes the status to `KernelBase!0x18004abd0` and returns FALSE (`KernelBase!0x18010eae9`, `KernelBase!0x18010eb05` to `KernelBase!0x18010eb0c`). `KernelBase!0x18004abd0` sets the last error to the result of `RtlNtStatusToDosError` for the status (`KernelBase!0x18004abd6` to `KernelBase!0x18004abe6`).

### The name check in ntdll

- `ntdll.dll` exports `RtlSetEnvironmentVar` with code at `ntdll!0x1800021f0`. It returns `0xC000000D` and changes nothing when the name has no units, or when its first unit is 0 (`ntdll!0x180002236` to `ntdll!0x180002243`, `ntdll!0x180002b1e`).
- It then reads each unit from the second on. It returns `0xC000000D` when one is 0 or `=` (`ntdll!0x180002249` to `ntdll!0x18000226f`). It never tests the first unit for `=`.
- After that, and a check of the value for a 0 unit, it looks the name up in the environment block and writes `name=value` there. Its only other failure is `0xC000009A`, when it cannot get a larger block. It makes no other test of the name. This comes from Ghidra's pseudocode of the whole function.
- Microsoft's page names `0xC000000D` `STATUS_INVALID_PARAMETER` and `0xC000009A` `STATUS_INSUFFICIENT_RESOURCES` ([NTSTATUS Values](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-erref/596a1078-e883-4972-9bbc-49e60bebca55)).
- `RtlNtStatusToDosError` (`ntdll!0x180040050`) looks the status up in a table of runs at `ntdll!0x1801860f0` and a table of codes at `ntdll!0x180184030` (`ntdll!0x1800400c7` to `ntdll!0x18004013f`). Read with that lookup, the tables map `0xC000000D` to 87, which Microsoft names `ERROR_INVALID_PARAMETER` ([System Error Codes (0-499)](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499-)). `HRESULT_FROM_WIN32` makes 87 into `0x80070057`, which Microsoft names `E_INVALIDARG` ([Common HRESULT Values](https://learn.microsoft.com/en-us/windows/win32/seccrypto/common-hresult-values)).

### Result for each process environment name

| Name that the script passes | Process environment | The put method returns |
| --- | --- | --- |
| Empty | Not set | `0x80070057` |
| Holds `=` after its first unit, such as `A=B`, `A=`, or ` =A` | Not set | `0x80070057` |
| Holds `=` only as its first unit, such as `=A` or `=` | Set | 0 |
| Not empty, with no `=` | Set | 0 |

- The last two rows assume that the process has the memory for a larger block.
- Microsoft's [ITypeInfo::Invoke](https://learn.microsoft.com/en-us/windows/win32/api/oaidl/nf-oaidl-itypeinfo-invoke) page says that `Invoke` returns `DISP_E_EXCEPTION` when the member returns an error HRESULT. VBScript then most likely raises a run-time error (inferred, because this page did not trace `vbscript.dll`). [Errors and the exit code](mdt-8456.md#errors-and-the-exit-code) in the MDT 8456 reference says what that error does to the step.
- Microsoft's [Environment Variables](https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables) page says only that a name cannot include `=`. In this image, a `=` as the first unit passes.

### Files and tools for the process environment

`kernel32.dll` and `KernelBase.dll` come from the `winpe.wim` in [Sources](#sources), with the SHA-256 that the table in [Exports with code and forwarders](#exports-with-code-and-forwarders) gives. `apisetschema.dll` is the file that `tools/re/winpe/reproduce.sh` reads.

| File | From | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `Windows\System32\ntdll.dll` | `winpe.wim` | 2,447,632 | `473a02e37fd071620029c844ed3df71646b18208d8806e33e00ddd72e908534f` |
| `amd64_microsoft-windows-scripting_31bf3856ad364e35_10.0.26100.1_none_455bfb7668e68c00\wshom.ocx` | x64 `WinPE-Scripting.cab` | 155,648 | `f37b3f8529909ce9f1d250267141de3145d9bf313e3ad4cd734dc0747087a08a` |

The version resource of `wshom.ocx` gives file version 5.812.10240.16384. 7-Zip 23.01 took the files from the CABs and the WIM. `rz-bin` 0.7.4 read the import and export tables and the version resource. `rizin` 0.7.4 disassembled the code. REA `decompile-all` with Ghidra 12.1.4 exported every function of `wshom.ocx` to pseudocode, and REA `decompile` with Ghidra 12.1.4 decompiled `ntdll!0x1800021f0`. The repository's `tools/re/winpe/winpe_dlls.py` read the API set schema. Short Python readers with `pefile` 2024.8.26 read the type library and the tables of `RtlNtStatusToDosError`. The readers are not in the repository. [WinPE in `tools/re/README.md`](../../tools/re/README.md#winpe) gives the steps that fetch the `WinPE-Scripting` package.

## GetStringTypeW letters and digits

MDT's variable store checks each unit of a variable name with `iswalnum` from `msvcr120.dll`. For a unit from U+0100 on, that `iswalnum` calls `GetStringTypeW` for the unit's `CT_CTYPE1` type and keeps the bits `C1_UPPER`, `C1_LOWER`, `C1_DIGIT`, and `C1_ALPHA` (see [Variables](mdt-8450-binaries.md#variables) in the MDT 8450 binaries reference). This section records where `GetStringTypeW` in this image gets that type, and which units have one of those bits.

The image checked is the `winpe.wim` in [Sources](#sources), version 10.0.26100.1. Other Windows builds were not checked, and neither was a full Windows install.

### Where the type comes from

- `kernel32.dll`'s `GetStringTypeW` (`kernel32!0x180039f30`) is a single jump through its import from `api-ms-win-core-string-l1-1-0.dll`. The API set schema names `kernelbase.dll` as the default host of `api-ms-win-core-string-l1-1`.
- `KernelBase.dll` exports `GetStringTypeW` with code at `KernelBase!0x180084ad0`. For `CT_CTYPE1`, which is 1 (`KernelBase!0x180084b0c`), it looks each unit up in the table at the pointer at `KernelBase!0x180354888` (`KernelBase!0x180084b1d` to `KernelBase!0x180084b69`):
  1. It reads the 16-bit word that the unit's high byte numbers, and halves it.
  2. It adds bits 4 to 7 of the unit, and reads the 16-bit word that the sum numbers. That word is a byte offset from the table's start.
  3. It reads the byte at that offset plus the unit's low 4 bits.
  4. That byte numbers a 6-byte entry in the table at the pointer at `KernelBase!0x180354880`. The entry's first 16-bit word is the type.
- The function reads no locale. Microsoft's page says that it does not use the locale parameter of `GetStringTypeA` ([GetStringTypeW](https://learn.microsoft.com/en-us/windows/win32/api/stringapiset/nf-stringapiset-getstringtypew)).
- `KernelBase!0x1800fa638`, which also sets the pointers in [Where the case table comes from](#where-the-case-table-comes-from), calls `RtlGetLocaleFileMappingAddress` when the byte at `KernelBase!0x180355a18` is zero (`KernelBase!0x1800fa6ba` to `KernelBase!0x1800fa6d5`). It adds the 32-bit value at the start of the mapping to the mapping's address. It stores that address plus 4 at `KernelBase!0x180354880`. It stores that address plus 2 plus the 16-bit word at that address plus 2 at `KernelBase!0x180354888` (`KernelBase!0x1800fa6e9` to `KernelBase!0x1800fa70a`). A scan of the code in `KernelBase.dll` for RIP-relative operands finds no other write to these two pointers.
- `ntdll!RtlGetLocaleFileMappingAddress` (`ntdll!0x1800e8f40`) gets the mapping from the system call `NtInitializeNlsFiles` the first time it runs (`ntdll!0x1800e8f82`). `ntoskrnl.exe` holds the text `\SystemRoot\System32\locale.nls` at `ntoskrnl!0x140ae2320`. The `UNICODE_STRING` at `ntoskrnl!0x140ad8388` has that text as its buffer, and `ntoskrnl!0x1408eaf22` loads the address of that `UNICODE_STRING`. That the system call maps this file, from its first byte, is inferred. This page did not trace the path from the system call, and the layout below fits that reading.
- `Windows\System32\locale.nls` starts with the 32-bit value `0x20`. The 16-bit word at byte `0x22` is `0x368`. Read with the steps above, every unit from U+0000 to U+007F has `C1_ALPHA` or `C1_DIGIT` when it is an ASCII letter or digit, and neither bit when it is not. `A` has the type `0x381`, `a` has `0x382`, `0` has `0x284`, the space has `0x248`, and `_` and `-` have `0x210`. Microsoft's page gives `C1_UPPER` as `0x0001`, `C1_LOWER` as `0x0002`, `C1_DIGIT` as `0x0004`, `C1_SPACE` as `0x0008`, `C1_PUNCT` as `0x0010`, `C1_BLANK` as `0x0040`, `C1_XDIGIT` as `0x0080`, `C1_ALPHA` as `0x0100`, and `C1_DEFINED` as `0x0200` ([GetStringTypeW](https://learn.microsoft.com/en-us/windows/win32/api/stringapiset/nf-stringapiset-getstringtypew)).

### Which units have a letter or digit bit

The table gives the type of some units from U+0100 on, with only `C1_UPPER`, `C1_LOWER`, `C1_DIGIT`, and `C1_ALPHA` kept. That is the value `msvcr120.dll`'s `iswalnum` returns for the unit.

| Unit | Unicode name | Type, those bits only |
| --- | --- | --- |
| U+0100 | LATIN CAPITAL LETTER A WITH MACRON | `0x0101` |
| U+0131 | LATIN SMALL LETTER DOTLESS I | `0x0102` |
| U+03A9 | GREEK CAPITAL LETTER OMEGA | `0x0101` |
| U+0416 | CYRILLIC CAPITAL LETTER ZHE | `0x0101` |
| U+05D0 | HEBREW LETTER ALEF | `0x0100` |
| U+0627 | ARABIC LETTER ALEF | `0x0100` |
| U+3042 | HIRAGANA LETTER A | `0x0100` |
| U+4E00 | CJK UNIFIED IDEOGRAPH-4E00 | `0x0100` |
| U+AC00 | HANGUL SYLLABLE GA | `0x0100` |
| U+FF21 | FULLWIDTH LATIN CAPITAL LETTER A | `0x0101` |
| U+2160 | ROMAN NUMERAL ONE | `0x0100` |
| U+0660 | ARABIC-INDIC DIGIT ZERO | `0x0004` |
| U+FF10 | FULLWIDTH DIGIT ZERO | `0x0004` |
| U+0300 | COMBINING GRAVE ACCENT | `0x0000` |
| U+2014 | EM DASH | `0x0000` |

- 47,900 of the 63,232 units from U+0100 to U+FFFF outside U+D800 to U+DFFF have at least one of the four bits.
- Below U+0100, 130 units have at least one of them. They are the 62 ASCII letters and digits, the 62 units from U+00C0 to U+00FF other than U+00D7 and U+00F7, and U+00AA, U+00B2, U+00B3, U+00B5, U+00B9, and U+00BA. `msvcr120.dll`'s `iswalnum` does not call `GetStringTypeW` below U+0100.
- None of the 2,048 units from U+D800 to U+DFFF has one. So neither unit of a character above U+FFFF has one, because UTF-16 stores such a character as two units from that range.

### Files and tools for the letter and digit types

`kernel32.dll` and `KernelBase.dll` are in the table in [Exports with code and forwarders](#exports-with-code-and-forwarders). `ntoskrnl.exe` is in the table in [Files and tools](#files-and-tools). `ntdll.dll` is in the table in [Files and tools for the process environment](#files-and-tools-for-the-process-environment). `Windows\System32\locale.nls` comes from the `winpe.wim` in [Sources](#sources). It is 861,992 bytes, and its SHA-256 is `7c21b2ac05e5c3d141c5c0d357e1c0b6cb372bbe30a1b27131f902f5b8dff1de`.

7-Zip 23.01 took the files from the WIM. `rizin` 0.7.4 disassembled the code, and `rz-bin` 0.7.4 read the strings of `ntoskrnl.exe`. A short Python reader applied the steps above to `locale.nls` for every unit from U+0000 to U+FFFF. It is not in the repository.

## Virtio drivers

The lab gives every VM a `virtio-blk-pci` disk, and its UEFI VMs a `virtio-net-pci` network device ([Test lab](../roadmap.md#test-lab)). The PCI hardware IDs of a virtio device, and its compatible IDs that name a vendor, start with `PCI\VEN_1AF4`. Its other compatible IDs name only the class code, as `PCI\CC_ccsspp` and `PCI\CC_ccss` ([Identifiers for PCI devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/identifiers-for-pci-devices#reporting-compatible-ids)). In QEMU 10.2.1, [`hw/virtio/virtio-blk-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-blk-pci.c#L78) gives the disk the class `PCI_CLASS_STORAGE_SCSI` at line 78, and [`hw/virtio/virtio-net-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-net-pci.c#L76) gives the network device the class `PCI_CLASS_NETWORK_ETHERNET` at line 76. [`include/hw/pci/pci_ids.h`](https://github.com/qemu/qemu/blob/v10.2.1/include/hw/pci/pci_ids.h#L20) defines them as `0x0100` at line 20 and `0x0200` at line 33. So the disk's class-code IDs start with `PCI\CC_0100`, and the network device's start with `PCI\CC_0200`. This section records whether an INF file in this image names a `PCI\VEN_1AF4` ID or one of those class-code IDs. The M3 TPM runs use a boot image built from this `winpe.wim` ([M3](../roadmap.md#m3-bare-metal-deployment-from-boot-media)).

- The image holds 1,010 files whose names end in `.inf`. 338 are in `Windows\INF`, 326 are in `Windows\System32\DriverStore\FileRepository`, and 346 are elsewhere, most of them under `Windows\WinSxS`. 1,000 have a UTF-16 byte order mark, and 10 are 8-bit text.
- No INF file in the image names a `PCI\VEN_1AF4` ID. None names `VEN_1AF4` with another bus prefix, or `SUBSYS_xxxx1AF4`. None names a class-code ID that starts with `PCI\CC_0100` or `PCI\CC_0200`. The class-code search reads such IDs, because the image has INF files that name the AHCI class `PCI\CC_010601`. Base WinPE therefore has no inbox driver for the lab's virtio disk or network device.
- As a control, the same search found the e1000 ID `PCI\VEN_8086&DEV_100E` in three files, the copies of `nete1g3e.inf` in `Windows\INF`, in the driver store, and under `Windows\WinSxS`. QEMU's `e1000` device, which the lab's BIOS VM has, reports that ID. In QEMU 10.2.1, [`hw/net/e1000.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1695) sets the vendor ID `PCI_VENDOR_ID_INTEL` at line 1695, and gives the `e1000` device `E1000_DEV_ID_82540EM` at [lines 1730 and 1731](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1730-L1731). [`hw/net/e1000x_regs.h`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000x_regs.h#L43) defines that as `0x100E` at line 43. The control shows that the search decoded the files.
- The search reads INF files only. A driver installed without an INF in the image would escape it. This page records no such driver.

### Files and tools for the virtio search

The image read is the `winpe.wim` in [Sources](#sources). `tools/re/virtio-inf/reproduce.sh` repeats the search with its `winpe` source. It runs `tools/re/winpe/reproduce.sh` to get the file, then unpacks every `.inf` file with 7-Zip 23.01 and reads them with Python 3.13.18. See [Virtio INF search in `tools/re/README.md`](../../tools/re/README.md#virtio-inf-search). A second reader, written separately, decoded each file with `iconv` and searched it with `grep`. It found the same three control files and no file that holds `1af4` in any case.

The pages for the other images the lab uses are [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](windows-server-2025-eval-26100.1742.md), [Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference](windows-11-24h2-consumer-esd-26100.4349.md), and [Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference](windows-10-22h2-consumer-esd-19045.3803.md).

## What changes in deployarr

1. The [Agent](../architecture/agent.md#agent) section says it is not yet checked whether base WinPE includes `tbs.dll`. It does not. Replace that sentence with this result, and drop the `tbs.dll` half of the M3 check in the [roadmap](../roadmap.md#m3-bare-metal-deployment-from-boot-media).
2. Without `tbs.dll`, `Tbsi_GetDeviceInfo` cannot run in base WinPE. The [readiness check](../architecture/readiness-check.md#readiness-check) fails a fact that it cannot read. Its TPM 2.0 check fails by default only for a Windows 11 image. For a Windows 10 image and a Server image, the TPM check warns by default instead. This item offers two ways to read the TPM version without `tbs.dll`. [TPM version](../architecture/agent.md#tpm-version) takes the first one:
   - Map the TPM device's hardware ID to a TPM version, with the IDs in [tbs.dll](#tbsdll). The agent already collects every device's hardware IDs with SetupAPI. Keep `Tbsi_GetDeviceInfo` for a boot image that has `tbs.dll`. The architecture takes this option. It also reads each device's compatible IDs, and it counts a device only when the device has started with no problem code. In base WinPE, the TPM version is then unknown only in the cases that the table in TPM version lists. Nobody has checked whether every firmware TPM reports one of these IDs. The M3 check on the UEFI VM and the real PC can confirm it. Nobody has checked whether `tpm.sys` starts in base WinPE either. If it does not, no device counts, and every PC reads unknown there, so a Windows 11 image's default TPM check fails. The M3 check tests that too.
   - Add `WinPE-WMI` and `WinPE-SecureStartup` to the boot image. Only DISM can add them, so a Linux server needs a base image serviced on Windows, as the PowerShell components do. See [Boot image](../architecture/boot-image.md#boot-image). The architecture does not take this option. Reading the TPM version requires neither component.
3. Load `tbs.dll` with `LoadLibraryExW`, not through the import table or the delay-load import table. The import check that #23 builds reads both tables, so an import of `tbs.dll` in either one fails it.
4. Record the matching rule from [The list file](#the-list-file) in the Agent section, next to the CI check.
5. [Directory join](../architecture/directory-join.md#directory-join) says that base WinPE's list file holds `netapi32.dll`. Add that base WinPE's `netapi32.dll` forwards `DsRoleGetPrimaryDomainInformation` and `DsRoleFreeMemory` to `dsrole.dll`, and that the list file holds `dsrole.dll` too. Cite [Exports with code and forwarders](#exports-with-code-and-forwarders).
6. [How the agent reaches BitLocker](../architecture/bitlocker.md#how-the-agent-reaches-bitlocker) names `CoCreateInstance` and says that the list file holds `ole32.dll`. Add that base WinPE's `ole32.dll` forwards `CoCreateInstance` to the API set `api-ms-win-core-com-l1-1-0`, whose default host is `combase.dll`, and that the API set and `combase.dll` both pass the list file's rule. Cite [Exports with code and forwarders](#exports-with-code-and-forwarders).
7. [Windows Update](../architecture/windows-update.md#windows-update) says that `ole32.dll` exports `CoCreateInstance`. In base WinPE, `ole32.dll` forwards it to `api-ms-win-core-com-l1-1-0`, whose default host is `combase.dll`. Say so, and cite [Exports with code and forwarders](#exports-with-code-and-forwarders).
8. [Conditions](../architecture/task-sequence-engine.md#conditions) says that the MDT 8450 binaries reference does not record which letters `PathMatchSpecW` matches in any case. Replace that with the result of [PathMatchSpecW letter case](#pathmatchspecw-letter-case) for this image, and cite MDT's call at `TsCore!0x1801aa078`. Say that the result rests on the short path of `LCMapStringEx` with the case table loaded, and that other Windows builds were not checked.
9. [#402](https://github.com/Tsukidy/deployarr/issues/402) asks the owner to choose the case rule of `Like`. Give the owner what each choice means on this image, from [What it matches](#what-it-matches). The counts hold only when `LCMapStringEx` takes its short path with the `l_intl.nls` case table loaded. With the table pointer null, `PathMatchSpecW` matches only `A` to `Z` with `a` to `z`. This page does not record whether base WinPE loads the table.
   - Keep folding by `char::to_lowercase`. `Like` then matches every pair that `PathMatchSpecW` matches here, and 215 more from U+0000 to U+FFFF, such as `k` with the Kelvin sign U+212A. `Like` compares `char` values, not UTF-16 units (`crates/deployarr-core/src/evaluate.rs`, `like` and `eq_ignore_case`). So `char::to_lowercase` also matches letters above U+FFFF, such as U+10400 with U+10428. This page does not record what `PathMatchSpecW` does with them. Conditions names that departure.
   - Match only `A` to `Z` with `a` to `z`, as the rule from `Equals` to `GreaterEqual` does. With the table loaded, `Like` then misses 947 pairs that `PathMatchSpecW` matches here, such as `Ä` with `ä` and `Σ` with `σ`, and Conditions names that departure. With the table pointer null, this choice matches what `PathMatchSpecW` matches.
   - Follow this image's case table. `deployarr-core` then carries the 973 changed units as data, and must still choose a rule for characters above U+FFFF and for the double-byte step, whose results this page does not record.
10. [Conditions](../architecture/task-sequence-engine.md#conditions), in the MDT importer rules that the owner chose on [#340](https://github.com/Tsukidy/deployarr/issues/340#issuecomment-7015289761), says "The reference does not record what `PathMatchSpecW` does with an empty pattern, so MDT's result is not recorded." Replace that sentence with the result from [PathMatchSpecW with an empty pattern](#pathmatchspecw-with-an-empty-pattern). On this image, MDT's Variable Like against a Value that expands to empty text is TRUE for every variable value, an unset variable included. Cite that section and MDT's call at `TsCore!0x1801aa078`. Say that the result is inferred because it rests on pointers that cannot be null, and that other Windows builds were not checked.
11. In `deployarr-core`, a `Var` `Like` whose Value substitutes to empty text when the condition runs is true only for empty text. The `Var` evaluator's `Like` arm calls `like` with the substituted Value, and `like` returns true for an empty pattern only when the text is empty (`crates/deployarr-core/src/evaluate.rs`, `like`). Its unit test `like_backtracks_over_stars` asserts `!like("a", "")`. MDT gives TRUE for any text. [Conditions](../architecture/task-sequence-engine.md#conditions) says only "`Like` against empty text is not an error" and names no result. Choose one of these:
   - Follow MDT. A `Var` `Like` whose Value substitutes to empty text then matches any text, the empty text included.
   - Keep the rule. Name it in Conditions as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.
12. The MDT importer rule from [#340](https://github.com/Tsukidy/deployarr/issues/340#issuecomment-7015289761) for a Variable Like with an empty `Value` sets `enabled` to false on the node, and its note says that MDT's result is not recorded. Four texts in [Conditions](../architecture/task-sequence-engine.md#conditions) rest on that and become stale: the rule text "No known deployarr test gives MDT's result", the note text "For a Variable Like, the note also says that MDT's result for an empty Like pattern is not recorded", the reason "MDT's result for a Variable Like with an empty pattern is not recorded, so these rules name no stand-in for it", and the departure "For a Variable Like, MDT may run the step or group on some PCs, because its result is not recorded". Whether the rule itself changes is the owner's call. For example, MDT's result now matches a condition that is always true, such as a `Var` `Like` with the pattern `*`, which `like` makes true for any scalar or unset variable (`crates/deployarr-core/src/evaluate.rs`, `var` and `like`).
13. The [Conditions](mdt-8450-binaries.md#conditions) table row in `docs/research/mdt-8450-binaries.md` that starts "MDT reports a Variable comparison against an empty Value as an error" ends with "For Like, the note also says that MDT's result for an empty pattern is not recorded." Change that row to follow whatever the owner decides in item 12.
14. `like` in `crates/deployarr-core/src/evaluate.rs` treats `;` as a character that matches only itself. `PathMatchSpecW` cuts the pattern at each `;` and matches when any part matches. So the text `b` matches the pattern `a;b` in MDT and not in deployarr, and the text `a;b` matches the pattern `a;b` in deployarr and not in MDT. See [The cut at each semicolon](#the-cut-at-each-semicolon) and [Example pairs](#example-pairs). Choose one of these:
    - `Like` follows the cut.
    - Keep the rule. Name it in [Conditions](../architecture/task-sequence-engine.md#conditions) as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.

    `Registry` `Like` calls the same `like` (`difference_registry_like_matches_wildcards`), so either choice reaches it too.
15. `like` in `crates/deployarr-core/src/evaluate.rs` compares a space like any other character. `PathMatchSpecW` skips U+0020 at the start of each part, and right after each `*` or `*.`. So the text `ab` matches the pattern `a* b` in MDT and not in deployarr. The text ` ab` matches the pattern ` ab`, and the text `a ` matches the pattern `a* `, in deployarr and not in MDT. See [Spaces at the start of a pattern](#spaces-at-the-start-of-a-pattern) and [Example pairs](#example-pairs). Choose one of these:
    - `Like` skips the spaces as `PathMatchSpecW` does.
    - Keep the rule. Name it in [Conditions](../architecture/task-sequence-engine.md#conditions) as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.

    `Registry` `Like` calls the same `like` (`difference_registry_like_matches_wildcards`), so either choice reaches it too.
16. `like` in `crates/deployarr-core/src/evaluate.rs` works on `char` values, so its `?` takes a whole character above U+FFFF. `PathMatchSpecW`'s `?` takes one UTF-16 unit, half of such a character. So the text `A` followed by U+10400 matches the pattern `a?` in deployarr, and the pattern `a??` in MDT. See [A question mark takes one UTF-16 unit](#a-question-mark-takes-one-utf-16-unit) and [Example pairs](#example-pairs). Choose one of these:
    - `Like` follows the step. Its `?` then takes one UTF-16 unit. Item 9 says that this page does not record how `PathMatchSpecW` matches the letter case of a character above U+FFFF.
    - Keep the rule. Name it in [Conditions](../architecture/task-sequence-engine.md#conditions) as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.

    `Registry` `Like` calls the same `like` (`difference_registry_like_matches_wildcards`), so either choice reaches it too.
17. At the end of the text, `like` in `crates/deployarr-core/src/evaluate.rs` matches the rest of the pattern only when it holds only `*`. `PathMatchSpecW` matches it only when it is empty, `*`, `?`, `*.*`, `*.?`, `?.*`, or `?.?`. So in MDT and not in deployarr, a `?` can match nothing at the end. The text `ab` matches the pattern `ab?`, empty text matches `?` and `?.?`, and the text `a.` matches `*.?`. In deployarr and not in MDT, the text `a` matches the pattern `a**`, and empty text matches `**`. See [The end of the text](#the-end-of-the-text) and [Example pairs](#example-pairs). Choose one of these:
    - `Like` follows the end of the text rule.
    - Keep the rule. Name it in [Conditions](../architecture/task-sequence-engine.md#conditions) as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.

    `Registry` `Like` calls the same `like` (`difference_registry_like_matches_wildcards`), so either choice reaches it too.
18. `like` in `crates/deployarr-core/src/evaluate.rs` matches the pattern `*.*` only when the text holds a `.`. `PathMatchSpecW` returns TRUE for a `*.*` that ends the pattern whatever the text. So the text `ab` matches the pattern `*.*` in MDT and not in deployarr. See [A star before the end of the text](#a-star-before-the-end-of-the-text) and [Example pairs](#example-pairs). The pairs show no other departure for `*.`, apart from the end of the text in item 17. Choose one of these:
    - `Like` follows the `*.*` rule.
    - Keep the rule. Name it in [Conditions](../architecture/task-sequence-engine.md#conditions) as a departure from MDT, and add a `difference_` test for it in `crates/deployarr-core/tests/conditions.rs`.

    `Registry` `Like` calls the same `like` (`difference_registry_like_matches_wildcards`), so either choice reaches it too.
19. The test `mdt_var_like_matches_star_and_question_mark` in `crates/deployarr-core/tests/conditions.rs` holds the case `("", "?", false)` as MDT's result. By [The end of the text](#the-end-of-the-text), MDT gives TRUE for empty text and the pattern `?`. With the owner's choice for item 17, either change the case to `true`, or move it to a `difference_` test.
20. [Conditions](../architecture/task-sequence-engine.md#conditions) names the step for double-byte code pages as a case where `Like` departs from MDT. It says that `PathMatchSpecW` requires the marked unit and the next one to match exactly, in the same letter case. Add that when the marked unit is the last unit of the pattern part, and the text unit that matched it is the last unit of the text, `PathMatchSpecW` steps past both terminators and reads on, so MDT's result is not recorded. Cite [A step for double-byte code pages](#a-step-for-double-byte-code-pages). `like` in `crates/deployarr-core/src/evaluate.rs` needs no change. deployarr has no such step, and this page records no MDT result for it to follow.
21. The [#365](https://github.com/Tsukidy/deployarr/issues/365) rule's departure text in [Core data shapes](../architecture/core-data-shapes.md#core-data-shapes) makes no claim about MDT's result for an empty variable name, a name that holds `=`, or a name with a letter outside ASCII. [Process environment names](#process-environment-names) and [GetStringTypeW letters and digits](#getstringtypew-letters-and-digits) record the part of that result that comes from Windows on this image. The list after the table in [MDT faults that deployarr fixes](mdt-8456.md#mdt-faults-that-deployarr-fixes) in the MDT 8456 reference gives the points that a later pull request can state there. In the same pull request, make the updates to [Conditions](../architecture/task-sequence-engine.md#conditions) and to the #365 rule's trim bullet that the `msvcr120.dll` row in [What changes in deployarr](mdt-8450-binaries.md#what-changes-in-deployarr) of the MDT 8450 binaries reference lists.
22. The virtio bullet in [Test lab](../roadmap.md#test-lab) says that the lab's releases have no inbox virtio drivers, as an inference, and that nobody has read the INF files. The M3 TPM runs boot WinPE built from this `winpe.wim`, on UEFI VMs with a virtio disk and a virtio network device. Add to that bullet that no INF file in this `winpe.wim` names a `PCI\VEN_1AF4` ID, so a boot image built from it sees the virtio devices only with drivers added, from the lab driver folder before M6 and from the driver library from M6 on. Cite [Virtio drivers](#virtio-drivers). The roadmap pull request that follows #615 makes this change.

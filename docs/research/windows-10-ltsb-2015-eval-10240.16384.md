# Windows 10 Enterprise 2015 LTSB evaluation ISO 10240.16384 reference

This page records which DLLs and API sets the full OS of Windows 10 build 10240 provides. The source is Microsoft's English Windows 10 Enterprise 2015 LTSB evaluation ISO, `10240.16384.150709-1700.TH1_CLIENTENTERPRISE_S_EVAL_X64FRE_EN-US.ISO`. [Supported Windows releases](../architecture/supported-windows-releases.md#supported-windows-releases) installs client editions from build 10240 up, and `deployarr-agent` also runs in the full OS after the image is applied. [windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt](windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt) lists the names that the ISO's one edition has. Use this page when you add an import to the agent. The page about build 14393 is [Windows Server 2016 evaluation ISO 14393 refresh reference](windows-server-2016-eval-14393-refresh.md).

## Sources

- The file is at `https://download.microsoft.com/download/6/2/4/624ECF83-38A6-4D64-8758-FABC099503DC/10240.16384.150709-1700.TH1_CLIENTENTERPRISE_S_EVAL_X64FRE_EN-US.ISO`. On 2026-12-09, the same path on `http://care.dlservice.microsoft.com/dl/download/` redirected there through two HTTP 302 responses.
- The file is 3,696,842,752 bytes, and its SHA-256 is `94695bc18179d9f9111b36805111594b7537c965d45f72b319485e95d438f571`. The hash covers the whole file. The server reported a last-modified date of 2025-01-17 and the `ETag` `"0xB7E228BEF59CDD7E0AD58C2A66B0CEA955B49CD7D2D28CB9FCFAE002AAC15927"`.
- No Microsoft page found on 2026-12-09 links to this file. A web search for its name found a third-party page and no Microsoft page. The file comes from Microsoft's own download server all the same, so this page treats it as Microsoft's media.
- No other build 10240 media from Microsoft was found. The Windows 10 Media Creation Tool catalog that [Windows images](../../tools/re/README.md#windows-images) reads lists build 19045 only.
- The ISO's `sources/install.wim` is 3,183,049,315 bytes, and its SHA-256 is `4a6dcee602d30191b28749bfd327afa93290d46ae2589d04d8eab3a9ad90af54`. Every finding on this page comes from this file.
- 7-Zip 23.01 read the ISO and the WIM. Python 3.13.18 read the WIM's XML and the API set schema.
- `tools/re/full-os/reproduce.sh` repeats the download, the checks, and the list. See [Full OS in `tools/re/README.md`](../../tools/re/README.md#full-os). A second build took the module names from 7-Zip's own file filter, not from the script's listing parser, and parsed the schema with separate code. It produced the same list file, byte for byte, with SHA-256 `4b17c776db2769825d8014cb2d3e9969d6356895c1856ebffb28634b72677bfd`.

## Image

- The WIM's XML describes one image, `Windows 10 Enterprise 2015 LTSB Evaluation`, with edition `EnterpriseSEval`, installation type `Client`, and `ARCH` 9. Its version is 10.0.10240 with `SPBUILD` 16384 and `SPLEVEL` 0.
- The image has 18,074 component manifests under `Windows\WinSxS\Manifests`. 16,238 of them have version 10.0.10240.16384, and none has a higher `10.0.10240.x` version. The image therefore carries no cumulative update (inferred from those versions).
- [Supported Windows releases](../architecture/supported-windows-releases.md#supported-windows-releases) puts this image in the installed set, because its installation type is `Client` and its build is 10240.
- The ISO holds one edition, so the list covers that edition only. Build 10240 has other client editions, such as Home and Pro, and this page does not record their modules or whether LTSB is the smallest edition. A module in this list can be missing from another build 10240 edition (inferred).
- The owner accepted this LTSB evaluation list as the build 10240 list, with that gap recorded. See the [owner's answer on issue #556](https://github.com/Tsukidy/deployarr/issues/556#issuecomment-7570871740). The list may not match Home or Pro at build 10240.

## Modules in System32

- The list counts the files at the top level of `Windows\System32` that end in `.dll` or `.drv`, as the [WinPE list](winpe-10.1.26100.9457.md#modules-in-system32) does. It leaves out subfolders and other file types.
- The image has 2,718 such files. The `.drv` files are `msacm32.drv`, `wdmaud.drv`, and `winspool.drv`.

## API sets

- `Windows\System32\apisetschema.dll` has SHA-256 `372e090c3f686fa71678bf8faf84fc420515d0411cf933220764b80ceaac870c`. Its `.apiset` section holds API set schema version 6, the version the WinPE schema has ([API sets](winpe-10.1.26100.9457.md#api-sets)). The schema has 626 entries. 297 names start with `api-` and 329 start with `ext-`.
- 537 entries resolve, because their default host is a module in the image. 89 do not. 79 have no host. 9 have a kernel-mode `.sys` host. One names `ntdsa.dll`, which `System32` lacks.
- In all 626 entries, the hashed length ends at the last hyphen, as in the WinPE schema. Each of the 626 values in the schema's hash table is the hash of that prefix, and none is the hash of a full name. So the WinPE rule, which cuts an `api-` or `ext-` name at its last hyphen, holds for this schema too (inferred from the hashed length and the hash table, as for WinPE).

## The list file

- [windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt](windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt) holds 3,255 names, one per line, in lower case, sorted, with LF line ends. They are the 2,718 modules and the 537 resolvable API sets, each API set with `.dll` added.
- The rule in [The list file](winpe-10.1.26100.9457.md#the-list-file) of the WinPE page applies unchanged. Lower-case the import name, cut an `api-` or `ext-` name at its last hyphen, and compare other names whole.
- Under that rule, 218 of the 1,380 names in base WinPE's list match no name in this list. 85 are modules, such as `cabapi.dll`, `cimfs.dll`, and `credprovslegacy.dll`. 133 are API sets, such as `api-ms-win-core-apiquery-l2-1-0.dll` and `api-ms-win-core-commandlinetoargv-l1-1-0.dll`. An agent import of one of them passes today's check and would fail on Windows 10 build 10240 (inferred).
- With the [Windows Server 2016 list](windows-server-2016-eval-14393-refresh.md#the-list-file), 261 names in base WinPE's list match no name in at least one of the two full-OS lists, and 184 match no name in either.
- The list holds each module that `docs/architecture.md` names for the agent or for the components it creates. These are `cfgmgr32.dll`, `combase.dll`, `dsrole.dll`, `kernel32.dll`, `netapi32.dll`, `ole32.dll`, `oleaut32.dll`, `tbs.dll`, and `wuapi.dll`. `api-ms-win-core-synch-l1-2-0.dll`, which `docs/architecture.md` also names, matches the stored `api-ms-win-core-synch-l1-2-1` by the rule.
- The check covers module names only, as the WinPE list does. A module that the list holds can still lack a function that a later build added.
- The list covers this ISO as Microsoft ships it. Other build 10240 media needs its own page and list.

## What changes in deployarr

1. [Agent](../architecture/agent.md#agent) says that no check covers the agent's imports in the full OS of Windows 10 build 10240, and links #556. Make the import check read this list as well as base WinPE's, and fail on an import that either list lacks, by the same rule. The failure names the list that lacks the name. Describe the check there in place of that sentence.
2. Add the full-OS import check to the M3 scope in the [roadmap](../roadmap.md#m3-bare-metal-deployment-from-boot-media), where the Windows 10 installs arrive.
3. Say in Agent that the build 10240 list comes from the Enterprise 2015 LTSB evaluation edition, the only build 10240 media found on Microsoft's servers, and that no list covers Home, Pro, or Education at build 10240.

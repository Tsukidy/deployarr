# Windows Server 2016 evaluation ISO 14393 refresh reference

This page records which DLLs and API sets the full OS of Windows Server 2016 provides. The source is Microsoft's English Windows Server 2016 evaluation ISO, `Windows_Server_2016_Datacenter_EVAL_en-us_14393_refresh.ISO`. [Supported Windows releases](../architecture/supported-windows-releases.md#supported-windows-releases) installs Server editions from build 14393 up, and `deployarr-agent` also runs in the full OS after the image is applied. [windows-server-2016-eval-14393-refresh-x64-dlls.txt](windows-server-2016-eval-14393-refresh-x64-dlls.txt) lists the names that every edition in the ISO has. Use this page when you add an import to the agent. The page about build 10240 is [Windows 10 Enterprise 2015 LTSB evaluation ISO 10240.16384 reference](windows-10-ltsb-2015-eval-10240.16384.md).

## Sources

- The link is `https://go.microsoft.com/fwlink/p/?LinkID=2195174`, the one that [Windows images](../../tools/re/README.md#windows-images) reads. On 2026-12-09 it redirected with HTTP 301 to `https://software-static.download.prss.microsoft.com/pr/download/Windows_Server_2016_Datacenter_EVAL_en-us_14393_refresh.ISO`.
- The file is 6,972,221,440 bytes, and its SHA-256 is `1ce702a578a3cb1ac3d14873980838590f06d5b7101c5daaccbac9d73f1fb50f`. The hash covers the whole file. The server reported a last-modified date of 2018-05-15 and the `ETag` `"0x1BF289B41569AADEBAC45B9FDDA8C1890983D602B78B88F140A2A7AB2EDFC2AE"`.
- The ISO's `sources/install.wim` is 6,023,286,832 bytes, and its SHA-256 is `b4de15a09b3ef73c37584ab92da11549c346a4f740515059a475a1944cbaa147`. Every finding on this page comes from this file.
- 7-Zip 23.01 read the ISO and the WIM. Python 3.13.18 read the WIM's XML and the API set schema.
- `tools/re/full-os/reproduce.sh` repeats the download, the checks, and the list. See [Full OS in `tools/re/README.md`](../../tools/re/README.md#full-os). A second build took the module names from 7-Zip's own file filter, not from the script's listing parser, and parsed the schema with separate code. It produced the same list file, byte for byte, with SHA-256 `89aeebad574d93865dc7f6c4f85701914a333de55441a0e047c4d729255ea261`.

## Images

- The WIM's XML describes four images. Each has `ARCH` 9 and version 10.0.14393 with `SPBUILD` 0 and `SPLEVEL` 0.

  | Index | `NAME` | `EDITIONID` | `INSTALLATIONTYPE` |
  | --- | --- | --- | --- |
  | 1 | `Windows Server 2016 SERVERSTANDARDCORE` | `ServerStandardEval` | `Server Core` |
  | 2 | `Windows Server 2016 SERVERSTANDARD` | `ServerStandardEval` | `Server` |
  | 3 | `Windows Server 2016 SERVERDATACENTERCORE` | `ServerDatacenterEval` | `Server Core` |
  | 4 | `Windows Server 2016 SERVERDATACENTER` | `ServerDatacenterEval` | `Server` |

- The XML's `SPBUILD` is 0, but the images carry updates. In each image, the highest `10.0.14393.x` version among the component manifests under `Windows\WinSxS\Manifests` is 10.0.14393.693. Image 1 has 323 manifests with that version, and image 2 has 562. So the images match OS build 14393.693, not the build 14393.0 of the first release (inferred from those versions). This page does not record the modules of an image without those updates.
- [Supported Windows releases](../architecture/supported-windows-releases.md#supported-windows-releases) puts all four images in the installed set, because their installation types are `Server` and `Server Core` and their build is 14393.

## Modules in System32

- The list counts the files at the top level of `Windows\System32` that end in `.dll` or `.drv`, as the [WinPE list](winpe-10.1.26100.9457.md#modules-in-system32) does. It leaves out subfolders and other file types.
- Images 1 and 3, the Server Core images, each have 1,369 such files. Images 2 and 4 each have 2,792.
- 1,366 modules are in all four images. Three modules are only in the Server Core images: `advapi32legacy.dll`, `kernel32legacy.dll`, and `kerneltracecontrol.dll`.
- The `.drv` files are `winspool.drv` in every image, and `msacm32.drv` and `wdmaud.drv` in images 2 and 4 only.

## API sets

- `Windows\System32\apisetschema.dll` is the same file in all four images, with SHA-256 `fba97981dca709ed0fddb333c6eb250de642b2c2b8a93046e198a0895df32eeb`. Its `.apiset` section holds API set schema version 6, the version the WinPE schema has ([API sets](winpe-10.1.26100.9457.md#api-sets)). The schema has 691 entries. 310 names start with `api-` and 381 start with `ext-`.
- An entry resolves when its default host is a module in the same image. 503 entries resolve in the Server Core images and 583 in images 2 and 4.
- In the Server Core images, 188 entries do not resolve. 95 have no host. 9 have a kernel-mode `.sys` host. 84 name one of 77 DLLs that `System32` lacks, such as `avifil32.dll` and `bluetoothapis.dll`.
- In all 691 entries, the hashed length ends at the last hyphen, as in the WinPE schema. Each of the 691 values in the schema's hash table is the hash of that prefix, and none is the hash of a full name. So the WinPE rule, which cuts an `api-` or `ext-` name at its last hyphen, holds for this schema too (inferred from the hashed length and the hash table, as for WinPE).

## The list file

- [windows-server-2016-eval-14393-refresh-x64-dlls.txt](windows-server-2016-eval-14393-refresh-x64-dlls.txt) holds 1,869 names, one per line, in lower case, sorted, with LF line ends. They are the modules and the resolvable API sets, each API set with `.dll` added, that all four images have.
- A name is in the list only when every image has it. So the list follows the Server Core images, less the three modules that only they have. 1,509 names are in some images only.
- The rule in [The list file](winpe-10.1.26100.9457.md#the-list-file) of the WinPE page applies unchanged. Lower-case the import name, cut an `api-` or `ext-` name at its last hyphen, and compare other names whole.
- Under that rule, 227 of the 1,380 names in base WinPE's list match no name in this list. 113 are modules, such as `cimfs.dll`, `dsreg.dll`, and `fveapi.dll`. 114 are API sets, such as `api-ms-win-core-console-l1-2-2.dll` and `api-ms-win-core-file-fromapp-l1-1-0.dll`. An agent import of one of them passes today's check and would fail on Windows Server 2016 (inferred).
- The list holds each module that `docs/architecture.md` names for the agent or for the components it creates. These are `cfgmgr32.dll`, `combase.dll`, `dsrole.dll`, `kernel32.dll`, `netapi32.dll`, `ole32.dll`, `oleaut32.dll`, `tbs.dll`, and `wuapi.dll`. `api-ms-win-core-synch-l1-2-0.dll`, which `docs/architecture.md` also names, matches the stored `api-ms-win-core-synch-l1-2-1` by the rule. The list lacks `fveapi.dll`. [No pre-provisioning in WinPE](../architecture/bitlocker.md#no-pre-provisioning-in-winpe) says that deployarr does not use it.
- The check covers module names only, as the WinPE list does. A module that the list holds can still lack a function that a later build added.
- The list covers this ISO as Microsoft ships it. Other Windows Server 2016 media, such as the first 14393.0 release or a volume license ISO, needs its own page and list.

## What changes in deployarr

1. [Agent](../architecture/agent.md#agent) says that no check covers the agent's imports in the full OS of Windows Server 2016 build 14393, and links #556. Make the import check read this list as well as base WinPE's, and fail on an import that either list lacks, by the same rule. The failure names the list that lacks the name. Describe the check there in place of that sentence.
2. Add the full-OS import check to the M3 scope in the [roadmap](../roadmap.md#m3-bare-metal-deployment-from-boot-media), where the Windows Server installs arrive.
3. Server Core lacks 1,426 modules that the Server images with the Desktop Experience have. The list follows Server Core, so the check rejects an import of a module that only the Desktop Experience has. Say in Agent that the full-OS list for Server is the Server Core list, and why.

# Drivers

The goal is a working driver for every device. MDT matches drivers only to devices that WinPE can see, never checks OS versions, and never confirms the result. deployarr fixes those three gaps.

## Library

- The `deployarr-inf` crate parses INF files itself, including `%strings%` substitution, so import works on a Linux server. MDT parses INF files through Windows SetupAPI and takes class names from the server's registry. deployarr ships a table of the standard device class GUIDs instead.
- The index keeps each ID with its kind (hardware or compatible), its architecture, and its minimum OS build, all taken from the `[Manufacturer]` decoration that lists it, such as `NTamd64.10.0...19041`. MDT flattens every ID into one list and loses all three, and its substring test files an ARM64 driver as x86.
- A package is the folder tree that holds an INF. Import removes nested duplicates. MDT copies nested vendor folders more than once.
- An INF that fails to parse is recorded as rejected, with the reason, and the rest of the import continues. A rejected INF makes no package. So an `autorun.inf` at the root of a folder does not turn the whole folder into one package, and a folder whose only INF is rejected gives none. One malformed INF stops an entire MDT import.
- You can import a folder, a ZIP file, or a CAB file. Vendor EXE driver packs need to be extracted first. Drivers that only install through an EXE become applications.
- Driver profiles group packages for a PC type. A profile can match on system make and model, on baseboard manufacturer and product, or on SMBIOS SKU. The baseboard fields matter for custom-built PCs, whose make and model are often placeholders.

## Selection

The `ApplyDrivers` action has three modes:

| Mode | Behavior | MDT equivalent |
| --- | --- | --- |
| `Auto` | Match every device's hardware and compatible IDs against the whole library | `DriverInjectionMode=AUTO` |
| `Profile` | Match devices only against the PC's profile | `DriverGroup` with PnP matching |
| `ProfileAll` | Inject every package in the profile, whatever the hardware | `DriverInjectionMode=ALL` |

In every mode, the server skips packages that are for the wrong architecture or that need a newer OS build than the image. It does not rank the packages that remain. Like MDT, it stages every matching package and lets Windows Plug and Play pick the best driver for each device.

A per-model profile replaces the library-wide match for PCs it covers. In MDT, the stock Inject Drivers step uses the profile "All Drivers", which makes `DriverGroup` settings do nothing unless the profile is narrowed.

## Driver folder

Until M6 builds the [library](#library), the server reads its packages from one fixed driver folder, which `driver_dir` in the [config file](server.md#config-file) names. `deployarr-server`'s `drivers` module scans it.

- The server scans the folder at each start, before it listens, and when an admin sends `PUT /api/v1/admin/drivers/scan`. It does not watch the folder between scans. `GET /api/v1/admin/drivers` lists what the latest scan stored. See [Admin API](server.md#admin-api).
- A package is the topmost folder that holds an INF that the class reader, `deployarr_inf::class`, accepts, with everything below it. An INF is a file whose name ends in `.inf`, in any case. An accepted INF in the driver folder itself makes the whole folder one package, whose path is `.`.
- Each file of a package goes in the [content store](server.md#content-store), and the database holds its path inside the package, its SHA-256, and its size. A rejected INF inside a package is one of its files.
- A package's classes are the classes of every accepted INF in it, once each. Class names have no case, so `Net` and `NET` are one class, written as the first INF by path writes it.
- Each scan replaces the stored packages and rejected INF files in one transaction (design decision). So the list always matches one scan, and a package that left the folder leaves the list. Its blobs stay in the content store.
- A scan reads and hashes every file, and writes only the ones that the content store does not hold.
- A scan follows no link below the driver folder, because a link to a folder above it would never end (design decision). It skips the link and logs a warning.
- A file that the server cannot read, or a name that is not Unicode, fails the scan, and the packages of the last scan stay (design decision). A package without one of its files could fail on the PC.
- A scan leaves out a package that Windows cannot write safely, and stores the other ones. A file name on a Linux server can hold `\`, so a file named `..\..\a.sys` would leave the package's folder on the PC. The scan logs a warning with the package, the path, and the reason. It leaves out a package in these cases:
  - The package's own path, or the path of one of its files, is not a `RelativePath` of `deployarr-core`. The path `.` of the driver folder itself is allowed too. The type refuses an empty part and a part that ends in a dot or a space, so also an absolute path and `..`. It refuses a part that holds `\`, `:`, `<`, `>`, `"`, `|`, `?`, `*`, or a character below U+0020. It also refuses a name that Windows reserves for a device, such as `NUL` or `nul.txt`. The rules come from Microsoft's [Naming files](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file) page. That page does not list the reserved names `CONIN$` and `CONOUT$`, which Microsoft's page on [DOS device names](https://learn.microsoft.com/en-us/windows/win32/devnotes/rtlisdosdevicename_u) does.
  - Two of its files have paths that differ only in case, or a file has the name of a folder in another case, such as the file `x64` beside `X64/a.sys`. Windows would write one over the other. Two folders that differ only in case are no reason when their files do not clash.
  - The paths of two packages differ only in case, such as `LAN` and `lan`. The scan leaves out both.
- The comparison without case uses the upper case map of [`Like`](task-sequence-engine.md#conditions). That NTFS maps each letter the same way is inferred.
- A bad path does not change where a package starts. A folder with an INF below a package that the scan leaves out does not become a package, and a bad name outside every package has no effect.
- The agent reads the same types from the [registration's answer](server.md#registration), so it refuses an answer with a bad path.
- A stop of the server, or a client that closes the connection of its scan request, stops the scan, and the packages of the last scan stay then too.

## Injection and verification

Until M6, the drivers of items 1 and 2 come from the packages of the [driver folder](#driver-folder). The config key `driver_dir` names it, and the server scans it at each start and when an admin asks.

1. WinPE gets the network and storage drivers it needs to reach the disk and the server, such as Intel VMD/RST, from the boot image. The default set is every driver of class Net, SCSIAdapter, or HDC, which is MDT's default. Display and System drivers are optional. The agent loads them at start with `drvload` and reports any that fail. In base WinPE 10.0.26100, that report can rest on three sources: `drvload`'s exit code and text, the device's problem code from `pnputil`, and WinPE's own `X:\Windows\INF\setupapi.dev.log`, which records the catalog check, the signer score, and the device start. `wevtutil qe` could not open the Code Integrity or the `System` log there ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#other-winpe-findings), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#what-changes-in-deployarr)). A `0x38 (CM_PROB_NEED_CLASS_CONFIG)` pending start that `setupapi.dev.log` logs right after an install is a normal step of the install (inferred) ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#netkvmw11amd64)). MDT ignores WinPE driver failures.
2. The agent downloads the selected packages and injects them one at a time with `dism /Image:W:\ /Add-Driver /Driver:<package> /Recurse`. A failing package is recorded and skipped. MDT injects all drivers in one DISM call, so one bad driver fails the deployment.
   - The server freezes the packages with the deployment, as [Registration](server.md#registration) says, and the registration's answer names each package with its files. Each file is one blob (design decision). The agent downloads each file from the blob route and writes it at its path inside the package. So a package needs no archive format, and the store keeps a file that two packages share once.
   - Until M6, the step's `selection` picks nothing. A program with an `ApplyDrivers` step gets every package of the [driver folder](#driver-folder), so every package goes to every PC.
3. Windows Setup installs the injected drivers while it detects devices.
4. Late in the sequence, `VerifyDrivers` lists every device with a problem code through `CM_Get_DevNode_Status`. The agent sends each device's hardware IDs to the server. If the library has a matching package that was not injected, the agent installs it with `pnputil /add-driver <inf> /install`, then checks again. This catches devices that WinPE could not see. In a lab run on Windows 11 26300.9457, the `fwcfg/w11/amd64` package of virtio-win 0.1.302 needed no restart after `pnputil /add-driver <inf> /install` ([Result](../research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#result)). A check right after the install would see no problem device there (inferred, because the run read the records 30 seconds later and did not call `CM_Get_DevNode_Status`). Other packages may need a restart ([What changes in deployarr](../research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#what-changes-in-deployarr), item 3). Windows Update drivers are later work. The first release does not try them, and the [Windows Update](windows-update.md#windows-update) step searches only for software updates. `MissingDriverPolicy` holds `Fail`, `Warn`, and `Ignore`.
5. The step then applies its policy: fail the deployment, warn, or ignore. The UI lists missing drivers by PC type, with hardware IDs, so the next deployment of that model succeeds.

# Drivers

The goal is a working driver for every device. MDT matches drivers only to devices that WinPE can see, never checks OS versions, and never confirms the result. deployarr fixes those three gaps.

## Library

- The `deployarr-inf` crate parses INF files itself, including `%strings%` substitution, so import works on a Linux server. MDT parses INF files through Windows SetupAPI and takes class names from the server's registry. deployarr ships a table of the standard device class GUIDs instead.
- The index keeps each ID with its kind (hardware or compatible), its architecture, and its minimum OS build, all taken from the `[Manufacturer]` decoration that lists it, such as `NTamd64.10.0...19041`. MDT flattens every ID into one list and loses all three, and its substring test files an ARM64 driver as x86.
- A package is the folder tree that holds an INF. Import removes nested duplicates. MDT copies nested vendor folders more than once.
- An INF that fails to parse is recorded as rejected, with the reason, and the rest of the import continues. One malformed INF stops an entire MDT import.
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

## Injection and verification

1. WinPE gets the network and storage drivers it needs to reach the disk and the server, such as Intel VMD/RST, from the boot image. The default set is every driver of class Net, SCSIAdapter, or HDC, which is MDT's default. Display and System drivers are optional. The agent loads them at start with `drvload` and reports any that fail. In base WinPE 10.0.26100, that report can rest on three sources: `drvload`'s exit code and text, the device's problem code from `pnputil`, and WinPE's own `X:\Windows\INF\setupapi.dev.log`, which records the catalog check, the signer score, and the device start. `wevtutil qe` could not open the Code Integrity or the `System` log there ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#other-winpe-findings), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#what-changes-in-deployarr)). A `0x38 (CM_PROB_NEED_CLASS_CONFIG)` pending start that `setupapi.dev.log` logs right after an install is a normal step of the install (inferred) ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#netkvmw11amd64)). MDT ignores WinPE driver failures.
2. The agent downloads the selected packages and injects them one at a time with `dism /Image:W:\ /Add-Driver /Driver:<package> /Recurse`. A failing package is recorded and skipped. MDT injects all drivers in one DISM call, so one bad driver fails the deployment.
3. Windows Setup installs the injected drivers while it detects devices.
4. Late in the sequence, `VerifyDrivers` lists every device with a problem code through `CM_Get_DevNode_Status`. The agent sends each device's hardware IDs to the server. If the library has a matching package that was not injected, the agent installs it with `pnputil /add-driver <inf> /install`, then checks again. This catches devices that WinPE could not see. In a lab run on Windows 11 26300.9457, the `fwcfg/w11/amd64` package of virtio-win 0.1.302 needed no restart after `pnputil /add-driver <inf> /install` ([Result](../research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#result)). A check right after the install would see no problem device there (inferred, because the run read the records 30 seconds later and did not call `CM_Get_DevNode_Status`). Other packages may need a restart ([What changes in deployarr](../research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#what-changes-in-deployarr), item 3). Windows Update drivers are later work. The first release does not try them, and the [Windows Update](windows-update.md#windows-update) step searches only for software updates. `MissingDriverPolicy` holds `Fail`, `Warn`, and `Ignore`.
5. The step then applies its policy: fail the deployment, warn, or ignore. The UI lists missing drivers by PC type, with hardware IDs, so the next deployment of that model succeeds.

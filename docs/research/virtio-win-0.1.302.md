# virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025

This page records whether WinPE 10.0.26100 and Windows Server 2025 load the virtio disk and network driver packages of virtio-win 0.1.302 with Secure Boot on. It is the record that [#631](https://github.com/Tsukidy/deployarr/issues/631) asks for. Both runs used the lab's `uefi` VM on lab network 2. [The virtio drivers](../lab/windows-files.md#the-virtio-drivers) gives the ISO and the packages.

The claims below cite files in [`virtio-win-0.1.302/`](virtio-win-0.1.302/), the evidence committed with this page, or in the run folder. The run folder stays on the lab host in `/home/user/deployarr-lab/runs/631/`, called `R` below. It also holds the Windows logs, the VM screens, the run tools, and the media. The repository holds no Windows file and no virtio-win file. [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt) quotes the Windows log lines that this page cites, with each line's file and number under `R`.

## Result

Every package loaded, with Secure Boot on. No package was refused.

| Package | Loaded by | Loaded | Device | Status and problem code before | Status and problem code after |
| --- | --- | --- | --- | --- | --- |
| `viostor/w11/amd64` | `drvload` in WinPE 10.0.26100 | yes, `DRVLOAD_EXIT=0` | `PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00` | `Problem`, 28 | `Started`, none |
| `NetKVM/w11/amd64` | `drvload` in WinPE 10.0.26100 | yes, `DRVLOAD_EXIT=0` | `PCI\VEN_1AF4&DEV_1000&SUBSYS_00011AF4&REV_00` | `Problem`, 28 | `Started`, none |
| `viostor/2k25/amd64` | Windows Setup, from the answer file's `DriverPaths` | yes | `PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00` | not recorded in Setup | `OK`, 0 in the installed Server |
| `NetKVM/2k25/amd64` | `pnputil /add-driver ... /install` in the installed Server | yes, `PNPUTIL_EXIT=0` | `PCI\VEN_1AF4&DEV_1000&SUBSYS_00011AF4&REV_00` | `Error`, 28 | `OK`, 0 |

- WinPE: [`10-drvload-viostor.txt`](virtio-win-0.1.302/pe-records/10-drvload-viostor.txt), [`11-drvload-netkvm.txt`](virtio-win-0.1.302/pe-records/11-drvload-netkvm.txt), [`03-devices-before.txt`](virtio-win-0.1.302/pe-records/03-devices-before.txt), and [`20-devices-after.txt`](virtio-win-0.1.302/pe-records/20-devices-after.txt).
- Setup: `setupact.log` line 397 in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt). The status inside Setup was not recorded. [Windows Server 2025 Setup](#windows-server-2025-setup) says why.
- Installed Server: [`02-virtio-before.txt`](virtio-win-0.1.302/server-records/02-virtio-before.txt), [`10-netkvm-install.txt`](virtio-win-0.1.302/server-records/10-netkvm-install.txt), and [`11-virtio-after.txt`](virtio-win-0.1.302/server-records/11-virtio-after.txt).

Problem code 28 is `CM_PROB_FAILED_INSTALL`, as `pnputil` and `Get-PnpDevice` name it in the same records. Both virtio devices show it before their package loads. No image that these runs boot has an inbox driver for either device ([WinPE virtio drivers](winpe-10.1.26100.9457.md#virtio-drivers), [Server virtio IDs](windows-server-2025-eval-26100.1742.md#virtio-ids)).

## Versions

| Item | Value | Source |
| --- | --- | --- |
| WinPE run (P) | 2026-12-17, 02:57:14 to 02:57:55 UTC | [`pe-times.txt`](virtio-win-0.1.302/pe-times.txt) |
| Server run (S) | 2026-12-22, 20:26:56 to 20:44:15 UTC | [`server-times.txt`](virtio-win-0.1.302/server-times.txt) |
| Linux | `7.0.0-48-generic` | [`host-versions-pe.txt`](virtio-win-0.1.302/host-versions-pe.txt), [`host-versions-server.txt`](virtio-win-0.1.302/host-versions-server.txt) |
| QEMU | `qemu-system-x86` `1:10.2.1+ds-1ubuntu3.3`, `QEMU emulator version 10.2.1 (Debian 1:10.2.1+ds-1ubuntu3.3)` | same |
| OVMF | `ovmf` `2025.11-3ubuntu7.3`. `OVMF_CODE_4M.ms.fd` `33c413a04e9edf512c504e9b0accbcec4d009d406bca761cc0b8eacc93da60b6`, `OVMF_VARS_4M.ms.fd` `d2e3a79d28c1c93286048a3e876570882dab4538d6a842ab2e0e53265cbcc983` | same |
| swtpm | `0.10.1+ds-1ubuntu3` | same |
| virtio-win ISO | `virtio-win-0.1.302.iso`, 877,373,440 bytes, SHA-256 `303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d` | [`input-hashes.txt`](virtio-win-0.1.302/input-hashes.txt), and [`input-sizes.txt`](virtio-win-0.1.302/input-sizes.txt) for the size. It matches [The virtio drivers](../lab/windows-files.md#the-virtio-drivers). |
| ADK `winpe.wim` | 340,134,390 bytes, SHA-256 `fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197`, from `adkwinpesetup.exe` SHA-256 `d4de67acc83de253ccc941dd0590808d83726bdd8ea768a374a7beaff7949d6a` | [`input-hashes.txt`](virtio-win-0.1.302/input-hashes.txt) for `winpe.wim`, and [`input-sizes.txt`](virtio-win-0.1.302/input-sizes.txt) for the size and for `adkwinpesetup.exe`. Both match [WinPE sources](winpe-10.1.26100.9457.md#sources). |
| Server ISO | `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso`, 6,014,152,704 bytes, SHA-256 `d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d` | [`input-hashes.txt`](virtio-win-0.1.302/input-hashes.txt), and [`input-sizes.txt`](virtio-win-0.1.302/input-sizes.txt) for the size. It matches [The Windows 10 and Windows Server images](../lab/windows-files.md#the-windows-10-and-windows-server-images). |
| WinPE build | `Microsoft Windows [Version 10.0.26100.1]`, `EditionID` `WindowsPE` | [`01-version.txt`](virtio-win-0.1.302/pe-records/01-version.txt) |
| Installed Server | `Microsoft Windows Server 2025 Standard Evaluation`, `Version : 10.0.26100`, `EditionID` `ServerStandardEval`, `UBR` `0x6ce` | [`00-env.txt`](virtio-win-0.1.302/server-records/00-env.txt) |
| Media tools | 7-Zip 26.00, xorriso 1.5.6, wimlib 1.14.5 | [`host-versions-pe.txt`](virtio-win-0.1.302/host-versions-pe.txt) |

The input hashes were taken again on 2026-12-22, before run S. [`input-sizes.txt`](virtio-win-0.1.302/input-sizes.txt) gives the size and SHA-256 of all four files, read again on 2026-12-22 at 22:05 UTC, after run S.

In virtio-win 0.1.302, the `w11` and `2k25` folders of each driver hold byte-identical `.inf`, `.sys`, and `.cat` files ([`virtio-pkg-hashes.txt`](virtio-win-0.1.302/virtio-pkg-hashes.txt)). Both runs therefore loaded the same `viostor` files and the same `NetKVM` files. Both put `viostor` in the driver store folder `viostor.inf_amd64_2fc8a27a8c1b757c` (`setupapi.dev.log` line 136 of run P and `setupapi.offline.log` line 158 of run S, in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt)).

## Setup

- The VM is the `uefi` VM of [`tools/lab/vm.sh`](../../tools/lab/vm.sh) at commit `30a17aa`. It has the `q35` machine type, OVMF with Secure Boot on, a TPM 2.0 from `swtpm`, a 64 GiB `virtio-blk-pci` disk, a `virtio-net-pci` network device, 4096 MiB of memory, and 2 cores. Run P ran at `30a17aa`. Run S ran after the branch took in `main` at `ab2674f`, which leaves `vm.sh` and `lab.conf` unchanged.
- Each run had its own `LAB_DIR`, so each had fresh firmware variables and TPM state. Run P used `R/lab-pe`, and run S used `R/lab-server` ([Run several lab networks](../lab/networks.md#run-several-lab-networks)). Each run's command is in [`pe-command.txt`](virtio-win-0.1.302/pe-command.txt) and [`server-command.txt`](virtio-win-0.1.302/server-command.txt).
- Lab network 2 ran dnsmasq as its DHCP server. The runs started no PXE server.
- Run P attached three drives on the AHCI controller: a WinPE CD (`pe.iso`), the virtio-win ISO, and an empty 256 MiB FAT32 disk labeled `D631EVID` for the records. `pe.iso` holds the Server ISO's UEFI boot files (`bootmgr.efi`, `efi\`, `boot\bcd`, `boot\boot.sdi`, the boot fonts and resources) and `sources\boot.wim`. Its one El Torito entry is `/efi/microsoft/boot/efisys_noprompt.bin`, so it boots with no key press. Only `boot.wim` comes from the ADK. It is the ADK's `winpe.wim` with one file replaced, `Windows\System32\startnet.cmd`, which runs `wpeinit` and then the record script `\d631\pe.cmd` from the CD. A diff of the two images' file lists shows one changed line, the size of `startnet.cmd`, 9 bytes before and 285 bytes after. No driver or package was added to the image (`R/media/wim-files-stock.txt`, `R/media/wim-files-631.txt`). Run P's `pe.iso` is kept as `R/media/run-p/pe.iso`, SHA-256 `8fbabc74d4ea928f377c48fd471f90975f77da318f4b2dc6c5ac1ad9cf05230f`, the hash that the plan's media manifest gives (`R/media/run-p/manifest.sha256.plan`). Its El Torito report was read from that file on 2026-12-22 ([`pe-iso-eltorito.txt`](virtio-win-0.1.302/pe-iso-eltorito.txt)).
- Run S attached three CDs: the Server ISO, the virtio-win ISO, and a tools CD labeled `D631SRV` with `autounattend.xml` and the record scripts. The answer file does the following.
  - `Microsoft-Windows-PnpCustomizationsWinPE` lists `D:\viostor\2k25\amd64`, `E:\viostor\2k25\amd64`, `F:\viostor\2k25\amd64`, and `G:\viostor\2k25\amd64` under `DriverPaths`, because the virtio-win CD's letter in Setup was not known before the run. It lists nothing for `NetKVM`, because the ticket has the installed Server install it.
  - It wipes disk 0, the only disk, lays it out as GPT, and installs index 2 of `install.wim`, Standard Evaluation with Desktop Experience.
  - `RunSynchronous` starts `setup-log.cmd` in Setup's WinPE. `AutoLogon` signs in once, and `FirstLogonCommands` runs `firstlogon.cmd`, which runs `server.ps1`.
  - `R/tools/src/autounattend.xml.in` is the template. The built copy holds the lab VM's password and stays on the lab host.

## Secure Boot

Secure Boot was on in both runs. Each part was read three ways.

1. The lab check ran in the same `LAB_DIR` right before each run, so on the same firmware variables. Both checks print `PASS uefi: Secure Boot refused the unsigned boot program` and `RESULT PASS` ([`check-c1-summary.txt`](virtio-win-0.1.302/check-c1-summary.txt) at 2026-12-17 02:56 UTC, [`check-c2-summary.txt`](virtio-win-0.1.302/check-c2-summary.txt) at 2026-12-22 20:25 UTC).
2. Each guest read its own state.
   - WinPE ran `reg query HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State` and got `UEFISecureBootEnabled    REG_DWORD    0x1` ([`02-secureboot.txt`](virtio-win-0.1.302/pe-records/02-secureboot.txt)). Base WinPE 10.0.26100 has this key.
   - The installed Server got `Confirm-SecureBootUEFI: True` and the same `UEFISecureBootEnabled    REG_DWORD    0x1` ([`01-secureboot.txt`](virtio-win-0.1.302/server-records/01-secureboot.txt)).
3. `virt-fw-vars --print --verbose` read each run's `vars.fd` after the run. Both show `name=SecureBootEnable` with `bool: ON`, a `PK` of `CN=Ubuntu OVMF Secure Boot (PK/KEK key)`, and a `db` that holds `CN=Microsoft Windows Production PCA 2011` and `CN=Windows UEFI CA 2023` ([`pe-vars-after.txt`](virtio-win-0.1.302/pe-vars-after.txt), [`server-vars-after.txt`](virtio-win-0.1.302/server-vars-after.txt)).

## WinPE 10.0.26100

`pe.cmd` found the virtio-win CD at `E:` ([`00-env.txt`](virtio-win-0.1.302/pe-records/00-env.txt)). Before any `drvload`, both virtio devices show `Status: Problem` and `Problem Code: 28 (0x1C) [CM_PROB_FAILED_INSTALL]`, with `Problem Status: 0xC0000490` ([`03-devices-before.txt`](virtio-win-0.1.302/pe-records/03-devices-before.txt)).

### `viostor/w11/amd64`

- [`10-drvload-viostor.txt`](virtio-win-0.1.302/pe-records/10-drvload-viostor.txt): `drvload E:\viostor\w11\amd64\viostor.inf`, then `DrvLoad: Successfully loaded E:\viostor\w11\amd64\viostor.inf.` and `DRVLOAD_EXIT=0`.
- After: `Red Hat VirtIO SCSI controller`, `Status: Started`, `Driver Name: oem0.inf` ([`20-devices-after.txt`](virtio-win-0.1.302/pe-records/20-devices-after.txt)). The device is not in that record's list of problem devices.
- `diskpart` lists `Disk 1    Online           64 GB`, the virtio disk ([`21-disks.txt`](virtio-win-0.1.302/pe-records/21-disks.txt)).
- WinPE's `setupapi.dev.log` shows `Driver package catalog is valid.`, `Signer Score  = 0x0D000004 (Unclassified)`, the start of the device, and `[Exit status: SUCCESS]` (lines 119, 121, 213, 214, and 223 in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt)).

### `NetKVM/w11/amd64`

- [`11-drvload-netkvm.txt`](virtio-win-0.1.302/pe-records/11-drvload-netkvm.txt): `drvload E:\NetKVM\w11\amd64\netkvm.inf`, then `DrvLoad: Successfully loaded E:\NetKVM\w11\amd64\netkvm.inf.` and `DRVLOAD_EXIT=0`.
- After: `Red Hat VirtIO Ethernet Adapter`, `Status: Started`, `Driver Name: oem1.inf` ([`20-devices-after.txt`](virtio-win-0.1.302/pe-records/20-devices-after.txt)). The device is not in the list of problem devices.
- `ipconfig /all` shows `Description . . . . . . . . . . . : Red Hat VirtIO Ethernet Adapter` and `IPv4 Address. . . . . . . . . . . : 10.43.0.186(Preferred)` from `DHCP Server . . . . . . . . . . . : 10.43.0.2` ([`22-ipconfig.txt`](virtio-win-0.1.302/pe-records/22-ipconfig.txt)). dnsmasq logged `DHCPACK(dhcp0) 10.43.0.186 52:54:00:43:00:11 minint-nf2ouu1` at 02:57:31 ([`pe-dhcp.txt`](virtio-win-0.1.302/pe-dhcp.txt)).
- WinPE's `setupapi.dev.log` shows `Driver package catalog is valid.` and `Signer Score  = 0x0D000004 (Unclassified)` (lines 266 and 268). Before the install, the device's status line is `Device Status: 0x01802400 [0x1c - 0xc0000490]` (line 329). The log restarts the device at 02:57:29.633 (line 366) and logs `pending start: Device has problem: 0x38 (CM_PROB_NEED_CLASS_CONFIG)` for it (line 368). At 02:57:29.856 it logs `Device post-install completed.` and then `Device Status: 0x0180200a`, with no problem code (lines 373 and 374). The section ends with `[Exit status: SUCCESS]` (line 381).
- The adapter took its DHCP lease right after the install. `ipconfig /all` gives `Lease Obtained. . . . . . . . . . : Thursday, December 17, 2026 2:57:30 AM` ([`22-ipconfig.txt`](virtio-win-0.1.302/pe-records/22-ipconfig.txt)), dnsmasq logged the `DHCPACK` at 02:57:31, and QEMU reported `NIC_RX_FILTER_CHANGED` at 02:57:31 ([`pe-qmp-events.txt`](virtio-win-0.1.302/pe-qmp-events.txt)). All of this came before `wpeutil InitializeNetwork` and `wpeutil WaitForNetwork`, which `pe.cmd` ran after a 20 second wait. They began at 02:57:50.28 and both exited 0 ([`12-network.txt`](virtio-win-0.1.302/pe-records/12-network.txt)). So the device worked before `wpeutil` ran. The record at 02:57:50 shows it `Started`.
- The installed Server logs the same `pending start` with `0x38` for this device at its own `NetKVM` install, and then `Device Status: 0x0180200a` (its `setupapi.dev.log` lines 196, 198, and 204). There the device was `OK` 30 seconds later, as [`NetKVM/2k25/amd64`](#netkvm2k25amd64) shows. So the pending start is a normal step right after the install, not a delay of WinPE (inferred).

### Other WinPE findings

- `pnputil /enum-drivers` lists both packages with `Driver Version: 07/22/2026 100.103.104.30200` and `Signer Name: Unknown` ([`23-drivers.txt`](virtio-win-0.1.302/pe-records/23-drivers.txt)).
- `wevtutil qe` for the `Microsoft-Windows-CodeIntegrity/Operational` log and for the `System` log printed `The system cannot find the file specified.` and `Failed to open event query.` for each ([`24-events.txt`](virtio-win-0.1.302/pe-records/24-events.txt)). So no event could be read in WinPE. Whether the logs are missing from base WinPE or its Event Log service did not run was not determined.
- `pe.cmd` copied WinPE's own `X:\Windows\INF\setupapi.dev.log` to the `D631EVID` disk ([`25-setupapi-copy.txt`](virtio-win-0.1.302/pe-records/25-setupapi-copy.txt)). The WinPE lines of [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt) come from that copy. It records the catalog check, the signer score, and the device start of each `drvload`.
- `mode COM1:115200,n,8,1` prints `Illegal device name - COM1` ([`com1-mode.txt`](virtio-win-0.1.302/pe-records/com1-mode.txt)). So the records left WinPE only on the `D631EVID` disk, not on the serial port. The cause was not looked into.
- The run ended as planned. `pe.cmd` wrote `D631 PE DONE` ([`99-done.txt`](virtio-win-0.1.302/pe-records/99-done.txt)) and shut WinPE down, and QEMU reported `SHUTDOWN` with `"reason": "guest-shutdown"` ([`pe-result.txt`](virtio-win-0.1.302/pe-result.txt), [`pe-qmp-events.txt`](virtio-win-0.1.302/pe-qmp-events.txt)). `DONE_MARKER_SEEN=False` in `pe-result.txt` follows from the missing COM1.

## Windows Server 2025 Setup

- After the CD prompt, the Server ISO showed a Windows Boot Manager menu with one entry, `Windows Setup [EMS Enabled]` ([`server-00002-boot-manager.png`](virtio-win-0.1.302/screens/server-00002-boot-manager.png)). The run tool's space key presses had stopped its countdown. The operator pressed Enter once at 20:27:28 ([`server-agent-actions.txt`](virtio-win-0.1.302/server-agent-actions.txt)). The operator sent no other key.
- Setup loaded `viostor/2k25/amd64` from `E:` through `DriverPaths`. `setupact.log` lines 395 to 397, at 20:27:50, read `IsDriverPackageSigned: File [E:\viostor\2k25\amd64\viostor.inf] is signed by a catalog [E:\viostor\2k25\amd64\viostor.cat]`, `Driver: Received driver inf path [E:\viostor\2k25\amd64\viostor.inf].`, and `Driver: Succeeded in loading driver from path [E:\viostor\2k25\amd64\viostor.inf].` Line 825 lists the virtio disk controller as a boot-critical device with `ServiceName = viostor`.
- The screens show `Searching for disks` at 20:27:56 and `Installing Windows Server` with `30% complete` at 20:28:56 ([`server-00005-searching-for-disks.png`](virtio-win-0.1.302/screens/server-00005-searching-for-disks.png), [`server-00009-installing-30.png`](virtio-win-0.1.302/screens/server-00009-installing-30.png)). The VM's only disk that is not a CD is the virtio disk. So Setup reached it through `viostor`.
- Setup's target in its WinPE was `G:` (`MediaLayout: Initializing Target Layout Path: [G:\$Windows.~BT]`, line 2028).
- Setup put the package into the new OS. At 20:30:55 DISM reports `oem0.inf is boot-critical` and `Signature status of driver ... oem0.inf is: SIGNED` (lines 6196 and 6197). Its first copy failed. `CApplyDrivers::CopyToDriverStore: Failed to copy driver package g:\$windows.~bt\drivers\unattend\inf\oem0.inf ... Error: 0x80070002` is in `setupact.log` line 6357 and in `setuperr.log` line 24. `setupact.log` line 6358 follows with `Ignoring error due to operation configuration.`, and line 6359 copies the same package from `drivers\unattend\system32\driverstore\filerepository\viostor.inf_amd64_2fc8a27a8c1b757c` instead. Lines 6429 to 6447 end with `DRVINST: Successfully injected driver package in the new OS`. `setupapi.offline.log` holds the failed copy as a section that ends `[Exit status: FAILURE(0x00000002)]` (lines 50, 57, and 59), and the second copy as a section with `Signer Score  = 0x0D000005 (WHQL)`, `Signer Name   = Microsoft Windows Hardware Compatibility Publisher`, `Published 'viostor.inf_amd64_2fc8a27a8c1b757c\viostor.inf' to 'oem0.inf'.`, and `[Exit status: SUCCESS]` (lines 143, 144, 158, and 164). Setup's WinPE wrote these lines into the new OS's log before the first guest reset. The log's boot session is `2026/12/22 20:27:38.500`, and its first section runs `cmd: "X:\Sources\SetupHost.exe" /Install /Boot` (lines 10 and 15). All lines are in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt).
- QEMU reported two guest resets, at 20:32:04 and 20:37:54 ([`server-qmp-events.txt`](virtio-win-0.1.302/server-qmp-events.txt)). Between them, the screen at 20:37:42 shows `Installing 55%` and `Please keep your computer on.` from the installed system ([`server-00044-installing-55.png`](virtio-win-0.1.302/screens/server-00044-installing-55.png)).
- Not recorded: the device's status and problem code inside Setup's WinPE. `setup-log.cmd` wrote its record to COM1, which carried nothing. `R/run-server/serial.log` holds no `setup-pass` record. Its helper `setup-persist.cmd` waited for `C:\Windows\System32\config\SYSTEM`, but Setup's target was `G:`, so it never saved the record. The run was not repeated for this, because the installed Server's records below give the status and problem code that the ticket asks for.

## The installed Server

### The virtio disk

The installed Server runs from `C:`, an NTFS volume of 67,712,839,680 bytes on the virtio disk ([`00-env.txt`](virtio-win-0.1.302/server-records/00-env.txt)). Its records were read from that disk after the run. [`02-virtio-before.txt`](virtio-win-0.1.302/server-records/02-virtio-before.txt) shows the following for `PCI\VEN_1AF4&DEV_1001&SUBSYS_00021AF4&REV_00\3&11583659&0&10`.

- `FriendlyName: Red Hat VirtIO SCSI controller`, `Status: OK`, `Problem: CM_PROB_NONE`, `DEVPKEY_Device_ProblemCode: 0`
- `DEVPKEY_Device_DriverInfPath: oem0.inf`, `DEVPKEY_Device_DriverVersion: 100.103.104.30200`, `DEVPKEY_Device_Service: viostor`
- `Win32_PnPEntity.ConfigManagerErrorCode: CM_PROB_NONE`

`Get-WindowsDriver -Online` lists `oem0.inf` with `BootCritical     : True`, `DriverSignature  : Signed`, and `ProviderName     : Red Hat, Inc.` ([`04-viostor-files.txt`](virtio-win-0.1.302/server-records/04-viostor-files.txt)). `pnputil /enum-drivers` gives its `Signer Name:        Microsoft Windows Hardware Compatibility Publisher` ([`03-pnputil-before.txt`](virtio-win-0.1.302/server-records/03-pnputil-before.txt)). The installed Server's `setupapi.setup.log`, from its specialize pass after the first reset (boot session `2026/12/22 20:36:17.500`), scores the package `oem0.inf/viostor.inf -> Signed by 'Microsoft Windows Hardware Compatibility Publisher' (SignerScore = 0x0D000005).` (lines 10, 12, and 34 in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt)).

### `NetKVM/2k25/amd64`

- Before: `FriendlyName: Ethernet Controller`, `Status: Error`, `Problem: CM_PROB_FAILED_INSTALL`, `DEVPKEY_Device_ProblemCode: 28`, `DEVPKEY_Device_ProblemStatus: 3221226640`, which is `0xC0000490` ([`02-virtio-before.txt`](virtio-win-0.1.302/server-records/02-virtio-before.txt)).
- Install ([`10-netkvm-install.txt`](virtio-win-0.1.302/server-records/10-netkvm-install.txt)): `pnputil /add-driver E:\NetKVM\2k25\amd64\netkvm.inf /install`, then `Driver package added successfully.`, `Published Name:         oem1.inf`, `Driver package installed on device: PCI\VEN_1AF4&DEV_1000&SUBSYS_00011AF4&REV_00\3&11583659&0&18`, and `PNPUTIL_EXIT=0`.
- After 30 seconds: `FriendlyName: Red Hat VirtIO Ethernet Adapter`, `Status: OK`, `Problem: CM_PROB_NONE`, `DEVPKEY_Device_ProblemCode: 0`, `DEVPKEY_Device_DriverInfPath: oem1.inf`, `DEVPKEY_Device_Service: netkvm` ([`11-virtio-after.txt`](virtio-win-0.1.302/server-records/11-virtio-after.txt)).
- The adapter works. `Get-NetAdapter` shows `InterfaceDescription : Red Hat VirtIO Ethernet Adapter` with `Status               : Up`, and `ipconfig /all` shows `IPv4 Address. . . . . . . . . . . : 10.43.0.186(Preferred)` ([`13-network.txt`](virtio-win-0.1.302/server-records/13-network.txt)). dnsmasq logged `DHCPACK(dhcp0) 10.43.0.186 52:54:00:43:00:11 D631-SRV` at 20:43:31 ([`server-dhcp.txt`](virtio-win-0.1.302/server-dhcp.txt)). The earlier `DHCPDISCOVER` and `DHCPOFFER` lines with no `DHCPACK` come in two series after each guest reset. They come from the firmware's network boot attempts (inferred from their times and from the boot order, CD first, then network, then disk).
- The installed Server's `setupapi.dev.log` shows `Driver package catalog is valid.`, `Signer Score  = 0x0D000005 (WHQL)`, `Signer Name   = Microsoft Windows Hardware Compatibility Publisher`, and `[Exit status: SUCCESS]` for this install (lines 92, 100, 101, and 210).
- `pnputil /enum-drivers` lists `netkvm.inf` as `oem1.inf` with `Signer Name:        Microsoft Windows Hardware Compatibility Publisher` ([`12-pnputil-after.txt`](virtio-win-0.1.302/server-records/12-pnputil-after.txt)).

### Code Integrity

The `Microsoft-Windows-CodeIntegrity/Operational` log holds the same events before and after the `NetKVM` install ([`05-ci-before.txt`](virtio-win-0.1.302/server-records/05-ci-before.txt), [`14-ci-after.txt`](virtio-win-0.1.302/server-records/14-ci-after.txt)). They include `Code Integrity will enable WHQL driver enforcement for this boot session.  Settings 0x0. Exemption 1.` No event names `viostor` or `netkvm`. The one warning names a Windows catalog, `Microsoft-Windows-CoreSystem-WINNLS-Core-WOW64-Package~31bf3856ad364e35~amd64~~10.0.26100.1.cat`, with `Status 0xC0000428`.

The run ended as planned. `server.ps1` wrote `D631 SERVER DONE` ([`99-done.txt`](virtio-win-0.1.302/server-records/99-done.txt)) and shut the Server down. QEMU reported `SHUTDOWN` with `"reason": "guest-shutdown"`, and `DONE_MARKER_SEEN=True` ([`server-result.txt`](virtio-win-0.1.302/server-result.txt)).

## Error text

No package was refused, so no refusal text exists. The only lines about a virtio-win package that Setup marks `Error` or setupapi marks `!!!` are Setup's failed first copy of `viostor`, in [Windows Server 2025 Setup](#windows-server-2025-setup). The logs also hold these warning lines about the packages, which Setup marks `Warning` and setupapi marks `!`. None of them stopped a package from loading. All lines are in [`windows-log-lines.txt`](virtio-win-0.1.302/windows-log-lines.txt).

- WinPE's `setupapi.dev.log`: `Unable to set a catalog hint on driver file` or `driver INF`, with `Error = 0x00000001`, for files of both packages (lines 140, 141, and 288 to 290). `Unable to flush all driver package files to disk. Time = 0 ms, Error = 0x00000005`, once for each package (lines 143 and 292). The `pending start` with `0x38` for the virtio-net device (line 368).
- Setup's `setupact.log`: `Failed to find the INF package in the driver store (hr = 0x80070490); falling back to INF file name`, right before each of the two `is boot-critical` lines for `viostor` (lines 6195 and 6440).
- The installed Server's `setupapi.setup.log`: the virtio-net device `Configured [null] and unstarted with problem CM_PROB_FAILED_INSTALL (28)` (line 84), its state before `NetKVM` was installed.
- The installed Server's `setupapi.dev.log`, at the `NetKVM` install: the same flush line (line 122), and the same `pending start` with `0x38` as in WinPE (line 198).

## Statements in The virtio drivers

Each item names a statement of [The virtio drivers](../lab/windows-files.md#the-virtio-drivers) and what this run shows about it.

- The For column gives `viostor/w11/amd64` and `NetKVM/w11/amd64` for WinPE, and says this is inferred from WinPE's build. Confirmed for WinPE 10.0.26100. `drvload` loads both, and both devices start.
- "Attestation signing only works on Windows 10 Desktop and later versions of Windows", quoted from Microsoft's Driver signing offerings. Not tested as such. The packages load on Windows Server 2025, which is not Windows 10 Desktop. This run does not show which signing program signed them.
- "Windows Server 2016 and greater only loads dashboard signed drivers that successfully pass the HLK tests", and the inference that Windows Server 2025 may refuse the `2k25` packages. The inference is contradicted for these two packages. Setup and the installed Server load both. Three logs score the catalogs `0x0D000005 (WHQL)` with the signer `Microsoft Windows Hardware Compatibility Publisher`: Setup's offline injection of `viostor`, in Setup's WinPE (`setupapi.offline.log` lines 143 and 144), the installed Server's specialize pass for `viostor` (`setupapi.setup.log` line 34), and the installed Server's `NetKVM` install (`setupapi.dev.log` lines 100 and 101). The ADK's WinPE 10.0.26100.1 scores the same catalogs `0x0D000004 (Unclassified)` when `drvload` loads them, and loads them all the same.
- "The page does not say whether WinPE loads attestation-signed drivers." Not answered as asked. WinPE 10.0.26100 with Secure Boot on loads these two packages. This run does not show whether they are attestation-signed, and Windows scores them WHQL, as the item above says. The README's statement "Windows 10+ drivers are signed with Microsoft attestation signature" is not tested.
- Item 4 says each catalog's first certificate has the common name `Microsoft Windows Hardware Compatibility Publisher` and the second `Microsoft Windows Third Party Component CA 2014`. Confirmed for the `viostor` catalog. A copy of `viostor/2k25/amd64/viostor.cat` on the lab host, with the same SHA-256 as in [`virtio-pkg-hashes.txt`](virtio-win-0.1.302/virtio-pkg-hashes.txt), gives those two common names with `openssl pkcs7 -print_certs` (`R/host/cat-check/`). The installed Server names the same signer in every signer line above. WinPE's `pnputil` gives `Signer Name: Unknown`.

## The early-end rule

No run ended early, so [the early-end rule](pxe-lab/standard-boot-menu.md#the-early-end-rule) did not apply. Both runs reached their planned end with a guest shutdown, and each `times.txt` has the same boot ID before and after.

The host shut down at 2026-12-17 03:01 UTC, during a first try of run S and its lab check. That try's files are in `R/crash-20261217T0301/` with a `README.md`. This page uses nothing from that folder. Run P and its lab check had ended at 02:57:55 and 02:56 UTC on the same boot, `fb5209b4-4427-451b-9424-d87b235be71d`, before the shutdown, and their files are whole. Run S and its lab check ran again on 2026-12-22, on boot `1154dd4c-a097-45aa-aa31-0b337924bf37`.

## Commands

Run P, from the worktree, with `run.py` from `R/tools/` adding the QMP sockets and `-no-reboot` ([`pe-command.txt`](virtio-win-0.1.302/pe-command.txt)):

```bash
env LAB_NET=2 LAB_DIR=$R/lab-pe tools/lab/vm.sh uefi \
  -drive if=none,id=cd0,media=cdrom,readonly=on,file=$R/media/pe.iso -device ide-cd,drive=cd0,bus=ide.0,bootindex=0 \
  -drive if=none,id=cd1,media=cdrom,readonly=on,file=$HOME/Downloads/virtio-win-0.1.302.iso -device ide-cd,drive=cd1,bus=ide.1 \
  -drive if=none,id=ev,format=raw,file=$R/run-pe/ev.img -device ide-hd,drive=ev,bus=ide.2
```

Run S ([`server-command.txt`](virtio-win-0.1.302/server-command.txt)):

```bash
env LAB_NET=2 LAB_DIR=$R/lab-server tools/lab/vm.sh uefi \
  -drive if=none,id=cd0,media=cdrom,readonly=on,file=$HOME/Downloads/26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso -device ide-cd,drive=cd0,bus=ide.0,bootindex=0 \
  -drive if=none,id=cd1,media=cdrom,readonly=on,file=$HOME/Downloads/virtio-win-0.1.302.iso -device ide-cd,drive=cd1,bus=ide.1 \
  -drive if=none,id=cd2,media=cdrom,readonly=on,file=$R/media/srv-tools.iso -device ide-cd,drive=cd2,bus=ide.2
```

The answer file's driver setting:

```xml
<component name="Microsoft-Windows-PnpCustomizationsWinPE" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
  <DriverPaths>
    <PathAndCredentials wcm:action="add" wcm:keyValue="1"><Path>D:\viostor\2k25\amd64</Path></PathAndCredentials>
    <PathAndCredentials wcm:action="add" wcm:keyValue="2"><Path>E:\viostor\2k25\amd64</Path></PathAndCredentials>
    <PathAndCredentials wcm:action="add" wcm:keyValue="3"><Path>F:\viostor\2k25\amd64</Path></PathAndCredentials>
    <PathAndCredentials wcm:action="add" wcm:keyValue="4"><Path>G:\viostor\2k25\amd64</Path></PathAndCredentials>
  </DriverPaths>
</component>
```

| Record | Command |
| --- | --- |
| WinPE `02-secureboot` | `reg query "HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State"` |
| WinPE `03-devices-before`, `20-devices-after` | `pnputil /enum-devices /bus PCI /deviceids /drivers`, then `pnputil /enum-devices /problem` |
| WinPE `10-drvload-viostor` | `drvload E:\viostor\w11\amd64\viostor.inf` |
| WinPE `11-drvload-netkvm` | `drvload E:\NetKVM\w11\amd64\netkvm.inf` |
| WinPE `12-network` | `wpeutil InitializeNetwork`, `wpeutil WaitForNetwork`, after a 20 second wait |
| WinPE `21-disks`, `22-ipconfig`, `23-drivers` | `diskpart` `list disk` and `list volume`, `ipconfig /all`, `pnputil /enum-drivers` |
| WinPE `24-events` | `wevtutil qe Microsoft-Windows-CodeIntegrity/Operational` and the newest 100 `System` events |
| WinPE `25-setupapi-copy` | `copy /y X:\Windows\INF\setupapi*.log` to the `D631EVID` disk |
| Server `01-secureboot` | `Confirm-SecureBootUEFI`, and the `reg query` above |
| Server `02-virtio-before`, `11-virtio-after` | `Get-PnpDevice` for each `PCI\VEN_1AF4*` device, its `Get-PnpDeviceProperty` values, and `Win32_PnPEntity.ConfigManagerErrorCode` |
| Server `03-pnputil-before`, `12-pnputil-after` | the `pnputil` commands above, and `pnputil /enum-drivers` |
| Server `04-viostor-files` | `Get-AuthenticodeSignature C:\Windows\System32\drivers\viostor.sys`, and `Get-WindowsDriver -Online` for `viostor` and `netkvm` |
| Server `05-ci-before`, `14-ci-after` | `Get-WinEvent -LogName 'Microsoft-Windows-CodeIntegrity/Operational'` |
| Server `10-netkvm-install` | `pnputil /add-driver E:\NetKVM\2k25\amd64\netkvm.inf /install`, then a 30 second wait |
| Server `13-network` | `Get-NetAdapter`, `ipconfig /all` |

The scripts are `R/tools/src/pe.cmd`, `startnet.cmd`, `setup-log.cmd`, `setup-persist.cmd`, `firstlogon.cmd`, and `server.ps1`. `R/tools/tools.sha256.plan` holds the hash of each, and of `vm.sh`, `lab.conf`, and `check.sh`, as run P and its lab check used them. `R/tools/tools.sha256` holds them as run S and its lab check used them. Between the two, `setup-log.cmd` changed, `setup-persist.cmd` was added, `build-media.sh` changed so that it copies `setup-persist.cmd` onto the tools CD, and `check.sh` changed with `main`. After run S, `R/tools/read-disk.sh` read the records and logs from the stopped VM's disk image with `qemu-img` and 7-Zip. The disk image is deleted.

## What is inferred

- That Setup reached the disk through `viostor` rests on Setup's log, the `Searching for disks` and `Installing` screens, and the VM having no other disk. No record read the device inside Setup.
- That the installed Server boots from the virtio disk rests on its `C:` volume and its records being on that disk, and on the disk controller running `viostor` with no problem code.
- That `Device Status: 0x0180200a` after the `NetKVM` install means the driver loaded and the device started is inferred from the flags of the Windows SDK's `cfg.h`, `DN_DRIVER_LOADED` (`0x2`) and `DN_STARTED` (`0x8`), which this run did not read. The DHCP lease at 02:57:30 shows the adapter working before `wpeutil InitializeNetwork` ran.
- Why the ADK's WinPE scores the catalogs `Unclassified`, while Setup's WinPE and the installed Server score them `WHQL`, is not known. This run does not show it.

## Not covered

- The `w10` packages, the `bios` VM, and the `uefi2023` VM.
- The Windows 11 install of the M1 and M2 VM. [Windows 11 26300.9457 with virtio-win 0.1.302 on the M1 VM](windows-11-26300.9457-virtio-win-0.1.302-install.md) records the #633 lab run of it.
- Other WinPE builds, other Windows Server builds, Server Core, and other virtio-win versions. In another version the `w11` and `2k25` files can differ.
- The device's status inside Setup's WinPE, which was lost as [Windows Server 2025 Setup](#windows-server-2025-setup) says.
- `Get-AuthenticodeSignature` of `viostor.sys`. It failed with `File C:\Windows\System32\drivers\viostor.sys was not found.` ([`04-viostor-files.txt`](virtio-win-0.1.302/server-records/04-viostor-files.txt)), because the script looked in `System32\drivers` and the installed driver's files are in the driver store folder that `Get-WindowsDriver` names.
- deployarr's boot image builder and agent. The runs used `drvload`, Setup, and `pnputil` directly.
- A fallback for a refused package. None was needed.

## What changes in deployarr

These are for a separate pull request, as `AGENTS.md` asks.

1. [The virtio drivers](../lab/windows-files.md#the-virtio-drivers) can replace its inference that Windows Server 2025 may refuse the `2k25` packages, and its sentence that the Microsoft page does not settle WinPE, with this result, next to its sentences on the #633 lab run. It can also say that in 0.1.302 the `w11` and `2k25` files are byte-identical, and that the For column's WinPE row is measured for WinPE 10.0.26100.
2. The [M3 check](../roadmap.md#m3-bare-metal-deployment-from-boot-media) item about [#631](https://github.com/Tsukidy/deployarr/issues/631) says the lab keeps its virtio devices and the lab driver folder as they are unless the test records a refused package. It recorded none. So the lab driver folder stays as [The virtio drivers](../lab/windows-files.md#the-virtio-drivers) fills it, and the owner has no fallback to choose. [Test lab](../roadmap.md#test-lab) needs no change. [#637](https://github.com/Tsukidy/deployarr/pull/637) made the M3 check point to this test and closed [#626](https://github.com/Tsukidy/deployarr/issues/626).
3. Item 1 of [Injection and verification](../architecture/drivers.md#injection-and-verification) has the agent load the WinPE driver set with `drvload` and report any that fail. In base WinPE 10.0.26100 this run read three sources for that: `drvload`'s exit code and text, the device's problem code from `pnputil`, and WinPE's own `X:\Windows\INF\setupapi.dev.log`, which records the catalog check, the signer score, and the device start. `wevtutil qe` could not open the Code Integrity or the `System` log there, and why was not determined. So a report of a failed `drvload` can rest on those three sources. The run also shows a virtio-net device that setupapi logs with a `0x38 (CM_PROB_NEED_CLASS_CONFIG)` pending start right after the install, in WinPE and in the installed Server alike. Within a second setupapi logs the device's status with no problem code, and in WinPE that came before `drvload` returned. So the agent can read device problem codes after `drvload` returns, and can treat a `0x38` pending start in `setupapi.dev.log` as a normal step of the install (inferred).
4. The Secure Boot fact in [Agent](../architecture/agent.md#agent) reads `UEFISecureBootEnabled` first. This run shows the value is present in base WinPE 10.0.26100 and reads `0x1` with Secure Boot on. The architecture needs no change. The page can cite this record.
5. In run P, `pe.cmd` could not open `COM1` in base WinPE 10.0.26100 on the `uefi` VM (`Illegal device name - COM1`). The VM has a serial port, because `vm.sh` gives it `-serial "file:$dir/serial.log"` and the installed Server wrote its records to `COM1` (`DONE_MARKER_SEEN=True`). The cause is not known, and one run does not show that every such run lacks `COM1` (inferred). [Run an experiment](../lab/pxe-experiment.md#run-an-experiment-by-hand) could say that a run in base WinPE saves its records to a disk as well as to `COM1`.

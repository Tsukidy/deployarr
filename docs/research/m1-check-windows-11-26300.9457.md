# The M1 check in Windows 11 26300.9457 on the M1 VM

This page records a lab run of the [M1 check](../roadmap.md#m1-engine-and-agent-in-a-running-windows) for [#658](https://github.com/Tsukidy/deployarr/issues/658). A lab session put `deployarr-agent` and the sample task sequence on the M1 VM by the how-to [Put the agent and its task sequence on the M1 VM](../lab/m1-m2-runs.md#put-the-agent-and-its-task-sequence-on-the-m1-vm), installed the agent, and let the sequence run. The VM is the `uefi` VM in `/home/user/deployarr-lab-m1`, with the Windows 11 Pro 26300.9457 that [#633 installed](windows-11-26300.9457-virtio-win-0.1.302-install.md). The agent is the build of Rust workflow run `51179947507`, for commit `09bc8b7` on `main`. The lab bridge had no uplink. The run is from 2026-12-22, on the lab host.

Paths in code font that start with `runs/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository. `runs/658/run1/record.tsv` has one line for each step of the run, with the text on the screen. `runs/658/results.md` is the lab stage's summary.

## Result

- The sequence with three reboots finished, and its log shows each of the 8 enabled steps exactly once. The run's check script, `runs/658/tools/check_log.py`, read the log and the check file and printed `RESULT PASS` (`runs/658/run1/check.txt`). Each step has one start line and one end line, the starts are in the sequence's order, the steps 4, 6, and 8 end with `succeeded and asks for a reboot`, and no line has `type="3"`. The log's last two lines are `Deployment 9655dd7a-bd48-404b-a180-37589fec8164 finished` and `Deleted the DeployarrAgent service, if it was installed, and the state folder C:\Deployarr\state` ([The run](#the-run)).
- The check file `C:\Windows\Temp\Deployarr\m1-check.txt` holds the five lines that the sample's steps write, in order ([The run](#the-run)).
- QEMU reported three guest resets and no fourth. Windows logged three restarts by `C:\deployarr-m1\deployarr-agent.exe`, and OVMF loaded Windows Boot Manager four times ([The run](#the-run)).
- After the finish, the `DeployarrAgent` service is gone, `C:\Deployarr` holds no `state` folder, and `HKLM\SOFTWARE\Deployarr` does not exist. The log and the check file stay ([After the run](#after-the-run)).
- The record names the VM, the CI run, and the log. The VM is `uefi` with `LAB_DIR=/home/user/deployarr-lab-m1` ([Setup](#setup)). The agent comes from Rust run `51179947507`, commit `09bc8b79d370e1b767ec7aef53923abaa6b07dbe` ([Inputs](#inputs)). The log is `C:\Windows\Temp\Deployarr\deployarr-agent.log` in the VM. Its byte-exact copy is [m1-check-windows-11-26300.9457-deployarr-agent-log.txt](captures/m1-check-windows-11-26300.9457-deployarr-agent-log.txt), and the check file's is [m1-check-windows-11-26300.9457-m1-check.txt](captures/m1-check-windows-11-26300.9457-m1-check.txt).
- No step, agent, or engine failure happened, so the run filed no issue.
- The how-to's steps worked. The attach command needs `LAB_DIR`, which the step's text asks for and its command lacks. The run also used its own folders and took the sequence from the build's commit ([The steps](#the-steps)).
- Windows had turned on BitLocker on `C:` and on the run's own transfer disk, with XTS-AES 128 and protection off. The host read a clear key on the transfer disk. A clear key on `C:` is inferred, because `manage-bde` lists no key protector there. The host could not read the transfer disk until a second boot of the VM turned BitLocker off on it ([BitLocker on the transfer disk](#bitlocker-on-the-transfer-disk)).
- No run ended early, and the host did not restart ([The early-end rule](#the-early-end-rule)).

## Setup

| Item | Value | Evidence |
| --- | --- | --- |
| Date | 2026-12-22, lab stage from 22:07 to 22:42 UTC | `runs/658/lab-start.txt`, `runs/658/host/state-end-lab-stage.txt` |
| Lab host | A VM with 6 CPUs and 15428 MiB, kernel 7.0.0-48-generic | `runs/658/host/idle-before.txt`, `runs/658/host/versions-lab-stage.txt` |
| QEMU | 10.2.1 (Debian 1:10.2.1+ds-1ubuntu3.3) | `runs/658/host/versions-lab-stage.txt`, `runs/658/run1/qmp-events.log` |
| OVMF | `ovmf` 2025.11-3ubuntu7.3. `OVMF_CODE_4M.ms.fd`, SHA-256 `33c413a04e9edf512c504e9b0accbcec4d009d406bca761cc0b8eacc93da60b6`. The firmware variables are the VM folder's own `vars.fd`, from #633. | `runs/658/host/versions-lab-stage.txt`, `runs/658/host/m1-state-save.txt` |
| swtpm | 0.10.1+ds-1ubuntu3 | `runs/658/host/versions-lab-stage.txt` |
| VM | `uefi`, from `tools/lab/vm.sh` unchanged at `09bc8b7`. The run's `vm.sh` has SHA-256 `eec4b5b090c6464dc72f5444d5203e1de794016090b3b038ac5d64cb0e215665`. | `runs/658/host/env-lab-stage.txt`, `runs/658/run1/cmdline.txt` |
| VM folder | `LAB_DIR=/home/user/deployarr-lab-m1` on every `vm.sh` command, so the VM's files are in `/home/user/deployarr-lab-m1/uefi` | `runs/658/run1/cmdline.txt`, `runs/658/run1-collect/cmdline.txt` |
| Windows | `Microsoft Windows [Version 10.0.26300.9457]`, user `desktop-ovqelie\labuser`, computer `DESKTOP-OVQELIE` | `runs/658/run1/xfer-out/files/vm-info.txt` |
| Secure Boot and TPM | Not read in this run. #633 read Secure Boot as on in the same VM folder ([Secure Boot in the installed Windows](windows-11-26300.9457-virtio-win-0.1.302-install.md#secure-boot-in-the-installed-windows)). `vm.sh` gives the `uefi` VM a TPM. | `tools/lab/vm.sh` at `09bc8b7`, line 118 |
| Network | The default lab network, with `LAB_NET` unset. It was down at the start, so the run brought it up and took it down after. `network.sh` printed `The uplink is off. net.ipv4.ip_forward = 0.` No PXE server and no capture ran. The idle check before the run printed `IDLE`. | `runs/658/lab-start.txt`, `runs/658/host/network-status-before.txt`, `runs/658/host/preflight-idle.txt`, `runs/658/host/network-down.txt` |
| Run lock | The run held `runs/.lab-run.lock` for the whole run, so no harness run could start a PXE server on the bridge | `runs/658/fixes/01-lock-pid.txt` |
| Screen and keys | QMP `screendump`, `send-key`, and typed text through three `-qmp` sockets, with the run tools `runs/658/tools/qmp.py` and `runs/658/tools/s.sh` | `runs/658/run1/cmdline.txt`, `runs/658/run1/qmp-commands.log` |

Before the run, the run tool `runs/658/tools/m1-state.sh save` took the qcow2 snapshot `pre-658` of the VM's disk while the VM was off, and copied `vars.fd` and the TPM state to `runs/658/m1-before/`. `qemu-img check` printed `No errors were found on the image.` (`runs/658/host/m1-state-save.txt`, `runs/658/m1-before/check-after-save.txt`). The run did not apply the snapshot.

## Inputs

| Item | Value | Evidence |
| --- | --- | --- |
| CI run | Rust workflow run `51179947507`, a push to `main` of `09bc8b79d370e1b767ec7aef53923abaa6b07dbe`, conclusion `success`, created 2026-12-22T21:55:29Z | `runs/658/media/51179947507/prep.txt` |
| Artifact | `deployarr-agent`, ID `17598587575`, 723,472 bytes, digest `sha256:0e766571159da9be4c6b7a4ae455c337e4487ffdf95609178608d6a87544e892` | `runs/658/media/51179947507/prep.txt` |
| Agent | `deployarr-agent.exe`, 1,886,208 bytes, SHA-256 `d9aed19d2dc578f48e88fb21a7424ef765e985710aa1201d8ecb25c98a156ace`. `certutil -hashfile` in the VM printed the same hash for the copy on `C:`. | `runs/658/media/51179947507/prep.txt`, `runs/658/run1/steps/06-a4-a5-copy-hash.png` |
| Sequence | `tools/lab/m1/sequence.json` from `09bc8b7`, SHA-256 `537bd10aa2b169638a09bf957d2b4728200b81e5ff6e9ff34b678cefed7abdb2` | `runs/658/media/51179947507/prep.txt` |
| Script | `tools/lab/m1/content/append.ps1` from `09bc8b7`, SHA-256 `9eeb0c2bcb9558b0427dc55336e1c3d110cc5079be8224a42c3bc3b2f36c0863` | `runs/658/media/51179947507/prep.txt` |
| Media ISO | `runs/658/media/51179947507/deployarr-m1-media.iso`, 2,269,184 bytes, SHA-256 `57a75e8a9e2e284832f025c939435e7f135882746c00bd0c96d0a7a7fffbb757`, volume `DEPLOYARR_M1`. `7z` lists `content/append.ps1`, `deployarr-agent.exe`, and `sequence.json`. | `runs/658/media/51179947507/prep.txt`, `runs/658/run1/cmdline.txt` |
| Transfer disk | A 64 MiB raw image with an MBR and one FAT16 partition, label `M1XFER`, made by the run tool `runs/658/tools/xfer.sh`. It is not part of the how-to. The run added it to carry files out of the VM with no network. | `runs/658/run1/xfer-make.txt`, `runs/658/run1/steps/05-a3-volumes.png` |

The plan for the run had prepared run `51177673447`, for `fa52e82`. At the start of the lab stage, the newest successful Rust run on `main` with the artifact was `51179947507`, so the run used it (`runs/658/lab-start.txt`). `git diff --stat fa52e82 09bc8b7` over `crates/deployarr-agent`, `crates/deployarr-engine`, `crates/deployarr-core`, and `tools/lab/m1` is empty (same file). The same sequence and script hashes hold at `origin/main` `3c6339e` (`runs/658/media/51179947507/prep.txt`).

## The steps

Each row is a step of the how-to, as it stood on `main` at `09bc8b7`. Step lines are in `runs/658/run1/record.tsv`.

| How-to step | Worked as written | What happened | Evidence |
| --- | --- | --- | --- |
| Get the agent build 1, `gh run list --commit` | Yes | For `09bc8b79d370e1b767ec7aef53923abaa6b07dbe` it printed `51179947507`, the run that the lab stage had picked as the newest on `main`. | `runs/658/host/how-to-run-list.txt`, `runs/658/host/how-to-run-list-docs-stage.txt` |
| Get the agent build 2, `gh run download` | Yes, with another folder | The run downloaded into `runs/658/agent/51179947507/` in place of `~/deployarr-m1-media`. `gh` extracted `deployarr-agent.exe` from the artifact's zip file. | `runs/658/media/51179947507/prep.txt` |
| The `rm -f` note | Not run | Each run ID got a new folder. | |
| Make the media 1, `cp` | Changed | The run took `sequence.json` and `content/append.ps1` from the build's commit with `git show`, so the media matches the build, into `runs/658/media/51179947507/m1-media/`. | `runs/658/media/51179947507/prep.txt` |
| Make the media 2, `xorriso` | Yes, with the run folder's paths | `xorriso` 1.5.6 from Ubuntu 26.04 made the ISO. Windows read the Joliet names, and `xcopy` copied `deployarr-agent.exe`, `sequence.json`, and `content\append.ps1`. | `runs/658/media/51179947507/prep.txt`, `runs/658/run1/steps/06-a4-a5-copy-hash.png` |
| Attach 1, `vm.sh uefi` with the CD | Changed | The how-to's command has no `LAB_DIR`, so as written it starts the `uefi` VM in the default folder `~/deployarr-lab/uefi` (`tools/lab/lab.conf` at `09bc8b7`, line 4), not the M1 install. The run set `LAB_DIR=/home/user/deployarr-lab-m1`, as the step's own text and [Where the install lives](../lab/m1-m2-runs.md#where-the-install-lives) say. It also added the transfer disk on `ide.1` and three `-qmp` sockets. The VM tried the four network entries and then started Windows from the disk. | `runs/658/run1/cmdline.txt`, `runs/658/run1/serial.log` |
| Attach 2, `xcopy` | Yes | The CD was `E:` and the transfer disk `D:`, so the run typed `E:` in place of `D:`, as the step says to. `xcopy`'s summary scrolled off the screen. `dir /s C:\deployarr-m1` shows the three files and `content`. | `runs/658/run1/steps/05-a3-volumes.png`, `runs/658/run1/steps/06-a4-a5-copy-hash.png` |
| The install command | Yes | Windows logged the install of the service, and the agent's log starts 34 ms after it. The screen showed `Restarting` 3 seconds after the command, so the command's own message was never on a captured screen. | [The run](#the-run), `runs/658/run1/steps/07-a6-install-0s.png` |

`Get-Volume` listed `E DEPLOYARR_M1 CDFS 2269184` and `D M1XFER FAT 65910784` (`runs/658/run1/steps/05-a3-volumes.png`). Without the transfer disk, the CD may take `D:` (inferred, not run).

## The run

### Timeline

QMP and dnsmasq times are the host's UTC clock. Times from the agent's log and from Windows events are the VM's clock. The VM's local time equals the host's UTC, as the [clock note](#the-vms-clock) says. Events are from `runs/658/run1/xfer-out/files/system-events.txt`, and QMP events from `runs/658/run1/qmp-events.log`.

| Time (UTC) | Event | Source |
| --- | --- | --- |
| 22:08:14 | The run starts `vm.sh` | `runs/658/run1/cmdline.txt` |
| 22:12:39.248 | Event 6005, Windows boot 1. dnsmasq sends `DHCPACK` of `10.41.0.176` to `DESKTOP-OVQELIE` at 22:12:39. | events, `runs/658/run1/dnsmasq-window.log` |
| 22:12:55 | The desktop shows, signed in as `labuser` | `runs/658/run1/steps/02-a1-desktop.png`, `runs/658/run1/qmp-commands.log` |
| 22:14:09 | The install command is typed | `runs/658/run1/qmp-commands.log` |
| 22:14:09.144 | Event 7045, the service is installed | events |
| 22:14:09.178 | `Deployment 9655dd7a-bd48-404b-a180-37589fec8164 runs from instruction 0` | log |
| 22:14:09.335 | Step 4 `succeeded and asks for a reboot` | log |
| 22:14:09.347 | Event 1074, the first restart by the agent | events |
| 22:14:20.495 | QMP `RESET`, `"guest": true, "reason": "guest-reset"` | QMP |
| 22:18:41.779 | Event 6005, Windows boot 2 | events |
| 22:18:43.829 | `runs from instruction 4` | log |
| 22:19:01.501 | Step 6 exits with 3010 and `succeeded and asks for a reboot` | log |
| 22:19:01.514 | Event 1074, the second restart | events |
| 22:19:08.533 | QMP `RESET`, `guest-reset` | QMP |
| 22:23:29.312 | Event 6005, Windows boot 3 | events |
| 22:23:31.337 | `runs from instruction 6` | log |
| 22:23:32.899 | Step 8 `succeeded and asks for a reboot` | log |
| 22:23:32.912 | Event 1074, the third restart | events |
| 22:23:38.743 | QMP `RESET`, `guest-reset` | QMP |
| 22:27:59.372 | Event 6005, Windows boot 4 | events |
| 22:28:01.398 | `runs from instruction 8` | log |
| 22:28:17.518 | `Deployment 9655dd7a-bd48-404b-a180-37589fec8164 finished`. The delete line follows at 22:28:17.524. | log |
| 22:30:35 | The desktop shows again, with no fourth `RESET` | `runs/658/run1/steps/09-a9-desktop-after-third.png`, `runs/658/run1/qmp-commands.log` |
| 22:33:03.056 | QMP `SHUTDOWN`, `"guest": true, "reason": "guest-shutdown"`, after the run typed `shutdown /s /t 0` at 22:32:58 | QMP, `runs/658/run1/shutdown-typed-utc.txt` |

From the start to the first event 6005 took 4 min 25 s. From each `RESET` to the next event 6005 took 4 min 21 s each time. The four boots took 17 min 28 s in all. From the install to the finish took 14 min 8 s, and 13 min 3 s of it was the three boots. At each boot after a restart, the agent's first line came about 2 seconds after event 6005. At boot 1, it came with the install, about 90 seconds after event 6005. Each `RESET` came about 6 to 11 seconds after the step that asked for it.

`runs/658/run1/serial.log` shows the same order four times. OVMF fails `Boot0004 "UEFI PXEv4 (MAC:525400410011)"`, `Boot0005` PXEv6, `Boot0006` HTTPv4, and `Boot0007` HTTPv6, each with `Not Found`, and then logs `BdsDxe: loading Boot0008 "Windows Boot Manager"` and `BdsDxe: starting Boot0008 "Windows Boot Manager"`. This is the order that [#633 found](windows-11-26300.9457-virtio-win-0.1.302-install.md#the-firmwares-boot-order-after-the-install). The dnsmasq log of the run, `runs/658/run1/dnsmasq-window.log`, has 948 lines. It holds 16 lines with the vendor class `PXEClient:Arch:00007:UNDI:003000` and 16 with `HTTPClient:Arch:00016:UNDI:003000`, from those entries, and four `DHCPACK` of `10.41.0.176` to `DESKTOP-OVQELIE`, one for each Windows boot. Every `DHCPDISCOVER`, `DHCPOFFER`, `DHCPREQUEST`, and `DHCPACK` line in it names the VM's MAC address, `52:54:00:41:00:11`.

The dnsmasq times split each boot as the table below shows. They are whole seconds. The first `PXEClient` line comes within 2 seconds of the start or the `RESET`, and the last `HTTPClient` line about 2 min 32 s after it. The time from the last `HTTPClient` line to event 6005 covers the HTTPv6 entry, which leaves no line in this log, and Windows' own start. The log does not split it.

| Boot | Start or `RESET` | First `PXEClient` line | Last `PXEClient` line | First `HTTPClient` line | Last `HTTPClient` line | Event 6005 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 22:08:14 | 22:08:15 | 22:08:43 | 22:10:19 | 22:10:47 | 22:12:39.248 |
| 2 | 22:14:20.495 | 22:14:22 | 22:14:50 | 22:16:26 | 22:16:54 | 22:18:41.779 |
| 3 | 22:19:08.533 | 22:19:09 | 22:19:37 | 22:21:13 | 22:21:41 | 22:23:29.312 |
| 4 | 22:23:38.743 | 22:23:40 | 22:24:07 | 22:25:43 | 22:26:11 | 22:27:59.372 |

### The log's step lines

The log has 32 CMTrace lines, all `type="1"`, with CRLF line ends ([the committed copy](captures/m1-check-windows-11-26300.9457-deployarr-agent-log.txt)). Node IDs are `00000000-0000-4000-8000-00000000000N`. The names are from `tools/lab/m1/sequence.json`.

| N | Name | Start line | End line | Start | End |
| --- | --- | --- | --- | --- | --- |
| 2 | Set the check file | `starts SetVariable` | `succeeded` | 22:14:09.188 | 22:14:09.192 |
| 3 | Write 3 with cmd.exe | `starts RunCommand` | `succeeded` | 22:14:09.205 | 22:14:09.313 |
| 4 | First restart: Restart step | `starts Restart` | `succeeded and asks for a reboot` | 22:14:09.322 | 22:14:09.335 |
| 5 | Write 5 with PowerShell | `starts RunPowerShell` | `succeeded` | 22:18:43.836 | 22:19:01.391 |
| 6 | Second restart: exit code 3010 | `starts RunCommand` | `succeeded and asks for a reboot` | 22:19:01.400 | 22:19:01.501 |
| 7 | Write 7 with cmd.exe | `starts RunCommand` | `succeeded` | 22:23:31.347 | 22:23:32.880 |
| 8 | Third restart: Restart step | `starts Restart` | `succeeded and asks for a reboot` | 22:23:32.890 | 22:23:32.899 |
| 9 | Write 9 with PowerShell | `starts RunPowerShell` | `succeeded` | 22:28:01.413 | 22:28:17.513 |

Each `RunCommand` and `RunPowerShell` step also has a line `Node <ID>: the step's process exited with code <n>`, with 0 for every step but step 6, which has 3010. Each `Restart` step has `Node <ID>: the step restarts Windows, and the run goes on with the next step after the restart`. After each step that asks for a reboot, the log has `Deployment 9655dd7a-bd48-404b-a180-37589fec8164 restarts Windows, and goes on after the restart`. The `RunPowerShell` steps took 17.6 and 16.1 seconds. The `RunCommand` steps took 0.1 to 1.5 seconds.

The check file, the 8 lines with `Deployment`, and the 16 lines with `Step ` were on the VM's screen before any copy, in `runs/658/run1/steps/11-a10-check-file.png` and `12-a11-steps-p1.png` to `14-a11-steps-p3.png`. The commands there were `findstr /c:"Deployment"` and `findstr /c:"Step "`. The 7 `Node` lines and the last line, `Deleted the DeployarrAgent service, if it was installed, and the state folder C:\Deployarr\state`, hold neither string. The run read them only from the host's copy, whose SHA-256 matches `certutil` on `C:` ([How the files left the VM](#how-the-files-left-the-vm)).

### The check file

```text
3 runs before the first restart
5 runs after the first restart
6 exits with 3010 to restart
7 runs after the second restart
9 runs after the third restart
```

The file has 160 bytes and CRLF line ends ([the committed copy](captures/m1-check-windows-11-26300.9457-m1-check.txt)).

### How the files left the VM

The run copied the log, the check file, and the outputs of the commands in [After the run](#after-the-run) to the transfer disk, `D:` (`runs/658/run1/steps/16-a13-collect-1.png`, `17-a13-collect-2.png`). The host read them from the disk image after a second boot, as [BitLocker on the transfer disk](#bitlocker-on-the-transfer-disk) says. In that boot, `certutil -hashfile` of the log and the check file on `C:` printed `2c575dd48904bc1ad1dbbe197dc6ec23107b2fb419595bc41355cc9dc8ce80de` and `6b338c3c6b7848a302ccf167178d8234ac1fd757a886a671ad05da8ca6fa25bf` (`runs/658/run1/xfer-out/files/hash-log-on-c.txt`, `hash-check-on-c.txt`). The host's copies in `runs/658/run1/xfer-out/files/` and the committed copies have the same SHA-256 (`runs/658/run1/xfer-out/files.sha256`).

### The VM's clock

`vm.sh` passes no `-rtc` option, so QEMU starts the VM's clock at the host's UTC (inferred from QEMU's default). Windows reads that clock as local time in a zone 480 minutes behind UTC (inferred from the reads below). The log's times end in `+480`, and the taskbar showed `10:12 PM` on the desktop at 22:12:55 host UTC (`runs/658/run1/steps/02-a1-desktop.png`). So the VM's local time equals the host's UTC, and its UTC is 8 hours ahead. `cryptsetup` reads the transfer disk's BitLocker creation time as `Wed Dec 23 06:12:56 2026`, which is 22:12:56 on 2026-12-22 by the host's clock, one second after the desktop screen (`runs/658/run1/xfer-out-bitlk-failed/bitlk.txt`). The `Date` fields that `wevtutil` printed end in `Z`, but they match the host's UTC and the log's local times, such as event 7045 at 22:14:09.144 for the install typed at 22:14:09.

## After the run

The run read the VM's state after the third restart, at 22:31, and saved it to the transfer disk.

- `sc query DeployarrAgent` prints `[SC] EnumQueryServicesStatus:OpenService FAILED 1060:` and `The specified service does not exist as an installed service.` (`runs/658/run1/xfer-out/files/sc-query.txt`).
- `dir /a /s C:\Deployarr` lists one folder, `scripts`, made at 10:19 PM, and no file. It lists no `state` folder (`runs/658/run1/xfer-out/files/dir-deployarr.txt`). [Agent](../architecture/agent.md#agent) says that the finish deletes the service and the `state` folder. It says that the agent deletes each `RunPowerShell` script file after its step, and it does not say what happens to the `scripts` folder.
- `reg query HKLM\SOFTWARE\Deployarr` prints `ERROR: The system was unable to find the specified registry key or value.` So no reboot marker and no stable key is left (`runs/658/run1/xfer-out/files/reg-deployarr.txt`).
- `C:\Windows\Temp\Deployarr` holds `deployarr-agent.log`, 6,820 bytes, and `m1-check.txt`, 160 bytes (`runs/658/run1/xfer-out/files/dir-log-folder.txt`).
- `icacls C:\Windows\Temp\Deployarr` lists `NT AUTHORITY\SYSTEM:(OI)(CI)(F)` and `BUILTIN\Administrators:(OI)(CI)(F)` and no other entry, as [Agent](../architecture/agent.md#agent) says for the protected DACL (`runs/658/run1/xfer-out/files/icacls-log-folder.txt`).
- Event 7045 names the service `deployarr agent`, the display name in `crates/deployarr-agent/src/service.rs` line 85. It gives `Service File Name: "C:\deployarr-m1\deployarr-agent.exe" service "C:\deployarr-m1\content"`, `Service Start Type: auto start`, and `Service Account: LocalSystem`.
- Each event 1074 reads `The process C:\deployarr-m1\deployarr-agent.exe (DESKTOP-OVQELIE) has initiated the restart of computer DESKTOP-OVQELIE on behalf of user NT AUTHORITY\SYSTEM for the following reason: Application: Installation (Planned)`, with `Reason Code: 0x80040002` and `Shutdown Type: restart`. Events 6006 and 6005 follow each one.

The VM's disk grew from 19.8 GiB to 20.5 GiB over the run and the second boot (`runs/658/host/m1-state-save.txt`, `runs/658/host/m1-after.txt`).

## BitLocker on the transfer disk

The plan was to read the transfer disk on the host with `7z`. It failed with `Can't open as archive: 1` (`runs/658/run1/xfer-out-plain-failed/7z-fat.log`). The partition's boot sector holds the OEM ID `-FVE-FS-` in place of the `mkfs.fat` that `xfer.sh` wrote (read from `runs/658/run1/xfer.img` at byte 1048579). `cryptsetup bitlkDump` shows a BitLocker version 2 volume, `aes` in `xts-plain64` with a 256-bit key, whose VMK is `VMK protected with clear key`. Opening it read-only failed with `BITLK devices with type 'encrypt-on-write' cannot be activated.` (`runs/658/run1/xfer-out-bitlk-failed/bitlk.txt`).

The nearest working action was a second boot of the VM, `run1-collect`, with a copy of the transfer disk. In it, `manage-bde -status` showed both volumes (`runs/658/run1-collect/steps/03-c3-bde-status.png`):

| Volume | Conversion Status | Percentage Encrypted | Encryption Method | Protection Status | Key Protectors |
| --- | --- | --- | --- | --- | --- |
| `D:` `[M1XFER]`, Data Volume | Encryption in Progress | 78.7% | XTS-AES 128 | Protection Off | None Found |
| `C:`, OS Volume | Encryption in Progress | 77.3% | XTS-AES 128 | Protection Off | None Found |

`manage-bde -off D:` printed `Decryption is now in progress.`, and `manage-bde -status D:` then showed `Fully Decrypted` and `0.0%` (`runs/658/run1-collect/steps/04-c4-bde-off.png`). After the VM shut down, `xfer.sh read` worked on the copy (`runs/658/run1-collect/xfer-out/files.sha256`, `runs/658/run1/xfer-out/ORIGIN.txt`). The first image, `runs/658/run1/xfer.img`, stays as it was, SHA-256 `353bb94c6dc8aed30acfdcda73589c14d178315c944f50847675c2ac864699ee`.

[Device encryption](../architecture/bitlocker.md#device-encryption) quotes Microsoft that device encryption starts after OOBE "on the OS drive and fixed data drives on the computer with a clear key". The state above fits that. `cryptsetup` read the clear key on the transfer disk only. On `C:`, `manage-bde` shows `Protection Off` and `Key Protectors: None Found`, and a clear key there is inferred from that. That this is Windows' device encryption, and not another feature, is inferred. The transfer disk was first attached in this run, so Windows began to encrypt it within the first boot of the run. `cryptsetup` reads its creation time as 22:12:56 by the host's clock, about when the desktop showed. `C:` stayed at 77.3% from 22:39:50 to 22:40:24, the two reads in the second boot (`runs/658/run1/xfer-out/files/manage-bde-status.txt`). The run did not change BitLocker on `C:`.

## The early-end rule

The owner's rule for a VM that ends before a stop rule fires was in force ([Owner input on #445](https://github.com/Tsukidy/deployarr/issues/445#issuecomment-7562298355)). No run ended early.

| Run | End | QMP `SHUTDOWN` | Other QMP events |
| --- | --- | --- | --- |
| `run1` | `shutdown /s /t 0` typed at 22:32:58 | `"guest": true, "reason": "guest-shutdown"` at 22:33:03 | Three `RESET` `guest-reset`, `RTC_CHANGE`, `NIC_RX_FILTER_CHANGED` |
| `run1-collect` | `shutdown /s /t 0` typed at 22:41:06 | `"guest": true, "reason": "guest-shutdown"` at 22:41:16 | `RTC_CHANGE`, `NIC_RX_FILTER_CHANGED` |

The events are in each run's `qmp-events.log`, and each log ends with `EOF`. Each run's `boot-id-start.txt` and `boot-id-end.txt` hold the same boot ID, `1154dd4c-a097-45aa-aa31-0b337924bf37`. `journalctl --list-boots` shows the same boot 0, from 18:25:07 UTC, before and after (`runs/658/host/journal-boots-before.txt`, `runs/658/host/journal-boots-after.txt`).

## Screens

The run took a screenshot every 10 seconds into `runs/658/run1/auto/`, and one for each step into each run's `steps/`. The committed screens are below. Each one but the first is cropped to the Command Prompt window, from 1280x800 to 978x511. None holds a password or a key.

| Screen | Source in `runs/658/` |
| --- | --- |
| ![Restarting after the install command](captures/m1-check-windows-11-26300.9457-install-restarting.png) | `run1/steps/07-a6-install-0s.png` |
| ![The volumes](captures/m1-check-windows-11-26300.9457-volumes.png) | `run1/steps/05-a3-volumes.png` |
| ![The copy and its hash](captures/m1-check-windows-11-26300.9457-copy-hash.png) | `run1/steps/06-a4-a5-copy-hash.png` |
| ![The check file and the Deployment lines](captures/m1-check-windows-11-26300.9457-check-file.png) | `run1/steps/11-a10-check-file.png` |
| ![The first page of step lines](captures/m1-check-windows-11-26300.9457-steps-page-1.png) | `run1/steps/12-a11-steps-p1.png` |
| ![The last page of step lines](captures/m1-check-windows-11-26300.9457-steps-page-3.png) | `run1/steps/14-a11-steps-p3.png` |
| ![The service, folder, and key after the finish](captures/m1-check-windows-11-26300.9457-clean-up.png) | `run1/steps/15-a12-cleanup.png` |
| ![BitLocker status in the second boot](captures/m1-check-windows-11-26300.9457-bitlocker-status.png) | `run1-collect/steps/03-c3-bde-status.png` |
| ![BitLocker off on the transfer disk](captures/m1-check-windows-11-26300.9457-bitlocker-off.png) | `run1-collect/steps/04-c4-bde-off.png` |

## Commands

The run tool `runs/658/tools/start-vm.sh` started each run from the worktree. `run1` ran this command (`runs/658/run1/cmdline.txt`):

```bash
LAB_DIR=/home/user/deployarr-lab-m1 tools/lab/vm.sh uefi \
    -drive if=none,id=cd0,media=cdrom,readonly=on,file=/home/user/deployarr-lab/runs/658/media/51179947507/deployarr-m1-media.iso \
    -device ide-cd,drive=cd0,bus=ide.0 \
    -drive if=none,id=xfer0,format=raw,file=/home/user/deployarr-lab/runs/658/run1/xfer.img \
    -device ide-hd,drive=xfer0,bus=ide.1 \
    -qmp unix:/home/user/deployarr-lab/runs/658/run1/qmp-cmd.sock,server,nowait \
    -qmp unix:/home/user/deployarr-lab/runs/658/run1/qmp-shot.sock,server,nowait \
    -qmp unix:/home/user/deployarr-lab/runs/658/run1/qmp-events.sock,server,nowait
```

`run1-collect` ran the same command without the CD, with its own copy of the transfer disk and its own sockets (`runs/658/run1-collect/cmdline.txt`).

All the text that the run typed, in order, is in `runs/658/run1/qmp-commands.log` and `runs/658/run1-collect/qmp-commands.log`. In `run1`, the run opened Command Prompt as administrator twice, with Win+R, `cmd`, Ctrl+Shift+Enter, and Left and Enter on the UAC prompt. The commands typed there were these, in order. The list leaves out `cls`.

```bat
powershell -NoProfile -Command "Get-Volume | Format-Table DriveLetter,FileSystemLabel,FileSystem,Size"
xcopy E:\ C:\deployarr-m1\ /s /e /i /y
certutil -hashfile C:\deployarr-m1\deployarr-agent.exe SHA256
dir /s C:\deployarr-m1
C:\deployarr-m1\deployarr-agent.exe install C:\deployarr-m1\sequence.json
type C:\Windows\Temp\Deployarr\m1-check.txt
findstr /c:"Deployment" C:\Windows\Temp\Deployarr\deployarr-agent.log
findstr /c:"Step " C:\Windows\Temp\Deployarr\deployarr-agent.log | more
sc query DeployarrAgent
dir C:\Deployarr
reg query HKLM\SOFTWARE\Deployarr
copy /y C:\Windows\Temp\Deployarr\deployarr-agent.log D:\
copy /y C:\Windows\Temp\Deployarr\m1-check.txt D:\
dir /a C:\Windows\Temp\Deployarr > D:\dir-log-folder.txt 2>&1
dir /a /s C:\Deployarr > D:\dir-deployarr.txt 2>&1
dir /a /s C:\deployarr-m1 > D:\dir-media-copy.txt 2>&1
icacls C:\Windows\Temp\Deployarr > D:\icacls-log-folder.txt 2>&1
sc query DeployarrAgent > D:\sc-query.txt 2>&1
reg query HKLM\SOFTWARE\Deployarr > D:\reg-deployarr.txt 2>&1
wevtutil qe System /q:"*[System[(EventID=1074 or EventID=6005 or EventID=6006 or EventID=6008 or EventID=7045 or EventID=7031 or EventID=7034)]]" /f:text > D:\system-events.txt
ver > D:\vm-info.txt & whoami >> D:\vm-info.txt & hostname >> D:\vm-info.txt
dir D:\
shutdown /s /t 0
```

In `run1-collect`, the commands were these:

```bat
manage-bde -status
manage-bde -off D:
manage-bde -status D:
manage-bde -status > D:\manage-bde-status.txt 2>&1
certutil -hashfile C:\Windows\Temp\Deployarr\deployarr-agent.log SHA256 > D:\hash-log-on-c.txt 2>&1
certutil -hashfile C:\Windows\Temp\Deployarr\m1-check.txt SHA256 > D:\hash-check-on-c.txt 2>&1
dir /a /s C:\Deployarr > D:\dir-deployarr-collect-boot.txt 2>&1
certutil -hashfile D:\deployarr-agent.log SHA256
type D:\hash-log-on-c.txt
dir D:\
shutdown /s /t 0
```

## What is inferred

- That the BitLocker state is Windows' device encryption rests on its fit with Microsoft's description ([BitLocker on the transfer disk](#bitlocker-on-the-transfer-disk)).
- That `C:` has a clear key rests on `Protection Off` and `Key Protectors: None Found` in `manage-bde -status`. The run read the clear key with `cryptsetup` on the transfer disk only.
- That QEMU starts the VM's clock at the host's UTC rests on QEMU's default, as `vm.sh` passes no `-rtc` option. The match of the log's times with the host's clock supports it ([The VM's clock](#the-vms-clock)).
- That the CD takes `D:` when no transfer disk is attached was not run.
- That Secure Boot was on in this run rests on #633's read in the same VM folder. This run did not read it.

## Not covered

- The other checks of [M1](../roadmap.md#m1-engine-and-agent-in-a-running-windows), which CI tests run, and the M2 check.
- The message that `deployarr-agent install` prints. Windows restarted before a screen showed it.
- A failed step, a failed run, and `deployarr-agent remove`. Every step succeeded.
- Windows 11 Home and audit mode. The VM runs Pro with the local account `labuser`.
- Reading the VM's disk from the host with `qemu-nbd`. With `C:` under BitLocker, such a read would likely meet encrypted data (inferred, not run).
- The `bios` and `uefi2023` VMs.

## What changes in deployarr

1. The M1 check "In a Windows 11 VM, a sequence with three reboots finishes, and its log shows each step exactly once" passed on 2026-12-22, for the agent built from `09bc8b7`. The roadmap's M1 check can cite this page for that item. The other M1 checks are CI tests, and this run does not cover them.
2. Windows 11 Pro 26300.9457 on the `uefi` VM, with a local account and the lab network with no uplink, so no internet access, encrypts `C:` with XTS-AES 128 and protection off, as [Device encryption](../architecture/bitlocker.md#device-encryption) expects from Microsoft's text. `manage-bde` lists no key protector on `C:`, so a clear key there is inferred. The run read the clear key on the transfer disk only. That section says the `EnableBitLocker` step "can therefore find the volume encrypting or encrypted". This run measured that state in the lab's own Windows 11, so the section can cite this page. When the M7 check runs the step in this VM with a `method` other than `OsDefault` or `XtsAes128`, call 4 fails, as that section says (inferred, not run).
3. Windows also encrypts a data disk that is attached later, so a lab run that carries files out on a disk image meets BitLocker. The host's `cryptsetup` cannot open a volume in the middle of its encryption. A later lab change can say how to read files out of the M1 VM, for example by running `manage-bde -off <letter>:` on the transfer disk before the VM shuts down. This run did that in a second boot.
4. The four boots of the check took 17 min 28 s from each start or reset to Windows' Event Log start, 4 min 21 s to 4 min 25 s each. Item 3 of [#633's design changes](windows-11-26300.9457-virtio-win-0.1.302-install.md#what-changes-in-deployarr) predicted about 16 minutes of network waits. In `runs/658/run1/dnsmasq-window.log`, the PXEv4 to HTTPv4 entries alone ran from within 2 seconds of each start or `RESET` to about 2 min 32 s later ([Timeline](#timeline)). So most of each boot is OVMF's network entries before Windows Boot Manager. The log does not split the rest between the HTTPv6 entry and Windows' own start. Putting the disk first in `vm.sh`, as that item suggests, would shorten every M1 and M2 run (inferred, not run).
5. After a finished run, `C:\Deployarr` and an empty `C:\Deployarr\scripts` stay. [Agent](../architecture/agent.md#agent) names only the service and the `state` folder as deleted at the finish, so the run matches it. Whether the finish should also remove the `scripts` folder and `C:\Deployarr` is a question for the architecture, with [Deployment tattoo](../../.out-of-scope/deployment-tattoo.md) in mind.

A separate pull request applies these changes to `docs/architecture.md` and the roadmap, as [Rules for changes](../../AGENTS.md#rules-for-changes) asks.

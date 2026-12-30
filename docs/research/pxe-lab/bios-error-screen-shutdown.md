# The boot error screen's shutdown timer on the bios VM in the PXE lab

This page records whether the 2011-signed `bootmgr.exe` on the `bios` VM ends its boot error screen after about a minute, as the 2023-signed `bootmgfw.efi` does on `uefi2023` ([The boot error screen's shutdown timer in the PXE lab](error-screen-shutdown.md#result)), for [#751](https://github.com/Tsukidy/deployarr/issues/751). #346's run 8 served the `missing-sdi` store to `bios`, but its run script stopped the VM about 61 s after the `missing.sdi` request ([Run 8](other-boot-fonts.md#run-8-missing-sdi)). Here the same store ran on `bios` once as in run 8, and once with the `{bootmgr}` element `16000074`, `BcdLibraryBoolean_BootShutdownDisabled`, set to true. Each run lasted about 185 s after the error screen showed. Each recorded QEMU's QMP events and the host's boot ID. The runs are from 2026-12-23, on the lab host.

Paths in code font that start with `runs/`, `plans/`, or `tftp/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository. `runs/751/<run>/` holds each run's files.

## Result

| Run | `16000074` in `{bootmgr}` | How the VM ended | QMP events | First error-screen frame to the end | Host boot ID before and after |
| --- | --- | --- | --- | --- | --- |
| `bios-missing-sdi` | Absent, as in run 8 | The run script stopped it, by its `error-quiet+185` rule, then sent HMP `quit`. The error screen showed until the stop | One `SHUTDOWN`, `"guest": false`, `"reason": "host-qmp-quit"`, the script's own `quit`. No `RESET` | 184.804 s to the stop, 184.847 s to the `SHUTDOWN` event | The same, `1154dd4c-a097-45aa-aa31-0b337924bf37` |
| `bios-shutdown-disabled` | True | The same | The same | 185.987 s to the stop, 186.023 s to the `SHUTDOWN` event | The same |

- In both runs, `bootmgr.exe` showed its error screen, `Status: 0xc000000f`, from about 1 s after the `missing.sdi` request until the run script stopped the VM. The guest did not power off or reset in that time, and it started no new PXE boot. Each run's QMP log holds one event, the `SHUTDOWN` from the script's `quit` (`runs/751/<run>/qmp-events.log`, `derived/timer.txt`).
- So within about 185 s, `bootmgr.exe` on `bios` shows no timer. The `uefi2023` VM powered off 60.302 s and 60.445 s after its own error screen for the same missing `boot.sdi`, without the element ([Result](error-screen-shutdown.md#result)). That `bootmgr.exe` has no such timer at all, past 185 s, is inferred ([What is inferred](#what-is-inferred)).
- `16000074` showed no effect on `bios`. Every error-screen frame of both runs is the same PNG file, and no frame shows a countdown ([Screens](#screens)). The runs cannot show that the element turns off a timer, because no timer ran without it.
- Neither run ended early, so the owner's early-end rule needed no proof and no repeat ([The early-end rule](#the-early-end-rule)).
- Run 8's stop at 61.323 s after its request came before any end these runs would show. Its store, boot files, requests, and screen text match these runs ([How run 8 compares](#how-run-8-compares)).

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04.1 LTS, kernel `7.0.0-48-generic`, `nproc` 6, 15428 MiB of memory (`runs/751/<run>/env.txt`) |
| Host boot | 18:25:04 UTC on 2026-12-22, boot ID `1154dd4c-a097-45aa-aa31-0b337924bf37`, before and after each run (`times.txt`) |
| Lab network | Lab network 2: bridge `br-lab2`, the PXE prototype at `10.43.0.1` on `pxe0` in the namespace `deployarr-lab2`, dnsmasq in `deployarr-lab2-dhcp` ([Run several lab networks](../../lab/networks.md#run-several-lab-networks), `env.txt`, `runs/751/host/network-status-start.txt`). It was down before the stage, `network.sh up` brought it up, and `network.sh down` removed it after the runs (`runs/751/host/preflight-host.txt`, `host/network-up.txt`, `host/network-down.txt`) |
| Lab check | `check.sh bios` on lab network 2 printed `RESULT PASS`, with a DISCOVER carrying options 93 and 97 and an address from dnsmasq, `10.43.0.102` (`runs/751/host/check-session.txt`) |
| Harness | `tools/lab/experiment.sh` and `tools/pxe-prototype/` from the lab checkout `~/deployarr-lab/main` at `2575ec66a7b21a4860624ebfdc701392068afac1`. Each run's `env.txt` reads `lab_pin=2575ec66...` and `pin_diff=none` |
| Chain | `--chain single`, with the default store path `boot\bios.bcd` (`prototype.log`). Each run's `times.txt` reads `store_served=yes` |
| `bios` VM | QEMU's `pc` machine with SeaBIOS, an `e1000` NIC with iPXE as its option ROM, 4096 MiB, 2 cores, and no `-no-reboot` or `-no-shutdown`, so a reset would show as a QMP `RESET` event and a new DISCOVER (`qemu-cmdline.txt`) |
| VM folder | `runs/751/<run>/lab2/bios/`, new for each run, through `LAB_DIR=runs/751/<run>` (`vmfolder.txt`) |
| QMP | QEMU's socket `-qmp unix:runs/751/<run>/qmp.sock`. The harness logs each message with the host's time (`qmp-events.log`) |
| Screendumps | About one a second, one more when a new log line names a font or `missing.sdi`, and a last one before the stop (`shots/shots.tsv`). `derived/frames.txt` gives each frame's time |

The config `runs/751/experiment.conf` sets each run's stop rules: `quiet_after = missing.sdi` and `quiet_wait = 185`, with `no_loader_cap = 300`, `hard_cap = 300`, and `loader_wait = 30`. `error-quiet+185` stops a run once the harness's loop counts 185 whole seconds since it saw the `missing.sdi` request and since the last new log line. So no rule could stop a run near 61 s after the request, and each run lasted at least 180 s after it unless the guest ended it. A VM that ends before any rule fires is `vm-ended-early`.

| Run | VM start | `missing.sdi` request, by the prototype log | Stop rule | Stop | Stop after the request |
| --- | --- | --- | --- | --- | --- |
| `bios-missing-sdi` | 17:15:19.491 | 17:15:27.245 | `error-quiet+185` | 17:18:33.102 | 185.857 s |
| `bios-shutdown-disabled` | 17:19:48.337 | 17:19:56.092 | `error-quiet+185` | 17:23:03.096 | 187.004 s |

### The TFTP roots

`experiment.sh root` built each root in `runs/751/roots/<run>` from `tftp/2011`: a hard link to each file, and the store as a copy with one link at `boot/bios.bcd`. Each build record ends `files=31 links=30 variants=1`, `same-tree`, and `ROOT-OK`, with one `VARIANT` line for `boot/bios.bcd` that carries the store's SHA-256 (`runs/751/roots/<run>-build.txt`). Run 8's root was `cp -al tftp/2011` with the same store copied to `boot/bios.bcd` (`runs/346/roots/bios-missing-sdi-build.txt`). The 30 `LINK` lines of run 8's record and of `bios-missing-sdi`'s record name the same inodes and paths. The `env.txt` root lists of `bios-missing-sdi` and `bios-shutdown-disabled` differ only in the line of `boot/bios.bcd`. After the runs, the roots were removed with `rm -r`, which unlinks only.

## The store variants

`runs/751/tools/build_stores.sh`, #569's script retargeted to `bios.bcd`, built the stores on 2026-12-23 at 17:06:25 UTC into `runs/751/stores/`, and printed `BUILD-OK` (`stores/build.txt`). The source store is the lab's default `tftp/2011/boot/bios.bcd`, 12288 bytes, `5682186b...7b0d`, the manifest's hash. No source store was opened for writing.

| Store | Bytes | SHA-256 | What it is |
| --- | --- | --- | --- |
| `bios-missing-sdi.bcd` | 16384 | `119558b95035e5555d3a38019ac2c86b7038fb0e678ee0ed92333dfc1a5b7570` | #346's run 8 store, copied and checked by hash. It sets `{ramdiskoptions}` element `32000004` to `\boot\missing.sdi` |
| `bios-shutdown-disabled.bcd` | 16384 | `646ddbb4d085569e8cc09c872ac664268e9d626b2813ba0097bfddb99982daf7` | The same store with `{bootmgr}` element `16000074` set to true |

The command files are byte for byte #569's `uefi-*` command files, because `bios.bcd` uses the same `{bootmgr}` and `{ramdiskoptions}` GUIDs ([The store variants](error-screen-shutdown.md#the-store-variants)). The element's commands write the boolean as one byte, `hex:3:01`.

| Command file | Bytes | SHA-256 |
| --- | --- | --- |
| `bios-missing-sdi.bcd.hivexsh`, #346's | 126 | `2b00939e68c908939fa33da2140c3a40155624f69cc82104120c4ba3be1f39b0` |
| `bios-shutdown-disabled.bcd.hivexsh` | 237 | `e263787d296e01fddc07fad17baf16b6246883f012bafb99a071ed616b5c9658` |
| `bios-shutdown-disabled.element.hivexsh` | 111 | `2c05783068c08e00350c3c3c9b213b7119e86d9aa945d4c150007a223090a640` |

The checks, from `runs/751/stores/`:

- #346's command file, run with `hivexsh -w` on a copy of the source store, gave #346's store byte for byte (`build.txt`, `SAME-AS-346-BIOS-MISSING-SDI`).
- A dump of the new store, diffed against #346's store, shows exactly one added line, `{9dea862c-5cdd-4e70-acc1-f32b344d4795} 16000074 "Element"=hex(3):01` (`diff/bios-shutdown-disabled.bcd.vs-346-bios-missing-sdi.dump.diff`).
- In both stores, `{bootmgr}` has `23000003` naming the loader `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e02}`, the timeout `25000004` of 30, and `1200004a` set to `\boot\fonts`, and has no `26000020` or `16000020`. `{ramdiskoptions}` `32000004` is `\boot\missing.sdi`. Only the new store has `16000074` (`diff/*.elements.txt`).
- `regf_check.py` reads each store as `sig=ok`, both sequence numbers 36, version 1.3, hive bins 12288 bytes, and a correct checksum, `verdict=CLEAN` (`regf.txt`).
- A second build of the new store gave the same SHA-256 and equals the built store byte for byte (`rebuild.txt`, `SAME-AS-BUILD`).

## Versions

Both runs' `env.txt` list the same versions: `qemu-system-x86` 1:10.2.1+ds-1ubuntu3.3, `seabios` 1.17.0-1ubuntu1, `ipxe-qemu` 1.21.1+git-20250829.969ce2c55+dfsg-3ubuntu2, `dnsmasq-base` 2.92-1ubuntu0.5, `tshark` 4.6.4-1, and Python 3.14.4. The firmware hashes are `bios-256k.bin` `e26615f9ad430328f49ca105e570b2dc4490a08a34ea73d27cae8b809a30ee06` and `pxe-e1000.rom` `d011d9d60664b17312bef960d6ebeae08c8f380b209dceba5f93fdf250879556`.

The runs served these files. Each size and SHA-256 comes from the `served` lines of `derived/requests.txt`. The version and the issuer come from `runs/751/host/boot-files.txt`, which read the same files in `tftp/2011`.

| File | Served in | Bytes | SHA-256 | Version and signer |
| --- | --- | --- | --- | --- |
| `boot/x64/pxeboot.n12` | Both | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` | No version resource, not a PE file. `osslsigncode verify` fails |
| `boot/x64/bootmgr.exe` | Both | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` | 10.0.26100.9444, signed `Microsoft Windows` by `Microsoft Windows Production PCA 2011` |
| `boot/bios.bcd`, `bios-missing-sdi.bcd` | `bios-missing-sdi` | 16384 | `119558b95035e5555d3a38019ac2c86b7038fb0e678ee0ed92333dfc1a5b7570` | |
| `boot/bios.bcd`, `bios-shutdown-disabled.bcd` | `bios-shutdown-disabled` | 16384 | `646ddbb4d085569e8cc09c872ac664268e9d626b2813ba0097bfddb99982daf7` | |
| `boot/fonts/wgl4_boot.ttf` | Both | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` | No version resource. Its signature was not checked |

## The runs

Each run made the 10 requests of run 8, in the same order and with the same options (`derived/rrq-diff-run8.txt`, `SAME-AS-RUN-8`): `boot\x64\pxeboot.n12`, `boot\x64\bootmgr.exe`, `\boot\bios.bcd` twice, `\EFI\Microsoft\Boot\SecureBootPolicy.p7b`, `\hiberfil.sys`, `\boot\x64\boot.wim`, `\boot\missing.sdi`, and `\boot\fonts\wgl4_boot.ttf` twice. `\boot\missing.sdi` got File not found, the `boot.wim` probe ended `0 TFTP Aborted`, and the second font request completed (`prototype.log`, `derived/summary.txt`). Each `prototype.log` holds one DISCOVER, and each capture holds one DISCOVER from the VM (`capture_discovers=1`), so no run's VM started PXE again.

`runs/751/tools/timer.py`, #569's script with run 8's error frame as its reference and QMP `RESET` events added, measured each end from the run's own files (`derived/timer.txt`). The first error-screen frame is the first lit frame at or after the `missing.sdi` request. The QMP times are the events' own `timestamp` fields. The other times come from the harness's stamps in `times.txt`.

### Run 1, `bios-missing-sdi`

| Event | Time | After the first error-screen frame |
| --- | --- | --- |
| Frame `0008`, all black | 17:15:27.222 | |
| `\boot\missing.sdi` request | 17:15:27.245 | |
| First error-screen frame, `0009` | 17:15:28.298 | 0 |
| Frames on each side of 60 s, `0066` and `0067`, both the error screen | 17:16:28.101 and 17:16:29.165 | 59.803 s and 60.867 s |
| Last screendump, `0184`, the error screen | 17:18:33.095 | 184.797 s |
| Harness stop, `error-quiet+185`, then HMP `quit` | 17:18:33.102 | 184.804 s |
| QMP `SHUTDOWN`, `"guest": false`, `"reason": "host-qmp-quit"` | 17:18:33.144 | 184.847 s |
| QEMU gone, `vm-exited` | 17:18:33.259 | 184.962 s |

- Frames `0009` to `0184`, 176 frames, are each the same PNG file, SHA-256 `2ba5c54f8703d2005f0db8d300a557f59f6cdc4dbe6668a1d489721a762a3a01` (`derived/timer.txt`, `error_segment_distinct_png_hashes=1`). The screen did not change at or after 60 s (`frames-read.txt`).
- From the request, the stop came 185.857 s later and the `SHUTDOWN` event 185.900 s later.
- `qemu_exit=0`, no `terminating on signal` line in `vm.out`, `reset_events=0`, and `END=script-quit` (`derived/timer.txt`).

### Run 2, `bios-shutdown-disabled`

| Event | Time | After the first error-screen frame |
| --- | --- | --- |
| Frame `0008`, iPXE's text | 17:19:56.034 | |
| `\boot\missing.sdi` request | 17:19:56.092 | |
| First error-screen frame, `0009` | 17:19:57.109 | 0 |
| Frames on each side of 60 s, `0066` and `0067`, both the error screen | 17:20:56.976 and 17:20:58.042 | 59.867 s and 60.933 s |
| Last screendump, `0185`, the error screen | 17:23:03.088 | 185.979 s |
| Harness stop, `error-quiet+185`, then HMP `quit` | 17:23:03.096 | 185.987 s |
| QMP `SHUTDOWN`, `"guest": false`, `"reason": "host-qmp-quit"` | 17:23:03.132 | 186.023 s |
| QEMU gone, `vm-exited` | 17:23:03.244 | 186.136 s |

- Frames `0009` to `0185`, 177 frames, are each the same PNG file as run 1's error frames, `2ba5c54f...3a01` (`derived/timer.txt`, `frames-read.txt`).
- From the request, the stop came 187.004 s later and the `SHUTDOWN` event 187.040 s later.
- Frame `0008` still shows iPXE's console, ending `boot\x64\pxeboot.n12 : 25238 bytes [PXE-NBP]`. Run 1's frame `0008` is black. In both runs, frame `0008` falls after the `bootmgr.exe` transfer and before the first `\boot\bios.bcd` request (`derived/frames.txt`, `prototype.log`). That the difference is only when the screendump fell, before or after the boot manager cleared the screen, is inferred. Both runs made the same requests.
- `qemu_exit=0`, no signal line, `reset_events=0`, and `END=script-quit`.

### How run 8 compares

| Run | First error-screen frame to the end | Request to the end | Error frame | Requests |
| --- | --- | --- | --- | --- |
| Run 8 of #346 | 60.572 s to the run script's `error-quiet+60` stop. No QMP log | 61.323 s | `cd8a732c...10b4` | 10 |
| `bios-missing-sdi` | 184.804 s to the stop, 184.847 s to the `SHUTDOWN` event | 185.857 s | `2ba5c54f...3a01` | The same 10 |
| `bios-shutdown-disabled` | 185.987 s to the stop, 186.023 s to the `SHUTDOWN` event | 187.004 s | `2ba5c54f...3a01` | The same 10 |

Run 8's times are what `timer.py` gives from run 8's own files in `runs/346/bios-missing-sdi/` (`plans/751/scratch/timer-test.txt`). Run 8's error frame shows the same text as these runs, with `Server IP: 10.41.0.1` in the title, because run 8 ran on the default lab network. `frames.py` gives run 8's error frames and these runs' error frames the same set of text bands, `text_set=5d2c0a78fc1d` (`timer-test.txt`, `derived/timer.txt`).

## Screens

| Run | The error screen, `hold` frame |
| --- | --- |
| `bios-missing-sdi`, `0009.png`, 17:15:28.298 | ![bios VM, missing.sdi store, the boot error screen](captures/bios-error-screen-shutdown-bios-missing-sdi-hold.png) |
| `bios-shutdown-disabled`, `0009.png`, 17:19:57.109 | ![bios VM, missing.sdi store with 16000074, the boot error screen](captures/bios-error-screen-shutdown-bios-shutdown-disabled-hold.png) |

- The screen shows `Windows Boot Manager (Server IP: 10.43.0.1)`, `Windows failed to start. A recent hardware or software change might be the cause.`, three repair steps, `Status: 0xc000000f`, and `Info: A required device isn't connected or can't be accessed.` The footer reads only `ENTER=OS Selection`. No countdown shows, and nothing on the screen names a timer (`runs/751/<run>/frames-read.txt`).
- The harness picked the `hold` and `last-screen` frames (`derived/selected.txt`). In both runs they are the same file, `2ba5c54f...3a01`, 12075 bytes. The repository holds both frames of each run, all the same image.

## The early-end rule

The owner's rule for a VM that ends before a stop rule fires was in force ([Owner input on #445](https://github.com/Tsukidy/deployarr/issues/445#issuecomment-7562298355), as [The early-end rule](standard-boot-menu.md#the-early-end-rule) of the standard boot menu page gives it). An early end counts as a result only with three proofs and one repeat that ends the same way.

The plan declared before any run (`plans/751/plan.md`, The early-end rule):

| Run | Expected | Also a result | Stops the work |
| --- | --- | --- | --- |
| `bios-missing-sdi` | No early end. The error screen until `error-quiet+185` | A power-off by the timer with all three proofs, then one repeat | Any other end |
| `bios-shutdown-disabled` | No early end | None. The owner's choice for #569's run with the element applied to #569 only | Any early end |

For both runs, a QMP `RESET` event, a second DISCOVER, a changed host boot ID, or a power-off outside 55 to 65 s after the error screen would have stopped the work. None came.

Both runs reached the expected row. Each `derived/early-end.txt` reads `stop-rule=error-quiet+185` and `EARLY-END=none host_same_boot=yes`, with the same boot ID before and after and `journal_boot_markers=0` (`journal_window_lines` 22 and 34). No repeat ran.

## Captures

| File | What it holds |
| --- | --- |
| [`bios-error-screen-shutdown-bios-missing-sdi.pcapng`](captures/bios-error-screen-shutdown-bios-missing-sdi.pcapng) | `bios`, the `missing-sdi` store, reduced |
| [`bios-error-screen-shutdown-bios-shutdown-disabled.pcapng`](captures/bios-error-screen-shutdown-bios-shutdown-disabled.pcapng) | `bios`, the store with `16000074`, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`, and the `hold` and `last-screen` frames of its run. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments (`dumpcap-proc.txt`). `derive` wrote the committed copies through `tshark -Y 'not tftp.opcode == 4'`, which drops the TFTP ACKs. The full captures stay on the lab host as `runs/751/<run>/capture.pcapng`.

| Run | Full capture | Committed copy |
| --- | --- | --- |
| `bios-missing-sdi` | 1,690 packets, 138,552 bytes, SHA-256 `d33abb890276de5da6f419ea024bf8f1f9b2ab3fce520bb96e9f18fcd94afe9a` | 30 packets, 5,644 bytes, SHA-256 `78353f3596fd497b9b17aae618c3435ec76039f1ed5edf6ff61ce904c3e5fdc8` |
| `bios-shutdown-disabled` | 1,690 packets, 138,552 bytes, SHA-256 `fb4a76b183204d71a403b78d99f9848a3f1596bef8044e96a5ae981d476f3599` | 30 packets, 5,644 bytes, SHA-256 `2d7fc72e979f155bb0bcf49f37f6909c2fc20432879b76cec66b66b528fb6353` |

- The counts come from each run's `derived/capture-checks.txt`. Each committed copy holds 10 RRQs, 7 OACKs, 6 TFTP errors, 7 DHCP packets, and no ACK. The `dumpcap` logs report 1690 packets received and 0 dropped.
- The TFTP data and fragment check from [Run an experiment](../../lab/pxe-experiment.md#check-and-commit-a-capture) of the lab guide prints nothing for the full and the committed captures. So do the filters `udp.payload[0:2] == 00:03` and `ipv6.fragment or ipv6.fraghdr` (`capture-checks.txt`). The lab guide's check, run on the copies in the repository, prints nothing (`derived/commit-tshark-check.txt`, empty).
- `copy` printed `COPIED` for each run, with the SHA-256 of each copied file (`derived/copy.txt`). No committed file is a Windows file. `derive` fails when a file's SHA-256 is in `tftp/manifest.txt` or in the root ([Run an experiment with the harness](../../lab/pxe-experiment.md#run-an-experiment-with-the-harness)), and it passed (`derived/derive-ok`, `derived/commit-checks.txt`).

The raw evidence stays on the lab host in `runs/751/`: the prototype logs, the QMP logs, every screendump, the clock stamps, the stores, the build records, and the tools.

## Commands

The plan the runs followed is `plans/751/plan.md`. `$LAB` is `~/deployarr-lab/main`, and `R` is `~/deployarr-lab/runs/751`. The harness started the prototype, the capture, and the VM, as [Run an experiment with the harness](../../lab/pxe-experiment.md#run-an-experiment-with-the-harness) says. Each run's `prototype-proc.txt`, `dumpcap-proc.txt`, and `qemu-cmdline.txt` record the command lines of the real processes.

```bash
bash $R/tools/build_stores.sh
sudo env LAB_NET=2 $LAB/tools/lab/network.sh up
sudo env LAB_NET=2 $LAB/tools/lab/check.sh bios
LAB_NET=2 $LAB/tools/lab/experiment.sh idle
$LAB/tools/lab/experiment.sh root $R/experiment.conf bios-missing-sdi
$LAB/tools/lab/experiment.sh root $R/experiment.conf bios-shutdown-disabled
LAB_NET=2 timeout 900 $LAB/tools/lab/experiment.sh run $R/experiment.conf <run>
$LAB/tools/lab/experiment.sh derive $R/experiment.conf <run>
python3 -I $R/tools/timer.py $R/<run> > $R/<run>/derived/timer.txt
diff $R/<run>/derived/rrq-seq.txt ~/deployarr-lab/runs/346/bios-missing-sdi/derived/rrq-seq.txt
$LAB/tools/lab/experiment.sh copy $R/experiment.conf <run>
sudo env LAB_NET=2 $LAB/tools/lab/network.sh down
```

| File | SHA-256 |
| --- | --- |
| `experiment.conf` | `abd12d63cf0fa8a6824fad7f84952866d9e873309faebb999da1a0cbb55bb1c5` |
| `tools/build_stores.sh` | `7e207a4b148f00f03c206ee9ea0561c37fd822fd05480994e1de87c40beb85e1` |
| `tools/regf_check.py` | `ed7721831959417ee8f2810d9142d9ebfd1eabf90648d809ee578fff70026add`, #346's script unchanged |
| `tools/timer.py` | `5b4837d1265c32f7de8bc15bebc4e367b6ec4731c0f9e4da9ae18d7347043e2b` |
| `tools/fileinfo.py` | `42585203ee67a1ac5e38c0129cee35dee9cd5102a494bbae0f03e23d98753347` |
| `tools/scan_strings.py` | `9c9d70c44f783bf31ec0da102f4321ffc6c975865c0aa2f2bb27c6df012c14b6` |

`runs/751/tools/tools.sha256` holds these hashes. `tools/from-569/` keeps #569's originals of the copied scripts, and `tools/diff-from-569.txt` holds the diff. A grep of the tools and the config for other tickets' run folders, worktrees, and branches, with its reading, is `runs/751/tools-grep-other-tickets.txt`. `build_stores.sh` reads #346's store and command file on purpose.

## What is inferred

- That `bootmgr.exe` has no error-screen timer at all is inferred. The runs show no power-off, reset, or screen change for about 185 s after the error screen. A plain scan of the boot managers (`runs/751/host/scan-strings.txt`, counts only) finds the UTF-16 string `Menu timeout: Resetting device.` once in the 2023-signed `bootmgfw.efi` 10.0.28000.367 from `tftp/2023`, where #569 read the timer's code ([The element](error-screen-shutdown.md#the-element)), and zero times in `bootmgr.exe` 10.0.26100.9444. So the scan compares two builds. A control scan of the 2011-signed `bootmgfw.efi` in `tftp/2011`, 3087400 bytes, `4bb32c30...9092`, finds the string once too, but that file is also 10.0.28000.367 (`runs/751/host/scan-strings-control-2011-bootmgfw.txt`). So the string does not depend on the signing certificate. No UEFI boot manager of build 10.0.26100.9444 was scanned, so the scan cannot show whether `bootmgr.exe` lacks the string because it is the BIOS boot manager or because of its build. The scan finds other UTF-16 strings in `bootmgr.exe`, such as `\Windows\System32\boot\winload.exe`, so its strings are not hidden from the scan. No code of `bootmgr.exe` was read.
- `bootmgr.exe`, an x86 file (PE machine `0x014c`), holds the dword `0x16000074` five times. The byte `0x68`, the opcode of `push imm32`, comes before each of the five. That they are `push 0x16000074` instructions is inferred, because no one disassembled them. The 2023-signed `bootmgfw.efi` holds the dword six times, which #569 read as `mov edx,0x16000074`, one in the timer's function and five in the BitLocker screens ([The element](error-screen-shutdown.md#the-element)). That `bootmgr.exe` reads the element only outside its error screen is inferred from these counts, not read from code. No run reached a BitLocker screen.
- Microsoft's text for `16000074` names UEFI systems only ([The element](error-screen-shutdown.md#the-element)). These runs fit it.
- That run 8 would also have kept its screen past 61 s is inferred. It had the same store, the same root files, the same boot files, the same requests, and the same screen text as `bios-missing-sdi` ([How run 8 compares](#how-run-8-compares)), on another lab network and another host boot.
- That a physical BIOS PC behaves like the `bios` VM is inferred. The VM's firmware is SeaBIOS with iPXE. A PC's firmware and PXE ROM differ.

## Not covered

- Runs longer than about 185 s after the error screen.
- The F8 menu, and any screen behind `ENTER=OS Selection`. No run sent a key.
- Other boot errors than a missing `boot.sdi`, the BitLocker recovery screens of `bootmgr.exe`, the two-stage chain, and physical PCs.
- Whether `16000074` changes anything else in `bootmgr.exe`, such as the F8 menu that Microsoft's text names.

## What changes in deployarr

- In the lab, the error screen of the 2011-signed `bootmgr.exe` for a missing `boot.sdi` stayed on the `bios` VM for about 185 s, with and without `16000074`, until the run script stopped the VM. No power-off or reset came. On `uefi2023`, the same error powered the VM off about 60 s after the screen showed ([Result](error-screen-shutdown.md#result)). So a BIOS PC that hits a boot error before WinPE is expected to keep the error screen, with its status code, until someone acts (inferred past 185 s, and for physical PCs, [What is inferred](#what-is-inferred)).
- The BIOS template needs no `16000074`. The screen already stays without it, and the element showed no effect on `bios`. The template script writes no such element today (`tools/bcd/New-BcdStores.ps1:72` to `98`), and [BCD](../../architecture/pxe.md#bcd) records the owner's choice to leave it out of the UEFI template. Leaving it out of the BIOS template too keeps the two templates' `{bootmgr}` the same.
- So an error before WinPE ends differently by firmware. A UEFI PC powers off or resets after about a minute (inferred, [What changes in deployarr](error-screen-shutdown.md#what-changes-in-deployarr)). A BIOS PC stays on at the error screen when nobody is there (inferred past 185 s). The server's TFTP log records the failed request either way, as the prototype's log did.
- [BCD](../../architecture/pxe.md#bcd) says that the BIOS template is untested for the timer and that #751 tracks the run. A separate pull request can record this result there.

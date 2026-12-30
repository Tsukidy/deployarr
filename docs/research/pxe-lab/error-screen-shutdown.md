# The boot error screen's shutdown timer in the PXE lab

This page records whether the boot error screen's 1-minute shutdown timer ended run 7 of #346, for [#569](https://github.com/Tsukidy/deployarr/issues/569). Run 7 served the `missing-sdi` store to the `uefi2023` VM with the 2023-signed `bootmgfw.efi`. QEMU exited about 60 s after the error screen, and [How run 7 ended](other-boot-fonts.md#how-run-7-ended) left the cause unknown. Here the same store and root ran twice as in run 7, and once with the `{bootmgr}` element `16000074`, `BcdLibraryBoolean_BootShutdownDisabled`, set to true. Each run recorded QEMU's QMP events and the host's boot ID. The runs are from 2026-12-10, on the lab host.

Paths in code font that start with `runs/`, `captures/`, `tftp/`, or `plans/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository.

## Result

| Run | `16000074` in `{bootmgr}` | How the VM ended | QMP `SHUTDOWN` event | First error-screen frame to the `SHUTDOWN` event | Host boot ID before and after |
| --- | --- | --- | --- | --- | --- |
| `uefi2023-missing-sdi` | Absent, as in run 7 | The guest powered off. QEMU exited by itself before any stop rule fired | `"guest": true`, `"reason": "guest-shutdown"` | 60.302 s from frame `0008`, 60.253 s from frame `0009` | The same, `b0849800-672a-4825-9740-81d1c72dc6e6` |
| `uefi2023-missing-sdi-repeat` | Absent | The same | `"guest": true`, `"reason": "guest-shutdown"` | 60.445 s from frame `0009` | The same |
| `uefi2023-shutdown-disabled` | True | The run script stopped it, 180 s after the `missing.sdi` request. The error screen showed until the stop | `"guest": false`, `"reason": "host-qmp-quit"`, the script's own `quit` | 179.890 s from frame `0009` | The same |

- Without `16000074`, the guest powered itself off about 60 s after the error screen, in both runs. QEMU reported a guest shutdown on QMP each time, and the host did not reboot. With `16000074` set to true, the same screen stayed for 180 s with no power-off, and only the run script's `quit` ended the VM.
- So the timer explains run 7's power-off. Run 7 used the store, root, boot manager, and VM of the runs without the element ([The TFTP roots](#the-tftp-roots)). Its frames, requests, and timing match theirs ([How run 7 compares](#how-run-7-compares)). That run 7 ended by this timer is still inferred, because run 7 itself recorded no QMP event ([What is inferred](#what-is-inferred)).
- Both runs without the element meet the owner's early-end rule, with all three proofs and a repeat that ended the same way ([The early-end rule](#the-early-end-rule)).
- The element changed nothing on the screen. Every complete error-screen frame of the three runs is the same PNG file as run 7's error frame, SHA-256 `51eb6f28bd3a731db35f06f2d48cc0c1f937e6f941502ce5166632436d4d6514`. The footer still reads `ENTER=OS Selection` and `ESC=UEFI Firmware Settings`, and no countdown shows ([Screens](#screens)).
- The plan declared before the runs that the run with the element might also power off, and that it would then get one repeat ([Owner input on #569](https://github.com/Tsukidy/deployarr/issues/569#issuecomment-7578229822)). It did not power off, so it needed no repeat.

## The element

Microsoft's [BcdLibraryElementTypes](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/bcd/bcdlibraryelementtypes) page lists `BcdLibraryBoolean_BootShutdownDisabled = 0x16000074`: "Disables the 1-minute timer that triggers shutdown on boot error screens, and the F8 menu, on UEFI systems. The element data format is BcdBooleanElement." It adds "This value is supported starting in Windows 8 and Windows Server 2012." The page was read on 2026-12-10 (`plans/569/msft/`, `ms.date` 2018-05-31).

The plan read where the lab's 2023-signed `bootmgfw.efi`, SHA-256 `25d8869e...d1f2`, reads the element. It used the disassembly and Microsoft's public symbols that #445 made, outside the repository (`plans/445/re/`, `plans/569/re/timer-findings.txt`). Addresses are virtual addresses at the image base `0x10000000`. These readings come from names and partial code, so the page labels them inferred.

| Address | In function | What the code does (inferred) |
| --- | --- | --- |
| `0x10046309` to `0x1004631b` | `BmDisplayDumpError` (`0x100461a4`) | After `BmpDisplayDumpErrorStandard`, calls `BlGetApplicationEntry` and reads boolean `0x16000074` from that entry's options with `BlGetBootOptionBoolean`. The application entry is the boot manager's own, `{bootmgr}` |
| `0x1004632b` to `0x10046347` | `BmDisplayDumpError` | With the element true and `[r12]` not equal to `ebx` (`0x1004632f`), it turns the timer off. Otherwise, including with the element true and `[r12]` equal to `ebx`, it takes a start time from `BlTimeGetRelativeTimeEx` |
| `0x1004649d` to `0x100464a8` | `BmDisplayDumpError` | In its input loop, compares the time since the start with `0x3c`, 60 seconds, and goes on waiting while it is not above that |
| `0x100464ae` to `0x10046550` | `BmDisplayDumpError` | Logs the UTF-16 string "Menu timeout: Resetting device." and calls `BlFwShutdown` (`0x10046550`) or `BlFwReboot` (`0x1004654a`), chosen by the same `[r12]` and `ebx` compare at `0x100464bf`: `BlFwShutdown` when they differ. What `[r12]` and `ebx` hold is not read |
| `0x1004634a`, `0x1004650e` to `0x10046545` | `BmDisplayDumpError` | When `r15` is 2 (`0x1004634a`), it jumps to `0x1004650e`. There, with the timer on, it stalls in a loop until more than `0x1e`, 30 seconds, have passed (`0x10046540`), then jumps to the same end at `0x100464ae`. With the timer off, it returns. What `r15` holds is not read, and no run is known to have taken this path |

Read together, the element appears to stop the timer only when the timeout would end in `BlFwShutdown`, because `0x1004632f` and `0x100464bf` compare the same `[r12]` and `ebx`. On the `BlFwReboot` branch the timer runs even with the element set (inferred). The runs took the `BlFwShutdown` branch: without the element they ended in a guest shutdown, not a reset.

The file has five more `mov edx,0x16000074` sites, each before `BlGetBootOptionBoolean`, in the BitLocker recovery screens, such as `FvepDisplayDefault` (`0x1004b9c8`). No run reached them. The runs bear out the reading: no power-off with the element, and a guest shutdown, not a reset, without it.

## The store variants

`runs/569/tools/build_stores.sh` built the stores on 2026-12-10 at 06:56:12 UTC into `runs/569/stores/`, and printed `BUILD-OK` (`stores/build.txt`). The source store is the lab's default `tftp/2011/boot/uefi.bcd`, 12288 bytes, `c0164082...0224`, the manifest's hash for both `tftp/2011/boot/uefi.bcd` and `tftp/2023/boot/uefi.bcd`. No source store was opened for writing.

| Store | Bytes | SHA-256 | What it is |
| --- | --- | --- | --- |
| `uefi-missing-sdi.bcd` | 16384 | `bef47eeb36033baa0973a6053b0bf53c67d8e2f815097627a2a09a236dc85f74` | #346's `missing-sdi` store, copied and checked by hash. It sets `{ramdiskoptions}` element `32000004` to `\boot\missing.sdi` ([The store variants](other-boot-fonts.md#the-store-variants)) |
| `uefi-shutdown-disabled.bcd` | 16384 | `65e116ffb89af989012c48f0fb3a73671bd6094f4c80b8a14755b4e06b44e581` | The same store with `{bootmgr}` element `16000074` set to true |

The script did this:

1. It copied #346's command file `runs/346/stores/uefi-missing-sdi.bcd.hivexsh`, 126 bytes, and checked its SHA-256, `2b00939e...1f39b0`, against [The command files](other-boot-fonts.md#the-command-files). It ran the file with `hivexsh -w` on a copy of the source store. The result equals #346's store byte for byte (`build.txt`, `SAME-AS-346-MISSING-SDI`).
2. It wrote the element's commands to `uefi-shutdown-disabled.element.hivexsh`, 111 bytes. They write the boolean as one byte, `hex:3:01`, the way #346's `menu` command file writes `26000020`.
3. It joined the two into `uefi-shutdown-disabled.bcd.hivexsh`, 237 bytes: the `missing-sdi` commands without their closing `commit` and `exit`, then the element's commands, then `commit` and `exit`. It ran that file with `hivexsh -w` on a fresh copy of the source store, in one session, as #346 built each variant.

The `uefi-shutdown-disabled` command file:

```text
cd \Objects\{ae5534e0-a924-466c-b836-758539a3ee3a}\Elements
cd 32000004
setval 1
Element
string:\boot\missing.sdi
cd \Objects\{9dea862c-5cdd-4e70-acc1-f32b344d4795}\Elements
add 16000074
cd 16000074
setval 1
Element
hex:3:01
commit
exit
```

| Command file | Bytes | SHA-256 |
| --- | --- | --- |
| `uefi-missing-sdi.bcd.hivexsh`, #346's | 126 | `2b00939e68c908939fa33da2140c3a40155624f69cc82104120c4ba3be1f39b0` |
| `uefi-shutdown-disabled.bcd.hivexsh` | 237 | `e263787d296e01fddc07fad17baf16b6246883f012bafb99a071ed616b5c9658` |
| `uefi-shutdown-disabled.element.hivexsh` | 111 | `2c05783068c08e00350c3c3c9b213b7119e86d9aa945d4c150007a223090a640` |

The checks, from `stores/`:

- A dump of every object's description and every element of the new store, diffed against #346's store, shows exactly one added line, `{9dea862c-5cdd-4e70-acc1-f32b344d4795} 16000074 "Element"=hex(3):01` (`diff/uefi-shutdown-disabled.bcd.vs-346-missing-sdi.dump.diff`).
- In both stores, `{bootmgr}` has `23000003` naming the loader `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e01}`, the timeout `25000004` of 30, and `1200004a` set to `\boot\fonts`, and has no `26000020` or `16000020`. `{ramdiskoptions}` `32000004` is `\boot\missing.sdi` (`diff/*.elements.txt`). Only the new store has `16000074`.
- `regf_check.py` reads each store as `sig=ok`, both sequence numbers 36, version 1.3, hive bins 12288 bytes, and a correct header checksum, `verdict=CLEAN` (`regf.txt`).
- A second build of the new store from the same source and command file, in a scratch folder, gave the same SHA-256, `65e116ff...e581`, and equals the built store byte for byte (`rebuild.txt`, `SAME-AS-BUILD`).

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04, kernel `7.0.0-44-generic`, `nproc` 6, 15428 MiB of memory. Run 7 ran on `7.0.0-43-generic`. Each run's `env.txt` records `uname -r` |
| Host boot | 20:29:41 UTC on 2026-12-09, boot ID `b0849800-672a-4825-9740-81d1c72dc6e6`. All three runs ran on this boot ([The early-end rule](#the-early-end-rule)) |
| Lab check | `main`'s `network.sh down`, then `up` with the uplink off, at 07:09:20 UTC, then `check.sh`, which printed `RESULT PASS` (`runs/569/host/check-session.txt`). `baseline.sh` then wrote the session baseline `runs/569/host/baseline-session-18788d2.txt`. The snapshots taken just before and after the runs compare the same with it (`BASELINE-SAME`) |
| Lab scripts and PXE prototype | `tools/lab/` and `tools/pxe-prototype/` in the lab checkout `~/deployarr-lab/main` at `18788d2`, with no local change. Each run's `env.txt` reads `lab_pin=18788d2...` and `pin_diff=none` |
| Network | `network.sh status` read `The uplink is off. net.ipv4.ip_forward = 0.` after the runs (`host/network-status-end.txt`) |
| Chain | `--chain single`, with the default store path `boot\uefi.bcd` in option 252, each root holding its store at that path. Each run's `times.txt` reads `store_served=yes`, a complete 16384-byte transfer |
| `uefi2023` VM | Its variable store was a fresh copy of `OVMF_VARS_4M.win23.fd`, checked with `cmp` (`vmfolder.txt`). After each run, `virt-fw-vars` read `SecureBootEnable    : bool: ON` from it (`derived/secure-boot.txt`). QEMU's command line has neither `-no-reboot` nor `-no-shutdown` (`qemu-cmdline.txt`), as in run 7 |
| VM folders | `runs/569/<run>/uefi2023/`, new for each run, through `LAB_DIR=runs/569/<run>`. `host/labvm-before.txt` and `host/labvm-after.txt` are the same |
| QMP | QEMU's second socket, `-qmp unix:<run>/qmp.sock`, read only by `qmp_events.py`, which sends only `qmp_capabilities` and logs each message with the host's time (`qmp-events.log`) |
| Screendumps | About one a second, one more when a new log line names a font or `missing.sdi`, and a last one before the script's stop. Each run's `shots/shots.tsv` lists them. A frame's time is its file's modification time |

| Run | VM start | `missing.sdi` request, by the prototype log | Stop rule |
| --- | --- | --- | --- |
| `uefi2023-missing-sdi` | 07:10:52.626 | 07:11:00.191 | `vm-ended-early` |
| `uefi2023-missing-sdi-repeat` | 07:12:44.191 | 07:12:52.518 | `vm-ended-early` |
| `uefi2023-shutdown-disabled` | 07:14:24.666 | 07:14:32.676 | `error+180` |

`error+180` stops a run 180 s after the run script sees the `missing.sdi` request, whatever the log does next. #346's rule for this store, `error-quiet+60`, would have stopped each run about 60 s after its last log line, the time of the timer under test. A VM that ends before any rule fires is `vm-ended-early`.

### The TFTP roots

Each root sits outside the repository, in `runs/569/roots/<run>`, built by #445's `build_root.sh` retargeted to `runs/569`. Each was built with run 7's commands (`runs/346/roots/uefi2023-missing-sdi-build.txt`). `X` is the root, and `<store>` is `uefi-missing-sdi.bcd` or `uefi-shutdown-disabled.bcd`:

`cp -al tftp/2023 X`; `rm -r X/boot/fonts`; `cp -al tftp/2011/boot/fonts X/boot/fonts`; `rm X/boot/uefi.bcd`; `cp stores/<store> X/boot/uefi.bcd`; `chmod 0444 X/boot/uefi.bcd`

Each build file records `files=31 links=30 variants=1 not_a_link=0`, `same-tree`, and `ROOT-OK`. Each also compares its hash list, every file but `boot.wim`, with run 7's. The two roots without the element print `SAME-FILES-AS-RUN-7`. The root with the element prints `ONLY-STORE-DIFFERS-FROM-RUN-7`, with one changed line, `boot/uefi.bcd`. After the runs, the roots were removed with `rm -r`, which unlinks only.

## Versions

`runs/569/host/versions-before.txt` and `host/versions-after.txt` are the same. They list QEMU 10.2.1, OVMF 2025.11, swtpm 0.10.1, dnsmasq 2.92, tshark 4.6.4, Python 3.14.4, and OpenSSL 3.5.5, the versions of the standard boot menu page's [Versions](standard-boot-menu.md#versions). The firmware hashes are the same before and after too.

The runs served these files. Each size and SHA-256 comes from the `served` lines of `derived/requests.txt`.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/bootmgfw.efi`, 2023-signed | All three | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/uefi.bcd`, `uefi-missing-sdi.bcd` | The two runs without the element | 16384 | `bef47eeb36033baa0973a6053b0bf53c67d8e2f815097627a2a09a236dc85f74` |
| `boot/uefi.bcd`, `uefi-shutdown-disabled.bcd` | `uefi2023-shutdown-disabled` | 16384 | `65e116ffb89af989012c48f0fb3a73671bd6094f4c80b8a14755b4e06b44e581` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | All three | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |

## The runs

Each run made the 29 requests of run 7, in the same order and with the same options (`derived/rrq-diff-run7.txt`, `SAME-AS-RUN-7`). RRQ 27 asked for `\boot\missing.sdi` and got File not found. RRQs 28 and 29 asked for `\boot\fonts\wgl4_boot.ttf`, and RRQ 29 completed. No `boot.sdi`, `boot.wim`, or `UnlockToken.pol` transfer followed, as in [Run 7](other-boot-fonts.md#run-7-missing-sdi). Each capture holds one DISCOVER from the VM (`capture_discovers=1`), so no run's VM started PXE again. Each `serial.log` ends with OVMF's `BdsDxe: starting Boot0003` line, as run 7's does.

`timer.py` measured each end from the run's own files (`derived/timer.txt`, `runs/569/derived-page/end-times.txt`). The first error-screen frame is the first lit frame at or after the `missing.sdi` request. The screen cannot have appeared before that request, so the later of the request and the frame before gives its earliest time. The QMP times are the events' own `timestamp` fields. The other times come from the run script's stamps in `times.txt`.

### Run 1, `uefi2023-missing-sdi`

| Event | Time | After the first error-screen frame |
| --- | --- | --- |
| `\boot\missing.sdi` request | 07:11:00.191 | |
| First error-screen frame, `0008`, the screen part drawn | 07:11:00.226 | 0 |
| First complete error-screen frame, `0009` | 07:11:00.275 | 0.049 s |
| Last screendump, `0066` | 07:11:59.879 | 59.653 s |
| QMP `SHUTDOWN`, `"guest": true`, `"reason": "guest-shutdown"` | 07:12:00.528 | 60.302 s |
| QMP socket closed (the reader's `EOF`) | 07:12:00.530 | 60.304 s |
| Run script sees QEMU gone, `vm-ended-early` | 07:12:00.892 | 60.666 s |

- Frame `0008` shows the error screen while the boot manager draws it. It has the title bar, the `Windows failed to start` text, the three steps, and `Status: 0xc000000f`, but `Info:` has no text after it and the footer is missing (`derived-page/frames-read.txt`). Frame `0009`, 0.049 s later, is the complete screen. So the screen finished drawing by frame `0009`, 0.049 s after frame `0008`, less than about 0.092 s after the `missing.sdi` request (07:11:00.191 to the end of frame `0009`'s screendump at 07:11:00.283, `shots/shots.tsv` row 9). The time to the `SHUTDOWN` event is 60.302 s from the first frame and 60.253 s from the first complete frame. `early_end.py` measures from the first frame of the last segment of frames with one set of text bands, which is `0009`.
- From the earliest time the screen can have appeared, the request at 07:11:00.191, the event came 60.337 s later.
- `qemu_exit=0`, no `terminating on signal` line in `vm.out`, and the QMP log holds only `RTC_CHANGE` and the one `SHUTDOWN` event.

### Run 2, `uefi2023-missing-sdi-repeat`

| Event | Time | After the first error-screen frame |
| --- | --- | --- |
| `\boot\missing.sdi` request | 07:12:52.518 | |
| First error-screen frame, `0009`, complete | 07:12:52.822 | 0 |
| Last screendump, `0067` | 07:13:52.473 | 59.651 s |
| QMP `SHUTDOWN`, `"guest": true`, `"reason": "guest-shutdown"` | 07:13:53.267 | 60.445 s |
| QMP socket closed | 07:13:53.269 | 60.447 s |
| Run script sees QEMU gone, `vm-ended-early` | 07:13:53.485 | 60.664 s |

- No frame caught the screen part drawn. Frame `0008`, at 07:12:51.766, is before the request. From the request, the event came 60.749 s later.
- `qemu_exit=0`, no signal line, and the QMP log holds only `RTC_CHANGE` and the one `SHUTDOWN` event.

### Run 3, `uefi2023-shutdown-disabled`

| Event | Time | After the first error-screen frame |
| --- | --- | --- |
| `\boot\missing.sdi` request | 07:14:32.676 | |
| First error-screen frame, `0009`, complete | 07:14:33.292 | 0 |
| Frames on each side of the 60.3 to 60.4 s at which runs 1 and 2 powered off, `0067` and `0068`, both the error screen | 07:15:32.916 and 07:15:33.964 | 59.624 s and 60.672 s |
| Last screendump before the stop, `0183` | 07:17:33.164 | 179.872 s |
| Run script's stop, `error+180`, then HMP `quit` | 07:17:33.172 | 179.881 s |
| QMP `SHUTDOWN`, `"guest": false`, `"reason": "host-qmp-quit"` | 07:17:33.182 | 179.890 s |
| QEMU gone, `vm-exited` | 07:17:33.294 | 180.003 s |

- Frames `0009` to `0183`, 175 frames over 179.872 s, are each the same PNG file as run 7's error frame (`derived-page/run7-frame-count.txt`). The screen did not change at or after 60 s.
- Frame `0008`, at 07:14:32.233, is before the request. It shows OVMF's PXE text and the TianoCore logo (`derived-page/frames-read.txt`).
- `qemu_exit=0`, and the QMP log holds only `RTC_CHANGE` and the one `SHUTDOWN` event, from the script's `quit`.

### How run 7 compares

| Run | First error-screen frame to QEMU's end | Error frame | Requests |
| --- | --- | --- | --- |
| Run 7 of #346 | 60.630 s to the run script's `vm-ended-early` stamp. No QMP log | `51eb6f28...6d4d6514` | 29 |
| `uefi2023-missing-sdi` | 60.666 s to `vm-ended-early`, 60.302 s to the `SHUTDOWN` event | The same file | The same 29 |
| `uefi2023-missing-sdi-repeat` | 60.664 s to `vm-ended-early`, 60.445 s to the `SHUTDOWN` event | The same file | The same 29 |

Run 7's time is what `timer.py` gives from run 7's own files in `runs/346/uefi2023-missing-sdi/`. #445's plan measured the same 60.630 s with `early_end.py` (`plans/445/plan.md`). In each run, the run script saw QEMU gone 0.2 to 0.4 s after the `SHUTDOWN` event, because its loop checks about once a second.

## Screens

| Run | The error screen, `hold` frame |
| --- | --- |
| `uefi2023-missing-sdi`, `0010.png`, 07:11:01.319 | ![uefi2023 VM, missing.sdi store, the boot error screen](captures/error-screen-shutdown-uefi2023-missing-sdi-hold.png) |
| `uefi2023-shutdown-disabled`, `0011.png`, 07:14:34.381 | ![uefi2023 VM, missing.sdi store with 16000074, the boot error screen](captures/error-screen-shutdown-uefi2023-shutdown-disabled-hold.png) |

- The screen shows `Windows Boot Manager (Server IP: 10.41.0.1)`, `Windows failed to start. A recent hardware or software change might be the cause.`, three repair steps, `Status: 0xc000000f`, and `Info: A required device isn't connected or can't be accessed.` The footer reads `ENTER=OS Selection` and `ESC=UEFI Firmware Settings`. No countdown shows, and nothing on the screen names the timer.
- `frames.py` picked `hold` and `last-screen` frames by #346's rule (`derived/selected.txt`). In every run both are the same file as run 7's committed frames, and `textrows.py compare` prints `text bands equal` against each (`derived/compare-run7-hold.txt`, `derived/compare-run7-last-screen.txt`). The repository holds the `hold` and `last-screen` frame of each run, all the same image.

## The early-end rule

The owner's rule for a VM that ends before a stop rule fires was in force ([Owner input on #445](https://github.com/Tsukidy/deployarr/issues/445#issuecomment-7562298355), as [The early-end rule](standard-boot-menu.md#the-early-end-rule) of the standard boot menu page gives it). An early end counts as a result only with three proofs and one repeat that ends the same way. The plan declared before any run that the runs without the element would end early. For the run with the element, the owner chose before any run that an early end with the proofs would count and get one repeat ([Owner input on #569](https://github.com/Tsukidy/deployarr/issues/569#issuecomment-7578229822)).

| Proof | `uefi2023-missing-sdi` | `uefi2023-missing-sdi-repeat` |
| --- | --- | --- |
| 1. The host did not reboot | Same boot ID before and after, `journal_boot_markers=0`, `journal_window_lines=26` | The same, `journal_window_lines=19` |
| 2. QEMU ended on the guest's own shutdown | One `SHUTDOWN`, `"guest": true`, `"reason": "guest-shutdown"`; `qemu_exit=0`; no signal line; no `timeout-term`, `still-running`, or `not-ours` stamp | The same |
| 3. An error screen about 60 s before the power-off | Frames `0009` to `0066`, the boot manager's error screen; 60.253 s, inside the rule's 55 to 65 s | Frames `0009` to `0067`; 60.445 s |

`derived/early-end.txt` of both reads `EARLY-END=proofs-hold`. The repeat ran right after run 1. `early_end.py same` found the same requests and the same text bands in the two `last-screen` frames, and printed `SAME-END` (`uefi2023-missing-sdi-repeat/derived/same-end.txt`).

The run with the element did not end early. Its `early-end.txt` reads `EARLY-END=none`, with the same boot ID before and after and `journal_boot_markers=0`.

## Captures

| File | What it holds |
| --- | --- |
| [`error-screen-shutdown-uefi2023-missing-sdi.pcapng`](captures/error-screen-shutdown-uefi2023-missing-sdi.pcapng) | `uefi2023`, the `missing-sdi` store, reduced |
| [`error-screen-shutdown-uefi2023-missing-sdi-repeat.pcapng`](captures/error-screen-shutdown-uefi2023-missing-sdi-repeat.pcapng) | Its repeat, reduced |
| [`error-screen-shutdown-uefi2023-shutdown-disabled.pcapng`](captures/error-screen-shutdown-uefi2023-shutdown-disabled.pcapng) | `uefi2023`, the store with `16000074`, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`, and the `hold` and `last-screen` frames of its run. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs. The full captures stay on the lab host in `captures/`.

| Run | Full capture | Committed copy |
| --- | --- | --- |
| `uefi2023-missing-sdi` | 2,768 packets, 225,864 bytes, SHA-256 `e60b330ec97252fd445225b27fb83b4e4dd808fe5446696bb826551076ae28c4` | 70 packets, 9,916 bytes, SHA-256 `135c690f9e1c44121ef3f5436b8c9e32c39777c4fac039fa5bc86feb751c0d11` |
| `uefi2023-missing-sdi-repeat` | 2,768 packets, 225,864 bytes, SHA-256 `7ebed3dc9ceb17c0c8b567d2ccca7b7d2ba56a17c837607a427ed670ce8ed0f4` | 70 packets, 9,916 bytes, SHA-256 `c6aa189ee19a316095d3a1c8e3f682f2c18a158a969eb6b762864e0b16cf581f` |
| `uefi2023-shutdown-disabled` | 2,768 packets, 225,864 bytes, SHA-256 `092dc5407858eeaef73e1e17f179ce2fb7d5da1b8bf3d75e3657c434ced03b67` | 70 packets, 9,916 bytes, SHA-256 `6dfd81796883ecbb60838bc2e22f7547a00f75e27893dd5f074b66e5e45490eb` |

- The counts come from each run's `derived/capture-checks.txt`. The `dumpcap` logs report 2768 packets received and 0 dropped.
- The TFTP data and fragment check from [Run an experiment](../../lab/pxe-experiment.md#check-and-commit-a-capture) of the lab guide prints nothing for the full and the committed captures. So do the filters `udp.payload[0:2] == 00:03` and `ipv6.fragment or ipv6.fraghdr` (`capture-checks.txt`). `copy.sh` ran the three checks again on the copies in the repository (`derived/copy.txt`).
- No committed file's SHA-256 is in `tftp/manifest.txt`, in the store list, or in a root's hash list (`derived/commit-checks.txt`).

The raw evidence stays on the lab host in `runs/569/`: the prototype logs, the QMP logs, the serial logs, every screendump, the clock stamps, the build records, and the scripts.

## Commands

The plan the runs followed is `plans/569/plan.md`. The scripts live in `runs/569/tools/`, and `runs/569/tools/tools.sha256` holds their hashes. They are #445's scripts, kept in `tools/from-445/`, retargeted to `runs/569` and the lab checkout at `18788d2`. `tools/diff-from-445.txt` holds the diff. A grep of the copied scripts for other tickets' run folders and worktrees, with its reading, is `runs/569/tools-grep-other-tickets.txt`. No script names another ticket's run folder for writing or another worktree. The scripts read #346's store, command file, and run 7's files on purpose.

```bash
bash ~/deployarr-lab/runs/569/tools/build_stores.sh
bash ~/deployarr-lab/runs/569/tools/build_root.sh uefi2023-missing-sdi
bash ~/deployarr-lab/runs/569/tools/build_root.sh uefi2023-shutdown-disabled
bash ~/deployarr-lab/runs/569/tools/run.sh uefi2023-missing-sdi
bash ~/deployarr-lab/runs/569/tools/derive.sh uefi2023-missing-sdi
bash ~/deployarr-lab/runs/569/tools/build_root.sh uefi2023-missing-sdi-repeat
bash ~/deployarr-lab/runs/569/tools/run.sh uefi2023-missing-sdi-repeat
bash ~/deployarr-lab/runs/569/tools/derive.sh uefi2023-missing-sdi-repeat
python3 -I ~/deployarr-lab/runs/569/tools/early_end.py same ~/deployarr-lab/runs/569/uefi2023-missing-sdi ~/deployarr-lab/runs/569/uefi2023-missing-sdi-repeat
bash ~/deployarr-lab/runs/569/tools/run.sh uefi2023-shutdown-disabled
bash ~/deployarr-lab/runs/569/tools/derive.sh uefi2023-shutdown-disabled
bash ~/deployarr-lab/runs/569/tools/copy.sh <run>
```

`run.sh` started the prototype, then the capture, then the VM, as [Run an experiment](../../lab/pxe-experiment.md#run-an-experiment-by-hand) says. `$LAB` is `~/deployarr-lab/main`. Each run's `prototype-proc.txt`, `dumpcap-proc.txt`, and `qemu-cmdline.txt` record the command lines of the real processes.

```bash
sudo -n timeout -s INT -k 10 660 python3 -B $LAB/tools/pxe-prototype/pxe_prototype.py --server-ip 10.41.0.1 --interface br-lab --root ~/deployarr-lab/runs/569/roots/<run> --chain single --no-block-log --log-file ~/deployarr-lab/runs/569/<run>/prototype.log
sudo -n dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -a duration:600 -w - > ~/deployarr-lab/captures/error-screen-shutdown-<run>.pcapng
LAB_DIR=~/deployarr-lab/runs/569/<run> timeout -k 15 420 $LAB/tools/lab/vm.sh uefi2023 -display none -monitor unix:~/deployarr-lab/runs/569/<run>/mon.sock,server,nowait -qmp unix:~/deployarr-lab/runs/569/<run>/qmp.sock,server,nowait
python3 -I ~/deployarr-lab/runs/569/tools/qmp_events.py ~/deployarr-lab/runs/569/<run>/qmp.sock ~/deployarr-lab/runs/569/<run>/qmp-events.log
```

| Script | SHA-256 |
| --- | --- |
| `build_stores.sh` | `b1d7c153510b81ee7a7080b8a415bcdafc87efba894cae83e984b36269e7d10f` |
| `build_root.sh` | `1e393816609066ec443476000afb809be9aaf1de19ba80e1c324c7705599d0d8` |
| `run.sh` | `4e5ee71864c6a3935993658a29ec4788092971cd9c7983a8a37b2399595c5d0f` |
| `idle.sh` | `40159ccf02f375516041b1a7410a1c2c5eecf9d89020ed59c909b9b40100783c` |
| `qmp_events.py` | `06343448f9b54b137e88f6826531279f8c3855ec2a0658bfd71e67b063c0363b`, #445's script unchanged |
| `derive.sh` | `78cbc1dac9bf367db3c637675b2b937efa3c4657d9cc04f754e45111cdce5c8b` |
| `timer.py` | `68343bcda263b7a4da30bb7802d0f9716eeccc8eb38fb0e8b2fbddc3b774aac8` |
| `early_end.py` | `4240dc8dc06530d4b0ef15ad5fadab25c37e12ec708d645691c3a49bf1d68ca0`, #445's script unchanged |
| `rrq.py` | `3ffaf5681db7d483ce3e2c1e8338f852b8cd1446b0e16bceb64282e7fb6f4f21`, #445's script unchanged |
| `frames.py` | `ce1963c8540d36e9357d3eb329243e522d82efbd5e6fe5e5cae9c73e8f519227`, #346's script unchanged |
| `textrows.py` | `89e24a012b23d6c6841a1f0173dbd918cda6aad36063705b809580f64fd21e83`, #222's script unchanged |
| `copy.sh` | `54b76a94095ddb619ac0fddc175ebc1fe791a1de4bc89ccb7d68255ee79e50b7` |

`run.sh` changes #445's script in its paths, its VM and variants, its lab pin, and its stop rules: `error+180` in place of `error-quiet+60`, and `cap+120`, for a run with no `missing.sdi` request, in place of `cap+240`. `idle.sh` finds QEMU, the prototype, and a lab check by each process's argument vector, not by `pgrep -f`. `derive.sh` compares each run with run 7 and runs `timer.py`, a new script that measures how the run ended.

## What is inferred

- That run 7 ended by the same timer is inferred. Run 7 had the same store, root files, boot manager, VM, requests, error frame, and timing to within 0.04 s as the two runs without the element ([How run 7 compares](#how-run-7-compares)). It recorded no QMP event, so its own power-off is still not observed directly.
- That the boot manager reads `16000074` from its own entry, `{bootmgr}`, and that the timer counts more than 60 seconds from a start time it takes after it draws the screen, are inferred from the code ([The element](#the-element)). The runs show the element working in `{bootmgr}`. They do not show whether it works in another object.
- What chooses between `BlFwShutdown` and `BlFwReboot` is not known. The same `[r12]` and `ebx` compare (`0x1004632f`, `0x100464bf`) appears to decide both that choice and whether the element turns the timer off. So the element appears to work only where the timeout would end in `BlFwShutdown`, and on the `BlFwReboot` branch the timer would run even with the element set (inferred from the code, not run). A 30-second wait on a path that `r15` chooses (`0x1004634a`, `0x1004650e`) is also not run. The runs ended by a guest shutdown, which fits the `BlFwShutdown` call (inferred). That this call reaches QEMU as the ACPI power-off that QEMU reports as `guest-shutdown` is inferred from the event.
- The timer starts after the screen is drawn (inferred from the code). The runs measure from the first frame, about 60.3 to 60.4 s to the power-off, which fits a count that ends after 60 whole seconds.
- The element did not change the screen's pixels. That it also turns off the F8 menu, as Microsoft's text says, is not tested. No run pressed a key.

## Not covered

- The `bios` VM and the 2011-signed `bootmgr.exe`. Microsoft's text names UEFI systems only. #346's run 8, the same store on `bios`, was stopped by its run script about 61 s after its `missing.sdi` request ([Run 8](other-boot-fonts.md#run-8-missing-sdi)). Two later runs of the same store on `bios`, with and without the element, kept the error screen for about 185 s with no power-off or reset, so `bootmgr.exe` showed no timer and the element showed no effect ([The boot error screen's shutdown timer on the bios VM in the PXE lab](bios-error-screen-shutdown.md#result)).
- The F8 menu, and any screen behind `ENTER=OS Selection` or `ESC=UEFI Firmware Settings`. No run sent a key.
- Other boot errors than a missing `boot.sdi`, the BitLocker recovery screens, the 2011-signed `bootmgfw.efi`, the two-stage chain, and physical PCs, whose firmware may turn the same call into a power-off in another way.
- The `BlFwReboot` branch. No run reset.

## What changes in deployarr

- In the lab, the error screen of the 2023-signed `bootmgfw.efi` for a missing `boot.sdi` powered the `uefi2023` VM off about 60 s after it showed. With `16000074` set to true in `{bootmgr}`, the screen showed for the full 180 s until the run script stopped the VM. That the screen stays with the element until someone acts is inferred from Microsoft's text and the code reading. The runs show it only on the branch that ends in shutdown, and the code suggests that it does not hold where the boot manager would reboot ([The element](#the-element), inferred). That the timer also ends other boot errors and physical UEFI PCs, by a power-off or by a reset, is inferred too ([What is inferred](#what-is-inferred), [Not covered](#not-covered)). The templates set no such element today (`tools/bcd/New-BcdStores.ps1:72` to `98`). So a deployarr PC that hits a boot error before WinPE is expected to power off or reset after about a minute (inferred).
- deployarr has a technician at the PC, who types the product key in WinPE. The error screen shows the status code and the reason, such as `Status: 0xc000000f`, and a PC that powered off shows nothing. So the UEFI template could set `16000074` to true, to keep the screen for the technician, where the boot manager would otherwise shut down (inferred, as above). The cost is a PC that stays on at the error screen when nobody is there, and an F8 menu that Microsoft's text says the element turns off (not tested). The server's TFTP log records the failed request either way, as the prototype's log did.
- The element is a boolean `{bootmgr}` element, stored as one byte, `hex(3):01` ([The store variants](#the-store-variants)). The template script writes the stores with `bcdedit`. Which `bcdedit` name sets `16000074` is not on Microsoft's page, so the script would need a way to write the element by its number (inferred to be possible, not tested).
- The BIOS template is not covered by these runs. On the `bios` VM, the 2011-signed `bootmgr.exe` kept its own error screen for the same missing `boot.sdi` for about 185 s with no power-off or reset, with and without `16000074`. So a BIOS PC is expected to keep the screen until someone acts, and the BIOS template needs no `16000074` (inferred past 185 s, [The boot error screen's shutdown timer on the bios VM in the PXE lab](bios-error-screen-shutdown.md#what-changes-in-deployarr)).
- [BCD](../../architecture/pxe.md#bcd) lists the `{bootmgr}` elements of the templates. A separate pull request can record the choice there: set `16000074` in the UEFI template, or leave it out and say that an error before WinPE powers off or resets a UEFI PC after about a minute.

# No fontpath element and no boot fonts folder in the PXE lab

This page records where each boot manager asks for its font when the BCD store has no `{bootmgr}` element `1200004a` (`fontpath`), and what it does when the TFTP root has no `boot/fonts` folder at all, for [#486](https://github.com/Tsukidy/deployarr/issues/486). The `bios` VM boots `pxeboot.n12` and then the 2011-signed `bootmgr.exe`. The `uefi2023` VM boots the 2023-signed `bootmgfw.efi`. These are the VMs that [An empty boot fonts folder in the PXE lab](no-boot-fonts.md) (#347) booted with an empty `boot/fonts`. Each VM also got a fresh control first. The runs are from 2026-12-09, on the lab host.

Paths in code font that start with `runs/`, `captures/`, `tftp/`, or `plans/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository.

## Result

| Run | TFTP root | Font requests and replies | `Loading files...` screen | WinPE |
| --- | --- | --- | --- | --- |
| `bios-control` | `tftp/2011`, unchanged, with `Fonts` | `\boot\fonts\wgl4_boot.ttf` twice, the second complete, 50096 bytes | 1024x768, the text of #222's control | Starts |
| `bios-no-element` | `tftp/2011` with a store that has no `fontpath` | `\boot\Fonts\wgl4_boot.ttf`, with a capital `F`, twice, the second complete, 50096 bytes | The same file as the control's frame | Starts |
| `bios-no-folder` | `tftp/2011` with no `boot/fonts` folder | `\boot\fonts\wgl4_boot.ttf` twice, File not found both times | 720x400, the text of #347's empty-folder run | Starts |
| `uefi2023-control` | `tftp/2023`, unchanged, with `Fonts_EX` | `\boot\fonts\wgl4_boot.ttf` twice, the second complete, 50120 bytes | 1280x800, the text of #222's control | Starts |
| `uefi2023-no-element` | `tftp/2023` with a store that has no `fontpath` | `\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf` twice, File not found both times | The same file as #347's empty-folder frame | Starts |
| `uefi2023-no-folder` | `tftp/2023` with no `boot/fonts` folder | `\boot\fonts\wgl4_boot.ttf` twice, File not found both times | 1280x800, the text of #347's empty-folder run | Starts |

- Without `fontpath`, each boot manager asked for the font at a path of its own. `bootmgr.exe` asked for `\boot\Fonts\wgl4_boot.ttf`, and `bootmgfw.efi` asked for `\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf`. Each asked twice and asked for no other path. The capture shows the same file names as the prototype's log (`runs/486/<run>/derived/tftp-rrq.tsv`).
- The prototype matches each part of a path without regard to case (`tools/pxe-prototype/tftp.py` lines 133 to 154). So `\boot\Fonts\` found the `boot/fonts` folder, and `bootmgr.exe` got the font and drew the control's screen. The root has no `EFI` folder, so `bootmgfw.efi` got File not found, and the screen showed the text of #347's empty-folder run, a text console (inferred, as on #347's page).
- A root with no `boot/fonts` folder gave the same requests as #347's empty folder, request for request and option for option (`derived/rrq-diff-347.txt`, `SAME-AS-347`), and the same text. This confirms the inference of [What is inferred](no-boot-fonts.md#what-is-inferred) on #347's page that a missing folder acts as an empty one.
- Every run loaded `boot.sdi` and `boot.wim`, asked for `UnlockToken.pol`, and started WinPE. Its last screendump shows the window `Administrator: X:\windows\system32\cmd.exe` at a prompt after `wpeinit` (`derived/winpe-read.txt`).
- Each fresh control made #222's requests and drew #222's text (`derived/screen.txt`, `FRESH-CONTROL-SAME-AS-222`). The host now runs another kernel than #347's runs ([Setup](#setup)), so the controls show that the lab still draws #222's pixels.

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04.1 LTS, kernel `7.0.0-44-generic`, AMD Ryzen 7 7700X, KVM, `nproc` 6. Before the runs, `free -m` gave 15428 MiB total and 14026 MiB available (`runs/486/host/env-before.txt`). #347's and #222's runs ran on `7.0.0-43-generic`. The host restarted onto `7.0.0-44-generic` at 18:40:52 UTC on 2026-12-09, before these runs, and did not restart during them. Every run's `env.txt` gives the same boot time. |
| Lab scripts and PXE prototype | `tools/lab/` and `tools/pxe-prototype/` in the lab checkout `~/deployarr-lab/main` at `ce47620`, with no local change. Each run's `env.txt` reads `lab_pin=ce47620...` and `pin_diff=none`. [Lab changes since #347](#lab-changes-since-347) gives the difference from #347's `dbea61c`. |
| Network | As in [Setup](boot-fonts.md#setup) of the boot fonts page. `network.sh status` reported `The uplink is off. net.ipv4.ip_forward = 0.` before and after the runs (`host/network-status-before.txt`, `host/network-status-after.txt`). |
| Chain | `--chain single`. Each prototype `started` line names `chain=single`, `dhcp_ports=67,4011`, the run's root, and the stores `boot\uefi.bcd` and `boot\bios.bcd`. Each run's `times.txt` reads `store_served=yes`. |
| `uefi2023` VM | Its variable store was a fresh copy of `OVMF_VARS_4M.win23.fd`, checked with `cmp` (`runs/486/<run>/vmfolder.txt`, `vars.fd-is-template-copy`). After each run, `virt-fw-vars` read `SecureBootEnable    : bool: ON` from it (`derived/secure-boot.txt`). |
| VM folders | `runs/486/<run>/<vm>/`, new for each run, through `LAB_DIR=runs/486/<run>`. `host/labvm-before.txt` and `host/labvm-after.txt` are the same. |
| Screendumps | One about every second, one more for each new log line of a font request or of `UnlockToken.pol`, and a last one before the stop, as in [Setup](no-boot-fonts.md#setup) of #347's page (`runs/486/<run>/shots/shots.tsv`). |

| Run | VM start | First RRQ | Font RRQs | `boot.wim` RRQ with `blksize` | `boot.wim` complete | `boot.wim` transfer | `UnlockToken.pol` RRQ | Last screendump |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `bios-control` | 18:59:07.239 | 7.387 s | 7.745 s, 7.746 s | 8.326 s | 110.325 s | 101.999 s | 110.644 s | 141.299 s |
| `bios-no-element` | 19:02:47.432 | 7.385 s | 7.743 s, 7.744 s | 8.295 s | 106.790 s | 98.494 s | 107.069 s | 137.983 s |
| `bios-no-folder` | 19:06:37.748 | 7.392 s | 7.753 s, 7.753 s | 8.876 s | 106.780 s | 97.904 s | 107.049 s | 138.051 s |
| `uefi2023-control` | 19:10:14.762 | 7.329 s | 7.957 s, 7.957 s | 8.255 s | 60.261 s | 52.006 s | 60.423 s | 90.426 s |
| `uefi2023-no-element` | 19:13:00.484 | 6.810 s | 7.433 s, 7.434 s | 8.071 s | 59.928 s | 51.857 s | 60.102 s | 91.447 s |
| `uefi2023-no-folder` | 19:16:01.095 | 7.236 s | 7.900 s, 7.900 s | 8.461 s | 60.358 s | 51.897 s | 60.523 s | 91.454 s |

The VM start comes from each run's `times.txt`, and the other times from the prototype's log, after the VM start (`runs/486/derived-page/timings.txt`). Each run stopped by the rule `loader+30`, 30 seconds after the first `UnlockToken` line. Each `boot.wim` transfer sent 393333 blocks with no retransmit. On `bios`, `boot.wim` took 97.9 to 102.0 seconds, where #347's took 91.0 and 92.6 seconds ([The `bios` VM](no-boot-fonts.md#the-bios-vm)). On `uefi2023`, it took 51.9 to 52.0 seconds, where #347's took 50.5 and 51.0 seconds. The controls' requests and text are #222's, so these runs read the difference as timing only.

### Lab changes since #347

`host/lab-diff-before.txt` holds `git diff dbea61c ce47620 -- tools/lab tools/pxe-prototype` in full. It changes three files, and none under `tools/pxe-prototype`.

- `tools/lab/vm.sh` changes a comment (#367).
- `tools/lab/lab.conf` adds `ISOLATE_TABLE=deployarr_lab_isolate` (#488).
- `tools/lab/network.sh` adds an nftables table that drops IPv4 that the host forwards between `br-lab` and another interface while the uplink is off (#488).

The VMs talk only to `10.41.0.1` and to dnsmasq on the bridge, so the runs' DHCP and TFTP do not pass that table (inferred from the comments in `network.sh`). The fresh controls made #222's requests and drew #222's text, which fits.

`host/versions-before.txt` and `host/firmware-before.txt` are the same files as #347's `runs/347/host/versions-before.txt` and `runs/347/host/firmware-before.txt`. So QEMU, SeaBIOS, OVMF, the iPXE ROM, swtpm, dnsmasq, tshark, and the `uefi2023` template are those of [Versions](no-boot-fonts.md#versions) on #347's page. Only the kernel changed.

## The stores

The `no-element` runs served the store variants that #346 built and did not serve, `runs/346/stores/bios-no-fontpath.bcd` and `uefi-no-fontpath.bcd` ([The store variants](other-boot-fonts.md#the-store-variants)). They still match #346's record, so they were not built again (`runs/486/stores/check.txt`).

| Store | Bytes | SHA-256 | Source store |
| --- | --- | --- | --- |
| `bios-no-fontpath.bcd` | 12288 | `2fb207fca9d02f2efd0fdf6de4d7b71e6eabe4ecf5a93347ad66179823ca457a` | `boot\bios.bcd`, `5682186b6906955f5f5e610aee7dc9eb66e3d5314d31141c5ff9b1a0750e7b0d` |
| `uefi-no-fontpath.bcd` | 12288 | `a259bfcafae7b967201a204b29688485685273e3a8776c5296fc3a0d0b43d874` | `boot\uefi.bcd`, `c0164082153aa4eeb826b68d9e3acb4ad815fbf64b8dc1b8a51ef0f02d010224` |

- `sha256sum -c` of `runs/346/stores/stores.sha256` prints `OK` for both. The source hashes are those of today's lab stores in `tftp/2011/boot/` and `tftp/2023/boot/`, and of `tftp/manifest.txt`.
- #346's `build_variants.py` ran `hivexsh -w` on a copy of each source store with this command file, 85 bytes, SHA-256 `47e17b2d65c84530fcfc5b5fb581d4392b57c7b552ae7eb6f0fad7150633b59f`, the same for both stores:

```text
cd \Objects\{9dea862c-5cdd-4e70-acc1-f32b344d4795}\Elements\1200004a
del
commit
exit
```

- A normalized `hivexml` diff against the lab store shows only the removal of node `1200004a` with the value `\boot\fonts`. `hivexsh` lists the `{bootmgr}` elements `12000004 23000003 24000001 25000004`, where the lab store has `12000004 1200004a 23000003 24000001 25000004`. No value in either variant holds the text `font`. `regf_check.py` gives `verdict=CLEAN` for both, with both sequence numbers 36 and a correct header checksum. These checks ran on 2026-12-09 (`runs/486/stores/check.txt`). #346 had checked only the stores it served.
- `{bootmgr}` is `{9dea862c-5cdd-4e70-acc1-f32b344d4795}`. Element `1200004a` is `FontPath`, which "Overrides the default location of the boot fonts" ([Element IDs](other-boot-fonts.md#element-ids)).

## The TFTP roots

`runs/486/tools/build_root.sh` built each root on 2026-12-09 at 18:13 UTC, before the runs. It logged each command before it ran, in `runs/486/roots/<run>-build.txt`. These are the commands for `bios`. The build files log each one with the absolute path of `~/deployarr-lab`.

```bash
cp -al ~/deployarr-lab/tftp/2011 ~/deployarr-lab/runs/486/roots/bios-no-element
rm ~/deployarr-lab/runs/486/roots/bios-no-element/boot/bios.bcd
cp ~/deployarr-lab/runs/346/stores/bios-no-fontpath.bcd ~/deployarr-lab/runs/486/roots/bios-no-element/boot/bios.bcd
chmod 0444 ~/deployarr-lab/runs/486/roots/bios-no-element/boot/bios.bcd
cp -al ~/deployarr-lab/tftp/2011 ~/deployarr-lab/runs/486/roots/bios-no-folder
find ~/deployarr-lab/runs/486/roots/bios-no-folder/boot/fonts -mindepth 1 -maxdepth 1 -type f -print -delete
rmdir ~/deployarr-lab/runs/486/roots/bios-no-folder/boot/fonts
```

The `uefi2023` roots use the same commands with `tftp/2023`, `uefi2023-no-element`, `uefi2023-no-folder`, `boot/uefi.bcd`, and `uefi-no-fontpath.bcd`. So the `uefi2023-no-element` root keeps the `Fonts_EX` set of its control, and the `bios-no-element` root the `Fonts` set. The two no-folder roots hold no font and no `boot/fonts` folder.

- `cp -al` makes new directories and a hard link for each file. `rm`, `find -delete`, and `rmdir` remove names in the new root only. `cp` makes a new file, and `chmod` touches only that file. No lab file was opened for writing.
- Each no-element build file reads `files=31 links=30 variants=1 not_a_link=0`. The store is the one file with one link, with the variant's SHA-256. `bootmgr_elements=12000004 23000003 24000001 25000004`, `FONTS-PRESENT` (16 fonts, each a link to the base's), and `same-tree` (the same paths as the base) follow.
- Each no-folder build file reads `files=15 links=15 variants=0 not_a_link=0`. The store is a link to the lab store, with the manifest's SHA-256. `NO-FONTS-FOLDER` and `tree-less-fonts-folder` show that the tree is the base less exactly `boot/fonts` and its 16 files.
- Every build file reads `base-store-unchanged`, `base-fonts-unchanged`, `base-fonts-match-manifest`, and last `ROOT-OK`.
- Each run's `env.txt` lists the store with its SHA-256, and `fonts_dir=dir fonts_entries=16` or `fonts_dir=absent fonts_entries=0`. Each run's `times.txt` gives the same `fonts_before:` and `fonts_after:`, and the same store inode before and after.

After the runs, `remove_roots.sh` checked each root again and removed all four (`host/roots-removed-20261209T191917Z.txt`, `REMOVED`). Other lab workers build roots from the same `tftp/` files, so the page does not compare whole link-count records. `linkdelta.py` read the link counts in `tftp/` right before and right after the removal. Each count dropped by exactly the number of links that the four build files record, and no inode or path changed (`host/linkdelta.txt`, `INODES-AND-PATHS-SAME`, `LINK-DELTA-OK`).

## Versions

The runs served these files. Each size and SHA-256 comes from the `served` lines of `derived/requests.txt`.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/pxeboot.n12` | All `bios` runs | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` |
| `boot/x64/bootmgr.exe` | All `bios` runs | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` |
| `boot/x64/bootmgfw.efi`, 2023-signed | All `uefi2023` runs | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | `bios-control`, `bios-no-element` | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts_EX` | `uefi2023-control` | 50120 | `74e2d0cead72021c944bc4a2941406ffa6def152818c5faec88472452ae42d00` |
| `boot/bios.bcd`, default | `bios-control`, `bios-no-folder` | 12288 | `5682186b6906955f5f5e610aee7dc9eb66e3d5314d31141c5ff9b1a0750e7b0d` |
| `boot/bios.bcd`, no `fontpath` | `bios-no-element` | 12288 | `2fb207fca9d02f2efd0fdf6de4d7b71e6eabe4ecf5a93347ad66179823ca457a` |
| `boot/uefi.bcd`, default | `uefi2023-control`, `uefi2023-no-folder` | 12288 | `c0164082153aa4eeb826b68d9e3acb4ad815fbf64b8dc1b8a51ef0f02d010224` |
| `boot/uefi.bcd`, no `fontpath` | `uefi2023-no-element` | 12288 | `a259bfcafae7b967201a204b29688485685273e3a8776c5296fc3a0d0b43d874` |
| `boot/boot.sdi` | All six | 3170304 | `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd` |

`boot/x64/boot.wim` is 572691590 bytes in every run. It is inode 2759775 in every root (`roots/<run>-build.txt`) and at every lab name before and after the runs (`host/tftp-before.txt`, `host/tftp-after.txt`). That is the inode that [Versions](no-boot-fonts.md#versions) on #347's page traces to the image of [Versions](boot-fonts.md#versions) on the boot fonts page. Its modification time is still 2026-11-12 22:18:49 UTC (`derived-page/boot-wim.txt`), so the file was not written again after #347's check. `host.sh` hashed every manifest file but `boot.wim` again before and after the runs (`host/tftp-before.txt`, `host/tftp-after.txt`, `MANIFEST-OK`). Each file above is the one #347's page gives for the same path, except the two variant stores.

## The `bios` VM

Each `bios` run made 13 TFTP requests (`runs/486/<run>/derived/requests.txt`). They are the 13 of [Run with an empty `boot/fonts`](no-boot-fonts.md#run-with-an-empty-bootfonts) on #347's page, except RRQs 9 and 10, the font requests.

| Run | RRQ 9 | RRQ 10 |
| --- | --- | --- |
| `bios-control` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, OACK, then `0 TFTP Aborted` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0,blksize=1456`, complete, 50096 bytes |
| `bios-no-element` | `\boot\Fonts\wgl4_boot.ttf`, `tsize=0`, OACK, then `0 TFTP Aborted` | `\boot\Fonts\wgl4_boot.ttf`, `tsize=0,blksize=1456`, complete, 50096 bytes |
| `bios-no-folder` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, File not found | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, File not found |

### Control

- The 13 requests are #222's, file for file and option for option (`runs/486/bios-control/derived/rrq-diff-222.txt`, `SAME-AS-222`).
- The prototype logged the path `tftp/2011/boot/fonts/wgl4_boot.ttf` for the complete transfer, 35 blocks with no retransmit.
- WinPE's DISCOVER and REQUEST carry option 60 `MSFT 5.0`. They are frames 38 and 40 of the committed capture (`derived/winpe-dhcp.txt`).

### Store with no `fontpath`

- The requests are the control's, except that both font requests name the folder `Fonts` with a capital `F` (`runs/486/bios-no-element/derived/rrq-diff-222.txt`, and `compare/bios-no-element.txt`). The capture shows `\boot\Fonts\wgl4_boot.ttf` in frames 1648 and 1651 of the full capture (`derived/tftp-rrq.tsv`).
- The prototype logged the path `runs/486/roots/bios-no-element/boot/fonts/wgl4_boot.ttf` for the complete transfer, the `Fonts` file, 35 blocks with no retransmit. Its resolver matched `Fonts` to `fonts` (`tools/pxe-prototype/tftp.py` lines 147 and 148).
- The full capture has the control's packet and byte counts, and so does the committed copy ([Captures](#captures)).
- WinPE's DISCOVER and REQUEST are frames 38 and 40 of the committed capture, with option 60 `MSFT 5.0`.

### No `boot/fonts` folder

- The requests are #347's empty-folder run's, file for file and option for option (`runs/486/bios-no-folder/derived/rrq-diff-347.txt`, `SAME-AS-347`).
- Lines 33 to 36 of `prototype.log` hold the font requests. RRQ 9 came from `10.41.0.192:7397` and RRQ 10 from port 7398, both at 19:06:45.501. The prototype sent `kind=ERROR code=1 message="File not found"` to each. No `transfer-finished` line names either client (`font_late_finish=no`).
- The full capture has the packet and byte counts of #347's `bios` run, and so does the committed copy ([Captures](#captures)).
- WinPE's DISCOVER and REQUEST are frames 37 and 39 of the committed capture, with option 60 `MSFT 5.0`.

## The `uefi2023` VM

Each `uefi2023` run made 32 TFTP requests (`runs/486/<run>/derived/requests.txt`). They are the 32 of [Run with an empty `boot/fonts`](no-boot-fonts.md#run-with-an-empty-bootfonts-1) on #347's page, except RRQs 28 and 29, the font requests.

| Run | RRQ 28 | RRQ 29 |
| --- | --- | --- |
| `uefi2023-control` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, OACK, then `0 TFTP Aborted` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0,blksize=1456`, complete, 50120 bytes |
| `uefi2023-no-element` | `\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf`, `tsize=0`, File not found | `\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf`, `tsize=0`, File not found |
| `uefi2023-no-folder` | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, File not found | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, File not found |

In every run, the committed capture holds 7 DHCP packets, all from the firmware's PXE exchange, and none from WinPE (`derived/winpe-dhcp.txt`, `winpe_dhcp=0`), as in #347's runs.

### Control

- The 32 requests are #222's, file for file and option for option (`runs/486/uefi2023-control/derived/rrq-diff-222.txt`, `SAME-AS-222`).
- The prototype logged the path `tftp/2023/boot/fonts/wgl4_boot.ttf` for the complete transfer, the `Fonts_EX` file, 35 blocks with no retransmit.
- The serial log is 668 bytes, the same file as #347's `uefi2023` control's (`runs/486/derived-page/serial-logs.txt`).

### Store with no `fontpath`

- RRQs 28 and 29 came from `10.41.0.177:8509` and port 8510, at 19:13:07.918 and 19:13:07.919. The prototype sent `kind=ERROR code=1 message="File not found"` to each. No request named `\boot\fonts\` (`derived/requests.txt`, `default_path_fonts=\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf,\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf`).
- The root has no `EFI` folder. The 16 fonts were in its `boot/fonts`, unused (`env.txt`, `fonts_dir=dir fonts_entries=16`).
- Every other request is #347's empty-folder run's, file for file and option for option (`derived/rrq-diff-347.txt`). RRQ 30, for `boot.sdi`, came 23 ms after the second reply, at 19:13:07.942.
- The serial log is 24735 bytes, the same file as #347's `uefi2023` empty-folder run's (`runs/486/derived-page/serial-logs.txt`). [The `uefi2023` VM](no-boot-fonts.md#the-uefi2023-vm) on #347's page describes it. It holds the control's 668 bytes, then the boot manager's screen as text.

### No `boot/fonts` folder

- The requests are #347's empty-folder run's, file for file and option for option (`runs/486/uefi2023-no-folder/derived/rrq-diff-347.txt`, `SAME-AS-347`).
- RRQs 28 and 29 came from `10.41.0.177:8691` and port 8692, both at 19:16:08.996, and each got `kind=ERROR code=1 message="File not found"`. No `transfer-finished` line names either client (`font_late_finish=no`).
- The serial log is the same file as #347's `uefi2023` empty-folder run's, and as `uefi2023-no-element`'s.

## Screens

The committed frame of each run is the first lit frame in its `boot.wim` window, as [Screens](no-boot-fonts.md#screens) on #347's page defines it (`derived/selected.txt`, `SELECT loading-files`). No run had a pause of 3 seconds or more before `boot.wim` (`NONE hold`). `derived/screens-read.txt` records what each committed frame shows.

| Run | `Loading files...` screen |
| --- | --- |
| `bios-control`, `0011.png`, 18:59:16.854 | ![bios fresh control with Fonts, Loading files screen](captures/no-fontpath-bios-control-loading-files.png) |
| `bios-no-element`, `0011.png`, 19:02:57.049 | ![bios VM with a store that has no fontpath, Loading files screen](captures/no-fontpath-bios-no-element-loading-files.png) |
| `bios-no-folder`, `0012.png`, 19:06:48.351 | ![bios VM with no boot/fonts folder, Loading files screen](captures/no-fontpath-bios-no-folder-loading-files.png) |
| `uefi2023-control`, `0011.png`, 19:10:24.485 | ![uefi2023 fresh control with Fonts_EX, Loading files screen](captures/no-fontpath-uefi2023-control-loading-files.png) |
| `uefi2023-no-element`, `0011.png`, 19:13:10.224 | ![uefi2023 VM with a store that has no fontpath, Loading files screen](captures/no-fontpath-uefi2023-no-element-loading-files.png) |
| `uefi2023-no-folder`, `0011.png`, 19:16:10.835 | ![uefi2023 VM with no boot/fonts folder, Loading files screen](captures/no-fontpath-uefi2023-no-folder-loading-files.png) |

`textrows.py` split each committed frame into bands, as on #347's page (`runs/486/derived-page/bands.txt`).

| Run | Frame size | Band | Rows | Columns | SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `bios-control`, `bios-no-element` | 1024x768 | `Loading files...` | 588 to 606 | 58 to 242 | `e53a4f6bc48ff79ff36f2df576d92d481de189afdd317227f4c32ab5aaa7e7f5` |
| `bios-control`, `bios-no-element` | 1024x768 | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 678 to 695 | 57 to 522 | `877567ccf626fd1340277f43f79807474a904a365313cdd66fb64b877ab0655f` |
| `bios-no-folder` | 720x400 | `Loading files...` | 306 to 318 | 18 to 157 | `6e7c79735910f7b9bc13250fc25b981ce35c775d677332a2f0eb09854a963f69` |
| `bios-no-folder` | 720x400 | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 354 to 364 | 20 to 367 | `2ab750396229e5b7286e87f23ec67f4ddef5c3f5c9a388f539011cc50cec9954` |
| `uefi2023-control` | 1280x800 | `Loading files...` | 604 to 622 | 186 to 370 | `40b682901a387f280917a9109cc6d3b0e42a8cadd20a21e6a0196f2188e0cd2d` |
| `uefi2023-control` | 1280x800 | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 694 to 711 | 185 to 650 | `88d6c3923558dc820564990c199d2ecafebf063b53c30ff910db4ab90bafaab4` |
| `uefi2023-no-element`, `uefi2023-no-folder` | 1280x800 | `Loading files...` | 526 to 540 | 336 to 460 | `071aff4053f9658c823a292d2de3dc1c7b4fb712e88e6b58ce3bedd01fea1cdd` |
| `uefi2023-no-element`, `uefi2023-no-folder` | 1280x800 | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 583 to 594 | 336 to 646 | `3959ce3ed786587336fec37f8a97e849d0a56747425977741962156a62343ca6` |

- Against #222's control frame on the same VM, `textrows.py compare` prints `text bands equal` for `bios-control`, `bios-no-element`, and `uefi2023-control`, and `text bands differ` for the other three (`derived/compare-222.txt`). `frames.py match` over the whole `boot.wim` window gives `SCREENS-MATCH` and `SCREENS-DIFFER` the same way (`derived/match-222.txt`).
- The committed frames of `bios-control` and `bios-no-element` are the same file, which is also #347's committed `bios-control` frame (`derived-page/repo-files.txt`). Against `bios-control`, `bios-no-element` gives `text bands equal` and `SCREENS-MATCH` over 94 and 97 window frames (`runs/486/compare/bios-no-element.txt`).
- The `Loading files...` and `IP` bands of `bios-no-folder`, `uefi2023-no-element`, and `uefi2023-no-folder` have the SHA-256 that #347's page gives for its empty-folder runs on the same VM. The committed frame of `uefi2023-no-element` is the same file as #347's committed `uefi2023` frame.
- On these three text-console screens the bar is a row of text cells, which `textrows.py` counts as a text band that changes with progress, as #347's page explains. So `bandcmp.py` compared them with #347's empty-folder run with the bar row left out. The bar row is rows 336 to 351 on `bios` and rows 561 to 579 on `uefi2023`, from #347's geometry. Each committed frame gives `TEXT-EQUAL-EXCEPT-BAR` against #347's committed frame (`derived/bands-347.txt`). Over the whole `boot.wim` window, each run shows one set of text bands without the bar row, in 94, 48, and 49 frames, and it is #347's set (`derived/bandwin-347.txt`, `WINDOW-TEXT-EQUAL-EXCEPT-BAR`).

`derived/screen.txt` sums this up for each run. It reads `SCREEN=as-222-control` for the two controls and `bios-no-element`, and `SCREEN=as-347-empty-folder` for the other three.

## Controls

Each VM got its control first, so the first run on each VM after the host's restart onto `7.0.0-44-generic` tested whether the lab still draws #222's pixels. Each control served the lab root itself, as #222's and #347's controls did. Before it started, `run.sh` checked that the store, the boot manager, and `wgl4_boot.ttf` match `tftp/manifest.txt` and that `boot/fonts` holds 16 entries. Each control's `screen.txt` reads `FRESH-CONTROL-SAME-AS-222`. Its requests are `SAME-AS-222`, its text bands equal #222's (`compare_exit=0`), its window holds one set of text bands (`window_exit=0`), and `match-222.txt` reads `SCREENS-MATCH`.

Each control's full capture also has the packet and byte count of #347's control on the same VM ([Captures](no-boot-fonts.md#captures) on #347's page).

## Captures

| File | What it holds |
| --- | --- |
| [`no-fontpath-bios-control.pcapng`](captures/no-fontpath-bios-control.pcapng) | `bios` fresh control with `Fonts`, reduced |
| [`no-fontpath-bios-no-element.pcapng`](captures/no-fontpath-bios-no-element.pcapng) | `bios` with a store that has no `fontpath`, reduced |
| [`no-fontpath-bios-no-folder.pcapng`](captures/no-fontpath-bios-no-folder.pcapng) | `bios` with no `boot/fonts` folder, reduced |
| [`no-fontpath-uefi2023-control.pcapng`](captures/no-fontpath-uefi2023-control.pcapng) | `uefi2023` fresh control with `Fonts_EX`, reduced |
| [`no-fontpath-uefi2023-no-element.pcapng`](captures/no-fontpath-uefi2023-no-element.pcapng) | `uefi2023` with a store that has no `fontpath`, reduced |
| [`no-fontpath-uefi2023-no-folder.pcapng`](captures/no-fontpath-uefi2023-no-folder.pcapng) | `uefi2023` with no `boot/fonts` folder, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs. The full captures stay on the lab host in `captures/`.

| Run | Full capture | Dropped TFTP ACKs | Committed copy |
| --- | --- | --- | --- |
| `bios-control` | 397,223 packets, 31,783,248 bytes, SHA-256 `c9c8de2d6cdc8a6061388f915c74968970cf4e0314575a27e1288098503034fc` | 397,170 | 53 packets, 9,540 bytes, SHA-256 `83d03addf876b4584db85ff1090318f8d6e06ee0c60d0073656ff615acd4a1f8` |
| `bios-no-element` | 397,223 packets, 31,783,248 bytes, SHA-256 `f200332695d1f4e53ad76d71461bdefa28a5a37d7c5e731e925ddc6811ade77e` | 397,170 | 53 packets, 9,540 bytes, SHA-256 `ddb93e1a7f3555666efd42711e803e170db7ab2adca11567977e6339289de027` |
| `bios-no-folder` | 397,186 packets, 31,780,260 bytes, SHA-256 `8c0d922b36cac395e55236f121b1a3f12d3374884a7b100e526ced7b5b46b0c6` | 397,134 | 52 packets, 9,432 bytes, SHA-256 `461fbfbf45b01dfdd1b4bd224626f0d20cb177a516eb16a5a83a64568830b1c6` |
| `uefi2023-control` | 398,285 packets, 31,867,440 bytes, SHA-256 `54257617c63882afefe90565a8a31327706fbd673b0b747e5aab4637a817c454` | 398,208 | 77 packets, 10,692 bytes, SHA-256 `9b391babd2c0690d4ec9a0728189bec4445414d70de57da37d38500f2fab7458` |
| `uefi2023-no-element` | 398,248 packets, 31,864,484 bytes, SHA-256 `ea69f8bbfb612f16b3f3fb0ed3190ee38bbbf0b2d89731380fa6f03afeaf9c17` | 398,172 | 76 packets, 10,616 bytes, SHA-256 `d49292854b58063714e10cf7639f2788d4225806347f45dfe1585f99613abed0` |
| `uefi2023-no-folder` | 398,248 packets, 31,864,452 bytes, SHA-256 `e67e871124a935ec75b336bb6b468998e2de1a0d30d1bf8e914918d5991c9f43` | 398,172 | 76 packets, 10,584 bytes, SHA-256 `829c5d58dbb5e82d7a7518b1404e53751916ae87e424665bb1eb8e9352abfd30` |

- The counts come from each run's `derived/capture-checks.txt` (`runs/486/derived-page/captures.txt`). Each `dumpcap` log reports no dropped packets.
- Each count but one equals the count of #347's run with the same font outcome on the same VM ([Captures](no-boot-fonts.md#captures) on #347's page). `uefi2023-no-element` has the packet counts of #347's empty-folder run, and 32 bytes more in both the full capture and the committed copy. Its two font requests are 98-byte frames, where those of `uefi2023-no-folder` and #347's `uefi2023` empty-folder run are 84-byte frames (frames 67 and 69 of each committed copy).
- The TFTP data and fragment check of [Run an experiment](../../lab/pxe-experiment.md#check-and-commit-a-capture) in the lab guide prints nothing for the full and the committed captures. So do the filters `udp.payload[0:2] == 00:03` and `ipv6.fragment or ipv6.fraghdr` (`capture-checks.txt`, `data_or_fragments=0 raw_data=0 ipv6_fragments=0`).
- Each committed copy comes out byte for byte the same when made again from the full capture (`copy-reproducible`). `copy.sh` checked the copies in the repository again with the same filters, and made each decode again from the repository copy and compared it (`derived/copy.txt`, `COPIED`).

The raw evidence stays on the lab host in `runs/486/`: the prototype logs, the serial logs, every screendump, the clock stamps, the build and removal records, and the scripts.

## Commands

The plan the runs followed is `plans/486/plan.md`. The scripts live in `runs/486/tools/`, and `runs/486/tools/tools.sha256` holds their hashes. Each run's `env.txt` shows the check under `## tools`, with `OK` for each script. The scripts start from #347's ([Commands](no-boot-fonts.md#commands) on #347's page). #347's copies of the changed scripts are in `runs/486/tools/from-347/`, and `run.sh.diff` and `from-347.diff` hold the diffs.

```bash
bash ~/deployarr-lab/runs/486/tools/build_root.sh bios-no-element
bash ~/deployarr-lab/runs/486/tools/build_root.sh bios-no-folder
bash ~/deployarr-lab/runs/486/tools/build_root.sh uefi2023-no-element
bash ~/deployarr-lab/runs/486/tools/build_root.sh uefi2023-no-folder
bash ~/deployarr-lab/runs/486/tools/run.sh <run>
bash ~/deployarr-lab/runs/486/tools/derive.sh <run>
bash ~/deployarr-lab/runs/486/tools/compare.sh <run>
bash ~/deployarr-lab/runs/486/tools/copy.sh <run>
bash ~/deployarr-lab/runs/486/tools/remove_roots.sh
python3 -I ~/deployarr-lab/runs/486/tools/linkdelta.py <links before> <links after> ~/deployarr-lab/runs/486/roots/*-build.txt
bash ~/deployarr-lab/runs/486/tools/host.sh before
bash ~/deployarr-lab/runs/486/tools/host.sh after
bash ~/deployarr-lab/runs/486/derived-page/make.sh
```

`host.sh` writes `runs/486/host/<file>-<tag>.txt`. Its only root command is `network.sh status`. Its `tftp` file hashes every manifest file but `boot.wim` again and prints `MANIFEST-OK`. The store check of [The stores](#the-stores) ran these commands, among others, which `plans/486/plan.md` gives in full. `regf_check.py` is #346's script, copied unchanged into `runs/486/tools/`.

```bash
(cd ~/deployarr-lab/runs/346/stores && sha256sum -c stores.sha256)
printf 'cd \\Objects\\{9dea862c-5cdd-4e70-acc1-f32b344d4795}\\Elements\nls\n' | hivexsh ~/deployarr-lab/runs/346/stores/<fw>-no-fontpath.bcd
python3 -I ~/deployarr-lab/runs/486/tools/regf_check.py ~/deployarr-lab/runs/346/stores/bios-no-fontpath.bcd ~/deployarr-lab/runs/346/stores/uefi-no-fontpath.bcd
```

`run.sh` ran once for each run, in this order: `bios-control`, `bios-no-element`, `bios-no-folder`, `uefi2023-control`, `uefi2023-no-element`, `uefi2023-no-folder`. `compare.sh` ran for each run but the controls. It started the prototype, then the capture, then the VM, with these commands, where `$LAB` is `~/deployarr-lab/main`, `<root>` is the run's root, and `<vm>` is `bios` or `uefi2023`:

```bash
sudo -n timeout -s INT -k 10 660 python3 -B $LAB/tools/pxe-prototype/pxe_prototype.py --server-ip 10.41.0.1 --interface br-lab --root <root> --chain single --no-block-log --log-file ~/deployarr-lab/runs/486/<run>/prototype.log
sudo -n dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -a duration:600 -w - > ~/deployarr-lab/captures/no-fontpath-<run>.pcapng
LAB_DIR=~/deployarr-lab/runs/486/<run> timeout -k 15 420 $LAB/tools/lab/vm.sh <vm> -display none -monitor unix:~/deployarr-lab/runs/486/<run>/mon.sock,server,nowait
```

These are #347's commands with this ticket's paths. `run.sh` differs from #347's in the run names, the root guards for the two new kinds of root, the lab pin `ce47620`, and the font stamp, which takes a request for any `.ttf` file or any path under a `fonts` folder, in any case. `derive.sh` adds the comparisons with #347's empty-folder run on the same VM: `rrq-diff-347.txt`, and `bandcmp.py` over the committed frame and the whole `boot.wim` window. These are its capture and screen commands:

```bash
tshark -r - -Y 'not tftp.opcode == 4' -w - < ~/deployarr-lab/captures/no-fontpath-<run>.pcapng > ~/deployarr-lab/runs/486/commit/no-fontpath-<run>.pcapng
tshark -r - -Y 'tftp.opcode == 3 or ip.flags.mf == 1 or ip.frag_offset > 0' < ~/deployarr-lab/runs/486/commit/no-fontpath-<run>.pcapng
tshark -r - -Y 'udp.payload[0:2] == 00:03' < ~/deployarr-lab/runs/486/commit/no-fontpath-<run>.pcapng
tshark -r - -Y 'ipv6.fragment or ipv6.fraghdr' < ~/deployarr-lab/runs/486/commit/no-fontpath-<run>.pcapng
tshark -r - -Y dhcp -V < ~/deployarr-lab/runs/486/commit/no-fontpath-<run>.pcapng > ~/deployarr-lab/runs/486/commit/no-fontpath-<run>-dhcp.txt
python3 -I ~/deployarr-lab/runs/486/tools/textrows.py compare ~/deployarr-lab/runs/222/commit/boot-fonts-<vm>-control-loading-files.png ~/deployarr-lab/runs/486/commit/no-fontpath-<run>-loading-files.png
python3 -I ~/deployarr-lab/runs/486/tools/bandcmp.py frame ~/deployarr-lab/runs/347/commit/no-boot-fonts-<vm>-loading-files.png ~/deployarr-lab/runs/486/commit/no-fontpath-<run>-loading-files.png <bar rows>
python3 -I ~/deployarr-lab/runs/486/tools/bandcmp.py window ~/deployarr-lab/runs/347/<vm>/prototype.log ~/deployarr-lab/runs/347/<vm>/shots ~/deployarr-lab/runs/486/<run>/prototype.log ~/deployarr-lab/runs/486/<run>/shots <bar rows>
```

`<bar rows>` is `336-351` on `bios` and `561-579` on `uefi2023`. The three filters ran on the full captures as well.

| Script | SHA-256 |
| --- | --- |
| `run.sh` | `5fa6dc25cfd6ecd0d67990443d41753b044643ca09574725e41c5ede0adb75d3` |
| `build_root.sh` | `a42b7133a9e8039da1c9e429ca2ab213376901ea6af810ddcba782d839fc9c5b` |
| `derive.sh` | `970653394c769b16eab1003ee9c5a7066498b0ff3b9c548717d6b2878e8a97a1` |
| `compare.sh` | `72bb5844236985f57e9fde289b6fe517601fc0f18da740279a2172c05ebc10a4` |
| `copy.sh` | `2431d644705875f580dff57f3c2b77e4d2c581b70f59f2973a9a41d80eca5858` |
| `remove_roots.sh` | `e3eaba1986b71eb71dd34e0baeed24f33a61ccfc2c55579f136bbca3422a31ac` |
| `bandcmp.py` | `616e95ce448d1c7d9dd5d8e7e38bc4bb2a604dfc5ce78591cb6cb996a5a825c0`, new |
| `linkdelta.py` | `6c61b1ac72685bed327f8152c234eaeade9a1a49eff22ef942dc5331c6c5e940`, new |
| `frames.py` | `8e54ba16ffbcb8c26b92c2e9c00b57d236291bf6735698692838daf0fa91d14b`, #347's unchanged |
| `rrq.py` | `3e963061a982f9cbfbbf3e7de0e35d2f0691f1555849685b3f713d35852a282b`, #347's unchanged |
| `textrows.py` | `89e24a012b23d6c6841a1f0173dbd918cda6aad36063705b809580f64fd21e83`, #222's unchanged |
| `host.sh` | `1f8a3d803c7d312d00a8c11b0e54b8adfaa0b7a7c3f83db07c1516d660cddb54` |
| `gate.sh` | `9b7a9be068a201c73a80a7d49de63ea8a613a113e24d89c9b2c3e3e3b9e52ea0` |
| `regf_check.py` | `ed7721831959417ee8f2810d9142d9ebfd1eabf90648d809ee578fff70026add`, #346's unchanged |
| `idle.sh` | `7a4e116dacabef47cd78ff52bf6d6ac719040128445be1803fef64866e86c160`, #347's unchanged |
| `baseline.sh` | `1018a6be328c802c72e9d139dbca35bd871aed2cd5f3273a497f922ac7d519d2`, #347's unchanged |
| `mon.py` | `08ab1ac9343e872cfc954601a0ecce02d934379f28b5ecb7946ed91587f81bbe`, #347's unchanged |
| `run.sh.from-347` | `2b38ad21381b0b7deeb3f4102ff533b3a83d2be46df1433de0aa277ea91d4580`, #347's `run.sh`, kept for the diff |
| `derived-page/make.sh` | `4e47783c0d9fcf0712b7b11592aa1aea1561302f8d56223bde94601a60c79fca` |

## What is inferred

- Each boot manager has a built-in font path that it uses when the store has no `fontpath` (inferred). `bootmgr.exe` asked under `\boot\Fonts\`, and `bootmgfw.efi` under `\EFI\Microsoft\Boot\Fonts\`. These are the folders where Windows keeps its boot fonts on a BIOS boot partition and on an EFI system partition (inferred from the names). The runs do not show where the boot managers keep these paths.
- A TFTP server that matches names with case would answer File not found to `\boot\Fonts\wgl4_boot.ttf` from a folder named `boot/fonts`, and the screen of `bootmgr.exe` would then show the text of `bios-no-folder` (inferred, not run). The prototype matches without case, so no run served that case.
- A root with the fonts at `\EFI\Microsoft\Boot\Fonts\` would give `bootmgfw.efi` its font when the store has no `fontpath` (inferred from the requests, not run).
- The extra 32 bytes of the `uefi2023-no-element` captures come from its two longer font requests (inferred). Each request frame is 14 bytes longer, and pcapng pads each packet's data to a multiple of 4 bytes, so a 98-byte frame takes 100 bytes in the file and an 84-byte frame 84. That gives 16 bytes for each of the two requests.
- The longer `boot.wim` transfers on `bios`, against #347's, come from the host's new kernel or its load (inferred). The controls made #222's requests and drew #222's text, so the change is in timing only.
- Each boot manager fell back to the text console of #347's page when it got no font, as [What is inferred](no-boot-fonts.md#what-is-inferred) on #347's page describes. These runs add no evidence about which code drew it.
- On the `uefi2023` VM, WinPE sends no DHCP because it has no driver for the virtio-net card, as #347's page records. [What is inferred](single-stage-chain.md#what-is-inferred) of the single-stage page records the missing driver for the `uefi` VM and cites the virtio INF searches, which did not read this WinPE. Both VMs use the same card.

## Not covered

- A TFTP server that matches names with case. Every run used the prototype, which ignores case.
- A root with fonts at `\EFI\Microsoft\Boot\Fonts\`, or at any path but `boot/fonts`.
- A store with no `fontpath` and an empty or missing `boot/fonts` on `bios`.
- Fonts other than `wgl4_boot.ttf`, other boot locales, the boot menu, and error screens. The runs asked for no other font.
- The 2011-signed `bootmgfw.efi`, the two-stage chain, and `wdsmgfw.efi`.
- Other firmware, other builds of WinPE, and physical PCs.

## What changes in deployarr

- Keep `fontpath` in both BCD templates, set to the served font folder, as [BCD](../../architecture/pxe.md#bcd) says. Without it, the 2023-signed `bootmgfw.efi` asks for `\EFI\Microsoft\Boot\Fonts\wgl4_boot.ttf`, a path where the server serves no font, and the screen shows the text of #347's empty-folder run, a text console (inferred), in place of its usual screen. WinPE still starts. [BCD](../../architecture/pxe.md#bcd) can cite this page for why the element stays.
- Keep matching TFTP paths without regard to case, as [TFTP](../../architecture/pxe.md#tftp) says. Without `fontpath`, `bootmgr.exe` asks for `\boot\Fonts\wgl4_boot.ttf` and gets the font only because the server ignores case. [TFTP](../../architecture/pxe.md#tftp) can cite this page as a lab request whose case differs from the folder's.
- A missing `boot/fonts` folder is the same fault as an empty one. On both VMs the screen shows the text of #347's empty-folder run, a text console (inferred), and WinPE still starts. [Boot chain](../../architecture/pxe.md#boot-chain) says that "No run served a store with no `fontpath`, a root with no `boot/fonts` folder, or the 2011-signed `bootmgfw.efi` an empty folder". A separate pull request can replace the first two items with this page's result and keep the third, which these runs did not test.
- The server needs no font folder at `\EFI\Microsoft\Boot\Fonts\`, because the templates keep `fontpath`.

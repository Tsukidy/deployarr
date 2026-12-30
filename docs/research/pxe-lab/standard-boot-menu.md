# The standard boot menu's fonts in the PXE lab

This page records which boot fonts each boot manager loads when the BCD store asks for the standard boot menu, for [#445](https://github.com/Tsukidy/deployarr/issues/445). The store has two loader entries, as #346's `two-entries` variant has, and sets `BootMenuPolicy` (`250000c2`) to 1, standard, on both loaders. The `uefi2023` VM boots the 2023-signed `bootmgfw.efi`. The `bios` VM boots `pxeboot.n12` and then the 2011-signed `bootmgr.exe`. Each run serves the `Fonts` set at `\boot\fonts`. The `uefi2023` run asked for fonts other than `wgl4_boot.ttf`, so a control with the `Fonts_EX` set followed on that VM. The runs are from 2026-12-09, on the lab host.

Paths in code font that start with `runs/`, `captures/`, `tftp/`, or `plans/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository.

## Result

| Run | Boot manager | Fonts at `\boot\fonts` | Requests after the store, besides the RAM disk | Menu | Screen while `boot.wim` loads | WinPE |
| --- | --- | --- | --- | --- | --- | --- |
| `uefi2023-standard-menu` | The 2023-signed `bootmgfw.efi` | `Fonts` | `\EFI\Microsoft\Boot\fonts\segoe_slboot.ttf` and `\EFI\Microsoft\Boot\fonts\segmono_boot.ttf`, File not found; `\boot\fonts\wgl4_boot.ttf` twice, the second complete, 50096 bytes | None | OVMF's PXE text and the TianoCore logo, unchanged. No `Loading files...` line, no bar, no `IP` line | Starts |
| `uefi2023-standard-menu-control` | The 2023-signed `bootmgfw.efi` | `Fonts_EX` | The same requests. `wgl4_boot.ttf` is 50120 bytes | None | The same file as the run's frame | Starts |
| `bios-standard-menu` | `pxeboot.n12`, then the 2011-signed `bootmgr.exe` | `Fonts` | `\boot\fonts\segoe_slboot.ttf` twice, the second complete, 102980 bytes; `\boot\fonts\segmono_boot.ttf` twice, the second complete, 45848 bytes; `\boot\resources\bootres.dll` and `\boot\resources\custom\bootres.dll`, File not found, each asked twice; `\boot\fonts\wgl4_boot.ttf` twice, complete, 50096 bytes | None | One centered line, `IP: 10.41.0.1, File: \boot\x64\boot.wim`, in a proportional typeface. No `Loading files...` line and no bar | Starts |

- No boot manager showed a menu, though the store has two loader entries and a timeout of 30 seconds. Each loaded `boot.sdi` and `boot.wim` right after the store and its fonts, and no frame shows a menu (`runs/445/derived-page/screens-read.txt`). #346's `two-entries` runs, whose store differs from this one only by the two `250000c2` elements ([The store variants](#the-store-variants)), showed the legacy text menu and its 30-second countdown on both VMs ([Result](other-boot-fonts.md#result)).
- So WinPE asked for `UnlockToken.pol` sooner. By the prototype log, the request came 62.487 s after the VM started on `uefi2023`, against 87.157 s in #346's `uefi2023-two-entries`. On `bios`, it came 100.209 s after, against 127.874 s in #346's `bios-two-entries` (`derived-page/unlocktoken-times.txt`).
- Each boot manager asked for `segoe_slboot.ttf` and `segmono_boot.ttf`, two fonts that no earlier lab run requested. Each asked before `wgl4_boot.ttf` and after the tsize probes of `boot.wim` and `boot.sdi` (`derived-page/requests.txt`).
- The 2023-signed `bootmgfw.efi` asked for the two fonts under `\EFI\Microsoft\Boot\fonts\`, not under the store's `fontpath`, `\boot\fonts`. No lab root holds that folder, so both requests got File not found. It asked for no `bootres.dll`. It then loaded `\boot\fonts\wgl4_boot.ttf` from the store's `fontpath`, as in every earlier run.
- `bootmgr.exe` asked for the two fonts under `\boot\fonts\` and got both. It also asked for `\boot\resources\bootres.dll` and `\boot\resources\custom\bootres.dll`, twice each, and got File not found. No lab root holds `\boot\resources`.
- Neither boot manager drew its legacy `Loading files...` screen. On `uefi2023`, the screen stayed as OVMF left it for the whole `boot.wim` transfer, 56 frames. On `bios`, the boot manager drew one line of text in a proportional typeface, unlike the fixed-pitch `wgl4_boot.ttf` text of #346's runs ([Screens](#screens)).
- The `Fonts_EX` control made the same requests and drew the same frame as the `uefi2023` run (`runs/445/compare/uefi2023-standard-menu.txt`, `SAME-REQUESTS`, `SCREENS-MATCH`). Its `segoe_slboot.ttf` and `segmono_boot.ttf` requests failed in the same way, so the control could not show either font drawn. Compared table by table, the `Fonts` and `Fonts_EX` files of each font differ only in `DSIG` and in bytes 8 to 11 of `head` ([Controls and the other fonts](#controls-and-the-other-fonts)).
- WinPE started in all three runs. Each last screendump shows WinPE's `cmd.exe` window after `wpeinit`, and on `bios` WinPE sent its own DHCP (`derived/winpe-dhcp.txt`, `winpe_dhcp=2`).
- No run ended early. The owner's rule for an early end was in force and did not come into play ([The early-end rule](#the-early-end-rule)). A first attempt at the `uefi2023` run was cut off by a host crash. Its files are kept apart and are not evidence.

## Where `BootMenuPolicy` sits

Microsoft's [`BcdOSLoaderElementTypes`](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/bcd/bcdosloaderelementtypes) page lists `BcdOSLoaderInteger_BootMenuPolicy = 0x250000C2` as an OS loader element: "Defines the type of boot menus the system will use. Possible values include menupolicylegacy (0) or menupolicystandard (1). The default value is menupolicylegacy (0)." The [`BCDEdit /set`](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/bcdedit--set) page says of `bootmenupolicy` Standard that "the boot menu appears but only under certain conditions", among them "if you have configured multiple boot entries".

The pages do not say which loader the boot manager reads. The plan read the two boot managers' code with Microsoft's public symbols, outside the repository (`plans/445/plan.md`, `plans/445/re/`). Addresses are virtual addresses at each file's image base. These readings come from names and partial code, so the page labels them inferred.

| Function | `bootmgfw.efi` | `bootmgr.exe` | What the code does (inferred) |
| --- | --- | --- | --- |
| `BmGetBootMenuPolicy` | `0x100478d4` | `0x416396` | Returns 0 when the boot manager's own entry has boolean `16000020` (`BcdLibraryBoolean_EmsEnabled` on Microsoft's [`BcdLibraryElementTypes`](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/bcd/bcdlibraryelementtypes) page). Otherwise it takes the entry it is given, or `BmpSelectedBootEntry`, and returns 1 when there is neither. For an entry with flag bit 0x4, an OS loader, it reads integer `250000c2`. For one with flag bit 0x100 it reads `25000008`. It returns 0 when the element is absent or the entry has neither bit |
| `BmpGetSelectedBootEntry` | `0x10043ff8` | `0x413b3c` | Finds the default entry through `{bootmgr}` element `23000003`. When that entry's policy is 1 and `{bootmgr}` has no `26000020`, it reads the timeout `25000004`, appends boolean `16000071` to the entry when the timeout is not 0 or is not set, and returns the entry without drawing a menu |
| `BmUpdateProgress` | `0x10046c14` | `0x415b01` | With policy 1, calls `BmDisplayBootGraphics`. It falls back to `BmpUpdateLegacyProgress`, the legacy progress screen, only when that call fails |
| `BgpFwLibraryInitialize` | `0x10280ff8` | `0x455582` | Calls `ResFwLoadGraphicsPack`, which names `\boot\resources\bootres.dll` and `\boot\resources\custom\bootres.dll`, and then `ResFwOpenSystemFontFiles`, which names `\boot\fonts\segoe_slboot.ttf` and `\boot\fonts\segmono_boot.ttf` |

The `bootmgfw.efi` is the lab's 2023-signed file, SHA-256 `25d8869e...d1f2`. The `bootmgr.exe` is the lab's 2011-signed file, SHA-256 `364c896a...71a7ad`. So the element must sit on the default loader, the object that `{bootmgr}` element `23000003` names (inferred). The store sets it on both loaders, which covers the default. What `16000071` means is not on Microsoft's pages. The runs bear out three of these readings: no menu, the two named fonts, and, on `bios`, the two `bootres.dll` paths. They do not show the code itself.

## The store variants

`runs/445/tools/build_stores.sh` built the stores on 2026-12-09 at 18:42:46 UTC into `runs/445/stores/`, and printed `BUILD-OK` (`stores/build.txt`). It copied the lab's default stores `tftp/2011/boot/uefi.bcd` and `tftp/2011/boot/bios.bcd` to `stores/orig/` and checked their hashes against `tftp/manifest.txt`. No source store was opened for writing. The build is deterministic. A first build at 18:13 UTC gave the same two hashes, before a host crash cut its record files short.

| Store | Bytes | SHA-256 | Source store | Change against #346's `<fw>-two-entries.bcd` |
| --- | --- | --- | --- | --- |
| `uefi-standard-menu.bcd` | 16384 | `80c2217156be146cb0a2050710e5564523cc6adbd87f92ab734189471fdb8228` | `uefi.bcd`, 12288 bytes, `c0164082...0224` | Adds `250000c2` = 1 to the loaders `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e01}` and `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e11}` |
| `bios-standard-menu.bcd` | 16384 | `694b54e91a09431d7060d84d9306a83a4ab2ff561103c0ea9fbffbd1f7eb2f55` | `bios.bcd`, 12288 bytes, `5682186b...7b0d` | Adds `250000c2` = 1 to the loaders `{...0e02}` and `{...0e12}` |

Against its source store, each variant adds what #346's `two-entries` variant adds ([The store variants](other-boot-fonts.md#the-store-variants)) and the two `250000c2` elements. For each firmware the script did this:

1. It copied #346's command file `runs/346/stores/<fw>-two-entries.bcd.hivexsh`, 2654 bytes, and checked its SHA-256 against [The command files](other-boot-fonts.md#the-command-files) on #346's page. It ran the file with `hivexsh -w` on a copy of the source store in `stores/check/`. That copy equals #346's `<fw>-two-entries.bcd` byte for byte (`build.txt`, `SAME-AS-346-TWO-ENTRIES`).
2. It wrote the policy commands for both loaders to `<fw>-standard-menu.policy.hivexsh`, 264 bytes. They write the value as an 8-byte little-endian integer (`hex:3`), the way #346's `menu` file writes `25000004`. That `250000c2` takes this form is inferred from its type, `BcdIntegerElement`, and from `BmGetBootMenuPolicy` reading an 8-byte value.
3. It joined the two into the variant's command file, `<fw>-standard-menu.bcd.hivexsh`, 2918 bytes. That file holds the two-entries commands without their closing `commit` and `exit`, then the policy commands, then `commit` and `exit`. It ran that file with `hivexsh -w` on a fresh copy of the source store, in one session. One session keeps the hive at 16384 bytes, the size of #346's stores (`stores/stat.txt`).

This is the policy part of the `uefi` command file. The `bios` file names `{...0e02}` and `{...0e12}`.

```text
cd \Objects\{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e01}\Elements
add 250000c2
cd 250000c2
setval 1
Element
hex:3:01,00,00,00,00,00,00,00
cd \Objects\{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e11}\Elements
add 250000c2
cd 250000c2
setval 1
Element
hex:3:01,00,00,00,00,00,00,00
```

| Command file | Bytes | SHA-256 |
| --- | --- | --- |
| `uefi-standard-menu.bcd.hivexsh` | 2918 | `d8f3bd89cad694904070dd4823a19ecbfb6e71042fd0e47f3f658bbc099435c4` |
| `bios-standard-menu.bcd.hivexsh` | 2918 | `36ec11493b1df4afab495eed211fb862db58008c309eecb94d502a1c814e8357` |
| `uefi-standard-menu.policy.hivexsh` | 264 | `bc45971ba2a83c3d7be0d584a8d608ea67e6879ce59a72d4d3f2f1e8b1f1a155` |
| `bios-standard-menu.policy.hivexsh` | 264 | `98418103bb1ad5df2429a1a30e0a525a6e68adf7f114df5c46dcfb1a839c78b4` |

The checks, from `stores/`:

- A dump of every object's description and every element of each variant, diffed against #346's store of the same firmware, shows exactly two added lines, one `250000c2 "Element"=hex(3):01,00,00,00,00,00,00,00` for each loader (`diff/<fw>-standard-menu.bcd.vs-346-two-entries.dump.diff`).
- `{bootmgr}` has no `26000020` (`DisplayBootMenu`), no `16000020`, and no `250000c2`. Its `23000003` names the first loader, `{...0e01}` or `{...0e02}`, and its timeout `25000004` stays 30 (`diff/<fw>-standard-menu.bcd.elements.txt`).
- No loader has `14000006` (`InheritedObjects`), and the stores have no `{globalsettings}` object. So no loader takes `250000c2` from another object.
- `regf_check.py` reads each variant as `sig=ok`, both sequence numbers 36, version 1.3, hive bins 12288 bytes, and a correct header checksum, `verdict=CLEAN` (`regf.txt`).

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04, kernel `7.0.0-44-generic`, `nproc` 6, 15428 MiB of memory. #346's runs ran on `7.0.0-43-generic`. The guest's boot does not run on the host kernel, but the bridge, the taps, KVM, and `dumpcap` do. Each run's `env.txt` records `uname -r`. |
| Host boot | 20:29:41 UTC on 2026-12-09, boot ID `b0849800-672a-4825-9740-81d1c72dc6e6`. All three runs ran on this boot. Within each run, wall clock minus `/proc/uptime` stays within 0.010 s (`derived-page/clock.txt`), and each run's `times.txt` has the same boot ID before and after ([The early-end rule](#the-early-end-rule)). |
| Lab check | After the reboot, `main`'s `network.sh up` with the uplink off, then `check.sh`, which printed `RESULT PASS` (`host/check-after-crash.txt`). `baseline.sh` against the lab session's baseline 3, `runs/349/host/baseline-3-ce47620.txt`, printed `BASELINE-SAME` before the runs (`host/baseline-after-crash-vs-b3.out`). The snapshots taken just before and after the runs, `host/baseline-before-rerun.txt` and `host/baseline-after.txt`, compare the same with `baseline.sh`'s own rule, which skips the header and the `free -g` section (`host/baseline-before-rerun-vs-b3.out`, `host/baseline-after-vs-b3.out`, `derived-page/baseline-compare.sh`). |
| Lab scripts and PXE prototype | `tools/lab/` and `tools/pxe-prototype/` in the lab checkout `~/deployarr-lab/main` at `ce47620`, with no local change. Each run's `env.txt` reads `lab_pin=ce47620...` and `pin_diff=none`. |
| Network | `network.sh status` read `The uplink is off. net.ipv4.ip_forward = 0.` before and after the runs (`host/network-status-after-reboot-20261209T2029Z.txt`, `host/network-status-end.txt`). |
| Chain | `--chain single`, with the default store paths `boot\uefi.bcd` and `boot\bios.bcd` in option 252, each root holding the variant at that path. Each run's `times.txt` reads `store_served=yes`, a complete 16384-byte transfer. |
| `uefi2023` VM | Its variable store was a fresh copy of `OVMF_VARS_4M.win23.fd`, checked with `cmp` (`vmfolder.txt`). After each run, `virt-fw-vars` read `SecureBootEnable    : bool: ON` from it (`derived/secure-boot.txt`). |
| VM folders | `runs/445/<run>/<vm>/`, new for each run, through `LAB_DIR=runs/445/<run>`. `host/labvm-after-reboot-20261209T2029Z.txt` and `host/labvm-after.txt` are the same. |
| Screendumps | About one a second, one more when a new log line names a font, a `.mui` file, a `\resources\` path, or `UnlockToken`, and a last one before the stop. Each run's `shots/shots.tsv` lists them. |

| Run | VM start | `UnlockToken.pol` request, by the prototype log | Last screendump | Stop rule |
| --- | --- | --- | --- | --- |
| `uefi2023-standard-menu` | 20:37:55.193 | 62.487 s after VM start | 93.552 s | `loader+30` |
| `uefi2023-standard-menu-control` | 20:40:44.561 | 58.460 s | 89.342 s | `loader+30` |
| `bios-standard-menu` | 20:43:39.474 | 100.209 s | 130.484 s | `loader+30` |

The VM start and the last screendump come from `derived-page/stop-times.txt`, which reads each run's `times.txt` and the last row of `shots.tsv`. The request time comes from the `UnlockToken.pol` RRQ line of each `prototype.log` (`derived-page/unlocktoken-times.txt`). The run script saw that line 0.051 s to 0.719 s later, and its `loader+30` stop counts from then.

### Lab changes since #346

`git diff --stat dbea61c ce47620 -- tools/lab tools/pxe-prototype` lists `tools/lab/lab.conf`, `tools/lab/network.sh`, and `tools/lab/vm.sh`. `network.sh` and `lab.conf` add an nftables table that drops IPv4 that the host forwards between the bridge and another interface while the uplink is off (#488). `vm.sh` changes a comment only (#367). The prototype's `.py` files are not in the diff. With the uplink off, a run's traffic stays on the bridge, as in #346.

### The TFTP roots

Each root sits outside the repository, in `runs/445/roots/<run>`. `build_root.sh`, #346's script retargeted to `runs/445`, logged each command before it ran, in `runs/445/roots/<run>-build.txt`. The `uefi2023-standard-menu` and `bios-standard-menu` roots were built again after the host crash, and every file hash matched the build before it (`runs/445/roots-before-crash-20261209T203609Z/`). The control root was built once, after the crash. These are the commands:

| Root | Commands |
| --- | --- |
| `bios-standard-menu` | `cp -al tftp/2011 X`; `rm X/boot/bios.bcd`; `cp stores/bios-standard-menu.bcd X/boot/bios.bcd`; `chmod 0444 X/boot/bios.bcd` |
| `uefi2023-standard-menu` | `cp -al tftp/2023 X`; `rm -r X/boot/fonts`; `cp -al tftp/2011/boot/fonts X/boot/fonts`; `rm X/boot/uefi.bcd`; `cp stores/uefi-standard-menu.bcd X/boot/uefi.bcd`; `chmod 0444 X/boot/uefi.bcd` |
| `uefi2023-standard-menu-control` | `cp -al tftp/2023 X`; `rm X/boot/uefi.bcd`; `cp stores/uefi-standard-menu.bcd X/boot/uefi.bcd`; `chmod 0444 X/boot/uefi.bcd` |

`X` is the root. `rm` removes only the root's link, and `chmod` touches only the new copy. Each build file records `files=31 links=30 variants=1 not_a_link=0`. Every file but the store is a hard link to the same path in its lab root, or, for the `uefi2023` fonts, in `tftp/2011/boot/fonts`. The store is a new file with one link. Each tree equals its lab root's tree (`same-tree`), and the last line is `ROOT-OK`. After the runs, the roots were removed with `rm -r`, which unlinks only. Every link count in `tftp/` came back to the record made before any root existed (`host/tftp-inodes-phase2-start.txt`, `host/tftp-inodes-after.txt`).

## Versions

`host/versions-after-reboot-20261209T2029Z.txt` and `host/versions-after.txt` are the same. They list QEMU 10.2.1, SeaBIOS 1.17.0, OVMF 2025.11, ipxe-qemu 1.21.1+git-20250829.969ce2c55, swtpm 0.10.1, dnsmasq 2.92, tshark 4.6.4, Python 3.14.4, and OpenSSL 3.5.5, the versions of [Versions](no-boot-fonts.md#versions) on the empty fonts page. The firmware hashes are the same before and after too.

The runs served these files. Each size and SHA-256 comes from the `served` lines of `derived/requests.txt`, which hash the path the prototype logged for a complete transfer.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/bootmgfw.efi`, 2023-signed | Both `uefi2023` runs | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/x64/pxeboot.n12` | `bios` | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` |
| `boot/x64/bootmgr.exe` | `bios` | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` |
| `boot/uefi.bcd`, `uefi-standard-menu.bcd` | Both `uefi2023` runs | 16384 | `80c2217156be146cb0a2050710e5564523cc6adbd87f92ab734189471fdb8228` |
| `boot/bios.bcd`, `bios-standard-menu.bcd` | `bios` | 16384 | `694b54e91a09431d7060d84d9306a83a4ab2ff561103c0ea9fbffbd1f7eb2f55` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | `uefi2023-standard-menu`, `bios` | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts_EX` | `uefi2023-standard-menu-control` | 50120 | `74e2d0cead72021c944bc4a2941406ffa6def152818c5faec88472452ae42d00` |
| `boot/fonts/segoe_slboot.ttf`, `Fonts` | `bios` | 102980 | `ea32eae97c0e8cf2a77bbf02dc2cf9c78d25de4d9da5c074d46a0ca977846df0` |
| `boot/fonts/segmono_boot.ttf`, `Fonts` | `bios` | 45848 | `4ffbb8035c05fbcd62e6b99edcb1955d66048eaf5c66559fbfd9d6506f88b332` |
| `boot/boot.sdi` | All three | 3170304 | `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd` |

`boot/x64/boot.wim` is 572691590 bytes in every run, the one inode 2759775 of the lab roots. Each root also holds `segoe_slboot.ttf` and `segmono_boot.ttf` at `\boot\fonts`. The `uefi2023` runs did not ask for them there. `env.txt` hashes them with the served files.

## The uefi2023 VM

### Run 1, `uefi2023-standard-menu`

The 2023-signed `bootmgfw.efi` made 34 requests (`derived/requests.txt`). Up to the store and the Secure Boot policy files, they are those of #346's `uefi2023-two-entries`. Times are the prototype log's, on 2026-12-09. `derived-page/requests.txt` and the committed capture list each request.

| Time | Request | Outcome |
| --- | --- | --- |
| 20:38:02.673 | `boot\x64\bootmgfw.efi`, from OVMF, twice | The client ended the first, the second complete, 3087200 bytes |
| 20:38:02.991 | `\boot\x64\BCD` | File not found |
| 20:38:02.991 | `\boot\uefi.bcd`, `tsize=0`, then with `blksize=1456` | The second complete, 16384 bytes |
| 20:38:02.995 to 20:38:03.067 | 16 requests for 7 Secure Boot policy files under `\EFI\Microsoft\Boot\`: `Policies\SbcpFlightToken.p7b` and `SecureBootPolicy.p7b` once each, `SiPolicy.p7b`, `SkuSiPolicy.p7b`, `WinSiPolicy.p7b`, and `ATPSiPolicy.p7b` three times each, and `VbsSiPolicy.p7b` twice | File not found, each |
| 20:38:03.091 | `\boot\x64\bootmgfw.efi`, `tsize=0`, then with `blksize=1456` | The second complete, 3087200 bytes |
| 20:38:03.379 | `\EFI\Microsoft\Boot\boot.stl`, then `\boot\x64\boot.stl` | File not found |
| 20:38:03.380 | `\boot\x64\boot.wim`, `\boot\boot.sdi`, `tsize=0` | The client ended each after the OACK |
| 20:38:03.381 | `\EFI\Microsoft\Boot\fonts\segoe_slboot.ttf`, `tsize=0` | File not found |
| 20:38:03.382 | `\EFI\Microsoft\Boot\fonts\segmono_boot.ttf`, `tsize=0` | File not found |
| 20:38:03.382 | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, then with `blksize=1456` | The second complete, 50096 bytes |
| 20:38:03.388 | `\boot\boot.sdi`, `blksize=1456` | Complete |
| 20:38:03.682 | `\boot\x64\boot.wim`, `blksize=1456` | Complete, finished 20:38:57.454 |
| 20:38:57.681 | `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` | File not found |

- Against #346's `uefi2023-two-entries`, the sequence adds the two `\EFI\Microsoft\Boot\fonts\` requests after the `tsize=0` probes of `boot.wim` and `boot.sdi`, and moves `wgl4_boot.ttf` after them (`derived/rrq-diff-346.txt`). In #346's run, `wgl4_boot.ttf` came before those probes. `rrq.py` lists the two new requests as `default_path_fonts`, and `CONTROL=needed`.
- The boot manager did not ask for either font at `\boot\fonts\`, and asked for no `bootres.dll`.
- No gap of 3 s or more falls between the store and the `boot.wim` request, so `frames.py` found no hold (`derived/selected.txt`, `NONE hold`). #346's run held for 29.367 s on its menu.

### Run 1c, `uefi2023-standard-menu-control`

The control served the same store from the `tftp/2023` root, whose `boot/fonts` holds the `Fonts_EX` content. Its RRQ sequence equals run 1's, file for file and option for option (`compare/uefi2023-standard-menu.txt`, `SAME-REQUESTS`). Its `\EFI\Microsoft\Boot\fonts\` requests got File not found too, and its `wgl4_boot.ttf` was the `Fonts_EX` file, 50120 bytes.

## The bios VM

### Run 2, `bios-standard-menu`

`pxeboot.n12` and `bootmgr.exe` made 21 requests (`derived/requests.txt`). `derived-page/requests.txt` and the committed capture list each request.

| Time | Request | Outcome |
| --- | --- | --- |
| 20:43:46.854 | `boot\x64\pxeboot.n12`, from SeaBIOS's iPXE ROM | Complete, 25238 bytes |
| 20:43:46.879 | `boot\x64\bootmgr.exe`, from `pxeboot.n12` | Complete, 814544 bytes |
| 20:43:47.189 | `\boot\bios.bcd`, `tsize=0`, then with `blksize=1456` | The second complete, 16384 bytes |
| 20:43:47.194 | `\EFI\Microsoft\Boot\SecureBootPolicy.p7b`, then `\hiberfil.sys` | File not found |
| 20:43:47.208 | `\boot\x64\boot.wim`, `\boot\boot.sdi`, `tsize=0` | The client ended each after the OACK |
| 20:43:47.210 | `\boot\fonts\segoe_slboot.ttf`, `tsize=0`, then with `blksize=1456` | The second complete, 102980 bytes |
| 20:43:47.228 | `\boot\fonts\segmono_boot.ttf`, `tsize=0`, then with `blksize=1456` | The second complete, 45848 bytes |
| 20:43:47.238 | `\boot\resources\bootres.dll`, then `\boot\resources\custom\bootres.dll` | File not found |
| 20:43:47.238 | `\boot\fonts\wgl4_boot.ttf`, `tsize=0`, then with `blksize=1456` | The second complete, 50096 bytes |
| 20:43:47.250 | `\boot\boot.sdi`, `blksize=1456` | Complete |
| 20:43:47.753 | `\boot\resources\bootres.dll`, then `\boot\resources\custom\bootres.dll` | File not found |
| 20:43:47.754 | `\boot\x64\boot.wim`, `blksize=1456` | Complete, finished 20:45:19.408 |
| 20:45:19.684 | `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` | File not found |

- Against #346's `bios-two-entries`, the sequence adds the two font transfers, the four `bootres.dll` requests, and moves `wgl4_boot.ttf` after them (`derived/rrq-diff-346.txt`).
- After `boot.wim`, WinPE sent two DHCP packets with option 60 `MSFT 5.0` (`derived/winpe-dhcp.txt`).

## Screens

A run's `boot.wim` window starts 1 second after the `boot.wim` request with `blksize` and ends at that transfer's `transfer-finished` line, as [Screens](boot-fonts.md#screens) of the boot fonts page defines it. The committed frame of each run is the first lit frame in its window (`derived/selected.txt`, `SELECT loading-files`). `derived-page/screens-read.txt` records what the frames show.

| Run | Screen while `boot.wim` loads |
| --- | --- |
| `uefi2023-standard-menu`, `0011.png`, 20:38:04.956 | ![uefi2023 VM with the standard menu policy, screen while boot.wim loads](captures/standard-boot-menu-uefi2023-standard-menu-loading-files.png) |
| `uefi2023-standard-menu-control`, `0012.png`, 20:40:54.317 | ![uefi2023 Fonts_EX control with the standard menu policy, screen while boot.wim loads](captures/standard-boot-menu-uefi2023-standard-menu-control-loading-files.png) |
| `bios-standard-menu`, `0011.png`, 20:43:49.057 | ![bios VM with the standard menu policy, screen while boot.wim loads](captures/standard-boot-menu-bios-standard-menu-loading-files.png) |

- On `uefi2023`, frames `0009.png` to `0064.png`, from 20:38:03.859 to 20:38:59.435, have one set of text bands (`derived-page/segments.txt`). Each shows OVMF's PXE text, from `>>Start PXE over IPv4.` to its two `BdsDxe` lines for `Boot0003`, and the TianoCore logo in the middle. These are OVMF's console lines and logo, as before the boot manager ran. The two committed frames are the same file, SHA-256 `3c488f5b...f2bf`.
- After the window, a small white arc turns below the logo (`0065.png` and `0066.png`), and WinPE's `cmd.exe` window follows from `0071.png` on.
- On `bios`, frames `0009.png` to `0098.png`, from 20:43:47.975 to 20:45:19.683, have one set of text bands. Each is black, 1024x768, with one centered line near the bottom, `IP: 10.41.0.1, File: \boot\x64\boot.wim`. After the window, the Windows logo appears above the same line (`0100.png`), and WinPE's `cmd.exe` window follows from `0110.png` on.

`textrows.py` split the frames into bands, as [Screens](boot-fonts.md#screens) of the boot fonts page describes (`derived-page/bands.txt`).

| Run | Frame size | Bands |
| --- | --- | --- |
| `uefi2023-standard-menu` and its control | 1280x800 | Nine text bands at rows 23 to 227, OVMF's lines, and the logo at rows 371 to 428. No band below row 428 |
| #346's `uefi2023-two-entries` | 1280x800 | `Loading files...` at rows 604 to 622, the bar at rows 655 to 684, and the `IP` line at rows 694 to 711 |
| `bios-standard-menu` | 1024x768 | One band, rows 636 to 659, columns 307 to 724, SHA-256 `4929a069...3332` |
| #346's `bios-two-entries` | 1024x768 | `Loading files...` at rows 588 to 606, the bar at rows 639 to 668, and the `IP` line at rows 678 to 695, columns 57 to 522 |

Against #346's frame of the same VM, `textrows.py compare` prints `text bands differ` for both runs (`derived/compare-346.txt`). On `bios`, the `IP` line is 24 rows high and centered, where #346's is 18 rows high and starts at column 57.

## Controls and the other fonts

The `uefi2023` run asked for fonts other than `wgl4_boot.ttf`, so its `requests.txt` read `CONTROL=needed`, and the `Fonts_EX` control ran with the same store. `compare.sh` reads `SAME-REQUESTS`, and `frames.py match` reads `SCREENS-MATCH`, with every band of the committed frames equal. The control could not show `segoe_slboot.ttf` or `segmono_boot.ttf` drawn, because the boot manager asked for them where no root holds them.

`fonts.sh` compared each other font that any run requested, the `Fonts` file in `tftp/2011/boot/fonts` against the `Fonts_EX` file in `tftp/2023/boot/fonts`, table by table, as [The two font sets](boot-fonts.md#the-two-font-sets) does for `wgl4_boot.ttf` (`runs/445/fonts/`).

| Font | `Fonts` bytes | `Fonts_EX` bytes | Tables the same | Tables that differ |
| --- | --- | --- | --- | --- |
| `segoe_slboot.ttf` | 102980, `ea32eae9...9df0` | 103024, `031034b0...196a` | 11 of 13, among them `glyf`, `loca`, `hmtx`, and `cmap` | `DSIG`, 9640 and 9684 bytes; `head`, in bytes 8 to 11 only |
| `segmono_boot.ttf` | 45848, `4ffbb803...b332` | 45876, `499d613c...f6b8` | 9 of 11 | `DSIG`, 9640 and 9668 bytes; `head`, in bytes 8 to 11 only |

Bytes 8 to 11 of `head` hold `checkSumAdjustment`, which changes with the whole file. So the two sets draw these fonts alike (inferred), as for `wgl4_boot.ttf`.

## The early-end rule

The owner's rule for a VM that ends before a stop rule fires was in force ([Owner input on #445](https://github.com/Tsukidy/deployarr/issues/445#issuecomment-7562298355)). An early end counts as a result only with three proofs, the host's boot unchanged, a guest shutdown that QEMU reports on its QMP socket, and an error screen about 60 seconds before the power-off, and with one repeat that ends the same way. Any other early end stops the work.

No run ended early. Each run stopped at `loader+30`, and `derived/early-end.txt` of each reads `EARLY-END=none`. Each run's `times.txt` has the same boot ID before and after, and no journal boot marker in its window (`journal_boot_markers=0`). Each QMP log ends with one `SHUTDOWN` event with `"reason": "host-qmp-quit"`, the run script's own `quit` (`derived-page/early-end.txt`).

A first attempt at the `uefi2023` run started at 19:50:55 UTC, on the host's previous boot. The host went down during it and came back at 20:29:41 UTC. Its files are in `runs/445/crash-20261209T1950Z/`, with a note. That folder holds no evidence, and this page uses nothing from it. The three runs above ran after the reboot, the lab check, and a fresh host record.

## Captures

| File | What it holds |
| --- | --- |
| [`standard-boot-menu-uefi2023-standard-menu.pcapng`](captures/standard-boot-menu-uefi2023-standard-menu.pcapng) | `uefi2023` with the standard policy and `Fonts`, reduced |
| [`standard-boot-menu-uefi2023-standard-menu-control.pcapng`](captures/standard-boot-menu-uefi2023-standard-menu-control.pcapng) | `uefi2023` control with `Fonts_EX`, reduced |
| [`standard-boot-menu-bios-standard-menu.pcapng`](captures/standard-boot-menu-bios-standard-menu.pcapng) | `bios` with the standard policy and `Fonts`, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs. The full captures stay on the lab host in `captures/`.

| Run | Full capture | Committed copy |
| --- | --- | --- |
| `uefi2023-standard-menu` | 398,292 packets, 31,868,144 bytes, SHA-256 `5234b959db16e97057924f681508602217cba5e80cbdb35e6998b58ed57e2ce1` | 81 packets, 11,156 bytes, SHA-256 `c8d86beef8938c1c90aba37e8797b897310683c734c211de0fcd50cbd1e76dd2` |
| `uefi2023-standard-menu-control` | 398,292 packets, 31,868,144 bytes, SHA-256 `11562d6a4d54e1b05b23a6fb84d0c4f200b596e5b72b68f6acb09b36d6b0741d` | 81 packets, 11,156 bytes, SHA-256 `7162139adabf4f9f60c817eafabaaf0671a8604768412a953b51b29be8aa0753` |
| `bios-standard-menu` | 397,349 packets, 31,793,844 bytes, SHA-256 `313a208a13b116cb2af81753a8f59cde942009ebb8743d83d8676e253cb448a1` | 71 packets, 11,496 bytes, SHA-256 `bb9909c808289051e0f8557c2e4cac7e8257e6b83baee44b0058ab126d6a78bc` |

- The counts come from each run's `derived/capture-checks.txt`. The `dumpcap` logs report no dropped packets.
- The TFTP data and fragment check from [Run an experiment](../../lab/pxe-experiment.md#check-and-commit-a-capture) of the lab guide prints nothing for the full and the committed captures. So do the filters `udp.payload[0:2] == 00:03` and `ipv6.fragment or ipv6.fraghdr` (`capture-checks.txt`, `data_or_fragments=0 raw_data=0 ipv6_fragments=0`). The same filters find nothing in the copies in the repository (`derived-page/repo-checks.txt`).
- No committed file's SHA-256 is in `tftp/manifest.txt`, in the store list, or in a root's hash list (`derived/commit-checks.txt`).

The raw evidence stays on the lab host in `runs/445/`: the prototype logs, the QMP logs, the serial logs, every screendump, the clock stamps, the build records, and the scripts.

## Commands

The plan the runs followed is `plans/445/plan.md`. The scripts live in `runs/445/tools/`, and `runs/445/tools/tools.sha256` holds their hashes. They are #346's scripts, kept in `tools/from-346/`, retargeted to `runs/445`, with #347's lab-wide lock and lab pin, and with the records the early-end rule needs. `tools/diff-from-346.txt` holds the diff.

```bash
bash ~/deployarr-lab/runs/445/tools/build_stores.sh
bash ~/deployarr-lab/runs/445/tools/build_root.sh uefi2023-standard-menu
bash ~/deployarr-lab/runs/445/tools/build_root.sh bios-standard-menu
bash ~/deployarr-lab/runs/445/tools/run.sh uefi2023-standard-menu
bash ~/deployarr-lab/runs/445/tools/derive.sh uefi2023-standard-menu
bash ~/deployarr-lab/runs/445/tools/build_root.sh uefi2023-standard-menu-control
bash ~/deployarr-lab/runs/445/tools/run.sh uefi2023-standard-menu-control
bash ~/deployarr-lab/runs/445/tools/derive.sh uefi2023-standard-menu-control
bash ~/deployarr-lab/runs/445/tools/compare.sh standard-menu
bash ~/deployarr-lab/runs/445/tools/run.sh bios-standard-menu
bash ~/deployarr-lab/runs/445/tools/derive.sh bios-standard-menu
bash ~/deployarr-lab/runs/445/tools/fonts.sh
bash ~/deployarr-lab/runs/445/tools/copy.sh <run>
bash ~/deployarr-lab/runs/445/derived-page/make.sh
```

`run.sh` started the prototype, then the capture, then the VM, as [Run an experiment](../../lab/pxe-experiment.md#run-an-experiment-by-hand) says. `$LAB` is `~/deployarr-lab/main`, `<root>` is the run's root, and `<vm>` is `bios` or `uefi2023`. Each run's `prototype-proc.txt`, `dumpcap-proc.txt`, and `qemu-cmdline.txt` record the command lines of the real processes.

```bash
sudo -n timeout -s INT -k 10 660 python3 -B $LAB/tools/pxe-prototype/pxe_prototype.py --server-ip 10.41.0.1 --interface br-lab --root <root> --chain single --no-block-log --log-file ~/deployarr-lab/runs/445/<run>/prototype.log
sudo -n dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -a duration:600 -w - > ~/deployarr-lab/captures/standard-boot-menu-<run>.pcapng
LAB_DIR=~/deployarr-lab/runs/445/<run> timeout -k 15 420 $LAB/tools/lab/vm.sh <vm> -display none -monitor unix:~/deployarr-lab/runs/445/<run>/mon.sock,server,nowait -qmp unix:~/deployarr-lab/runs/445/<run>/qmp.sock,server,nowait
python3 -I ~/deployarr-lab/runs/445/tools/qmp_events.py ~/deployarr-lab/runs/445/<run>/qmp.sock ~/deployarr-lab/runs/445/<run>/qmp-events.log
```

`qmp_events.py` sends only `qmp_capabilities` and logs each QMP message. The script stopped each run 30 seconds after the first `UnlockToken` line, with the HMP command `quit`, then sent `SIGINT` to the prototype and then to `dumpcap`. `derive.sh` made the committed files and `copy.sh` copied them to `docs/research/pxe-lab/captures/`, with the capture and decode commands of [Commands](no-boot-fonts.md#commands) on the empty fonts page.

| Script | SHA-256 |
| --- | --- |
| `build_stores.sh` | `a6e9b649aa8964643a8fe1f22c9ef0e86ff6bbc109248c82da53974bf48eb42a` |
| `build_root.sh` | `675d3a89ee5d3760d9da435c9bf6e54d46891f1205da17bd6eed1295bb0c99af` |
| `run.sh` | `e149f991e4ada6889aaad903516d31a7b04e1a5cdcb84208a6ceb52905ce0fed` |
| `qmp_events.py` | `06343448f9b54b137e88f6826531279f8c3855ec2a0658bfd71e67b063c0363b` |
| `derive.sh` | `f7e579142ea068138daaa152358ee91dc9961bb0c033227124fa8b38c1113250` |
| `early_end.py` | `4240dc8dc06530d4b0ef15ad5fadab25c37e12ec708d645691c3a49bf1d68ca0` |
| `rrq.py` | `3ffaf5681db7d483ce3e2c1e8338f852b8cd1446b0e16bceb64282e7fb6f4f21` |
| `frames.py` | `ce1963c8540d36e9357d3eb329243e522d82efbd5e6fe5e5cae9c73e8f519227`, #346's script unchanged |
| `textrows.py` | `89e24a012b23d6c6841a1f0173dbd918cda6aad36063705b809580f64fd21e83`, #222's script unchanged |
| `compare.sh` | `61907a352a3e006bbc928e622d3effd2e15a00c1b9a6b99110a893e19cc7fbc1` |
| `fonts.sh` | `41a6099201f9ab6fd097b8515ed84b0ca788e88eed149886ebf7021d12d7861b` |
| `copy.sh` | `ebe259b89fd00520d4f09e245f86f8dbc56c023431512acbbe64512e385d4450` |
| `derived-page/make.sh` | `b77ffa8630d36c0e79d6c84584255fda653145bc0aa4771163773e16800ea7a0` |
| `derived-page/baseline-compare.sh` | `e64f3c70557432119009317313ac0bcc5f0c26d9f312710e14378caca8c121b8` |

`copy.sh` and `host.sh` named #346's worktree until after the runs. Both were changed to this ticket's worktree before any copy, and `tools.sha256` was written again. No run used either script.

## What is inferred

- The element works only on the default loader, the object that `{bootmgr}` `23000003` names (inferred from the boot managers' code, [Where `BootMenuPolicy` sits](#where-bootmenupolicy-sits)). The runs set it on both loaders, so they do not show what a policy on the second loader alone would do.
- Each boot manager skipped its own menu because the default loader holds standard (inferred). The runs show no menu, where #346's store without the element showed one. That the boot manager hands the menu to the operating system through `16000071` is inferred from the code and from the `bcdedit` text. WinPE showed no menu.
- The requests for `segoe_slboot.ttf`, `segmono_boot.ttf`, and `bootres.dll` come from the boot manager's graphical progress path, `BmDisplayBootGraphics` (inferred from the code, which names these paths and calls that path only under policy 1).
- Why the 2023-signed `bootmgfw.efi` asked for the two fonts under `\EFI\Microsoft\Boot\fonts\` is not known. Its code names `\boot\fonts\segoe_slboot.ttf`, and the store's `fontpath` is `\boot\fonts`, which it used for `wgl4_boot.ttf`. It asked for its other files of its own under `\EFI\Microsoft\Boot\` too, such as `SecureBootPolicy.p7b`, `SiPolicy.p7b`, `Policies\SbcpFlightToken.p7b`, and `boot.stl` (`derived-page/requests.txt`). The runs do not show why it asked for no `bootres.dll`.
- Every store set `fontpath` to `\boot\fonts`, which is also the folder that the code of both boot managers names for `segoe_slboot.ttf` and `segmono_boot.ttf` (`plans/445/re/font-strings.txt`). So the runs do not show whether `bootmgr.exe` follows `fontpath` for these two fonts or uses that fixed path. That the 2023-signed `bootmgfw.efi` turned the same string into `\EFI\Microsoft\Boot\fonts\` fits a fixed path (inferred).
- On `uefi2023`, the screen during `boot.wim` is OVMF's screen, not one the boot manager drew (inferred). The frames hold only OVMF's PXE text, from `>>Start PXE over IPv4.` to its two `BdsDxe` lines for `Boot0003`, and the TianoCore logo. They hold nothing the legacy progress draws. No frame was taken between OVMF's last line and the boot manager's first request, so the runs show this text only after that request. Which code drew the spinner after `boot.wim` is not shown.
- On `bios`, the boot manager drew the `IP` line with `segoe_slboot.ttf` (inferred). It loaded that font before it drew the line, and the line is in a proportional typeface, unlike the fixed-pitch `wgl4_boot.ttf` text of #346's runs. `segmono_boot.ttf` is a fixed-pitch font by its name (inferred), and no frame shows text in it.
- The `Fonts` and `Fonts_EX` files of each new font draw alike (inferred from the tables, [Controls and the other fonts](#controls-and-the-other-fonts)). No run drew either font from `Fonts_EX`.
- On the `uefi2023` VM, the `UnlockToken.pol` request comes from the OS loader that the boot manager starts, as [What is inferred](single-stage-chain.md#what-is-inferred) of the single-stage page records. Only the last screendump shows that WinPE started there.

## Not covered

- A policy of 1 on the second loader only, or on a store with one loader. The code reads the policy on the default entry for the progress screen too, so a one-loader store with standard may change the screen the same way (inferred, not run).
- A root with `\EFI\Microsoft\Boot\fonts\` or `\boot\resources\bootres.dll`. No root held either, so no run shows `bootmgfw.efi` drawing with `segoe_slboot.ttf`, or `bootmgr.exe` drawing with `bootres.dll`.
- A store whose `fontpath` is not `\boot\fonts`. No run shows whether `bootmgr.exe` takes the two new fonts from `fontpath` or from a fixed `\boot\fonts\`.
- Any screen behind a key, such as F8 or `ENTER=OS Selection`. No run sent a key.
- A boot MUI file or a non-English boot locale, which #444 covers.
- The 2011-signed `bootmgfw.efi`, the two-stage chain, other builds of WinPE, and physical PCs.

## What changes in deployarr

- Keep `BootMenuPolicy` out of the stores that deployarr builds, so the boot managers use the legacy policy, the API default. With the policy absent, in every #346 run, both boot managers asked for no font but `\boot\fonts\wgl4_boot.ttf` ([Result](other-boot-fonts.md#result)) and for no `bootres.dll` (no `runs/346/*/prototype.log` names one). With standard, the 2023-signed `bootmgfw.efi` asks for two fonts at a path outside the served `fontpath`, and the screen shows no progress while `boot.wim` loads ([Screens](#screens)), and `bootmgr.exe` asks for `\boot\resources\bootres.dll`, which the server does not serve. WinPE started in every case, so standard is a fault in the screen and the request log, not in the boot.
- The one font folder of [Boot chain](../../architecture/pxe.md#boot-chain) holds for the legacy policy only. Under the standard policy, the boot managers split:
  - The 2023-signed `bootmgfw.efi` asks for `segoe_slboot.ttf` and `segmono_boot.ttf` under `\EFI\Microsoft\Boot\fonts\`, ignores the store's `fontpath` for them, and asks for no `bootres.dll`.
  - The 2011-signed `bootmgr.exe` asks for them under `\boot\fonts\`, which matches the store's `fontpath`, and asks for `\boot\resources\bootres.dll` and `\boot\resources\custom\bootres.dll`. Every run used `\boot\fonts` as the `fontpath`, so the runs do not show whether `bootmgr.exe` follows `fontpath` for these two fonts or uses the fixed path its code names (inferred from its strings).
  - A server that set standard would need to serve the fonts at both paths and `bootres.dll` at `\boot\resources\`, and the import would need to take `Windows\Boot\Resources\bootres.dll` from the boot image. The lab's WinPE `boot.wim`, index 1, holds it, with `en-US\bootres.dll.mui` (`host/bootwim-resources.txt`). No other build was checked. The lab has not tested a root that serves these files.
- The `Fonts` set serves these fonts as well as `Fonts_EX` would by their tables, so the choice of the `Fonts` set stands.
- The [BCD](../../architecture/pxe.md#bcd) section lists the elements of `{bootmgr}` and the loader. It can say that the templates set no `250000c2`, because with standard the boot managers ask for files that the server does not serve. A separate pull request applies these changes to `docs/architecture.md`.

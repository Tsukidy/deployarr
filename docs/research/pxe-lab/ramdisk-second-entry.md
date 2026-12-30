# Second entry of a two-options store in the PXE lab

This page records whether WinPE starts from the second entry of a BCD store whose two loaders each name their own ramdisk options object. It is for [#571](https://github.com/Tsukidy/deployarr/issues/571). The `two-options` stores of [#446](ramdisk-menu-description.md#result) showed two menu entries, `deployarr ramdisk options` and `deployarr options B`. No key was sent in those runs, so only the first entry booted ([Not covered](ramdisk-menu-description.md#not-covered) of the ramdisk menu page). These runs send Down and then Enter to the boot menu, so the second entry starts. That it is the second loader, `deployarr WinPE 2`, is inferred ([What is inferred](#what-is-inferred)). The `uefi2023` VM boots the 2023-signed `bootmgfw.efi`, and the `bios` VM boots `pxeboot.n12` and then the 2011-signed `bootmgr.exe`. Each VM ran #446's `two-options` store and a new variant, `two-options-sdi`, whose second options object names another SDI path. The runs are from 2026-12-10, on the lab host. The result says whether deployarr can rely on one options object per boot image ([What changes in deployarr](#what-changes-in-deployarr)).

Paths in code font that start with `runs/`, `captures/`, `plans/`, or `tftp/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository. A path that starts with `<run>/` or `derived/` is under the run's folder, `runs/571/<run>/`.

## Result

| Run | VM | Store | Keys sent | Entry started | SDI path requested | WinPE |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | `uefi2023` | `two-options` | Down, Enter | `deployarr options B` | `\boot\boot.sdi` | Starts |
| 2 | `bios` | `two-options` | Down, Enter | `deployarr options B` | `\boot\boot.sdi` | Starts |
| 3 | `uefi2023` | `two-options-sdi` | Down, Enter | `deployarr options B` | `\boot\boot2.sdi` | Starts |
| 4 | `bios` | `two-options-sdi` | Down, Enter | `deployarr options B` | `\boot\boot2.sdi` | Starts |

Both boot managers behaved the same way in every run:

- One Down key moved the highlight from `deployarr ramdisk options` to `deployarr options B`, and Enter started the highlighted entry. That this entry is the second loader, `deployarr WinPE 2`, is inferred ([What is inferred](#what-is-inferred)). Each run's `keys.tsv` holds one `down` and one `ret`, and its `pick.out` ends `PICK=entered` ([The keys and their timing](#the-keys-and-their-timing)).
- The first request after Enter came 5 to 8 ms later, for `\boot\x64\boot.wim` (`derived/pick-timeline.txt`, `enter_to_first_rrq`). The second entry then loaded its SDI file and `boot.wim` over TFTP.
- In runs 1 and 2, the requests, their options, and their outcomes were the same as those of #446's run of the same store on the same VM, in which the first entry booted (`derived/rrq-diff-446.txt`, `SAME-AS-446`, and `derived/outcome-diff-446.txt`, `OUTCOMES-SAME-AS-446`).
- In runs 3 and 4, the only difference from #446's run is the SDI path of two requests, `\boot\boot2.sdi` in place of `\boot\boot.sdi` (`derived/rrq-diff-446.txt`). Only the second options object names `\boot\boot2.sdi`. So the boot manager took the SDI path of the second entry from the second entry's own options object, and not from `{ramdiskoptions}`.
- WinPE started in all four runs. Each last screendump shows the `Administrator: X:\windows\system32\cmd.exe` window after `wpeinit` ([Screens](#screens)).
- No run ended early ([The early-end check](#the-early-end-check)).

## The stores

`runs/571/tools/build_stores.sh` built the stores on 2026-12-10 at 07:01:05 UTC into `runs/571/stores/`, and printed `BUILD-OK` (`runs/571/stores/build.txt`).

| Store | Bytes | SHA-256 | Built from |
| --- | --- | --- | --- |
| `uefi-two-options.bcd` | 16384 | `ba8974416fe986631da0408fc51aa88bee7ed2b1bcf740c8efc84da36880739d` | #446's store, copied |
| `bios-two-options.bcd` | 16384 | `942b7aeb2139b6c4c1eb72d7e9478cbbb7d1945b0908e76df6c903097f97f219` | #446's store, copied |
| `uefi-two-options-sdi.bcd` | 20480 | `9ac804482cd88f636406587af662a906762a214ba70347f44ab871f063828f4d` | `uefi-two-options.bcd`, then one `hivexsh -w` session |
| `bios-two-options-sdi.bcd` | 20480 | `296c548ff7c9de14b98a9019ff97c0d8dabe1ade1e317fba40c84a1ddec6aee4` | `bios-two-options.bcd`, then the same session |

The sizes and hashes come from `runs/571/stores/used.txt` and `stores.sha256`.

- The `two-options` stores are #446's, reused by hash. `build_stores.sh` copied each from `runs/446/stores/` and checked that its SHA-256 equals the one in `runs/446/stores/stores.sha256` and on #446's page (`build.txt`). [The store variants](ramdisk-menu-description.md#the-store-variants) and [The objects in each store](ramdisk-menu-description.md#the-objects-in-each-store) of the ramdisk menu page describe them. The second loader, `deployarr WinPE 2`, names the second options object, `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e31}`, described `deployarr options B`, in the first 16 bytes of its `11000001` and `21000001` (`runs/571/stores/objects.txt`).
- In the `two-options` stores, both options objects name `\boot\boot.sdi` in `32000004`, and both loaders name `\boot\x64\boot.wim` ([The command files](ramdisk-menu-description.md#the-command-files)). So their requests cannot show which options object the boot manager read. The `two-options-sdi` variant changes only the SDI path of the second options object, so that its requests show it. The brief of #571 allowed such a variant.

### The `two-options-sdi` variant

`build_stores.sh` copied each `two-options` store and ran `hivexsh -w` on the copy with this command file. The file is the same for both stores, 121 bytes, SHA-256 `7f4019ce4c279ca8ba5da652f045b2b86988f87d62e6f2f91ddacbb784789472` (`runs/571/stores/<store>.hivexsh`):

```text
cd \Objects\{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e31}\Elements\32000004
setval 1
Element
string:\boot\boot2.sdi
commit
exit
```

- A normalized `hivexml` diff against the `two-options` store shows one changed line, the `Element` value `\boot\boot.sdi` to `\boot\boot2.sdi` (`runs/571/stores/diff/*.hivexml.diff`, `removed=1 added=1` in `build.txt`). `objects.txt` shows that `{ramdiskoptions}` still names `\boot\boot.sdi`, and that the loaders' device elements are unchanged.
- `regf_check.py` read each base block (`runs/571/stores/regf.txt`, `verdict=CLEAN`). The `two-options` stores have sequence numbers 36 and a hive-bins size of 12288, as on #446's page. The `two-options-sdi` stores have sequence numbers 37 and a hive-bins size of 16384, so they are 20480 bytes. `hivexsh` grew the hive by one 4 KiB bin. A scratch store that sets the same element to `\boot\sdi2.sdi`, a path as long as the original `\boot\boot.sdi`, is also 20480 bytes (`plans/571/scratch/t/a.bcd`). So the growth does not come from the longer path (inferred from that one scratch store).
- The build is deterministic. `build_stores.sh` built the stores a second time into `runs/571/stores/trial/` with the same hashes (`trial-compare.txt`, `SAME-AS-TRIAL-BUILD`). A scratch build in `plans/571/scratch/stores-try1/` gave the same four hashes.

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04.1 LTS, kernel `7.0.0-44-generic`, `nproc` 6, 15428 MiB of memory. The host booted at 2026-12-09 20:29:41 UTC, and every run's `env.txt` gives that boot time. |
| Lab scripts and PXE prototype | `tools/lab/` and `tools/pxe-prototype/` from the checkout `~/deployarr-lab/main` at `18788d2` (`18788d2e541bc6e1c1c8ac5d6401e91c425382a7`), with no local changes. Each `env.txt` records `lab_head=18788d2...` and `pin_diff=none`. |
| Network | `br-lab` at `10.41.0.1/24`. dnsmasq runs at `10.41.0.2` in the namespace `deployarr-lab-dhcp`, with `dnsmasq options: option:router,10.41.0.1` only. Each run's `preflight.txt` holds `The uplink is off. net.ipv4.ip_forward = 0.` and the isolation table. |
| Chain | `--chain single`, with the default store paths. On `uefi2023`, the root's `boot\uefi.bcd` was the store. On `bios`, `boot\bios.bcd` was. |
| `uefi2023` VM | `q35` with SMM, `OVMF_CODE_4M.ms.fd`, Secure Boot on, TPM 2.0 through `swtpm`, a virtio-net card with no option ROM, MAC `52:54:00:41:00:12`, 2 vCPUs, 4 GB (`qemu-cmdline.txt`) |
| `bios` VM | `pc` with `smbios-entry-point-type=32`, SeaBIOS, QEMU's `e1000` card with its iPXE ROM, MAC `52:54:00:41:00:21`, 2 vCPUs, 4 GB (`qemu-cmdline.txt`) |
| Keyboard | QEMU's default PS/2 keyboard on both VMs. Each `env.txt` records `kbd=ps2 vm_extra=none`, and no `qemu-cmdline.txt` names a USB device. |

Each run gave `vm.sh` its own `LAB_DIR`, so the VM's folder was new, under `runs/571/<run>/`. On `uefi2023`, the run script copied `~/deployarr-lab/OVMF_VARS_4M.win23.fd` to the VM's `vars.fd` (`vmfolder.txt`, the same SHA-256). After each `uefi2023` run, `derived/secure-boot.txt` shows `SecureBootEnable    : bool: ON`.

| Run | VM start | `UnlockToken` stamp | Stop rule | Stop |
| --- | --- | --- | --- | --- |
| 1, `uefi2023-two-options` | 07:19:55.543 | 07:20:59.416 | `loader+30` | 07:21:29.739 |
| 2, `bios-two-options` | 07:22:25.612 | 07:24:11.609 | `loader+30` | 07:24:41.818 |
| 3, `uefi2023-two-options-sdi` | 07:25:35.815 | 07:26:38.647 | `loader+30` | 07:27:08.957 |
| 4, `bios-two-options-sdi` | 07:28:03.852 | 07:29:49.870 | `loader+30` | 07:30:19.054 |

The times are UTC and come from each run's `times.txt`, where the `UnlockToken` stamp is the `loader-request` line. `loader+30` stops a run 30 s after the run script first sees `UnlockToken` in the prototype's log, as in #446. Each `times.txt` also holds `pick=entered`, `run_exit=0`, `qemu_exit=0`, and `store_served=yes`.

### Lab changes since #446

#446 ran the lab scripts at `ce47620`. `runs/571/host/lab-diff-ce47620-18788d2.txt` holds `git diff ce47620 18788d2 -- tools/lab tools/pxe-prototype`. It changes three files.

- `tools/lab/check.sh` writes the lab network's status into its evidence.
- `tools/lab/network.sh` waits for udev to finish with each new link before it raises the link.
- `tools/lab/vm.sh` adds `LAB_DISK_BYTES`, which `run.sh` unsets.

The prototype is not in the diff. `main` has moved since. At `30a17aa`, #738 added `LAB_NET` to the lab scripts, so a repeat of these runs needs the run tools moved to the new scripts first.

### The run tools

`runs/571/tools/` holds the run tools. It keeps the originals of #446's tools in `from-446/` and of #445's in `from-445/`, and a `.diff` file for each of `run.sh`, `derive.sh`, `copy.sh`, `build_root.sh`, and `host.sh`. `frames.py`, `textrows.py`, `mon.py`, `rrq.py`, `regf_check.py`, `idle.sh`, and `baseline.sh` are #446's unchanged, and `early_end.py` and `qmp_events.py` are #445's unchanged. `pick.py`, `build_stores.sh`, and `links_check.py` are new. `tools.sha256` lists 17 tools, and each `env.txt` checks all 17 `OK`. `runs/571/tools-grep.txt` records a grep of the tools for other tickets' run folders, worktrees, and lab pins. Its hits are comments and folders that the tools only read, such as `runs/446` for the comparisons, and its section `writes into another runs folder` reads `none`. The main changes against #446's `run.sh`:

- The run names are `<bios|uefi2023>-<two-options|two-options-sdi>`, and the name prefix is `ramdisk-second-entry-`.
- `pick.py` sends the keys ([How the run picks the second entry](#how-the-run-picks-the-second-entry)).
- From #445's run tools, `qmp_events.py` and `early_end.py` record the proofs of the owner's early-end rule.
- The store check takes the store's own size, and the root check takes the root's own link count.

### The TFTP roots

`runs/571/tools/build_root.sh <run>`, which is #446's with the run names and paths changed, built each root at `runs/571/roots/<run>` at about 07:01 UTC, and logged each command in `runs/571/roots/<run>-build.txt`. These are the commands for run 3, with `L=~/deployarr-lab`. The build file logs them with the absolute path of the lab folder:

```bash
cp -al $L/tftp/2023 $L/runs/571/roots/uefi2023-two-options-sdi
rm -r $L/runs/571/roots/uefi2023-two-options-sdi/boot/fonts
cp -al $L/tftp/2011/boot/fonts $L/runs/571/roots/uefi2023-two-options-sdi/boot/fonts
rm $L/runs/571/roots/uefi2023-two-options-sdi/boot/uefi.bcd
cp $L/runs/571/stores/uefi-two-options-sdi.bcd $L/runs/571/roots/uefi2023-two-options-sdi/boot/uefi.bcd
chmod 0444 $L/runs/571/roots/uefi2023-two-options-sdi/boot/uefi.bcd
ln $L/tftp/2023/boot/boot.sdi $L/runs/571/roots/uefi2023-two-options-sdi/boot/boot2.sdi
```

- Each root is built as #446's roots were ([The TFTP roots](ramdisk-menu-description.md#the-tftp-roots) of the ramdisk menu page). The `uefi2023` roots serve the `Fonts` set at `boot/fonts`.
- Each `two-options-sdi` root adds `boot/boot2.sdi` as a hard link to the lab root's `boot.sdi`. Its build file lists `boot/boot.sdi` and `boot/boot2.sdi` with the same inode and the same SHA-256, `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd`. So both SDI paths serve the same bytes, and only the path differs.
- Each build file ends `ROOT-OK`. The `two-options` roots have `files=31 links=30 variants=1`, and the `two-options-sdi` roots have `files=32 links=31 variants=1`.

After the runs, `rm -r` removed the roots (`runs/571/host/roots-removed.txt`). `runs/571/host/links-check.txt` ends `LINKS-EXPLAINED` and `INODES-SAME`, so the runs changed no file in `tftp/`.

### How the run picks the second entry

When the prototype's log shows the complete transfer of `\boot\fonts\wgl4_boot.ttf`, the run script pauses its screendumps and runs `runs/571/tools/pick.py` once. The boot manager draws the menu right after the font ([Run 3](ramdisk-menu-description.md#run-3-two-options) of the ramdisk menu page). `pick.py` talks to QEMU's monitor and sends each key with `sendkey`. It does these steps, from its header:

1. It takes a screendump every 0.25 s, for up to 20 s, until one shows the menu with the first entry highlighted, the state `first`.
2. It waits 2 s and takes the frame `menu-before-key`, which must still be `first`.
3. It sends `sendkey down` and polls for up to 5 s until a frame shows the second entry highlighted, the state `second`. It may send Down at most 3 times, and only if no frame showed `second`.
4. It waits 1 s and takes `picked-hold`, which must also be `second`.
5. Only then it sends `sendkey ret`. It sends no other key.

`pick.py` finds the highlighted bar by its rows and columns, against the bar of #446's committed menu frame of the same VM. Each run's `pick/pick.tsv` lists the four pick frames and their states.

The owner's rule for a Down key that does not reach the menu on `uefi2023` was a rerun with a USB keyboard ([Owner input on #571](https://github.com/Tsukidy/deployarr/issues/571)). The PS/2 Down key reached the menu in runs 1 and 3, so no USB keyboard run took place. The root for it was built and removed unused (`runs/571/roots/uefi2023-two-options-usbkbd-build.txt`, `runs/571/host/roots-removed.txt`).

## Versions

The package versions are the same as #446's, from `runs/571/host/versions-before.txt`, which equals `versions-after.txt`: `qemu-system-x86` 1:10.2.1+ds-1ubuntu3.3, `ovmf` 2025.11-3ubuntu7.3, `seabios` 1.17.0-1ubuntu1, `ipxe-qemu` 1.21.1+git-20250829.969ce2c55+dfsg-3ubuntu2, `swtpm` 0.10.1+ds-1ubuntu3, `dnsmasq-base` 2.92-1ubuntu0.5, `tshark` 4.6.4-1, `libhivex-bin` 1.3.24-2.1build2, Python 3.14.4, and OpenSSL 3.5.5. `firmware-before.txt` equals `firmware-after.txt`.

These are the boot files that the runs served. The sizes and SHA-256 come from the `served` lines of each run's `derived/summary.txt`. `boot.wim` is 572691590 bytes, and its hash is not computed.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/pxeboot.n12` | Runs 2, 4 | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` |
| `boot/x64/bootmgr.exe` | Runs 2, 4 | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` |
| `boot/x64/bootmgfw.efi`, from `tftp/2023` | Runs 1, 3 | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | All four | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |
| `boot/boot.sdi` | Runs 1, 2 | 3170304 | `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd` |
| `boot/boot2.sdi` | Runs 3, 4 | 3170304 | `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd` |

These are the files that #446 served, and each run served its own store, with the size and SHA-256 in [The stores](#the-stores).

## The uefi2023 VM

Each `uefi2023` run made 32 requests. The 27 requests before Enter are the same as #446's run 3, up to and including the font `\boot\fonts\wgl4_boot.ttf` ([The uefi2023 VM](ramdisk-menu-description.md#the-uefi2023-vm) of the ramdisk menu page lists them). These are the second entry's requests after Enter, from `derived/requests.txt`:

| Seq | Run 1 file | Run 3 file | Options | Outcome |
| --- | --- | --- | --- | --- |
| 28 | `\boot\x64\boot.wim` | `\boot\x64\boot.wim` | `tsize=0` | Client's error 0, `TFTP Aborted` |
| 29 | `\boot\boot.sdi` | `\boot\boot2.sdi` | `tsize=0` | Client's error 0, `TFTP Aborted` |
| 30 | `\boot\boot.sdi` | `\boot\boot2.sdi` | `tsize=0,blksize=1456` | Complete, 3170304 bytes |
| 31 | `\boot\x64\boot.wim` | `\boot\x64\boot.wim` | `tsize=0,blksize=1456` | Complete, 572691590 bytes |
| 32 | `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` | The same | `tsize=0` | File not found |

`boot.wim` took 50.418 s in run 1 and 50.348 s in run 3. WinPE sent no DHCP packet with option 60 `MSFT 5.0` before the stop in either run (`derived/winpe-dhcp.txt`, `winpe_dhcp=0`). #446's `uefi2023` runs had none either.

### Run 1, `two-options`

- The font completed at 07:20:03.710. The frame `pick/002-menu-before-key.png` at 07:20:06.454 shows `Windows Boot Manager (Server IP: 10.41.0.1)`, `deployarr ramdisk options` highlighted, `deployarr options B` below it, and the countdown at 28 (`derived/menu-read.txt`).
- Down went at 07:20:06.557. The frame `pick/003-after-down-1.png` at 07:20:06.830 shows `deployarr options B` highlighted, with `>` at the right end of its bar. The countdown line is gone, and the F8 line still shows.
- Enter went at 07:20:08.038. The second entry requested `\boot\x64\boot.wim` 8 ms later, then the files in the table above. Its requests, options, and outcomes match #446's run 3 (`derived/rrq-diff-446.txt`, `SAME-AS-446`, `derived/outcome-diff-446.txt`, `OUTCOMES-SAME-AS-446`).
- The last screendump, `shots/0091.png` at 07:21:29.734, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 3, `two-options-sdi`

- The font completed at 07:25:43.344. `pick/002-menu-before-key.png` at 07:25:45.671 shows the same menu as run 1, with the countdown at 28. It is the same file as run 1's, SHA-256 `ded469dec0b17c7c05b0675550322993d6dc0afffa69a38b40fe0bbf37d7000f`.
- Down went at 07:25:45.778. `pick/003-after-down-1.png` at 07:25:46.053 shows `deployarr options B` highlighted. It is the same file as run 1's picked frame.
- Enter went at 07:25:47.304. The second entry requested `\boot\x64\boot.wim` 8 ms later, and then `\boot\boot2.sdi` twice. `derived/rrq-diff-446.txt` against #446's run 3 shows only the two SDI requests changed. `derived/outcome-diff-446.txt` ends `OUTCOMES-DIFFER` only because its rows include the file name. Its diff holds rows 29 and 30 alone, and their outcome column is unchanged, `client-error:0 TFTP Aborted` and `complete`.
- The last screendump, `shots/0090.png` at 07:27:08.951, shows the `cmd.exe` window after `wpeinit`. WinPE started.

## The bios VM

Each `bios` run made 13 requests. The 8 requests before Enter are the same as #446's run 4. `boot\x64\pxeboot.n12` and `boot\x64\bootmgr.exe` completed, `\boot\bios.bcd` and the font loaded after a first aborted request, and `\EFI\Microsoft\Boot\SecureBootPolicy.p7b` and `\hiberfil.sys` got File not found (`derived/requests.txt`). These are the second entry's requests after Enter:

| Seq | Run 2 file | Run 4 file | Options | Outcome |
| --- | --- | --- | --- | --- |
| 9 | `\boot\x64\boot.wim` | `\boot\x64\boot.wim` | `tsize=0` | Client's error 0, `TFTP Aborted` |
| 10 | `\boot\boot.sdi` | `\boot\boot2.sdi` | `tsize=0` | Client's error 0, `TFTP Aborted` |
| 11 | `\boot\boot.sdi` | `\boot\boot2.sdi` | `tsize=0,blksize=1456` | Complete, 3170304 bytes |
| 12 | `\boot\x64\boot.wim` | `\boot\x64\boot.wim` | `tsize=0,blksize=1456` | Complete, 572691590 bytes |
| 13 | `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` | The same | `tsize=0` | File not found |

`boot.wim` took 92.186 s in run 2 and 92.695 s in run 4. WinPE's own DHCP DISCOVER and REQUEST, with option 60 `MSFT 5.0`, are in each run's capture (`derived/winpe-dhcp.txt`, `winpe_dhcp=2`), as in #446's `bios` runs. The menu shows at 1024x768.

### Run 2, `two-options`

- The font completed at 07:22:33.353. `pick/002-menu-before-key.png` at 07:22:36.327 shows `deployarr ramdisk options` highlighted, `deployarr options B` below it, and the countdown at 27.
- Down went at 07:22:36.419. `pick/003-after-down-1.png` at 07:22:36.687 shows `deployarr options B` highlighted. The countdown line is gone.
- Enter went at 07:22:37.858. The second entry requested `\boot\x64\boot.wim` 5 ms later. Its requests, options, and outcomes match #446's run 4 (`SAME-AS-446`, `OUTCOMES-SAME-AS-446`).
- The last screendump, `shots/0132.png` at 07:24:41.812, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 4, `two-options-sdi`

- The font completed at 07:28:11.598. `pick/002-menu-before-key.png` at 07:28:14.571 shows the same menu as run 2, with the countdown at 27. It is the same file as run 2's.
- Down went at 07:28:14.658. `pick/003-after-down-1.png` at 07:28:14.925 shows `deployarr options B` highlighted. It is the same file as run 2's picked frame.
- Enter went at 07:28:16.116. The second entry requested `\boot\x64\boot.wim` 5 ms later, and then `\boot\boot2.sdi` twice. `derived/rrq-diff-446.txt` against #446's run 4 shows only the two SDI requests changed. `derived/outcome-diff-446.txt` ends `OUTCOMES-DIFFER` only because its rows include the file name. Its diff holds rows 10 and 11 alone, and their outcome column is unchanged, `client-error:0 TFTP Aborted` and `complete`.
- The last screendump, `shots/0131.png` at 07:30:19.047, shows the `cmd.exe` window after `wpeinit`. WinPE started.

## The keys and their timing

The times are UTC, from each run's `derived/pick-timeline.txt`. "Menu seen" is the first pick frame in the state `first`, and "Highlight moved" is the first frame in the state `second`.

| Run | Font complete | Menu seen | Down sent | Highlight moved | Enter sent | First request after Enter |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 07:20:03.710 | 07:20:04.290 | 07:20:06.557 | 07:20:06.830 | 07:20:08.038 | +0.008 s, `\boot\x64\boot.wim` |
| 2 | 07:22:33.353 | 07:22:34.204 | 07:22:36.419 | 07:22:36.687 | 07:22:37.858 | +0.005 s, `\boot\x64\boot.wim` |
| 3 | 07:25:43.344 | 07:25:43.504 | 07:25:45.778 | 07:25:46.053 | 07:25:47.304 | +0.008 s, `\boot\x64\boot.wim` |
| 4 | 07:28:11.598 | 07:28:12.456 | 07:28:14.658 | 07:28:14.925 | 07:28:16.116 | +0.005 s, `\boot\x64\boot.wim` |

- Each `keys.tsv` holds exactly two lines, one `down` and one `ret`. No run needed a second Down.
- Enter went 1.44 to 1.53 s after Down, after two frames in the state `second`.
- The menu showed for about 4 s in each run, so the 30 s countdown never ran out. The countdown read 28 or 27 when Down went, and the line was gone after it (`derived/menu-read.txt`).

## Screens

The run script took a screendump about every second, and one more at once when a new log line was an RRQ or a completed transfer for a font, an `.sdi` file, or `UnlockToken`. `pick.py` took its own frames into `pick/`. The committed frames are these files:

| Committed file | Source | What it shows |
| --- | --- | --- |
| `ramdisk-second-entry-<run>-menu.png` | `pick/002-menu-before-key.png` | The menu before any key, with `deployarr ramdisk options` highlighted |
| `ramdisk-second-entry-<run>-picked.png` | `pick/003-after-down-1.png` | The menu after Down, with `deployarr options B` highlighted |
| `ramdisk-second-entry-<run>-loading-files.png` | The frame that `frames.py select` names `loading-files` (`derived/selected.txt`) | `Loading files...` with `IP: 10.41.0.1, File: \boot\x64\boot.wim` |
| `ramdisk-second-entry-<run>-last-frame.png` | The last screendump (`runs/571/last-frames/source.txt`) | The `cmd.exe` window after `wpeinit` |

| Run | Before Down | After Down | Last frame |
| --- | --- | --- | --- |
| 1, `uefi2023` `two-options` | ![Run 1, uefi2023 boot menu with deployarr ramdisk options highlighted](captures/ramdisk-second-entry-uefi2023-two-options-menu.png) | ![Run 1, uefi2023 boot menu with deployarr options B highlighted](captures/ramdisk-second-entry-uefi2023-two-options-picked.png) | ![Run 1, uefi2023 WinPE command prompt after wpeinit](captures/ramdisk-second-entry-uefi2023-two-options-last-frame.png) |
| 2, `bios` `two-options` | ![Run 2, bios boot menu with deployarr ramdisk options highlighted](captures/ramdisk-second-entry-bios-two-options-menu.png) | ![Run 2, bios boot menu with deployarr options B highlighted](captures/ramdisk-second-entry-bios-two-options-picked.png) | ![Run 2, bios WinPE command prompt after wpeinit](captures/ramdisk-second-entry-bios-two-options-last-frame.png) |
| 3, `uefi2023` `two-options-sdi` | ![Run 3, uefi2023 boot menu with deployarr ramdisk options highlighted](captures/ramdisk-second-entry-uefi2023-two-options-sdi-menu.png) | ![Run 3, uefi2023 boot menu with deployarr options B highlighted](captures/ramdisk-second-entry-uefi2023-two-options-sdi-picked.png) | ![Run 3, uefi2023 WinPE command prompt after wpeinit](captures/ramdisk-second-entry-uefi2023-two-options-sdi-last-frame.png) |
| 4, `bios` `two-options-sdi` | ![Run 4, bios boot menu with deployarr ramdisk options highlighted](captures/ramdisk-second-entry-bios-two-options-sdi-menu.png) | ![Run 4, bios boot menu with deployarr options B highlighted](captures/ramdisk-second-entry-bios-two-options-sdi-picked.png) | ![Run 4, bios WinPE command prompt after wpeinit](captures/ramdisk-second-entry-bios-two-options-sdi-last-frame.png) |

- The menu and picked frames of runs 1 and 3 are the same files, and so are those of runs 2 and 4. The menu frames are SHA-256 `ded469dec0b17c7c05b0675550322993d6dc0afffa69a38b40fe0bbf37d7000f` (`uefi2023`) and `d7df9f876f8cd9918c071aa506c8f122a90d0f5dc7c0db3e037273b5f6a04e1f` (`bios`). The picked frames are `48b9537f69baaba18565525cbd505772282ad6d9dbee550f6f010e33a6e6c8ed` and `466ec9ab2465f221e6b76373d69ea6f3cc087bd85ab3b04fb3832a1238f30992`.
- `textrows.py compare` compared the `uefi2023` menu frame with #446's committed menu frame of its run 3 (`derived/compare-446-menu.txt`). Every band is equal except the countdown line, where 51 pixels differ. #446's frame shows 29, and this one 28.
- The `loading-files` frames are the same files as #446's committed `loading-files` frames of the same VM, `e385daf189d66000015505214564549b97551b13573f532dda7ff94688aa1172` (`uefi2023`) and `41127cbec7bfa2b3b94ba388b499a7d040933d68bc38c1f2f8f43ef9cd7a6145` (`bios`). No committed frame shows the SDI path. In run 3, the event screendump for `\boot\boot2.sdi`, `shots/0011.png` at 07:25:48.399, already shows `\boot\x64\boot.wim` (`derived/frames.txt`).
- The last frames are new in this page. #446 did not commit its last frames. Their SHA-256 are in `runs/571/last-frames/last-frames.sha256`. `copy.sh` did not copy them. A stage copied them on 2026-12-17 ([Commands](#commands)).
- Each committed menu, picked, and `loading-files` frame holds only the `IHDR`, `IDAT`, and `IEND` chunks (`derived/pngcheck.txt`, and `derived/copy.txt` for the repository copies). The four last frames were checked separately on 2026-12-17. Each holds only those chunks, in `runs/571/last-frames/` and in the repository (`runs/571/last-frames/checks.txt`, `LAST-FRAMES-OK`).

## Captures

| File | What it holds |
| --- | --- |
| [`ramdisk-second-entry-uefi2023-two-options.pcapng`](captures/ramdisk-second-entry-uefi2023-two-options.pcapng) | Run 1, reduced |
| [`ramdisk-second-entry-bios-two-options.pcapng`](captures/ramdisk-second-entry-bios-two-options.pcapng) | Run 2, reduced |
| [`ramdisk-second-entry-uefi2023-two-options-sdi.pcapng`](captures/ramdisk-second-entry-uefi2023-two-options-sdi.pcapng) | Run 3, reduced |
| [`ramdisk-second-entry-bios-two-options-sdi.pcapng`](captures/ramdisk-second-entry-bios-two-options-sdi.pcapng) | Run 4, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs, as for #446. The full captures stay on the lab host as `captures/ramdisk-second-entry-<run>.pcapng`.

| Run | Full capture | Dropped TFTP ACKs | Committed copy |
| --- | --- | --- | --- |
| 1 | 398,288 packets, 31,867,680 bytes, SHA-256 `12a8f5a4b74aacaa488338ecdaa98e6aee681c45e4d71563a8b1da437abb2e01` | 398,211 | 77 packets, 10,692 bytes, SHA-256 `bfa1dbd6e6c0bd32bc19cc8b74730cb1ffa3b8bb21132a3ab86aba10d10ecb19` |
| 2 | 397,226 packets, 31,783,488 bytes, SHA-256 `a4f392cdcbdf063318177672a3c6e6d4446d0fc967730f924e3eaf938c332842` | 397,173 | 53 packets, 9,540 bytes, SHA-256 `260a7c4ea16e8b4870392b6c968c359644e0fd0f2ee6701b06be30be09971660` |
| 3 | 398,291 packets, 31,867,920 bytes, SHA-256 `f5b8df1932b4e5fb75b48e3dd9be221a2a5812ac72278d798ee941f7a77856ef` | 398,214 | 77 packets, 10,692 bytes, SHA-256 `338ebf2d72e607782d50d7d6c2587b0b5c9d22670c9a7eee131226f4b90666b2` |
| 4 | 397,229 packets, 31,783,728 bytes, SHA-256 `6895d8a437928e0da287d266e3d7b570b69b88833b9069fb6174ff516d8230ba` | 397,176 | 53 packets, 9,540 bytes, SHA-256 `10a5d1d80c28c486cdb9823ae1b1eac4c5641b463bd4a49946bc04fcc252ed1b` |

The counts and hashes come from each run's `derived/capture-checks.txt` and `derived/summary.txt`.

- The `dumpcap` logs report no dropped packets.
- The TFTP data check from [Run an experiment](../../lab/pxe-experiment.md#check-and-commit-a-capture) prints nothing for the full and the committed captures. The raw payload filter `udp.payload[0:2] == 00:03` and the IPv6 fragment filter also match no packet (`data_or_fragments=0 raw_data=0 ipv6_fragments=0`). The data check printed nothing again for each repository copy on 2026-12-17.
- The RRQs in the committed captures of runs 3 and 4 name `\boot\boot2.sdi` twice, between the first and the second `\boot\x64\boot.wim`, and never `\boot\boot.sdi`.
- No committed file's SHA-256 is in `tftp/manifest.txt`, `runs/571/stores/stores.sha256`, or any root's build file. `derived/commit-checks.txt` and `copy.sh` cover the 20 files that `copy.sh` copied, and `runs/571/last-frames/checks.txt` covers the four last frames. No store is committed.

The raw evidence stays on the lab host in `runs/571/`: the prototype logs, the serial logs, every screendump, the pick frames, the frame reads, the clock stamps, the QMP event logs, the records of each VM folder, the stores, the root build files, and the scripts.

## Commands

These commands built the stores and roots, ran each run, and copied the evidence. `R=~/deployarr-lab/runs/571`.

```bash
bash $R/tools/build_stores.sh
bash $R/tools/build_root.sh <run>      # once per run
bash $R/tools/idle.sh                  # before each run
bash $R/tools/run.sh <run>             # one run, with the pick
bash $R/tools/derive.sh <run>          # writes <run>/derived/
bash $R/tools/copy.sh <run>            # copies 20 of the 24 committed files into the worktree
```

`copy.sh` copies each run's capture, DHCP decode, and menu, picked, and `loading-files` frames, 20 files in all. It does not copy the last frames. A stage copied them on 2026-12-17, with the screendumps' times kept, and checked them. This does the same copy and check. `W` is the worktree.

```bash
cd $R/last-frames
while read -r run n; do
    cp -p $R/$run/shots/$n ramdisk-second-entry-$run-last-frame.png
    cp -p $R/$run/shots/$n $W/docs/research/pxe-lab/captures/ramdisk-second-entry-$run-last-frame.png
done < source.txt                      # source.txt names each run's last screendump
sha256sum ramdisk-second-entry-*-last-frame.png > last-frames.sha256
bash check.sh > checks.txt             # ends LAST-FRAMES-OK
```

`<run>` is `uefi2023-two-options`, `bios-two-options`, `uefi2023-two-options-sdi`, or `bios-two-options-sdi`, in that order. Each `run-<run>.out` in `runs/571/` holds the output of `run.sh`, which prints nothing on a clean run, so the four files are empty. `run.sh` writes its results to `<run>/times.txt`.

## The early-end check

The owner's rule for a VM that ends before a stop rule fires was in force ([The early-end rule](standard-boot-menu.md#the-early-end-rule) of the standard boot menu page). No run ended early.

- Each run stopped at `loader+30`, and `derived/early-end.txt` of each reads `EARLY-END=none host_same_boot=yes`.
- Each `times.txt` has the same host boot ID before and after the VM, `b0849800-672a-4825-9740-81d1c72dc6e6`, and `journal_boot_markers=0`.
- Each `qmp-events.log` ends with one `SHUTDOWN` event with `"reason": "host-qmp-quit"`, the run script's own `quit`.

The host went down at about 07:31 to 07:33 UTC, after the last run and after the lab was restored (`runs/571/host/idle-after.txt` ends `IDLE`). On 2026-12-17 a check of `runs/571/` found no file zeroed or cut short (`runs/571/host/crash-check-20261217.txt`). Every PNG passes a chunk CRC check, no text file holds a NUL byte, and each of the 20 files that `copy.sh` copied still has the SHA-256 in `derived/commit-checks.txt`. The four last frames still equal their source screendumps and the SHA-256 in `runs/571/last-frames/last-frames.sha256` (`runs/571/last-frames/checks.txt`).

## What is inferred

- That the boot manager read the second options object for the SDI path is shown only in runs 3 and 4, where `\boot\boot2.sdi` is named only by that object. In runs 1 and 2, both options objects name `\boot\boot.sdi`, so their requests would be the same whichever object the boot manager read. That the second entry of the `two-options` store also read `deployarr options B` is inferred from runs 3 and 4, whose store differs only in that one string.
- Both loaders name `\boot\x64\boot.wim`, so no run shows that the boot manager took the WIM path from the second loader's own device elements. That it did is inferred from the SDI result, because the same device elements name both the WIM path and the options object.
- That the first 16 bytes of `11000001` and `21000001` name the options object stays inferred, as on the ramdisk menu page ([The objects in each store](ramdisk-menu-description.md#the-objects-in-each-store)).
- That the started entry was the second loader, `deployarr WinPE 2`, is inferred from the highlighted menu entry and from its SDI requests in runs 3 and 4. The menu shows the options objects' descriptions, not the loaders'.

## Not covered

- A store with three or more entries, or a second entry picked by a key other than Down.
- Options objects that differ in more than the SDI path, such as `ramdisktftpblocksize` or `ramdisktftpwindowsize`, and loaders that name different WIM paths.
- A store built by today's `tools/bcd/New-BcdStores.ps1`. These runs served #446's stores ([What changes in deployarr](#what-changes-in-deployarr)).
- The other gaps in [Not covered](ramdisk-menu-description.md#not-covered) of the ramdisk menu page, such as two loaders with no options-object description, or a loader whose two device elements name different objects.
- The 2011-signed `bootmgfw.efi`, the two-stage chain, the `uefi` VM, a USB keyboard, other builds of WinPE, and physical PCs.

## What changes in deployarr

- A store with one ramdisk options object per boot image boots past its first entry. With the 2023-signed `bootmgfw.efi` and with `bootmgr.exe`, WinPE started from the second entry, whose loader names its own options object (runs 1 to 4). The second entry loaded the SDI file that its own options object names (runs 3 and 4). So the layout that [What changes in deployarr](ramdisk-menu-description.md#what-changes-in-deployarr) of the ramdisk menu page suggests holds for two entries, and each image may get its own SDI path. That each entry also reads its own WIM path is inferred ([What is inferred](#what-is-inferred)).
- The second entry asked for the same files, with the same options and outcomes, as the first entry did in #446's runs. Apart from the paths that its options object and loader name, a second entry needs nothing more from the server.
- A technician picks an entry with the arrow keys and Enter, and the menu shows the options objects' descriptions. In the lab runs so far, the menu showed only for stores with several loaders or with `DisplayBootMenu` set ([What changes in deployarr](ramdisk-menu-description.md#what-changes-in-deployarr) of the ramdisk menu page). That it never shows for other stores is not shown.
- Today's `main` differs from these runs in one name. #605 set the `{ramdiskoptions}` description in the template script to `deployarr WinPE` (`tools/bcd/New-BcdStores.ps1:76`). It merged at 06:38 UTC on 2026-12-10, before these runs, and is in the lab checkout `18788d2` that the runs used. But these runs served #446's stores, which #446 built from the lab's stores in `tftp/`, so their first entry still read `deployarr ramdisk options`. A two-entry store whose first options object carries today's description, `deployarr WinPE` (`tools/bcd/New-BcdStores.ps1:76`), would show that name for its first entry (inferred from the ramdisk menu page's result, not run). A store from today's script holds one loader and sets no `DisplayBootMenu` (`tools/bcd/New-BcdStores.ps1:72-98`), so no run has shown a menu for it.
- The suggested design change is for a later pull request that edits `docs/architecture/pxe.md`. In [BCD](../../architecture/pxe.md#bcd), it replaces the sentence that says no run has booted the second entry and that the layout is untested past the first entry. The new text says that lab runs booted WinPE from the second entry of a two-entry store on both boot managers, and that each entry read its own options object for the SDI path.

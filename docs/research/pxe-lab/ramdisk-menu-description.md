# Which description the boot menu shows for a ramdisk entry in the PXE lab

This page records which BCD object's description the boot manager's text menu shows for a ramdisk WinPE entry. It is for [#446](https://github.com/Tsukidy/deployarr/issues/446). In every menu run of [#346](other-boot-fonts.md#what-the-menu-entries-show), each entry read `deployarr ramdisk options`, the description of the store's `{ramdiskoptions}` object, and not the loader's `deployarr WinPE`. The `uefi2023` VM boots the 2023-signed `bootmgfw.efi`, and the `bios` VM boots `pxeboot.n12` and then the 2011-signed `bootmgr.exe`. Each run serves the `Fonts` set at `\boot\fonts` and one of three BCD store variants, built from #346's `menu` and `two-entries` stores. The runs are from 2026-12-09, on the lab host. The result changes what deployarr's BCD templates should name ([What changes in deployarr](#what-changes-in-deployarr)).

Paths in code font that start with `runs/`, `captures/`, `plans/`, or `tftp/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository.

## Result

| Run | VM | Store variant | Menu entries, in order | WinPE |
| --- | --- | --- | --- | --- |
| 1 | `uefi2023` | `options-desc` | `deployarr options A` | Starts |
| 2 | `bios` | `options-desc` | `deployarr options A` | Starts |
| 3 | `uefi2023` | `two-options` | `deployarr ramdisk options` (highlighted), `deployarr options B` | Starts, from the first entry |
| 4 | `bios` | `two-options` | `deployarr ramdisk options` (highlighted), `deployarr options B` | Starts, from the first entry |
| 5 | `uefi2023` | `no-options-desc` | `deployarr WinPE` | Starts |
| 6 | `bios` | `no-options-desc` | `deployarr WinPE` | Starts |

The entry text comes from each run's `derived/menu-read.txt`, which records the menu frames read on screen ([Screens](#screens)).

Both boot managers behaved the same way in every run:

- An entry shows the description (`12000004`) of the ramdisk options object that its loader's device elements `11000001` and `21000001` name (inferred, [What is inferred](#what-is-inferred)). Changing only that object's description changed the entry text (runs 1 and 2).
- Each entry follows its own loader's options object (inferred, [What is inferred](#what-is-inferred)). With two loaders that name two options objects, the menu showed the two options objects' descriptions, and neither loader's (runs 3 and 4).
- When the options object has no description, the entry shows the loader's own description, `deployarr WinPE` (runs 5 and 6). Only one-entry stores ran without the options description, so the fallback for a store with several entries is inferred.
- No run showed a loader's description while its options object had one.
- Each menu counted down and then booted the default entry. No key was sent. Each run requested the same files in the same order, with the same outcomes, as #346's run of its source store on the same VM, and WinPE started in every run ([The uefi2023 VM](#the-uefi2023-vm), [The bios VM](#the-bios-vm)).

## The store variants

`runs/446/tools/build_stores.sh` built the stores on 2026-12-09 at 18:11:55 UTC into `runs/446/stores/`, and printed `BUILD-OK` (`runs/446/stores/build.txt`). It copied the lab's default stores `tftp/2011/boot/uefi.bcd` and `tftp/2011/boot/bios.bcd` to `runs/446/stores/orig/`, and checked their hashes against `tftp/manifest.txt`. They are the source stores of [#346's variants](other-boot-fonts.md#the-store-variants).

`build_variants.py` then built each variant with #346's builder. It loads #346's `build_variants.py` (SHA-256 `5b0f39dd42b4ef46a91fd2497a3a6ac44aa2a344caa017020db0e0b69d0971bf`, checked by `build_stores.sh`) without its last line, `main()`, and takes #346's command list for `menu` or `two-entries`. For each variant it copies a source store, then runs `hivexsh -w` on the copy with #346's commands followed by the #446 commands on standard input, in one session that ends with `commit`. `hivexsh` is from `libhivex-bin` 1.3.24-2.1build2. No source store was opened for writing.

| Store | Bytes | SHA-256 | #346 store it starts from | Change against that store |
| --- | --- | --- | --- | --- |
| `uefi-options-desc.bcd` | 16384 | `83dffc4d0b65f66c0fbf0d54af9c1b16719d90f17a241fb35180bb32f551d97b` | `uefi-menu.bcd` | Sets `{ramdiskoptions}` element `12000004` from `deployarr ramdisk options` to `deployarr options A` |
| `bios-options-desc.bcd` | 16384 | `f83ea310390dffce3a6ffa894ce1342d36337cebe52414f7d3d205b1fff2af7c` | `bios-menu.bcd` | The same |
| `uefi-two-options.bcd` | 16384 | `ba8974416fe986631da0408fc51aa88bee7ed2b1bcf740c8efc84da36880739d` | `uefi-two-entries.bcd` | Adds a second ramdisk options object, and points the second loader's `11000001` and `21000001` at it |
| `bios-two-options.bcd` | 16384 | `942b7aeb2139b6c4c1eb72d7e9478cbbb7d1945b0908e76df6c903097f97f219` | `bios-two-entries.bcd` | The same |
| `uefi-no-options-desc.bcd` | 16384 | `aee1975a028b40e9f138d352c4a620c99e39bd2789ea9c5ba50fae615f8ad7a7` | `uefi-menu.bcd` | Deletes `{ramdiskoptions}` element `12000004` |
| `bios-no-options-desc.bcd` | 16384 | `45c4621d2c0f9a5b25e0791394a31b7f6d48cef66ce36ba60c142586a8df8012` | `bios-menu.bcd` | The same |

The sizes and hashes come from `runs/446/stores/used.txt` and `stores.sha256`. #346's `menu` stores add `{bootmgr}` `26000020` (`DisplayBootMenu`) = 1 and set the timeout to 10 s. Its `two-entries` stores add a second loader, `deployarr WinPE 2`, list both loaders in `{bootmgr}` `24000001`, and keep the 30 s timeout ([The store variants](other-boot-fonts.md#the-store-variants) of the other boot fonts page).

- The same builder built #346's `menu` and `two-entries` stores again into `runs/446/stores/base346/`. All four equal #346's served stores byte for byte, `abd9cd06...`, `88f84a19...`, `565467db...`, and `4f2d9ef6...` (`build.txt`). So each variant starts with exactly #346's commands.
- Each variant's command file starts with #346's command file, less its `commit` and `exit` lines. The #446 commands alone are in `runs/446/stores/<store>.hivexsh-446` (`build.txt`).
- A normalized `hivexml` diff against #346's store shows only the change in the table (`runs/446/stores/diff/*.hivexml.diff`).
- `regf_check.py` read each base block. Each variant has the signature `regf`, both sequence numbers 36, version 1.3, a hive-bins size of 12288, and a correct header checksum (`runs/446/stores/regf.txt`, `verdict=CLEAN`). That is the same size and layout as #346's served stores.
- The build is deterministic. A trial build into `plans/446/scratch/stores-try1/` gave the same `stores.sha256` (`runs/446/stores/trial-compare.txt`, `SAME-AS-TRIAL-BUILD`).

### The command files

The `options-desc` command file, the same for both stores, 116 bytes, SHA-256 `9d2fc8787b69bbe958d328a9283e321260e2e6132af42067de144ca3b6ed92d4`:

```text
cd \Objects\{ae5534e0-a924-466c-b836-758539a3ee3a}\Elements
cd 12000004
setval 1
Element
string:deployarr options A
```

The `no-options-desc` command file, the same for both stores, 73 bytes, SHA-256 `9e9644aef3e2098b17bbec9d7a6444c58c306b8eaa0af82fa119a07be1893cd8`:

```text
cd \Objects\{ae5534e0-a924-466c-b836-758539a3ee3a}\Elements\12000004
del
```

The `two-options` command files are 2061 bytes each. `uefi-two-options.bcd.hivexsh-446` has the SHA-256 `e5e3ecd44da8aaa6255ff435e8f9d0dc6a6722a725c71fc80c51a66e55c72589`, and `bios-two-options.bcd.hivexsh-446` has `8639be3aa5f52dca26c123fe4a8d0a1d631a61ee1210ed3a81ef85977dda4b77`. They differ only in the second loader's GUID. This is their structure for the `uefi` store, with each long `hex:` value cut to its length. Each `setval 1` and `Element` line pair is left out:

```text
cd \Objects
add {7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e31}
  add Description       Type   dword:0x30000000
  add Elements
  add 12000004          string:deployarr options B
  add 31000003          hex:3  copied from {ramdiskoptions}
  add 32000004          string:\boot\boot.sdi
{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e11} 11000001   hex:3  178 bytes
{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e11} 21000001   hex:3  178 bytes
```

- The new object copies every element of `{ramdiskoptions}` except its description, `12000004`. `build_variants.py` reads them from the source store.
- The two device values are the first loader's values with their first 16 bytes replaced. Those bytes hold the GUID of `{ramdiskoptions}` in the source store, and the GUID of the new object in the variant. The other 162 bytes are the same. `build_variants.py` stops if the old GUID is not at offset 0 or occurs more than once.
- The `hivexml` diff shows the two device values changed, and the new object added, and nothing else (`runs/446/stores/diff/uefi-two-options.bcd.hivexml.diff`).

### The objects in each store

`runs/446/stores/objects.txt` lists, for each variant and its #346 source, every object's GUID, object type, and description, and the GUID that the first 16 bytes of each loader's `11000001` and `21000001` hold. These are the objects of the `two-options` stores:

| Object | Object type | Description | `11000001` and `21000001` name |
| --- | --- | --- | --- |
| `{bootmgr}`, `{9dea862c-5cdd-4e70-acc1-f32b344d4795}` | `0x10100002` | `deployarr boot manager` | |
| The first loader, `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e01}` (`uefi`) or `...0e02` (`bios`) | `0x10200003` | `deployarr WinPE` | `{ramdiskoptions}` |
| The second loader, `...0e11` (`uefi`) or `...0e12` (`bios`) | `0x10200003` | `deployarr WinPE 2` | `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e31}` |
| `{ramdiskoptions}`, `{ae5534e0-a924-466c-b836-758539a3ee3a}` | `0x30000000` | `deployarr ramdisk options` | |
| The second options object, `{7b0e1d6a-5c11-4f3e-9a52-2d3f6a8c0e31}` | `0x30000000` | `deployarr options B` | |

The `options-desc` and `no-options-desc` stores hold `{bootmgr}`, one loader, and `{ramdiskoptions}`. The loader is described `deployarr WinPE`, and both its device elements name `{ramdiskoptions}`. `{ramdiskoptions}` is described `deployarr options A` in `options-desc`, and has no `12000004` in `no-options-desc`. Each device element is 178 bytes long in every store.

- `12000004` holds each object's description, as [Element IDs](other-boot-fonts.md#element-ids) of the other boot fonts page infers from the values in the stores.
- That the first 16 bytes of `11000001` and `21000001` name the options object is inferred. The template script sets `device` and `osdevice` to `ramdisk=[boot]\boot\x64\boot.wim,{ramdiskoptions}` (`tools/bcd/New-BcdStores.ps1:87-89`), and the GUID of `{ramdiskoptions}` is the only GUID in those bytes in the source stores, at offset 0.
- No variant sets `BootMenuPolicy` (`250000c2`) or touches a font element.

## Setup

| Item | Value |
| --- | --- |
| Lab host | Ubuntu 26.04.1 LTS, AMD Ryzen 7 7700X, KVM, `nproc` 6, 15428 MiB of memory with 12133 MiB free before the runs (`runs/446/host/env-before.txt`) |
| Kernel | `7.0.0-44-generic`. The host booted at 2026-12-09 18:40:52 UTC (each run's `env.txt`). It had restarted after it built the roots, whose last build log starts at 18:13:21 UTC (`runs/446/roots/bios-no-options-desc-build.txt`). #346's runs were on `7.0.0-43-generic`. Every run's `env.txt` gives the same boot time, so the host did not restart during the runs. |
| Lab scripts and PXE prototype | `tools/lab/` and `tools/pxe-prototype/` from the checkout `~/deployarr-lab/main` at `ce47620` (`ce4762088414849bb81ab1c5b94ebbcfd001d3c7`), with no local changes. The run script refused to start unless `git diff --stat ce47620 HEAD -- tools/lab tools/pxe-prototype` printed nothing, and each `env.txt` records `pin_diff=none`. |
| Network | `br-lab` at `10.41.0.1/24`. dnsmasq runs at `10.41.0.2` in the namespace `deployarr-lab-dhcp`, with `dnsmasq options: option:router,10.41.0.1` only. The uplink was off, and the isolation table was in place. Each run's `preflight.txt` holds `The uplink is off`. |
| Chain | `--chain single`, with the default store paths. On `uefi2023`, the root's `boot\uefi.bcd` was the variant. On `bios`, `boot\bios.bcd` was. |
| `uefi2023` VM | `q35` with SMM, `OVMF_CODE_4M.ms.fd`, Secure Boot on, TPM 2.0 through `swtpm`, a virtio-net card with no option ROM, MAC `52:54:00:41:00:12`, 2 vCPUs, 4 GB (`qemu-cmdline.txt`) |
| `bios` VM | `pc` with `smbios-entry-point-type=32`, SeaBIOS, QEMU's `e1000` card with its iPXE ROM, MAC `52:54:00:41:00:21`, 2 vCPUs, 4 GB (`qemu-cmdline.txt`) |

Each run gave `vm.sh` its own `LAB_DIR`, so the VM's folder was new, under `runs/446/<run>/`. On `uefi2023`, the run script copied `~/deployarr-lab/OVMF_VARS_4M.win23.fd` to the VM's `vars.fd` and checked the copy (`vmfolder.txt`, `vars.fd-is-template-copy`). After each `uefi2023` run, `derived/secure-boot.txt` shows `SecureBootEnable    : bool: ON`.

| Run | VM start | `UnlockToken` stamp | Stop rule | Stop |
| --- | --- | --- | --- | --- |
| 1, `uefi2023-options-desc` | 19:20:20.395 | 19:21:28.775 | `loader+30` | 19:21:59.067 |
| 2, `bios-options-desc` | 19:23:08.967 | 19:25:00.637 | `loader+30` | 19:25:30.846 |
| 3, `uefi2023-two-options` | 19:26:33.939 | 19:28:02.159 | `loader+30` | 19:28:32.455 |
| 4, `bios-two-options` | 19:29:37.130 | 19:31:48.585 | `loader+30` | 19:32:18.800 |
| 5, `uefi2023-no-options-desc` | 19:33:19.582 | 19:34:28.031 | `loader+30` | 19:34:58.352 |
| 6, `bios-no-options-desc` | 19:35:56.493 | 19:37:46.080 | `loader+30` | 19:38:16.300 |

The times are UTC and come from each run's `times.txt`. `loader+30` stops a run 30 s after the run script first sees `UnlockToken` in the prototype's log, as in #346. Each run's `times.txt` also holds `run_exit=0`, `qemu_exit=0`, and `store_served=yes`, and its `vm.out` has no `terminating on signal` line.

### Lab changes since #346

#346 ran the lab scripts at `dbea61c`. `runs/446/host/lab-diff-dbea61c-ce47620.txt` holds `git diff dbea61c ce47620 -- tools/lab tools/pxe-prototype`. It changes three files.

- `tools/lab/network.sh` adds the isolation table `ip deployarr_lab_isolate`, which drops IPv4 that the host forwards between `br-lab` and another interface while the uplink is off.
- `tools/lab/lab.conf` adds the table's name, `ISOLATE_TABLE`.
- `tools/lab/vm.sh` changes a comment.

The prototype is not in the diff. The table drops no packet between the ports of `br-lab` ([4. Start the lab network](../../lab/setup.md#4-start-the-lab-network)), and every run made the same requests in the same order as #346's run of its source store ([The uefi2023 VM](#the-uefi2023-vm)).

### The TFTP roots

`runs/446/tools/build_root.sh <run>`, which is #346's with the run names and paths changed, built each root at `runs/446/roots/<run>` at about 18:13 UTC, and logged each command in `runs/446/roots/<run>-build.txt`. These are the commands for run 1, with `L=~/deployarr-lab`. The build file logs them with the absolute path of the lab folder:

```bash
cp -al $L/tftp/2023 $L/runs/446/roots/uefi2023-options-desc
rm -r $L/runs/446/roots/uefi2023-options-desc/boot/fonts
cp -al $L/tftp/2011/boot/fonts $L/runs/446/roots/uefi2023-options-desc/boot/fonts
rm $L/runs/446/roots/uefi2023-options-desc/boot/uefi.bcd
cp $L/runs/446/stores/uefi-options-desc.bcd $L/runs/446/roots/uefi2023-options-desc/boot/uefi.bcd
chmod 0444 $L/runs/446/roots/uefi2023-options-desc/boot/uefi.bcd
```

- Each `uefi2023` root is the `tftp/2023` root made of hard links, with `boot/fonts` replaced by links to the `tftp/2011` set, the `Fonts` set. Then the variant replaces `boot/uefi.bcd`. This is how #346 built its `uefi2023` roots ([The TFTP roots](other-boot-fonts.md#the-tftp-roots)).
- Each `bios` root is `cp -al` of `tftp/2011`, with the variant in place of `boot/bios.bcd`.
- `rm` removes only the root's link, and `chmod` touches only the new copy of the store.

Each of the six build files holds these lines, in this order. The SHA-256 list of the root's files comes between `same-tree` and `ROOT-OK`, and `ROOT-OK` is the last line:

```text
files=31 links=30 variants=1 not_a_link=0
same-tree
ROOT-OK
```

- `LINK <inode> <links> <path> = <source>` lines show that each of the 30 files has the inode of its source in the lab root. One `VARIANT` line marks the store, with one link and the variant's SHA-256.
- `same-tree` means that the root lists the same paths as its base root.
- Before each run, `run.sh` checked that the root's store has the variant's SHA-256 and one link, and that every `LINK` line still names the same inode in the root and in the lab root.

After the last run, `rm -r` removed the six roots (`runs/446/host/roots-removed.txt`). It only unlinks. `runs/446/host/links-before.txt` and `links-after.txt` hold the inode and link count of every file in `tftp/` before the runs and after the removal. Every count fell by exactly the number of links the six roots held to its inode, and no inode changed (`runs/446/host/links-check.txt`, `LINKS-BACK`).

## Versions

The package versions are the same as #346's, from `runs/446/host/versions-before.txt` and `versions-after.txt`, which are the same file contents: `qemu-system-x86` 1:10.2.1+ds-1ubuntu3.3, `ovmf` 2025.11-3ubuntu7.3, `seabios` 1.17.0-1ubuntu1, `ipxe-qemu` 1.21.1+git-20250829.969ce2c55+dfsg-3ubuntu2, `swtpm` 0.10.1+ds-1ubuntu3, `dnsmasq-base` 2.92-1ubuntu0.5, `tshark` 4.6.4-1, `libhivex-bin` 1.3.24-2.1build2, Python 3.14.4, and OpenSSL 3.5.5. The firmware records `firmware-before.txt` and `firmware-after.txt` are the same, and give the same SHA-256 for `OVMF_CODE_4M.ms.fd`, `OVMF_VARS_4M.win23.fd`, and SeaBIOS `bios-256k.bin` as [Versions](other-boot-fonts.md#versions) of the other boot fonts page.

These are the boot managers and the font that the runs served. The sizes and SHA-256 come from the `served` lines of each run's `derived/requests.txt`. They are the files that #346 served.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/pxeboot.n12` | Runs 2, 4, 6 | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` |
| `boot/x64/bootmgr.exe` | Runs 2, 4, 6 | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` |
| `boot/x64/bootmgfw.efi`, from `tftp/2023` | Runs 1, 3, 5 | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | All six | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |

[Versions](other-boot-fonts.md#versions) of the other boot fonts page gives the issuer and version of each boot manager. Each run served its own variant store, 16384 bytes, with the SHA-256 in [The store variants](#the-store-variants), and `boot/boot.sdi` and `boot/x64/boot.wim` in full.

## The uefi2023 VM

Each `uefi2023` run made 32 requests, the same files with the same options in the same order as #346's run of its source store on the `uefi2023` VM. `derived/rrq-diff-346.txt` compares the request sequences and prints `SAME-AS-346` in runs 1, 3, and 5. Each run's `derived/requests.txt` lists every request with its outcome. `derived/outcome-diff-346.txt` compares the number, file, options, and outcome of each request with #346's run, and prints `OUTCOMES-SAME-AS-346` in runs 1, 3, and 5. These are the outcomes:

- The first of the two requests for `boot\x64\bootmgfw.efi`, with no leading `\`, ended with the client's error 8, `User aborted the transfer`, and the second completed.
- `\boot\x64\BCD`, the 16 requests for policy files under `\EFI\Microsoft\Boot\`, the two `boot.stl` probes, and `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` got File not found.
- For `\boot\uefi.bcd`, `\boot\x64\bootmgfw.efi`, `\boot\fonts\wgl4_boot.ttf`, `\boot\boot.sdi`, and `\boot\x64\boot.wim`, the first request ended with the client's error 0, `TFTP Aborted`, and the second completed. The menu runs of #346 had the same requests as #222's run, except the order of two probes ([Run 3](other-boot-fonts.md#run-3-menu) of the other boot fonts page).

The boot manager requested its store `\boot\uefi.bcd` and the font `\boot\fonts\wgl4_boot.ttf`. Then the log has no TFTP line while the menu shows, until the `boot.wim` probe. That gap is the hold that `frames.py select` names `menu` (`derived/selected.txt`).

### Run 1, `options-desc`

- The font completed at 19:20:28.214. The log then has no TFTP line for 9.269 s, until the `boot.wim` probe at 19:20:37.483.
- In that gap, the screen shows the menu. The committed frame, `0011.png` at 19:20:30.126, shows `Windows Boot Manager (Server IP: 10.41.0.1)`, `Choose an operating system to start:`, one highlighted entry, `deployarr options A`, and `Seconds until the highlighted choice will be started automatically: 8`. The footer reads `ENTER=Choose` and `ESC=Exit`. Frame `0018.png` at 19:20:37.447 shows the same entry with the countdown at 1 (`derived/menu-read.txt`).
- The default entry booted after the countdown. The last screendump, `0098.png` at 19:21:59.061, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 3, `two-options`

- The log has no TFTP line for 29.352 s, from 19:26:41.414 to 19:27:10.766.
- In that gap, the screen shows the menu with two entries. The first, highlighted, reads `deployarr ramdisk options`. The second reads `deployarr options B`. The committed frame, `0010.png` at 19:26:42.590, shows the countdown at 29, and frame `0036.png` at 19:27:09.760 shows the same two entries with the countdown at 2.
- The next frame, `0037.png` at 19:27:10.809, shows `Loading files...` with `IP: 10.41.0.1, File: \boot\boot.sdi`, so the highlighted first entry started. The last screendump, `0117.png` at 19:28:32.448, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 5, `no-options-desc`

- The log has no TFTP line for 9.346 s, from 19:33:27.056 to 19:33:36.402.
- In that gap, the screen shows the menu with one highlighted entry, `deployarr WinPE`. The committed frame, `0010.png` at 19:33:28.265, shows the countdown at 9, and frame `0017.png` at 19:33:35.598 shows the same entry with the countdown at 1.
- The last screendump, `0098.png` at 19:34:58.345, shows the `cmd.exe` window after `wpeinit`. WinPE started.

## The bios VM

Each `bios` run made 13 requests, the same as #346's run of its source store on the `bios` VM (`derived/rrq-diff-346.txt`, `SAME-AS-346` in runs 2, 4, and 6), with the same outcomes (`derived/outcome-diff-346.txt`, `OUTCOMES-SAME-AS-346`). `boot\x64\pxeboot.n12` and `boot\x64\bootmgr.exe` completed. `\EFI\Microsoft\Boot\SecureBootPolicy.p7b`, `\hiberfil.sys`, and `\EFI\Microsoft\Boot\Policies\UnlockToken.pol` got File not found. For `\boot\bios.bcd`, the font, `boot.sdi`, and `boot.wim`, the first request ended with the client's error 0, `TFTP Aborted`, and the second completed, as on `uefi2023`. `pxeboot.n12` loaded `boot\x64\bootmgr.exe`, which requested `\boot\bios.bcd` and `\boot\fonts\wgl4_boot.ttf`. The menu shows at 1024x768. WinPE's own DHCP DISCOVER and REQUEST, with option 60 `MSFT 5.0`, are in each run's capture (`derived/winpe-dhcp.txt`, `winpe_dhcp=2`).

### Run 2, `options-desc`

- The log has no TFTP line for 9.500 s, from 19:23:16.713 to 19:23:26.213.
- In that gap, the screen shows the same menu as run 1, with one highlighted entry, `deployarr options A`. The committed frame, `0011.png` at 19:23:18.547, shows the countdown at 8, and frame `0018.png` at 19:23:25.837 shows 1.
- The last screendump, `0140.png` at 19:25:30.840, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 4, `two-options`

- The log has no TFTP line for 29.334 s, from 19:29:44.820 to 19:30:14.154.
- In that gap, the screen shows two entries, `deployarr ramdisk options` highlighted and then `deployarr options B`. The committed frame, `0011.png` at 19:29:46.723, shows the countdown at 28, and frame `0037.png` at 19:30:13.801 shows the same two entries with the countdown at 1.
- The highlighted first entry booted. That it was the first loader, which `{bootmgr}` element `23000003` names, is inferred from the highlight and from #346's stores ([The command files](other-boot-fonts.md#the-command-files)). The last screendump, `0159.png` at 19:32:18.793, shows the `cmd.exe` window after `wpeinit`. WinPE started.

### Run 6, `no-options-desc`

- The log has no TFTP line for 9.229 s, from 19:36:04.179 to 19:36:13.408.
- In that gap, the screen shows one highlighted entry, `deployarr WinPE`. The committed frame, `0011.png` at 19:36:06.088, shows the countdown at 8, and frame `0018.png` at 19:36:13.377 shows 1.
- The last screendump, `0138.png` at 19:38:16.293, shows the `cmd.exe` window after `wpeinit`. WinPE started.

## Screens

The run script took a screendump about every second, one more at once when a new log line was an RRQ or a completed transfer for a font or `UnlockToken`, and one last screendump before it stopped the VM. `runs/446/tools/frames.py select`, #346's with the three #446 variants added to the ones that name the hold `menu`, picked the committed frames by #346's fixed rules ([Screens](other-boot-fonts.md#screens) of the other boot fonts page).

| Run | Screen | Frame |
| --- | --- | --- |
| 1, `uefi2023` `options-desc`, `0011.png`, 19:20:30.126 | Menu | ![Run 1, uefi2023 boot menu with the entry deployarr options A](captures/ramdisk-menu-description-uefi2023-options-desc-menu.png) |
| 2, `bios` `options-desc`, `0011.png`, 19:23:18.547 | Menu | ![Run 2, bios boot menu with the entry deployarr options A](captures/ramdisk-menu-description-bios-options-desc-menu.png) |
| 3, `uefi2023` `two-options`, `0010.png`, 19:26:42.590 | Menu | ![Run 3, uefi2023 boot menu with the entries deployarr ramdisk options and deployarr options B](captures/ramdisk-menu-description-uefi2023-two-options-menu.png) |
| 4, `bios` `two-options`, `0011.png`, 19:29:46.723 | Menu | ![Run 4, bios boot menu with the entries deployarr ramdisk options and deployarr options B](captures/ramdisk-menu-description-bios-two-options-menu.png) |
| 5, `uefi2023` `no-options-desc`, `0010.png`, 19:33:28.265 | Menu | ![Run 5, uefi2023 boot menu with the entry deployarr WinPE](captures/ramdisk-menu-description-uefi2023-no-options-desc-menu.png) |
| 6, `bios` `no-options-desc`, `0011.png`, 19:36:06.088 | Menu | ![Run 6, bios boot menu with the entry deployarr WinPE](captures/ramdisk-menu-description-bios-no-options-desc-menu.png) |

Each run also commits its `loading-files` frame, `ramdisk-menu-description-<run>-loading-files.png`. The three `uefi2023` frames are the same file, SHA-256 `e385daf189d66000015505214564549b97551b13573f532dda7ff94688aa1172`, as #346's committed `loading-files` frames of its runs 1 and 5. The three `bios` frames are the same file, SHA-256 `41127cbec7bfa2b3b94ba388b499a7d040933d68bc38c1f2f8f43ef9cd7a6145`, as #346's of its runs 2, 4, and 6. Each committed frame holds only the `IHDR`, `IDAT`, and `IEND` chunks (`derived/pngcheck.txt`).

`textrows.py compare`, #222's, split each committed menu frame into bands and compared it with #346's committed menu frame of the same VM and source store (`derived/compare-346-menu.txt`). The highlighted entry is a bar band, and the second entry a text band.

| Run | #346 frame | Highlighted entry bar | Other bands |
| --- | --- | --- | --- |
| 1 | `other-boot-fonts-uefi2023-menu-menu.png` | Differs | The countdown line differs, 8 against 9. The other text bands are equal. |
| 2 | `other-boot-fonts-bios-menu-menu.png` | Differs | Equal |
| 3 | `other-boot-fonts-uefi2023-two-entries-menu.png` | Equal, SHA-256 `3579fd12621f015e134473859533bdc34abb44335e057b93ffb9280e56d98b4f` | The second entry's text band differs. The other text bands are equal. |
| 4 | `other-boot-fonts-bios-two-entries-menu.png` | Equal, SHA-256 `9e5c4c36c726141f528a3db96e4a87113ea92f35a878ca0c0d661606fa8e5c5a` | The second entry's text band differs. The other text bands are equal. |
| 5 | `other-boot-fonts-uefi2023-menu-menu.png` | Differs | Equal |
| 6 | `other-boot-fonts-bios-menu-menu.png` | Differs | Equal |

So the menus of these runs differ from #346's only in the entry text and in the countdown digit. In runs 3 and 4 the first entry, which still names `{ramdiskoptions}`, is pixel for pixel #346's `deployarr ramdisk options` bar.

## Captures

| File | What it holds |
| --- | --- |
| [`ramdisk-menu-description-uefi2023-options-desc.pcapng`](captures/ramdisk-menu-description-uefi2023-options-desc.pcapng) | Run 1, reduced |
| [`ramdisk-menu-description-bios-options-desc.pcapng`](captures/ramdisk-menu-description-bios-options-desc.pcapng) | Run 2, reduced |
| [`ramdisk-menu-description-uefi2023-two-options.pcapng`](captures/ramdisk-menu-description-uefi2023-two-options.pcapng) | Run 3, reduced |
| [`ramdisk-menu-description-bios-two-options.pcapng`](captures/ramdisk-menu-description-bios-two-options.pcapng) | Run 4, reduced |
| [`ramdisk-menu-description-uefi2023-no-options-desc.pcapng`](captures/ramdisk-menu-description-uefi2023-no-options-desc.pcapng) | Run 5, reduced |
| [`ramdisk-menu-description-bios-no-options-desc.pcapng`](captures/ramdisk-menu-description-bios-no-options-desc.pcapng) | Run 6, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs. The full captures stay on the lab host as `captures/ramdisk-menu-description-<run>.pcapng`.

| Run | Full capture | Dropped TFTP ACKs | Committed copy |
| --- | --- | --- | --- |
| 1 | 398,288 packets, 31,867,680 bytes, SHA-256 `f110391c30d82c9826c7b1b5a13175b0ea3a47ab3a35b0d1f88a11a0325a5eaf` | 398,211 | 77 packets, 10,692 bytes, SHA-256 `e01726e56450581b3ebb520f750e937da2443c238dd75e8c9d1a32ac5ff3f792` |
| 2 | 397,226 packets, 31,783,488 bytes, SHA-256 `e03b851587ddf12c72c114cf8499f2f368ae316fd83e75fcf3df852ee56ba392` | 397,173 | 53 packets, 9,540 bytes, SHA-256 `fa00facddcc86dfb91e29fba78e9221a7ec6d570bc2bb8a5d4925ed5c71e3438` |
| 3 | 398,288 packets, 31,867,680 bytes, SHA-256 `c85d796ca6e553adf1fca329bbcc7eb5b3766989f68be7e6a1d47df470622bc3` | 398,211 | 77 packets, 10,692 bytes, SHA-256 `38a529793ec877730acc718f2866aea17616a5e47190bda2faed190a46323355` |
| 4 | 397,226 packets, 31,783,488 bytes, SHA-256 `b848d2da3be0e8f00f8a098408b241b3d6c51503cf534826ad20bdb9124f4c2b` | 397,173 | 53 packets, 9,540 bytes, SHA-256 `8d9871cd510436f679b1563d03d93a9eb491111bf7d3c83196995cebab051e51` |
| 5 | 398,288 packets, 31,867,680 bytes, SHA-256 `b94a5637209740ba23dd5c1fda0c3dd62bd707485fadb952bffb10db97eb7273` | 398,211 | 77 packets, 10,692 bytes, SHA-256 `5139aeb2ac3b31b276fd71346895a92790133adf14899c6e8759ad60f1b32d5a` |
| 6 | 397,226 packets, 31,783,488 bytes, SHA-256 `65cdc19e1d2b9d71f68cecbae46610a3d9bb2ef10e98df51711506fee1926008` | 397,173 | 53 packets, 9,540 bytes, SHA-256 `9e03599ed32daa051b24951aeaa0aee14f65d04b7a1620e338a81617c2320e2a` |

The counts and hashes come from each run's `derived/capture-checks.txt`.

- The `dumpcap` logs report no dropped packets.
- The TFTP data check from the lab guide prints nothing for the full and the committed captures. The raw payload filter `udp.payload[0:2] == 00:03` and the IPv6 fragment filter `ipv6.fragment or ipv6.fraghdr` also match no packet in any of them (`data_or_fragments=0 raw_data=0 ipv6_fragments=0`).
- `runs/446/tools/copy.sh` copied the files into the repository. It ran the same three checks again on each repository copy, made the decode again from it and compared, and printed `COPIED <run>` for each run (`runs/446/<run>/derived/copy.txt`).
- No committed file's SHA-256 is in `tftp/manifest.txt`, `runs/446/stores/stores.sha256`, or any root's build file (`derived/commit-checks.txt`). No store is committed.

The raw evidence stays on the lab host in `runs/446/`: the prototype logs, the serial logs, every screendump, the frame reads, the clock stamps, the records of each VM folder, the stores, the root build files, and the scripts.

## Commands

The scripts live on the lab host in `runs/446/tools/`, outside the repository. The plan the runs followed is `plans/446/plan.md`. They are #346's scripts ([Commands](other-boot-fonts.md#commands) of the other boot fonts page), with the run names, the paths, and the name prefix changed. Each changed script keeps its #346 copy as `<file>.from-346` and the diff as `<file>.diff`. These are the other changes:

- `run.sh` takes a second, lab-wide lock, `flock -n` on `runs/.lab-run.lock`, as #347's run script did. It refuses to start unless `git diff --stat ce47620 HEAD -- tools/lab tools/pxe-prototype` prints nothing.
- `idle.sh` also requires the `network.sh status` line that says the host forwards no IPv4 between `br-lab` and another interface.
- `derive.sh` adds `derived/rrq-diff-346.txt`, the request sequence against #346's run of the source store on the same VM.
- `build_stores.sh` and `build_variants.py` are new. [The store variants](#the-store-variants) says what they do.
- `outcome_diff.sh` is new, and ran after the runs, once for each run. It compares the number, file, options, and outcome of each request in the run's `derived/requests.txt` with #346's run of the source store, and writes `derived/outcome-diff-346.txt`. It reads run files only. It is not in `tools.sha256`, and its SHA-256 is `62a576b1c683fe9d6b2a6fa54265807d173e28640d204b6ac3644faa4e12f610`.

| File | SHA-256 |
| --- | --- |
| `run.sh` | `bd3beea77527094877ec30ea7377a3b0d2e47aeb7c0a404989e1b711720dbc7b` |
| `idle.sh` | `7e757339c463dab150d1dbee3ff0a800d5514e63c401efa237a184020998b957` |
| `host.sh` | `61914c624b8a85ed8a6fb5388992f9a806bd8af1f3c23e9fd17614cb7190283b` |
| `derive.sh` | `a3404d95e8c00dc64ced3a98cc2f9276c28429db01361229f14b0e49f4672d3f` |
| `build_root.sh` | `008d53edc60b7bca62abaff78c57424169920587c3a84f31caf25c3f783bbada` |
| `copy.sh` | `db2c6af86008b48fc6d215232daf7f58dda7c0c9317bf128a081ad53b87d6c56` |
| `build_stores.sh` | `6844f946e352fbe6dbd5a775aeb4d7451ad812e9870c8ecd7a2d80b2c50278ae` |
| `build_variants.py` | `b03ab1ff96abb77587d777a877e689af1f0adba7c0114300192a76db2eff1bef` |
| `frames.py` | `611c06ee15b6724a07ee1aa7811fb983fed9b5be648089beac912a882ff90a1a` |
| `baseline.sh`, #344's, unchanged | `1018a6be328c802c72e9d139dbca35bd871aed2cd5f3273a497f922ac7d519d2` |
| `rrq.py`, #346's, unchanged | `ce72cf6e7aa6894d73da535026df0b9093e8bce3d9c59b4e3e132898dcae1b66` |
| `regf_check.py`, #346's, unchanged | `ed7721831959417ee8f2810d9142d9ebfd1eabf90648d809ee578fff70026add` |
| `textrows.py`, #222's, unchanged | `89e24a012b23d6c6841a1f0173dbd918cda6aad36063705b809580f64fd21e83` |
| `mon.py`, #222's, unchanged | `08ab1ac9343e872cfc954601a0ecce02d934379f28b5ecb7946ed91587f81bbe` |
| `run.sh.from-346` | `dd421d830e568f546a8c81961f4bca654bc6ccde3bf6e30cbb0c1aee19d52e58` |

The hashes are in `runs/446/tools/tools.sha256`. Each run's `tools-check.txt` shows all 15 `OK`. Before the runs, a self-test ran `derive.sh` on a copy of #346's run 3 renamed as run 1. It staged the same reduced capture, DHCP decode, and menu frame as #346 committed for that run, byte for byte, and printed `SAME-AS-346` (`plans/446/scratch/derivetest2-uefi2023-options-desc.out`).

These commands built the stores and the roots, and recorded the host before the runs:

```bash
R=~/deployarr-lab/runs/446
bash $R/tools/build_stores.sh
bash $R/tools/build_root.sh <run>
bash $R/tools/idle.sh | tee $R/host/idle-preflight.txt; echo idle_rc=${PIPESTATUS[0]}
bash $R/tools/baseline.sh $R/host/baseline-before.txt ~/deployarr-lab/runs/349/host/baseline-3-ce47620.txt
bash $R/tools/host.sh before
```

`baseline.sh` printed `BASELINE-SAME` against a host baseline taken on the same boot, before the runs and again after them (`runs/446/host/baseline-before.txt`, `baseline-after.txt`). These commands then made each run, one at a time, in the order of the run numbers:

```bash
bash $R/tools/idle.sh
bash $R/tools/run.sh <run>
bash $R/tools/derive.sh <run>
```

After run 6, `copy.sh` ran once for each run. `outcome_diff.sh` ran once for each run after the roots were removed. Then these commands removed the roots and made the host records again:

```bash
bash $R/tools/copy.sh <run>
ls -d $R/roots/*/ > $R/host/roots-removed.txt
while read -r d; do rm -r -- "${d:?}"; done < $R/host/roots-removed.txt
bash $R/tools/idle.sh > $R/host/idle-after.txt
bash $R/tools/host.sh after
bash $R/tools/baseline.sh $R/host/baseline-after.txt ~/deployarr-lab/runs/349/host/baseline-3-ce47620.txt
```

`host.sh after` wrote the same network status, versions, firmware, TFTP manifest check, lab VM folder listing, and tool check as `host.sh before`. `run.sh` starts the prototype, the capture, and the VM as #346's does, in the order that [Run an experiment](../../lab/pxe-experiment.md#run-an-experiment-by-hand) gives.

## What is inferred

- The boot managers take the menu text from the options object that the loader's device elements name (inferred from runs 1 to 4). A changed description on that object changed the text, and two loaders that name two objects showed the two objects' descriptions. That the boot managers find the object through the GUID in the first 16 bytes of `11000001` or `21000001` is inferred. The runs changed both elements together, so they do not show which of the two the boot manager reads.
- The boot managers fall back to the loader's description when the options object has none (inferred from runs 5 and 6). Only one-entry stores ran without the options description. That a store with two loaders whose options objects have no description shows each loader's own description is inferred, not shown.
- Why the boot managers prefer the options object's description to the loader's is not shown. No run reads the boot managers' code.
- Which menu line belongs to which loader in runs 3 and 4 is inferred from the order in `{bootmgr}` `24000001` and from the descriptions, which each name one object. That the first entry, which booted, is the first loader is inferred too, as in [Run 5](other-boot-fonts.md#run-5-two-entries) of the other boot fonts page. Both loaders hold the same elements but the description and the options GUID.
- The `UnlockToken.pol` request on `uefi2023` comes from the OS loader that the boot manager starts, as [What is inferred](single-stage-chain.md#what-is-inferred) of the single-stage page records. The last screendump shows that WinPE started.
- That `12000004` holds the description is inferred, as [Element IDs](other-boot-fonts.md#element-ids) of the other boot fonts page says.

## Not covered

- Booting the second entry. No key was sent, so no run started the loader that names the second options object. The runs do not show that WinPE starts from an entry whose options object is not `{ramdiskoptions}`. [Second entry of a two-options store in the PXE lab](ramdisk-second-entry.md) boots it.
- A store with two loaders and no options-object description, and a loader whose `11000001` and `21000001` name different options objects.
- A loader with no description.
- Any screen behind a key, such as the `ENTER=OS Selection` screen after a boot error, which #346's error screens offer ([Run 7](other-boot-fonts.md#run-7-missing-sdi) of the other boot fonts page), or the F8 advanced options. No run sent a key.
- The standard boot menu, `BootMenuPolicy` 1, which #445 covers, and a boot MUI file for another language, which #444 covers.
- The 2011-signed `bootmgfw.efi`, the two-stage chain, other builds of WinPE, and physical PCs.

## What changes in deployarr

- When a ramdisk entry's options object has a description, the menu shows that description and not the loader's (runs 1 to 4). When the options object has none, the menu shows the loader's description (runs 5 and 6, one-entry stores only). That the boot manager finds the object through the loader's device elements is inferred ([What is inferred](#what-is-inferred)). When the runs took place, the shipped templates named `{ramdiskoptions}` `deployarr ramdisk options` and the loader `deployarr WinPE`. [#605](https://github.com/Tsukidy/deployarr/pull/605) changed the `{ramdiskoptions}` description to `deployarr WinPE` (`tools/bcd/New-BcdStores.ps1:76`), the same as the loader's (`tools/bcd/New-BcdStores.ps1:86`). So a template that ever shows the menu shows `deployarr WinPE` as the entry name, whichever description a boot manager reads. [#586](https://github.com/Tsukidy/deployarr/pull/586) recorded in [BCD](../../architecture/pxe.md#bcd) which description the menu shows.
- The templates set no `DisplayBootMenu` and hold one loader (`tools/bcd/New-BcdStores.ps1:72-98`), and the lab's default stores hold one loader and no `26000020` ([What changes in deployarr](other-boot-fonts.md#what-changes-in-deployarr) of the other boot fonts page), so the menu does not show today. In these runs and #346's, the menu showed only for stores that set `26000020` or list two loaders. #346's error screens offer `ENTER=OS Selection`, and no run pressed it, so whether a template store shows an entry name after a boot error is not shown.
- A store with several boot images needs one name per entry. Runs 3 and 4 show one way: one ramdisk options object per boot image, each with the image's name as its description, and each loader's `device` and `osdevice` naming its own object. Runs 5 and 6 suggest another: options objects with no description, so the menu shows each loader's description (inferred for more than one entry, [What is inferred](#what-is-inferred)).
- The suggested design changes, for a later pull request that edits `docs/architecture.md`: say in [BCD](../../architecture/pxe.md#bcd) that the menu shows the options object's description, or the loader's when the options object has none (inferred, [What is inferred](#what-is-inferred)), and give `{ramdiskoptions}` the entry name a technician should see, or no description, in place of `deployarr ramdisk options`. A store with several boot images gets one options object per image. Before deployarr relies on that layout, a lab run should boot the second entry, which [Not covered](#not-covered) lists.

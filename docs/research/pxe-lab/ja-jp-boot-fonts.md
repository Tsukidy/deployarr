# A ja-JP boot MUI file and its boot fonts in the PXE lab

This page records which boot fonts each boot manager loads when its BCD store sets the `ja-JP` boot locale and the TFTP root serves the boot manager's `ja-JP` MUI file. It is for [#444](https://github.com/Tsukidy/deployarr/issues/444). In [#346](https://github.com/Tsukidy/deployarr/issues/346), the same stores made each boot manager ask for a `ja-JP` `.MUI` file, which no root held, and each drew English text with `wgl4_boot.ttf` only ([Result](other-boot-fonts.md#result) of the other boot fonts page). Here each root serves the MUI file at the path the boot manager asked for. The `uefi2023` VM boots the 2023-signed `bootmgfw.efi`, and the `bios` VM boots `pxeboot.n12` and then the 2011-signed `bootmgr.exe`. Runs 1 and 2 serve the `Fonts` set at `\boot\fonts`. A control run on `uefi2023`, run 1c, serves the `Fonts_EX` content there instead. The runs are from 2026-12-09, on the lab host.

Paths in code font that start with `runs/`, `captures/`, `downloads/`, `plans/`, or `tftp/` are relative to `~/deployarr-lab` on the lab host. They are outside the repository.

## Result

| Run | VM | Fonts at `\boot\fonts` | MUI file served | Font requests | Screen | WinPE |
| --- | --- | --- | --- | --- | --- | --- |
| 1, `uefi2023-mui` | `uefi2023` | `Fonts` | `\boot\x64\ja-JP\bootmgfw.efi.MUI`, complete | `jpn_boot.ttf`, then `wgl4_boot.ttf`, both complete | Status line in Japanese | Starts |
| 1c, `uefi2023-mui-control` | `uefi2023` | `Fonts_EX` content | The same, complete | `jpn_boot.ttf`, then `wgl4_boot.ttf`, both complete | The same pixels as run 1 | Starts |
| 2, `bios-mui` | `bios` | `Fonts` | `\boot\ja-JP\bootmgr.EXE.MUI`, complete | `jpn_boot.ttf`, then `wgl4_boot.ttf`, both complete | Status line in Japanese | Starts |

- Each boot manager asked for its MUI file at the same path as in #346, and this time got it. Then each asked for `\boot\fonts\jpn_boot.ttf` before `\boot\fonts\wgl4_boot.ttf`, and loaded both (`runs/444/<run>/derived/requests.txt`, `fonts_requested=jpn_boot.ttf,wgl4_boot.ttf`).
- No run asked for any other font, or for a font under another path (`default_path_fonts=none`). `meiryo_boot.ttf`, which #346's page named as a candidate, was not requested.
- The `Loading files...` status line became `ファイルの読み込み中...` on both VMs. The line under the progress bar, `IP: 10.41.0.1, File: \boot\x64\boot.wim`, kept its Latin text, and its pixels are the same as in #346's runs ([Screens](#screens)).
- The 2023-signed `bootmgfw.efi` drew the same pixels with the `Fonts` and the `Fonts_EX` fonts. The control made the same requests as run 1, and `compare.sh` printed `SAME-REQUESTS` and `SCREENS-MATCH` ([Fonts and the control](#fonts-and-the-control)).
- `bootmgr.exe` 10.0.26100.9444 loaded a MUI file of version 10.0.26100.9457, as the owner chose to serve it ([The MUI files](#the-mui-files)), and then drew Japanese text. That the text came from the MUI file is inferred ([What is inferred](#what-is-inferred)).
- All three runs started WinPE. Each run's last screendump shows WinPE's `cmd.exe` window after `wpeinit`.
- Against #346's run of the same VM and store, the requests differ only in the MUI file's second request, which now completes, and the two `jpn_boot.ttf` requests (`derived/rrq-diff-346.txt`). Run 1 and its control made 36 requests, and run 2 made 17.

## The MUI files

The owner chose that the agent download the MUI files from Microsoft and extract only the two that the runs serve ([Owner input on #444](https://github.com/Tsukidy/deployarr/issues/444#issuecomment-7560928973)).

### Source

The files come from the Windows ADK WinPE add-on 10.1.26100.9457, the same setup program as [Sources](../winpe-10.1.26100.9457.md#sources) of the WinPE page. Every download came from a Microsoft host. `<base>` is `https://download.microsoft.com/download/a4a79e7a-f085-41c4-aebf-2538fd000790/adkwinpeaddons`.

| Download | URL | Bytes | SHA-1 | SHA-256 |
| --- | --- | --- | --- | --- |
| `adkwinpesetup.exe` | `https://go.microsoft.com/fwlink/?linkid=2289981`, which redirected to `<base>/adkwinpesetup.exe` | 1,951,784 | `51316d9e9d383e5903a2cc3046635ef6b05b2376` | `d4de67acc83de253ccc941dd0590808d83726bdd8ea768a374a7beaff7949d6a` |
| `Windows PE Boot Files (DesktopEditions)-x86_en-us.msi` | `<base>/Installers/Windows%20PE%20Boot%20Files%20%28DesktopEditions%29-x86_en-us.msi` | 638,976 | `895923444ec34a8dc1f0676b2bda0307f01b31d6` | `2f55b596e8be41600c8605e651a1d863d964379b10965c2e7adff90f9ac69a19` |
| `3b8aa90b3015bd30b59330184cbbb275.cab` | `<base>/Installers/3b8aa90b3015bd30b59330184cbbb275.cab` | 393,826 | `2318e9e00cb44cfafcfe30b09d349a5443f94f34` | `2c50bfd347d365e40de3397b03afd3310c36244ee483629070066edd9b141edf` |
| `856a378483a6c7e8068c4f52cb49227c.cab` | `<base>/Installers/856a378483a6c7e8068c4f52cb49227c.cab` | 502,514 | `d96c056228862174912c7a5c2d5fdc7004f56e02` | `b1a49cca773c379349f500fba83646358f4bf5303ca8baea1e341b4fa6350731` |

- The setup program's SHA-256 is the one the WinPE page pins. `7z` unpacked its Burn manifest, whose `Registration` version is `10.1.26100.9457`.
- `tools/re/winpe/winpe_dlls.py payloads` listed the payloads of the manifest's package `package_WindowsPEBootFilesDesktopEditions_x86_en_us`: the MSI and five CABs. The SHA-1 of each download matched the manifest's `Hash`. The sizes and hashes are in `runs/444/mui/downloads.txt`. The downloads stay in `downloads/444/`.
- The lab host has no `msiinfo`. `7z` extracted the MSI's table streams, and `plans/444/tools/msi_table.py`, which uses only the Python standard library, decoded the `File`, `Component`, `Directory`, and `Media` tables (`plans/444/tables-*.idt`).

The MSI's `File` table has these boot manager rows for `amd64` with language 1041 (`plans/444/mui-rows-1041.tsv`, from `mui_rows.py`, which also lists two `memtest` rows and two `arm64` rows). The paths are under `Windows Kits\10\Assessment and Deployment Kit\Windows Preinstallation Environment\amd64\Media`:

| File key | Path | Bytes | Version (`File` table) | CAB | Used |
| --- | --- | --- | --- | --- | --- |
| `fil6cd6558ba8b5235a0fb2fe18bf48a3cd` | `Boot\ja-jp\bootmgr.exe.mui` | 81,384 | 10.0.26100.9457 | `3b8aa90b3015bd30b59330184cbbb275.cab` | Run 2 |
| `fila2118b26ade9baaf17c198152884ec97` | `EFI\Boot\ja-jp\bootx64.efi.mui` | 81,416 | 10.0.28000.367 | `856a378483a6c7e8068c4f52cb49227c.cab` | Runs 1 and 1c |
| `fil5e4f58f8c0d70e966cfe31c967a540b4` | `ja-jp\bootmgr.efi.mui` | 90,096 | 10.0.28000.367 | `856a378483a6c7e8068c4f52cb49227c.cab` | No |

Each CAB stores the file under its `File` key. `7z e` extracted the first two keys into `runs/444/mui/` as `bootmgr.exe.mui` and `bootx64.efi.mui`:

| File | Bytes | SHA-256 | Served at |
| --- | --- | --- | --- |
| `bootx64.efi.mui` | 81,416 | `f0a8c613427ccbd150a1ced4940b24d6d83376a5d5fcc5f3e261ff3df8279a8e` | `boot/x64/ja-JP/bootmgfw.efi.MUI` in the `uefi2023` roots |
| `bootmgr.exe.mui` | 81,384 | `e85b3c38d2d2fb2bf30a8564a06494251c80306b2a0478167c1bc0ed452185fd` | `boot/ja-JP/bootmgr.EXE.MUI` in the `bios` root |

The ticket allowed one more `uefi2023` run with `bootmgr.efi.mui` in place of `bootx64.efi.mui`, if run 1 showed the MUI file ignored or not loaded. The owner allowed the third file only in that case ([Owner input on #444](https://github.com/Tsukidy/deployarr/issues/444#issuecomment-7562224832)). Run 1 loaded its MUI file and drew Japanese text, so that run did not happen, and the third file was never extracted.

### Versions and signers

`plans/444/tools/pe_mui.py` read the version resource and the `MUI` resource of each MUI file and of the boot manager it goes with (`runs/444/mui/versions.txt`). It ran again before the runs, with the same output (`runs/444/mui/phase2/versions.txt`).

| File | File version | `MUI` resource | Service checksum | Checksum |
| --- | --- | --- | --- | --- |
| `bootx64.efi.mui` | 10.0.28000.367 | Type `0x12`, language `ja-JP` | `58f0767ca5a9e6e301c182b4e1708fca` | `831751d13f98947f366fa3f435f013a4` |
| `tftp/2023/boot/x64/bootmgfw.efi` | 10.0.28000.367 | Type `0x11`, fallback language `en-US` | `58f0767ca5a9e6e301c182b4e1708fca` | `831751d13f98947f366fa3f435f013a4` |
| `bootmgr.exe.mui` | 10.0.26100.9457 | Type `0x12`, language `ja-JP` | `58f0767ca5a9e6e301c182b4e1708fca` | `8d34f1145cbf99946b1d553205269d58` |
| `tftp/2011/boot/x64/bootmgr.exe` | 10.0.26100.9444 | Type `0x11`, fallback language `en-US` | `58f0767ca5a9e6e301c182b4e1708fca` | `8d34f1145cbf99946b1d553205269d58` |

- `bootx64.efi.mui` has the version and both checksums of the served `bootmgfw.efi`.
- `bootmgr.exe.mui` is 10.0.26100.9457, and the served `bootmgr.exe` is 10.0.26100.9444. Their checksums match. The search for this page found no Microsoft download with a `ja-JP` `bootmgr.exe.mui` of version 10.0.26100.9444. It covered the WinPE add-on above. The [triage notes on #444](https://github.com/Tsukidy/deployarr/issues/444#issuecomment-7051358427) give the `bootmgfw_EX.efi.mui` in the add-on's `ja-JP` WinPE language pack, `WinPE_OCs\ja-jp\lp.cab`, as version 10.0.26100.1. This page did not download it. The owner chose to serve the 10.0.26100.9457 file and record the difference ([Owner input on #444](https://github.com/Tsukidy/deployarr/issues/444#issuecomment-7562224832)). Run 2 shows that `bootmgr.exe` loaded it.
- The checksums are the 16 bytes at offsets `0x1C` and `0x2C` of the `MUI` resource. The language is the string that the resource's language offset names.
- Each MUI file's `OriginalFilename` is `bootmgr.exe`, as in both boot managers. Its version block is `041104B0`, Japanese.

`plans/444/tools/mui_facts.sh` printed the signers with `osslsigncode extract-signature` and `openssl pkcs7 -print_certs` (`runs/444/mui/signers.txt`). Both MUI files are signed by `CN=Microsoft Windows`, issued by the Microsoft Windows Production PCA 2011, which the Microsoft Root Certificate Authority 2010 issued. `osslsigncode verify` 2.13 printed the same current and calculated message digest for each file. Its chain check failed with `unable to get local issuer certificate` (`runs/444/mui/verify.txt`, recorded after the runs). The host's trust store holds Microsoft's 2017 root certificates but not the Microsoft Root Certificate Authority 2010 (`runs/444/mui/truststore.txt`), so that is the likely cause (inferred). The Windows UEFI CA 2023, which issued the certificate of the served `bootmgfw.efi`, is in neither MUI file's chain.

## Setup

### The stores

Every run serves #346's `locale-ja-JP` store for its VM, from `runs/346/stores/`, as [The store variants](other-boot-fonts.md#the-store-variants) of the other boot fonts page records it. Each adds `{bootmgr}` element `12000005` = `ja-JP` to the lab's default store.

| Store | Bytes | SHA-256 | Served in |
| --- | --- | --- | --- |
| `uefi-locale-ja-JP.bcd` | 16384 | `3fd7b896d5802780d4adaa3b5491de19f55a0edd2b83246d483abfeaa714743a` | Runs 1 and 1c, as `boot/uefi.bcd` |
| `bios-locale-ja-JP.bcd` | 16384 | `728dd1f810422b6459b3f31b3577f8eae18e44b7bccb34c4c286abdbc1b0b4da` | Run 2, as `boot/bios.bcd` |

`build_root.sh` checked each store's SHA-256 before it copied it. Each run's `served` line in `requests.txt` shows the same SHA-256 for the store it sent.

### The TFTP roots

`plans/444/tools/build_root.sh <run>` built each root at `runs/444/roots/<run>`, and logged each command in `runs/444/roots/<run>-build.txt`. It built `uefi2023-mui` and `bios-mui` at 18:12 UTC and `uefi2023-mui-control` at 19:43 UTC, after run 1 asked for `jpn_boot.ttf`. These are the commands for run 1:

```bash
L=~/deployarr-lab
cp -al $L/tftp/2023 $L/runs/444/roots/uefi2023-mui
rm -r $L/runs/444/roots/uefi2023-mui/boot/fonts
cp -al $L/tftp/2011/boot/fonts $L/runs/444/roots/uefi2023-mui/boot/fonts
rm $L/runs/444/roots/uefi2023-mui/boot/uefi.bcd
cp $L/runs/346/stores/uefi-locale-ja-JP.bcd $L/runs/444/roots/uefi2023-mui/boot/uefi.bcd
chmod 0444 $L/runs/444/roots/uefi2023-mui/boot/uefi.bcd
mkdir $L/runs/444/roots/uefi2023-mui/boot/x64/ja-JP
cp $L/runs/444/mui/bootx64.efi.mui $L/runs/444/roots/uefi2023-mui/boot/x64/ja-JP/bootmgfw.efi.MUI
chmod 0444 $L/runs/444/roots/uefi2023-mui/boot/x64/ja-JP/bootmgfw.efi.MUI
```

- The control root, `uefi2023-mui-control`, has the same commands without the two that replace `boot/fonts`. So its fonts are the `tftp/2023` root's own, the `Fonts_EX` content, which `media.sh` renamed without `_EX` ([The two font sets](boot-fonts.md#the-two-font-sets)).
- The `bios-mui` root is `cp -al` of `tftp/2011`, `rm` and `cp` of `boot/bios.bcd` with `bios-locale-ja-JP.bcd`, `mkdir boot/ja-JP`, and `cp` of `bootmgr.exe.mui` to `boot/ja-JP/bootmgr.EXE.MUI`, each new file with `chmod 0444`.
- Each MUI file sits at the path and with the spelling that #346's runs requested ([Run 1](other-boot-fonts.md#run-1-locale-ja-jp) and [Run 2](other-boot-fonts.md#run-2-locale-ja-jp) of the other boot fonts page). `bootmgr.exe` asked under `\boot\ja-JP\`, not beside itself in `\boot\x64\`, so the `bios` root gets a new `boot/ja-JP` folder. The PXE prototype matches each part of a path with its exact spelling first and then ignoring case (`tools/pxe-prototype/tftp.py` lines 133 to 154). The runs requested the exact spelling.

Each of the three build files holds these lines in this order, and its last line is `ROOT-OK`:

```text
files=32 links=30 variants=2 not_a_link=0
...
same-tree-plus-mui
...
ROOT-OK
```

- `LINK <inode> <links> <path> = <source>` shows that a file has the inode of its source in the lab root. The 16 fonts link to `tftp/2011/boot/fonts`, or to `tftp/2023/boot/fonts` in the control. The other 14 files link to the base root.
- `VARIANT` marks the store and the MUI file. Each has one link, an inode that differs from its source's, and the expected SHA-256.
- `same-tree-plus-mui` means that the root lists the base root's paths plus exactly the MUI folder and the MUI file.
- Before the runs, the run script refused a root whose `LINK` lines no longer named the same inode, whose store or MUI file had another SHA-256, or whose store or MUI file had more than one link.

After the last run, `rm -r` removed the three roots at 19:49 UTC (`runs/444/host/roots-removed.txt`). It only unlinks. For each of the 59 inodes the roots linked, `runs/444/host/links-at-rm-before.txt` and `links-at-rm-after.txt` show that the link count fell by exactly the number of the roots' links to it. The build files stay on the lab host.

### Lab changes since #346

- The host runs kernel `7.0.0-44-generic` (`runs/444/host/env-before.txt`), booted at 18:40:52 UTC. #346's runs were on `7.0.0-43-generic` (`runs/346/host/env-before.txt`).
- The lab scripts are `main` at `ce47620`. #346's runs used `dbea61c`. `git diff --stat dbea61c ce47620 -- tools/lab tools/pxe-prototype` lists `tools/lab/lab.conf`, `tools/lab/network.sh`, and `tools/lab/vm.sh` (`host/env-before.txt`). `network.sh` gained a table that drops IPv4 packets that the host forwards between `br-lab` and another interface while the uplink is off ([#488](https://github.com/Tsukidy/deployarr/pull/488)), and `lab.conf` gained its name. The `vm.sh` change is a comment. The prototype did not change. The run script refused to start if `tools/lab` or `tools/pxe-prototype` differed from `ce47620`.
- The package versions and the firmware hashes are the same as #346's (`host/versions-before.txt` and `host/firmware-before.txt` against `runs/346/host/`).
- `baseline.sh`, #344's and unchanged, compared the host with the baseline taken on this boot, `runs/349/host/baseline-3-ce47620.txt`, before and after the runs. Both times it printed `BASELINE-SAME` (`host/baseline-before-compare.txt`, `host/baseline-after-compare.txt`).
- The lab check printed `RESULT PASS` on this boot, at 18:56 UTC, before these runs (`checks/lab-check-20261209T185633Z/summary.txt`). The lab manager's session ran it. These runs did not run it again.

## Versions

| Item | Version or SHA-256 |
| --- | --- |
| Kernel | `7.0.0-44-generic` |
| `qemu-system-x86` | 1:10.2.1+ds-1ubuntu3.3 |
| `ovmf` | 2025.11-3ubuntu7.3 |
| `seabios` | 1.17.0-1ubuntu1 |
| `ipxe-qemu` | 1.21.1+git-20250829.969ce2c55+dfsg-3ubuntu2 |
| `swtpm` | 0.10.1+ds-1ubuntu3 |
| `dnsmasq-base` | 2.92-1ubuntu0.5 |
| `tshark`, `wireshark-common` | 4.6.4-1 |
| `osslsigncode` | 2.13-1 |
| Python | 3.14.4 |
| OpenSSL | 3.5.5 |
| pefile, in the lab's venv, recorded after the runs | 2024.8.26 |

The package versions come from `runs/444/host/versions-before.txt`, which equals `versions-after.txt`. The kernel comes from `host/env-before.txt`. The pefile version was recorded after the runs, in `runs/444/mui/pefile-version.txt`. The firmware hashes are those of [Versions](other-boot-fonts.md#versions) of the other boot fonts page (`host/firmware-before.txt`, the same after the runs).

These are the files the runs served, from the `served` lines of each run's `requests.txt`. The boot managers' issuers and versions are in [Versions](other-boot-fonts.md#versions) of the other boot fonts page, for the same SHA-256.

| File | Served in | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `boot/x64/bootmgfw.efi`, from `tftp/2023` | Runs 1, 1c | 3087200 | `25d8869e3c79083ae62c698a9db9030748e3267bd53593357447f3f72761d1f2` |
| `boot/x64/pxeboot.n12` | Run 2 | 25238 | `9e34cbc08fc26902f351889b8c29c80b5f6ec99f1bb44dcf083ba2b988e37267` |
| `boot/x64/bootmgr.exe` | Run 2 | 814544 | `364c896a4fd4690949d1f7c386332f4f32541b01a05adfc13b7178258571a7ad` |
| `boot/x64/ja-JP/bootmgfw.efi.MUI` | Runs 1, 1c | 81416 | `f0a8c613427ccbd150a1ced4940b24d6d83376a5d5fcc5f3e261ff3df8279a8e` |
| `boot/ja-JP/bootmgr.EXE.MUI` | Run 2 | 81384 | `e85b3c38d2d2fb2bf30a8564a06494251c80306b2a0478167c1bc0ed452185fd` |
| `boot/fonts/jpn_boot.ttf`, `Fonts` | Runs 1, 2 | 1986860 | `53c61cda3b0d4140770a31bea530285944a601c3c9ea684a0968e10cda3ecaaa` |
| `boot/fonts/jpn_boot.ttf`, `Fonts_EX` | Run 1c | 1986884 | `10758d43f835fec585349dd32d4a7def1c012969f14d6340c0dd9256936b9be4` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts` | Runs 1, 2 | 50096 | `23872d2eba60bbb3bd2585e925c4b48769fb6bb0cfa7f4a6ba4e8f03bcaf2c35` |
| `boot/fonts/wgl4_boot.ttf`, `Fonts_EX` | Run 1c | 50120 | `74e2d0cead72021c944bc4a2941406ffa6def152818c5faec88472452ae42d00` |
| `boot/boot.sdi` | All three | 3170304 | `cd2c00ce027687ce4a8bdc967f26a8ab82f651c9becd703658ba282ec49702bd` |

`boot/x64/boot.wim`, 572691590 bytes, is a hard link to the lab root's file in every root (the build files), WinPE 10.0.26100.9457.

## The uefi2023 VM

Each `uefi2023` run had its own VM folder, `runs/444/<run>/uefi2023/`, with a copy of the Secure Boot template that the run script checked with `cmp` (`vmfolder.txt`). After each run, `virt-fw-vars --print` of the run's `vars.fd` showed `SecureBootEnable    : bool: ON` (`derived/secure-boot.txt`).

### Run 1, `uefi2023-mui`

- The VM started at 19:40:55.942 and the run stopped at 19:42:23.178, by the `loader+30` rule (`times.txt`).
- 36 requests. RRQ 22, `\boot\x64\ja-JP\bootmgfw.efi.MUI` with `tsize=0`, came after the 16 policy requests, as in #346, and ended `0 TFTP Aborted`. RRQ 23, with `tsize=0,blksize=1456`, completed: 81416 bytes in 56 blocks, at 19:41:03.175. Then the boot manager asked for itself again, as in #346.
- RRQs 28 and 29 probed `\boot\x64\boot.wim` and `\boot\boot.sdi`. RRQs 30 and 31 asked for `\boot\fonts\jpn_boot.ttf`, the second completing 1986860 bytes in 0.206 s. RRQs 32 and 33 asked for `\boot\fonts\wgl4_boot.ttf`, the second complete. Then came `boot.sdi`, `boot.wim`, which took 49.65 s, and `UnlockToken.pol` at 19:41:53.765.
- `rrq-diff-346.txt` against #346's run 1 holds only RRQ 23 and the two `jpn_boot.ttf` requests.
- The committed frame, `0012.png` at 19:41:05.709, shows `ファイルの読み込み中...`, the progress bar, and `IP: 10.41.0.1, File: \boot\x64\boot.wim`.
- The last screendump, `0088.png` at 19:42:23.172, shows `Administrator: X:\windows\system32\cmd.exe` at a prompt after `wpeinit` (`derived/winpe-read.txt`). WinPE started.
- `requests.txt` reads `CONTROL=needed`, because the run asked for a font other than `wgl4_boot.ttf`. So the control ran next.

### Run 1c, `uefi2023-mui-control`

- The VM started at 19:43:26.149, and the run stopped at 19:44:55.472, by `loader+30`.
- The same 36 requests as run 1 (`runs/444/compare/uefi2023-mui.txt`, `SAME-REQUESTS`). The MUI file completed at 19:43:33.584. The fonts were the `Fonts_EX` files, `jpn_boot.ttf` 1986884 bytes and `wgl4_boot.ttf` 50120 bytes.
- The committed frame, `0012.png` at 19:43:35.922, is the same file as run 1's committed frame. The last screendump, `0090.png`, shows the `cmd.exe` window after `wpeinit`. WinPE started.

## The bios VM

### Run 2, `bios-mui`

- The VM started at 19:46:14.390, and the run stopped at 19:48:26.932, by `loader+30`.
- 17 requests. After the store and `SecureBootPolicy.p7b`, RRQ 6 asked for `\boot\ja-JP\bootmgr.EXE.MUI` with `tsize=0` and ended `0 TFTP Aborted`. RRQ 7 completed it: 81384 bytes in 56 blocks, at 19:46:22.062. Then came `\hiberfil.sys`, File not found as in #346.
- RRQs 11 and 12 asked for `\boot\fonts\jpn_boot.ttf`, the second completing in 0.317 s. RRQs 13 and 14 asked for `\boot\fonts\wgl4_boot.ttf`, the second complete. `boot.wim` took 92.90 s, and `UnlockToken.pol` came at 19:47:56.131.
- `rrq-diff-346.txt` against #346's run 2 holds only RRQ 7 and the two `jpn_boot.ttf` requests.
- The committed frame, `0012.png` at 19:46:25.006, 1024x768, shows `ファイルの読み込み中...`, the bar, and `IP: 10.41.0.1, File: \boot\x64\boot.wim`.
- WinPE's DISCOVER and REQUEST carry option 60 `MSFT 5.0`. They are frames 48 and 50 of the committed capture, `ja-jp-boot-fonts-bios-mui.pcapng`, and of its `-dhcp.txt` decode (`derived/winpe-dhcp.txt`, `winpe_dhcp=2`). The last screendump, `0131.png` at 19:48:26.925, shows the `cmd.exe` window after `wpeinit`. WinPE started.
- `times.txt` reads `capture_discovers=2`. They are the PXE DISCOVER and WinPE's own, from the same MAC address.
- No `bios` control ran, as the ticket asks.

## Fonts and the control

| Run | `fonts_requested=` | `CONTROL=` |
| --- | --- | --- |
| 1, `uefi2023-mui` | `jpn_boot.ttf,wgl4_boot.ttf` | `needed` |
| 1c, `uefi2023-mui-control` | `jpn_boot.ttf,wgl4_boot.ttf` | `n/a` |
| 2, `bios-mui` | `jpn_boot.ttf,wgl4_boot.ttf` | `n/a` |

`compare.sh mui` compared run 1 with its control (`runs/444/compare/uefi2023-mui.txt`). The request sequences are the same (`SAME-REQUESTS`). The `loading-files` frames have the same three bands, each with the same SHA-256, and the script printed `text bands equal` and `SCREENS-MATCH`. So the 2023-signed `bootmgfw.efi` drew the same Japanese pixels with the `Fonts` and the `Fonts_EX` `jpn_boot.ttf`.

`fonts.sh` compared the two `jpn_boot.ttf` files table by table, as [The two font sets](boot-fonts.md#the-two-font-sets) does for `wgl4_boot.ttf` (`runs/444/fonts/jpn_boot.ttf.txt`). Both are TrueType fonts, `sfnt` version `0x00010000`, with 13 tables. Only two tables differ.

| Table | Bytes in `Fonts` | Bytes in `Fonts_EX` | Same bytes |
| --- | --- | --- | --- |
| `DSIG` | 9644 | 9668 | No |
| `head` | 54 | 54 | No. Only bytes 8 to 11 differ, which hold `checkSumAdjustment`. |
| `EBDT` | 1561794 | 1561794 | Yes |
| `EBLC` | 126056 | 126056 | Yes |
| `OS/2` | 96 | 96 | Yes |
| `cmap` | 36524 | 36524 | Yes |
| `glyf` | 68 | 68 | Yes |
| `hhea` | 36 | 36 | Yes |
| `hmtx` | 62952 | 62952 | Yes |
| `loca` | 31478 | 31478 | Yes |
| `maxp` | 32 | 32 | Yes |
| `name` | 489 | 489 | Yes |
| `post` | 157405 | 157405 | Yes |

- So the two files hold the same glyphs, bitmaps, and metrics, as the two `wgl4_boot.ttf` files do.
- Each `DSIG` table has version 1 and one signature in format 1. Its PKCS#7 block is 9613 bytes in `Fonts` and 9638 bytes in `Fonts_EX`.
- Both blocks name the same signer, `CN=Microsoft Windows`, issued by the Microsoft Windows Production PCA 2011, serial `0x3300000519DADDAA8BDC44B292000000000519`. It is not the signer serial of the two `wgl4_boot.ttf` files. Each block also holds the PCA 2011's certificate, serial 458207203049816025202696.

## Screens

The run script took a screendump about every second, one more at once when a new log line was an RRQ or a completed transfer for a font, a `.mui` file, or `UnlockToken`, and a last one before it stopped the VM. `frames.py select` picked the committed frames by the rules of [Screens](other-boot-fonts.md#screens) of the other boot fonts page. No run had a gap of 3 s or more after the store (`selected.txt`, `NONE hold`), and every run asked for `UnlockToken.pol`, so each has only a `loading-files` frame.

| Run | Frame | Screen |
| --- | --- | --- |
| 1, `uefi2023-mui`, `0012.png`, 19:41:05.709 | ![Run 1, uefi2023, Japanese Loading files screen](captures/ja-jp-boot-fonts-uefi2023-mui-loading-files.png) | `ファイルの読み込み中...` |
| 1c, `uefi2023-mui-control`, `0012.png`, 19:43:35.922 | ![Run 1c, uefi2023 with Fonts_EX, Japanese Loading files screen](captures/ja-jp-boot-fonts-uefi2023-mui-control-loading-files.png) | The same file as run 1's |
| 2, `bios-mui`, `0012.png`, 19:46:25.006 | ![Run 2, bios, Japanese Loading files screen](captures/ja-jp-boot-fonts-bios-mui-loading-files.png) | `ファイルの読み込み中...` |

Each committed frame holds only the `IHDR`, `IDAT`, and `IEND` chunks (`derived/pngcheck.txt`). `textrows.py compare` split each frame into bands and compared it with #346's committed frame of the same VM (`derived/compare-346.txt`):

| VM | Band | #346's rows and SHA-256 | This page's rows and SHA-256 |
| --- | --- | --- | --- |
| `uefi2023` | Status line | 604 to 622, `40b682901a387f280917a9109cc6d3b0e42a8cadd20a21e6a0196f2188e0cd2d`, `Loading files...` | 601 to 621, `3ec4af544d6d28e878c2913839110ddb970fac113a7cf2db08bca075ca8c2d0a`, Japanese |
| `uefi2023` | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 694 to 711, `88d6c3923558dc820564990c199d2ecafebf063b53c30ff910db4ab90bafaab4` | The same rows and SHA-256 |
| `bios` | Status line | 588 to 606, `e53a4f6bc48ff79ff36f2df576d92d481de189afdd317227f4c32ab5aaa7e7f5`, `Loading files...` | 585 to 605, `d6e2ead80681b4e0fb76e8f8cfd9f7738e27afcb891c0cee0f2d45507a7970f9`, Japanese |
| `bios` | `IP: 10.41.0.1, File: \boot\x64\boot.wim` | 678 to 695, `877567ccf626fd1340277f43f79807474a904a365313cdd66fb64b877ab0655f` | The same rows and SHA-256 |

- So of the text, only the status line changed. On each VM, the Japanese line starts 3 rows higher and ends 1 row higher than the English line, and starts 3 columns further right.
- On `bios` the progress bar's band also differs from #346's frame, and on `uefi2023` it is the same (`derived/compare-346.txt`). The bar shows how far the transfer had come when the frame was taken (inferred).
- The `IP:` line is the same as in #346, where the boot manager had loaded only `wgl4_boot.ttf`.

## Captures

| File | What it holds |
| --- | --- |
| [`ja-jp-boot-fonts-uefi2023-mui.pcapng`](captures/ja-jp-boot-fonts-uefi2023-mui.pcapng) | Run 1, reduced |
| [`ja-jp-boot-fonts-uefi2023-mui-control.pcapng`](captures/ja-jp-boot-fonts-uefi2023-mui-control.pcapng) | Run 1c, reduced |
| [`ja-jp-boot-fonts-bios-mui.pcapng`](captures/ja-jp-boot-fonts-bios-mui.pcapng) | Run 2, reduced |

Each capture has a `tshark -V` decode of its DHCP packets next to it, with `-dhcp.txt` in place of `.pcapng`. `dumpcap` captured with the filter `udp and udp[8:2] != 3`, which drops TFTP DATA packets and IP fragments. The committed files went through `tshark -r - -Y 'not tftp.opcode == 4' -w -`, which drops the TFTP ACKs. The full captures stay on the lab host as `captures/ja-jp-boot-fonts-<run>.pcapng`.

| Run | Full capture | Dropped TFTP ACKs | Committed copy |
| --- | --- | --- | --- |
| 1 | 399,721 packets, 31,982,596 bytes, SHA-256 `3492fda9d92f639291ecd251e1d4ef52473d7f91bfc94fb4f47001b663ec43c1` | 399,634 | 87 packets, 11,768 bytes, SHA-256 `6ddf3ba5db7f0383e0a82736792d19e14345116f948f52bdddd02669854e980b` |
| 1c | 399,721 packets, 31,982,596 bytes, SHA-256 `937100c4601b227e37979100442eef892393beb9d3250f3f670b4f0df33def17` | 399,634 | 87 packets, 11,768 bytes, SHA-256 `454938550f01b719155b30bec9aacda068b169a08835d99bd45e5266b69d5568` |
| 2 | 398,659 packets, 31,898,396 bytes, SHA-256 `1625d8bfa1a089c063a9121054e593c37585c03aea80f216e08ead12b2698e02` | 398,596 | 63 packets, 10,608 bytes, SHA-256 `d94a6f49cdb2e2d3e2beedc4791e7884e55249e6759bbc0c5ca2606c4d755aeb` |

The counts and hashes come from each run's `derived/capture-checks.txt`.

- The `dumpcap` logs report no dropped packets.
- The TFTP data check from the lab guide prints nothing for the full and the committed captures. The raw payload filter `udp.payload[0:2] == 00:03` and the IPv6 fragment filter `ipv6.fragment or ipv6.fraghdr` also match no packet in any of them (`data_or_fragments=0 raw_data=0 ipv6_fragments=0`).
- Before the copy, `derive.sh` checked that no committed file's SHA-256 is in `tftp/manifest.txt`, #346's store list, `runs/444/mui/mui.sha256`, `runs/444/mui/downloads.txt`, or the root's build file (`derived/commit-checks.txt`).
- `plans/444/tools/copy.sh` copied the files into the repository. It ran the same checks again on each repository copy, made the decode again from it and compared, and printed `COPIED <run>` for each run (`derived/copy.txt`).

The raw evidence stays on the lab host in `runs/444/`: the prototype logs, every screendump, the clock stamps, the VM folders, the MUI files and their records, the root build files, and the host records.

## Commands

The scripts live on the lab host in `plans/444/tools/`, outside the repository. The plan the runs followed is `plans/444/plan.md`. The scripts are #346's, as [Commands](other-boot-fonts.md#commands) of the other boot fonts page lists them, with the changes below.

| File | SHA-256 | Change from #346's |
| --- | --- | --- |
| `run.sh` | `78865c4f5d9e34ddd1979dba0944311b84a9ebab4c6ed6ec9f43a3346e10d835` | Run names and paths; every run serves the `locale-ja-JP` store; a guard on the MUI file (one link, the SHA-256 in `mui.sha256`); the lab-wide lock of #347; the refusal when the lab scripts differ from `ce47620`; `mui_served=` in `times.txt` |
| `build_root.sh` | `e28f599fcf3bbfc9dfe71e895c8291039bd771b450f9e810c1afc4c5057976b3` | Adds the MUI folder and file and proves them ([The TFTP roots](#the-tftp-roots)) |
| `derive.sh` | `2b4e404783158c5edd841ae3972ae89e9c2d0e514abd37097c0b0af2e4e6c7eb` | Compares with #346's run of the same VM in place of #222's; adds the MUI and download hash lists |
| `host.sh` | `323cbfbc6a3b954658b12780be7e6f38283f13ecd25a57c8aeb8888eb328f8df` | Paths; records the lab script diff since `dbea61c` |
| `compare.sh` | `c3d54ca6d17fbd6678e62c477b40903c1676bdccc28002e51e601bb72cce9637` | Paths |
| `fonts.sh` | `13049e2556a0707769fa4da245a14140ec5ba520916edd57dc6c7b42746763dc` | Paths |
| `copy.sh` | `bfbfeec589e7c4a0212552c8f6d5254f0060cf90be5e23bb2e450ce2a215bb3c` | Paths; the MUI and download hash lists |
| `rrq.py` | `ce72cf6e7aa6894d73da535026df0b9093e8bce3d9c59b4e3e132898dcae1b66` | None |
| `frames.py` | `ce1963c8540d36e9357d3eb329243e522d82efbd5e6fe5e5cae9c73e8f519227` | None |
| `fontcmp.py` | `4714638d15d75ffd8feb005b825bc8aec9c0fbbf428433eae0dc58217738e0f3` | None |
| `textrows.py` | `89e24a012b23d6c6841a1f0173dbd918cda6aad36063705b809580f64fd21e83` | None |
| `mon.py` | `08ab1ac9343e872cfc954601a0ecce02d934379f28b5ecb7946ed91587f81bbe` | None |
| `idle.sh` | `7a4e116dacabef47cd78ff52bf6d6ac719040128445be1803fef64866e86c160` | None |
| `baseline.sh` | `1018a6be328c802c72e9d139dbca35bd871aed2cd5f3273a497f922ac7d519d2` | None |
| `msi_table.py` | `d75a3bba710e5bdf6f38c1fe0946cc5eae0b080fe19304ee2a3e8fdd6d68a7a9` | New. Prints MSI tables from the streams that `7z` extracts. |
| `mui_rows.py` | `6c8d875b0863e3fd799e89bde09cca961daf04eec62c9b429dd423e1e9549d3d` | New. Lists one language's `File` rows with path and CAB. |
| `pe_mui.py` | `310ac0add04c1e557ffa06024c90244fdab28239b20e5b6d3b4a0cd666576872` | New. Prints a PE file's version and `MUI` resource. |
| `mui_facts.sh` | `8d672a2f9dafd914921fd718250c4861aa57ee9f8a6cc2f3a7fafdca81810a39` | New. Writes `versions.txt` and `signers.txt`. |

The hashes are in `plans/444/tools/tools.sha256`. Each run's `tools-check.txt` shows all 18 `OK`. `run.sh.diff`, `diff -u` of #346's `run.sh` and this one, has the SHA-256 `1729dad92572075975c0639a9ee9f0461fd4ee8b8585109bcdfb2473990cfdc8`.

These commands found and extracted the MUI files, from `downloads/444/` and `plans/444/`. `<key>` is a `File` key from [Source](#source):

```bash
D=~/deployarr-lab/downloads/444; P=~/deployarr-lab/plans/444
curl -fL --retry 4 -sS -o "$D/adkwinpesetup.exe" 'https://go.microsoft.com/fwlink/?linkid=2289981'
7z x -o"$D/burn" "$D/adkwinpesetup.exe"
python3 -I tools/re/winpe/winpe_dlls.py payloads "$D/burn/0" package_WindowsPEBootFilesDesktopEditions_x86_en_us
7z x -o"$D/msi-streams" "$D/boot-files.msi" '!File' '!Media' '!_Columns' '!_Tables' '!Directory' '!Component' '!_StringData' '!_StringPool'
for t in File Media Directory Component; do python3 -I -B $P/tools/msi_table.py "$D/msi-streams" $t > $P/tables-$t.idt; done
python3 -I -B $P/tools/mui_rows.py $P 1041
7z e -o"$HOME/deployarr-lab/runs/444/mui" "$D/<cab>" <key>
```

`curl` with the same options fetched the MSI, saved as `boot-files.msi`, and the two CABs from the URLs in [Source](#source). `sha1sum` and `sha256sum` checked each download. These commands then made each run, one at a time, in the order of the run numbers. The control root and run 1c came only after run 1's `CONTROL=needed`:

```bash
P=~/deployarr-lab/plans/444
bash $P/tools/build_root.sh <run>
bash $P/tools/run.sh <run>
bash $P/tools/derive.sh <run>
bash $P/tools/compare.sh mui
bash $P/tools/fonts.sh
bash $P/tools/copy.sh <run>
```

`run.sh` starts the prototype, the capture, and the VM as #346's does, with `--chain single`, `dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -a duration:600`, and `vm.sh` under `timeout`, each with the lock file descriptors closed (`run.sh` lines 445 to 482).

## What is inferred

- The boot managers drew the Japanese status line with `jpn_boot.ttf` (inferred). Each loaded `jpn_boot.ttf` before the frame, and its status line changed from #346's. The runs did not serve the MUI file without `jpn_boot.ttf`, so they do not show what a boot manager draws with the MUI file and no `jpn_boot.ttf`.
- The `IP:` line was drawn with `wgl4_boot.ttf` (inferred). Its pixels are the same as in #346's runs, in which `wgl4_boot.ttf` was the only font loaded.
- The boot managers took the Japanese text from the MUI file (inferred from the order of the requests and the screen). #346's runs, with the same stores and no MUI file, drew English text.
- How a boot manager pairs a MUI file with itself is not known. `bootmgr.exe` 10.0.26100.9444 used a MUI file of version 10.0.26100.9457 whose two `MUI` resource checksums match its own. So a version difference did not stop it. That it compares the checksums is inferred. No run served a MUI file whose checksums differ.
- The 2023-signed `bootmgfw.efi` used a MUI file signed through the PCA 2011 with Secure Boot on. Whether the boot manager checks a MUI file's signature at all is not known from these runs.
- On the `uefi2023` VM, the `UnlockToken.pol` request comes from the OS loader that the boot manager starts, as [What is inferred](single-stage-chain.md#what-is-inferred) of the single-stage page records. The last screendump shows that WinPE started.

## Not covered

- Other locales, such as `ko-KR`, `zh-CN`, and `zh-TW`, whose stores #346 built. The MSI's `File` table has `bootmgr.exe.mui` and `bootx64.efi.mui` rows for their languages, 1042, 2052, and 1028 (`plans/444/tables-File.idt`), but no run served them.
- A MUI file at another path or with another spelling, and a MUI file that does not match its boot manager, such as `bootmgr.efi.mui` beside `bootmgfw.efi`. The alt run did not happen ([The MUI files](#the-mui-files)).
- A `ja-JP` boot menu or error screen. #346's `menu-ja-JP` store was not served.
- A `Fonts_EX` control on `bios`, which the ticket does not ask for.
- The 2011-signed `bootmgfw.efi`, the two-stage chain, other builds of WinPE, and physical PCs.

## What changes in deployarr

- The one font folder still serves both boot managers with a `ja-JP` boot UI. With the `Fonts` set at `\boot\fonts`, the folder that [Boot chain](../../architecture/pxe.md#boot-chain) and [BCD](../../architecture/pxe.md#bcd) describe, both boot managers loaded `jpn_boot.ttf` and `wgl4_boot.ttf` from it and drew Japanese text. The 2023-signed `bootmgfw.efi` drew the same pixels with the `Fonts_EX` files.
- A boot root that serves the `ja-JP` boot locale needs a MUI file for each boot manager, at the paths these runs served: `\boot\x64\ja-JP\bootmgfw.efi.MUI` for `bootmgfw.efi` served as `\boot\x64\bootmgfw.efi`, and `\boot\ja-JP\bootmgr.EXE.MUI` for `bootmgr.exe`, under `\boot` and not beside it. That another locale uses the same paths with its own name is inferred. Without the file, both boot managers draw English text and still boot ([Result](other-boot-fonts.md#result) of the other boot fonts page).
- The design's store sets no boot locale, so its boot UI is English and needs no MUI file. If deployarr offers a boot locale, the importer must take the MUI files for it. The lab's roots, built from `boot.wim` of the `en-US` image, held no `ja-JP` MUI file ([Result](other-boot-fonts.md#result) of the other boot fonts page). The WinPE add-on 10.1.26100.9457 holds them. Its `bootx64.efi.mui` matches the served `bootmgfw.efi`, and its `bootmgr.exe.mui` is newer than the served `bootmgr.exe` ([Versions and signers](#versions-and-signers)).
- A `ja-JP` boot UI adds a second font transfer before `boot.wim`. `jpn_boot.ttf` is 1,986,860 bytes, and its transfer took 0.21 s on `uefi2023` and 0.32 s on `bios` in the lab.
- A separate pull request can add these results to [Boot chain](../../architecture/pxe.md#boot-chain).

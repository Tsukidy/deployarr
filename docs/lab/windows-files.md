# Get the Windows files

This page says how to get the Windows 11, Windows 10, and Windows Server images and the virtio drivers, and how to build the TFTP folders. It is step 6 of [Set up the PXE lab](setup.md).

The experiments serve Microsoft's boot programs and WinPE, and the repository never holds them.

## The Windows 11 ISO and the TFTP folders

1. Download the Windows 11 ISO from Microsoft's [download page](https://www.microsoft.com/software-download/windows11). A person opens the page in a browser. Choose Windows 11 (multi-edition ISO for x64 devices), then English, not English International, then 64-bit Download. Either let the browser download the ISO, or copy the download link for the lab host to fetch. The PXE experiments use only the ISO's `sources\boot.wim`, which holds WinPE and the boot programs, and its `boot\boot.sdi`.

	An agent on the lab host does not try to get the ISO or its download link from Microsoft's page itself. Claude Code's auto mode blocks that as bot-check circumvention (#198). The agent fetches only a link that a person gives it.

2. Check the ISO. Its SHA-256 must match the English 64-bit line under Verify your download on the same page:

	```bash
	sha256sum ~/Downloads/<Windows ISO>.iso
	```

	Run this check before you build the TFTP folders in item 4. When an agent works on the lab host, the agent runs the check. The agent does not read the expected value from Microsoft's page. The person who gets the ISO copies the English 64-bit line and gives it to the agent. For the known ISO, `Windows11_Client_x64_en-us_26300_9457.iso`, the agent can compare against the SHA-256 in the table later in this section instead.

3. Download the BCD stores. In GitHub, open Actions, then the BCD workflow, and choose Run workflow on `main`. When the run finishes, download its `bcd-stores` artifact. The run from the pull request that added the stores also has one, until 2027-02-10: [run 43169481137](https://github.com/Tsukidy/deployarr/actions/runs/43169481137).
4. Build the TFTP folders. Use the paths of your two downloads:

	```bash
	tools/lab/media.sh ~/Downloads/<Windows ISO>.iso ~/Downloads/bcd-stores.zip
	```

The script exports index 1 of `sources\boot.wim`, which is WinPE, as a single-image `boot.wim`. It copies the boot programs from that image, `boot\boot.sdi` from the ISO, and the BCD stores from the zip. It writes two folders and a manifest:

| Folder | Boot managers | For |
| --- | --- | --- |
| `~/deployarr-lab/tftp/2011` | `bootmgfw.efi` and `wdsmgfw.efi`, signed by the Microsoft Windows Production PCA 2011 | #27 to #31 |
| `~/deployarr-lab/tftp/2023` | `bootmgfw_EX.efi` and `wdsmgfw_EX.efi`, renamed, signed by the Windows UEFI CA 2023 | #32 |

The last lines show the CA that issued each boot manager's signing certificate. The `_EX` copies come from `\Windows\Boot\EFI_EX` and `\Windows\Boot\PXE_EX` in the image. Their signers were first read with `osslsigncode` in the `winpe.wim` of the ADK WinPE add-on 10.1.26100.9457. The script says so if an ISO's `boot.wim` has no `_EX` copies.

A later download can have a different build and hash. The lab uses this ISO:

| Item | Value |
| --- | --- |
| File | `Windows11_Client_x64_en-us_26300_9457.iso`, 9,047,330,816 bytes |
| SHA-256 | `bd4307df32bc8af33b39ccecb1174aeb345386630f89a2b86c7a4e36b55ea650` |
| `sources\install.wim` | Build 26300.9457, 11 editions. Index 1 is Windows 11 Home and index 6 is Windows 11 Pro. |
| `sources\boot.wim` index 1 | Microsoft Windows PE (amd64), build 26100.9457. It has the `_EX` boot managers, and their signers match the table above. |

`media.sh` prints the WinPE name and build number. `manifest.txt` records the full WinPE build and the ISO's SHA-256.

Both folders have the same layout:

| Path | Holds |
| --- | --- |
| `boot/x64/bootmgfw.efi`, `wdsmgfw.efi`, `wdsnbp.com`, `pxeboot.n12`, `pxeboot.com`, `bootmgr.exe`, `abortpxe.com` | The boot programs |
| `boot/x64/boot.wim`, `boot/boot.sdi`, `boot/fonts/` | The paths that the BCD stores name |
| `boot/uefi.bcd`, `boot/bios.bcd` | The default stores, which the prototype serves unless told otherwise |
| `boot/uefi-nopath.bcd`, `boot/bios-nopath.bcd` | The stores with no loader `path`, for #29 |
| `boot/uefi-maxtftp.bcd`, `boot/bios-maxtftp.bcd` | The stores with a TFTP block size of 32768 and a window size of 32, for #30 |

## The Windows 10 and Windows Server images

The [M3 check](../roadmap.md#m3-bare-metal-deployment-from-boot-media) also deploys a Windows 10 image and a Windows Server image. [Test lab](../roadmap.md#test-lab) names them. The PXE experiments do not use them. As with the Windows 11 ISO, an agent on the lab host fetches only a link that a person gives it, and the repository never holds the images.

1. Download the Windows 10 ISO from Microsoft's [Windows 10 download page](https://www.microsoft.com/software-download/windows10ISO). A person opens the page in a browser. Choose Windows 10 (multi-edition ISO), then English, not English International, then the 64-bit download. Either let the browser download the ISO, or copy the download link for the lab host to fetch.
2. Check the Windows 10 ISO. Its SHA-256 must match the English 64-bit line under Verify your download on the same page:

	```bash
	sha256sum ~/Downloads/<Windows 10 ISO>.iso
	```

	The agent does not read the expected value from Microsoft's page. The person who gets the ISO copies the English 64-bit line and gives it to the agent.

3. Download the Windows Server 2025 evaluation ISO from Microsoft's [Evaluation Center](https://www.microsoft.com/en-us/evalcenter/download-windows-server-2025). A person opens the page in a browser. The page says "Register, then download and install." Choose the ISO download in English, 64-bit edition. Either let the browser download the ISO, or copy the download link for the lab host to fetch.
4. Check the Windows Server ISO. The Evaluation Center page gives no hash (checked on 2026-12-09), so compare its SHA-256 with the table below:

	```bash
	sha256sum ~/Downloads/<Windows Server ISO>.iso
	```

	A later download can have a different file name and hash. Then the table does not apply. Report the new file's name and SHA-256 with the result.

| Item | Windows 10 22H2 ISO | Windows Server 2025 ISO |
| --- | --- | --- |
| File | `Win10_22H2_English_x64v1.iso`, 6,140,975,104 bytes | `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso`, 6,014,152,704 bytes |
| SHA-256 | `a6f470ca6d331eb353b815c043e327a347f594f37ff525f17764738fe812852e` | `d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d` |
| `sources\install.wim` | Build 19041, service build 2965, 11 editions. Index 1 is Windows 10 Home, with the installation type `Client` and the edition ID `Core`. Index 6 is Windows 10 Pro, with the installation type `Client` and the edition ID `Professional`. | Build 26100, service build 1742, 4 editions. Index 2 is Windows Server 2025 Standard Evaluation with Desktop Experience, with the installation type `Server` and the edition ID `ServerStandardEval`. |

The Windows 10 SHA-256 comes from a download of the file at the link that a person copied from the Windows 10 download page on 2026-12-23, as step 1 says. It matched the English 64-bit line under Verify your download, which the same person copied that day. The link is signed and expires, so this page does not record it. The Windows 10 `install.wim` values come from the script in [Windows images](../../tools/re/README.md#windows-images), run with `--iso` on that link the same day. The XML gives build 19041 for Windows 10 22H2, as [Supported Windows releases](../architecture/supported-windows-releases.md#supported-windows-releases) explains.

The Windows Server SHA-256 comes from a download of the file that `https://go.microsoft.com/fwlink/?linkid=2293312` resolved to on 2026-12-09. The `install.wim` values come from the script in [Windows images](../../tools/re/README.md#windows-images), run the same day.

## The virtio drivers

The lab VMs have virtio disk and network devices. [Test lab](../roadmap.md#test-lab) says where their drivers come from. Until the [M6 check](../roadmap.md#m6-drivers), the M1 to M5 runs take them from the lab driver folder that the [M3 check](../roadmap.md#m3-bare-metal-deployment-from-boot-media) names. This section fills that folder. It also fills a folder of its own with the `Balloon` packages, for the virtio balloon device that `LAB_BALLOON=1` gives a UEFI VM ([`LAB_BALLOON`](vm-options.md#lab_balloon)). Only the M6 check uses them. The PXE experiments use neither folder.

The drivers come from the virtio-win project. Its [README](https://github.com/virtio-win/virtio-win-pkg-scripts/blob/master/README.md) links a stable ISO and says "The `stable` builds of virtio-win roughly correlate to what was shipped with the most recent Red Hat Enterprise Linux release." On 2026-12-10, the README's stable ISO link redirected to version 0.1.302, which the lab uses.

1. Download the ISO of that version from the project's archive:

	```bash
	curl -L -o ~/Downloads/virtio-win-0.1.302.iso https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/virtio-win-0.1.302.iso
	```

2. Check the ISO. The project publishes no hash for it. The `CHECKSUM` file in the same folder lists MD5 sums of the RPM files only (checked on 2026-12-10). So compare its SHA-256 with the table below:

	```bash
	sha256sum ~/Downloads/virtio-win-0.1.302.iso
	```

3. Copy the driver packages that the lab needs into the lab driver folder:

	```bash
	mkdir -p ~/deployarr-lab/drivers
	7z x -y -o"$HOME/deployarr-lab/drivers" ~/Downloads/virtio-win-0.1.302.iso 'viostor/w10/amd64/*' 'viostor/w11/amd64/*' 'viostor/2k25/amd64/*' 'NetKVM/w11/amd64/*' 'NetKVM/2k25/amd64/*' 'fwcfg/w11/amd64/*'
	```

	The [M6 check](../roadmap.md#m6-drivers) also needs the `Balloon` packages. Copy them into a folder of their own, so the lab driver folder keeps its contents and the M1 to M5 runs do not inject them:

	```bash
	mkdir -p ~/deployarr-lab/balloon
	7z x -y -o"$HOME/deployarr-lab/balloon" ~/Downloads/virtio-win-0.1.302.iso 'Balloon/w10/amd64/*' 'Balloon/w11/amd64/*' 'Balloon/2k25/amd64/*'
	```

4. List the certificates in each virtio-win package's catalog. For each catalog, the first `subject=` line ends in `CN=Microsoft Windows Hardware Compatibility Publisher`, and the second in `CN=Microsoft Windows Third Party Component CA 2014`, as OpenSSL 3.5.5 on the lab host prints them. OpenSSL 3.0.13 puts a space on each side of each `=`, as in `CN = Microsoft Windows Hardware Compatibility Publisher`. The command does not verify the signature. The SHA-256 in item 2 checks the files:

	```bash
	for cat in ~/deployarr-lab/drivers/{viostor,NetKVM,fwcfg}/*/amd64/*.cat ~/deployarr-lab/balloon/Balloon/*/amd64/*.cat; do echo "$cat"; openssl pkcs7 -inform DER -in "$cat" -print_certs -noout | grep subject=; done
	```

A later version can have a different hash. Then the table does not apply. Report the new file's name and SHA-256 with the result.

| Item | Value |
| --- | --- |
| File | `virtio-win-0.1.302.iso`, 877,373,440 bytes |
| SHA-256 | `303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d` |
| Driver version | Each INF below has `DriverVer = 07/22/2026,100.103.104.30200`. |

| Folder | INF class | Device | For |
| --- | --- | --- | --- |
| `viostor/w11/amd64` | SCSIAdapter | virtio disk | WinPE and Windows 11 |
| `viostor/w10/amd64` | SCSIAdapter | virtio disk | Windows 10 22H2 |
| `viostor/2k25/amd64` | SCSIAdapter | virtio disk | Windows Server 2025 |
| `NetKVM/w11/amd64` | Net | virtio-net | WinPE and Windows 11 on the UEFI VMs |
| `NetKVM/2k25/amd64` | Net | virtio-net | Windows Server 2025 on the UEFI VMs |
| `fwcfg/w11/amd64` | System | QEMU's `fw_cfg` device, `ACPI\QEMU0002` | Windows 11 |
| `Balloon/w11/amd64` | System | virtio balloon | Windows 11 on the UEFI VMs |
| `Balloon/w10/amd64` | System | virtio balloon | Windows 10 22H2 |
| `Balloon/2k25/amd64` | System | virtio balloon | Windows Server 2025 on the UEFI VMs |

The For column follows the folder names. For WinPE, the column is measured for WinPE 10.0.26100, where `drvload` loaded the `viostor` and `NetKVM` `w11` packages ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#result)). Microsoft's [Windows 11 release information](https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information) lists "Version 24H2 (OS build 26100)" (checked on 2026-12-10). The `w11` and `2k25` INFs list their devices under `NTamd64.10.0...16299`, so they apply from build 16299 on. The `w10` INF lists them under `NTamd64.10.0`. The INF values and the certificates were read from the files above on 2026-12-10, and those of `fwcfg/w11/amd64` and the `Balloon` folders on 2026-12-23. In 0.1.302, the `w11` and `2k25` folders of each driver hold byte-identical `.inf`, `.sys`, and `.cat` files ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#versions)). The `fwcfg/w11/amd64` row names only Windows 11, because the lab run of #807 tested it only there. Its class is System, which is outside the default WinPE driver set of [Injection and verification](../architecture/drivers.md#injection-and-verification), item 1. The `Balloon` folders are in `~/deployarr-lab/balloon`, and the other folders in the lab driver folder. `Balloon/w11/amd64` and `Balloon/2k25/amd64` hold byte-identical files too. Each `Balloon` INF lists the device as `PCI\VEN_1AF4&DEV_1002&SUBSYS_00051AF4&REV_00` and `PCI\VEN_1AF4&DEV_1045&SUBSYS_11001AF4&REV_01`, and installs only `balloon.sys`. Each `Balloon` folder also holds `blnsvr.exe`, which the INF does not install. The lab runs Windows 10 22H2 only on the `bios` VM ([M3](../roadmap.md#m3-bare-metal-deployment-from-boot-media)), and `LAB_BALLOON=1` refuses that VM, so no lab run uses `Balloon/w10/amd64` yet.

The README says "Windows 10+ drivers are signed with Microsoft attestation signature" and not with Microsoft's WHQL signature. Microsoft's [Driver signing offerings](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings#attestation-signed-drivers-for-testing-scenarios) says "Attestation signing only works on Windows 10 Desktop and later versions of Windows" (checked on 2026-12-10). The same page's [Windows Server signed drivers](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings#windows-server-signed-drivers) section says "Windows Server 2016 and greater only loads dashboard signed drivers that successfully pass the HLK tests" (checked on 2026-12-10). These statements are why the lab tested the packages in WinPE and in Windows Server 2025. The [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md) loaded `viostor/w11/amd64` in Windows Setup, with Secure Boot on (inferred from a read in the installed Windows, with the same firmware and keys). It installed `NetKVM/w11/amd64` in Windows 11 26300.9457, with Secure Boot on. The [lab run of #807](../research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md) installed `fwcfg/w11/amd64` there in the same way, with Secure Boot on, and it cleared the `fw_cfg` device's problem code. The [lab run of #821](https://github.com/Tsukidy/deployarr/issues/821) installed `Balloon/w11/amd64` there with `pnputil /add-driver`, with Secure Boot on. The balloon device started without a restart, and its `BALLOON` service ran. The lab test of [#631](https://github.com/Tsukidy/deployarr/issues/631) ran 0.1.302 on the `uefi` VM with Secure Boot on. `drvload` in base WinPE 10.0.26100 loaded `viostor/w11/amd64` and `NetKVM/w11/amd64`. Windows Server 2025 Setup loaded `viostor/2k25/amd64` through `DriverPaths`, and `pnputil` installed `NetKVM/2k25/amd64` in the installed Server. No package was refused ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#result), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#secure-boot)). The test does not show whether the packages are attestation-signed. Setup and the installed Server score their catalogs as WHQL ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#statements-in-the-virtio-drivers)).

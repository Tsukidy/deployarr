# Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference

This page records whether the Windows Server 2025 image that the lab deploys has inbox drivers for virtio devices. The source is Microsoft's English Windows Server 2025 evaluation ISO, `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso`, the file that [The Windows 10 and Windows Server images](../lab/windows-files.md#the-windows-10-and-windows-server-images) names. The lab gives its VMs a `virtio-blk-pci` disk, and its UEFI VMs a `virtio-net-pci` network device ([Test lab](../roadmap.md#test-lab)). The PCI hardware IDs of a virtio device, and its compatible IDs that name a vendor, start with `PCI\VEN_1AF4`. Its other compatible IDs name only the class code, as `PCI\CC_ccsspp` and `PCI\CC_ccss` ([Identifiers for PCI devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/identifiers-for-pci-devices#reporting-compatible-ids)). In QEMU 10.2.1, [`hw/virtio/virtio-blk-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-blk-pci.c#L78) gives the disk the class `PCI_CLASS_STORAGE_SCSI` at line 78, and [`hw/virtio/virtio-net-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-net-pci.c#L76) gives the network device the class `PCI_CLASS_NETWORK_ETHERNET` at line 76. [`include/hw/pci/pci_ids.h`](https://github.com/qemu/qemu/blob/v10.2.1/include/hw/pci/pci_ids.h#L20) defines them as `0x0100` at line 20 and `0x0200` at line 33. So the disk's class-code IDs start with `PCI\CC_0100`, and the network device's start with `PCI\CC_0200`. This page lists each INF file in the ISO's WinPE images and in the edition the lab deploys that names a `PCI\VEN_1AF4` ID or one of those class-code IDs.

## Sources

- The link is `https://go.microsoft.com/fwlink/?linkid=2293312`, the one that [Windows images](../../tools/re/README.md#windows-images) reads. On 2026-12-10 it resolved to `https://software-static.download.prss.microsoft.com/dbazure/888969d5-f34g-4e03-ac9d-1f9786c66749/26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso`.
- The file is 6,014,152,704 bytes, and its SHA-256 is `d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d`, the hash in [The Windows 10 and Windows Server images](../lab/windows-files.md#the-windows-10-and-windows-server-images). The hash covers the whole file. The server reported a last-modified date of 2024-09-19 and the `ETag` `"0x3F259E31901CA79C84D1A2FB6ADCE4D14A065FF1BC1B8838C60A7D1A9DBAC90E"`.
- The ISO's `sources/boot.wim` is 539,228,878 bytes, and its SHA-256 is `d048a5853ef0a6122d30c96f1be64be565ec959270751167ca34d60aa89a9fe4`.
- The ISO's `sources/install.wim` is 5,189,163,060 bytes, and its SHA-256 is `0f89dc388e23746dff8d41f6ab0d39a042111c7db0edf0230ccccf96e2854e6b`.
- 7-Zip 23.01 read the ISO and the WIM files, and took the INF files from them. Python 3.13.18 read the WIM's XML and searched the INF files.
- `tools/re/virtio-inf/reproduce.sh` repeats the download, the checks, and the search with its `server2025` source. See [Virtio INF search in `tools/re/README.md`](../../tools/re/README.md#virtio-inf-search). A second reader, written separately, decoded each file with `iconv` and searched it with `grep`. It found the same three control files in each image and no file that holds `1af4` in any case.

## Images

The search read three images. Each has `ARCH` 9 and version 10.0.26100 with `SPBUILD` 1742.

| WIM | Index | `NAME` | `EDITIONID` | `INSTALLATIONTYPE` |
| --- | --- | --- | --- | --- |
| `boot.wim` | 1 | `Microsoft Windows PE (amd64)` | `WindowsPE` | `WindowsPE` |
| `boot.wim` | 2 | `Microsoft Windows Setup (amd64)` | `WindowsPE` | `WindowsPE` |
| `install.wim` | 2 | `Windows Server 2025 SERVERSTANDARD` | `ServerStandardEval` | `Server` |

`install.wim` holds four images. Index 2 is the edition the lab deploys, Standard Evaluation with Desktop Experience ([Test lab](../roadmap.md#test-lab)). The search did not read index 1, `SERVERSTANDARDCORE`, index 3, `SERVERDATACENTERCORE`, or index 4, `SERVERDATACENTER`.

## Virtio IDs

| Image | INF files | In `Windows\INF` | In the driver store | Elsewhere | Deltas not read | Name `PCI\VEN_1AF4` |
| --- | --- | --- | --- | --- | --- | --- |
| `boot.wim` index 1 | 1,126 | 345 | 333 | 448 | 93 | none |
| `boot.wim` index 2 | 1,126 | 345 | 333 | 448 | 93 | none |
| `install.wim` index 2 | 2,372 | 701 | 685 | 986 | 201 | none |

- No INF file in the three images names a `PCI\VEN_1AF4` ID. None names `VEN_1AF4` with another bus prefix, or `SUBSYS_xxxx1AF4`. None names a class-code ID that starts with `PCI\CC_0100` or `PCI\CC_0200`. The class-code search reads such IDs, because each image has INF files that name the AHCI class `PCI\CC_010601`. So neither the ISO's WinPE nor the Standard edition with Desktop Experience has an inbox driver for the lab's virtio disk or network device.
- The driver store is `Windows\System32\DriverStore\FileRepository`. Most of the files elsewhere are under `Windows\WinSxS`.
- The deltas are files that end in `.inf` and hold a `PA30` or `PA31` delta, not INF text. Each lies in a subfolder named `r` under `Windows\WinSxS`. The search does not read them. The file name of each delta also names an INF file in the same image that the search read.
- The two `boot.wim` images hold the same INF files, byte for byte.
- As a control, the search found the e1000 ID `PCI\VEN_8086&DEV_100E` in three files in each image, the copies of `nete1g3e.inf` in `Windows\INF`, in the driver store, and under `Windows\WinSxS`. QEMU's `e1000` device, which the lab's BIOS VM has, reports that ID. In QEMU 10.2.1, [`hw/net/e1000.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1695) sets the vendor ID `PCI_VENDOR_ID_INTEL` at line 1695, and gives the `e1000` device `E1000_DEV_ID_82540EM` at [lines 1730 and 1731](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1730-L1731). [`hw/net/e1000x_regs.h`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000x_regs.h#L43) defines that as `0x100E` at line 43. The control shows that the search decoded the files.
- The search reads INF files only. A driver installed without an INF in the image would escape it. This page records no such driver.

## Related pages

The other images the lab uses are on [Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference](windows-11-24h2-consumer-esd-26100.4349.md), [Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference](windows-10-22h2-consumer-esd-19045.3803.md), and [Virtio drivers](winpe-10.1.26100.9457.md#virtio-drivers) in the ADK WinPE reference.

## What changes in deployarr

1. The virtio bullet in [Test lab](../roadmap.md#test-lab) says that Windows Server 2025 has no inbox drivers for the virtio devices it meets, as an inference, and that nobody has read the INF files. For Windows Server 2025, state it as measured instead. No INF file in `boot.wim` index 1 or 2, or in `install.wim` index 2, of the lab's ISO names a `PCI\VEN_1AF4` ID. Cite this page. The wording that covers all three releases belongs in the roadmap pull request that follows #615.
2. The Windows Server 2025 runs on the UEFI VM meet the virtio disk and the virtio network device in WinPE and in the installed OS. So those runs need both drivers, from the lab driver folder before M6 and from the driver library from M6 on, as the bullet says. This page confirms that need for the ISO's WinPE and for index 2. [The virtio drivers](../lab/windows-files.md#the-virtio-drivers) names the `viostor` and `NetKVM` packages that the runs take.

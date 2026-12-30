# Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference

This page records whether a Windows 10 22H2 image has inbox drivers for virtio devices. The source is the English x64 consumer ESD from Microsoft's Windows 10 Media Creation Tool catalog, `19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`. The lab gives its VMs a `virtio-blk-pci` disk, and its UEFI VMs a `virtio-net-pci` network device ([Test lab](../roadmap.md#test-lab)). The PCI hardware IDs of a virtio device, and its compatible IDs that name a vendor, start with `PCI\VEN_1AF4`. Its other compatible IDs name only the class code, as `PCI\CC_ccsspp` and `PCI\CC_ccss` ([Identifiers for PCI devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/identifiers-for-pci-devices#reporting-compatible-ids)). In QEMU 10.2.1, [`hw/virtio/virtio-blk-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-blk-pci.c#L78) gives the disk the class `PCI_CLASS_STORAGE_SCSI` at line 78, and [`hw/virtio/virtio-net-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-net-pci.c#L76) gives the network device the class `PCI_CLASS_NETWORK_ETHERNET` at line 76. [`include/hw/pci/pci_ids.h`](https://github.com/qemu/qemu/blob/v10.2.1/include/hw/pci/pci_ids.h#L20) defines them as `0x0100` at line 20 and `0x0200` at line 33. So the disk's class-code IDs start with `PCI\CC_0100`, and the network device's start with `PCI\CC_0200`. This page lists each INF file in the ESD's WinPE images, Home, and Pro that names a `PCI\VEN_1AF4` ID or one of those class-code IDs.

## The lab's image was not read

- The ESD stands in for the lab's Windows 10 22H2 ISO, which this page did not read. [Test lab](../roadmap.md#test-lab) names that ISO as the Windows 10 22H2 multi-edition x64 ISO from Microsoft's download page. The table under [The Windows 10 and Windows Server images](../lab/windows-files.md#the-windows-10-and-windows-server-images) records the lab's ISO as `Win10_22H2_English_x64v1.iso`, with its size and SHA-256. It records that the ISO's `sources\install.wim` gives build 19041 with service build 2965.
- The ESD's file name gives build 19045.3803, and its XML gives version 10.0.19041 with `SPBUILD` 3803. So the lab's ISO is an older service build than the ESD, 2965 against 3803.
- An agent fetches the lab's ISO only from a link that a person gives it ([6. Get the Windows files](../lab/windows-files.md#the-windows-11-iso-and-the-tftp-folders)). The owner chose this ESD as a same-release stand-in in the [Owner input comment on #615](https://github.com/Tsukidy/deployarr/issues/615#issuecomment-7578252119).
- Any claim about the lab's own Windows 10 ISO that rests on this page is inferred.

## Sources

- The catalog link is `https://go.microsoft.com/fwlink/?linkid=841361`, the one that [Windows images](../../tools/re/README.md#windows-images) reads. On 2026-12-10 it resolved to `https://download.microsoft.com/download/7/9/c/79cbc22a-0eea-4a0d-89c0-054a1b3aa8e0/products.cab`, whose SHA-256 was `7677dd6247c5768737b643911894374939aac5ae2dea158c272511fdd2ac52bf`.
- The catalog lists the ESD at `http://dl.delivery.mp.microsoft.com/filestreamingservice/files/f7d48c2e-eb2c-4f13-97e1-45a08c90bcfe/19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`, with a size of 4,164,077,935 bytes and the SHA-1 `e35f49be74010d22e1bf9d2f200e48f3f7fd0a66`. The download matched both.
- The file's SHA-256 is `0c8cc284d29d6b9bee19daa3fbb7bafd7536d98069c2cd0cc7055e2703eda7e9`. The hash covers the whole file. The server reported a last-modified date of 2023-12-07 and the `ETag` `"419JvnQBDSLhv50vIA5I8/f9CmY="`.
- 7-Zip 23.01 read the ESD and took the INF files from it. Python 3.13.18 read the ESD's XML and searched the INF files.
- `tools/re/virtio-inf/reproduce.sh` repeats the download, the checks, and the search with its `win10-22h2` source. See [Virtio INF search in `tools/re/README.md`](../../tools/re/README.md#virtio-inf-search). A second reader, written separately, decoded each file with `iconv` and searched it with `grep`. It found the same three control files in each image and no file that holds `1af4` in any case.

## Images

The ESD's XML describes ten images. The search read four. Each of the four has `ARCH` 9 and version 10.0.19041 with `SPBUILD` 3803.

| Index | `NAME` | `EDITIONID` | `INSTALLATIONTYPE` |
| --- | --- | --- | --- |
| 2 | `Microsoft Windows PE (x64)` | `WindowsPE` | `WindowsPE` |
| 3 | `Microsoft Windows Setup (x64)` | `WindowsPE` | `WindowsPE` |
| 4 | `Windows 10 Home` | `Core` | `Client` |
| 9 | `Windows 10 Pro` | `Professional` | `Client` |

- Images 2 and 3 hold what an ISO's `boot.wim` index 1 and 2 hold (inferred from their names, which match the Windows Server 2025 ISO's `boot.wim` on [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](windows-server-2025-eval-26100.1742.md#images), apart from `amd64` against `x64`).
- Image 1, `Windows Setup Media`, has no `WINDOWS` element. The search did not read it, nor images 5 to 8 and 10, which are Home N, Home Single Language, Education, Education N, and Pro N.

## Virtio IDs

| Index | INF files | In `Windows\INF` | In the driver store | Elsewhere | Deltas not read | Name `PCI\VEN_1AF4` |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | 1,073 | 322 | 309 | 442 | 103 | none |
| 3 | 1,073 | 322 | 309 | 442 | 103 | none |
| 4 | 2,325 | 674 | 660 | 991 | 237 | none |
| 9 | 2,332 | 677 | 663 | 992 | 237 | none |

- No INF file in the four images names a `PCI\VEN_1AF4` ID. None names `VEN_1AF4` with another bus prefix, or `SUBSYS_xxxx1AF4`. None names a class-code ID that starts with `PCI\CC_0100` or `PCI\CC_0200`. The class-code search reads such IDs, because each image has INF files that name the AHCI class `PCI\CC_010601`. So neither the ESD's WinPE nor its Home or Pro has an inbox driver for the lab's virtio disk or network device.
- The driver store is `Windows\System32\DriverStore\FileRepository`. Most of the files elsewhere are under `Windows\WinSxS`.
- The deltas are files that end in `.inf` and hold a `PA30` or `PA31` delta, not INF text. Each lies under `Windows\WinSxS`, in a subfolder named `f`, `r`, or `n`, or one named with 40 hexadecimal digits. The search does not read them. The file name of each delta also names an INF file in the same image that the search read.
- Images 2 and 3 hold the same INF files, byte for byte.
- As a control, the search found the e1000 ID `PCI\VEN_8086&DEV_100E` in three files in each image, the copies of `nete1g3e.inf` in `Windows\INF`, in the driver store, and under `Windows\WinSxS`. QEMU's `e1000` device, which the lab's BIOS VM has, reports that ID. In QEMU 10.2.1, [`hw/net/e1000.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1695) sets the vendor ID `PCI_VENDOR_ID_INTEL` at line 1695, and gives the `e1000` device `E1000_DEV_ID_82540EM` at [lines 1730 and 1731](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1730-L1731). [`hw/net/e1000x_regs.h`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000x_regs.h#L43) defines that as `0x100E` at line 43. The control shows that the search decoded the files.
- The search reads INF files only. A driver installed without an INF in the image would escape it. This page records no such driver.

## Related pages

The other images the lab uses are on [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](windows-server-2025-eval-26100.1742.md), [Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference](windows-11-24h2-consumer-esd-26100.4349.md), and [Virtio drivers](winpe-10.1.26100.9457.md#virtio-drivers) in the ADK WinPE reference.

## What changes in deployarr

1. The virtio bullet in [Test lab](../roadmap.md#test-lab) says that Windows 10 22H2 has no inbox drivers for the virtio devices it meets, as an inference that rests on general statements, and that nobody has read the INF files. For Windows 10 22H2, cite this page instead. No INF file in the WinPE, Setup, Home, or Pro image of the 22H2 ESD 19045.3803 names a `PCI\VEN_1AF4` ID. The claim about the lab's ISO stays inferred, because this page did not read the ISO and its service build differs from the ESD's, as [The lab's image was not read](#the-labs-image-was-not-read) says. The wording that covers all three releases belongs in the roadmap pull request that follows #615.
2. Record the file name, SHA-256, and build of the lab's Windows 10 ISO in the table under [The Windows 10 and Windows Server images](../lab/windows-files.md#the-windows-10-and-windows-server-images), as that page does for the Windows Server ISO. A later reader can then tell whether this stand-in matches the lab's build.

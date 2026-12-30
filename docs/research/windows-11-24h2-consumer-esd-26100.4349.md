# Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference

This page records whether a Windows 11 24H2 image has inbox drivers for virtio devices. The source is the English x64 consumer ESD from Microsoft's Windows 11 Media Creation Tool catalog, `26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`. The lab gives its VMs a `virtio-blk-pci` disk, and its UEFI VMs a `virtio-net-pci` network device ([Test lab](../roadmap.md#test-lab)). The PCI hardware IDs of a virtio device, and its compatible IDs that name a vendor, start with `PCI\VEN_1AF4`. Its other compatible IDs name only the class code, as `PCI\CC_ccsspp` and `PCI\CC_ccss` ([Identifiers for PCI devices](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/identifiers-for-pci-devices#reporting-compatible-ids)). In QEMU 10.2.1, [`hw/virtio/virtio-blk-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-blk-pci.c#L78) gives the disk the class `PCI_CLASS_STORAGE_SCSI` at line 78, and [`hw/virtio/virtio-net-pci.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/virtio/virtio-net-pci.c#L76) gives the network device the class `PCI_CLASS_NETWORK_ETHERNET` at line 76. [`include/hw/pci/pci_ids.h`](https://github.com/qemu/qemu/blob/v10.2.1/include/hw/pci/pci_ids.h#L20) defines them as `0x0100` at line 20 and `0x0200` at line 33. So the disk's class-code IDs start with `PCI\CC_0100`, and the network device's start with `PCI\CC_0200`. This page lists each INF file in the ESD's WinPE images, Home, and Pro that names a `PCI\VEN_1AF4` ID or one of those class-code IDs.

## The lab's image was not read

- The ESD stands in for the lab's Windows 11 ISO, `Windows11_Client_x64_en-us_26300_9457.iso`, which this page did not read. [6. Get the Windows files](../lab/windows-files.md#the-windows-11-iso-and-the-tftp-folders) gives that ISO's builds. Its `install.wim` is build 26300.9457, and index 1 of its `boot.wim` is build 26100.9457.
- The ESD's images are build 26100.4349. So the stand-in's WinPE is the same build, 26100, as the lab's WinPE, at an earlier service build, 4349 against 9457. Its Home and Pro are an earlier build than the lab's, 26100 against 26300.
- An agent fetches the lab's ISO only from a link that a person gives it ([6. Get the Windows files](../lab/windows-files.md#the-windows-11-iso-and-the-tftp-folders)). The owner chose this ESD as a same-release stand-in in the [Owner input comment on #615](https://github.com/Tsukidy/deployarr/issues/615#issuecomment-7578252119).
- Any claim about the lab's own Windows 11 ISO that rests on this page is inferred.

## Sources

- The catalog link is `https://go.microsoft.com/fwlink/?linkid=2156292`, the one that [Windows images](../../tools/re/README.md#windows-images) reads. On 2026-12-10 it resolved to `https://download.microsoft.com/download/8e0c23e7-ddc2-45c4-b7e1-85a808b408ee/Products-Win11-24H2-6B.cab`, whose SHA-256 was `ba2cf7e6024ebd4aed58b387b4ddf41cb18b87d32fa8b044884701ee2568c9ae`.
- The catalog lists the ESD at `http://dl.delivery.mp.microsoft.com/filestreamingservice/files/009d9a0d-8e1a-45ce-9540-21377534803e/26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`, with a size of 4,680,320,173 bytes and the SHA-1 `8ceab2838f8e90180ac7490e8752157fb05588cb`. The download matched both.
- The file's SHA-256 is `ca2d2e563b9700f7ba0569c9dc05321b81e1495c52da06861c3dc88ef9ce6eab`. The hash covers the whole file. The server reported a last-modified date of 2025-06-08 and the `ETag` `"jOqyg4+OkBgKx0kOh1IVf7BViMs="`.
- 7-Zip 23.01 read the ESD and took the INF files from it. Python 3.13.18 read the ESD's XML and searched the INF files.
- `tools/re/virtio-inf/reproduce.sh` repeats the download, the checks, and the search with its `win11-24h2` source. See [Virtio INF search in `tools/re/README.md`](../../tools/re/README.md#virtio-inf-search). A second reader, written separately, decoded each file with `iconv` and searched it with `grep`. It found the same three control files in each image and no file that holds `1af4` in any case.

## Images

The ESD's XML describes ten images. The search read four. Each of the four has `ARCH` 9 and version 10.0.26100 with `SPBUILD` 4349.

| Index | `NAME` | `EDITIONID` | `INSTALLATIONTYPE` |
| --- | --- | --- | --- |
| 2 | `Microsoft Windows PE (amd64)` | `WindowsPE` | `WindowsPE` |
| 3 | `Microsoft Windows Setup (amd64)` | `WindowsPE` | `WindowsPE` |
| 4 | `Windows 11 Home` | `Core` | `Client` |
| 9 | `Windows 11 Pro` | `Professional` | `Client` |

- Images 2 and 3 hold what an ISO's `boot.wim` index 1 and 2 hold (inferred from their names, which match the Windows Server 2025 ISO's `boot.wim` on [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](windows-server-2025-eval-26100.1742.md#images)).
- Image 1, `Windows Setup Media`, has no `WINDOWS` element. The search did not read it, nor images 5 to 8 and 10, which are Home N, Home Single Language, Education, Education N, and Pro N.

## Virtio IDs

| Index | INF files | In `Windows\INF` | In the driver store | Elsewhere | Deltas not read | Name `PCI\VEN_1AF4` |
| --- | --- | --- | --- | --- | --- | --- |
| 2 | 1,134 | 346 | 334 | 454 | 98 | none |
| 3 | 1,134 | 346 | 334 | 454 | 98 | none |
| 4 | 2,423 | 717 | 704 | 1,002 | 214 | none |
| 9 | 2,427 | 719 | 706 | 1,002 | 214 | none |

- No INF file in the four images names a `PCI\VEN_1AF4` ID. None names `VEN_1AF4` with another bus prefix, or `SUBSYS_xxxx1AF4`. None names a class-code ID that starts with `PCI\CC_0100` or `PCI\CC_0200`. The class-code search reads such IDs, because each image has INF files that name the AHCI class `PCI\CC_010601`. So neither the ESD's WinPE nor its Home or Pro has an inbox driver for the lab's virtio disk or network device.
- The driver store is `Windows\System32\DriverStore\FileRepository`. Most of the files elsewhere are under `Windows\WinSxS`.
- The deltas are files that end in `.inf` and hold a `PA30` or `PA31` delta, not INF text. Each lies in a subfolder named `r` under `Windows\WinSxS`. The search does not read them. The file name of each delta also names an INF file in the same image that the search read.
- Images 2 and 3 hold the same INF files, byte for byte.
- As a control, the search found the e1000 ID `PCI\VEN_8086&DEV_100E` in three files in each image, the copies of `nete1g3e.inf` in `Windows\INF`, in the driver store, and under `Windows\WinSxS`. QEMU's `e1000` device, which the lab's BIOS VM has, reports that ID. In QEMU 10.2.1, [`hw/net/e1000.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1695) sets the vendor ID `PCI_VENDOR_ID_INTEL` at line 1695, and gives the `e1000` device `E1000_DEV_ID_82540EM` at [lines 1730 and 1731](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000.c#L1730-L1731). [`hw/net/e1000x_regs.h`](https://github.com/qemu/qemu/blob/v10.2.1/hw/net/e1000x_regs.h#L43) defines that as `0x100E` at line 43. The control shows that the search decoded the files.
- The search reads INF files only. A driver installed without an INF in the image would escape it. This page records no such driver.

## Related pages

The other images the lab uses are on [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](windows-server-2025-eval-26100.1742.md), [Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference](windows-10-22h2-consumer-esd-19045.3803.md), and [Virtio drivers](winpe-10.1.26100.9457.md#virtio-drivers) in the ADK WinPE reference.

## What changes in deployarr

1. The virtio bullet in [Test lab](../roadmap.md#test-lab) says that Windows 11 has no inbox drivers for the virtio devices it meets, as an inference that rests on general statements, and that nobody has read the INF files. For Windows 11, cite this page instead. No INF file in the WinPE, Setup, Home, or Pro image of the 24H2 ESD 26100.4349 names a `PCI\VEN_1AF4` ID. The claim about the lab's ISO stays inferred, because its builds differ, as [The lab's image was not read](#the-labs-image-was-not-read) says. The wording that covers all three releases belongs in the roadmap pull request that follows #615.
2. [Single-stage chain](pxe-lab/single-stage-chain.md) infers that WinPE on the `uefi` VM has no adapter because it has no driver for the virtio-net card. This page supports that inference for build 26100 WinPE. It does not make it a measurement, because the lab's WinPE is service build 9457, not 4349. A later pull request can cite this page there.

# Supported Windows releases

The owner chose these sets and the import check ([Owner input on #512](https://github.com/Tsukidy/deployarr/issues/512#issuecomment-7519716624)).

- deployarr installs x64 Windows with version 10.0, in two groups:
  - Client editions of Windows 10 and Windows 11, from build 10240 up. Microsoft's [Windows release information](https://learn.microsoft.com/en-us/windows/release-health/release-information) lists Version 1507 (RTM), the first Windows 10 release, as OS build 10240.
  - Server editions of Windows Server 2016 and later, from build 14393 up. Microsoft's [Windows Server release information](https://learn.microsoft.com/en-us/windows/release-health/windows-server-release-info) lists Windows Server 2016 as OS build 14393.
- Every release in the installed set reports version 10.0. Microsoft's [Operating System Version](https://learn.microsoft.com/en-us/windows/win32/sysinfo/operating-system-version) page gives 10.0 for Windows 11, Windows 10, and Windows Server 2016, 2019, and 2022. It does not list Windows Server 2025. Windows Server release information lists Windows Server 2025 as OS build 26100, and [Windows 11 release information](https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information) gives the same build for Windows 11 version 24H2. That Windows Server 2025 reports 10.0 is inferred. Its image's XML gives version 10.0, as the table below shows.
- A WinPE base must be x64 WinPE 10.0, build 26100 or later. Such a base can come from the `winpe.wim` of ADK 10.1.26100.x or the `boot.wim` of a Windows 11 24H2 or later ISO. Any other image that passes the check below also qualifies, such as the `boot.wim` of the Windows Server 2025 evaluation ISO in the table below. The reason is that the base WinPE DLL list that the agent's import check reads comes from WinPE build 26100 ([WinPE 10.1.26100.9457 reference](../research/winpe-10.1.26100.9457.md#sources)), and the lab boots only build 26100 ([The Windows 11 ISO and the TFTP folders](../lab/windows-files.md#the-windows-11-iso-and-the-tftp-folders)). No build after 26100 was checked either.
- The server reads three values from each image's XML at import, as it reads the edition ID ([OS images](os-images.md#os-images)). They are `ARCH`, the `MAJOR`, `MINOR`, and `BUILD` elements under `VERSION`, and `INSTALLATIONTYPE`. `wimlib-imagex info` prints them as `Architecture`, `Major Version`, `Minor Version`, `Build`, and `Installation Type`, and shows an `ARCH` of 9 as `x86_64` (measured with wimlib 1.14.4). Microsoft's [`SYSTEM_INFO` page](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-system_info) gives 9 as `PROCESSOR_ARCHITECTURE_AMD64`.
- The images below give these values, measured on 2026-12-08:

  | Image | `INSTALLATIONTYPE` | `EDITIONID` | `ARCH` | Version |
  | --- | --- | --- | --- | --- |
  | ADK 10.1.26100.9457 `winpe.wim` | `WindowsPE` | `WindowsPE` | 9 | 10.0.26100 |
  | Windows 11 24H2 ESD 26100.4349, the WinPE and Setup images, 2 and 3 | `WindowsPE` | `WindowsPE` | 9 | 10.0.26100 |
  | Windows 11 24H2 ESD 26100.4349, every edition, such as Home, Education, and Pro | `Client` | `Core`, `Professional`, and others | 9 | 10.0.26100 |
  | Windows 10 22H2 ESD 19045.3803, the WinPE and Setup images, 2 and 3 | `WindowsPE` | `WindowsPE` | 9 | 10.0.19041 |
  | Windows 10 22H2 ESD 19045.3803, every edition, such as Home, Education, and Pro | `Client` | `Core`, `Professional`, and others | 9 | 10.0.19041 |
  | Windows Server 2016 evaluation ISO, `install.wim` | `Server Core` and `Server` | `ServerStandardEval` and `ServerDatacenterEval` | 9 | 10.0.14393 |
  | Windows Server 2025 evaluation ISO, `install.wim` | `Server Core` and `Server` | `ServerStandardEval` and `ServerDatacenterEval` | 9 | 10.0.26100 |
  | Windows Server 2025 evaluation ISO, `boot.wim` | `WindowsPE` | `WindowsPE` | 9 | 10.0.26100 |

  - wimlib 1.14.4 read the `winpe.wim` whose SHA-256 the [WinPE reference](../research/winpe-10.1.26100.9457.md#sources) gives. The other rows come from files on Microsoft's download servers. The ESDs are the files that the Media Creation Tool catalogs at `https://go.microsoft.com/fwlink/?linkid=841361` and `https://go.microsoft.com/fwlink/?linkid=2156292` list for `en-us` x64. The ISOs are the English evaluation ISOs at `https://go.microsoft.com/fwlink/p/?LinkID=2195174` and `https://go.microsoft.com/fwlink/?linkid=2293312`. A Python script read only each WIM's header and XML through HTTP range requests, and found each WIM inside an ISO with pycdlib 1.14.0. So no hash of a whole file was checked for these rows. [Windows images](../../tools/re/README.md#windows-images) gives a script that reruns this measurement and how to run it. A run on 2026-12-09 gave the same values.
  - The Windows Server 2016 row has a whole-file hash from a later download. [`tools/re/full-os/reproduce.sh`](../../tools/re/full-os/reproduce.sh) downloads the whole ISO from the same link and checks its SHA-256. The `install.wim` XML of that file gives the values in the row ([Windows Server 2016 evaluation ISO 14393 refresh reference](../research/windows-server-2016-eval-14393-refresh.md#images)). The file is the `14393_refresh` ISO, whose images carry updates up to OS build 14393.693, although the XML gives build 14393.
  - Every row has `SPLEVEL` 0 under `VERSION`.
  - The XML's build can be lower than the release's OS build. Windows release information lists Windows 10 22H2 as OS build 19045, and its ESD's XML gives 19041.
- The installation type decides which set an image is checked against. Each set also needs `ARCH` 9, `MAJOR` 10, and `MINOR` 0.
  - `Client` puts an edition in the installed set when its build is 10240 or later.
  - `Server` or `Server Core` puts an edition in the installed set when its build is 14393 or later.
  - `WindowsPE` puts an image in the WinPE set when its build is 26100 or later.
  - Any other installation type is in neither set.
- So a WinPE image imported as a WIM is not an installable edition, and an edition from an `install.wim` is not a WinPE base. The build alone cannot tell them apart, because Windows 11 24H2, Windows Server 2025, and WinPE 10.0.26100 share build 26100. Each WinPE image in the table also has the edition ID `WindowsPE`.
- An image whose XML lacks a value that the check needs counts as outside the set. So does an image in which a value that the check reads as a number is not a number. The refusal names the value that is missing or that the server cannot read.
- `ImageValues::classify` in `deployarr-core` applies these rules. It checks the installation type first. An image whose type is in neither set is refused for that type, even when it also lacks a number (design decision).
- The server checks an ISO's editions and its `boot.wim` apart. A Windows 10 ISO imports its editions, and the server refuses its `boot.wim` as a base ([Boot image](boot-image.md#boot-image)). That a Windows 10 ISO's `boot.wim` is older than build 26100 is inferred. Windows release information lists no Windows 10 build above 19045, and the WinPE images in the Windows 10 22H2 ESD have build 19041.

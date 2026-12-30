# Reproduce the research

This page is for every agent that downloads, unpacks, or decompiles a research source. Set `SCRATCH` to a directory outside the repository, and run the scripts from the repository root.

## Sources

| Item | Location | SHA-256 |
| --- | --- | --- |
| MDT 8450 installer (6.3.8450.1000) | `https://download.microsoft.com/download/0/7/b/07b3b260-f008-4b1c-8eaa-74bcc5c7d646/MicrosoftDeploymentToolkit_x64.msi` | `e73823db601b06e9c222ae816bbddd491ecb823a1f8cce0f73eec9de51c1690e` |
| MDT 8456 hotfix KB4564442 (`Microsoft.BDD.Utility.dll` only) | `https://download.microsoft.com/download/3/0/6/306AC1B2-59BE-43B8-8C65-E141EF287A5E/KB4564442/MDT_KB4564442.exe` | `cd0bc2ec616ba5f8ddd626d02747b19c90efa1ba159303f2ff41ae693ec10b3f` |
| MDT 8450 and 8456 scripts and templates | `Source/MDT.8450` and `Source/MDT.8456` in [keithga/DeployShared](https://github.com/keithga/DeployShared) | none, pinned to git commit `460f6f9f60e7ac43bedeb20e6ff17e1dbdd30310` |
| ConfigMgr 2509 installer (`ConfigMgr_2509.exe`) | `https://go.microsoft.com/fwlink/?linkid=2350307&clcid=0x409&culture=en-us&country=us` | `4cb0380e2b1c43f1e0b2da266beddd1b975dd72537f8d8113c702eadf1e6e313` |
| WinPE add-on for ADK 10.1.26100.9457 (`adkwinpesetup.exe`) | `https://go.microsoft.com/fwlink/?linkid=2289981` | `d4de67acc83de253ccc941dd0590808d83726bdd8ea768a374a7beaff7949d6a` |
| Windows 10 Enterprise 2015 LTSB evaluation ISO, English (`10240.16384.150709-1700.TH1_CLIENTENTERPRISE_S_EVAL_X64FRE_EN-US.ISO`) | `https://download.microsoft.com/download/6/2/4/624ECF83-38A6-4D64-8758-FABC099503DC/10240.16384.150709-1700.TH1_CLIENTENTERPRISE_S_EVAL_X64FRE_EN-US.ISO` | `94695bc18179d9f9111b36805111594b7537c965d45f72b319485e95d438f571` |
| Windows Server 2016 evaluation ISO, English (`Windows_Server_2016_Datacenter_EVAL_en-us_14393_refresh.ISO`) | `https://go.microsoft.com/fwlink/p/?LinkID=2195174` | `1ce702a578a3cb1ac3d14873980838590f06d5b7101c5daaccbac9d73f1fb50f` |

The research on `iswalnum` reads `msvcr120.dll` from the MDT 8450 installer ([MDT 8450 sources](../../docs/research/mdt-8450-binaries.md#sources)). The research on the `PROCESS` environment reads the `WinPE-Scripting` package from the WinPE add-on, as [The WinPE-Scripting package](#the-winpe-scripting-package) says. Neither is a new source.

Two other tables list more sources. [Windows images](#windows-images) gives the links that its script starts from, and [Virtio INF search](#virtio-inf-search) gives the Windows Server 2025 ISO and the Windows 10 22H2 and Windows 11 24H2 ESDs with their hashes.

The MDT 8456 installer is gone. Its download link returned HTTP 404 on 2026-11-11. The DeployShared copy of the 8450 scripts matches the 8450 installer's scripts file for file.

DeployShared has no file hash. The value in its row is a git commit ID, not a SHA-256. The MDT script and template citations come from that commit. On 2026-12-08, `git log --all -- Source/MDT.8450` and `git log --all -- Source/MDT.8456` each listed only that commit, dated 2019-01-28. [MDT 8456 sources](../../docs/research/mdt-8456.md#sources) gives the commands that check it out.

## Steps

1. Install the tools. On Ubuntu 24.04:

	```bash
	apt-get install -y msitools dotnet-sdk-8.0
	```

	```bash
	dotnet tool install -g ilspycmd --version 8.2.0.7535
	```

2. Extract the installer into a scratch directory:

	```bash
	msiextract -C "$SCRATCH/mdt8450" MicrosoftDeploymentToolkit_x64.msi
	```

3. Decompile a .NET assembly to C#. ilspycmd 8.2 targets .NET 6, so it needs `DOTNET_ROLL_FORWARD=Major` to run on .NET 8:

	```bash
	DOTNET_ROLL_FORWARD=Major ilspycmd -p -o "$SCRATCH/ilspy/Microsoft.BDD.PSSnapIn" "$SCRATCH/mdt8450/Microsoft Deployment Toolkit/Bin/Microsoft.BDD.PSSnapIn.dll"
	```

4. Export a native binary's functions to pseudocode with REA and Ghidra. The output folder must not exist yet:

	```bash
	rea decompile-all "$SCRATCH/mdt8450/Microsoft Deployment Toolkit/Templates/Distribution/Tools/x64/TsCore.dll" --output "$SCRATCH/decomp/TsCore" --provider ghidra --format json
	```

5. Search the exported pseudocode with `grep`. Ghidra writes string literals inline, so searching for a log message or a variable name finds the functions that use it.

## ConfigMgr 2509

`tools/re/configmgr-osd/reproduce.sh` downloads the installer, checks its SHA-256, and unpacks it and every MSI and CAB inside it. It then writes the MDT search results, an inventory of `OSD/bin/x64`, and a catalog of every step's executable and variables. It needs `7z` (`apt-get install -y 7zip`), `msiextract`, and a Python with `pefile`:

```bash
python3 -m venv "$SCRATCH/venv" && "$SCRATCH/venv/bin/pip" install pefile dnfile dncil
```

```bash
PYTHON="$SCRATCH/venv/bin/python" bash tools/re/configmgr-osd/reproduce.sh "$SCRATCH/configmgr"
```

For a later release, pass the new link and SHA-256 as the second and third arguments. `ildump.py` prints the CIL of console methods that load a matching string, which is how the default disk layouts were read. It needs `dnfile` and `dncil`.

## WinPE

`tools/re/winpe/reproduce.sh` downloads the WinPE add-on setup program and checks its SHA-256. It reads the setup program's manifest and downloads one MSI. The MSI's tables name the CAB that holds the x64 `winpe.wim`, and the script downloads that CAB. It checks the SHA-1 of the MSI and the CAB against the manifest. It needs bash 4.4 or later, `curl`, `7z`, `msiinfo` from msitools, `sha1sum`, `sha256sum`, and Python 3.10 or later with no extra packages:

```bash
bash tools/re/winpe/reproduce.sh "$SCRATCH/winpe"
```

It writes five files to `"$SCRATCH/winpe/out"`:

- `winpe-x64-dlls.txt`, the module and API set list
- `system32-dlls.txt`, the modules in the case the image stores them
- `apisets.tsv`, every API set and whether it resolves
- `upper-case-map.tsv`, the upper case map that `PathMatchSpecW` applies, which `case_map.py` writes from the image's `Windows/System32/l_intl.nls`
- `summary.txt`, the versions, sizes, hashes, and counts

Copy `"$SCRATCH/winpe/out/winpe-x64-dlls.txt"` to `docs/research/winpe-<version>-x64-dlls.txt`. Copy `"$SCRATCH/winpe/out/system32-dlls.txt"` to `docs/research/winpe-<version>-system32-dlls.txt`. Copy `"$SCRATCH/winpe/out/upper-case-map.tsv"` to `crates/deployarr-core/data/winpe-<version>-upper-case-map.tsv`. `Like` reads `crates/deployarr-core/data/winpe-10.1.26100.9457-upper-case-map.tsv` (see [Conditions](../../docs/architecture/task-sequence-engine.md#conditions)).

`case_map.py` applies the short path of `LCMapStringEx` that [PathMatchSpecW letter case](../../docs/research/winpe-10.1.26100.9457.md#pathmatchspecw-letter-case) records to every unit from U+0000 to U+FFFF. It writes a header line and one line for each unit that changes, as four hex digits for the unit and four for its upper case form. It stops with an error when an upper case form does not map to itself, when two units map to the same other unit, or when a surrogate unit changes. For the add-on in [Sources](#sources), `summary.txt` gives an `l_intl.nls` SHA-256 of `f8e9574c1c2ee28c669e903f5faf86ac24476f692076340b23881b4d0c82112b`, 973 changed units, and a map SHA-256 of `6a35edba840da0180a4f1c87c66263f3fc8fb64952a144c117278540024f1651`. To rebuild only the map from an `l_intl.nls` you already have:

```bash
python3 -I tools/re/winpe/case_map.py "$SCRATCH/winpe/wim/files/Windows/System32/l_intl.nls" "$SCRATCH/winpe/out/upper-case-map.tsv"
```

For a later add-on, pass the new link and SHA-256 as the second and third arguments. Then write a new research page for it, and point the import check at the new list. To have `Like` read the new map, change the `include_str!` path in `crates/deployarr-core/src/evaluate/upper_case.rs` and the file name in [Conditions](../../docs/architecture/task-sequence-engine.md#conditions).

### The WinPE-Scripting package

`reproduce.sh` fetches only `winpe.wim`. [Process environment names](../../docs/research/winpe-10.1.26100.9457.md#process-environment-names) also reads `wshom.ocx` from the x64 `WinPE-Scripting.cab` optional component of the same add-on. After `reproduce.sh` has run, these steps fetch it:

1. List the payloads of the package that holds the optional components. Each line gives a file, its size, its SHA-1, and its path below the setup program's folder:

	```bash
	python3 -I tools/re/winpe/winpe_dlls.py payloads "$SCRATCH/winpe/burn/0" package_WindowsPEOptionalPackagesDesktopEditions_x86_en_us
	```

2. Download the MSI from that list and check its SHA-1. Export its `File`, `Component`, `Directory`, and `Media` tables with `msiinfo export`. The `WinPE-Scripting.cab` row whose component installs under `Windows Preinstallation Environment\amd64\WinPE_OCs` has the key `fil38098938ce091840eaa341b03e695fe0` and sequence 970. The first `Media` row whose `LastSequence` is 970 or more names `9722214af0ab8aa9dffb6cfdafd937b7.cab`.
3. Download that CAB, check its SHA-1, and unpack the package and `wshom.ocx` from it:

	```bash
	base="$(dirname "$(cat "$SCRATCH/winpe/dl/setup-url.txt")")"
	curl -fL -o "$SCRATCH/winpe/dl/9722214af0ab8aa9dffb6cfdafd937b7.cab" "$base/Installers/9722214af0ab8aa9dffb6cfdafd937b7.cab"
	7z x -o"$SCRATCH/winpe/oc" "$SCRATCH/winpe/dl/9722214af0ab8aa9dffb6cfdafd937b7.cab" fil38098938ce091840eaa341b03e695fe0
	7z x -o"$SCRATCH/winpe/scripting" "$SCRATCH/winpe/oc/fil38098938ce091840eaa341b03e695fe0" '*/wshom.ocx'
	```

4. Unpack `ntdll.dll` and `locale.nls` from the WIM that `reproduce.sh` unpacked:

	```bash
	7z x -o"$SCRATCH/winpe/wim/files" "$SCRATCH/winpe/wim/054936166468ba70637f181a5626cfb8ec62b4af/filad61cf00c94775125d186add4ac43371" Windows/System32/ntdll.dll Windows/System32/locale.nls
	```

| File | Hash |
| --- | --- |
| `Windows PE Optional Packages (DesktopEditions)-x86_en-us.msi` | SHA-1 `0b5559f2461090c11953849d98fa85462ee3ce10` |
| `9722214af0ab8aa9dffb6cfdafd937b7.cab` | SHA-1 `f6d32f0081386aa9039c8ab4a9623f81b0686d63` |
| x64 `WinPE-Scripting.cab` | SHA-256 `0466e98cfcb76720ce65eda089c0d290f6c925406a01ffff03a2542ff04b5cdd` |
| `wshom.ocx` | SHA-256 `f37b3f8529909ce9f1d250267141de3145d9bf313e3ad4cd734dc0747087a08a` |
| `Windows/System32/ntdll.dll` | SHA-256 `473a02e37fd071620029c844ed3df71646b18208d8806e33e00ddd72e908534f` |
| `Windows/System32/locale.nls` | SHA-256 `7c21b2ac05e5c3d141c5c0d357e1c0b6cb372bbe30a1b27131f902f5b8dff1de` |

## Windows images

`tools/re/windows-images/image_xml.py` measures the image values in the table under [Supported Windows releases](../../docs/architecture/supported-windows-releases.md#supported-windows-releases). The ADK `winpe.wim` row is the exception, and the [WinPE](#winpe) steps cover it. The script starts from these links:

| Item | Link |
| --- | --- |
| Windows 10 22H2 Media Creation Tool catalog | `https://go.microsoft.com/fwlink/?linkid=841361` |
| Windows 11 24H2 Media Creation Tool catalog | `https://go.microsoft.com/fwlink/?linkid=2156292` |
| Windows Server 2016 evaluation ISO, English | `https://go.microsoft.com/fwlink/p/?LinkID=2195174` |
| Windows Server 2025 evaluation ISO, English | `https://go.microsoft.com/fwlink/?linkid=2293312` |

The script downloads each catalog CAB to the folder you pass and unpacks it there with `7z`. It reads every `en-us` x64 ESD that the catalog lists. Each catalog lists two, a `CLIENTCONSUMER_RET` ESD and a `CLIENTBUSINESS_VOL` ESD. It requests each ESD at the `http://` URL that the catalog gives. It reads `sources/install.wim` and `sources/boot.wim` in each ISO. It finds them through the ISO's UDF file system with pycdlib, and maps each file's extents to offsets in the ISO. From each ESD and WIM, it requests only the 256 KiB blocks that hold the 208-byte header and the XML data, through HTTP range requests. For an ISO, it also requests the blocks that hold the UDF structures pycdlib reads and the file entry of each WIM. It writes nothing outside the folder you pass.

It needs Python 3.10 or later, pycdlib 1.14.0, and `7z` (`apt-get install -y 7zip`):

```bash
python3 -m venv "$SCRATCH/venv" && "$SCRATCH/venv/bin/pip" install pycdlib==1.14.0
```

```bash
"$SCRATCH/venv/bin/python" -I tools/re/windows-images/image_xml.py "$SCRATCH/windows-images"
```

To read one ISO that is not in those lists, pass its link with `--iso`. The script then reads only that ISO's `sources/install.wim` and `sources/boot.wim`, and skips the links above. [The Windows 10 and Windows Server images](../../docs/lab/windows-files.md#the-windows-10-and-windows-server-images) uses it for the lab's Windows 10 ISO, with the download link that a person copies from Microsoft's Windows 10 download page:

```bash
"$SCRATCH/venv/bin/python" -I tools/re/windows-images/image_xml.py "$SCRATCH/windows-images" --iso '<download link>'
```

Quote the link, because it holds `&` characters. The script prints the link, and the link is signed, so leave its query string out of any doc or pull request.

It prints the date and the Python and pycdlib versions. Then, for each file, it prints:

- the link, the URL that the link resolved to, the size, and the `ETag` and `Last-Modified` headers
- for an ESD, the size and SHA-1 that the catalog gives. The script stops when the server's size differs from the catalog's.
- for each image, the index, `INSTALLATIONTYPE`, `EDITIONID`, `ARCH`, the version from `MAJOR`, `MINOR`, and `BUILD`, `SPBUILD`, `SPLEVEL`, and `NAME`. It prints `-` for a value that the XML lacks.

The script checks no hash of a whole file. To tell when Microsoft changed a file, compare the URL, size, `ETag`, and catalog SHA-1 with an earlier run. A run on 2026-12-09, with Python 3.13.18, pycdlib 1.14.0, and 7-Zip 23.01, resolved the links to these files:

| Link | File | Size in bytes | SHA-1 from the catalog |
| --- | --- | --- | --- |
| `linkid=841361` | `19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd` | 4164077935 | `e35f49be74010d22e1bf9d2f200e48f3f7fd0a66` |
| `linkid=841361` | `19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTBUSINESS_VOL_x64FRE_en-us.esd` | 4042148073 | `f25b51b55657c2117f9df01d4c7f76d17061a401` |
| `linkid=2156292` | `26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd` | 4680320173 | `8ceab2838f8e90180ac7490e8752157fb05588cb` |
| `linkid=2156292` | `26100.4349.250607-1500.ge_release_svc_refresh_CLIENTBUSINESS_VOL_x64FRE_en-us.esd` | 4612287490 | `e64ace7b54ecbb73c7c1bfad165a50e1776da30b` |
| `LinkID=2195174` | `Windows_Server_2016_Datacenter_EVAL_en-us_14393_refresh.ISO` | 6972221440 | none |
| `linkid=2293312` | `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso` | 6014152704 | none |

Its values matched the table. Image 1 of each ESD, `Windows Setup Media`, has no `WINDOWS` element, so the script prints `-` for its values. The script also prints the Windows Server 2016 `boot.wim`, which the table leaves out. It gave `WindowsPE`, `WindowsPE`, 9, and 10.0.14393 for both of its images.

## Full OS

`tools/re/full-os/reproduce.sh` rebuilds the full-OS module lists for the oldest releases in [Supported Windows releases](../../docs/architecture/supported-windows-releases.md#supported-windows-releases). Pass `10240`, `14393`, or both. With no release, it does both:

| Release | ISO | Research page |
| --- | --- | --- |
| `10240` | Windows 10 Enterprise 2015 LTSB evaluation, English | [Windows 10 Enterprise 2015 LTSB evaluation ISO 10240.16384 reference](../../docs/research/windows-10-ltsb-2015-eval-10240.16384.md) |
| `14393` | Windows Server 2016 evaluation, English | [Windows Server 2016 evaluation ISO 14393 refresh reference](../../docs/research/windows-server-2016-eval-14393-refresh.md) |

For each release, the script downloads the whole ISO to `"$SCRATCH/full-os/dl"` and checks its size and SHA-256 against the values in the script. The hash covers the whole file, unlike the range requests of [Windows images](#windows-images). An ISO already there with the right hash is not downloaded again. The script unpacks `sources/install.wim` with `7z`, lists the WIM, and unpacks each image's `Windows/System32/apisetschema.dll`. It reads the image values from the XML data that the WIM header points to, because `7z` does not print that XML for a WIM with more than one image. It needs bash 4.4 or later, `curl`, `7z`, `sha256sum`, and Python 3.10 or later with no extra packages. It reuses the schema parser in `tools/re/winpe/winpe_dlls.py`. A run of both releases took 19 GB in its work folder:

```bash
bash tools/re/full-os/reproduce.sh "$SCRATCH/full-os"
```

It writes four files for each release to `"$SCRATCH/full-os/out"`, each named after the research page:

- `<page>-x64-dlls.txt`, the module and API set names that every image in the WIM has
- `<page>-apisets.tsv`, every API set of each image and whether it resolves there
- `<page>-image-differences.tsv`, the names that only some images have
- `<page>-summary.txt`, the link, the URL it resolved to, the sizes, hashes, `ETag`, and `Last-Modified` header, each image's values from the XML, and the counts

Copy each `<page>-x64-dlls.txt` to `docs/research/`. For each image N, the summary's `image_N_apiset_hashed_length_ends_at_last_hyphen` and `image_N_apiset_hash_values_of_hashed_name` counts tell whether the cut at the last hyphen holds for its schema. If they are lower than `image_N_apiset_entry_count`, the import check needs another rule for that list. Record that on the research page. `tools/test_full_os_dlls.py` tests the helper `full_os_dlls.py`, and CI runs it with the other tool tests.

## Virtio INF search

`tools/re/virtio-inf/reproduce.sh` searches the INF files of Windows images for virtio device IDs. A virtio device's hardware IDs, and its compatible IDs that name a vendor, start with `PCI\VEN_1AF4`. Its class-code compatible IDs start with `PCI\CC_0100` for the lab's `virtio-blk-pci` disk and `PCI\CC_0200` for its `virtio-net-pci` network device, as the research pages cite. Pass the sources to read. With no source, it reads all four, one at a time:

| Source | File | Check | Images read | Research page |
| --- | --- | --- | --- | --- |
| `server2025` | `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso` from `https://go.microsoft.com/fwlink/?linkid=2293312` | 6,014,152,704 bytes, SHA-256 `d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d` | `sources/boot.wim` index 1 and 2, `sources/install.wim` index 2 | [Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](../../docs/research/windows-server-2025-eval-26100.1742.md) |
| `win11-24h2` | The `CLIENTCONSUMER_RET` en-us x64 ESD in the catalog at `https://go.microsoft.com/fwlink/?linkid=2156292` | The file name `26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`, the size and SHA-1 that the catalog gives, and SHA-256 `ca2d2e563b9700f7ba0569c9dc05321b81e1495c52da06861c3dc88ef9ce6eab` | Each `WindowsPE` image, Home, and Pro | [Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference](../../docs/research/windows-11-24h2-consumer-esd-26100.4349.md) |
| `win10-22h2` | The `CLIENTCONSUMER_RET` en-us x64 ESD in the catalog at `https://go.microsoft.com/fwlink/?linkid=841361` | The file name `19045.3803.231204-0204.22h2_release_svc_refresh_CLIENTCONSUMER_RET_x64FRE_en-us.esd`, the size and SHA-1 that the catalog gives, and SHA-256 `0c8cc284d29d6b9bee19daa3fbb7bafd7536d98069c2cd0cc7055e2703eda7e9` | Each `WindowsPE` image, Home, and Pro | [Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference](../../docs/research/windows-10-22h2-consumer-esd-19045.3803.md) |
| `winpe` | The ADK WinPE add-on's x64 `winpe.wim`, through `tools/re/winpe/reproduce.sh` | SHA-256 `fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197` | Index 1 | [Virtio drivers](../../docs/research/winpe-10.1.26100.9457.md#virtio-drivers) in the WinPE reference |

The ESD sources stop when the catalog lists another file than the one the page measured. The script picks images by the `EDITIONID` and `INSTALLATIONTYPE` in each WIM's XML, and stops when a choice matches no image. Home is `Core` and Pro is `Professional`, both with installation type `Client`. For each image, it lists the WIM with `7z`, unpacks every file that ends in `.inf`, wherever it is in the image, and reads each one. 7-Zip exits with code 0 when a name in its list is not in the archive. So the script stops when the unpacked folder lacks a listed `.inf` file or holds one that the list does not name. Its message names the WIM, the image index, the number of paths listed and of `.inf` files unpacked, and the first missing or extra path. A file with a UTF-16 or UTF-8 byte order mark is read in that encoding. A file without one is read as UTF-16 when zero bytes fill more than half of its odd bytes, and as 8-bit text otherwise. A file whose first four bytes, or the four after them, are `PA30` or `PA31` holds a delta, not INF text. The script counts deltas and does not read them. It also counts the deltas whose file name matches no INF file that it read in the same image. The search ignores letter case. It counts the INF files in `Windows\INF`, in `Windows\System32\DriverStore\FileRepository`, and elsewhere. It also looks for `VEN_1AF4` with any bus prefix, for `SUBSYS_xxxx1AF4`, and for class-code IDs that start with `PCI\CC_0100` or `PCI\CC_0200`, with or without a programming interface. It counts the INF files that name the e1000 ID `PCI\VEN_8086&DEV_100E` as a control. A control count above zero shows that the search decoded the files.

It needs bash 4.4 or later, `curl`, `7z`, `sha1sum`, `sha256sum`, and Python 3.10 or later with no extra packages. The `winpe` source also needs `msiinfo`, as [WinPE](#winpe) says. The ISO and the WIM files unpacked from it take about 12 GB at once. An ESD takes its own size, about 5 GB, because the script unpacks the INF files from it directly. The script deletes them when it finishes a source. Set `KEEP_DOWNLOADS=1` to keep them:

```bash
bash tools/re/virtio-inf/reproduce.sh "$SCRATCH/virtio-inf"
```

It writes two files for each source to `"$SCRATCH/virtio-inf/out"`, each named after the research page:

- `<page>-virtio.tsv`, each INF that names a `PCI\VEN_1AF4` ID or one of those class-code IDs, with the IDs, and each line of another INF that only the wider search matches
- `<page>-summary.txt`, the link, the URL it resolved to, the size, the SHA-256, the `ETag` and `Last-Modified` headers, each image's values from the XML, and the counts for each image read

A run of all four sources on 2026-12-10 took 10 minutes and 26 seconds. It leaves the INF files in `"$SCRATCH/virtio-inf/inf/<page>"`, one folder for each image. The `.tsv` file holds a header line and nothing else when no INF matches. `tools/test_virtio_inf.py` tests the helper `virtio_inf.py`, and CI runs it with the other tool tests.

## Pitfalls

- Each `rea` command that uses Ghidra analyzes the binary from scratch, even with `--snapshot`. One query took about 45 to 60 seconds on `TsManager.exe`, and a full export of `TsCore.dll` took about 8 minutes. Export each binary once with `decompile-all`, then search the files.
- `rea decompile-all --resume` works only on a folder that already holds `decompile-journal.jsonl` from an earlier run.
- ILSpy cannot open native executables such as `BDDRun.exe`, `Microsoft.BDD.PnpEnum.exe`, `Microsoft.BDD.WDSEnum.exe`, and `OSDSetupWizard.exe`. Use Ghidra for those.
- The task sequence engine (`TsCore.dll`, `TsManager.exe`, `TsmBootstrap.exe`) is ConfigMgr code without symbols. Its strings include source file paths such as `tsexpreval.cpp`, which locate each subsystem.

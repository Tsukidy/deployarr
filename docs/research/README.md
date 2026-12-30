# Research index

This page lists every page under `docs/research/` with the question it answers. Find the page here, then read it by outline and section with `python3 tools/doc_section.py`. The Files column names the lists, evidence, and code that belong to the page.

To rebuild a page's findings, read [Reproduce the research](../../tools/re/README.md). It gives the sources and their hashes, the steps, and the pitfalls of the MDT, ConfigMgr, WinPE, Windows image, full-OS, and virtio INF research. Read it before you use `rea`, `ilspycmd`, or the other research tools.

## Rules for a research page

- Give each research source its own page under `docs/research/`, named after the source and its version, such as `mdt-8456.md`.
- Add the new page to this index, in the same pull request.
- Do not edit another source's page, except to change links or to fix a wrong or stale statement, with the evidence in the pull request. Link to it instead.
- End each page with the design changes the source suggests, and apply them to `docs/architecture/` in a separate pull request that follows the research page's pull request. This lets research from parallel branches merge without conflicts, and pull requests are squash-merged, so separate commits do not stay separate.

[Rules for changes](../../AGENTS.md#rules-for-changes) holds the rules on citations, Microsoft files, and content from analyzed software. They apply to every research page.

## MDT and ConfigMgr

| Page | What it answers | Files |
| --- | --- | --- |
| [`mdt-8456.md`](mdt-8456.md) | How do the scripts and templates of MDT 8456 implement each feature that deployarr reproduces, with citations? | None |
| [`mdt-8450-binaries.md`](mdt-8450-binaries.md) | What do MDT's compiled components do, from the 8450 installer: the task sequence engine, the helper tools, and the .NET code behind Deployment Workbench? | None |
| [`mdt-8450-configmgr-integration.md`](mdt-8450-configmgr-integration.md) | How does MDT 8450 add its own task sequence steps to ConfigMgr, and what breaks when the extension is gone? | None |
| [`configmgr-2509.md`](configmgr-2509.md) | What does ConfigMgr 2509 ship for OS deployment, how do its steps handle Windows 11, and how does its PXE responder boot WinPE without WDS? | [`tools/re/configmgr-osd/`](../../tools/re/README.md#configmgr-2509), the scripts that rebuild it from the installer |
| [`configmgr-2509-osd/README.md`](configmgr-2509-osd/README.md) | What do the generated ConfigMgr 2509 files hold, and how do you rebuild them? | [`task-sequence-steps.md`](configmgr-2509-osd/task-sequence-steps.md), the step catalog, and [`osd-x64-inventory.tsv`](configmgr-2509-osd/osd-x64-inventory.tsv), the binary inventory |

## WinPE and full-OS module lists

The agent's import check reads the three `-x64-dlls.txt` lists.

| Page | What it answers | Files |
| --- | --- | --- |
| [`winpe-10.1.26100.9457.md`](winpe-10.1.26100.9457.md) | Which DLLs and API sets does base WinPE x64 provide, and how does its `PathMatchSpecW` match? | [`winpe-10.1.26100.9457-x64-dlls.txt`](winpe-10.1.26100.9457-x64-dlls.txt), [`winpe-10.1.26100.9457-system32-dlls.txt`](winpe-10.1.26100.9457-system32-dlls.txt), and [`tools/re/winpe/`](../../tools/re/README.md#winpe), the script that rebuilds both from the ADK's WinPE add-on |
| [`windows-10-ltsb-2015-eval-10240.16384.md`](windows-10-ltsb-2015-eval-10240.16384.md) | Which DLLs and API sets does the full OS of Windows 10 build 10240 provide? | [`windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt`](windows-10-ltsb-2015-eval-10240.16384-x64-dlls.txt), and [`tools/re/full-os/`](../../tools/re/README.md#full-os), the scripts that rebuild it |
| [`windows-server-2016-eval-14393-refresh.md`](windows-server-2016-eval-14393-refresh.md) | Which DLLs and API sets does the full OS of Windows Server 2016 build 14393 provide? | [`windows-server-2016-eval-14393-refresh-x64-dlls.txt`](windows-server-2016-eval-14393-refresh-x64-dlls.txt), and [`tools/re/full-os/`](../../tools/re/README.md#full-os), the scripts that rebuild it |

## Virtio drivers

[`tools/re/virtio-inf/`](../../tools/re/README.md#virtio-inf-search) holds the scripts that rebuild the INF search on the first three pages and in [Virtio drivers](winpe-10.1.26100.9457.md#virtio-drivers) on the WinPE page. The other three pages record lab runs.

| Page | What it answers | Files |
| --- | --- | --- |
| [`windows-10-22h2-consumer-esd-19045.3803.md`](windows-10-22h2-consumer-esd-19045.3803.md) | Does a Windows 10 22H2 image have inbox drivers for virtio devices? | None |
| [`windows-11-24h2-consumer-esd-26100.4349.md`](windows-11-24h2-consumer-esd-26100.4349.md) | Does a Windows 11 24H2 image have inbox drivers for virtio devices? | None |
| [`windows-server-2025-eval-26100.1742.md`](windows-server-2025-eval-26100.1742.md) | Does the Windows Server 2025 image that the lab deploys have inbox drivers for virtio devices? | None |
| [`virtio-win-0.1.302.md`](virtio-win-0.1.302.md) | Do WinPE and Windows Server 2025 load the virtio disk and network drivers of virtio-win 0.1.302 with Secure Boot on? | [`virtio-win-0.1.302/`](virtio-win-0.1.302/), the evidence |
| [`windows-11-26300.9457-virtio-win-0.1.302-install.md`](windows-11-26300.9457-virtio-win-0.1.302-install.md) | What happens when Windows 11 Pro 26300.9457 is installed on the M1 VM with the virtio-win 0.1.302 drivers? | [`captures/`](captures/), the screens whose names start with the page's name |
| [`windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md`](windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md) | What happens when the `fwcfg` driver package is installed on QEMU's `fw_cfg` device in Windows 11? | [`windows-11-26300.9457-virtio-win-0.1.302-fwcfg/`](windows-11-26300.9457-virtio-win-0.1.302-fwcfg/), the evidence |

## Add-on systems

Each page ends with the design changes it suggests for deployarr's [add-ons](../architecture/add-ons.md).

| Page | What it answers | Files |
| --- | --- | --- |
| [`grafana-plugins-13.3.1.md`](grafana-plugins-13.3.1.md) | How does Grafana package, install, run, sign, and isolate plugins? | None |
| [`mattermost-plugins-12.1.0.md`](mattermost-plugins-12.1.0.md) | How does Mattermost Server package, install, run, version, and trust server plugins? | None |
| [`jellyfin-plugins-12.4.md`](jellyfin-plugins-12.4.md) | How does Jellyfin load plugins into its own process, and what has gone wrong with that design? | None |
| [`nextcloud-apps-35.0.3.md`](nextcloud-apps-35.0.3.md) | How does Nextcloud Server check, install, migrate, sign, and remove apps, and run External Apps as separate containers? | None |
| [`zed-extensions-1.28.1.md`](zed-extensions-1.28.1.md) | How does the Zed editor run extensions as WebAssembly components, and how does it version their API? | None |
| [`spin-4.3.0.md`](spin-4.3.0.md) | How does Spin give WebAssembly components outbound SQL and HTTP through interfaces that the host implements? | None |
| [`go-plugin-1.8.0.md`](go-plugin-1.8.0.md) | How does HashiCorp go-plugin run plugins as separate processes, and how does Terraform evolve its protocol on top? | None |
| [`tuf-1.0.37-minisign-0.12.md`](tuf-1.0.37-minisign-0.12.md) | How do TUF and minisign sign packages, rotate keys, and revoke trust, with and without a network? | None |
| [`wasmtime-50.0.1.md`](wasmtime-50.0.1.md) | Can an add-on's server program be one WebAssembly component that reaches an order database? | [`tools/addon-wasm-prototype/`](../../tools/addon-wasm-prototype/README.md) |
| [`addon-design-attacks-wasmtime-50.0.1.md`](addon-design-attacks-wasmtime-50.0.1.md) | Which attacks break the add-on design when they run as real code, and what does the design change for each? | [`tools/addon-design-attacks/`](../../tools/addon-design-attacks/README.md) |
| [`wasmtime-52.0.1.md`](wasmtime-52.0.1.md) | Does `wasmtime` hold the limits of the add-on runtime on Linux and on Windows? | [`tools/addon-runtime-spike/`](../../tools/addon-runtime-spike/README.md) |

## PXE lab

Each page records runs in the [PXE lab](../lab-setup.md) for one question. [PXE](../architecture/pxe.md) holds the design that the results feed. [`pxe-lab/captures/`](pxe-lab/captures/) holds each page's packet captures, DHCP decodes, and screens, in files whose names start with the page's name.

| Page | What it answers |
| --- | --- |
| [`single-stage-chain.md`](pxe-lab/single-stage-chain.md) | Does `bootmgfw.efi`, sent in the first proxyDHCP ACK with option 252, load the BCD that option 252 names? |
| [`two-stage-chain.md`](pxe-lab/two-stage-chain.md) | What do `wdsmgfw.efi` and `wdsnbp.com` send in their second request, and which files does the boot manager then request? |
| [`loader-without-path.md`](pxe-lab/loader-without-path.md) | Does WinPE boot from a BCD store whose RAM disk loader has no `path` element? |
| [`tftp-transfer-time.md`](pxe-lab/tftp-transfer-time.md) | How long does `boot.wim` take over TFTP for each block and window size? |
| [`offer-without-option-43.md`](pxe-lab/offer-without-option-43.md) | Do OVMF and SeaBIOS accept a proxyDHCP OFFER that carries no option 43? |
| [`uefi-ca-2023.md`](pxe-lab/uefi-ca-2023.md) | Do boot programs signed with the Windows UEFI CA 2023 boot on firmware that trusts only that certificate? |
| [`bootmgr-object-type.md`](pxe-lab/bootmgr-object-type.md) | Does the object type of `{bootmgr}` in a BCD store change PXE boot? |
| [`ipxe-option-97.md`](pxe-lab/ipxe-option-97.md) | Does the iPXE ROM of the SeaBIOS VM send option 97 on the default machine types of QEMU 10.2.1? |
| [`ipxe-option-97-resolute.md`](pxe-lab/ipxe-option-97-resolute.md) | Does it send option 97 on Ubuntu 26.04's own machine types? |
| [`boot-fonts.md`](pxe-lab/boot-fonts.md) | Does each boot manager boot with the other set of boot fonts at `\boot\fonts`? |
| [`no-boot-fonts.md`](pxe-lab/no-boot-fonts.md) | What does each boot manager do when `\boot\fonts` is empty? |
| [`no-fontpath.md`](pxe-lab/no-fontpath.md) | Where does each boot manager ask for its font when the BCD has no `fontpath` element, and what does it do with no `boot/fonts` folder? |
| [`other-boot-fonts.md`](pxe-lab/other-boot-fonts.md) | Which boot fonts does each boot manager request for a non-English boot locale, the boot menu, and an error screen? |
| [`ja-jp-boot-fonts.md`](pxe-lab/ja-jp-boot-fonts.md) | Which boot fonts load with the `ja-JP` boot locale and the boot manager's `ja-JP` MUI file? |
| [`standard-boot-menu.md`](pxe-lab/standard-boot-menu.md) | Which boot fonts load when the BCD asks for the standard boot menu? |
| [`ramdisk-menu-description.md`](pxe-lab/ramdisk-menu-description.md) | Which BCD object's description does the text boot menu show for a ramdisk entry? |
| [`ramdisk-second-entry.md`](pxe-lab/ramdisk-second-entry.md) | Does WinPE start from the second entry of a store whose two loaders each name their own ramdisk options? |
| [`error-screen-shutdown.md`](pxe-lab/error-screen-shutdown.md) | Does the boot error screen's 1-minute timer shut down the `uefi2023` VM? |
| [`bios-error-screen-shutdown.md`](pxe-lab/bios-error-screen-shutdown.md) | Does the 2011-signed `bootmgr.exe` on the `bios` VM end its error screen in the same way? |

## Milestone lab runs

| Page | What it answers | Files |
| --- | --- | --- |
| [`m1-check-windows-11-26300.9457.md`](m1-check-windows-11-26300.9457.md) | Did the agent pass the [M1 check](../roadmap.md#m1-engine-and-agent-in-a-running-windows) on the M1 VM? | [`captures/`](captures/), the screens and logs whose names start with `m1-check` |
| [`m2-check-windows-11-26300.9457.md`](m2-check-windows-11-26300.9457.md) | Did the server and the agent pass the first bullet of the [M2 check](../roadmap.md#m2-server-core)? | [`captures/`](captures/), the screens and logs whose names start with `m2-check` |

# Roadmap

This page lists the build order for deployarr. Each milestone ends in a check that someone can run and watch pass. A milestone starts only when the one before it passes its check, except where a milestone says otherwise. For the design behind each item, see [Architecture](architecture.md).

## Test lab

From milestone 1 on, every check that needs a PC or a VM runs in a lab that the scripts in [`tools/lab/`](../tools/lab/) drive, as [Set up the PXE lab](lab-setup.md) says. M-A's checks, and other checks that need only containers, run in CI. The lab is a separate network, so a mistake cannot erase a real PC.

- The lab host is a Linux machine with KVM. Hyper-V is not a lab host, for two reasons. The [M3 check](#m3-bare-metal-deployment-from-boot-media) needs a BIOS VM that finishes with Windows 11. Microsoft's page [Should I create a generation 1 or 2 virtual machine in Hyper-V?](https://learn.microsoft.com/en-us/windows-server/virtualization/hyper-v/plan/should-i-create-a-generation-1-or-2-virtual-machine-in-hyper-v) shows that a BIOS VM on Hyper-V is a generation 1 VM. The page marks Windows 11 as unsupported on generation 1. The [M6 check](#m6-drivers) needs virtio disk, network, and balloon devices. The page's device table lists no virtio device.
- UEFI test VMs use QEMU with OVMF firmware that has Secure Boot on and Microsoft's keys enrolled. Legacy BIOS test VMs use SeaBIOS.
- Every test VM runs with `-cpu host` under KVM, so the guest sees the lab host's processor. A VM started without `-cpu` runs QEMU's default model, `qemu64`, which lacks SSE4.1 and PrefetchW. In the triage of [#75](https://github.com/Tsukidy/deployarr/issues/75), on QEMU 8.2.2 from Ubuntu 24.04 under TCG, QMP `query-cpu-model-expansion` reported `sse4.1` and `3dnowprefetch` (PrefetchW) as false for `qemu64`. QEMU 10.2.1, the version the lab runs ([Versions](research/pxe-lab/single-stage-chain.md#versions)), still makes `qemu64` the default model ([`hw/i386/pc.c:1760`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc.c#L1760), [`target/i386/cpu.h:2643-2647`](https://github.com/qemu/qemu/blob/v10.2.1/target/i386/cpu.h#L2643-L2647)) and gives it neither feature ([`target/i386/cpu.c:3310-3329`](https://github.com/qemu/qemu/blob/v10.2.1/target/i386/cpu.c#L3310-L3329)), so the query should report the same (inferred, not run).
- The lab host's CPU must support SSE4.2 and POPCNT, as well as the six features in the next bullet. The Windows 11 notes on Microsoft's page [Supported Windows guest operating systems for Hyper-V on Windows, Windows Server, and Azure Local](https://learn.microsoft.com/en-us/windows-server/virtualization/hyper-v/supported-windows-guest-operating-systems-for-hyper-v-on-windows) say "Windows 11 requires an increased CPU instruction for installation and boot (POPCNT and SSE4.2)." The [lab check](lab/setup.md#5-check-the-lab) fails when the host's CPU lacks any of these eight features.
- The lab host's CPU must support PAE, NX, SSE4.1, CMPXCHG16B, LAHF/SAHF, and PrefetchW. Section 3.5 of Microsoft's [Minimum Hardware Requirements for Windows 11](https://download.microsoft.com/download/7/8/8/788bf5ab-0751-4928-a22c-dffdc23c27f2/Minimum%20Hardware%20Requirements%20for%20Windows%2011.pdf) requires them. Section 5 holds virtual machines to the same minimum, so a VM on `qemu64` falls short of it.
- The VMs sit on an isolated bridge with a plain DHCP server. deployarr provides only PXE. The DHCP server does not serve the bridge from deployarr's network stack, because deployarr does not share UDP 67 on an interface that a DHCP server on its host serves ([DHCP](architecture/pxe.md#dhcp)). For example, it runs in its own network namespace on the bridge. The one exception is the [M4 check](#m4-pxe) for the setting that skips port 67.
- The [M7 check](#m7-applications) of the `InstallUpdates` step needs VMs that reach Windows Update, because a failed search fails the step ([Windows Update](architecture/windows-update.md#windows-update)). For that check, the lab host gives the bridge an uplink through NAT, so the VMs reach the internet and nothing outside reaches the VMs. Other checks keep the bridge without an uplink. A check without the uplink that deploys with the built-in Windows client template turns the step off in its sequence.
- The lab deploys three OS images. Each is in [Supported Windows releases](architecture/supported-windows-releases.md#supported-windows-releases), which gives the sets that deployarr installs.
  - The Windows 11 image is the multi-edition Windows 11 ISO from Microsoft's [download page](https://www.microsoft.com/software-download/windows11), with Home and Pro, the editions the owner deploys.
  - The Windows 10 image is the Windows 10 22H2 multi-edition x64 ISO from Microsoft's [Windows 10 download page](https://www.microsoft.com/software-download/windows10ISO), with Home and Pro. On 2026-12-09 the page still offered "Windows 10 (multi-edition ISO)" for "Windows 10 2023 Update | Version 22H2". Microsoft's [Windows release information](https://learn.microsoft.com/en-us/windows/release-health/release-information) lists version 22H2 as OS build 19045. So the lab covers build 19045 only. Builds 10240 to 19044, including 10240, the lower bound of the client set, stay untested.
  - The Windows Server image is the English Windows Server 2025 evaluation ISO from Microsoft's [Evaluation Center](https://www.microsoft.com/en-us/evalcenter/download-windows-server-2025). The lab deploys its Standard Evaluation edition with Desktop Experience, index 2 of its `sources\install.wim`, with the installation type `Server` and the edition ID `ServerStandardEval` (measured on 2026-12-09 with the script in [Windows images](../tools/re/README.md#windows-images)). The lab uses Desktop Experience because it has the graphical OOBE. After the install, Microsoft's steps for Desktop Experience show the Customize settings screen, and its steps for Server Core prompt to change the Administrator password with the Enter and Tab keys ([Install Windows Server](https://learn.microsoft.com/en-us/windows-server/get-started/install-windows-server)). Microsoft's [Windows Server release information](https://learn.microsoft.com/en-us/windows/release-health/windows-server-release-info) lists Windows Server 2025 as OS build 26100. So the lab covers build 26100 only. Builds 14393 to 26099, including 14393, the lower bound of the server set, which is Windows Server 2016, stay untested.
  - [Get the Windows files](lab/windows-files.md#get-the-windows-files) says how a person gets each image and checks its SHA-256.
- Lab VMs install Windows with no product key and stay unactivated. Tests of the `ActivateWindows` step then install Microsoft's KMS client setup key for Pro, which cannot activate without a KMS host (see [Activation](architecture/activation.md#activation)). The [M3 check](#m3-bare-metal-deployment-from-boot-media) also installs Microsoft's KMS client setup key for Windows Server 2025 Standard on the Server evaluation edition, and that key cannot activate without a KMS host either. The real PC from milestone 3 on tests the key from its sticker.
  - The Windows 10 runs install Home or Pro with no key, as the Windows 11 runs do.
  - The Windows Server runs install the evaluation edition with no key. The Evaluation Center page names no product key, so that the evaluation edition installs without one is inferred. The same page says "Evaluation versions of Windows Server must be activated over the internet in the first 10 days to avoid automatic shutdown" and "This evaluation edition expires in 180 days" (checked on 2026-12-09). A lab VM has no uplink, so it stays unactivated, and each Server run finishes its checks within 10 days of its deployment.
- virtio disk and network devices test the driver path, because none of the three releases that the lab deploys has inbox drivers for them (measured for Windows Server 2025, measured in part for the lab's Windows 11 image, and inferred for the rest of that image and for the lab's Windows 10 22H2 image, as the second item below says). Before M6, the lab runs take them from the lab driver folder that the [M3 check](#m3-bare-metal-deployment-from-boot-media) names. The M3, M4, and M5 runs load it through deployarr, and the M1 and M2 runs as the last item below says. From the [M6 check](#m6-drivers) on, they come from the deployarr driver library, which also fills the WinPE driver set.
  - [`tools/lab/vm.sh`](../tools/lab/vm.sh) gives every VM a `virtio-blk-pci` disk. The UEFI VMs have a `virtio-net-pci` network device, and the BIOS VMs have an `e1000`. So the Windows 11 runs on the UEFI VM and the Windows Server 2025 runs meet both virtio devices. The Windows 10 22H2 runs and the Windows 11 runs on the BIOS VM meet only the virtio disk.
  - No INF file in the Windows images that the #615 research pages read names a `PCI\VEN_1AF4` ID, the vendor prefix of a virtio device's PCI IDs, or a class-code ID that the lab's virtio disk or network device reports. So none of those images has an inbox driver for the lab's virtio disk or network device. For Windows Server 2025 this is measured on the lab's own ISO, in `boot.wim` index 1 and 2 and `install.wim` index 2 ([Windows Server 2025 evaluation ISO 26100.1742 virtio INF reference](research/windows-server-2025-eval-26100.1742.md#virtio-ids)). So the Windows Server 2025 runs on the UEFI VM need both virtio drivers, in WinPE and in the installed OS, from the lab driver folder before M6 and from the driver library from M6 on ([What changes in deployarr](research/windows-server-2025-eval-26100.1742.md#what-changes-in-deployarr), item 2). For Windows 11 and Windows 10 22H2 it is measured on consumer ESDs that stand in for the lab's ISOs, in their WinPE, Setup, Home, and Pro images ([Windows 11 24H2 consumer ESD 26100.4349 virtio INF reference](research/windows-11-24h2-consumer-esd-26100.4349.md#virtio-ids), [Windows 10 22H2 consumer ESD 19045.3803 virtio INF reference](research/windows-10-22h2-consumer-esd-19045.3803.md#virtio-ids)). On the lab's own Windows 11 ISO, 26300.9457, the lab run of #633 measured two parts. Setup's WinPE listed no disk until `viostor` loaded ([viostor in Setup](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#viostor-in-setup)). The installed Windows 11 Pro had the virtio network card with problem code 28 until `NetKVM` was installed ([NetKVM](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#netkvm)). Four parts stay inferred. That the installed Windows 11 has no inbox driver for the virtio disk is inferred, because Setup put `viostor` into the install. That WinPE has no inbox driver for the virtio network card is inferred, because the run did not look at the network there. That Windows 11 Home has no inbox driver for either device is inferred, because the run installed Pro only. That the lab's own Windows 10 22H2 ISO has no inbox drivers for the virtio devices is inferred, because no page read it. No page read the INF files of either ISO, as the section "The lab's image was not read" on the [Windows 11](research/windows-11-24h2-consumer-esd-26100.4349.md#the-labs-image-was-not-read) and [Windows 10 22H2](research/windows-10-22h2-consumer-esd-19045.3803.md#the-labs-image-was-not-read) pages says. Two general statements that name no Windows release support the same inference. The Proxmox wiki page [Windows VirtIO Drivers](https://pve.proxmox.com/wiki/Windows_VirtIO_Drivers) says "Windows does not have native support for VirtIO devices included" (checked on 2026-12-10). The Fedora page [Creating Windows virtual machines using virtIO drivers](https://docs.fedoraproject.org/en-US/quick-docs/creating-windows-virtual-machines-using-virtio-drivers/), which shows "Last review: 2021-01-25", says "Microsoft does not provide virtIO drivers" (checked on 2026-12-10). No such INF file is in the ADK's `winpe.wim` either ([Virtio drivers](research/winpe-10.1.26100.9457.md#virtio-drivers)). So a boot image built from it, such as the one the M3 TPM runs use, sees the virtio devices only with drivers added, from the lab driver folder before M6 and from the driver library from M6 on.
  - The M1 and M2 checks run in the `uefi` VM, with Windows 11 that a person installs with Windows Setup from the Windows 11 image, because deployarr deploys Windows only from M3 on. It is the `uefi` VM because Windows 11 asks for firmware that is "UEFI, Secure Boot capable" and for TPM 2.0 ([Readiness check](architecture/readiness-check.md#readiness-check)). The `bios` VM has neither, so Setup there likely refuses to install Windows 11 (inferred, not run). `uefi` has both Microsoft's 2011 and 2023 keys, so it boots Windows media signed under either. `uefi2023` trusts only the Windows UEFI CA 2023 ([Set up the PXE lab](lab/setup.md#set-up-the-pxe-lab)). [Install Windows 11 on the M1 VM](lab/m1-m2-runs.md#install-windows-11-on-the-m1-vm) gives the steps. `vm.sh` attaches no install media unless `LAB_BOOT_ISO` names an ISO, so the person attaches the Windows 11 ISO and the virtio-win ISO of [The virtio drivers](lab/windows-files.md#the-virtio-drivers) as CD drives through its extra QEMU arguments. The virtio-win ISO holds the virtio packages of the lab driver folder. Setup sees the virtio disk only after the person loads the `viostor` driver from that ISO, for example with Load driver on the page that asks where to install Windows. The [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#viostor-in-setup) did so, with Secure Boot on (inferred from a read in the installed Windows, with the same firmware and keys). The `uefi` VM's network device is `virtio-net-pci`, so the person then installs the `NetKVM` driver from the same ISO, and the M2 agent reaches the server. [Put the agent and its task sequence on the M1 VM](lab/m1-m2-runs.md#put-the-agent-and-its-task-sequence-on-the-m1-vm) gives the steps that bring the agent's exe, a CI artifact, and the task sequence file to the VM's disk without a network. The [lab run of #658](research/m1-check-windows-11-26300.9457.md#the-steps) followed them.
- Every lab VM has QEMU's `fw_cfg` device, `ACPI\QEMU0002` (read in Windows on the `uefi` VM, and inferred from QEMU's source for the others) ([The device](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#the-device)). Windows 11 26300.9457 has no inbox driver for it. The `fwcfg/w11/amd64` package of virtio-win 0.1.302 drives it ([Result](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#result)). Windows 10 and Windows Server are untested ([Not covered](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#not-covered)).
- Each UEFI test VM has a virtual TPM 2.0, QEMU's `tpm-crb` device backed by `swtpm` in TPM 2.0 mode. [`tools/lab/vm.sh`](../tools/lab/vm.sh) starts the backend with `swtpm socket --tpm2`. `build_dsdt` in QEMU 10.2.1's [`hw/i386/acpi-build.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/acpi-build.c#L1210-L1226), lines 1210 to 1226, declares the device with the ACPI hardware ID (`_HID`) `MSFT0101` and no compatible ID (`_CID`). OVMF installs the ACPI tables that QEMU builds, in `InstallAcpiTables` in [`OvmfPkg/AcpiPlatformDxe/AcpiPlatform.c`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/AcpiPlatformDxe/AcpiPlatform.c#L44-L46) at tag `edk2-stable202511`. The [triage of #72](https://github.com/Tsukidy/deployarr/issues/72#issuecomment-6826925253) read the same IDs from a Linux guest on OVMF, with QEMU 8.2.2 and OVMF 2024.02 from Ubuntu 24.04. No lab VM therefore shows the agent a TPM that lists `MSFT0101` only as a compatible ID.
- Each test VM that must finish a deployment has at least 4 GiB of memory, a disk of at least 64 GiB, and at least two processor cores. These meet the default minimums of the [readiness check](architecture/readiness-check.md#readiness-check) whether GB there means 10^9 or 2^30 bytes. The 32 GB disk runs of the [M3 check](#m3-bare-metal-deployment-from-boot-media) are the exception. Their VM's disk has 32,000,000,000 bytes, the 32 GB default of a Windows 10 or Server image in the readiness check's unit of 10^9 bytes, so it meets that default only in that unit. [`tools/lab/vm.sh`](../tools/lab/vm.sh) starts every VM with `-m 4096`, a 64 GiB disk image, and `-smp 2`. When `LAB_DISK_BYTES` is set, it creates the disk image with that many bytes instead ([`LAB_DISK_BYTES`](lab/vm-options.md#lab_disk_bytes)). `LAB_MEM_MIB` and `LAB_CORES` start a VM with another memory size and core count, and the lab check starts its VMs, which only network-boot, with less ([Memory and cores of a VM](lab/vm-options.md#memory-and-cores-of-a-vm)). QEMU 10.2.1's own defaults fall short of the minimums. Its [`hw/core/machine.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/core/machine.c#L1116) sets 128 MiB of memory at line 1116 and one CPU at [line 1264](https://github.com/qemu/qemu/blob/v10.2.1/hw/core/machine.c#L1264).
- The UEFI VMs use the `q35` machine type and the BIOS VMs use `pc`. On both, in QEMU 10.2.1, `-smp 2` gives one socket with two cores. The two names are aliases of the 10.2 types, `pc-q35-10.2` at line 382 of [`hw/i386/pc_q35.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_q35.c#L382) and `pc-i440fx-10.2` at line 446 of [`hw/i386/pc_piix.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_piix.c#L446). Each takes its alias from the macro that line uses, at [lines 346 and 347](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_q35.c#L346-L347) and [lines 409 and 410](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_piix.c#L409-L410). Neither type sets `prefer_sockets`, so lines 186 to 200 of [`hw/core/machine-smp.c`](https://github.com/qemu/qemu/blob/v10.2.1/hw/core/machine-smp.c#L186-L200) fill in cores before sockets.
- `-smbios type=2,serial=...` gives each VM a known baseboard serial for order lookup tests.
- From milestone 3 on, each milestone except M-A also deploys at least one real PC of the kind you build. M-A deploys no PC, because it needs only the server. Before M6, any storage or network driver package that the real PC needs comes from the lab driver folder, as the [M3 check](#m3-bare-metal-deployment-from-boot-media) says.
- From milestone 8 on, a Windows Server evaluation VM is the lab's domain controller, for the domain join check on the UEFI VM, which runs Pro. Microsoft's [Evaluation Center](https://www.microsoft.com/en-us/evalcenter/download-windows-server-2025) page, which the Windows Server runs bullet quotes, says an evaluation must be activated over the internet in its first 10 days to avoid automatic shutdown, and that it expires in 180 days (re-checked on 2026-12-10). The lab keeps the domain controller inside both limits in the same way as the Windows Server runs.
  - The lab builds the domain controller and its domain fresh from the lab's Windows Server image for each M8 run that needs the domain. Every check that uses the domain finishes within 10 days of the domain controller's deployment.
  - If a run cannot finish within 10 days, the lab builds a new domain controller and domain before its next check that uses the domain.
  - The domain controller stays on the bridge without an uplink, as the uplink bullet requires, so it stays unactivated. No domain controller lives longer than 10 days, so none reaches the 180-day expiry.
  - The lab does not convert the domain controller to a licensed edition. Microsoft's [Upgrade and conversion options](https://learn.microsoft.com/en-us/windows-server/get-started/upgrade-conversion-options) page says "You can't convert an Active Directory domain controller from an evaluation to a retail version." (checked on 2026-12-10).

## Milestones

The add-on system adds one milestone, M-A, and scope and checks to M0, M1, M3, M5, M8, and M9. [Add-ons](architecture/add-ons.md#add-ons) holds the design. A check that ends with an item number, such as (item 6), uses the attack from that item of [Add-on design attacks on wasmtime 50.0.1](research/addon-design-attacks-wasmtime-50.0.1.md) as its input.

### M0. Workspace and core model

Scope:
- Cargo workspace with the crates listed in [Crate layout](architecture/crate-layout.md#crate-layout), except `deployarr-addons`, `deployarr-addon-sdk`, `wit/`, and `addons/`, which M-A and later milestones add.
- CI on Linux and Windows. `rustfmt` and `clippy -D warnings` must pass.
- `deployarr-core`: the task sequence model, its JSON format with a schema version, the compiler, the condition evaluator, and variable substitution.
- A CI check that fails if the agent imports a DLL that base WinPE lacks.
- The add-on shapes in `deployarr-core`, from [Task sequences stay loadable](architecture/add-ons.md#task-sequences-stay-loadable) and the sections around it:
  - `AddOnId`, `KindId`, and `AddOnRef`, with strict parsers.
  - The generic `TaskSequence<A>`, the authored `Action` with an add-on step and the `ApplyJoinProfile` join slot, and `BuiltinAction` with `ServerCall`, `AddProvisioningPackage`, and step files that hold content only. An add-on step's config is raw JSON text, and every action shape refuses unknown fields.
  - `deferred`, `validate`, and `plan::plan` in the planning module `plan`. Lowering and compiling are private steps of `plan::plan`, so only it builds a `Program`.
  - `Resolver::AddOn` in place of the order resolvers, and `JoinProfile::AddOn` in place of the Entra ID and Autopilot profiles.
  - `FormSchema`, `PromptSpec`, and `Catalog`, with a field parser that gives each kind only its own keys.
  - The lifecycle planner `plan(registry, change, facts)`, with its `Change`, `Plan`, and `Refusal` types.
  - `IdentityKind`, `UsableIdentity`, and `WipeAuthority`. The only constructor of `WipeAuthority` for an add-on's match takes the declared input kind, the input the server sent, and a typed `matched_on`.

Check:
- `cargo test --workspace` passes on Linux and Windows.
- A test rebuilds the group, condition, and phase structure of MDT's `Client.xml` in the deployarr model and compiles it. This proves the model can express everything MDT's standard sequence uses.
- Table tests cover the condition rules listed in [MDT 8450 binaries reference](research/mdt-8450-binaries.md#conditions): integer versus string comparison, `Like` wildcards, `Exists` on an empty value, and missing files and registry values. Each place where deployarr differs from MDT on purpose has its own test.
- The parser rejects an empty success list and an empty `All` or `Any`.
- `plan::plan` and `validate` reject a `run_in` the action cannot honor, a WinPE step with an `InstalledMsi` or `Wmi` condition, a group or an `Either` step with one at or before the first `Restart` into the installed OS, a WinPE `Restart` before the state moves to disk, an `ApplyDrivers` or `ApplyUnattend` step before the first `ApplyOsImage` step, and a duplicate `NodeId`.

Check of the add-on shapes:
- A task sequence with a step from an add-on that no catalog knows round-trips through JSON byte for byte, and `validate` returns a warning, not an error. The step's config holds keys out of order and the integer `12345678901234567890123`, and both come back unchanged (item 6).
- `validate` returns every rule that `plan::plan` checks as an error, with each add-on step and join slot as an unexpanded deferred step. It reports a rule about program order only when every expansion that add-ons may return would break it. So after the first add-on step or join slot that the program keeps, the rule on an `InstalledMsi` or `Wmi` condition at or before the first `Restart` into the installed OS waits for planning. It also returns as errors a join slot whose `run_in` does not fit its stage, and a `ServerCall` or `AddProvisioningPackage` outside an expansion. For the sample sequence and the rule tests, it returns the same rules at the same nodes as `plan::plan`.
- A test runs `validate` and `plan::plan` over the same fixtures with add-on steps and join slots, and with two sample expansions: an empty one, and one that holds a `Restart` into the installed OS. Every error that `validate` reports also fails `plan::plan`.
- With the `Catalog`, `validate` returns an error at an add-on step for each problem in its config, with the problem's JSON pointer: a missing required field, a key that the schema does not declare, and a value that its field does not accept. A disabled step gets the same errors. It returns an error that names both values for a step whose `run_in` differs from its kind's, and an error for a config that holds a number out of range. A `config_version` with no schema gives exactly one warning and no error. A config that its schema accepts gives no finding. The kind's availability changes none of these findings, and the config's bytes stay unchanged.
- `validate_join_profile` returns a warning for an add-on join profile whose kind the catalog does not know, and for a `config_version` with no schema. It returns an error with its JSON pointer for each problem in the config, and no finding for a `Workgroup` or `Domain` profile.
- A built-in `SetVariable` with an extra field, an add-on step with an extra envelope field, and an unknown action type each fail to parse (item 6).
- A bad field inside an add-on step's envelope, and one inside a built-in action at the top level of a step, each fail with the field's full path, such as `root.children[0].step.action.add_on.config_version` (item 6).
- `plan::plan` rejects a missing expansion, an action outside the six that an add-on may return, a child with another `run_in`, a nested add-on step, a join slot whose `run_in` does not fit its stage, a `ServerCall` or `AddProvisioningPackage` outside an expansion, and an `AddProvisioningPackage` child whose `SecretRef` names a source that the step does not have: `join_profile` in an add-on step's expansion, or `step_config` in a join slot's. An error inside an expansion names the add-on step or join slot, its path, and the child's index. The same input gives the same program.
- An expansion with a `RunCommand` whose step file names a secret fails to parse, because a step file holds content only (item 9).
- Table tests cover every field kind. Each has a valid value and an invalid value. An unknown key such as `allow_write = true`, a key that belongs to another kind, and an unknown kind each fail the parse (item 10).
- Table tests cover every refusal of `plan`: an incompatible level, a revoked key, a key outside its scope, a downgrade without confirmation, an approved permissions digest that is missing or differs from the package's, an uninstall while a sequence uses the add-on, and a second open operation. A waiting operation has three cases of its own. Force for the same package takes it over, `cancel` abandons it, and any other change is refused with the waiting operation named (item 14).
- `WipeAuthority::from_addon_match` returns an error for an identity resolver's match with no `matched_on`, for a kind the server did not send, for a prompt resolver's match that names a kind, and for input that does not fit the declaration. A `UsableIdentity` built from placeholder serials only is none (item 4).
- The `Client.xml` rebuild test above passes on the generic model.

### M1. Engine and agent in a running Windows

Scope:
- `deployarr-engine`: the state file, journal, resume logic, and reboot outcomes.
- `deployarr-agent` in service mode, running a task sequence from a local file.
- The actions `RunCommand`, `RunPowerShell`, `SetVariable`, and `Restart`.
- Variable, registry, file, folder, installed-MSI, and WMI conditions.
- The single-run mutex, the reboot marker, job objects with `max_runtime_secs`, and the `var get` and `var set` channel for step processes.
- CMTrace logs.
- Step files that hold content only and `AddProvisioningPackage`, in the `Executor` trait and the fake executor. `ServerCall` in the engine, over a `Server` trait and a fake server. See [What runs on the PC](architecture/add-ons.md#what-runs-on-the-pc).

Check:
- A test crashes the engine at every step boundary of a 20-step sequence. Each resumed run ends in the same state as a run with no crash.
- A test kills the agent in the middle of a state save. The next start reads either the old state or the new state.
- In a Windows 11 VM, a sequence with three reboots finishes, and its log shows each step exactly once. The [lab run of #658](research/m1-check-windows-11-26300.9457.md#result) passed it on 2026-12-22, with the agent built from `09bc8b7`.
- A step that exceeds `max_runtime_secs` fails, and no process from its tree is still running.
- A `ServerCall` that names a variable marked secret fails its step and sends nothing (item 9).
- The crash test at every step boundary includes a `ServerCall` step and a step with files. Each resumed run ends in the same state, and the fake server sees one effective call per node.
- After an `AddProvisioningPackage` step, its private folder is gone, and no log line and no variable holds the package's bytes. A `RunCommand` that follows finds no package in its own step folder, and a `ServerCall` after that sends nothing of the package (item 9).

### M2. Server core

Scope:
- `deployarr-server` with SQLite, the content store, the private CA, and the agent and admin APIs.
- The server applies a task sequence's `default_vars` after facts, rules, lookups, and prompts, and sends the resulting variables to the agent ([Owner input on #705](https://github.com/Tsukidy/deployarr/issues/705#issuecomment-7787626597)).
- Live events over server-sent events.
- A first web UI with a deployment list, a live log view, and a JSON editor for task sequences.
- Windows service and systemd packaging, minimal versions.

Check:
- The M1 VM's agent registers with the server, receives its sequence, and its progress shows live in the UI. The [lab run of #779](research/m2-check-windows-11-26300.9457.md#result) passed it on 2026-12-29, with the server, the UI, and the agent built from `73d33f3`.
- The same integration test passes with the server on Linux and on Windows.

### M3. Bare-metal deployment from boot media

Scope:
- OS import from an ISO (7-Zip) or a WIM or ESD, with single-edition export through `wimlib-imagex`.
- The boot image builder and the boot ISO.
- A minimal driver path, so the lab runs before M6 reach the virtio disk and network devices in [Test lab](#test-lab):
  - The boot image builder adds a WinPE driver set from a driver folder that the admin provides. By default it takes the folder's drivers of class Net, SCSIAdapter, and HDC, as item 1 of [Injection and verification](architecture/drivers.md#injection-and-verification) says, so M3 reads the class of each INF. The agent's WinPE mode loads the set with `drvload`.
  - The agent downloads the packages of one fixed driver folder on the server and injects them into the applied image one package at a time, as item 2 of that section says. Until M6, this folder takes the place of the library's [selection](architecture/drivers.md#selection).
- Agent WinPE mode: `wpeinit`, `drvload`, network, the console screen, and fact gathering (SMBIOS, chassis type, form factor flags, VM flag, hypervisor vendor, adapters, firmware, Secure Boot, TPM, memory, processor cores, disks, device IDs).
- The full-OS import check. `cargo xtask agent-imports` also reads the full-OS module lists of Windows 10 build 10240 and Windows Server 2016 build 14393, the oldest releases in [Supported Windows releases](architecture/supported-windows-releases.md#supported-windows-releases), so CI fails when the agent imports a module or API set that either release lacks. The agent runs in the full OS of the Windows 10 and Server installs that M3 adds. See [Agent](architecture/agent.md#agent).
- The readiness check, with defaults that follow the image's kind. A Windows 11 image takes Microsoft's Windows 11 minimums. A Windows 10 image and a Server image take 2 GB of memory, a 32 GB disk, and one processor core, the highest minimums inside each kind, and their UEFI and TPM checks warn. Server config sets the default minimums for each kind, and a check that a `CheckReadiness` step leaves unset takes its kind's default when a deployment is planned. The server rejects a sequence when it is saved if its `ApplyOsImage` steps name images of more than one kind and its `CheckReadiness` step leaves unset a check whose default differs between them, or if it has no `ApplyOsImage` step and its `CheckReadiness` step leaves any check unset. See [Readiness check](architecture/readiness-check.md#readiness-check).
- Disk layouts for UEFI and BIOS, image download and apply, `bcdboot`, WinRE, and the unattend file.
- The offline service install, the handoff to the new OS, the finish action for both end states, turning off the built-in Administrator account except in `CustomerOobe` on a Server image, and answer file cleanup.
- The product key prompt and the `ActivateWindows` step.
- The agent renders any `PromptSpec` that the server sends. The product key prompt becomes a field on the same screen. See [What runs on the PC](architecture/add-ons.md#what-runs-on-the-pc).

Check:
- Every lab run of this check, and of the [M4](#m4-pxe) and [M5](#m5-order-lookup) checks, takes its drivers from the lab driver folder, which is both the WinPE driver set's folder and the fixed folder that the agent injects. The real PC runs of those checks use the same folder, because the agent injects the packages of one fixed folder on the server until M6. [The virtio drivers](lab/windows-files.md#the-virtio-drivers) says where its virtio drivers come from. The folder holds:
  - a virtio storage driver for WinPE and for Windows 11, Windows 10 22H2, and Windows Server 2025
  - a virtio-net driver for WinPE, and for Windows 11 and Windows Server 2025 on the UEFI VM
  - the real PC's storage and network driver packages, if it needs any, for WinPE and for the release that the PC installs. Before the boot image is built, the person who runs the check adds them from the PC's or the board's vendor. The VM runs inject them too, and the agent records and skips a package that fails, as item 2 of [Injection and verification](architecture/drivers.md#injection-and-verification) says.
- The lab test in [#631](https://github.com/Tsukidy/deployarr/issues/631) recorded whether WinPE and Windows Server 2025 load the folder's virtio packages under Secure Boot. The virtio-win README says they carry Microsoft's attestation signature. [The virtio drivers](lab/windows-files.md#the-virtio-drivers) gives Microsoft's statements on signing that made the test needed. The test ran virtio-win 0.1.302 on the `uefi` VM with Secure Boot on, and no package was refused ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#result)).
  - A WinPE 10.0.26100 boot image, built from the ADK's `winpe.wim`, loaded `viostor/w11/amd64` and `NetKVM/w11/amd64` with `drvload`.
  - Windows Server 2025 Setup loaded `viostor/2k25/amd64` through `DriverPaths`, and `pnputil` installed `NetKVM/2k25/amd64` in the installed Server.
  - For each package, the record says whether it loaded, and gives the device's status and problem code.
  - The lab keeps its virtio devices and the lab driver folder as [The virtio drivers](lab/windows-files.md#the-virtio-drivers) fills them. No package was refused, so 0.1.302 needs no fallback.
- A UEFI VM with Secure Boot on and a BIOS VM both boot the deployarr ISO. Each finishes with Windows 11 in its configured end state, with no input, using a pre-staged record. The UEFI VM installs Pro, and the BIOS VM installs Home. Neither run types a key, so their sequence has no `ActivateWindows` step.
- One real PC does the same with the edition its sticker names, and its product key typed at the prompt. `slmgr /dli` on that PC shows the last five characters of that key. The run records each driver package that it added to the lab driver folder and where the package came from. If the PC reaches its disk and the server with no added driver, the run records that instead.
- On the UEFI VM, a sequence with an `ActivateWindows` step and `online` off takes Microsoft's KMS client setup key for Pro, and `slmgr /dli` shows `T83GX`. The same key with one character changed fails the step, and the deployment shows the error. The lab records the error code.
- The UEFI VM, which installs Pro, and the BIOS VM, which installs Home, each run once with each end state. With `ReadyToUse`, each boots to the sign-in screen with no OOBE. With `CustomerOobe`, each shuts down, shows OOBE on its next boot, and has no account that deployarr created.
- The BIOS VM also deploys Windows 10 Pro from the [Windows 10 image](#test-lab), and the UEFI VM deploys Windows Server 2025 Standard Evaluation with Desktop Experience from the [Windows Server image](#test-lab). Each runs once with each end state, with no input, using a pre-staged record. [End state](architecture/end-state.md#end-state) allows both end states for both releases. Neither run types a key, so neither sequence has an `ActivateWindows` step. Each end state ends as the Windows 11 runs above do.
  - Windows 10 runs on the BIOS VM. The BIOS VM has no UEFI firmware and no TPM, so its runs test the Windows 10 readiness defaults, whose UEFI and TPM checks warn ([Readiness check](architecture/readiness-check.md#readiness-check)). Unlike the BIOS VM's Windows 11 sequence, its Windows 10 sequence leaves those checks unset, and its log shows a warning for each of them. It installs Pro because the Windows 11 run on the BIOS VM installs Home, so the BIOS VM deploys both editions that the owner deploys.
  - Windows Server runs on the UEFI VM, so the Server image boots with Secure Boot on and a TPM. Its sequence leaves the readiness checks unset, so the Server defaults apply.
  - These runs use the lab's 64 GiB disks. They do not test the 32 GB disk default of their kinds.
- Two more runs test the 32 GB disk default of the Windows 10 and Server kinds. The BIOS VM deploys Windows 10 Pro from the Windows 10 image, and the UEFI VM deploys Windows Server 2025 Standard Evaluation with Desktop Experience from the Windows Server image. Each deploys to a disk of 32,000,000,000 bytes, which is 32 GB in the [readiness check](architecture/readiness-check.md#readiness-check)'s unit. [`LAB_DISK_BYTES`](lab/vm-options.md#lab_disk_bytes) says how a VM gets that disk and how it goes back to 64 GiB. Each sequence leaves the readiness checks unset, so its kind's defaults apply, and has no `ActivateWindows` step.
  - Each run records whether the readiness disk check passes, and whether the download, the apply, and the deployment finish.
  - Each run records the size of the downloaded image file, and the free space on the Windows partition after the apply and at the end of the run.
  - A run that does not finish still completes the check. Its record answers the open question in [OS images](architecture/os-images.md#os-images).
- On the UEFI VM, a run with the Windows Server image has a sequence with an `ActivateWindows` step and `online` off. The step types Microsoft's KMS client setup key for Windows Server 2025 Standard, `TVRH6-WHNXV-R9WG3-9XRFY-MY832`, on `ServerStandardEval`. The run records whether `slmgr /ipk` accepts the key. If it does, `slmgr /dli` shows `MY832`. If it does not, the step fails, the deployment shows the error, and the lab records the error code. Either outcome completes the check. This run uses the lab's 64 GiB disk and runs apart from the Server disk run, so a rejected key cannot cut short the disk record. See [Activation](architecture/activation.md#activation).
- On both VMs, the built-in Administrator account is off after each run. For `CustomerOobe`, the lab reads its state before the customer's OOBE and again after it.
- The Windows Server `CustomerOobe` run is the exception. There the account is on after the run, as [Built-in Administrator account](architecture/end-state.md#built-in-administrator-account) says. The lab also records whether the customer's OOBE asks for its password.
- Each `CustomerOobe` run records the image state that audit mode shows, and whether the System Preparation Tool window was open when the agent ran `sysprep`. It also records whether the customer's OOBE shows the license terms page.
- No run leaves an answer file in any place that [Answer files](architecture/end-state.md#answer-files) lists.
- The server refuses images outside [Supported Windows releases](architecture/supported-windows-releases.md#supported-windows-releases). It refuses the ADK's `winpe.wim` imported as an OS image. It imports the editions of a Windows 10 ISO and refuses that ISO's `boot.wim` as a WinPE base. Each refusal names the architecture, version with build, and installation type that the server found.
- The server refuses to save a sequence whose `ApplyOsImage` steps name a Windows 11 image and a Windows 10 image when its `CheckReadiness` step leaves the memory check unset, and the error names both kinds.
- The BIOS VM's Windows 11 task sequence turns off the UEFI and TPM readiness checks. A VM below a readiness minimum stops before its disk changes, and its log names the failed check and the value found.
- The UEFI VM and the BIOS VM report the VM flag as true and the hypervisor vendor as `KVMKVMKVM`. The lab records which VM signals each VM set. See [Chassis and VM facts](architecture/agent.md#chassis-and-vm-facts).
- The real PC reports the VM flag as false and an empty hypervisor vendor. The lab records its chassis type and form factor flags.
- On the UEFI VM and the real PC, the agent reads the TPM version and the Secure Boot state in WinPE. It reports the TPM version that the PC has. Its log names the device ID that matched, whether it is a hardware ID or a compatible ID, and the device's status and problem code. The device must have started with no problem code. If base WinPE lacks the Secure Boot registry value, the gap is recorded in [Agent](architecture/agent.md#agent).
- Those TPM reads use a boot image built from the ADK's `winpe.wim`, which has no `tbs.dll`. They test the [TPM version](architecture/agent.md#tpm-version) mapping, and whether `tpm.sys` starts in base WinPE.
- A VM shows a prompt from a `PromptSpec` that the server sends, such as one that a test add-on declares. It accepts typed input and scanner-style input, and it applies the declared pattern.

### M4. PXE

M4 starts when M2 passes and runs alongside M3 and M-A. Its checks that deploy a PC need M3's agent.

Scope:
- Prototype first. Answer the six questions in [Risks to settle with a prototype first](architecture/pxe.md#risks-to-settle-with-a-prototype-first) on an OVMF Secure Boot VM and a SeaBIOS VM, using a minimal proxyDHCP and TFTP server and packet captures. Try the single-stage chain (`bootmgfw.efi` and option 252) and ConfigMgr's two-stage chain (`wdsmgfw.efi` or `wdsnbp.com` with option 250, then the boot manager with option 252). Try boot programs signed with the 2011 and 2023 certificates. This is done. That section gives the six answers and links the pages that record them.
- Choose the single-stage or two-stage chain, or switch to the fallbacks in [Architecture](architecture/pxe.md#risks-to-settle-with-a-prototype-first), and record the choice and the captures in the architecture. This is done. deployarr ships the single stage ([Boot chain](architecture/pxe.md#boot-chain)).
- Then build the proxyDHCP service, the TFTP server, boot file choice by client architecture, the no-reply rule for PCs whose deployment succeeded, and the PXE settings page.
- The check of a sequence against the WinPE optional components of a boot image, with a warning at save and a refusal at registration. See [Boot image](architecture/boot-image.md#boot-image).

Check:
- Both VM types PXE-boot WinPE from deployarr with no key press while a separate DHCP server hands out addresses.
- Both VM types PXE-boot WinPE from deployarr with the setting that skips port 67, while a DHCP server on deployarr's host serves the bridge and sends option 60 `PXEClient` ([DHCP](architecture/pxe.md#dhcp)).
- A UEFI VM whose deployment succeeded gets no reply and boots from its disk. A BIOS VM whose deployment succeeded gets `abortpxe.com`.
- A VM with no pre-staged record and no order row PXE-boots WinPE, and its disk is unchanged.
- A TFTP test suite covers option-less requests, window size clamping, a retransmitted request, an ACK in the middle of a window, and a missing file.
- The time to transfer `boot.wim` is measured and recorded with the image size, the network speed, and each block and window size tried.
- As many VMs as the lab host can run, and at least four, PXE-boot at the same time. Each one reaches WinPE. The time each takes to load `boot.wim` is recorded next to the time for one VM alone, to show how load time grows with the number of PCs.
- One real PC of the kind the owner builds PXE-boots from deployarr with Secure Boot on, beside a separate DHCP server. It deploys with a pre-staged record and the key from its sticker.

### M-A. Add-on host

M-A starts when M2 passes and runs alongside M3 and M4. It needs only the server and the agent of M2. M5 waits for it, because SQL order lookup is an add-on. See [Add-ons](architecture/add-ons.md#add-ons).

Scope:
- The `deployarr-addons` crate, whose public items are `AddOnHost` and the `Deps` that it opens with. It holds these:
  - the `wasmtime` runtime on its own `tokio` runtime, with a new instance per call
  - the level 0 bindings and the scope table
  - the resource budget, and the compile queue with its `wasmparser` caps and its child process
  - the envelope and trust checks
  - the operation journal and `reconcile`
  - the store of each add-on and the job queue
  - connections and HTTP egress
- The agent API's route for a `ServerCall` step, which calls the add-on's `steps.call`, and the agent's side of the call. See [What runs on the PC](architecture/add-ons.md#what-runs-on-the-pc).
- `wit/`, with the packages, `wit/levels.toml`, and `wit/PENDING_CHANGES.md`.
- `deployarr-addon-sdk`, and `cargo xtask addon new`, `pack`, and `sign`.
- The Add-ons screen, the review dialog, settings forms rendered from a schema, and the Trust page.
- `deployarr.webhooks` under `addons/`, the first add-on.

Order inside M-A:
1. A runtime spike. It embeds `wasmtime` with these parts:
   - its own `tokio` runtime, with async calls
   - an empty WASI context
   - an epoch callback that yields with `tokio::task::yield_now` and then traps
   - the summing `ResourceLimiter` and the `wasmparser` caps
   - a new store per call
   - one host import behind `permit`, and a "hello" component

   Its checks are marked "spike" below. If any of them but the `Pure` check fails, stop and revisit the runtime choice before you build anything else. If `wasmtime-wasi` cannot supply a fixed clock and seeded randomness, rename the `Pure` scope and drop its promise of the same output. The spike is done. Every check passed on Windows and Linux, the `Pure` check included ([Results of the checks](research/wasmtime-52.0.1.md#results-of-the-checks)).
2. `wit/` and the SDK, with the exports generated from the manifest.
3. The envelope, trust, the compile queue, and `stage` with the `describe` comparison.
4. The pure `plan`, the journal, `apply`, `reconcile`, and the kill tests.
5. The store, the job queue, settings, and the forms.
6. HTTP egress and connections.
7. `deployarr.webhooks`, the hostile test add-on, and the measurements.

Check:
- On Windows and Linux in CI, a test installs `deployarr.webhooks` from a signed package, saves an endpoint, and publishes a deployment event. A local listener receives one signed POST. With the listener down, the job retries and then succeeds.
- Spike. The same `.wasm` file runs on Windows and Linux. An endless loop dies at its deadline, a new store after a trap leaks nothing, an export built against an older minor version of a package links, and an empty WASI context refuses files and sockets. The [runtime spike](research/wasmtime-52.0.1.md#results-of-the-checks) showed these on both systems.
- Spike. 16 core instances that each grow a memory, and 8 tables of 30,000,000 elements that a start function fills, each stop at the 64 MiB budget (item 1). The 1 GiB allocation case below does not test the budget, because `wasmtime` refuses one large `memory.grow` without it. The [runtime spike](research/wasmtime-52.0.1.md#results-of-the-checks) passed it on both systems.
- Spike. With 4 workers on the server's runtime, 8 concurrent calls into a looping guest run to their deadlines. Then 2 calls enter a test host function that blocks its thread for 3000 ms, through the same wrapper the drivers use, under a 100 ms deadline. A 50 ms heartbeat task on the server's runtime is never more than 250 ms late, and each call ends within 250 ms of its deadline (item 8). The [runtime spike](research/wasmtime-52.0.1.md#results-of-the-checks) passed it on both systems.
- Spike. The `wasmparser` caps refuse the 485,757-byte component with 20,000 blocks and 20,000 locals before any compile. The spike recorded the compile time and memory at each cap and set the three cap values: 4 MiB for the component, 64 KiB for one function body, and 1000 locals for one function (item 12, [Compile caps](research/wasmtime-52.0.1.md#compile-caps)).
- Spike. A `Pure` call that reads the wall clock, the monotonic clock, and 32 random bytes returns the same values in two runs (item 11). The [runtime spike](research/wasmtime-52.0.1.md#results-of-the-checks) passed it on both systems.
- A test kills the server at every phase of install, upgrade, rollback, and uninstall. After each restart the add-on is at the old version or the new one, never between. `reconcile` leaves no stray staged package and no open operation, except one that waits for deployments. The data directory holds no compiled code after any step (item 5).
- An upgrade waits for a running deployment. Force for the same package takes over the waiting operation and commits while that deployment runs. In a second run, `cancel` abandons the waiting upgrade while the deployment runs. The deployment then ends, and the admin saves a version of its task sequence with no step of the add-on. Roll back and Uninstall then proceed with no conflict (item 14).
- Package tests cover a changed byte, a trusted comment for another ID, a key outside its scope, a revoked key, a revoked hash, a lower bundle version, an entry named `../x`, a link entry, a duplicate entry, and an oversized payload. The server refuses each with its own error. It refuses an unsigned package, which then installs after the setting and the confirmation, and shows as Unsigned.
- The server refuses a manifest with an unknown key, with one case per table and per field kind. One case is `allow_write = true` on a `sql_text` field (item 10).
- `stage` refuses a package that holds the 485,757-byte component from the spike check, before any compile. The server refuses the same component at start, before any compile (item 12).
- The host does not compile an unsigned package before the admin confirms its hash. Two packages staged at once compile one after the other (item 12).
- `stage` refuses a component whose `describe` answer names a kind that the manifest lacks, or lacks one that the manifest names. `apply` refuses the same component in an unsigned package, after the confirmation, and the old version stays active. A call for a kind that the component does not implement returns `unknown-kind` (item 15).
- Version 2 of a test add-on has a settings migration that replaces a `sql_text` value. Two more variants add one and move one. The host refuses each, and the dialog names the statement. A migration that drops a statement, or leaves a new one empty, installs, and the dialog lists it (item 3).
- Sandbox tests with a hostile test add-on: a socket connect, a file open, a call to an undeclared connection, a call to another add-on's store key, a 1 GiB allocation, and an endless loop each fail or trap inside the limits. The server keeps answering the agent API during each.
- A test add-on calls every host interface from every export, and each result matches the scope table. `steps.expand` reads settings. `steps.call` writes to `store` and enqueues a job. `steps.expand` is denied `store`, `jobs`, `sql`, and `http` (item 7).
- HTTP egress gets these paths as segments: `@attacker.example/x`, `\\attacker.example\x`, `//attacker.example/x`, and `%2e%2e`. Each request reaches the listener for the connection's host, with the segment percent-encoded. The host refuses `..`, `.`, and an empty segment. A second listener that stands in for `attacker.example` receives nothing (item 13).
- A test stores a known password in a secret field and in a connection. A test add-on that asks through every host interface never receives it, and a search of the debug log for the password finds nothing.
- Measured and recorded on both systems: the compile time of each component at start, the instantiation time, the memory per call, and the largest function body and local count among the in-tree add-ons, which set the compile caps.
- A test compares the WIT enum `identity-kind` with `IdentityKind` in `deployarr-core`.
- A component built against an older copy of a package, with one function fewer, links against the host's newer copy.

### M5. Order lookup

Order lookup is high priority. M5 starts when M3 and M-A pass, and runs alongside M4. It needs the WinPE agent from M3 and the add-on host from M-A, but not PXE. M6 starts when both M4 and M5 pass.

Order lookup is an optional add-on. A server without it still deploys from pre-staged records and the manual list.

Scope:
- `deployarr:sql` in the add-on host, with `tiberius` for SQL Server and `sqlx` for PostgreSQL, MySQL, and MariaDB. It covers named parameter rewriting, binding, the [write guard](architecture/order-lookup.md#write-guards) of each engine, the `SELECT` check for MySQL and MariaDB `sql_text` values, row and time caps, pools that are rebuilt when a connection changes, and the host's connection test. See [SQL connections](architecture/add-ons.md#sql-connections).
- The lookup chain with `Resolver::AddOn`, the skip rules, and the trace:
  1. pre-staged record
  2. the add-on's resolver by baseboard serial
  3. the add-on's order number prompt
  4. manual list
- A chain an admin can reorder or trim, checked when it is saved, and a no-match screen for a PC that no resolver matches.
- Placeholder filtering for SMBIOS values.
- `deployarr.sql-order-lookup`, with its named queries, its OS-code map, and its Test lookup action.
- The variable trace in the UI.

Check:
- Integration tests pass against SQL Server, PostgreSQL, MySQL, and MariaDB containers in CI. A cloud session cannot run SQL Server, so this check runs in CI or the lab. The SQL Server test uses `Encrypt=true` and a CA given on the connection form.
- On PostgreSQL, MySQL, and MariaDB, the integration tests check the [write guards](architecture/order-lookup.md#write-guards) with an account that may write. Named queries that run `INSERT`, `TRUNCATE TABLE`, and `DROP TABLE` each fail and leave the data unchanged (item 2). A named query that sets the session to read-write, or one that starts a read-write transaction, does not let the next named query on the same connection write. A named query that holds two statements fails and changes nothing. These tests send their named queries to the engine guard without the `SELECT` check, so a server that skips the `ROLLBACK` fails them on MariaDB.
- On SQL Server, `TRUNCATE TABLE orders` and `DROP TABLE orders`, saved as named queries, run with an account that may write. The test records whether the rollback restored the table and its rows. If it did not, the rollback leaves the design, and [Write guards](architecture/order-lookup.md#write-guards) says so (item 2).
- A parameter that holds `'; DROP TABLE orders; --` is bound and returns no row.
- The host refuses to save a `sql_text` setting with a second statement after a semicolon, or with a parameter that the field does not declare. A guest that names a query path that is not one of its `sql_text` settings gets `no-such-query`.
- On MySQL and MariaDB, the host refuses to save a `sql_text` setting that fails the `SELECT` check, and names the reason. Tests of the check refuse `SET STATEMENT tx_read_only=0 FOR TRUNCATE TABLE orders`, a `BEGIN NOT ATOMIC` block, and an `IF` block. They refuse each one bare, after a leading comment, and inside an executable comment. They also refuse `#x`, a carriage return, `SELECT 1`, a line feed, and then a `BEGIN NOT ATOMIC` block. They accept `SELECT` and `WITH ... SELECT`.
- A VM whose baseboard serial is in the test order table deploys the order's OS with no input.
- A VM with an unknown serial stops at the order number prompt, deploys after the number is typed, and does not touch its disk before that.
- A VM with only placeholder serials never reaches the add-on's identity resolver.
- A resolver that returns a `matched_on` kind that the server did not send is an error in the trace, and the chain moves on (item 4).
- A resolver that sleeps past its deadline counts as an error, and the chain moves on.
- With the add-on disabled and no `ManualList` in the chain, the server skips the add-on's resolvers, the trace says so, and an unknown VM reaches the no-match screen with its disk untouched.
- With the add-on not installed, a VM with no pre-staged record shows the manual list and deploys the task sequence picked there. The server opens no connection besides its own SQLite file. The base binary holds the drivers and uses none.
- With a chain of only the pre-staged record, an unknown VM stops at the no-match screen, and its disk is untouched.
- One real PC of the kind the owner builds, with no pre-staged record, deploys from its order. It deploys once by its baseboard serial, if the board has a usable one, and once by the order number.

### M6. Drivers

Scope:
- The full INF parser, past the class that M3 reads, and the importer for folders, ZIP files, and CAB files.
- The driver library UI, driver profiles, and matching by hardware ID with architecture and OS build filters.
- The WinPE driver set and the injected packages come from the library, in place of the driver folders of [M3](#m3-bare-metal-deployment-from-boot-media).
- `VerifyDrivers`, with `pnputil` remediation and the missing-driver report.

Check:
- A VM with virtio disk, network, and balloon devices deploys with drivers that come only from the library. `VerifyDrivers` reports no problem devices.
  - On the lab's Windows 11 VMs, the library also holds `fwcfg/w11/amd64` of virtio-win 0.1.302, for QEMU's `fw_cfg` device, `ACPI\QEMU0002`. Without a driver, the device has problem code 28, which `VerifyDrivers` would report (inferred). The package cleared that code in a lab run on a copy of the `uefi` VM's disk with Secure Boot on ([Result](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#result), [What is inferred](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#what-is-inferred), [What changes in deployarr](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md#what-changes-in-deployarr), item 1).
- After the balloon driver is removed from the library, the next deployment's `VerifyDrivers` reports that device with its hardware ID and applies the configured policy.
- One real PC of the kind the owner builds deploys with drivers that come only from the library. The run records what `VerifyDrivers` reports.

### M7. Applications

Scope:
- The application library, including the MSI reader, success codes, reboot behavior, detection rules, and dependencies.
- The Applications screen, where an admin uploads an app's files and sets its command, detection rule, and dependencies. The admin tests a detection rule with an agent command on a PC that the admin picks ([Owner input on #12](https://github.com/Tsukidy/deployarr/issues/12#issuecomment-8044632030)). See [Screens](architecture/web-ui.md#screens).
- App lists that come from a task sequence, a pre-staged record, or an order column.
- The `InstallUpdates` step for Windows Update and WSUS, with its passes, reboots, and policy restore, enabled in the built-in Windows client template after applications. See [Windows Update](architecture/windows-update.md#windows-update).
- The built-in Windows client template. M7 ships it, and [M8](#m8-task-sequence-editor-and-management-ui) adds its `ApplyJoinProfile` join slots.

Check:
- A lab deployment installs four apps:
  - one app that exits with 3010. The PC reboots, then continues with the next app.
  - a two-app dependency chain
  - one app that detection marks as already installed, which is skipped
- An app that exits with an unexpected code fails its step.
- The UEFI VM deploys with the built-in Windows client template through the lab uplink. Its `InstallUpdates` step runs as LocalSystem in session 0, installs updates in one or more passes with reboots between them, and ends when a search finds nothing to install. The step result lists each update with its result code, and the lab records the number of passes. The `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate` key and the update services that WUA lists are the same before and after the step.
- A step with `source` set to a WSUS URL where nothing listens fails, because its search fails. Afterwards the `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate` key holds the values it held before the step.
- A `RunCommand` step sets `WUServer` and `AU\UseWUServer` under `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate`. A later `InstallUpdates` step runs with `source` set to a different WSUS URL. Afterwards both values hold the data that the `RunCommand` step set.
- Tests with a fake Windows Update Agent cover an update that fails once and then installs, an update that still fails at `max_passes` under each `missing` value, a failed search, a phase past its time limit, and a crash in each phase. The pass count and the saved policy values survive every reboot and crash.

Scope of BitLocker:
- On `main`: the types of `EnableBitLocker` and `SuspendBitLocker` in `deployarr-core`, the compiler rule for a `Restart` into WinPE after `EnableBitLocker`, and both actions in `crates/deployarr-core/tests/data/windows-11-pro.json`, the sample that uses every action ([#185](https://github.com/Tsukidy/deployarr/issues/185)). The server's Server rule is also on `main` ([#561](https://github.com/Tsukidy/deployarr/issues/561)).
- Remaining: the server's Home rule ([#1111](https://github.com/Tsukidy/deployarr/issues/1111)), and the agent's calls to `Win32_EncryptableVolume` in the full OS for both actions ([#1112](https://github.com/Tsukidy/deployarr/issues/1112), [#1113](https://github.com/Tsukidy/deployarr/issues/1113), [#1114](https://github.com/Tsukidy/deployarr/issues/1114)). See [BitLocker](architecture/bitlocker.md#bitlocker).

Check of BitLocker:
- On the UEFI VM, which runs Pro, a sequence with an `EnableBitLocker` step that sets `wait_secs` finishes. The OS volume is then fully encrypted with protection on. Its key protectors are one TPM protector and one numerical password. The run records the volume's conversion status and protection status when the step started, and whether `ProtectKeyWithTPM` succeeded.
- The lab reads that volume's recovery password on the VM. No agent log, event, server table, or file that deployarr wrote holds it. The deployment shows the numerical password protector's ID.
- The lab cuts the VM's power during that step's wait. After the restart, the step ends with the same protectors and no second numerical password.
- With `full_disk` set to `true` and `wait_secs` too short for the encryption, such as 10, the step fails, and its result names the timeout.
- With the deployarr boot ISO still attached, the run records whether `ProtectKeyWithTPM` returns `0x80310030`. If it does, the step fails, and its result says to remove the boot media.
- The same sequence runs once with each end state. The `CustomerOobe` run records whether `sysprep /oobe` ran while BitLocker protected the volume.
- A real PC that runs Pro does the same with its own TPM, and records the same states.
- The UEFI VM runs the sequence once without its virtual TPM, with the readiness check's `tpm_2_0` check off. The step fails by default. With `tpm_failure` set to `skip`, it ends with a warning, and the volume has no key protector and is not encrypted.
- On the encrypted UEFI VM, a `SuspendBitLocker` step with `restarts` set to 2 turns protection off. Protection stays off after the next restart and is on again after the second.
- The server refuses to save a sequence that applies a Home image and holds an enabled `EnableBitLocker` step, and the error names the edition ID. It refuses one that applies a Server image the same way, and the error names the installation type. The compiler rejects a `Restart` into WinPE after an `EnableBitLocker` step.

### M8. Task sequence editor and management UI

Scope:
- The tree editor, the step palette, a typed form for each action, and the condition builder.
- Version history with a diff view, and templates.
- The monitoring dashboard.
- Join profiles for a workgroup and a domain, and the join kinds that add-ons declare.
- The agent API's route that gives a running deployment one secret input when a step needs it, and the agent's `AddProvisioningPackage`. The input is the join password of a profile or the secret file of an `AddProvisioningPackage` step. See [What runs on the PC](architecture/add-ons.md#what-runs-on-the-pc).
- The domain join check. With a `Domain` profile, the agent fails the deployment in the full OS when the PC did not join the profile's domain. See [Directory join](architecture/directory-join.md#directory-join).
- Step kinds from add-ons in the palette, forms drawn from their schemas, the read-only view of a step whose add-on is unavailable, and plan errors. See [Task sequences stay loadable](architecture/add-ons.md#task-sequences-stay-loadable).
- Export and import of task sequences, with the descriptors of their add-on steps and the derived list of the add-ons they need.
- `ApplyJoinProfile` join slots in the built-in Windows client template.
- The built-in Windows Server template, with an `ActivateWindows` step at the start of its full-OS phase. See [Activation](architecture/activation.md#activation).
- The Server rule for join profiles. The server rejects a join profile from an add-on for a Server image at the points where it checks Home images. See [Directory join](architecture/directory-join.md#directory-join).
- Three add-ons, which prove the step, join kind, and importer extension points before the API freezes in M9:
  - `deployarr.entra-join`, for Entra ID join through bulk enrollment
  - `deployarr.autopilot`, for Autopilot registration
  - `deployarr.mdt-import`, an importer for MDT task sequences (`ts.xml`) that applies the conversions listed in [MDT 8450 binaries reference](research/mdt-8450-binaries.md#what-changes-in-deployarr). The owner can move it after the first release. The importer extension point then leaves API level 1.

Check:
- Build the standard Windows client sequence from scratch in the UI, then deploy with it in the lab. The lab has no uplink for this check, so the sequence has its `InstallUpdates` step turned off. It deploys to the UEFI VM, with Microsoft's KMS client setup key for Pro and `online` off.
- Edit a sequence while a deployment that uses it is running. The running deployment keeps its pinned version.
- The UEFI VM, which runs Pro, joins the lab domain. No file in `%WINDIR%\Panther` holds the join password afterward.
- The UEFI VM deploys again with a `Domain` profile whose join password is wrong. Windows Setup finishes, and the agent fails the deployment in the full OS with no retry. The error names the lab domain and what the PC reports instead.
- The UEFI VM deploys again with a `Domain` profile that names the lab domain by its NetBIOS name. The domain join check passes. See [Directory join](architecture/directory-join.md#directory-join).
- The BIOS VM, which runs Home, has no pre-staged record, so lookup reaches its order row by baseboard serial. The row sets a `Domain` profile. The deployment stops before the disk changes, and its error names the edition ID and the profile.
- The server refuses to save a sequence that applies a Server image and sets an Entra ID join profile, and the error names the installation type and the profile. It refuses a pre-staged record that sets that profile for such a sequence the same way.
- A human checks Entra ID join and Autopilot registration on Pro against a test tenant, because the lab has no tenant. The PC is a real PC of the kind the owner builds, and deployarr deploys it for the Entra ID join and for the Autopilot registration. Home supports neither (see [Directory join](architecture/directory-join.md#directory-join)).
- The lowered program for `deployarr.entra-join` holds one `AddProvisioningPackage` step and no command. Planning refuses a test add-on that expands to a `RunCommand` naming the enrollment package (item 9).
- On the UEFI VM, which runs Pro, a step that sets `JoinProfile` from a `Workgroup` profile to a join profile from an add-on fails, and so does one that sets it from an add-on's profile to `Domain`. A step that switches from `Workgroup` to `Domain` before the unattend file is written passes. See [Directory join](architecture/directory-join.md#directory-join).
- On the UEFI VM, a step after the `ApplyUnattend` step that switches `JoinProfile` from `Workgroup` to `Domain` fails, and so does one that switches from `Domain` to `Workgroup`. The error says that the join profile is fixed. See [Directory join](architecture/directory-join.md#directory-join).
- Disable `deployarr.entra-join`. The sequence that uses it opens, shows the step read-only, exports, and imports on a second server that never had the add-on. A deployment with it stops at the lookup screen with the reason, and its disk is untouched. Disable the step, and the sequence deploys.
- Upgrade `deployarr.autopilot` from a version with step config version 1 to one with version 2 while a deployment runs. The running deployment finishes on its frozen program. The next one deploys with the migrated config. The saved task sequence version is byte for byte the same before and after.
- Roll the upgrade back. The add-on's store matches its snapshot.
- The server refuses to uninstall `deployarr.autopilot`, and the refusal lists the sequence and the join profile that use it.
- The server refuses to uninstall a test add-on that has a resolver, a step kind, and a join kind. The refusal lists the sequence, the join profile, and the chain entry that use it.
- The MDT importer turns the 8456 `Client.xml` into a draft that passes `validate`, with a note for each step that it could not convert and for each `<defaultVarList>` entry that a converted step drops, such as Restart computer's `MessageTimeout`. No note holds a value. See [Core data shapes](architecture/mdt-importer.md#core-data-shapes).

### M9. Hardening and release

Scope:
- Admin login with local accounts, per-PC local admin passwords, secrets encryption, and the audit log.
- Backup and restore. They include add-on packages, add-on stores, grants, and the trust bundle version.
- A Windows installer, a Linux package, a container image, and how-to guides.
- The Windows installer registers the server's Event Log source with a message file, so Event Viewer shows each entry's text without a note. See [Log](architecture/server.md#log).
- The add-on API freezes at level 1. `wit/levels.toml` moves level 0 to level 1, `wit/PENDING_CHANGES.md` is cleared, and release builds refuse level 0.
- The root key ceremony, the first `addon-trust.json`, and official add-ons signed in the release pipeline. See [Package and signing](architecture/add-ons.md#package-and-signing).
- Password confirmation on add-on changes, which needs the admin login above.
- The pre-upgrade check in the installers, which names the add-ons that an upgrade would disable.
- The add-on author guide and the manifest and API reference, generated for each level from `wit/` and the `FormSchema` types.

Check:
- On a clean Windows Server and a clean Ubuntu server, install from the packages and deploy one real PC from each.
- A CI job fails when a released WIT file or a released level's row changes.
- An add-on built at the frozen level 1 installs on the release build. The release build refuses a level 0 build and shows both ranges.
- A restore on a clean server brings back every add-on, enabled as before, with its data.
- The installer, run against a server with an add-on that the new version cannot serve, names the add-on and stops for confirmation.
- No admin route except the sign-in answers without a session.
- After a deployment with a known local admin password, product key, and join password, a search of the server's database files finds none of them.
- The container image starts with an empty volume and shows the sign-in page. A new container on the same volume keeps the CA and the accounts.
- Two `ReadyToUse` deployments get different local admin passwords.
- The audit log names the account and the time of a sign-in, a saved sequence, and a reveal of a secret.

## After the first release

None of these are scheduled yet:

- BitLocker protectors that need a PIN or a startup key
- user state migration, the refresh scenario, and in-place upgrades
- image capture
- servicing of WinPE bases with DISM on a Windows server
- offline update and language packages
- local Group Policy packs, which an add-on step kind may provide
- an auto-logon session for installers that fail as LocalSystem
- iPXE and wimboot over HTTP for BIOS or Secure Boot off
- multicast
- PXE across routed subnets through DHCP relays, after a lab VM boots through a relay
- IPv6 PXE, with DHCPv6 option 59 and the Microsoft vendor options that ConfigMgr sends
- ARM64
- Linux deployment
- vendor driver catalogs from Dell, HP, and Lenovo, as the `deployarr.driver-catalogs` add-on with API level 2 (see below)
- a PowerShell module with MDT's `TSEnv:` and `TSEnvList:` drives, for porting MDT scripts
- a desktop program for the server, built with Tauri, that shows the web UI in its own window

API level 2 is the first proof that the add-on API grows without a break. Its scope is the `deployarr:library` package and the `[[schedule]]` manifest table, then `deployarr.driver-catalogs`. Its check is that every level 1 add-on from the release runs unchanged on the level 2 server, and that the level 1 server refuses the level 2 add-on with "this add-on needs a newer deployarr server". See [Extension points](architecture/add-ons.md#extension-points).

## Open questions

The add-on design session raised four questions with the owner. Each has a default, and none is needed before M9 freezes the add-on API. [One-way doors](architecture/add-ons.md#one-way-doors) names the doors that they shape.

- **Root signing keys.** Who holds the root keys that every server embeds, and how many must sign the trust bundle? The default is that the owner holds them offline, and that 2 of 3 sign the trust bundle.
- **Who signs add-ons.** Does the project sign every add-on, or do third parties get publisher entries in the trust bundle? The default is that the project signs the official add-ons, and admins can add their own local keys.
- **Support window.** How long does an old add-on API major version stay supported? The default is 24 months after its replacement ships.
- **SQL Server login.** How does deployarr sign in to SQL Server? The default is that Windows authentication works only when the deployarr server runs on Windows. On Linux, SQL Server uses SQL logins.

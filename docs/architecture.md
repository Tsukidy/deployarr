# Architecture

deployarr installs Windows on bare-metal PCs from one central server. A technician types the Windows product key. When lookup cannot find the PC, the technician also picks a task sequence from a list, or types its order number when the SQL order lookup add-on is installed. It copies the parts of Microsoft Deployment Toolkit (MDT) that work and fixes the faults listed in [MDT 8456 reference](research/mdt-8456.md) and [MDT 8450 binaries reference](research/mdt-8450-binaries.md). These pages explain the design and why each choice was made. For the build order, see [Roadmap](roadmap.md).

## Pages

Each page holds one part of the design. Read a page by outline first and then by section. A statement marked "(design decision)" records a choice, not a finding from a source. It is not an open question.

- [Requirements](architecture/requirements.md) lists the product owner's requirements, which drive every decision.
- [Components](architecture/components.md) shows the two programs, the server and the agent, and how they connect.
- [Deployment flow](architecture/deployment-flow.md) walks through one deployment from PXE boot to the finished PC.
- [Core data shapes](architecture/core-data-shapes.md) sketches the task sequence model in `deployarr-core`, with its parameter types and JSON format.
- [Task sequence engine](architecture/task-sequence-engine.md) covers how a task sequence compiles to a program, its conditions, its state on disk, and its variables.
- [MDT importer](architecture/mdt-importer.md) covers how the MDT importer turns MDT's steps and conditions into deployarr's.
- [Order lookup](architecture/order-lookup.md) covers the identity facts, the lookup chain, the data sources, and wipe safety.
- [Agent](architecture/agent.md) covers the agent program, the facts it gathers, its variable channel, its server and local-file modes, its start in WinPE, and its handoff from WinPE to the new OS.
- [End state](architecture/end-state.md) covers the two end states, their OOBE settings, the built-in Administrator account, and the answer files.
- [Activation](architecture/activation.md) covers the product key that a technician types and the `ActivateWindows` step.
- [Directory join](architecture/directory-join.md) covers workgroup and domain join, join profiles, and the Entra ID join and Autopilot add-ons.
- [Readiness check](architecture/readiness-check.md) covers the `CheckReadiness` action's hardware checks.
- [Drivers](architecture/drivers.md) covers the driver library, driver selection, the driver folder that M3 uses, and injection and verification.
- [Supported Windows releases](architecture/supported-windows-releases.md) lists the Windows releases that deployarr installs and the WinPE bases it accepts.
- [OS images](architecture/os-images.md) covers how the server imports an ISO, WIM, or ESD and exports its editions.
- [Disk layout and boot files](architecture/disk-layout-and-boot-files.md) covers the built-in disk layouts and the boot files.
- [BitLocker](architecture/bitlocker.md) covers the `EnableBitLocker` and `SuspendBitLocker` actions.
- [Applications](architecture/applications.md) covers application records, detection rules, and exit codes.
- [Windows Update](architecture/windows-update.md) covers the `InstallUpdates` action, its settings, sources, passes, and reboots.
- [Boot image](architecture/boot-image.md) covers how the server builds the WinPE boot image.
- [PXE](architecture/pxe.md) covers the boot chain, DHCP, BCD, and TFTP of the PXE responder.
- [Server](architecture/server.md) covers the server binary, its config file, its APIs, its deployment records, its content store, its certificates, its stop, and its log.
- [Add-ons](architecture/add-ons.md) covers the add-on runtime, packages and signing, capabilities, extension points, and the one-way doors.
- [Web UI](architecture/web-ui.md) covers the Leptos web UI.
- [Crate layout](architecture/crate-layout.md) lists the workspace's crates and folders.
- [Not in the first release](architecture/not-in-the-first-release.md) lists what stays out of the first release on purpose.

## Old anchors

The design was one page, and issues and old comments link to its anchors. This table gives the page that now holds each of them. `python3 tools/doc_section.py docs/architecture.md <anchor>` reads the table and prints the section from its page.

| Old anchor | Page |
| --- | --- |
| `requirements` | [Requirements](architecture/requirements.md#requirements) |
| `components` | [Components](architecture/components.md#components) |
| `deployment-flow` | [Deployment flow](architecture/deployment-flow.md#deployment-flow) |
| `core-data-shapes` | [Core data shapes](architecture/core-data-shapes.md#core-data-shapes) |
| `parameter-types` | [Core data shapes](architecture/core-data-shapes.md#parameter-types) |
| `json-format` | [Core data shapes](architecture/core-data-shapes.md#json-format) |
| `task-sequence-engine` | [Task sequence engine](architecture/task-sequence-engine.md#task-sequence-engine) |
| `compile-the-tree-into-a-flat-program` | [Task sequence engine](architecture/task-sequence-engine.md#compile-the-tree-into-a-flat-program) |
| `conditions` | [Task sequence engine](architecture/task-sequence-engine.md#conditions) |
| `state-on-disk-and-resume` | [Task sequence engine](architecture/task-sequence-engine.md#state-on-disk-and-resume) |
| `variables` | [Task sequence engine](architecture/task-sequence-engine.md#variables) |
| `order-lookup` | [Order lookup](architecture/order-lookup.md#order-lookup) |
| `identity-facts` | [Order lookup](architecture/order-lookup.md#identity-facts) |
| `lookup-chain` | [Order lookup](architecture/order-lookup.md#lookup-chain) |
| `data-sources` | [Order lookup](architecture/order-lookup.md#data-sources) |
| `write-guards` | [Order lookup](architecture/order-lookup.md#write-guards) |
| `wipe-safety` | [Order lookup](architecture/order-lookup.md#wipe-safety) |
| `agent` | [Agent](architecture/agent.md#agent) |
| `chassis-and-vm-facts` | [Agent](architecture/agent.md#chassis-and-vm-facts) |
| `tpm-version` | [Agent](architecture/agent.md#tpm-version) |
| `handoff-from-winpe-to-the-new-os` | [Agent](architecture/agent.md#handoff-from-winpe-to-the-new-os) |
| `end-state` | [End state](architecture/end-state.md#end-state) |
| `ready-to-use-oobe-settings` | [End state](architecture/end-state.md#ready-to-use-oobe-settings) |
| `built-in-administrator-account` | [End state](architecture/end-state.md#built-in-administrator-account) |
| `answer-files` | [End state](architecture/end-state.md#answer-files) |
| `activation` | [Activation](architecture/activation.md#activation) |
| `directory-join` | [Directory join](architecture/directory-join.md#directory-join) |
| `entra-id-join-add-on` | [Directory join](architecture/directory-join.md#entra-id-join-add-on) |
| `autopilot-add-on` | [Directory join](architecture/directory-join.md#autopilot-add-on) |
| `readiness-check` | [Readiness check](architecture/readiness-check.md#readiness-check) |
| `drivers` | [Drivers](architecture/drivers.md#drivers) |
| `library` | [Drivers](architecture/drivers.md#library) |
| `selection` | [Drivers](architecture/drivers.md#selection) |
| `injection-and-verification` | [Drivers](architecture/drivers.md#injection-and-verification) |
| `supported-windows-releases` | [Supported Windows releases](architecture/supported-windows-releases.md#supported-windows-releases) |
| `os-images` | [OS images](architecture/os-images.md#os-images) |
| `disk-layout-and-boot-files` | [Disk layout and boot files](architecture/disk-layout-and-boot-files.md#disk-layout-and-boot-files) |
| `bitlocker` | [BitLocker](architecture/bitlocker.md#bitlocker) |
| `no-pre-provisioning-in-winpe` | [BitLocker](architecture/bitlocker.md#no-pre-provisioning-in-winpe) |
| `how-the-agent-reaches-bitlocker` | [BitLocker](architecture/bitlocker.md#how-the-agent-reaches-bitlocker) |
| `enable-bitlocker` | [BitLocker](architecture/bitlocker.md#enable-bitlocker) |
| `calls` | [BitLocker](architecture/bitlocker.md#calls) |
| `tpm-failures` | [BitLocker](architecture/bitlocker.md#tpm-failures) |
| `used-space-and-full-disk` | [BitLocker](architecture/bitlocker.md#used-space-and-full-disk) |
| `device-encryption` | [BitLocker](architecture/bitlocker.md#device-encryption) |
| `home-and-other-limits` | [BitLocker](architecture/bitlocker.md#home-and-other-limits) |
| `suspend-bitlocker` | [BitLocker](architecture/bitlocker.md#suspend-bitlocker) |
| `applications` | [Applications](architecture/applications.md#applications) |
| `windows-update` | [Windows Update](architecture/windows-update.md#windows-update) |
| `update-settings` | [Windows Update](architecture/windows-update.md#update-settings) |
| `update-source` | [Windows Update](architecture/windows-update.md#update-source) |
| `update-passes` | [Windows Update](architecture/windows-update.md#update-passes) |
| `success-and-failure` | [Windows Update](architecture/windows-update.md#success-and-failure) |
| `reboots-and-resume` | [Windows Update](architecture/windows-update.md#reboots-and-resume) |
| `boot-image` | [Boot image](architecture/boot-image.md#boot-image) |
| `pxe` | [PXE](architecture/pxe.md#pxe) |
| `boot-chain` | [PXE](architecture/pxe.md#boot-chain) |
| `dhcp` | [PXE](architecture/pxe.md#dhcp) |
| `bcd` | [PXE](architecture/pxe.md#bcd) |
| `tftp` | [PXE](architecture/pxe.md#tftp) |
| `risks-to-settle-with-a-prototype-first` | [PXE](architecture/pxe.md#risks-to-settle-with-a-prototype-first) |
| `server` | [Server](architecture/server.md#server) |
| `add-ons` | [Add-ons](architecture/add-ons.md#add-ons) |
| `planned-add-ons` | [Add-ons](architecture/add-ons.md#planned-add-ons) |
| `runtime` | [Add-ons](architecture/add-ons.md#runtime) |
| `sql-connections` | [Add-ons](architecture/add-ons.md#sql-connections) |
| `http-connections` | [Add-ons](architecture/add-ons.md#http-connections) |
| `package-and-signing` | [Add-ons](architecture/add-ons.md#package-and-signing) |
| `api-levels-and-the-support-window` | [Add-ons](architecture/add-ons.md#api-levels-and-the-support-window) |
| `install-lifecycle` | [Add-ons](architecture/add-ons.md#install-lifecycle) |
| `capabilities-and-isolation` | [Add-ons](architecture/add-ons.md#capabilities-and-isolation) |
| `configuration-secrets-and-data` | [Add-ons](architecture/add-ons.md#configuration-secrets-and-data) |
| `extension-points` | [Add-ons](architecture/add-ons.md#extension-points) |
| `add-on-resolvers-and-wipe-authority` | [Add-ons](architecture/add-ons.md#add-on-resolvers-and-wipe-authority) |
| `task-sequences-stay-loadable` | [Add-ons](architecture/add-ons.md#task-sequences-stay-loadable) |
| `what-runs-on-the-pc` | [Add-ons](architecture/add-ons.md#what-runs-on-the-pc) |
| `known-limits` | [Add-ons](architecture/add-ons.md#known-limits) |
| `one-way-doors` | [Add-ons](architecture/add-ons.md#one-way-doors) |
| `web-ui` | [Web UI](architecture/web-ui.md#web-ui) |
| `crate-layout` | [Crate layout](architecture/crate-layout.md#crate-layout) |
| `not-in-the-first-release` | [Not in the first release](architecture/not-in-the-first-release.md#not-in-the-first-release) |

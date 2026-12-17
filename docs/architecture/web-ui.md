# Web UI

The UI is written in Leptos and compiled to WebAssembly, so it uses the same `deployarr-core` types as the server. The editor validates a task sequence with the same code the server runs when you save.

The web UI is the only admin interface in the first release. After it, a desktop program built with Tauri shows the same UI in its own window on the server. Tauri draws the window with the operating system's web view, so the program bundles no browser and stays in the Rust workspace.

The screens are these:

- Deployments: live progress, step timeline, logs, variable trace, missing drivers, and missing updates.
- Task sequences: a tree editor with a step palette, a typed form for each action, a condition builder, version history, and templates. Step kinds from add-ons appear in the palette under the add-on's name, with forms drawn from their schemas. Import opens a deployarr export, or another format through an importer add-on such as the MDT importer.
- OS images: import an ISO or WIM, then choose editions.
- Drivers: import packages, browse by hardware ID, manage profiles, and view missing-driver reports.
- Applications: upload files, set the command, the detection rule, and dependencies, and test detection.
- Order lookup: the lookup chain, with the resolvers that installed add-ons declare.
- Machines: pre-staged PCs, with CSV import.
- Join profiles: workgroup and domain settings, and the join kinds that add-ons declare, such as Entra ID and Autopilot.
- Boot images and PXE: build boot images, set the active image, and choose the PXE interfaces, the port 67 setting, whether UEFI PCs get the 2023-signed or the 2011-signed `bootmgfw.efi`, and the TFTP block and window sizes in the BCD templates. While UEFI PCs get the 2023-signed copy, the server refuses to set an image active that has no `bootmgfw_EX.efi`. While such an image is active, it refuses to switch UEFI PCs to the 2023-signed copy ([Boot chain](pxe.md#boot-chain)).
- Add-ons: each add-on with its version, a trust badge (Official, Verified publisher, Local key, or Unsigned), its state with the reason, and any pending upgrade. **Add add-on...** opens a file picker and then the review dialog. Each add-on has a page with these tabs:
  - Settings: the form and the connections, each with a test button
  - Actions
  - Activity: jobs, failures, and log lines tagged with the add-on
  - Permissions
  - Versions, with Roll back
  - Data: the store's size, an export, and Purge
  - Used by: task sequences, chain entries, join profiles, and running deployments
- Trust: the trust bundle's version and age, an import for a newer bundle, and the local keys.

The SQL order lookup add-on's settings hold its connections, its named queries, and its OS-code map. Its Test lookup action takes an order number or a serial number and shows the resolved task sequence and its trace.

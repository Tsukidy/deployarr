# Web UI

The UI is written in Leptos and compiled to WebAssembly, so it uses the same `deployarr-core` types as the server. The editor validates a task sequence with the same code the server runs when you save.

The web UI is the only admin interface in the first release. After it, a desktop program built with Tauri shows the same UI in its own window on the server. Tauri draws the window with the operating system's web view, so the program bundles no browser and stays in the Rust workspace.

## Build and serve

- `cargo xtask ui` builds the UI (design decision). It builds `deployarr-ui` for `wasm32-unknown-unknown` in release mode, runs wasm-bindgen's library on the result, and writes `index.html`, `deployarr_ui.js`, and `deployarr_ui_bg.wasm` into a folder. The folder is `ui` in cargo's target folder, or the one that `--out` names. The command empties it first.
- The build needs the `wasm32-unknown-unknown` target and nothing else. Trunk and `cargo-leptos` each need their own program installed, and download a `wasm-bindgen` command at build time. xtask instead links `wasm-bindgen-cli-support`, pinned to the exact version of the UI's `wasm-bindgen`, so the two change together in one pull request.
- `deployarr-ui` builds as a library on every target, so `cargo build --workspace` and `cargo test --workspace` need no wasm step. Its tests render the shell to HTML on the host, drive the Task sequences screen against a fake admin API, and render the Deployments screen and a deployment's page from recorded stream events. CI on Linux runs `cargo xtask ui`.
- The server serves the folder that the config's `ui_dir` names. See [Config file](server.md#config-file), which also says where the UI goes on an installed server, on Linux and on Windows. The UI answers every path that no other route takes. A path that names no file gets `index.html`, so a link such as `/task-sequences` opens the app.
- Until M9 adds staff sign-in, the UI answers only a client at `127.0.0.1` or `::1`, and refuses any other with 403, as the admin API does ([Owner input on #7, Q4](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). An IPv4 client on a dual stack listener shows as `::ffff:127.0.0.1`, and counts as `127.0.0.1`. With `admin_allow_remote = true` in the config file it answers every address, and each start logs a warning.
- The shell shows the product name and a link to each screen. M2 links Deployments and Task sequences.

## Task sequences JSON editor

M2's Task sequences screen edits a sequence as JSON. M8 replaces it with the tree editor and adds version history.

- The screen lists each sequence with its latest version, from `GET /api/v1/admin/task-sequences` ([Admin API](server.md#admin-api)). A click on one opens that version as indented JSON, with its fields in the order that the server writes them. When the text holds edits that no open or save has kept, the browser asks before the open replaces them.
- Each open and each save takes a number, and only the answer to the latest one changes the editor. A late answer to an earlier click never replaces what a later click asked for.
- As the text changes, the editor runs `deployarr_core::save::check`, the function that the server's save runs, with the same catalog, images, and readiness defaults. It lists each finding with its severity, its path, and its message. JSON that does not parse shows one error at the field that failed.
- The editor reads those inputs from `GET /api/v1/admin/check-inputs` when the screen opens ([Admin API](server.md#admin-api)). It keeps no catalog, images, or readiness defaults of its own. Until the inputs load, it shows that the browser does not check yet. When the route fails, it shows that the browser cannot check, and why. It never checks with empty inputs in their place, so it shows no finding that the server would not give. A test in `deployarr-server` gives the server an image, saves samples with errors, and checks that the server's findings equal the browser's with the inputs that the route answers.
- **Save** sends the text with `Content-Type: application/json`, and the screen shows the server's answer: the new version and its warnings, or every finding of a refused save. The button stays on while the browser shows an error ([Owner input on #775](https://github.com/Tsukidy/deployarr/issues/775#issuecomment-8001317895)), so the server's check stays the one that decides. It turns off while a save waits for its answer, so a double click stores one version, not two.
- The browser reads each answer of the admin API into the `deployarr-core` types that the server writes, `SaveAnswer`, `SequenceSummary`, and `CheckInputs`. An answer whose status does not fit its body shows as an error, not as a save.

## Deployments screen

M2's Deployments screen shows each deployment's progress live, from the admin API's server-sent event streams ([Deployments](server.md#deployments)). M5 adds the variable trace, missing drivers, and missing updates. M8 adds the monitoring dashboard.

- The screen lists each deployment from `GET /api/v1/admin/deployments/stream`, newest first, with its ID, the MAC address of its record, its state, its task sequence and pinned version, its current step, and the age of its last heartbeat. Each event of the stream adds a deployment or replaces it in its place, so the list changes with no reload. A failed deployment shows its error.
- A click on a deployment opens its page at `/deployments/<id>`. The page shows the deployment's row from the same stream, its step timeline, and its log lines, from `GET /api/v1/admin/deployments/{id}/events/stream`. The browser's `EventSource` sends `Last-Event-ID` when it reconnects, so the page gets each missed event once.
- The timeline pairs a step's events by node across the agent's runs, in the order of the agent's numbers, as [State on disk and resume](task-sequence-engine.md#state-on-disk-and-resume) says a consumer does. A step start opens a run of its step. A step end closes the step's open run, or makes a run with no start when none is open. A second step start for a node shows as the same step starting again, under the same step, and the run before it shows that it did not end. An event whose number the page holds changes nothing.
- A step shows its name, as an admin wrote it in the task sequence version that the deployment pins ([Owner input on #888](https://github.com/Tsukidy/deployarr/issues/888#issuecomment-8043421757)). A log line shows its severity, the name of its step or group, and its text. A log line's text or a failed step's reason that the agent [shortened](server.md#reports) ends with `(truncated)`.
- The names come from `GET /api/v1/admin/task-sequences/{id}/versions/{version}` ([Admin API](server.md#admin-api)), which the browser reads into `AuthoredSequence`. A screen fetches each version at most once per page load, whatever the number of deployments that pin it. The list fetches a version only when a deployment that pins it has a current step, and a deployment's page fetches only its own.
- When no name is known, a step shows its action and its node ID, such as `run_powershell 00000000-0000-4000-8000-000000000002`, and a log line shows the node ID in place of the name. This happens while the version loads, after its fetch fails, for a node that the version does not hold, such as one from an add-on's join slot, and for an empty name. A failed fetch shows no error, and the streams go on.
- A running deployment shows as not heard from when its last heartbeat, or its creation when the agent has sent none, is more than `deployarr_core::monitor::NOT_HEARD_FROM_SECS` before the browser's clock ([Owner input on #774](https://github.com/Tsukidy/deployarr/issues/774#issuecomment-8041126324)). That is three of the agent's 60-second heartbeat intervals, `HEARTBEAT_INTERVAL_SECS`, so three heartbeats in a row are late. The state then shows text such as `running, not heard from for 4 minutes`. A deployment that ended never shows as not heard from. The screen reads the clock every 5 seconds, so a deployment shows as not heard from with no event. A reboot stops the heartbeats, so a deployment can show as not heard from while its PC reboots into Windows Setup (inferred). MDT's monitor marks a computer Unresponsive only after four hours without an event, and only some of MDT's script helpers send heartbeat events ([Monitoring and the PowerShell host](../research/mdt-8450-binaries.md#monitoring-and-the-powershell-host)). The agent sends a heartbeat on a timer, so the screen can wait much less.
- While a step restarts Windows, the deployment stays `running`, and its current step is one of two things. Both are normal, and which one shows depends only on when the step's end event arrives. This holds for a `Restart` step and for a step whose exit code asks for a restart.
  - It is the step that restarts Windows while the server does not have the step's end event. The event can wait in the agent's queue file, and the agent sends it after the restart ([Agent](agent.md#agent)). Until then, the deployment's page shows the step as `has not ended`. When the event arrives, both screens go on with no reload.
  - It is `none` when the end event arrived before the restart, until the next step starts. This follows from the definition of `current_step` in [Deployments](server.md#deployments). That the list shows `none` through a whole restart is inferred, because no lab record notes it.
  - The [lab record](../research/m2-check-windows-11-26300.9457.md#the-ui-during-the-run) has the measured times. In it, the end event of a `Restart` step arrived after the restart in one case and before it in another. The end event of a step with exit code 3010 arrived before the restart. That such a step can also stay the current step is inferred, because its end event waits in the same queue file.
- When a stream drops, the screen says that the browser reconnects. When it closes for good, such as when the server holds no such deployment, the screen says so.
- The browser reads each event into the `deployarr-core` types that the server writes, `DeploymentSummary` and `StoredEvent` in `deployarr_core::monitor`.

## Screens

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

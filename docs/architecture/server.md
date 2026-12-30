# Server

- The server is one `tokio` binary. It uses `axum` for HTTPS, `rustls` for TLS, `sqlx` with SQLite for its own data, and a content store directory for files. It runs as a Windows service through `windows-service`, or as a systemd unit on Linux.
- Add-on calls run on a second `tokio` runtime with its own threads, so PXE, TFTP, and the agent API never share a worker with add-on code. See [Runtime](add-ons.md#runtime).
- The agent API covers sessions, the compiled plan, content manifests, server calls, events, logs, and the post-install device report.
- The admin API serves the web UI. Live progress reaches the UI over server-sent events.
- `GET /health` is outside both APIs. It answers `ok` to a client at any address, with no credential. CI reads it to check that the server started.
- Each deployment gets its own ID from the server. Succeeded and Failed are final states that later events cannot change. MDT's monitoring service keeps one record per computer, sets a finished record back to Running on its next event, and keeps no history.
- The agent queues events and sends them in the background with retries, plus a heartbeat on a timer. A slow or unreachable server never delays a step. MDT sends each event as a blocking call with a 60-second timeout, and its PowerShell steps send no events at all.
- The first start creates a private CA and a server certificate. Each boot image carries the CA certificate. See [Private CA](#private-ca).
- Secrets are encrypted at rest with a server key. This covers product keys, domain join passwords, and add-on secrets. Add-on secrets are connection credentials, such as an order database's password or a tenant's client secret, and secret settings, such as a bulk enrollment package.
  - The server has no local admin password. The local admin account of a `ReadyToUse` PC has a blank one ([Owner input on #1389](https://github.com/Tsukidy/deployarr/issues/1389#issuecomment-8225828799)). See [End state](end-state.md#built-in-unattend-template).
  - Until M9, the server also stores the secrets of a deployment unencrypted in its database, as [Private CA](#private-ca) says of the CA key. On Linux, the modes of the database files protect them, whatever the mode of the data folder is, as [Config file](#config-file) says. On Windows, the permissions of the data folder protect them.
- Staff sign in to the admin web UI with local deployarr accounts. The server stores each password as an argon2id hash. The first release has no other sign-in. Active Directory and OIDC sign-in can come later.

## Config file

`deployarr-server --config <file> serve` starts the server. It serves until SIGTERM or Ctrl+C stops it, as [Stop](#stop) says. `deployarr-server --config <file> ca-cert` prints the CA certificate in PEM form, and creates the CA first if the data folder has none. `deployarr-server --config <file> agent-config <output file>` writes the [agent config file](#agent-config-file), and creates the CA first if the data folder has none.

The config file is TOML. The first three keys are required, and `admin_allow_remote`, `ui_dir`, `driver_dir`, `server_url`, `readiness`, `wimlib_imagex`, `seven_zip`, `agent_exe`, and `local_admin_name` are optional:

```toml
data_dir = "data"
listen = ["0.0.0.0:8443"]
certificate_names = ["deploy.example.lan", "192.0.2.10"]
admin_allow_remote = false
ui_dir = "ui"
driver_dir = "drivers"
server_url = "https://deploy.example.lan:8443"
wimlib_imagex = "/usr/bin/wimlib-imagex"
seven_zip = "/usr/bin/7z"
agent_exe = "deployarr-agent.exe"
local_admin_name = "LocalAdmin"

[readiness.windows_11]
memory = { min_mib = 8192, mode = "fail" }
tpm_2_0 = "warn"
```

- `data_dir` is the data folder. A relative path is relative to the config file's folder, because a Windows service starts in `System32`.
- `listen` lists each address and port that the HTTPS listener binds. It names at least one.
- `certificate_names` lists the DNS names and IP addresses that agents and browsers use to reach the server. It may be empty.
- `admin_allow_remote` lets the admin API and the web UI answer a client at any address. It is `false` when the file leaves it out, so they answer only `127.0.0.1` and `::1`, and each start with it on logs a warning ([Owner input on #7, Q4](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). With it on, every host that reaches the server can also read the secrets of each deployment, such as the shared local admin password, until M9 adds staff sign-in. See [Admin API](#admin-api).
- `ui_dir` is the folder of the web UI's files, which `cargo xtask ui` writes. A relative path is relative to the config file's folder. When the file leaves it out, it is the folder `ui` beside the server's executable (design decision). A start whose folder holds no `index.html` logs a warning and still serves. See [Build and serve](web-ui.md#build-and-serve).
- On an installed server, the UI goes in `/usr/local/share/deployarr/ui` on Linux, and the config names that folder as `ui_dir`. On Windows, it goes in the folder `ui` beside `deployarr-server.exe`, the default, so the config leaves `ui_dir` out ([Owner input on #787](https://github.com/Tsukidy/deployarr/issues/787#issuecomment-7962646007)). [Stop](#stop) describes the systemd unit and the Windows service.
- `driver_dir` names the one driver folder that the server reads its driver packages from, until M6 builds the [library](drivers.md#library). A relative path is relative to the config file's folder. [Driver folder](drivers.md#driver-folder) says what a scan stores.
  - The server scans the folder at each start, before it listens, and when an admin sends `PUT /api/v1/admin/drivers/scan`. So a start takes as long as it takes to read every file of the packages.
  - When the file leaves the key out, the server has no driver packages and logs no warning (design decision).
  - A folder that is missing or holds no package gives no packages and logs a warning, and the server starts.
  - When the scan of a start fails, such as on a file that the server may not read, the server logs the error, keeps the packages of the last scan, and starts (design decision).
- `server_url` is the URL that agents use to reach the server, which the [agent config file](#agent-config-file) holds. It is `https://` and a host with an optional port, with no path. Its host is a name in `certificate_names`, or `localhost`, `127.0.0.1`, or `::1`, so that the server certificate covers it. `agent-config` refuses to run when the file leaves it out. The server takes the URL from the config file because a server can have several names and addresses, and only the admin knows which one the PCs reach ([Owner input on #767](https://github.com/Tsukidy/deployarr/issues/767#issuecomment-8001317468)).
- `readiness` holds the readiness defaults, in one optional table for each image kind: `readiness.windows_11`, `readiness.windows_10`, and `readiness.server` (design decision). [Readiness check](readiness-check.md#readiness-check) says how a sequence uses them.
  - Each table takes the six checks under the names that a `CheckReadiness` step's JSON uses: `memory`, `disk`, `processor`, `uefi`, `tpm_2_0`, and `secure_boot`. So an admin writes a check the same way in both places.
  - `memory` holds `min_mib` in MiB, `disk` holds `min_gb` in decimal GB, and `processor` holds `min_cores`. Each minimum is a whole number from 0 to 4294967295. Each of these three checks also holds its `mode`, and needs both.
  - `uefi`, `tpm_2_0`, and `secure_boot` are each a mode. A mode is `"fail"`, `"warn"`, or `"off"`.
  - A check that the file leaves out keeps the value that the server ships with.
  - The server reads the file at its start, so a change takes effect at the next start.
- `wimlib_imagex` is the path of the `wimlib-imagex` program, which imports [OS images](os-images.md#os-images) and [WinPE bases](boot-image.md#boot-image) and builds [boot images](#boot-images). A relative path is relative to the config file's folder. When the file leaves it out, the server runs `wimlib-imagex` by name, and the operating system finds it (design decision). Linux searches the `PATH`, and Ubuntu's package `wimtools` installs the program there. Windows also searches the folder of `deployarr-server.exe`. The server does not check for the program at its start. An import or a build that cannot start it answers with an error that names this key.
- `seven_zip` is the path of the 7-Zip program, which reads a [Windows ISO](#windows-isos). The rules of `wimlib_imagex` apply to it too. When the file leaves it out, the server runs `7z` by name (design decision). Ubuntu's package `7zip` installs the program under that name. On Windows, name the full path of `7z.exe`, unless its folder is in the `PATH`.
- `agent_exe` is the path of the agent's executable, `deployarr-agent.exe`, which a [boot image](boot-image.md#boot-image) build adds to the image. A relative path is relative to the config file's folder. When the file leaves it out, it is `deployarr-agent.exe` beside the server's executable, on Linux too (design decision). The server reads the file at each build and does not check for it at its start. A build that cannot read it answers with an error that names this key.
- `local_admin_name` names the local admin account of each `ReadyToUse` deployment from WinPE. The account has a blank password, and no key sets one ([Owner input on #1389](https://github.com/Tsukidy/deployarr/issues/1389#issuecomment-8225828799)).
  - It is `LocalAdmin` when the file leaves it out. It has 1 to 20 characters and does not end with a period. It holds more than periods and spaces, no control character, and none of `" / \ [ ] : ; | = , + * ? < > @ %`. These are the rules of [`NetUserAdd`](https://learn.microsoft.com/en-us/windows/win32/api/lmaccess/nf-lmaccess-netuseradd), of [`New-LocalUser`](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.localaccounts/new-localuser?view=powershell-5.1), and of the unattend file's [`Name`](https://learn.microsoft.com/en-us/windows-hardware/customize/desktop/unattend/microsoft-windows-shell-setup-useraccounts-localaccounts-localaccount-name) setting together.
  - The name is not `NONE`, which the `Name` setting reserves, and not one of Windows' [default local accounts](https://learn.microsoft.com/en-us/windows/security/identity-protection/access-control/local-accounts): `Administrator`, `Guest`, `DefaultAccount`, `WDAGUtilityAccount`, and `HelpAssistant`. Case does not matter. Windows also refuses a name that a group on the PC has, such as `Users`. The server does not check that, because group names differ by the image's language.
- An unknown key at any level, a readiness check without its minimum or its mode, a value of the wrong type, a name that is neither a DNS name nor an IP address, a `server_url` that breaks its rule, or a local admin name that breaks its rule stops the start. The error of a file that does not parse gives the line's number. It never quotes the line, because the line can hold a secret that someone put in the file.

The data folder holds `deployarr.db`, the SQLite database, `pki/`, the certificates, and `content/`, the [content store](#content-store). Each start runs the migrations that the binary embeds and the database has not run yet. The queries are checked at run time, so a build needs no database.

On Linux, only the server's own user can read the database and the content store, whatever the mode of the data folder is:

- `deployarr.db`, `deployarr.db-wal`, and `deployarr.db-shm` have mode 0600. The server creates `deployarr.db` with that mode before SQLite opens it, and SQLite gives a new `-wal` or `-shm` file the mode of the database file. A start also gives the mode to each of the three files that exists and gives the group or other users any right. When it cannot change the mode, it stops with an error that names the file.
- `content/` has mode 0700, for a new folder and for one that exists. Nobody else can reach the files below it, so their modes do not matter.
- The server creates a missing data folder with mode 0700. It never changes the mode of a data folder that exists, because an admin can name a folder that holds other things. While the group or other users have any right on the folder, each start logs a warning that names it and says to remove those rights ([Owner input on #1420](https://github.com/Tsukidy/deployarr/issues/1420#issuecomment-8225926224)).
- On Windows, the server does not set or check permissions. Its files inherit the permissions of the data folder.

SQLite gives its write lock to one connection at a time.

- A write that meets a held write lock waits up to 30 seconds for it, the busy timeout that `deployarr-server`'s `db::BUSY_TIMEOUT` holds, and then fails (design decision). It is half the 60 seconds that the agent waits for an answer, as [Agent](agent.md#agent) says. So an agent whose request waits that long once still gets the server's answer. The database is in WAL mode, so a read does not wait for the write lock.
- Two transactions begin with `BEGIN IMMEDIATE`: the one that stores a new deployment and the one that stores an event batch. Each takes the write lock before its first statement, so it waits for the lock only there. The one that stores an event batch reads the credential first, so nobody ends the deployment between that check and the commit. The transaction that stores the driver packages of a scan starts with a write, so it also takes the lock before it reads. Each other write that a request makes is one statement.
- A transaction that reads before it writes must use `BEGIN IMMEDIATE`. In a deferred transaction, SQLite refuses the write at once, with no wait, when another connection wrote after the read ([Isolation in SQLite](https://www.sqlite.org/isolation.html)).
- A request whose write waits past the busy timeout answers 500, and that write stores nothing in the database. The server's log says that another connection held the write lock for longer than the busy timeout.

## Admin API

The admin API answers JSON under `/api/v1/admin`. The `v1` changes only when a route changes in a way that breaks a client (design decision). A path under `/api/v1/admin` that names no route gets 404, not the web UI's page.

- Until M9 adds staff sign-in, the admin API answers only a client at `127.0.0.1` or `::1`, and refuses any other with 403 ([Owner input on #7, Q4](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). An IPv4 client on a dual stack listener shows as `::ffff:127.0.0.1`, and counts as `127.0.0.1`. With `admin_allow_remote = true` it answers every address, and each start logs a warning. The agent API listens on every address in `listen`.
- The owner's decision covers the web UI too, so it follows the same rule.
- A save needs `Content-Type: application/json` (design decision). A web page on another origin cannot send that type without a CORS preflight, and the server allows none. So a page that a browser on the server opens cannot save through the loopback address.
- An upload and a driver scan use `PUT` for the same reason (design decision). A web page on another origin cannot send a `PUT` without a CORS preflight.

| Route | Answer |
| --- | --- |
| `GET /api/v1/admin/task-sequences` | Each sequence as `{"id", "name", "latest_version"}`, by ID. `name` comes from the latest version. |
| `POST /api/v1/admin/task-sequences` | Saves the task sequence JSON in the body, which the request marks `Content-Type: application/json`. 415 when it does not. 413 when the body is larger than 2 MiB. 201 with `{"saved": {"id", "version", "findings"}}`, where `findings` holds the warnings. 422 with `{"refused": {"findings"}}` when a finding is an error, or with `{"unreadable": {"path", "message"}}` when the JSON does not parse. |
| `GET /api/v1/admin/check-inputs` | The save check's inputs as `{"catalog", "images", "readiness"}`, the JSON form of `deployarr_core::save::CheckInputs`. `catalog` is keyed by add-on ID, `images` maps each image name to `{"installation_type", "build"}`, and `readiness` holds the defaults of `windows_11`, `windows_10`, and `server`. See [Task sequence versions](#task-sequence-versions). |
| `GET /api/v1/admin/task-sequences/{id}/versions/{version}` | The JSON of that version, as the server stored it. 404 when it is not stored. |
| `PUT /api/v1/admin/content/{name}` | Stores the body in the [content store](#content-store) and names it `{name}` in the content library. The name may hold `/`, such as `scripts/append.ps1`. 201 with `{"name", "sha256", "size"}`, where `sha256` is 64 lowercase hex digits and `size` counts bytes. |
| `GET /api/v1/admin/drivers` | What the latest scan of the [driver folder](drivers.md#driver-folder) stored, as `{"packages", "rejected"}`. Each package is `{"path", "classes"}`, and each rejected INF file is `{"path", "reason"}`, both by path. |
| `PUT /api/v1/admin/drivers/scan` | Scans the driver folder that the config names and answers 200 as `GET /api/v1/admin/drivers` does. The request needs no body. 500 when the scan fails, and then the packages of the last scan stay. |
| `GET /api/v1/admin/os-images` | Each stored OS image as `{"name", "edition_id", "installation_type", "build", "sha256", "size", "recovery_partition_size", "imported_at"}`, by name. See [OS images](#os-images). |
| `POST /api/v1/admin/os-images/editions` | The editions of the WIM or ESD file that the body names, as `{"editions": [...]}`. See [OS images](#os-images) for the body and each error. |
| `POST /api/v1/admin/os-images/import` | Imports the editions that the body names, and answers when the import ends, with what became of each one. See [OS images](#os-images). |
| `GET /api/v1/admin/winpe-bases` | Each stored WinPE base as `{"name", "arch", "version", "report", "sha256", "size", "imported_at"}`, by name. See [WinPE bases](#winpe-bases). |
| `POST /api/v1/admin/winpe-bases/import` | Imports the WIM file that the body names as a WinPE base, and answers when the import ends. See [WinPE bases](#winpe-bases). |
| `GET /api/v1/admin/isos` | Each imported Windows ISO as `{"name", "path", "boot_files", "missing_boot_files", "imported_at"}`, by name. See [Windows ISOs](#windows-isos). |
| `POST /api/v1/admin/isos/editions` | The editions of the Windows ISO that the body names, as `{"editions": [...]}`. See [Windows ISOs](#windows-isos). |
| `POST /api/v1/admin/isos/import` | Imports the editions that the body names, the WinPE base, and the boot files of a Windows ISO, and answers when the import ends, with what became of each part. See [Windows ISOs](#windows-isos). |
| `GET /api/v1/admin/boot-images` | Each stored boot image as `{"id", "base", "base_sha256", "driver_packages", "f8", "sha256", "size", "built_at"}`, newest first. See [Boot images](#boot-images). |
| `POST /api/v1/admin/boot-images` | Builds a boot image from the WinPE base that the body names, and answers when the build ends. See [Boot images](#boot-images). |
| `GET /api/v1/admin/pre-staged-records` | Each pre-staged record as `{"mac", "task_sequence", "variables"}`, by MAC address. |
| `POST /api/v1/admin/pre-staged-records` | Stores the pre-staged record in the body, which the request marks `Content-Type: application/json`. 415 when it does not. 413 when the body is larger than 2 MiB. 201 with the record as stored. 422 with `{"refused": {"path", "message"}}` when the record breaks a rule in [Pre-staged records](#pre-staged-records), or 409 with the same shape when a record for its MAC address exists. |
| `DELETE /api/v1/admin/pre-staged-records/{mac}` | Deletes the record for that MAC address, written in either form that the record takes. 204, or 404 when there is none. |
| `GET /api/v1/admin/pxe/settings` | Every PXE setting, as [PXE settings](#pxe-settings) shows. |
| `PUT /api/v1/admin/pxe/settings` | Replaces every PXE setting with the ones in the body, which the request marks `Content-Type: application/json`. 415 when it does not. 413 when the body is larger than 2 MiB. 200 with `{"saved": {...}}`, which holds the settings as stored. 422 with `{"refused": {"path", "message"}}` when a value does not parse or is out of its range. See [PXE settings](#pxe-settings). |
| `GET /api/v1/admin/deployments` | Each deployment as `{"id", "mac", "state", "error", "task_sequence", "version", "current_step", "last_heartbeat_at", "created_at"}`, newest first. See [Deployments](#deployments). |
| `GET /api/v1/admin/deployments/stream` | A server-sent event stream of the deployment list. Each event's data is one deployment, written as the list writes it. See [Deployments](#deployments). |
| `GET /api/v1/admin/deployments/{id}/events` | The deployment's stored events, each as `{"seq", "number", "received_at", "event"}`, in the order that the server stored them. 404 when the server holds no such deployment. |
| `GET /api/v1/admin/deployments/{id}/events/stream` | A server-sent event stream of the deployment's events, written as the events route writes them, with `seq` as each event's ID. 400 when `Last-Event-ID` is not a whole number, and 404 when the server holds no such deployment. |
| `PUT /api/v1/admin/deployments/{id}/end` | Ends a running deployment as Failed, with the error `an admin ended the deployment`. The request needs no body. 200 with how the deployment ended, `"succeeded"` or `{"failed": {"reason"}}`. A deployment that had already ended does not change, and the answer holds its result. 404 when the server holds no such deployment. See [Deployments](#deployments). |
| `GET /api/v1/admin/deployments/{id}/variables` | The deployment's variables, each as `{"name", "secret", "value", "source"}`, in name order. A secret variable has no `value`. 404 when the server holds no such deployment. See [Deployments](#deployments). |
| `GET /api/v1/admin/deployments/{id}/secrets` | The deployment's secret variables, each as `{"name", "value", "source"}`, in name order. 404 when the server holds no such deployment. See [Deployments](#deployments). |
| `GET /api/v1/admin/deployments/{id}/facts` | `{"facts": {...}}` with the facts that the agent sent, each unknown one as `null`, or `{"facts": null}` when it sent none. 404 when the server holds no such deployment. |
| `GET /api/v1/admin/deployments/{id}/log` | The final log, as the bytes that the agent uploaded. 404 when the agent has sent none, or when the server holds no such deployment. |

`deployarr_core::save` holds the types of the save answer and its findings, so the web UI reads the answer the server writes. Each finding is `{"node", "path", "severity", "message"}`, with the path written like a parse error's, such as `root.children[1]`.

### Task sequence versions

- A save parses the JSON with `TaskSequence::from_json`, and checks it with `plan::validate` with the save check's inputs: the catalog, the images, and the readiness defaults. Those come from one source in the server, `AppState::inputs`, which gives a `deployarr_core::save::CheckInputs`. The save route and `GET /api/v1/admin/check-inputs` read it, so the web UI's editor checks with the same inputs. The planning of a deployment takes the same readiness defaults, and reads the stored images itself, because it also needs their blobs. The readiness defaults come from the `readiness` tables of the [config file](#config-file). The images are the stored [OS images](#os-images), read again for each request, so an import takes effect at the next save or plan. The server stores no add-ons yet, so the source holds an empty `Catalog`. The ticket that stores them fills it. A finding of error severity refuses the save, and the server stores nothing. A sequence with an enabled `apply_os_image` step that names no stored image fails `UnknownImage`.
- From M4 on, a save also warns when the sequence needs a WinPE optional component that the active boot image lacks. The save succeeds. [Boot image](boot-image.md#boot-image) gives the rule.
- Each save that passes stores a new version, and no version ever changes. A trigger in the database refuses an update.
- The versions of each sequence ID count from 1, and each save takes the sequence's latest version plus 1 (design decision). The server ignores the `version` that the saved JSON holds, and writes its own number into the stored JSON. So the stored JSON of version 3 says `"version": 3`, and every version from 1 to the latest is stored.
- Two saves at the same time take different numbers. A save that finds its number taken reads the latest version again.
- The server stores the JSON as `TaskSequence`'s serializer writes it, so each default is written out.

### OS images

An admin imports the editions of a WIM or ESD file on the server host. [OS images](os-images.md#os-images) gives the rules of an import and the reasons.

`POST /api/v1/admin/os-images/editions` takes the file's absolute path, such as `{"path": "/srv/install.esd"}`, and lists each edition:

```json
{
  "editions": [
    {
      "index": 6,
      "name": "Windows 11 Pro",
      "edition_id": "Professional",
      "installation_type": "Client",
      "build": "26100",
      "arch": "9",
      "refusal": null
    }
  ]
}
```

- Each value is the text of the image's XML, and `null` when the XML lacks it. An `arch` of `9` is x64. `refusal` says why the server does not import the edition, and is `null` when it does.

`POST /api/v1/admin/os-images/import` takes the path, and the index and the new name of each chosen edition:

```json
{
  "path": "/srv/install.esd",
  "editions": [{ "index": 6, "name": "win11-24h2-pro-x64" }]
}
```

- It answers 200 with `{"editions": [{"index", "name", "result"}]}`, in the order of the request. `result` is `{"imported": {...}}` with the image as the list writes it, `{"refused": {"message"}}` for an edition outside the installed set, or `{"failed": {"message"}}` when the export, the check of the exported data, or the write failed. One edition that is refused or that fails does not stop the others (design decision).
- `edition_id` of a stored image is `null` when the image has none. `installation_type` is `client`, `server`, or `server_core`. `sha256` and `size` are those of the exported WIM in the [content store](#content-store). `recovery_partition_size` is the size in bytes of the Recovery partition that the image needs, and `null` when the image has no `winre.wim`, so the import's answer says which it is. An image that was imported before the server stored this size also shows `null`, until it is imported again.
- The answer comes when the import ends, which can take many minutes. A client that closes the connection stops the import, and so does a stop of the server after its 10 seconds (design decision). The images stored before then stay.
- Both routes need `Content-Type: application/json`, for the reason that a save does, and answer 415 without it and 413 for a body larger than 2 MiB. So a web page on another origin cannot make the server open a file.
- 422 with `{"unreadable": {"path", "message"}}` when the body does not parse. 422 with `{"refused": {"path", "message"}}` when the path is not absolute, the file is no readable image, an index is not in the file, or two editions have one name. `path` names the field, such as `path` or `editions[1].index`. The message holds the tool's output when `wimlib-imagex` refused the file.
- 500 with `{"failed": {"message"}}` when the server cannot run `wimlib-imagex`. The message says how to fix it.
- A failed run of `wimlib-imagex info` refuses the file with 422 only when the tool found a fault with it, which is an exit code from 1 to 126 other than 39. That includes 47 and 50, for a file that the tool cannot open or read, because another path or other permissions cure that (design decision). Every other failed run answers 500, and the message holds the tool's status and output. These are a run that a signal ended, one past its time limit, exit code 39 for too little memory, and a code outside 1 to 126, such as 127 for a missing shared library or 255 when the tool cannot write its output.
- With a 422 or a 500, the server stored nothing.

### WinPE bases

An admin imports a WIM file on the server host as a WinPE base. [Boot image](boot-image.md#boot-image) gives the rules of an import and the reasons.

`POST /api/v1/admin/winpe-bases/import` takes the file's absolute path and the name of the base, such as `{"path": "/srv/winpe.wim", "name": "adk-26100"}`. It answers 200 with the base, as the list writes it:

```json
{
  "name": "adk-26100",
  "arch": "x64",
  "version": "10.0.26100",
  "report": {
    "bootmgfw_ex": true,
    "fonts_ex": true,
    "optional_components": []
  },
  "sha256": "fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197",
  "size": 340134390,
  "imported_at": 1798614386
}
```

- `arch` is always `x64`, because the server refuses any other. `bootmgfw_ex` says whether the base holds `Windows\Boot\EFI_EX\bootmgfw_EX.efi`, and `fonts_ex` whether it holds `Windows\Boot\Fonts_EX`. `optional_components` names each WinPE optional component that the base holds, such as `WinPE-WMI`. The ADK's own `winpe.wim`, which the example shows, holds none. `sha256` and `size` are those of the file in the [content store](#content-store), which is the imported file byte for byte.
- 422 with `{"refused": {"path", "message"}}` when the name is empty, the path is not absolute, the file is no readable image, its first image is outside the WinPE set, or its data is damaged. `path` names the field. For an image outside the set, the message names the architecture, the version with its build, and the installation type that the server found.
- The other answers, and what a closed connection does, are those of an [OS image](#os-images) import. A check of the data that does not reach its end answers 500, not 422, because it does not show that the data is damaged. With a 422 or a 500, the server stored nothing.

### Windows ISOs

An admin imports a Windows ISO on the server host in one call. [OS images](os-images.md#os-images) gives the rules of an import, the reasons, and the list of the boot files.

`POST /api/v1/admin/isos/editions` takes the ISO's absolute path, such as `{"path": "/srv/windows.iso"}`, and lists the editions of its `install.wim` or `install.esd` as the list of a [WIM file](#os-images) does. It extracts that file first, so it can take minutes.

`POST /api/v1/admin/isos/import` takes the path, a name for the ISO, and the chosen editions:

```json
{
  "path": "/srv/windows.iso",
  "name": "win11-24h2",
  "editions": [{ "index": 6, "name": "win11-24h2-pro-x64" }]
}
```

It answers 200 with what became of each part:

```json
{
  "editions": [{ "index": 6, "name": "win11-24h2-pro-x64", "result": { "imported": {} } }],
  "winpe_base": { "refused": { "message": "the ISO holds no `sources/boot.wim`" } },
  "boot_files": {
    "imported": {
      "name": "win11-24h2",
      "path": "/srv/windows.iso",
      "boot_files": {
        "bootmgr": {
          "sha256": "fbcbdb1c6651ab3a69384e9d4f95f2c02321318603849453b252e21e827c8197",
          "size": 473364
        }
      },
      "missing_boot_files": ["boot/bcd", "boot/fonts"],
      "imported_at": 1798614386
    }
  }
}
```

- `editions` is the answer of an [OS image](#os-images) import, whose image the example leaves out.
- `winpe_base` is `{"imported": {...}}` with the base as the [list](#winpe-bases) writes it, `{"refused": {"message"}}` when the ISO has no `boot.wim` or the server refuses it, or `{"failed": {"message"}}`. The base gets the name of the ISO, and replaces a base that has it.
- `boot_files` is `{"imported": {...}}` with the ISO as `GET /api/v1/admin/isos` writes it, or `{"failed": {"message"}}`. Each path is in lowercase and has `/`. `missing_boot_files` lists each file of the list that the ISO lacks, and each fonts folder with no font. An import under a stored name replaces that ISO's row.
- 422 with `{"refused": {"path", "message"}}` when the name is empty, the path is not absolute, the file is no readable ISO or holds no editions, its files are [too large](os-images.md#os-images) for its size, or a chosen edition breaks a rule of an OS image import. `path` names the field. `7z l` finds a fault with the file when it ends with exit code 2.
- 500 with `{"failed": {"message"}}` when the server cannot run 7-Zip or `wimlib-imagex`, or when 7-Zip does not extract the files. 7-Zip gives a full disk and damaged data the same exit code, so the message holds its output and does not blame the path.
- The other answers, and what a closed connection does, are those of an OS image import. With a 422 or a 500, the server stored nothing.

### Boot images

An admin builds a boot image from a stored WinPE base. [Boot image](boot-image.md#boot-image) gives the steps of a build, the files in the image, and the reasons.

`POST /api/v1/admin/boot-images` takes the name of the base, such as `{"base": "adk-26100"}`. Two keys are optional:

- `driver_classes` lists the device classes whose driver packages go in the image, such as `["Net", "SCSIAdapter", "HDC", "System"]`. It replaces the default list, which is the first three. Case does not matter. An empty list adds no drivers.
- `f8` is `true` to let F8 open a command prompt in WinPE. It is `false` by default.

It answers 200 with the image, as the list writes it. When the server holds an image of the same recipe, it answers that one and builds nothing.

- `id` is the SHA-256 of the recipe. `base` is the name of the base at the build, and `base_sha256` its file, because a later import can give the name to another file. `driver_packages` lists the packages in the image by their paths in the driver folder. `sha256` and `size` are those of the `boot.wim` in the [content store](#content-store).
- 422 with `{"refused": {"path": "base", "message"}}` when the server holds no base of that name, or when the base has an `Unattend.xml` or `Autounattend.xml` at its root.
- 500 with `{"failed": {"message"}}` when a step of the build fails. The message holds the tool's output when `wimlib-imagex` failed. It names `agent_exe` when the server cannot read the agent's executable, and `server_url` when the config file has none.
- The answers to a wrong body, and what a closed connection does, are those of an [OS image](#os-images) import. With a 422 or a 500, the server stored nothing.

### Pre-staged records

A pre-staged record names one PC by one MAC address, and gives the task sequence it deploys and optional variables. The `PreStaged` resolver matches a PC to its record, as [Lookup chain](order-lookup.md#lookup-chain) says.

```json
{
  "mac": "00:15:5D:01:02:03",
  "task_sequence": "W11-PRO-STD",
  "variables": [
    { "name": "OSDComputerName", "value": { "scalar": "PC-042" } },
    { "name": "Applications", "value": { "list": ["7zip", "Firefox"] } }
  ]
}
```

- `mac` is six pairs of hex digits split by `:` or by `-`, in either case. The server stores and writes it in upper case split by `:` (design decision). It refuses a blank MAC address or a known placeholder, such as `00:00:00:00:00:00`, as `IdentityFact::is_placeholder` decides, because two PCs could share it.
- The server holds at most one record for each MAC address (design decision), so a match names one record.
- The server refuses a record whose `task_sequence` it does not store. A record names the sequence and not a version.
- `variables` may be left out. Each entry's `name` is a variable that a task sequence can set, so it does not start with `_`. Each `value` is written as the variable store writes a value. Two entries that name one variable, in any case, are refused.
- A record's variables reach the deployment with `{"lookup": "pre_staged"}` as their source, as [Variables](task-sequence-engine.md#variables) describes. Each one is plain, not secret (design decision), so a record holds no secret.
- A refusal names the field, such as `mac`, `task_sequence`, or `variables[1].name`, and the server stores nothing.
- A record is not edited in place. An admin deletes it and creates it again.

### PXE settings

The admin API reads and replaces the PXE settings. This is what a new server holds:

```json
{
  "interfaces": [],
  "skip_port_67": false,
  "uefi_boot_manager": "signed_2023",
  "bcd_block_size": 1456,
  "bcd_window_size": 8,
  "tftp_retransmit_secs": 5,
  "tftp_retries": 5
}
```

| Setting | Value | Default |
| --- | --- | --- |
| `interfaces` | The interfaces that the PXE services listen on, by MAC address, in either form that a [pre-staged record](#pre-staged-records) takes | none |
| `skip_port_67` | `true` leaves UDP port 67 to another DHCP server on the host, as [DHCP](pxe.md#dhcp) says | `false` |
| `uefi_boot_manager` | `"signed_2023"` or `"signed_2011"`, the copy of `bootmgfw.efi` that UEFI PCs get, as [Boot chain](pxe.md#boot-chain) says | `"signed_2023"` |
| `bcd_block_size` | `ramdisktftpblocksize` in the [BCD](pxe.md#bcd) templates, 512 to 32768 bytes | 1456 |
| `bcd_window_size` | `ramdisktftpwindowsize` in the BCD templates, 1 to 32 blocks | 8 |
| `tftp_retransmit_secs` | The [TFTP](pxe.md#tftp) retransmit timer, 1 to 60 seconds | 5 |
| `tftp_retries` | How many times the TFTP server sends again before it ends the transfer, 1 to 20 | 5 |

- The settings live in SQLite and not in the config file (design decision). An admin changes them on the [web UI](web-ui.md#screens) while the server runs, and the server never writes its config file.
- A new server names no interface, so it answers no PXE request until an admin chooses one.
- The top of each BCD size's range is the largest value that the TFTP server takes, as [TFTP](pxe.md#tftp) says. The lowest block size is the 512 bytes that TFTP uses without options. The ranges of the timer and the retries are design decisions that keep a lost client from holding a transfer open for hours.
- A change gives every setting and replaces them all in one statement, so a crash leaves the old settings or the new ones.
- A refusal names the field, such as `bcd_block_size` or `interfaces[1]`, and the server stores nothing. For a setting that the change leaves out, the message names it.
- The server writes the interfaces in the order of their addresses, each address once. It takes the MAC address of an interface that the host does not have at that moment, such as an unplugged USB adapter.
- Each saved change wakes the receivers of `AppState`'s `pxe_changed` channel, and a refused change does not. The PXE services will listen on it and read the settings again.
- `deployarr_core::pxe` holds the types of the settings and the answer, so the web UI reads what the server writes.

### Deployments

The admin API shows each deployment and the events that its agent sent ([#769](https://github.com/Tsukidy/deployarr/issues/769)). Live progress reaches the web UI on two server-sent event streams. `deployarr_core::monitor` holds the types of a deployment in the list and a stored event, `DeploymentSummary` and `StoredEvent`, so the web UI reads what the server writes ([Deployments screen](web-ui.md#deployments-screen)).

- A deployment in the list gives its `state`, which is `running`, `succeeded`, or `failed`, the `error` of a failed one, the `task_sequence` and the pinned `version`, the `current_step`, and `last_heartbeat_at`. `mac` is the MAC address of the record that matched. Times are whole seconds since the Unix epoch, as the database stores them.
- `current_step` is `{"node", "kind"}` from the step start event of the step that runs, such as `{"node": "...", "kind": "run_powershell"}`. It is the step of the agent's latest step event, by the agent's number, when that event is a step start ([Owner input on #769](https://github.com/Tsukidy/deployarr/issues/769#issuecomment-8037597345)). It is `null` before the first step starts, and after a step ends until the next one starts. A deployment that ended shows none, also when an admin ended it in the middle of a step.
- An event is `{"seq", "number", "received_at", "event"}`. `number` is the agent's number, and `event` is the event as [Reports](#reports) describes it. `seq` is the event's place in the server's store. Within one deployment it grows with each event that the server stores, because `seq` is the table's `INTEGER PRIMARY KEY` and SQLite gives each insert the largest `seq` plus 1. The server deletes events only when it deletes their whole deployment, as [Registration](#registration) says. After such a delete it can give the same `seq` again, to an event of another deployment. That is safe, because each event stream reads one deployment. SQLite runs one write transaction at a time, so an event that a read has not seen always gets a larger `seq` than one it has seen.
- The list stream first sends each deployment, newest first. After each change it sends each new deployment and each one whose list entry changed. Its events carry no ID, so a client that reconnects gets the whole list again. No event says that the server deleted a deployment, so an open list shows a deleted one until the client reads the list again.
- The event stream of one deployment first sends each stored event, then each new one, by `seq`. A client that reconnects with `Last-Event-ID` gets only the events after that `seq`, so it gets each missed event once and none twice. A browser's `EventSource` sends that header when it reconnects. The stream stays open after the deployment ends, because the agent can still send events.
- An admin ends a running deployment whose agent is gone with `PUT /api/v1/admin/deployments/{id}/end`. The deployment is then Failed, and its error says that an admin ended it. [Registration](#registration) gives the owner's decision. In the same write, the server replaces the stored credential hash with the hash of a random credential that nobody gets (design decision). So the deployment's credential stops working at the moment that the state changes. Each write of a report matches the credential again, so a report that the server still reads when the admin ends the deployment also gets 401 and changes nothing.
- When the agent's result and the admin's end arrive at the same time, the first write decides. After the result, the admin's call changes nothing and answers the result. After the admin's end, the result gets 401.
- The end route answers with the result in the form that the agent sends, `deployarr_core::agent_api::DeploymentResult` (design decision). Ending a deployment twice answers the same, so a client can send the call again. A deployment that its agent's result ended keeps its credential, because the agent uploads its log after its result.
- Four routes return what a deployment knew and what its agent logged, in every state of the deployment: `variables`, `secrets`, `facts`, and `log` under `/api/v1/admin/deployments/{id}` ([#925](https://github.com/Tsukidy/deployarr/issues/925)).
- The variables route returns the variables that the server stored when it created the deployment, in name order. The server gets no variable that a step sets later on the PC. `source` is written as the variable store writes it, such as `"fact"`, `{"lookup": "pre_staged"}`, or `"sequence_default"`, as [Variables](task-sequence-engine.md#variables) describes. A plain variable is `{"name", "secret": false, "value", "source"}`, with the value as `{"scalar"}` or `{"list"}`. A secret one is `{"name", "secret": true, "source"}` and has no `value`. A sequence default can copy a secret into a plain variable through `%Name%`, so the route also masks each secret's value in the values of the plain ones (design decision).
- The secrets route is the only admin route that returns the value of a secret variable. It returns each one that the server stored when it created the deployment, and `[]` when there is none. Today that is the product key that a technician typed, as [Registration](#registration) says. The answer carries `Cache-Control: no-store`, so a browser keeps no copy (design decision).
- The facts route returns `{"facts": {...}}` with the facts that the [registration](#registration) sent. An unknown fact is `null`, also when the agent left it out. A registration with no facts gives `{"facts": null}`.
- The log route returns the bytes of the final log that the agent uploaded, marked `text/plain; charset=utf-8`. The server does not change or redact them, because the engine redacts each event before the agent logs it, as [Variables](task-sequence-engine.md#variables) says. It answers 404 until the agent sends one.
- The end route does not stop the agent. An agent that still runs learns that its deployment ended when its next report gets 401.
- The agent API wakes the streams after each write that they show: a registration, an event batch, a heartbeat, and a result that ends a deployment. The end route wakes them too. Each stream then reads the database again, so it sends nothing that the database does not hold.
- A stream sends a comment every 15 seconds while it has nothing else to send, so a proxy keeps the connection open. A stop ends every stream first and then closes the listeners, so an open stream does not hold a stop for its 10 seconds.
- The routes follow the admin loopback rule above.

## Agent API

The agent API answers under `/api/v1/agent`, versioned as the admin API is (design decision). It answers a client at any address in `listen`. A path under `/api/v1/agent` that names no route gets 404.

- The agent tells the server which PC it is by its adapters' MAC addresses, and the server matches them against the [pre-staged records](#pre-staged-records). In M2 the server runs only the `PreStaged` resolver, and answers no match otherwise ([Owner input on #7, Q1](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)).
- Each deployment gets a random credential, 32 bytes written as 64 lowercase hex digits. Registration returns it, and the server keeps only its SHA-256. A call on a route under a deployment sends it as `Authorization: Bearer <credential>`, and the server refuses the call without it ([Owner input on #7, Q5](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). The credential is random, so a plain SHA-256 is enough to keep it, and the server needs no slow password hash (design decision).
- `deployarr_core::agent_api` holds the types of the registration, its answer, the manifest, the credential, the events, the result, and the agent config file, so the agent reads the answer and the file that the server writes, and the server reads what the agent sends.

| Route | Answer |
| --- | --- |
| `POST /api/v1/agent/registrations` | Registers the PC whose facts the body holds, as `{"identity": [{"kind": "mac", "value": "00:15:5D:01:02:03"}], "facts": {...}, "environment": "win_pe"}`, which the request marks `Content-Type: application/json`. `facts`, `environment`, and `answers` are optional, as [Registration](#registration) says. 415 when the body is not marked JSON. 413 when it is larger than 2 MiB, or when its deployment would store more than 8 MiB. 201 with `{"registered": {"deployment_id", "program", "variables", "manifest", "drivers", "images", "credential"}}` for a new deployment. `drivers` is left out when there are no driver packages, and `images` when the program applies no OS image. 200 with the same shape for a PC with a running deployment whose agent has made no call with its credential. 409 with `{"running": {"deployment_id"}}` and no credential after that call. 201 with `{"failed": {"deployment_id", "error"}}` for a deployment that failed when the server planned it. 200 with the same shape and no new deployment when the plan failed as the PC's latest deployment did, as [Registration](#registration) says. 200 with `{"prompt": {"spec", "error"}}` and no deployment when the server needs the product key. 404 with `"no_match"`, 409 with `{"ambiguous": {"macs"}}`, or 422 with `{"unreadable": {"path", "message"}}`, and no deployment. |
| `GET /api/v1/agent/deployments/{id}/blobs/{sha256}` | The bytes of the blob with that SHA-256, as `application/octet-stream`. 401 without the credential of deployment `{id}`, whether or not the server holds that deployment. 404 when none of the deployment's manifest, driver packages, and OS images hold a blob with that SHA-256, or when `{sha256}` is not 64 lowercase hex digits. A `Range` header asks for part of the blob, so a download can resume. |
| `POST /api/v1/agent/deployments/{id}/events` | Stores the batch of events in the body, as `{"events": [{"number", "event"}]}`, which the request marks `Content-Type: application/json`. 204. 401 without the credential of deployment `{id}`, as on the blob route. 413 when the body is larger than 2 MiB, or when the deployment's events would take more than 32 MiB. The server stores none of the batch then. 415 when the body is not marked JSON. 422 with `{"unreadable": {"path", "message"}}` when it does not parse or a number is above 2^63 - 1, and the server stores none of the batch. |
| `POST /api/v1/agent/deployments/{id}/heartbeat` | Records the time of the deployment's last heartbeat. The body is empty. 204, or 401 without the credential. |
| `PUT /api/v1/agent/deployments/{id}/result` | Records the deployment's result in the body, `"succeeded"` or `{"failed": {"reason"}}`, which the request marks `Content-Type: application/json`. 204 when the deployment was running, or had already ended with the same result. 409 with the stored result when it had ended with another. 401 without the credential, 413 when the body is larger than 2 MiB, 415, or 422, as on the events route. |
| `PUT /api/v1/agent/deployments/{id}/log` | Stores the body as the deployment's final CMTrace log, in place of any earlier one. 204. 401 without the credential. 413 when the body is larger than 32 MiB. |

### Registration

A registration holds the PC's identity facts, and optionally its other facts and the environment that the agent runs in:

```json
{
  "identity": [{ "kind": "mac", "value": "00:15:5D:01:02:03" }],
  "environment": "win_pe",
  "facts": {
    "make": "Contoso",
    "model": "Latitude 7440",
    "sku": "0C0A",
    "baseboard_manufacturer": "Contoso",
    "baseboard_product": "0X9XYZ",
    "chassis_type": { "type": 10 },
    "is_laptop": true,
    "is_desktop": false,
    "is_server": false,
    "is_vm": false,
    "hypervisor_vendor": "",
    "firmware_type": "uefi",
    "secure_boot": true,
    "tpm_version": "2.0",
    "memory_mib": 16384,
    "processor_cores": 10,
    "adapters": [{ "description": "Contoso Gigabit", "mac": "00:15:5D:01:02:03" }],
    "disks": [{ "number": 0, "size_bytes": 512110190592, "bus_type": 17, "removable": false }],
    "devices": [{ "hardware_ids": ["ACPI\\MSFT0101"], "compatible_ids": [] }]
  }
}
```

- `environment` is `"win_pe"` or `"full_os"`, a running Windows. The agent of M2 sends neither `environment` nor `facts`, and its registration gets the same answer as before.
- Each fact can be unknown. An unknown fact is `null` or left out. It differs from `false`, from empty text, and from an empty list. Each value of an adapter and of a disk can be unknown too.
- `chassis_type` is `{"type": <number>}`, or `"absent"` when the SMBIOS table holds no type 3 structure for the PC itself. `firmware_type` is `"bios"` or `"uefi"`, `tpm_version` is `"1.2"` or `"2.0"`, and `secure_boot` is `true` when Secure Boot is on. `bus_type` is the number of Windows' `STORAGE_BUS_TYPE`, such as 7 for USB. `number` is the disk number that Windows gave the disk when the agent registered, and a restart can change it. An agent from before the field leaves it out, which means unknown.
- The body is at most 2 MiB, the limit of an event batch too (design decision). A larger one gets 413. A value of the wrong type or an unknown key gets 422 with the path of the value, such as `facts.disks[0].size_bytes`. Neither creates a deployment.
- The server sets a variable for each fact that is one value, as [Fact variables](task-sequence-engine.md#fact-variables) says.
- The deployment stores the facts and the environment as the registration that created it sent them, in the same transaction as the deployment. A registration that answers a running deployment, or an earlier Failed one, changes neither.
- The server keeps the usable facts with `UsableIdentity::from_gathered`, so a blank MAC address or a placeholder, such as `00:00:00:00:00:00`, never matches. It reads each usable `mac` fact as a MAC address and finds the record for it. A fact of another kind matches nothing in M2.
- No record answers `"no_match"`. Records for more than one of the PC's MAC addresses answer `{"ambiguous": {"macs"}}`, so a PC never gets a sequence that one of two records picked ([Owner input on #767](https://github.com/Tsukidy/deployarr/issues/767#issuecomment-8001317468)). The admin deletes a record to fix it.
- One record gives the wipe authority through `WipeAuthority::from_pre_staged_match`, with the usable identity and the kind `mac`, as [Wipe safety](order-lookup.md#wipe-safety) says. The deployment stores it.
- The server creates the deployment with its own ID, a random version 4 UUID, and pins the latest version of the record's task sequence. It sets the variables of the facts, applies the record's variables, then the sequence's `default_vars` with `DefaultVars::apply`, as [Variables](task-sequence-engine.md#variables) says. So a fact's variable keeps its value over a record's variable and a default, and a record's variable keeps its value over a default for the same name. It plans the program with `plan::plan` with no expansions, and with the stored images and the readiness defaults, as [Task sequence versions](#task-sequence-versions) says. Then it freezes the [content manifest](#content-store) and the OS images.
- A default that fails stores the deployment as Failed, with the error that names the `default_vars` entry, and the answer holds the error. A plan that fails, or a `ContentRef` that the content library does not hold, does the same ([Owner input on #767](https://github.com/Tsukidy/deployarr/issues/767#issuecomment-8001317468)). The PC's disk has not changed at that point.
- A program that keeps an `ActivateWindows` step needs the product key, as [Activation](activation.md#activation) says. The server plans the program first, because planning reads no variable. A sequence with no such step, or with only a disabled one, gets no prompt, and neither does one that does not plan. A registration from WinPE that holds no key gets a prompt with status 200, and the server stores nothing ([#928](https://github.com/Tsukidy/deployarr/issues/928)):

  ```json
  {
    "prompt": {
      "spec": {
        "id": "product-key",
        "title": "Windows product key",
        "field": [{
          "key": "product_key",
          "label": "Type the product key from the PC's sticker, with a - between its five groups",
          "pattern": "[A-Za-z0-9]{5}(-[A-Za-z0-9]{5}){4}",
          "max_len": 29
        }]
      },
      "error": "The value has 30 characters, and at most 29 are allowed."
    }
  }
  ```

  - `spec` is a `PromptSpec`, in the form of a manifest's `[[prompt]]` table. `error` says why the server refused the last answers, and never holds them. It is left out when the registration held none.
  - The agent sends the same registration again with the added field `"answers": {"product_key": "<the typed key>"}`, a map from a field's key to its text. The first registration leaves `answers` out. The field's key is `product_key` and not the variable's name, because a field's key holds no upper-case letter.
  - The server runs the lookup from the top and checks the answer against the field's `max_len` and `pattern`, because it does not trust the agent. A wrong answer gets the prompt again, with `error`, and the server stores nothing.
  - An answer for a field that the PC's prompt does not have, or any answer when the program does not activate Windows, gets 422 with the path `answers`, and so does an `answers` value of another form (design decision). The message holds no part of the answers, not even a field's key.
  - A good key becomes the secret variable `ProductKey`, with a prompt as its source. The server sets it after the record's variables and before the defaults, and it replaces a record's `ProductKey` (design decision).
  - A registration with `"full_os"` or with no `environment` has no screen to ask on. With no good key, it stores the deployment as Failed, with an error that names `ProductKey`. That deployment stores only the variables of the facts.
  - A registration that answers the PC's running deployment gets no prompt, and the server does not read its answers.
- After the defaults, the server checks the variables that the unattend file and the finish action read, with `unattend::check_deployment_vars` in `deployarr-core`. It checks a value in the same way whether a record or a default set it, and in every `environment`. A check that fails stores the deployment as Failed, as a failed default does, with an error that names the variable and its value. The checks are:
  - `EndState` is `ReadyToUse` or `CustomerOobe`. When it is unset or empty, a registration from WinPE fails, and one from a running Windows or with no `environment` passes ([Owner input on #8, M3 Q1](https://github.com/Tsukidy/deployarr/issues/8#issuecomment-8044630714)). [End state](end-state.md#end-state) gives the reason.
  - `JoinProfile` is unset, empty, or `Workgroup`, the only profile until M8. `Workgroup` passes for every image, as [Directory join](directory-join.md#directory-join) says.
  - Each `Hide` variable is unset, empty, `true`, or `false`, and `ProtectYourPC` is unset, empty, `1`, `2`, or `3`. [Ready-to-use OOBE settings](end-state.md#ready-to-use-oobe-settings) lists the variables.
  - `OSDComputerName` is unset, empty, `*`, or a name that Windows can use. [Built-in unattend template](end-state.md#built-in-unattend-template) gives the rules.
  - The values match in exact case (design decision). A variable that holds a list fails, and the error then names the variable only. The error also leaves out a value that is secret or that holds a secret's value, because a default can copy a secret into a plain variable through `%Name%`.
- A `ReadyToUse` deployment from WinPE gets the name of the local admin account in the [config file](#config-file) as the variable `LocalAdminName` ([#927](https://github.com/Tsukidy/deployarr/issues/927)). The server sends no password, because the account has a blank one ([Owner input on #1389](https://github.com/Tsukidy/deployarr/issues/1389#issuecomment-8225828799)).
  - The server adds the variable after everything else in the plan succeeded, so a Failed deployment does not store it (design decision). It is stored with the deployment, so a repeated registration answers the same name after the config changed.
  - A `CustomerOobe` deployment, and one from a running Windows or with no `environment`, does not get the variable.
  - The server reads `EndState` once, at the registration. A step that sets it to `ReadyToUse` later brings no account.
  - Only the server gives this variable to a deployment. On the PC, a step can still replace it, as any variable, and the server does not learn the new value. A record or a `default_vars` entry that names it stores the deployment as Failed in every `environment`, with an error that names the variable and not its value. That deployment stores only the variables of the facts (design decision).
- From M4 on, a program that needs a WinPE optional component that the PC's boot image lacks also stores the deployment as Failed. [Boot image](boot-image.md#boot-image) gives the rule.
- For a program with an `ApplyDrivers` step, the server also freezes every package that the latest scan of the [driver folder](drivers.md#driver-folder) stored, in the `deployment_driver_files` table. The answer's `drivers` lists each one as `{"name", "files": [{"path", "sha256", "size"}]}`, where `name` is the package's folder and `path` is the path inside it. A later scan does not change the packages of a deployment. A program with no such step, or whose step is disabled, gets none, and so does each program while the folder holds no package. The answer then leaves `drivers` out, so an agent from before the field reads it (design decision).
- The answer's `images` lists each OS image that an enabled `ApplyOsImage` step names, once each, in the order the program first names it. A sequence that applies one of several images by condition gets an entry for each one, because the server does not evaluate the condition.
  - An entry is `{"name", "sha256", "size", "installation_type", "build", "edition_id", "recovery_partition_size"}`, with the values of [OS images](#os-images). `edition_id` is `null` when the image has none. `recovery_partition_size` is `null` when the server holds no size for the image.
  - The server reads the stored images once for each plan. So the program's readiness defaults and the frozen blob come from the same image, also when an import replaces it at that moment (design decision).
  - The `deployment_images` table holds the entries. An import under the same name, or a deleted image, changes only new deployments.
  - A program with no such step gets no entry, and the answer then leaves `images` out, as it does `drivers`.
  - A step that names an image the server does not hold fails the plan with `UnknownImage`, and the error names the image.
- The server stores the deployment, its manifest, its driver packages, and its OS images in one transaction, so a crash leaves the whole deployment or none.
- A PC has at most one running deployment. A registration looks for a running deployment whose PC reported the matched record's MAC address, among the usable MAC facts that the deployment's wipe authority stores ([Owner input on #816](https://github.com/Tsukidy/deployarr/issues/816#issuecomment-7994882041)). So it finds the PC's deployment also after an admin deleted the PC's record and pre-staged another of the PC's MAC addresses. The facts are stored as the agent sent them, and compare as MAC addresses, so case and separator do not matter. A PC that only shares an adapter with a deploying PC, and matches its own record on another MAC address, gets its own deployment.
- When the PCs of more than one running deployment reported the record's MAC address, the server cannot tell which PC registers. It creates no deployment, changes no deployment or credential, and answers 409 with `{"ambiguous": {"macs"}}` naming that MAC address ([second Owner input on #816](https://github.com/Tsukidy/deployarr/issues/816#issuecomment-7996839424)).
- A unique index on the record's MAC address for running deployments keeps two registrations at the same time that match the same record from creating two deployments.
- A registration repeated after a crash, before the agent has made a call with its credential, answers the PC's running deployment: its ID, the program, the variables, the manifest, the driver packages, and the OS images that the server stored, with status 200 and a new credential. The server keeps only the credential's hash and cannot send the old one again, so the new credential replaces it, and the old one stops working. The agent keeps the credential beside its state file before its first call ([Owner input on #7, Q5](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)), so a crash before that call is the only case that needs a new one.
- The first call that a credential authorizes marks it used. After that, a repeated registration answers 409 with `{"running": {"deployment_id"}}` and no credential, and the agent's credential keeps working. So a host that sends a pre-staged MAC address cannot take a credential from a deployment whose agent has started ([Owner input on #767](https://github.com/Tsukidy/deployarr/issues/767#issuecomment-8001317468)). MAC addresses are not secret, because ARP and DHCP broadcasts show them. The pinned version, the frozen manifest, the frozen driver packages, and the frozen OS images stay, so a later save, upload, scan, or import does not change them.
- A deployment whose agent is gone stays running, such as one on a PC whose disk was replaced in the middle of a run. When its agent has made a call, each later registration of that PC answers 409 with `{"running": {"deployment_id"}}`. An admin ends the deployment from the admin API, as [Deployments](#deployments) says ([Owner input on #8, M3 Q3](https://github.com/Tsukidy/deployarr/issues/8#issuecomment-8044630714)). It is then Failed, its credential stops working, and the PC's next registration plans a new deployment with a new credential. The server never ends a deployment on its own because heartbeats stop.
- A Failed deployment is not running, so the next registration of that PC plans again, with the latest sequence version, the new registration's facts, the record's variables, and the content library as they are then. When that plan fails, the server reads the latest deployment of the record's MAC address. When it is Failed, failed before the server planned it, and has the same task sequence, the same pinned version, the same variables, and the same error, the server stores nothing and answers that deployment's ID and error with status 200 (design decision). Otherwise it stores a new Failed deployment and answers 201. So a host that sends the same registration again and again adds no rows while the record's inputs stay broken. A new sequence version, another sequence on the record, a changed variable, such as one of a changed fact, or another error records a new failure. The content library is an input that a deployment does not store, so the server plans every time, and an upload of the missing content takes effect at the next registration. A latest deployment that is not Failed never answers in place of a new one, and neither does one that failed while it ran, even when the agent's reason is the same text. The server tells the two kinds of failure apart by the stored program, which a deployment that failed before the server planned it lacks. Deployments store `created_at` in whole seconds, so the row ID, which grows with each insert, decides which of two is the latest.
- The server keeps the 10 newest ended deployments of each pre-staged record's MAC address besides the new one, `ENDED_DEPLOYMENTS_KEPT` ([Owner input on #1362](https://github.com/Tsukidy/deployarr/issues/1362#issuecomment-8199661586)). When it stores a new deployment, running or Failed, it deletes the older ended ones of that MAC address in the same transaction. The newest Succeeded one stays also when it is older, because it describes what the PC last got. A delete takes the whole deployment: its row with the facts and the variables, its manifest, its driver packages, its OS images, its events, and its log. It takes no running deployment, no deployment of another MAC address, and no blob of the [content store](#content-store). A later call on a deleted deployment gets 401, as for one that the server does not hold.
- No earlier try refuses or slows a registration, so a technician can try a failing PC again at once. There is no timer and no setting. Deployments from before this rule stay until the next new deployment of their MAC address.
- A deployment stores at most 8 MiB when it is created, `DEPLOYMENT_LIMIT` (design decision). This counts the facts, the variables, the wipe authority, the program, and the error as the server stores them. The size of the body does not bound them, because the server stores each unknown value of a disk or an adapter as `null`. A registration that would store more gets 413 and creates no deployment.
- So one deployment takes at most 74 MiB: these 8 MiB, and the 32 MiB of events, the 32 MiB of log, and the 2 MiB of result that [Reports](#reports) allows. The lists of its manifest, its driver packages, and its OS images come on top. The admin's task sequence and driver folder bound them. One MAC address has at most 12 deployments: the 10 ended ones, the newest Succeeded one, and the new one. The server stores no Failed deployment while one with the same MAC address runs, so the number holds for registrations at the same time too. That is 888 MiB for each pre-staged record. SQLite uses the space of deleted rows again, so the database file stops growing, and it does not shrink.

### Reports

The agent reports its deployment's events, heartbeats, result, and final log on the routes under the deployment. Each route checks the deployment's credential before it reads the body ([Owner input on #7, Q5](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)).

- An event is a step start, a step end, or a log line, the three that the engine's `Event` holds. `deployarr_core::agent_api::Event` is its wire form. A step start names the action as the task sequence JSON tags it, such as `run_powershell`. The engine redacts each event before the agent sends it, as [State on disk and resume](task-sequence-engine.md#state-on-disk-and-resume) says.
- Each event carries a number that the agent gives it. No two events of one deployment have the same number. The server stores a batch in one transaction, and keeps the first event that it stores under each number (design decision). So a batch that the agent sends again after a lost answer stores each event once.
- A batch is at most 2 MiB, the server's `EVENTS_LIMIT` ([Owner input on #886](https://github.com/Tsukidy/deployarr/issues/886#issuecomment-8043421454)). The agent keeps each batch at or under 1 MiB, so it shortens an event that is larger alone, as [Agent](agent.md#agent) says. It marks that event with `"truncated": true` beside the text that it cut: a log line's `text`, a step start's `templates`, or a failed step's `reason`. The server stores the mark with the event, and the admin API shows it. An event without the mark is whole.
- The events of one deployment take at most 32 MiB, `DEPLOYMENT_EVENTS_LIMIT`, as much as its log, because both hold the same lines (design decision). Each event counts as its JSON plus 128 bytes for its row, also when it arrives after the result. A batch that would pass the limit gets 413, and the server stores none of it. An event whose number the server already holds counts nothing, so a batch that the agent sends again still gets 204. The agent leaves out only the events that the server refuses and writes a warning for each, as [Agent](agent.md#agent) says. The log holds their lines. The heartbeat, the result, and the log still work at the limit.
- The agent sends a heartbeat every 60 seconds while it runs a deployment, `deployarr_core::agent_api::HEARTBEAT_INTERVAL_SECS` (design decision). The server records the time of the last one in the deployment's `last_heartbeat_at`.
- The result moves a running deployment to Succeeded or Failed. A failed result's `reason` becomes the deployment's error. Both states are final. The server keeps the first result that it records, and a later result, event, heartbeat, or log leaves the state as it is. An admin can also end a running deployment, as [Deployments](#deployments) says. The PC then has no running deployment, so its next registration creates a new one.
- A result is at most 2 MiB, the server's `RESULT_LIMIT`. The agent keeps the result's JSON at or under 1 MiB, so it shortens a longer `reason` and ends it with a note that says so, as [Agent](agent.md#agent) says. The limit and the shortening follow the rule for an event ([Owner input on #886](https://github.com/Tsukidy/deployarr/issues/886#issuecomment-8043421454)). The note is part of the reason's text, so the deployment's error shows it, and the result has no mark of its own.
- The server stores events, heartbeats, and the log in every state, except for a deployment that an admin ended. Its credential no longer works, so each report gets 401. The agent uploads its log after it reports its result, as [Deployment flow](deployment-flow.md#deployment-flow) says, and a batch that the agent sends late still adds to the record.
- The log is the bytes that the agent sends, at most 32 MiB (design decision). The agent sends the lines of this one deployment, although the log on the PC can also hold earlier deployments' lines, as [Agent](agent.md#agent) says ([Owner input on #1336](https://github.com/Tsukidy/deployarr/issues/1336#issuecomment-8191056789)). An upload replaces the stored log, so an upload that the agent sends again stores the log once.

### The M2 check's test

`crates/deployarr-server/tests/m2_check.rs` is the integration test of the [M2 check](../roadmap.md#m2-server-core). It runs `deployarr-server serve` and calls it over HTTPS with only the server's CA trusted. It saves a task sequence, its content, and a pre-staged record, then plays the agent: it registers, downloads the content, and sends events, a heartbeat, a result, and a log. It reads the deployment and its events back from both server-sent event streams. `cargo test --workspace` runs it on Linux and on Windows.

## Content store

- The content store keeps each file once, in `content/blobs/` under the lowercase hex of its SHA-256. On Linux, only the server's own user can enter `content/`, as [Config file](#config-file) says.
- An upload writes the body to a new file in `content/tmp/` as it arrives, hashes it on the way, and flushes it to disk. Then it renames the file to its hash. A crash leaves no blob under the hash, only the temporary file, and each start deletes `content/tmp/` and its files.
- When the store already holds the hash, the upload deletes its temporary file and keeps the one blob. Two uploads of the same bytes at the same time keep one blob too.
- A `ContentRef` names a file in the content library, and planning a deployment resolves it ([Owner input on #7, Q3](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). The library is the `content_library` table. It maps each name to the SHA-256 and size of a blob. An upload under a name that the library holds points the name at the new blob, and the old blob stays (design decision).
- `content::manifest` turns each `ContentRef` of a program into the SHA-256 and size that the library maps it to. It reads the `script` of each `run_powershell` step and the `content` of each step file, and lists each `ContentRef` once, in the order the program first names it. A name that the library does not hold fails it with an error that names the `ContentRef`. [Registration](#registration) keeps the manifest with the deployment in the `deployment_content` table, so a later upload under the same name does not change it. The agent reads only the blobs of its own deployment's manifest, driver packages, and OS images ([Owner input on #767](https://github.com/Tsukidy/deployarr/issues/767#issuecomment-8001317468)).
- An import of an [OS image](os-images.md#os-images) also puts each exported WIM in the store. `wimlib-imagex` writes it to `content/tmp/`, and the server hashes it, flushes it, and renames it as it does an upload. The `os_images` table names the blob, not the content library. [Registration](#registration) keeps the images that a program names with the deployment, in the `deployment_images` table. So an image that an admin imports again does not change a running deployment, whose old blob stays.
- An import of a [WinPE base](boot-image.md#boot-image) puts a copy of the file in the store in the same way, and the `winpe_bases` table names the blob.
- An import of a [Windows ISO](#windows-isos) puts each of its boot files in the store too, and the `isos` table names the blobs.
- A build of a [boot image](boot-image.md#boot-image) puts the finished `boot.wim` in the store in the same way, and the `boot_images` table names the blob.
- The server never deletes a blob yet.

## Agent config file

One agent config file holds the server URL and the CA certificate ([Owner input on #7, Q2](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). `deployarr-server --config <file> agent-config <output file>` writes it. `deployarr-agent install --config <agent config file>` copies it onto the PC, and M3's boot image builder writes the same file into the boot image. See [Agent](agent.md#agent) and [Boot image](boot-image.md#boot-image).

The file is TOML, as the server's config file is (design decision). It holds two keys, and `deployarr_core::agent_api::AgentConfig` reads it and checks both:

```toml
server_url = "https://deploy.example.lan:8443"
ca_certificate = """
-----BEGIN CERTIFICATE-----
...
-----END CERTIFICATE-----
"""
```

- `server_url` is the config's `server_url`. The agent API's routes are under it. `ServerUrl` checks that it is `https://` and a host with an optional port, with no path, query, or user info, the same form that the server config takes.
- `ca_certificate` is the private CA's certificate in PEM form, as `ca-cert` prints it, with LF line ends on every OS so that each PEM line stays one line of the file. The agent trusts it and nothing else. `CaCertificate` checks that it is one PEM `CERTIFICATE` block, and the agent's TLS library checks the certificate when it loads it.
- The file holds no secret. The deployment's credential comes from registration, not from this file.
- The command writes the file under a `.new` name beside the output file, flushes it, and renames it over the output file. A crash leaves the old file or the whole new one.

## Private CA

- The CA lives in `pki/ca/` and the server certificate in `pki/server/`, each as `cert.pem` and `key.pem`. Later starts reuse both.
- Both keys are ECDSA P-256, and both certificates are signed with ECDSA with SHA-256.
- The CA certificate is valid for 20 years. Its subject is `CN=deployarr CA`, and it signs only end-entity certificates, with a path length of 0. The server never replaces it, because each boot image carries it. A start that finds a CA folder that does not load stops, and names the folder to restore from a backup.
- The server certificate is valid for 825 days, the most that Apple platforms accept for a TLS server certificate ([Apple's requirements for trusted certificates](https://support.apple.com/en-us/103769)). A start replaces it when it lacks a name, when the CA does not verify it, or when it expires within 30 days.
- The server certificate covers each name in `certificate_names`, plus `localhost`, `127.0.0.1`, and `::1`, because the admin API answers only loopback by default ([Owner input on #7, Q4](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)).
- Both certificates start one day before the server makes them, so a PC whose clock runs behind still accepts them.
- The server writes each folder whole under a `.new` name, flushes it, and renames it into place. A crash leaves either no folder or a whole one, and the next start removes a leftover `.new` folder.
- The keys stay unencrypted until M9 adds secrets encryption. On Linux the folders are mode 0700 and the key files mode 0600. On Windows they inherit the data folder's permissions.
- TLS uses `rustls` with its default `aws-lc-rs` provider, which has post-quantum key exchange. `aws-lc-sys` builds with prebuilt NASM objects on Windows, so the build needs no CMake or NASM.

## Stop

A stop request closes the listeners, gives open connections up to 10 seconds to finish, stops the add-on host, closes the database, logs `stopped`, and exits with code 0. The close waits for a write that still waits for the write lock, up to the 30 seconds of the [busy timeout](#config-file). The stop of the add-on host ends each call that still runs. Driver work that blocks its thread gets 1 second to end, and otherwise ends with the process (design decision). A [driver scan](drivers.md#driver-folder) that still runs after the 10 seconds stops there, and the packages of the last scan stay.

- On Linux, `serve` stops on SIGTERM, which `systemctl stop` sends, and on SIGINT. A stop during the start ends the start where it is, such as in the driver scan, and `serve` exits with code 0. `crates/deployarr-server/systemd/deployarr-server.service` is a minimal systemd unit. It runs `/usr/local/bin/deployarr-server --config /etc/deployarr/server.toml serve` as a dynamic user, with `/var/lib/deployarr` as its state directory, which the config names as `data_dir`. It sets [`StateDirectoryMode=0700`](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#RuntimeDirectoryMode=), because systemd's default of 0755 would cause the warning about the [data folder](#config-file) at each start. The unit's header comment also names `ui_dir = "/usr/local/share/deployarr/ui"`, the folder that the output of `cargo xtask ui` goes in. Without it, the server looks in `/usr/local/bin/ui`.
- On Windows, `deployarr-server --config <file> service` runs the server under the service control manager through `windows-service`. The service is named `DeployarrServer`, and its command line gives the config file's full path. A stop request or a system shutdown stops it, and it reports exit code 0. A config file that does not load, a failed start, or a failed listener reports the service-specific exit code 1. The service process's own exit code matches the service's result, 0 after a stop and 1 after a failure, because the service hands its result to the process before it reports the stopped state. A service that cannot report the stopped state, because its control handler did not register, it started twice, or the report failed, logs the error to the Event Log and ends its process with exit code 1. The dispatcher "does not return until all running services in the process have entered the SERVICE_STOPPED state" ([`StartServiceCtrlDispatcherW`](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-startservicectrldispatcherw)), so the process would otherwise stay with no server running. The service control manager then reads no stopped state, so it gets no service-specific exit code, and it counts the end as a failure ([`SERVICE_FAILURE_ACTIONSW`](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actionsw)). In a console, `serve` stops on Ctrl+C.
- On Windows, a start that runs for longer than 20 seconds, such as one that scans a large driver folder, reports to the service control manager every 20 seconds, so that it does not count the service as hung (design decision). The service takes no stop request until the start ends.
- Installers come in M9. Until then, an admin installs the unit or the service by hand. CI installs, starts, stops, and removes both. On Linux, CI also copies the output of `cargo xtask ui` to `/usr/local/share/deployarr/ui` and reads `index.html` from the running unit.
- The Linux job of the Rust workflow uploads the server in release mode as the `deployarr-server` artifact, and the output of `cargo xtask ui` as the `deployarr-ui` artifact. The artifact keeps the server's executable bit, and `gh run download` and `unzip` restore it.

## Log

The server logs through `tracing`. The `RUST_LOG` environment variable sets the level, and the default is `info`. Where the log goes depends on how the server runs.

- In a console, `serve` and `ca-cert` write the log to standard error, so `ca-cert` prints only the PEM on standard output.
- Under systemd, `serve` writes to standard error as in a console, and systemd sends it to the journal.
- As the `DeployarrServer` Windows service, the server writes the log to the Windows Event Log, because a process that the service control manager starts has no standard error ([Owner input on #785](https://github.com/Tsukidy/deployarr/issues/785#issuecomment-7962645620)). The log starts before the service reads the config file, so a config file that does not load shows its error there too.

Each Event Log entry is one log line in the Application log. Its source is `DeployarrServer`, the service's name, and its event ID is 1 (design decision). An `ERROR` line becomes an error entry, a `WARN` line a warning entry, and the lower levels an information entry. The entry holds the line without a time, because the Event Log records the time itself.

No install step registers the source with a message file yet. That comes with the M9 installers. Until then Event Viewer shows a "description cannot be found" note on each entry, and the entry still holds the log line's text. The service runs without the registration, and a failure to open or write the Event Log drops the line and never stops the server. The Event Log gets the same lines as standard error, so the rule that a secret never goes into a log covers it.

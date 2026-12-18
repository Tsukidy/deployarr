# Server

- The server is one `tokio` binary. It uses `axum` for HTTPS, `rustls` for TLS, `sqlx` with SQLite for its own data, and a content store directory for files. It runs as a Windows service through `windows-service`, or as a systemd unit on Linux.
- Add-on calls run on a second `tokio` runtime with its own threads, so PXE, TFTP, and the agent API never share a worker with add-on code. See [Runtime](add-ons.md#runtime).
- The agent API covers sessions, the compiled plan, content manifests, server calls, events, logs, and the post-install device report.
- The admin API serves the web UI. Live progress reaches the UI over server-sent events.
- Each deployment gets its own ID from the server. Succeeded and Failed are final states that later events cannot change. MDT's monitoring service keeps one record per computer, sets a finished record back to Running on its next event, and keeps no history.
- The agent queues events and sends them in the background with retries, plus a heartbeat on a timer. A slow or unreachable server never delays a step. MDT sends each event as a blocking call with a 60-second timeout, and its PowerShell steps send no events at all.
- The first start creates a private CA and a server certificate. Each boot image carries the CA certificate. See [Private CA](#private-ca).
- Secrets are encrypted at rest with a server key. This covers per-PC local admin passwords, product keys, domain join passwords, and add-on secrets. Add-on secrets are connection credentials, such as an order database's password or a tenant's client secret, and secret settings, such as a bulk enrollment package. Each deployed PC gets its own random local admin password, which an admin can read in the UI. MDT uses one shared password.
- Staff sign in to the admin web UI with local deployarr accounts. The server stores each password as an argon2id hash. The first release has no other sign-in. Active Directory and OIDC sign-in can come later.

## Config file

`deployarr-server --config <file> serve` starts the server. `deployarr-server --config <file> ca-cert` prints the CA certificate in PEM form, and creates the CA first if the data folder has none.

The config file is TOML. The first three keys are required, and `admin_allow_remote` and `ui_dir` are optional:

```toml
data_dir = "data"
listen = ["0.0.0.0:8443"]
certificate_names = ["deploy.example.lan", "192.0.2.10"]
admin_allow_remote = false
ui_dir = "ui"
```

- `data_dir` is the data folder. A relative path is relative to the config file's folder, because a Windows service starts in `System32`.
- `listen` lists each address and port that the HTTPS listener binds. It names at least one.
- `certificate_names` lists the DNS names and IP addresses that agents and browsers use to reach the server. It may be empty.
- `admin_allow_remote` lets the admin API and the web UI answer a client at any address. It is `false` when the file leaves it out, so they answer only `127.0.0.1` and `::1`, and each start with it on logs a warning ([Owner input on #7, Q4](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)).
- `ui_dir` is the folder of the web UI's files, which `cargo xtask ui` writes. A relative path is relative to the config file's folder. When the file leaves it out, it is the folder `ui` beside the server's executable (design decision). A start whose folder holds no `index.html` logs a warning and still serves. See [Build and serve](web-ui.md#build-and-serve).
- An unknown key, or a name that is neither a DNS name nor an IP address, stops the start.

The data folder holds `deployarr.db`, the SQLite database, and `pki/`, the certificates. Each start runs the migrations that the binary embeds and the database has not run yet. The queries are checked at run time, so a build needs no database.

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

# Server

- The server is one `tokio` binary. It uses `axum` for HTTPS, `rustls` for TLS, `sqlx` with SQLite for its own data, and a content store directory for files. It runs as a Windows service through `windows-service`, or as a systemd unit on Linux.
- Add-on calls run on a second `tokio` runtime with its own threads, so PXE, TFTP, and the agent API never share a worker with add-on code. See [Runtime](add-ons.md#runtime).
- The agent API covers sessions, the compiled plan, content manifests, server calls, events, logs, and the post-install device report.
- The admin API serves the web UI. Live progress reaches the UI over server-sent events.
- Each deployment gets its own ID from the server. Succeeded and Failed are final states that later events cannot change. MDT's monitoring service keeps one record per computer, sets a finished record back to Running on its next event, and keeps no history.
- The agent queues events and sends them in the background with retries, plus a heartbeat on a timer. A slow or unreachable server never delays a step. MDT sends each event as a blocking call with a 60-second timeout, and its PowerShell steps send no events at all.
- Installation creates a private CA and a server certificate. Each boot image carries the CA certificate.
- Secrets are encrypted at rest with a server key. This covers per-PC local admin passwords, product keys, domain join passwords, and add-on secrets. Add-on secrets are connection credentials, such as an order database's password or a tenant's client secret, and secret settings, such as a bulk enrollment package. Each deployed PC gets its own random local admin password, which an admin can read in the UI. MDT uses one shared password.
- Staff sign in to the admin web UI with local deployarr accounts. The server stores each password as an argon2id hash. The first release has no other sign-in. Active Directory and OIDC sign-in can come later.

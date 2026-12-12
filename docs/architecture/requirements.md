# Requirements

These come from the product owner and drive every decision below.

- Zero-touch deployment, Windows first, except for the product key.
- A base program does the deployment and every standard task sequence feature. Optional features are add-ons that an admin installs separately, from an **Add add-on...** button in the web UI. See [Add-ons](add-ons.md#add-ons).
- Each PC has a Windows product key on a sticker. A technician types it during the deployment, on the same screen as the order number when lookup asks for one.
- Order lookup in an SQL database, as an optional add-on with high priority. It is the first add-on the owner named. The order's OS identifier selects the task sequence. A manual list of task sequences is the fallback.
- deployarr works with no order database. It then deploys from pre-staged records and the manual list.
- deployarr only reads the order database. It never writes to it, not even deployment status.
- A PC is matched in three ways, and all three must work: the order table holds the motherboard serial number, a technician scans or types the order number, or someone pre-stages the PC in the web UI. Pre-staging needs no order database. The first two ways come from the SQL order lookup add-on.
- The order database engine is not fixed. Support Microsoft SQL Server, PostgreSQL, and MySQL or MariaDB.
- Task sequences that work like MDT's: ordered groups and steps, conditions, variables, scripts, commands, and reboots.
- Every device has a working driver when the deployment finishes.
- Configurable applications, with a simple UI to manage drivers and software.
- A finished PC ends in one of two states, picked for each deployment. A PC that is ready to use skips OOBE and has a local admin account. A PC that is ready for the customer deploys in audit mode and then runs `sysprep /oobe /shutdown`, so the customer sees OOBE on first boot.
- PCs stay in a workgroup by default. Domain join is an option in the base program. Entra ID join and Autopilot are add-ons.
- Admins configure and run deployarr through a web UI. After the first release, a desktop program on the server shows the same UI in its own window.
- Install from an ISO or a WIM.
- A WinPE-based preinstall environment.
- PXE boot for UEFI with Secure Boot on and for legacy BIOS.
- PXE on one subnet, with as many PCs deploying at once as the server can serve. The design keeps routed subnets possible for a later release.
- One central deployment server that runs on Windows or Linux.

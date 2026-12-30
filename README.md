# deployarr

deployarr is a self-hosted Windows deployment server written in Rust. A PC network-boots, the server finds what to install from a pre-staged record, an order in your SQL database, or a technician's pick from a list, and the PC installs that Windows edition, drivers, and applications. The only other input is the Windows product key from the PC's sticker, which a technician types in WinPE. The SQL database is optional. Its design follows Microsoft Deployment Toolkit (MDT), which Microsoft no longer distributes.

The repository holds the design docs and a Cargo workspace. The server, the agent, and a first web UI work, and the agent runs a task sequence from the server in an installed Windows. deployarr cannot install Windows on a PC yet. The [plan](docs/plan.md) gives the current milestone. The [roadmap](docs/roadmap.md) gives the order of the work and the check that ends each milestone.

- [Architecture](docs/architecture.md) explains the components and the reason for each design decision.
- [Plan](docs/plan.md) says where the project stands and which milestone is the current focus.
- [Roadmap](docs/roadmap.md) lists the milestones and the check that ends each one.
- [MDT 8456 reference](docs/research/mdt-8456.md) records how MDT's scripts implement each feature, with file and line citations.
- [MDT 8450 binaries reference](docs/research/mdt-8450-binaries.md) records what MDT's compiled components do, including the task sequence engine.

# Run a PXE experiment

This page says how to run one PXE experiment in the lab, by hand or with the harness, and how to check its capture. [Set up the PXE lab](setup.md) comes first, with its [Windows files](windows-files.md).

## Run an experiment by hand

[Run an experiment with the harness](#run-an-experiment-with-the-harness) says how `tools/lab/experiment.sh` runs all three from a config file. The steps below run them by hand.

An experiment runs the PXE prototype, a capture, and a VM, each in its own terminal. Start them in that order. On the lab host, the `uefi` VM sent its first DHCP Discover 1.4 seconds after `vm.sh` started, so the prototype and the capture must already run.

The commands in this section use the default lab network. To run an experiment beside another one, give it a lab network of its own, as [Run several lab networks](networks.md#run-several-lab-networks) says. Its VM folders are `~/deployarr-lab/lab<n>/<vm>`, and its VNC displays are `<n>1` to `<n>6`, such as `11` to `16` for lab network 1. A run whose result is a time or a rate takes the host for itself, as [Take the host for a timing run](networks.md#take-the-host-for-a-timing-run) says.

### Start the PXE prototype

Run the PXE prototype with one of the TFTP folders. Its [README](../../tools/pxe-prototype/README.md) gives the command for each experiment. In the lab, the address is `10.41.0.1`, the interface is `br-lab`, and the root is `~/deployarr-lab/tftp/2011` or `~/deployarr-lab/tftp/2023`. For example:

```bash
sudo python3 -B tools/pxe-prototype/pxe_prototype.py --server-ip 10.41.0.1 --interface br-lab --root ~/deployarr-lab/tftp/2011 --chain two-stage --log-file two-stage.log
```

`-B` stops Python from writing a `__pycache__` folder owned by root into the checkout.

### Start the capture

Capture on the bridge, as the experiment issues ask. The captures go in `~/deployarr-lab/captures`, outside the repository, until you check them:

```bash
mkdir -p ~/deployarr-lab/captures
```

```bash
sudo dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -w - > ~/deployarr-lab/captures/<name>.pcapng
```

The filter drops TFTP DATA packets and IP fragments, so the capture holds no file bytes.

`dumpcap` writes the capture to standard output, and your shell writes the file, so the file belongs to you. `dumpcap` cannot open a file in your home folder itself. It drops root's capabilities once it opens the interface, and Ubuntu's home folders are closed to other users.

### Start the VM

Start a VM:

```bash
tools/lab/vm.sh uefi
```

Use `uefi2023`, `bios`, `uefi2`, `uefi3`, or `bios2` for the other VMs. On a desktop, the VM opens a window. On a server, the script prints a VNC address on `127.0.0.1`. Reach it through SSH, for example with `ssh -L 5901:127.0.0.1:5901 <host>`, and a VNC viewer. The firmware's console text goes to `~/deployarr-lab/<vm>/serial.log`. Close the window or press Ctrl-C to stop the VM.

A run that collects records inside base WinPE saves them to a disk as well as to `COM1`. In run P of #631, `mode COM1:115200,n,8,1` in base WinPE 10.0.26100 on the `uefi` VM printed `Illegal device name - COM1`, although the VM has a serial port. The cause is not known, and the result rests on one run ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#other-winpe-findings), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](../research/virtio-win-0.1.302.md#what-changes-in-deployarr)).

[VM options](vm-options.md) describes the variables that change how `vm.sh` starts a VM, such as `LAB_DISK_BYTES`, `LAB_BOOT_ISO`, and `LAB_NO_TPM`.

### Stop the run

Wait a few seconds after the last packet you need. Then press Ctrl-C in the capture's terminal to stop the capture, and in the prototype's terminal to stop the prototype. To stop the capture after a set time instead, add `-a duration:<seconds>` to the `dumpcap` command before `-w`.

## Check and commit a capture

Ubuntu 26.04 confines `tshark` with an AppArmor profile, `/etc/apparmor.d/tshark`. The profile lets `tshark` open capture files only in temporary folders such as `/tmp`, even as root. So give `tshark` the capture on standard input with `-r -`, and let your shell open the file. On the lab host's Linux 7.0 kernel, AppArmor does not recheck a file that your shell opened. To list the packets:

```bash
tshark -r - < ~/deployarr-lab/captures/<name>.pcapng
```

Each `tshark` run still adds an `apparmor="DENIED"` line for `/proc/sys/vm/nr_hugepages` to the kernel log, and a `ptrace` line when it runs as root. They do not stop `tshark`, and no line names the capture.

An experiment commits its captures with its research page, in `docs/research/pxe-lab/captures/`. Start each capture's name with the page's name, such as `single-stage-chain-uefi.pcapng` for `single-stage-chain.md`.

Before you commit a capture, check that it holds no TFTP data and no fragments. For a capture made with the filter in [Start the capture](#start-the-capture), this command prints nothing:

```bash
tshark -r - -Y 'tftp.opcode == 3 or ip.flags.mf == 1 or ip.frag_offset > 0' < ~/deployarr-lab/captures/<name>.pcapng
```

Copy the capture into the repository:

```bash
mkdir -p docs/research/pxe-lab/captures
```

```bash
cp ~/deployarr-lab/captures/<name>.pcapng docs/research/pxe-lab/captures/
```

Commit a decode of the capture's DHCP packets next to it, as `<name>-dhcp.txt`:

```bash
tshark -r - -Y dhcp -V < docs/research/pxe-lab/captures/<name>.pcapng > docs/research/pxe-lab/captures/<name>-dhcp.txt
```

Never commit a capture that holds file data, or any of the Windows files.

## Run an experiment with the harness

`tools/lab/experiment.sh` runs one experiment from a config file. It starts the PXE prototype, the capture, and a VM under a time limit, takes screendumps, and stops the VM when a stop rule fires. Then it derives the results that the research pages cite. A ticket gives its own values in the config file, so it copies no run script of an earlier ticket.

Each ticket has a run folder, `~/deployarr-lab/runs/<ticket>`, and a git worktree on a branch whose name holds the ticket number. Create the run folder, and write the config file in it, such as `~/deployarr-lab/runs/<ticket>/experiment.conf`. Put your own values in place of each `<...>` in the example and the commands below:

```ini
[experiment]
ticket = <ticket>
run_folder = ~/deployarr-lab/runs/<ticket>
worktree = ~/deployarr-wt/<branch>
name = standard-boot-menu
lab_pin = <commit ID>

[run uefi2023-standard-menu-control]
vm = uefi2023
chain = single
base = 2023
store = stores/uefi-standard-menu.bcd
store_sha256 = 80c2217156be146cb0a2050710e5564523cc6adbd87f92ab734189471fdb8228
loader_wait = 30
no_loader_cap = 240
hard_cap = 300
```

The `[experiment]` section sets the values that every run of the ticket shares:

| Parameter | What it sets |
| --- | --- |
| `ticket` | The issue number. `run_folder` must be `~/deployarr-lab/runs/<ticket>`, and the worktree's branch name must hold the number. |
| `run_folder` | The ticket's run folder. Every file a run writes goes in `<run_folder>/<run>/`. |
| `worktree` | The top of the ticket's git worktree. `copy` copies the committed files into its `docs/research/pxe-lab/captures/`. |
| `name` | The research page's name. It starts the name of every committed file, such as `<name>-<run>.pcapng`. |
| `lab_pin` | The full commit ID that `tools/lab/` and `tools/pxe-prototype/` must match in the checkout that runs the harness |

Each `[run <run>]` section sets one run. A run name holds lowercase letters, digits, and hyphens:

| Parameter | What it sets |
| --- | --- |
| `vm` | The VM, `uefi`, `uefi2023`, `bios`, `uefi2`, `uefi3`, or `bios2`, as `lab.conf` names them |
| `chain` | The prototype's `--chain`, `single` or `two-stage` |
| `base` and `store` | The lab root under `~/deployarr-lab/tftp/`, such as `2023`, and the run's store. The `root` command builds the run's TFTP root from them. |
| `root` | Instead of `base` and `store`, a TFTP root that the ticket built itself in the run folder |
| `store_sha256` | The SHA-256 of the store that the root serves at `boot/uefi.bcd` or `boot/bios.bcd` |
| `loader_wait` | Seconds to run on after the harness sees the first `UnlockToken` request, the OS loader's first request |
| `no_loader_cap` | Seconds after the harness's loop starts, once QEMU runs, to stop when no `UnlockToken` request came |
| `hard_cap` | Seconds after the harness's loop starts to stop in any case. QEMU's time limit is 120 seconds more, the capture's 300 seconds more, and the prototype's 360 seconds more. |
| `quiet_after` and `quiet_wait` | Optional, both or neither. Once the harness sees the VM ask for this file name, stop after `quiet_wait` seconds with no new prototype log line. |
| `hold_screen` | Optional. The name of the hold screen in `selected.txt`, `hold` by default, such as `menu` for a boot menu |

`loader_wait`, `no_loader_cap`, `hard_cap`, and `quiet_wait` are each a floor in real time. The harness checks the stop rules once in each pass of its loop, which takes a screendump and then sleeps 1 second. It counts in microseconds of real time from bash's `EPOCHREALTIME`, not in whole seconds. A rule's start point is the pass that saw its request or the last new log line, or the loop's start. That pass comes after the prototype wrote the line. So a rule never fires before its value in seconds has passed since its start point, or since the log line. A stop can come up to about one pass, a little over 1 second, later. The `loader-request` and `quiet-request` stamps in `times.txt` show the time that the rule counts from.

A relative path is relative to the run folder. `store` must be in the run folder or the worktree, and `root` in the run folder, after links are followed. The config file must be in one of them too. A missing parameter, an unknown one, a bad value, or a path outside stops the harness before it starts any process. It exits with code 2 and names the value.

Build the run's root. Each file of the root is a hard link to the lab root, except the store, which is a copy with one link. `<run_folder>/roots/<run>-build.txt` records each link and ends `ROOT-OK`:

```bash
tools/lab/experiment.sh root ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control
```

Bring the lab network up with the uplink off, as [Start the lab network](setup.md#4-start-the-lab-network) says. Then run the experiment as your user, not with `sudo`. It needs `sudo` without a password. It uses `sudo -n` to start the prototype under `timeout`, in `ip netns exec` on a lab network other than the default, and to start `dumpcap`. It also uses `sudo -n` to stop them with `kill` and `pkill`, to run `ss` and `network.sh status`, and to read the lab network's `dnsmasq.log` with `wc` and `tail`:

```bash
tools/lab/experiment.sh run ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control
```

`LAB_NET` picks the lab network, as for every script in `tools/lab/` ([Pick a lab network](networks.md#pick-a-lab-network)). The harness reads every name from `lab.conf`. To run on lab network 1, start it as [Start and stop a lab network](networks.md#start-and-stop-a-lab-network) says. Each run writes a folder that must not exist yet, so give the run its own section in the config, such as `[run uefi2023-standard-menu-control-net1]` with the same values as `[run uefi2023-standard-menu-control]`. Build its root as above, and run:

```bash
LAB_NET=1 tools/lab/experiment.sh run ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control-net1
```

On a lab network other than the default, the prototype runs in the lab network's namespace on `pxe0`, and the capture stays on the bridge in the host's network stack. The config file names no lab network, so one config serves every lab network.

`run` unsets `LAB_NO_TPM`, `LAB_DISK_BYTES`, `LAB_DISK_FIRST`, `LAB_BOOT_ISO`, `LAB_MEM_MIB`, `LAB_CORES`, and `LAB_BALLOON` before it checks the config, so it ignores them in the caller's shell. Each run's VM starts as `vm.sh` starts it with none of them set, so it has no balloon device and no CD drive. It runs at the default size, the 4096 MiB and 2 cores of `VM_MEM_MIB` and `VM_CORES` in `lab.conf`. The idle check counts room for a VM of that size, so its count matches the VM that the run starts. The run's `qemu-cmdline.txt` shows the size, and its `vm.out` holds no `LAB_MEM_MIB=` or `LAB_CORES=` line.

Before it starts anything, `run` checks the config again. It checks the root's links and store, that the checkout has no local change in `tools/lab/` or `tools/pxe-prototype/` and matches `lab_pin`, and that the run's folder does not exist. Then it takes two locks and runs the idle check of its lab network. The first lock is `<run_folder>/.run.lock`, which `run`, `derive`, and `copy` each take, so only one of them runs at a time in a run folder. The second is one per lab network, `~/deployarr-lab/runs/.lab-run.lock` for the default lab network and `~/deployarr-lab/runs/.lab<n>-run.lock` for lab network `<n>`. So a run on one lab network neither waits for a run on another nor refuses because of it. The harness never takes `/run/lock/deployarr-lab.lock`, which `vm.sh` holds only while it counts the lab VMs and starts one.

`tools/lab/experiment.sh idle` prints the idle check on its own, for the lab network that `LAB_NET` picks. It prints `IDLE` when all of these hold, and otherwise one `BUSY:` line for each that fails:

- No QEMU, `dumpcap`, swtpm, PXE prototype, or lab check of this lab network runs. The check finds each process by its own arguments, such as QEMU's `-name`, `dumpcap`'s bridge, or the prototype's `--server-ip`. It lists the processes of other lab networks, and those it cannot place in a lab network, as `OTHER` lines. They do not make this lab network busy.
- No other lab network holds the host for a timing run, and the host has room for one more lab VM, as [The limit on lab VMs](networks.md#the-limit-on-lab-vms) counts it. Such a `BUSY:` line starts `held for a timing run:` or `no room for one more lab VM:`, and passes once the other lab networks' runs end.
- The lab network's bridge exists. Otherwise the line is `lab network <n> is down: no <bridge>.`, with the `up` command, and the check does not run `network.sh status`.
- No socket holds UDP 67, 69, or 4011 in the network stack of the lab network's prototype, and none of its VNC ports is in use.
- `network.sh status` of the lab network exits with code 0 and shows dnsmasq running, each tap with no carrier, and the isolation table. On the default lab network it also shows `br-lab` up with `10.41.0.1/24` and the uplink off. On another lab network it shows `pxe0` up with the server address.
- `/dev/kvm` is writable.

A held lock or a busy lab network stops `run` with code 4, before it starts anything. For a held lock, `run` prints which lock is held on standard error. For a busy lab network, it prints the `BUSY:` lines on standard error and writes the idle check to `<run_folder>/refused-<run>-<UTC>.txt`. It exits with code 0 when the run finished, whatever the boot did, and with code 3 on a lab fault. A start in another lab network can take the room after the idle check. `vm.sh` then refuses the VM, and `fault.txt` starts `vm.sh refused to start the VM:` with its message. Its cleanup stops every process it started.

Then derive the results. For a run that the page uses, copy its committed files into the worktree. Neither step needs the lab:

```bash
tools/lab/experiment.sh derive ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control
```

```bash
tools/lab/experiment.sh copy ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control
```

`derive` takes the run's lab network from the `lab_net=` line of its `env.txt`, so it needs no `LAB_NET`. A run with no such line counts as a run on the default lab network. If `LAB_NET` names another lab network, `derive` stops and says which one the run used. It writes the reduced capture, its DHCP decode, and the selected screendumps to `<run_folder>/commit/`. It fails when a file's SHA-256 is in `~/deployarr-lab/tftp/manifest.txt` or in the root. `copy` copies them only after `derive` passed, and checks the capture again in the worktree.

The run's folder holds these files. The harness writes the full capture there as `capture.pcapng`, not in `~/deployarr-lab/captures/`, so every file of a run stays in its own folder. The committed copy keeps the name `<name>-<run>.pcapng`. Captures from runs made by hand or before the harness stay in `~/deployarr-lab/captures/`.

| File | What it holds |
| --- | --- |
| `times.txt` | Each step's time, with `epoch=` and `uptime=`. Also the stop rule that fired as `stop-rule=`, the host's boot ID before and after the VM, `journal_boot_markers=`, `qemu_exit=`, `capture_discovers=`, `store_served=`, and `run_exit=`. `capture_discovers=` counts the VM's DISCOVERs per transaction ID (xid), so a DISCOVER that the firmware resends with the same xid counts once |
| `env.txt` | The config, the lab network's names in a `lab_net=` line, the kernel, the package versions, the firmware hashes, the checkout's and the worktree's commits, and the size and SHA-256 of each file of the root but `boot.wim` |
| `tools.sha256` | The SHA-256 of each file of `tools/lab/` and `tools/pxe-prototype/` that the run used |
| `preflight.txt` | The idle check before the run |
| `prototype.log`, `capture.pcapng`, `dumpcap.log`, `dnsmasq.log`, `serial.log` | The prototype's log, the full capture, and the logs of `dumpcap`, `dnsmasq`, and the VM's serial port |
| `shots/` | A screendump about every second, one more when a log line names a font, a `.mui` file, a `\resources\` path, `missing.sdi`, or `UnlockToken`, and a last one before the stop. `shots/shots.tsv` lists each with its reason. |
| `qmp-events.log`, `journal-boots.txt` | Every QMP event, with the `SHUTDOWN` event's `reason`, and the journal's boot list, for [the early-end rule](../research/pxe-lab/standard-boot-menu.md#the-early-end-rule) |
| `vmfolder.txt`, `<vm>/` or `lab<n>/<vm>/` | The check that a UEFI VM's `vars.fd` is a fresh copy of its template, and the VM's own folder. `vm.sh` runs with `LAB_DIR` set to the run's folder, so the VM's folder is `<vm>/` on the default lab network and `lab<n>/<vm>/` on lab network `<n>`. |
| `*-proc.txt`, `qemu-cmdline.txt`, `leftovers.txt` | The command line of each process the run started, and every lab process after it. A `BUSY` line in `leftovers.txt` names a process of the run's lab network that still ran, and makes the run exit with code 3. `OTHER` lines name the processes of other lab networks. A `procs_rc=` line other than `0` or `1` means the process check failed, and the run exits with code 3 too. |
| `derived/` | From `derive`: `requests.txt`, `rrq-seq.txt`, `capture-checks.txt`, `tftp-rrq.tsv`, `dhcp-client.tsv`, `winpe-dhcp.txt`, `frames.txt`, `selected.txt`, `pngcheck.txt`, `early-end.txt`, `timer.txt`, `secure-boot.txt` for a UEFI VM, `root-files.sha256`, `commit-checks.txt`, `summary.txt`, and `derive-ok` when every check passed |

`python3 -I tools/lab/experiment.py judge <run folder>` applies the early-end rule to one run. `python3 -I tools/lab/experiment.py same <run folder> <repeat run folder>` compares a run with its repeat. `tools/lab/frames.py` prints the screendumps' text bands and compares two frames.

`python3 -I tools/lab/experiment.py timer <run folder> [<file>]` measures one run from its own files, as [The runs](../research/pxe-lab/error-screen-shutdown.md#the-runs) of the error-screen shutdown page does. It finds the first request for `<file>` in `prototype.log`, `missing.sdi` by default. The first lit screendump at or after that request in `derived/frames.txt` is the first error-screen frame. The later of the request and the screendump before it is the earliest time the screen can have appeared. A `NOTE` line after `frame_before=` says so when the screendump before is lit with the same text set, since then the screen was already up before the request. The command lists the last screendump, each QMP `SHUTDOWN` and `RESET` event, the `qmp-events.log` reader's `EOF`, and the `vm-ended-early`, `stop`, `quit-sent`, and `vm-exited` stamps of `times.txt`. Each comes with its time from the first error-screen frame, from the earliest time, and from the request. The `error_frame=` and `last_shot=` lines also give the screendump's window from `shots/shots.tsv` as `taken=`, which no time difference uses. The end of the run is the one that `judge` takes for a `vm-ended-early` run, and the `stop` stamp for any other stop rule. The `END=` line, which only `NOTE` lines follow, is `guest-reset` when any `RESET` event came, `guest-shutdown` for a single `SHUTDOWN` event with `guest` true and reason `guest-shutdown`, `script-quit` for a single one with reason `host-qmp-quit` in a run whose stop rule is not `vm-ended-early`, and `other` otherwise. A missing part, such as no request, no lit screendump after it, or no QMP log, gives a line that names it. `derive` writes the same lines to `derived/timer.txt`. The timer changes neither what `judge` decides nor the checks of `derive`.

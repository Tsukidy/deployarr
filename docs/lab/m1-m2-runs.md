# Run the M1 and M2 checks

This page says how to install Windows 11 on a lab VM, how to run the M1 and M2 checks in it, and how to carry their files out. [Set up the PXE lab](setup.md) comes first.

## Install Windows 11 on the M1 VM

The [M1 check](../roadmap.md#m1-engine-and-agent-in-a-running-windows) and the [M2 check](../roadmap.md#m2-server-core) run in the `uefi` VM, with Windows 11 that a person installs with Windows Setup. [Test lab](../roadmap.md#test-lab) says why it is the `uefi` VM. A lab run for #633 followed these steps on 2026-12-22, with `LAB_DIR` set as [Where the install lives](#where-the-install-lives) says. [Its record](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md) says what each step did. A step marked "inferred, not run" is one that the run did not reach or did not run as written.

You need:

- The lab network from [step 4](setup.md#4-start-the-lab-network). `vm.sh` connects the VM to the tap device that `up` creates.
- The Windows 11 ISO from [step 6](windows-files.md#the-windows-11-iso-and-the-tftp-folders), with its SHA-256 checked.
- The virtio-win ISO from [The virtio drivers](windows-files.md#the-virtio-drivers), with its SHA-256 checked. Setup reads the drivers from this ISO, which holds the virtio packages of the lab driver folder.
- No PXE server on the bridge, such as the PXE prototype, the [lab check](setup.md#5-check-the-lab), or deployarr. Setup and its restarts run without `LAB_DISK_FIRST`, so `vm.sh` puts the network device ahead of the disk in the boot order. With a PXE server running, the VM then boots from the network instead of from Windows. The starts after the install set `LAB_DISK_FIRST=1`, as [Start the VM after the install](#start-the-vm-after-the-install) says, so the firmware tries the disk first. A PXE server on the bridge then does not take the boot from Windows (inferred, not run).

### Start Setup

1. Start the `uefi` VM with both ISOs as CD drives. Use the paths of your downloads:

	```bash
	tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/Downloads/Windows11_Client_x64_en-us_26300_9457.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0,bootindex=0 \
	    -drive if=none,id=cd1,media=cdrom,readonly=on,file="$HOME/Downloads/virtio-win-0.1.302.iso" \
	    -device ide-cd,drive=cd1,bus=ide.1
	```

2. Open the VM's screen at once, as [Start the VM](pxe-experiment.md#start-the-vm) says. The Windows CD shows `Press any key to boot from CD or DVD.` for about 4 seconds. Press a key. If the prompt passes, the VM tries the network for about 4 minutes and then the empty disk. It then shows the prompt once more and stops at `BdsDxe: No bootable option or device was found.` Press Ctrl-C in the terminal to stop the VM, and start it again (inferred, not run).

`vm.sh` passes every argument after the VM's name to QEMU, after its own arguments. The `uefi` VM uses the `q35` machine type, whose built-in SATA (AHCI) controller has the buses `ide.0` to `ide.5`. `bootindex=0` puts the Windows CD ahead of the network device, which `vm.sh` gives `bootindex=1`, and the disk, which it gives `bootindex=2`. The virtio-win CD has no `bootindex`. In a cloud session for #627, QEMU 8.2.2 from Ubuntu 24.04, run under TCG with SeaBIOS and no OVMF, accepted these arguments on `q35`. Its `info qtree` showed the Windows CD on `ide.0` and the virtio-win CD on `ide.1`. SeaBIOS read the boot order as the Windows CD, the network device, and then the disk. In the [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-cd-prompt-and-the-boot-order), QEMU 10.2.1 with OVMF accepted them too. Its `info qtree` showed the same buses, and OVMF tried the Windows CD, its four network boot entries, and then the disk.

### Run Setup

1. Choose the language and the keyboard. On the page Select setup option, choose Install Windows 11, and tick I agree everything will be deleted including files, apps, and settings. Next stays off until you tick it.
2. On the page that asks for a product key, choose I don't have a product key. Lab VMs install Windows with no product key, as [Test lab](../roadmap.md#test-lab) says.
3. Choose Windows 11 Pro. The M1 and M2 checks name no edition, and Pro is one of the two editions that [Test lab](../roadmap.md#test-lab) lists.
4. Accept the license terms.
5. The page that asks where to install Windows lists no disk, because Setup has no driver for the virtio disk. Choose Load driver, then Browse, and choose the folder `viostor\w11\amd64` on the virtio-win CD. Select the driver that Setup lists, because Install stays off until you do, and install it. The 64 GiB disk then shows as `Disk 0 Unallocated Space`, 64.0 GB.
6. Choose the disk, and let Setup install Windows.
7. Setup restarts the VM. Each time the Windows CD asks for a key, press none. The VM then tries the network device for about 4 minutes, which fails with no PXE server on the bridge, and starts Windows from the disk.

The `viostor` package is attestation-signed, and Secure Boot is on in the `uefi` VM. Setup loaded it in the [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#viostor-in-setup), with Secure Boot on (inferred from a read in the installed Windows, with the same firmware and keys, as [its Secure Boot section](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#secure-boot-in-the-installed-windows) says).

### Get through the out-of-box experience

Microsoft says "Windows 11 Pro for personal use and Windows 11 Home require internet connectivity and a Microsoft account during initial device setup" ([Windows 11 specifications](https://www.microsoft.com/en-us/windows/windows-11-specifications), quoted in [Ready-to-use OOBE settings](../architecture/end-state.md#ready-to-use-oobe-settings)). The VM has no network here, because Windows has no driver for its virtio network device yet, and the lab bridge has no uplink. In the [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-out-of-box-experience), the page `Let's connect you to a network` offered no way on without a network. It had an `Install driver` button and a Next button that stayed off. These steps got past it:

1. On that page, press Shift+F10. A Command Prompt window opens.
2. Click inside the window, so that it takes the keys. In the run, keys typed before a click went to the page's `Install driver` button, which earlier Tab presses had focused.
3. Run `start ms-cxh:localonly`. A window opens with `Create a user for this PC`.
4. Type a user name, such as `labuser`. Leave both password fields empty, and choose Next. Windows asks no security questions.
5. Choose the privacy settings, and then Accept. The desktop follows, with no restart.

Windows is then not in audit mode. At each start, it signs in the user with no password prompt.

The owner reports that Home and Pro finish setup without internet through audit mode and the unattend file ([#25](https://github.com/Tsukidy/deployarr/issues/25#issuecomment-6837445895)). Microsoft's page [Boot Windows to audit mode or OOBE](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/boot-windows-to-audit-mode-or-oobe) says "At the OOBE screen, press CTRL + SHIFT + F3. Windows reboots the computer into audit mode" (checked on 2026-12-10). Its [Audit mode overview](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/audit-mode-overview) says "When you boot to Audit mode, you log into the system using the built-in administrator account" (checked on 2026-12-10). The lab run of #633 did not try audit mode, because the steps above reached a desktop first. The M1 check needs no answer on audit mode, because the VM runs Windows with the local account, and the [lab run of #658](../research/m1-check-windows-11-26300.9457.md#result) did the M1 check in it. Whether the M2 check can run in audit mode, and how the VM leaves it without a network, stay unknown, because the M2 check has not run.

### Set the time zone to UTC

Set Windows' time zone to UTC, because the VM's real-time clock holds the host's UTC and Windows reads that clock as local time. `vm.sh` passes QEMU no `-rtc` option, and QEMU 10.2.1 starts the clock at UTC by default ([`system/rtc.c`](https://github.com/qemu/qemu/blob/v10.2.1/system/rtc.c#L37-L41)). With UTC as its zone, Windows' local time and its UTC both match the host's UTC.

Open Command Prompt as administrator, and run this command:

```bat
tzutil /s "UTC"
```

Microsoft's [tzutil](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/tzutil) page gives `tzutil [/?] [/g] [/s <timezoneID>[_dstoff]] [/l]`, where `/g` "Displays the current time zone ID". It says of the ID, "Your value must be surrounded by quotes" (checked on 2026-12-23). `tzutil /g` then prints `UTC`.

After the change, Windows keeps its own UTC, still ahead by the offset of the zone that Setup chose, likely until the next start of the VM. The #633 run did not run this step. The lab run for [#809](https://github.com/Tsukidy/deployarr/issues/809) on 2026-12-23 ran it in the kept M1 VM, after the rest of this how-to and the M1 check, not right after the out-of-box experience. Its evidence is in [#825](https://github.com/Tsukidy/deployarr/pull/825), and "inferred, not run" in this step refers to that run. In that run, Setup had chosen `Pacific Standard Time`, and Windows' UTC was 8 hours ahead of `date -u` on the lab host. Right after `tzutil /s "UTC"`, `tzutil /g` printed `UTC`, and Windows' UTC and its local time were both still 8 hours ahead. Windows also wrote that local time to the real-time clock, and QEMU reported an `RTC_CHANGE` event with an offset of 28799 seconds. So a restart of Windows in the same QEMU process likely keeps the gap (inferred, not run). A new start of the VM ends it, because QEMU starts the clock afresh at the host's UTC. After [Start the VM after the install](#start-the-vm-after-the-install), run these two commands in a Command Prompt to check the zone and the clock:

```bat
tzutil /g
```

```bat
powershell -NoProfile -Command "[DateTime]::UtcNow.ToString('o')"
```

The first prints `UTC`. The second prints Windows' UTC, which matches `date -u` on the lab host within a few seconds. In the lab run for #809, Windows' UTC was within 2 seconds of the host's UTC at the press of Enter, at a new start of the VM and again after a restart of Windows. The gap includes the time that PowerShell takes to start.

### Install NetKVM

Once Windows shows a desktop, install the `NetKVM` driver, so that the M2 agent reaches the server. Open Command Prompt as administrator, and run this command with the virtio-win CD's drive letter in place of `E:`. In the lab run of #633, the CD was `E:`.

```bat
pnputil /add-driver E:\NetKVM\w11\amd64\*.inf /install
```

Microsoft's [PnPUtil command syntax](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/pnputil-command-syntax) gives `PNPUTIL /add-driver <filename.inf | *.inf> [/subdirs] [/install] [/reboot]`, where `/install` installs the driver on any matching device. In the [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#netkvm), Windows installed the attestation-signed `NetKVM` package with Secure Boot on and asked for no restart. The `Red Hat VirtIO Ethernet Adapter` started, and Windows got an address from the lab's DHCP server.

### Start the VM after the install

Shut down Windows. Then start the VM without the ISOs, with its disk first:

```bash
LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

`LAB_DISK_FIRST=1` puts the disk ahead of the network device, as [`LAB_DISK_FIRST`](vm-options.md#lab_disk_first) says. So the VM starts Windows from the disk with no network boot attempt. In the lab run of #801, Windows logged event 6005 about 16 seconds after the start, against 4 min 21 s to 4 min 25 s in the [M1 check of #658](../research/m1-check-windows-11-26300.9457.md#timeline).

Without the variable, and with no PXE server on the bridge, the network boot fails after about 4 minutes, and the VM then starts Windows from the disk.

### Where the install lives

The install lives in the VM's disk image, `~/deployarr-lab/uefi/disk.qcow2`. The VM's firmware variables, `vars.fd`, and its TPM state, `tpm/`, sit in the same folder. Setup adds a boot entry, Windows Boot Manager, to the firmware variables. The [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-firmwares-boot-order-after-the-install) found it after the CD and the four network boot entries, so each start of the VM waits for the network attempts first, unless the start sets `LAB_DISK_FIRST=1`, as [Start the VM after the install](#start-the-vm-after-the-install) does.

These lab steps erase the install:

- Resetting the VM's folder, as [Reset a VM](vm-options.md#reset-a-vm) says.
- Deleting the disk image to change its size with `LAB_DISK_BYTES`, or to go back to 64 GiB.
- A deployment to the `uefi` VM from M3 on, which applies a new image to its disk (inferred).

To keep the install apart from other runs on the `uefi` VM, give it its own folder. Set `LAB_DIR` on every `vm.sh` command on this page, for example:

```bash
LAB_DIR=$HOME/deployarr-lab-m1 LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

`vm.sh` then keeps the disk image, the firmware variables, and the TPM state in `~/deployarr-lab-m1/uefi`, which the steps above do not touch unless they run with the same `LAB_DIR`. The VM keeps the `uefi` VM's MAC address, SMBIOS UUID, baseboard serial, and tap device. So it cannot run at the same time as the `uefi` VM, and a server sees the two as one PC (inferred).

## Put the agent and its task sequence on the M1 VM

The [M1 check](../roadmap.md#m1-engine-and-agent-in-a-running-windows) runs `deployarr-agent` in the `uefi` VM with a task sequence from a local file. These steps put the agent's exe and the sequence file on the VM's disk. They work with the uplink off, and they do not use the VM's network, so they do not need `NetKVM`. A lab run for #658 followed these steps on 2026-12-22, with `LAB_DIR` set as [Where the install lives](#where-the-install-lives) says. [Its record](../research/m1-check-windows-11-26300.9457.md#the-steps) says what each step did. A step marked "inferred, not run" is one that the run did not run as written.

You need:

- Windows 11 on the `uefi` VM, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm).
- The lab network from [step 4](setup.md#4-start-the-lab-network). `vm.sh` connects the VM to the tap device that `up` creates, even though these steps send nothing over it.
- No PXE server on the bridge, as the install how-to says. With one running, a start without `LAB_DISK_FIRST=1` boots from the network instead of from Windows.
- The task sequence for the run, as one JSON document in the [JSON format](../architecture/core-data-shapes.md#json-format).
- The commit under test, pushed to GitHub, with a successful run of the Rust workflow.

### Get the agent build

The agent for a lab run comes from CI. The Windows job of the Rust workflow (`.github/workflows/rust.yml`) builds `deployarr-agent.exe` in release mode, checks its imports with `cargo xtask agent-imports`, and uploads it as the `deployarr-agent` artifact. So the exe in the lab is the one whose imports CI checked, and the lab host needs no Windows toolchain. The BCD stores of [step 6](windows-files.md#the-windows-11-iso-and-the-tftp-folders) also come from a CI artifact.

1. Find the successful Rust run of the commit under test. Put the full commit hash in place of `<commit>`:

	```bash
	run_id=$(gh run list --repo Tsukidy/deployarr --workflow rust.yml --commit <commit> --status success --limit 1 --json databaseId --jq '.[0].databaseId')
	echo "$run_id"
	```

	The command prints the run's ID. An empty line means the commit has no successful run yet. A run from a pull request carries the hash of the pull request's last commit.

2. Download the artifact into a folder outside the repository:

	```bash
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-agent --dir ~/deployarr-m1-media
	```

	`~/deployarr-m1-media/deployarr-agent.exe` then holds the agent. `gh run download` extracts the artifact's zip file into the folder.

	`gh` 2.89.0 does not overwrite a file that is already in the folder. In a cloud session for #634, a second `gh run download` of the same artifact into the same folder stopped with `file exists` and exit code 1. So before you download a new agent, delete the old one:

	```bash
	rm -f ~/deployarr-m1-media/deployarr-agent.exe
	```

### Make the media

1. Copy the task sequence and its `content` folder into the same folder. The M1 check's sample sequence is `tools/lab/m1/sequence.json`, and its `content` folder holds the script that it runs. Run from the repository, or use the path of your own sequence (inferred, not run):

	```bash
	cp tools/lab/m1/sequence.json ~/deployarr-m1-media/sequence.json
	cp -r tools/lab/m1/content ~/deployarr-m1-media/
	```

	The sample restarts Windows three times. Each step that writes appends a line with its step number to `C:\Windows\Temp\Deployarr\m1-check.txt`, beside the agent's log. [Agent](../architecture/agent.md#agent) describes it.

2. Make an ISO from the folder, with Joliet names so that Windows reads the long file names:

	```bash
	xorriso -as mkisofs -o ~/deployarr-m1-media.iso -V DEPLOYARR_M1 -J -joliet-long -r ~/deployarr-m1-media
	```

	`xorriso` is the tool that [Boot image](../architecture/boot-image.md#boot-image) names for deployarr's ISO. In a cloud session for #634, `xorriso` 1.5.6 made an ISO from a folder with a stand-in `deployarr-agent.exe` and `sequence.json`, and its Joliet tree held both names. In the lab run for #658, the lab's `xorriso` 1.5.6 from Ubuntu 26.04 made the ISO, and Windows read its long names. The ISO has no boot image, so the VM cannot boot from it.

Run both steps again after you change the sequence or download a new agent. In the same cloud session, a second run of the `xorriso` command replaced the existing ISO file, and the new ISO held the changed sequence.

### Attach the media and copy the files

1. Start the `uefi` VM with the ISO as a CD drive. Set the same `LAB_DIR` as the install. The command uses `$HOME/deployarr-lab-m1`, the example folder of [Where the install lives](#where-the-install-lives). Leave `LAB_DIR` out when the install used the default folder, `~/deployarr-lab/uefi`:

	```bash
	LAB_DIR=$HOME/deployarr-lab-m1 LAB_DISK_FIRST=1 tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/deployarr-m1-media.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0
	```

	The CD has no `bootindex`, so the firmware does not try to boot from it. This follows from upstream OVMF's [`BootOrderComplete`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/QemuBootOrderLib/QemuBootOrderLib.c#L1998), which leaves out of `BootOrder` each PCI boot option that QEMU's `bootindex` values do not name. With `LAB_DISK_FIRST=1`, as in [Start the VM after the install](#start-the-vm-after-the-install), the VM starts Windows from the disk with no network boot attempt. The lab run for #779 confirmed both, with a CD attached the same way ([Timeline](../research/m2-check-windows-11-26300.9457.md#timeline-of-run-2)).

2. In Windows, open Command Prompt as administrator. Copy the files from the CD to a folder on the VM's disk, with the CD's drive letter in place of the `D:` in the command:

	```bat
	xcopy D:\ C:\deployarr-m1\ /s /e /i /y
	```

	`/s` and `/e` copy the `content` folder too. The xcopy page says `/e` "Copies all subdirectories, even if they're empty" and to use it with `/s`.

	The run and its three reboots then read the files from the disk, not from the CD. Microsoft's [xcopy](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/xcopy) page says "By default, xcopy removes the read-only attribute" (checked on 2026-12-12). So the copies can change, even though the files on the CD are read-only.

`C:\deployarr-m1\deployarr-agent.exe` and `C:\deployarr-m1\sequence.json` then hold the agent and the sequence, and `C:\deployarr-m1\content` holds the sequence's content. `deployarr-agent install C:\deployarr-m1\sequence.json`, run as administrator, installs the `DeployarrAgent` service for the sequence and starts it, as [Agent](../architecture/agent.md#agent) says. In the lab run for #658, the sample sequence then finished, and its log shows each step once ([Result](../research/m1-check-windows-11-26300.9457.md#result)).

## Run the server on the lab host and point the M1 VM's agent at it

The [M2 check](../roadmap.md#m2-server-core) runs `deployarr-agent` in the `uefi` VM with a task sequence from `deployarr-server` on the lab host. These steps start the server, give it the sample sequence and a pre-staged record for the VM, open the web UI, and register the VM's agent. A lab run for #779 followed these steps on 2026-12-29, on a copy of the M1 VM, and the sequence finished. [Its record](../research/m2-check-windows-11-26300.9457.md#the-steps) says what each step did. A step marked "inferred, not run" is one that the run did not run as written.

You need:

- Windows 11 on the `uefi` VM, with the NetKVM driver, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm). The agent reaches the server over the VM's network.
- The default lab network from [step 4](setup.md#4-start-the-lab-network), with the uplink off. The server listens on the lab host's address on `br-lab`, `10.41.0.1`, which exists only while the network is up. On another lab network, the host's network stack takes no part in the bridge, as [How the lab networks stay apart](networks.md#how-the-lab-networks-stay-apart) says, so the VM does not reach a server that runs there.
- No PXE server on the bridge, as the install how-to says. `deployarr-server` has no PXE service yet.
- The `curl` package, which is not in the package list of [step 1](setup.md#1-install-the-packages). Install it with `sudo apt-get install -y curl` (inferred, not run).
- The commit under test, pushed to GitHub, with a successful run of the Rust workflow, and a checkout of that commit.

### Get the server build

The Rust workflow uploads the Linux build of the server as the `deployarr-server` artifact and the web UI's files as the `deployarr-ui` artifact, beside the `deployarr-agent` artifact. Take all three from one run, so that the server, the UI, and the agent come from the same commit.

1. Find the run and keep its ID in `run_id`, as step 1 of [Get the agent build](#get-the-agent-build) says.

2. In the same terminal, download the server and the UI:

	```bash
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-server --dir ~/deployarr-m2-server
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-ui --dir ~/deployarr-m2-server/ui
	```

	The server looks for the UI in the folder `ui` beside its executable, as [Config file](../architecture/server.md#config-file) says.

3. Download the agent into the folder that the VM's media comes from:

	```bash
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-agent --dir ~/deployarr-m2-media
	```

Before you download another build, stop the server and delete the old files, because `gh run download` does not overwrite a file. In the run, `gh` 2.46.0 stopped with `file exists` and exit code 1. This keeps the config files and the data folder:

```bash
rm -rf ~/deployarr-m2-server/deployarr-server ~/deployarr-m2-server/ui ~/deployarr-m2-media/deployarr-agent.exe
```

### Start the server on the lab host

1. Write the server's config file:

	```bash
	cat > ~/deployarr-m2-server/server.toml <<'END'
	data_dir = "data"
	listen = ["10.41.0.1:8443", "127.0.0.1:8443"]
	certificate_names = ["10.41.0.1"]
	server_url = "https://10.41.0.1:8443"
	END
	```

	The VM uses `10.41.0.1`, and the admin API and the web UI use `127.0.0.1`. The file leaves out `admin_allow_remote`, so both answer only the lab host itself. The data folder is `~/deployarr-m2-server/data`. It holds the private CA's key, so keep it out of the repository and out of the evidence.

2. Write the CA certificate for `curl` and the agent config file for the VM:

	```bash
	~/deployarr-m2-server/deployarr-server --config ~/deployarr-m2-server/server.toml ca-cert > ~/deployarr-m2-server/ca.pem
	~/deployarr-m2-server/deployarr-server --config ~/deployarr-m2-server/server.toml agent-config ~/deployarr-m2-media/agent.toml
	```

	The first command creates the CA in the data folder. The [agent config file](../architecture/server.md#agent-config-file) holds the server's URL and the CA certificate, and no secret. If you delete the data folder, the next start makes a new CA, so run both commands again and copy the new agent config file to the VM.

3. Start the server in its own terminal, and leave it running:

	```bash
	~/deployarr-m2-server/deployarr-server --config ~/deployarr-m2-server/server.toml serve
	```

	It logs `listening for HTTPS` once for each address. It needs no `sudo`, because port 8443 is above 1023. Ctrl-C stops it. A later start keeps the data.

4. If the lab host runs ufw, let the VM reach the server (inferred, not run). `sudo ufw status` says `active` when it does:

	```bash
	sudo ufw allow in on br-lab
	```

### Save the sequence, its content, and the VM's record

These commands call the [admin API](../architecture/server.md#admin-api) from the lab host. The sample sequence is the one of the M1 check, `tools/lab/m1/sequence.json`. Its ID is `M1-THREE-RESTARTS`. Run the commands from the repository, in another terminal than the server's.

1. Save the sample sequence:

	```bash
	curl --cacert ~/deployarr-m2-server/ca.pem -H 'Content-Type: application/json' --data-binary @tools/lab/m1/sequence.json https://127.0.0.1:8443/api/v1/admin/task-sequences
	```

	The answer starts with `{"saved":` and names the version. Each save stores a new version, and a registration takes the latest one.

2. Upload the script that the sequence runs, under the name that its steps give, `append.ps1`:

	```bash
	curl --cacert ~/deployarr-m2-server/ca.pem -T tools/lab/m1/content/append.ps1 https://127.0.0.1:8443/api/v1/admin/content/append.ps1
	```

	The answer holds the name, the SHA-256, and the size of the file.

3. Add the pre-staged record of the `uefi` VM, by the MAC address in the table at the top of [Set up the PXE lab](setup.md#set-up-the-pxe-lab):

	```bash
	curl --cacert ~/deployarr-m2-server/ca.pem -H 'Content-Type: application/json' --data '{"mac": "52:54:00:41:00:11", "task_sequence": "M1-THREE-RESTARTS"}' https://127.0.0.1:8443/api/v1/admin/pre-staged-records
	```

	The answer is the record as the server stored it. A record that is already there gets a `refused` answer, and the server keeps the old one. The server refuses a record whose sequence it does not hold, so save the sequence first.

### Open the UI

1. On the lab host, open `https://127.0.0.1:8443/` in a browser. The UI refuses a client at any other address, so do not open it at `10.41.0.1`. The browser warns about the certificate, because it does not trust the server's private CA. Go on past the warning (inferred, not run). The run used a headless browser that was set to accept the certificate.

	When the lab host has no desktop, forward the port through SSH from your own PC, and open the same address there (inferred, not run). The server then sees a client at `127.0.0.1`:

	```bash
	ssh -L 8443:127.0.0.1:8443 <host>
	```

2. Choose Task sequences, and check that the list shows `M1-THREE-RESTARTS`. Then choose Deployments and leave the page open, so that it shows the deployment live from its start.

	A step that takes only a few milliseconds, such as `Set the check file`, may never show there as the current step. The deployment's own page lists each step.

### Copy the agent and its config file to the VM

1. Make an ISO from the folder that holds `deployarr-agent.exe` and `agent.toml`. The options are those of [Make the media](#make-the-media):

	```bash
	xorriso -as mkisofs -o ~/deployarr-m2-media.iso -V DEPLOYARR_M2 -J -joliet-long -r ~/deployarr-m2-media
	```

	The media holds no sequence and no content, because the agent gets both from the server.

2. Start the `uefi` VM with the ISO as a CD drive. Set or leave out `LAB_DIR` as [Attach the media and copy the files](#attach-the-media-and-copy-the-files) says:

	```bash
	LAB_DIR=$HOME/deployarr-lab-m1 LAB_DISK_FIRST=1 tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/deployarr-m2-media.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0
	```

	The run set `LAB_DIR` to its copy of the VM. It also added the transfer disk of [Attach the transfer disk](#attach-the-transfer-disk) and three `-qmp` sockets ([The steps](../research/m2-check-windows-11-26300.9457.md#the-steps)). With the transfer disk attached, the CD was `E:`.

3. In Windows, open Command Prompt as administrator. Copy the files to the VM's disk, with the CD's drive letter in place of the `D:` in the command:

	```bat
	xcopy D:\ C:\deployarr-m2\ /s /e /i /y
	```

### Register the agent

1. If an earlier run on this VM failed, or `C:\Deployarr` is still there, remove what it left. A finished run of the current agent leaves no service and no `C:\Deployarr`. The finished M1 check of #658 used an older agent, which left the folder with an empty `scripts` folder. The run for #779 ran the command in that state, so the case of a failed run is inferred, not run:

	```bat
	C:\deployarr-m2\deployarr-agent.exe remove
	```

2. Delete the check file of an earlier run, because the sample sequence appends to it. `del` says that it could not find the file when there is none:

	```bat
	del C:\Windows\Temp\Deployarr\m1-check.txt
	```

	The agent appends to its log, `C:\Windows\Temp\Deployarr\deployarr-agent.log`, so the log of an earlier run stays at the start of the file. The new run's lines start at `Deployment <id> runs from instruction 0`, with the new deployment's ID.

3. Register the VM and start the run:

	```bat
	C:\deployarr-m2\deployarr-agent.exe install --config C:\deployarr-m2\agent.toml
	```

	The command prints `Registered with https://10.41.0.1:8443, which sent deployment <id>, and started the DeployarrAgent service to run it.` The first restart starts less than a second later, so the message is easy to miss. The Deployments page then shows the deployment. Click it to see its steps and log lines live. The sample restarts Windows three times, and the service goes on after each restart, as [Agent](../architecture/agent.md#agent) says. In the run, with `LAB_DISK_FIRST=1`, the sequence took just under 2 minutes. The UI can show the step that restarts Windows as the current step until Windows is back.

	The error `the server has no pre-staged record for the MAC addresses that the agent sent` names those addresses. Compare them with the record.

The agent sends the server its log at the end of the run. Read it on the lab host through the [admin API](../architecture/server.md#admin-api), with the deployment's ID in place of `<id>` (inferred, not run):

```bash
curl --cacert ~/deployarr-m2-server/ca.pem 'https://127.0.0.1:8443/api/v1/admin/deployments/<id>/log'
```

The answer is 404 until the agent has sent its log. [Carry files out of the M1 VM](#carry-files-out-of-the-m1-vm) says how to bring other files to the host, or the agent's log from a run that sent none.

## Carry files out of the M1 VM

These steps bring files, such as the agent's log, out of the `uefi` VM on a small disk image. They do not use the VM's network. Windows begins to encrypt the disk in the boot that attaches it, so the steps turn BitLocker off on it before the VM shuts down. The lab run for #658 carried its files out this way on 2026-12-22, but it turned BitLocker off in a second boot. [BitLocker on the transfer disk](../research/m1-check-windows-11-26300.9457.md#bitlocker-on-the-transfer-disk) says what the run did. The lab run for #779 followed the steps on 2026-12-29 with no second boot ([The steps](../research/m2-check-windows-11-26300.9457.md#the-steps)). In these steps, "the run" is the run for #658.

You need:

- Windows 11 on the `uefi` VM, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm), and the lab network, as [Put the agent and its task sequence on the M1 VM](#put-the-agent-and-its-task-sequence-on-the-m1-vm) says.
- The `fdisk` package, which holds `sfdisk`, and the `dosfstools` package, which holds `mkfs.fat`. Neither is in the package list of [step 1](setup.md#1-install-the-packages):

	```bash
	sudo apt-get install -y fdisk dosfstools
	```

### Make the transfer disk

Make a 64 MiB raw disk image with an MBR and one FAT partition labeled `M1XFER`. The command uses `~/deployarr-m1-xfer.img`. Use a new image for each run:

```bash
truncate -s 64M ~/deployarr-m1-xfer.img
printf 'label: dos\nstart=2048, type=e\n' | /usr/sbin/sfdisk --no-reread --no-tell-kernel -q ~/deployarr-m1-xfer.img
/usr/sbin/mkfs.fat -F 16 --offset 2048 -n M1XFER ~/deployarr-m1-xfer.img 64512
```

The run's own tool made its transfer disk with these commands. The partition starts at sector 2048 and fills the 64,512 KiB after it.

### Attach the transfer disk

1. Start the `uefi` VM with the transfer disk on `ide.1`, with the same `LAB_DIR` as the install. To bring the media CD of [Attach the media and copy the files](#attach-the-media-and-copy-the-files) in the same boot, keep its two arguments too:

	```bash
	LAB_DIR=$HOME/deployarr-lab-m1 tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/deployarr-m1-media.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0 \
	    -drive if=none,id=xfer0,format=raw,file="$HOME/deployarr-m1-xfer.img" \
	    -device ide-hd,drive=xfer0,bus=ide.1
	```

	The run used these arguments, with its own paths, and also three `-qmp` sockets ([Commands](../research/m1-check-windows-11-26300.9457.md#commands)).

2. In Windows, open Command Prompt as administrator, and find the transfer disk's drive letter by its label, `M1XFER`:

	```bat
	powershell -NoProfile -Command "Get-Volume | Format-Table DriveLetter,FileSystemLabel,FileSystem,Size"
	```

	Do not assume a letter. In the run, with the media CD attached, the transfer disk was `D:` and the CD was `E:`. The commands below use `<letter>`.

### Copy the files and turn BitLocker off

1. Copy the files to the transfer disk, for example the agent's log and the check file:

	```bat
	copy /y C:\Windows\Temp\Deployarr\deployarr-agent.log <letter>:\
	copy /y C:\Windows\Temp\Deployarr\m1-check.txt <letter>:\
	```

2. Turn BitLocker off on the transfer disk, after the copies and before the VM shuts down:

	```bat
	manage-bde -off <letter>:
	```

	Windows encrypts a data disk that is attached later. In the run, `manage-bde -status` showed the transfer disk at `Encryption in Progress`, with `XTS-AES 128` and `Protection Off`. The host's `cryptsetup` cannot open a volume that is still encrypting. It failed with `BITLK devices with type 'encrypt-on-write' cannot be activated.` ([BitLocker on the transfer disk](../research/m1-check-windows-11-26300.9457.md#bitlocker-on-the-transfer-disk)). That run ran `manage-bde -off` in a second boot. The run for #779 ran it in the boot that copied the files, and the host then read the disk.

3. Check the state, and run the command again until it shows `Fully Decrypted`:

	```bat
	manage-bde -status <letter>:
	```

	In the run, on the 64 MiB volume, `manage-bde -off` printed `Decryption is now in progress.`, and the status read `Fully Decrypted` and `0.0%` right after it.

4. Shut down the VM:

	```bat
	shutdown /s /t 0
	```

### Read the files on the host

Extract the partition from the image, then the files from the partition. `7z` comes from the `7zip` package of [step 1](setup.md#1-install-the-packages):

```bash
mkdir -p ~/deployarr-m1-xfer
7z x -tmbr ~/deployarr-m1-xfer.img -o"$HOME/deployarr-m1-xfer"
7z x -tfat ~/deployarr-m1-xfer/0.fat -o"$HOME/deployarr-m1-xfer/files"
```

The first command writes the partition as a file. In a cloud session for #805, 7-Zip 23.01 wrote the partition of an image made with the commands above as `0.fat`, and so did 7-Zip 26.00 on the lab host in the run for #779. If it writes another name, use that name in the second command. The run read its copy with its own tool, after the second boot. In the run, `7z` failed with `Can't open as archive` on a partition that BitLocker was still encrypting. The run then started the VM again with a copy of the transfer disk and ran steps 2 to 4 of [Copy the files and turn BitLocker off](#copy-the-files-and-turn-bitlocker-off) there, and the host read the files after that.

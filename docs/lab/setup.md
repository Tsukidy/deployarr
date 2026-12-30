# Set up the PXE lab

This page builds the lab that every lab run and PXE experiment uses. It is a how-to for the lab host. [Run the M1 and M2 checks](m1-m2-runs.md) says how to run those checks in the lab. The [Test lab](../roadmap.md#test-lab) section of the roadmap says what the lab must provide. Every step is safe to run again.

The lab has six VMs on an isolated bridge:

| VM | Firmware | Secure Boot keys | MAC address | SMBIOS UUID | Baseboard serial |
| --- | --- | --- | --- | --- | --- |
| `uefi` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys | `52:54:00:41:00:11` | `4c414200-0000-4000-8000-000000000011` | `DEPLOYARR-LAB-UEFI` |
| `uefi2023` | OVMF, Secure Boot on, TPM 2.0 | Only the Windows UEFI CA 2023 in `db` | `52:54:00:41:00:12` | `4c414200-0000-4000-8000-000000000012` | `DEPLOYARR-LAB-UEFI2023` |
| `bios` | SeaBIOS with QEMU's iPXE ROM | None | `52:54:00:41:00:21` | `4c414200-0000-4000-8000-000000000021` | `DEPLOYARR-LAB-BIOS` |
| `uefi2` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys, as `uefi` | `52:54:00:41:00:13` | `4c414200-0000-4000-8000-000000000013` | `DEPLOYARR-LAB-UEFI2` |
| `uefi3` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys, as `uefi` | `52:54:00:41:00:14` | `4c414200-0000-4000-8000-000000000014` | `DEPLOYARR-LAB-UEFI3` |
| `bios2` | SeaBIOS with QEMU's iPXE ROM, as `bios` | None | `52:54:00:41:00:22` | `4c414200-0000-4000-8000-000000000022` | `DEPLOYARR-LAB-BIOS2` |

Six is the number of VMs that fit on the lab host at once when each one only boots WinPE. [The limit on lab VMs](networks.md#the-limit-on-lab-vms) gives the numbers.

`vm.sh` starts each VM with 4096 MiB of memory and 2 cores, the size of a VM that finishes a deployment. [Memory and cores of a VM](vm-options.md#memory-and-cores-of-a-vm) says how to start one with less.

The scripts in [`tools/lab/`](../../tools/lab/) hold these settings in `lab.conf`. The table gives the values of the default lab network. The lab host can run more lab networks beside it, each with its own VMs. [Run several lab networks](networks.md#run-several-lab-networks) gives their values.

The lab host has a full GitHub login, so the cloud session limits in [GitHub from a cloud session](../../CLAUDE.md#github-from-a-cloud-session), such as `gh` for search only, do not apply to its session. [Tools](../agents/issue-tracker.md#tools) gives the `gh` form of each issue operation, and the rules in [`AGENTS.md`](../../AGENTS.md) still apply, such as draft pull requests, claims, no commits to `main`, and no deleted branches.

## What you need

- An x86-64 PC or server with hardware virtualization (Intel VT-x or AMD-V) turned on in its firmware settings.
- A CPU with every processor feature that the [Test lab](../roadmap.md#test-lab) section lists, such as SSE4.2 and PrefetchW. The VMs use the host's CPU model, and Windows 11 needs these features. The check in step 5 tests them.
- 16 GB of memory and 100 GB of free disk. The check runs the six VMs at once. Each one only network-boots, so it gets the size that `WINPE_MEM_MIB=1024` and `WINPE_CORES=1` in `lab.conf` set. A VM that finishes a deployment takes 4096 MiB and 2 cores.
- For the full check, 6 logical CPUs, as `nproc` counts them, and 8192 MiB of `MemTotal` in `/proc/meminfo`. That is 6 VMs of 1024 MiB and 1 core each, plus 2048 MiB for the host. [The limit on lab VMs](networks.md#the-limit-on-lab-vms) gives the rule. A smaller host can check fewer VMs at a time, such as with `sudo tools/lab/check.sh uefi`.
- Ubuntu 26.04 LTS, desktop or server. The steps ran on Ubuntu 26.04.1 LTS, and the scripts use its package versions and file paths. Nobody has run this version of the lab guide on Ubuntu 24.04.
- An account that can run `sudo`.
- About 10 GB of downloads for the PXE experiments, of which the Windows 11 ISO is 9 GB. The [Windows 10 and Windows Server images](windows-files.md#the-windows-10-and-windows-server-images) that the M3 check deploys add more, such as 6 GB for the Windows Server ISO. The [virtio drivers](windows-files.md#the-virtio-drivers) add a 0.9 GB ISO.

By default the lab bridge has no uplink. The VMs reach only the host, and nothing on your network reaches the VMs. This stays true for IPv4 when the host forwards IPv4 for another reason. `up` adds rules that stop the host from forwarding IPv4 between the bridge and another interface. [Step 4](#4-start-the-lab-network) describes them. Only the [M7 check](../roadmap.md#m7-applications) of the `InstallUpdates` step turns on the uplink. [Turn on the uplink](networks.md#turn-on-the-uplink) says how.

## 1. Install the packages

```bash
sudo apt-get update
```

```bash
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y qemu-system-x86 qemu-utils ovmf swtpm swtpm-tools dnsmasq-base nftables ipxe-qemu seabios tshark wimtools 7zip osslsigncode python3-venv git xorriso
```

[Check the lab](#5-check-the-lab) tests that each of these packages is installed. `tools/lab/packages.txt` lists them for the check. A unit test in `tools/lab/test_check_summary.py` fails when that file and this command list different packages, so a change to the command changes the file too.

The list has `dnsmasq-base` and not `dnsmasq`. The `dnsmasq` package adds a system service that holds UDP port 67 on every interface.

`xorriso` makes the ISO that carries the agent to the M1 VM, as [Put the agent and its task sequence on the M1 VM](m1-m2-runs.md#put-the-agent-and-its-task-sequence-on-the-m1-vm) says.

`tools/lab/network.sh` sets its firewall rules with `nft`, from the `nftables` package. Without `nft`, `up` stops with `The lab network needs nft. Install the nftables package.` before it changes anything.

Let your account use KVM, then sign out and sign in again:

```bash
sudo usermod -aG kvm "$USER"
```

Check that KVM works. The command prints `KVM ready`:

```bash
test -w /dev/kvm && echo "KVM ready"
```

## 2. Get the repository

```bash
git clone https://github.com/Tsukidy/deployarr.git ~/deployarr
```

```bash
cd ~/deployarr
```

Run every later command from this folder.

## 3. Create the Secure Boot keys for the 2023 VM

The `uefi` VM uses Ubuntu's `/usr/share/OVMF/OVMF_VARS_4M.ms.fd`. Its `db` holds the Microsoft Windows Production PCA 2011, the Microsoft Corporation UEFI CA 2011, the Microsoft UEFI CA 2023, the Microsoft Option ROM UEFI CA 2023, and the Windows UEFI CA 2023.

The `uefi2023` VM needs a store whose `db` holds only the Windows UEFI CA 2023. Ubuntu's `python3-virt-firmware` 25.12 cannot make one, because it has no `--enroll-microsoft` option. So install version 26.10 in its own environment.

On Python 3.13 and later, `virt-firmware` needs `crypt_r`. PyPI has no wheel for `crypt_r`, so `pip` compiles it. Install a C compiler, the Python headers, and the `crypt` headers first:

```bash
sudo apt-get install -y gcc python3-dev libcrypt-dev
```

```bash
mkdir -p ~/deployarr-lab
```

```bash
python3 -m venv ~/deployarr-lab/venv
```

```bash
~/deployarr-lab/venv/bin/pip install virt-firmware==26.10
```

```bash
~/deployarr-lab/venv/bin/virt-fw-vars --input /usr/share/OVMF/OVMF_VARS_4M.fd --output ~/deployarr-lab/OVMF_VARS_4M.win23.fd --enroll-microsoft --microsoft-db win23 --sb
```

Check the store:

```bash
~/deployarr-lab/venv/bin/virt-fw-vars --input ~/deployarr-lab/OVMF_VARS_4M.win23.fd --print --verbose | grep 'subject CN='
```

It prints four certificates: `Microsoft Corporation KEK CA 2011`, `Microsoft Corporation KEK 2K CA 2023`, `Windows OEM Devices PK`, and `Windows UEFI CA 2023`. The last one is the only `db` entry.

## 4. Start the lab network

```bash
sudo tools/lab/network.sh up
```

The script creates the bridge `br-lab` with the address `10.41.0.1/24`, and one tap device for each VM. It starts a dnsmasq that hands out `10.41.0.100` to `10.41.0.199` and does nothing else. It has no DNS and no PXE. It gives each VM `10.41.0.1` as its gateway. It hands out no DNS server unless the uplink is on.

When the uplink is off, the script adds the nftables table `ip deployarr_lab_isolate` before it creates the bridge. Its rules drop every IPv4 packet that the host forwards between `br-lab` and another interface, whatever `net.ipv4.ip_forward` says. So no IPv4 connection from outside the lab host reaches a VM. The VMs reach no IPv4 address past the host. Adding the table changes no `sysctl` setting. The script replaces the table in one transaction, so a second `up` adds no duplicate rule. While the uplink is on, the uplink's table takes the place of this one.

The table accepts a packet that comes in and goes out through `br-lab`. So DHCP and other traffic between the ports of `br-lab` pass the table. The same holds when `br_netfilter` hands bridged traffic to the host's firewall. Another firewall on the host can still drop the bridged traffic, as [Troubleshooting](troubleshooting.md#troubleshooting) says. A packet that the host routes from `br-lab` back into `br-lab` passes too. It stays in the lab. The host's own connections to the VMs pass, because the host does not forward them.

The table matches IPv4 only. The script gives the VMs no IPv6 address. Its dnsmasq serves no DHCPv6 and sends no router advertisements. So a VM has only its link-local IPv6 address, unless another program on the host sends router advertisements on `br-lab` or someone sets an address by hand. An IPv6 router must not forward a packet with a link-local source or destination address to another link, as [RFC 4291, section 2.5.6](https://www.rfc-editor.org/rfc/rfc4291#section-2.5.6) says.

dnsmasq runs in its own network namespace, `deployarr-lab-dhcp`. A veth pair joins the namespace to `br-lab`. Its end on the bridge is `veth-lab-dhcp`, and its end in the namespace is `dhcp0`, with the address `10.41.0.2`. So dnsmasq holds UDP port 67 only in that namespace, and any program on the lab host, such as the PXE prototype or deployarr, can bind port 67 on `br-lab`. [DHCP](../architecture/pxe.md#dhcp) says why deployarr needs that.

The last lines show `dnsmasq is running in namespace deployarr-lab-dhcp`, `dnsmasq options: option:router,10.41.0.1`, `0.0.0.0%dhcp0:67`, and a line that starts with `The uplink is off`. A line that starts with `The host forwards no IPv4` follows, and then the rules of `ip deployarr_lab_isolate`, without their packet and byte counts. dnsmasq writes its log to `/run/deployarr-lab/dnsmasq.log` and its leases to `/run/deployarr-lab/dnsmasq.leases`. Only root can read the log:

```bash
sudo tail /run/deployarr-lab/dnsmasq.log
```

Any user can read the leases:

```bash
cat /run/deployarr-lab/dnsmasq.leases
```

The kernel gives each new link a random MAC address. udev then replaces it, by the host's `MACAddressPolicy=` setting in [`systemd.link(5)`](https://www.freedesktop.org/software/systemd/man/latest/systemd.link.html#MACAddressPolicy=). On Ubuntu 26.04, `/usr/lib/systemd/network/99-default.link` sets it to `persistent`. Before `up` raises `br-lab`, a tap device, or `veth-lab-dhcp`, it waits up to 10 seconds until udev has finished with that link. So the MAC addresses and the link-local IPv6 address of `br-lab` that `up` prints match a later `status`. Under `persistent`, they also stay the same from one `up` to the next. If udev does not finish, `up` prints a warning that starts with `udev did not finish` and goes on. In a network that an older `up` built, `br-lab` or `veth-lab-dhcp` can keep a link-local address that does not come from its MAC address. Run `down` and then `up` once to replace it.

The network does not survive a reboot. Run the command again after each reboot. Running it again also moves a dnsmasq that an earlier version of the script started on the lab host into the namespace. To remove the network, run `sudo tools/lab/network.sh down`. It removes the namespace and the veth pair too, and then the table `ip deployarr_lab_isolate`. If the uplink is on, `down` also turns it off.

These commands act on the default lab network. `up` refuses to create it when the host has no room for one more lab VM, or while another lab network holds the host for a timing run. It then changes nothing, and its message says why, with the numbers for a host without room. If a command fails during `up` of a lab network that did not run before, the script names the command and removes what that `up` built. [Run several lab networks](networks.md#run-several-lab-networks) gives the limit, the hold, and how to start other lab networks.

## 5. Check the lab

```bash
sudo tools/lab/check.sh
```

The check takes about a minute. It starts a packet capture and the [PXE prototype](../../tools/pxe-prototype/README.md), and boots the six VMs to their network boot with no screen. Each VM gets the memory and cores that `WINPE_MEM_MIB` and `WINPE_CORES` in `lab.conf` set, 1024 MiB and 1 core. The prototype serves a 1 KB unsigned test program in place of the Windows boot program. The check then prints one line for each test:

- The host's CPU has the eight processor features that the [Test lab](../roadmap.md#test-lab) section lists. The check reads the `flags` line of each processor in `/proc/cpuinfo`, and a feature counts only when every line lists it. A `FAIL` line names each missing feature and its flag. The VM tests run either way.
- Each package that [step 1](#1-install-the-packages) installs is installed. The check asks `dpkg-query` for each package in `tools/lab/packages.txt`, and only the status `installed` counts. `versions.txt` says `missing` for a package that is not installed, and a `FAIL` line names each one. The other tests run either way.
- Each VM's PXE DISCOVER carries option 93 and option 97 with the VM's UUID.
- Each VM gets an address from dnsmasq.
- The PXE prototype answers each VM on port 4011.
- Each UEFI VM refuses the unsigned program with `Access Denied`, so Secure Boot is on.

When every test passes, the check prints `RESULT PASS`, and then one last line that names the zip. The check writes a folder and a zip named `lab-check-<time>` in `~/deployarr-lab/checks`, or in the folder that `LAB_CHECK_OUT` names. The zip holds the capture, a `tshark -V` decode of the DHCP packets, the `.log` files, `prototype.out` with the PXE prototype's standard output and error, `dhcp-fields.tsv`, `vms.tsv` with the name, MAC address, SMBIOS UUID, and option 93 value of each VM that the check boots, `summary.txt`, `cpu-flags.txt` with the host's `flags` lines, `versions.txt` with the version of each component and of each step 1 package, and `network.txt` with what `sudo tools/lab/network.sh status` prints before the VMs boot. `dhcp-fields.tsv` is a tab-separated table read from the capture, with one row per DHCP packet. Its columns are the client MAC address, the DHCP message type, the client system architecture (option 93), the client UUID (option 97), and the `yiaddr` field, and each holds the field's first occurrence in the packet. The check reads it for the DHCP tests. `summary.txt` holds the lines the check prints, one `PASS` or `FAIL` line per test and the `RESULT` line. The capture filter drops TFTP data, so the zip holds no file contents. The folder and any zip belong to you, also when the check fails. A check that stops early, such as when `dumpcap` or the PXE prototype fails to start, writes the folder and no zip.

To write the evidence to another folder, such as a ticket's run folder, give its absolute path in `LAB_CHECK_OUT` after `sudo env`:

```bash
sudo env LAB_CHECK_OUT=$HOME/deployarr-lab/runs/<ticket>/check tools/lab/check.sh bios
```

The check creates the folder when it is missing, and its last line names the zip there. Unset or empty, `LAB_CHECK_OUT` leaves the evidence in `~/deployarr-lab/checks`. A relative path stops the check with `LAB_CHECK_OUT must be an absolute path, not '<value>'.` and exit code 2, before it starts anything. The check gives you the evidence folder, the zip, and each folder it creates for them, and changes the owner of nothing else. A check that is killed, or cut off by a host crash, leaves its evidence folder and the folders it created owned by root, and a later check does not give them back. Give them back yourself with `sudo chown -R "$USER:$(id -gn)" <folder>`, where `<folder>` is the folder that `LAB_CHECK_OUT` named or `~/deployarr-lab/checks`.

To check some of the VMs only, name them, such as `sudo tools/lab/check.sh bios`. Without names, the check boots all six. The check then tests only the VMs it boots. A name other than `uefi`, `uefi2023`, `bios`, `uefi2`, `uefi3`, or `bios2`, or a name given twice, prints the usage and stops. The check needs `OVMF_VARS_4M.win23.fd` from [step 3](#3-create-the-secure-boot-keys-for-the-2023-vm) in `LAB_DIR`, `~/deployarr-lab` by default, only when it boots `uefi2023`. Without the file, such a check stops with `Missing <LAB_DIR>/OVMF_VARS_4M.win23.fd. docs/lab/setup.md says how to create it.` before it starts anything, and writes no folder. When the file exists, `versions.txt` holds its SHA-256, also when the check does not boot `uefi2023`.

To check the VMs at another size, give `LAB_MEM_MIB` and `LAB_CORES` after `sudo env`:

```bash
sudo env LAB_MEM_MIB=4096 LAB_CORES=2 tools/lab/check.sh uefi
```

The check prints the size on its `Booting` line, and each `qemu-<vm>.log` in the evidence folder holds the size lines of [Memory and cores of a VM](vm-options.md#memory-and-cores-of-a-vm). A value out of range stops the check before it starts anything.

The check does not pass `LAB_BALLOON`, `LAB_DISK_FIRST`, or `LAB_BOOT_ISO` to its VMs, so each VM runs without a balloon device or a CD drive and boots from the network first, whatever your shell sets. [VM options](vm-options.md) says what the three variables do.

The check refuses to start when the host has no room for the VMs it boots, or while another lab network holds the host for a timing run. It then starts no VM and writes no folder. [Run several lab networks](networks.md#run-several-lab-networks) says how to check another lab network.

`network.txt` shows whether the uplink was on, the value of `net.ipv4.ip_forward`, and the DHCP options of the running dnsmasq. With the uplink off, a line that starts with `The host forwards no IPv4` follows, and then the rules of `ip deployarr_lab_isolate`, as in [step 4](#4-start-the-lab-network). If that table is missing, one line says so in their place and names the full path of `network.sh`. With the uplink on, the uplink's rules follow, with their counters and the name of the host's interface to its default route. The file also holds the IPv4 and link-local IPv6 addresses of `br-lab`, the MAC addresses of the tap devices and of `veth-lab-dhcp`, and the process ID of dnsmasq. If `status` fails, the check prints a warning, keeps what `status` printed, and goes on. The result does not change.

## 6. Get the Windows files

[Get the Windows files](windows-files.md) gives this step, on its own page. The check in step 5 does not need it. The PXE experiments, the M1 and M2 checks, and the M3 check do.

## 7. Report the result

Comment on the issue that the lab run is for, with:

- the `~/deployarr-lab/checks/lab-check-<time>.zip` from step 5
- the contents of `~/deployarr-lab/tftp/manifest.txt` from step 6
- the host's CPU, and anything you did that the lab guide does not say

Never attach the Windows files or a capture that holds file data.

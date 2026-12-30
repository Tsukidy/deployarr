# Set up the PXE lab

This page builds the lab that every lab run and PXE experiment uses, and says how to run the M1 and M2 checks in it. It is a how-to for the lab host. The [Test lab](roadmap.md#test-lab) section of the roadmap says what the lab must provide. Every step is safe to run again.

The lab has six VMs on an isolated bridge:

| VM | Firmware | Secure Boot keys | MAC address | SMBIOS UUID | Baseboard serial |
| --- | --- | --- | --- | --- | --- |
| `uefi` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys | `52:54:00:41:00:11` | `4c414200-0000-4000-8000-000000000011` | `DEPLOYARR-LAB-UEFI` |
| `uefi2023` | OVMF, Secure Boot on, TPM 2.0 | Only the Windows UEFI CA 2023 in `db` | `52:54:00:41:00:12` | `4c414200-0000-4000-8000-000000000012` | `DEPLOYARR-LAB-UEFI2023` |
| `bios` | SeaBIOS with QEMU's iPXE ROM | None | `52:54:00:41:00:21` | `4c414200-0000-4000-8000-000000000021` | `DEPLOYARR-LAB-BIOS` |
| `uefi2` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys, as `uefi` | `52:54:00:41:00:13` | `4c414200-0000-4000-8000-000000000013` | `DEPLOYARR-LAB-UEFI2` |
| `uefi3` | OVMF, Secure Boot on, TPM 2.0 | Microsoft's 2011 and 2023 keys, as `uefi` | `52:54:00:41:00:14` | `4c414200-0000-4000-8000-000000000014` | `DEPLOYARR-LAB-UEFI3` |
| `bios2` | SeaBIOS with QEMU's iPXE ROM, as `bios` | None | `52:54:00:41:00:22` | `4c414200-0000-4000-8000-000000000022` | `DEPLOYARR-LAB-BIOS2` |

Six is the number of VMs that fit on the lab host at once when each one only boots WinPE. [The limit on lab VMs](#the-limit-on-lab-vms) gives the numbers.

`vm.sh` starts each VM with 4096 MiB of memory and 2 cores, the size of a VM that finishes a deployment. [Memory and cores of a VM](#memory-and-cores-of-a-vm) says how to start one with less.

The scripts in [`tools/lab/`](../tools/lab/) hold these settings in `lab.conf`. The table gives the values of the default lab network. The lab host can run more lab networks beside it, each with its own VMs. [Run several lab networks](#run-several-lab-networks) gives their values.

The lab host has a full GitHub login, so the cloud session limits in [GitHub from a cloud session](../CLAUDE.md#github-from-a-cloud-session), such as `gh` for search only, do not apply to its session. [Tools](agents/issue-tracker.md#tools) gives the `gh` form of each issue operation, and the rules in [`AGENTS.md`](../AGENTS.md) still apply, such as draft pull requests, claims, no commits to `main`, and no deleted branches.

## What you need

- An x86-64 PC or server with hardware virtualization (Intel VT-x or AMD-V) turned on in its firmware settings.
- A CPU with every processor feature that the [Test lab](roadmap.md#test-lab) section lists, such as SSE4.2 and PrefetchW. The VMs use the host's CPU model, and Windows 11 needs these features. The check in step 5 tests them.
- 16 GB of memory and 100 GB of free disk. The check runs the six VMs at once. Each one only network-boots, so it gets the size that `WINPE_MEM_MIB=1024` and `WINPE_CORES=1` in `lab.conf` set. A VM that finishes a deployment takes 4096 MiB and 2 cores.
- For the full check, 6 logical CPUs, as `nproc` counts them, and 8192 MiB of `MemTotal` in `/proc/meminfo`. That is 6 VMs of 1024 MiB and 1 core each, plus 2048 MiB for the host. [The limit on lab VMs](#the-limit-on-lab-vms) gives the rule. A smaller host can check fewer VMs at a time, such as with `sudo tools/lab/check.sh uefi`.
- Ubuntu 26.04 LTS, desktop or server. The steps ran on Ubuntu 26.04.1 LTS, and the scripts use its package versions and file paths. Nobody has run this version of the page on Ubuntu 24.04.
- An account that can run `sudo`.
- About 10 GB of downloads for the PXE experiments, of which the Windows 11 ISO is 9 GB. The [Windows 10 and Windows Server images](#the-windows-10-and-windows-server-images) that the M3 check deploys add more, such as 6 GB for the Windows Server ISO. The [virtio drivers](#the-virtio-drivers) add a 0.9 GB ISO.

By default the lab bridge has no uplink. The VMs reach only the host, and nothing on your network reaches the VMs. This stays true for IPv4 when the host forwards IPv4 for another reason. `up` adds rules that stop the host from forwarding IPv4 between the bridge and another interface. [Step 4](#4-start-the-lab-network) describes them. Only the [M7 check](roadmap.md#m7-applications) of the `InstallUpdates` step turns on the uplink. [Turn on the uplink](#turn-on-the-uplink) says how.

## 1. Install the packages

```bash
sudo apt-get update
```

```bash
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y qemu-system-x86 qemu-utils ovmf swtpm swtpm-tools dnsmasq-base nftables ipxe-qemu seabios tshark wimtools 7zip osslsigncode python3-venv git xorriso
```

[Check the lab](#5-check-the-lab) tests that each of these packages is installed. `tools/lab/packages.txt` lists them for the check. A unit test in `tools/lab/test_check_summary.py` fails when that file and this command list different packages, so a change to the command changes the file too.

The list has `dnsmasq-base` and not `dnsmasq`. The `dnsmasq` package adds a system service that holds UDP port 67 on every interface.

`xorriso` makes the ISO that carries the agent to the M1 VM, as [Put the agent and its task sequence on the M1 VM](#put-the-agent-and-its-task-sequence-on-the-m1-vm) says.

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

The table accepts a packet that comes in and goes out through `br-lab`. So DHCP and other traffic between the ports of `br-lab` pass the table. The same holds when `br_netfilter` hands bridged traffic to the host's firewall. Another firewall on the host can still drop the bridged traffic, as [Troubleshooting](#troubleshooting) says. A packet that the host routes from `br-lab` back into `br-lab` passes too. It stays in the lab. The host's own connections to the VMs pass, because the host does not forward them.

The table matches IPv4 only. The script gives the VMs no IPv6 address. Its dnsmasq serves no DHCPv6 and sends no router advertisements. So a VM has only its link-local IPv6 address, unless another program on the host sends router advertisements on `br-lab` or someone sets an address by hand. An IPv6 router must not forward a packet with a link-local source or destination address to another link, as [RFC 4291, section 2.5.6](https://www.rfc-editor.org/rfc/rfc4291#section-2.5.6) says.

dnsmasq runs in its own network namespace, `deployarr-lab-dhcp`. A veth pair joins the namespace to `br-lab`. Its end on the bridge is `veth-lab-dhcp`, and its end in the namespace is `dhcp0`, with the address `10.41.0.2`. So dnsmasq holds UDP port 67 only in that namespace, and any program on the lab host, such as the PXE prototype or deployarr, can bind port 67 on `br-lab`. [DHCP](architecture/pxe.md#dhcp) says why deployarr needs that.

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

These commands act on the default lab network. `up` refuses to create it when the host has no room for one more lab VM, or while another lab network holds the host for a timing run. It then changes nothing, and its message says why, with the numbers for a host without room. If a command fails during `up` of a lab network that did not run before, the script names the command and removes what that `up` built. [Run several lab networks](#run-several-lab-networks) gives the limit, the hold, and how to start other lab networks.

### Run the DHCP server on the lab host

`LAB_HOST_DHCP=1` runs dnsmasq in the lab host's own network stack, bound only to `br-lab`, and makes it send option 60 `PXEClient`. Only the port 67 run of the [M4 check](roadmap.md#m4-pxe) uses this mode. That run tests deployarr with the setting that skips port 67, beside a DHCP server on the same host ([DHCP](architecture/pxe.md#dhcp)). Run every other check and experiment without it.

```bash
sudo env LAB_HOST_DHCP=1 tools/lab/network.sh up
```

The variable goes after `sudo env`, because `sudo` resets the environment. An empty value counts as `0`. `up` stops before it changes anything in these cases:

- The value is not `0`, `1`, or empty.
- `LAB_NET` picks another lab network. The mode works only on the default one.
- `LAB_UPLINK=1` is set too. No run needs both.

`up` builds the same network as without the variable, with the namespace and its veth pair, but dnsmasq does not run in the namespace. It hands out the same addresses, and its own address is `10.41.0.1`. `up` and `sudo tools/lab/network.sh status` then show these lines in place of the ones above:

- `dnsmasq is running in the lab host's network stack on br-lab at 10.41.0.1`
- `dnsmasq options: option:router,10.41.0.1 60,PXEClient`
- `0.0.0.0%br-lab:67`

In this mode, dnsmasq holds UDP port 67 on `br-lab`:

- `check.sh` stops with a message that starts `dnsmasq holds UDP 67 on br-lab in the lab host's network stack`. `experiment.sh` reports the lab network as busy.
- A program that binds port 67 without `SO_REUSEADDR` fails with `Address already in use`. When such a program holds the port first, `up` fails with `dnsmasq: failed to bind DHCP server socket: Address already in use`.
- A program that sets `SO_REUSEADDR` binds port 67 with no error, and shares it with dnsmasq. The PXE prototype does that, and so does deployarr on Linux. A run in this mode then no longer tests a server that skips port 67. So start deployarr with the setting that skips port 67, and the prototype with `--dhcp-ports 4011`. Then check that `sudo ss -ulpn 'sport = :67'` lists only dnsmasq.

To move dnsmasq back into its namespace, run `up` without the variable:

```bash
sudo tools/lab/network.sh up
```

`down` removes the network in either mode.

## 5. Check the lab

```bash
sudo tools/lab/check.sh
```

The check takes about a minute. It starts a packet capture and the [PXE prototype](../tools/pxe-prototype/README.md), and boots the six VMs to their network boot with no screen. Each VM gets the memory and cores that `WINPE_MEM_MIB` and `WINPE_CORES` in `lab.conf` set, 1024 MiB and 1 core. The prototype serves a 1 KB unsigned test program in place of the Windows boot program. The check then prints one line for each test:

- The host's CPU has the eight processor features that the [Test lab](roadmap.md#test-lab) section lists. The check reads the `flags` line of each processor in `/proc/cpuinfo`, and a feature counts only when every line lists it. A `FAIL` line names each missing feature and its flag. The VM tests run either way.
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

To check some of the VMs only, name them, such as `sudo tools/lab/check.sh bios`. Without names, the check boots all six. The check then tests only the VMs it boots. A name other than `uefi`, `uefi2023`, `bios`, `uefi2`, `uefi3`, or `bios2`, or a name given twice, prints the usage and stops. The check needs `OVMF_VARS_4M.win23.fd` from [step 3](#3-create-the-secure-boot-keys-for-the-2023-vm) in `LAB_DIR`, `~/deployarr-lab` by default, only when it boots `uefi2023`. Without the file, such a check stops with `Missing <LAB_DIR>/OVMF_VARS_4M.win23.fd. docs/lab-setup.md says how to create it.` before it starts anything, and writes no folder. When the file exists, `versions.txt` holds its SHA-256, also when the check does not boot `uefi2023`.

To check the VMs at another size, give `LAB_MEM_MIB` and `LAB_CORES` after `sudo env`:

```bash
sudo env LAB_MEM_MIB=4096 LAB_CORES=2 tools/lab/check.sh uefi
```

The check prints the size on its `Booting` line, and each `qemu-<vm>.log` in the evidence folder holds the size lines of [Memory and cores of a VM](#memory-and-cores-of-a-vm). A value out of range stops the check before it starts anything.

The check does not pass `LAB_BALLOON`, `LAB_DISK_FIRST`, or `LAB_BOOT_ISO` to its VMs, so each VM runs without a balloon device or a CD drive and boots from the network first, whatever your shell sets. [Run an experiment](#run-an-experiment) says what the three variables do.

The check refuses to start when the host has no room for the VMs it boots, or while another lab network holds the host for a timing run. It then starts no VM and writes no folder. [Run several lab networks](#run-several-lab-networks) says how to check another lab network.

`network.txt` shows whether the uplink was on, the value of `net.ipv4.ip_forward`, and the DHCP options of the running dnsmasq. With the uplink off, a line that starts with `The host forwards no IPv4` follows, and then the rules of `ip deployarr_lab_isolate`, as in [step 4](#4-start-the-lab-network). If that table is missing, one line says so in their place and names the full path of `network.sh`. With the uplink on, the uplink's rules follow, with their counters and the name of the host's interface to its default route. The file also holds the IPv4 and link-local IPv6 addresses of `br-lab`, the MAC addresses of the tap devices and of `veth-lab-dhcp`, and the process ID of dnsmasq. If `status` fails, the check prints a warning, keeps what `status` printed, and goes on. The result does not change.

## 6. Get the Windows files

The experiments serve Microsoft's boot programs and WinPE, and the repository never holds them.

1. Download the Windows 11 ISO from Microsoft's [download page](https://www.microsoft.com/software-download/windows11). A person opens the page in a browser. Choose Windows 11 (multi-edition ISO for x64 devices), then English, not English International, then 64-bit Download. Either let the browser download the ISO, or copy the download link for the lab host to fetch. The PXE experiments use only the ISO's `sources\boot.wim`, which holds WinPE and the boot programs, and its `boot\boot.sdi`.

	An agent on the lab host does not try to get the ISO or its download link from Microsoft's page itself. Claude Code's auto mode blocks that as bot-check circumvention (#198). The agent fetches only a link that a person gives it.

2. Check the ISO. Its SHA-256 must match the English 64-bit line under Verify your download on the same page:

	```bash
	sha256sum ~/Downloads/<Windows ISO>.iso
	```

	Run this check before you build the TFTP folders in item 4. When an agent works on the lab host, the agent runs the check. The agent does not read the expected value from Microsoft's page. The person who gets the ISO copies the English 64-bit line and gives it to the agent. For the known ISO, `Windows11_Client_x64_en-us_26300_9457.iso`, the agent can compare against the SHA-256 in the table later in this step instead.

3. Download the BCD stores. In GitHub, open Actions, then the BCD workflow, and choose Run workflow on `main`. When the run finishes, download its `bcd-stores` artifact. The run from the pull request that added the stores also has one, until 2027-02-10: [run 43169481137](https://github.com/Tsukidy/deployarr/actions/runs/43169481137).
4. Build the TFTP folders. Use the paths of your two downloads:

	```bash
	tools/lab/media.sh ~/Downloads/<Windows ISO>.iso ~/Downloads/bcd-stores.zip
	```

The script exports index 1 of `sources\boot.wim`, which is WinPE, as a single-image `boot.wim`. It copies the boot programs from that image, `boot\boot.sdi` from the ISO, and the BCD stores from the zip. It writes two folders and a manifest:

| Folder | Boot managers | For |
| --- | --- | --- |
| `~/deployarr-lab/tftp/2011` | `bootmgfw.efi` and `wdsmgfw.efi`, signed by the Microsoft Windows Production PCA 2011 | #27 to #31 |
| `~/deployarr-lab/tftp/2023` | `bootmgfw_EX.efi` and `wdsmgfw_EX.efi`, renamed, signed by the Windows UEFI CA 2023 | #32 |

The last lines show the CA that issued each boot manager's signing certificate. The `_EX` copies come from `\Windows\Boot\EFI_EX` and `\Windows\Boot\PXE_EX` in the image. Their signers were first read with `osslsigncode` in the `winpe.wim` of the ADK WinPE add-on 10.1.26100.9457. The script says so if an ISO's `boot.wim` has no `_EX` copies.

A later download can have a different build and hash. The lab uses this ISO:

| Item | Value |
| --- | --- |
| File | `Windows11_Client_x64_en-us_26300_9457.iso`, 9,047,330,816 bytes |
| SHA-256 | `bd4307df32bc8af33b39ccecb1174aeb345386630f89a2b86c7a4e36b55ea650` |
| `sources\install.wim` | Build 26300.9457, 11 editions. Index 1 is Windows 11 Home and index 6 is Windows 11 Pro. |
| `sources\boot.wim` index 1 | Microsoft Windows PE (amd64), build 26100.9457. It has the `_EX` boot managers, and their signers match the table above. |

`media.sh` prints the WinPE name and build number. `manifest.txt` records the full WinPE build and the ISO's SHA-256.

Both folders have the same layout:

| Path | Holds |
| --- | --- |
| `boot/x64/bootmgfw.efi`, `wdsmgfw.efi`, `wdsnbp.com`, `pxeboot.n12`, `pxeboot.com`, `bootmgr.exe`, `abortpxe.com` | The boot programs |
| `boot/x64/boot.wim`, `boot/boot.sdi`, `boot/fonts/` | The paths that the BCD stores name |
| `boot/uefi.bcd`, `boot/bios.bcd` | The default stores, which the prototype serves unless told otherwise |
| `boot/uefi-nopath.bcd`, `boot/bios-nopath.bcd` | The stores with no loader `path`, for #29 |
| `boot/uefi-maxtftp.bcd`, `boot/bios-maxtftp.bcd` | The stores with a TFTP block size of 32768 and a window size of 32, for #30 |

### The Windows 10 and Windows Server images

The [M3 check](roadmap.md#m3-bare-metal-deployment-from-boot-media) also deploys a Windows 10 image and a Windows Server image. [Test lab](roadmap.md#test-lab) names them. The PXE experiments do not use them. As with the Windows 11 ISO, an agent on the lab host fetches only a link that a person gives it, and the repository never holds the images.

1. Download the Windows 10 ISO from Microsoft's [Windows 10 download page](https://www.microsoft.com/software-download/windows10ISO). A person opens the page in a browser. Choose Windows 10 (multi-edition ISO), then English, not English International, then the 64-bit download. Either let the browser download the ISO, or copy the download link for the lab host to fetch.
2. Check the Windows 10 ISO. Its SHA-256 must match the English 64-bit line under Verify your download on the same page:

	```bash
	sha256sum ~/Downloads/<Windows 10 ISO>.iso
	```

	The agent does not read the expected value from Microsoft's page. The person who gets the ISO copies the English 64-bit line and gives it to the agent.

3. Download the Windows Server 2025 evaluation ISO from Microsoft's [Evaluation Center](https://www.microsoft.com/en-us/evalcenter/download-windows-server-2025). A person opens the page in a browser. The page says "Register, then download and install." Choose the ISO download in English, 64-bit edition. Either let the browser download the ISO, or copy the download link for the lab host to fetch.
4. Check the Windows Server ISO. The Evaluation Center page gives no hash (checked on 2026-12-09), so compare its SHA-256 with the table below:

	```bash
	sha256sum ~/Downloads/<Windows Server ISO>.iso
	```

	A later download can have a different file name and hash. Then the table does not apply. Report the new file's name and SHA-256 with the result.

| Item | Windows 10 22H2 ISO | Windows Server 2025 ISO |
| --- | --- | --- |
| File | `Win10_22H2_English_x64v1.iso`, 6,140,975,104 bytes | `26100.1742.240906-0331.ge_release_svc_refresh_SERVER_EVAL_x64FRE_en-us.iso`, 6,014,152,704 bytes |
| SHA-256 | `a6f470ca6d331eb353b815c043e327a347f594f37ff525f17764738fe812852e` | `d0ef4502e350e3c6c53c15b1b3020d38a5ded011bf04998e950720ac8579b23d` |
| `sources\install.wim` | Build 19041, service build 2965, 11 editions. Index 1 is Windows 10 Home, with the installation type `Client` and the edition ID `Core`. Index 6 is Windows 10 Pro, with the installation type `Client` and the edition ID `Professional`. | Build 26100, service build 1742, 4 editions. Index 2 is Windows Server 2025 Standard Evaluation with Desktop Experience, with the installation type `Server` and the edition ID `ServerStandardEval`. |

The Windows 10 SHA-256 comes from a download of the file at the link that a person copied from the Windows 10 download page on 2026-12-23, as step 1 says. It matched the English 64-bit line under Verify your download, which the same person copied that day. The link is signed and expires, so this page does not record it. The Windows 10 `install.wim` values come from the script in [Windows images](../tools/re/README.md#windows-images), run with `--iso` on that link the same day. The XML gives build 19041 for Windows 10 22H2, as [Supported Windows releases](architecture/supported-windows-releases.md#supported-windows-releases) explains.

The Windows Server SHA-256 comes from a download of the file that `https://go.microsoft.com/fwlink/?linkid=2293312` resolved to on 2026-12-09. The `install.wim` values come from the script in [Windows images](../tools/re/README.md#windows-images), run the same day.

### The virtio drivers

The lab VMs have virtio disk and network devices. [Test lab](roadmap.md#test-lab) says where their drivers come from. Until the [M6 check](roadmap.md#m6-drivers), the M1 to M5 runs take them from the lab driver folder that the [M3 check](roadmap.md#m3-bare-metal-deployment-from-boot-media) names. This step fills that folder. It also fills a folder of its own with the `Balloon` packages, for the virtio balloon device that `LAB_BALLOON=1` gives a UEFI VM ([Run an experiment](#run-an-experiment)). Only the M6 check uses them. The PXE experiments use neither folder.

The drivers come from the virtio-win project. Its [README](https://github.com/virtio-win/virtio-win-pkg-scripts/blob/master/README.md) links a stable ISO and says "The `stable` builds of virtio-win roughly correlate to what was shipped with the most recent Red Hat Enterprise Linux release." On 2026-12-10, the README's stable ISO link redirected to version 0.1.302, which the lab uses.

1. Download the ISO of that version from the project's archive:

	```bash
	curl -L -o ~/Downloads/virtio-win-0.1.302.iso https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/virtio-win-0.1.302.iso
	```

2. Check the ISO. The project publishes no hash for it. The `CHECKSUM` file in the same folder lists MD5 sums of the RPM files only (checked on 2026-12-10). So compare its SHA-256 with the table below:

	```bash
	sha256sum ~/Downloads/virtio-win-0.1.302.iso
	```

3. Copy the driver packages that the lab needs into the lab driver folder:

	```bash
	mkdir -p ~/deployarr-lab/drivers
	7z x -y -o"$HOME/deployarr-lab/drivers" ~/Downloads/virtio-win-0.1.302.iso 'viostor/w10/amd64/*' 'viostor/w11/amd64/*' 'viostor/2k25/amd64/*' 'NetKVM/w11/amd64/*' 'NetKVM/2k25/amd64/*' 'fwcfg/w11/amd64/*'
	```

	The [M6 check](roadmap.md#m6-drivers) also needs the `Balloon` packages. Copy them into a folder of their own, so the lab driver folder keeps its contents and the M1 to M5 runs do not inject them:

	```bash
	mkdir -p ~/deployarr-lab/balloon
	7z x -y -o"$HOME/deployarr-lab/balloon" ~/Downloads/virtio-win-0.1.302.iso 'Balloon/w10/amd64/*' 'Balloon/w11/amd64/*' 'Balloon/2k25/amd64/*'
	```

4. List the certificates in each virtio-win package's catalog. For each catalog, the first `subject=` line ends in `CN=Microsoft Windows Hardware Compatibility Publisher`, and the second in `CN=Microsoft Windows Third Party Component CA 2014`, as OpenSSL 3.5.5 on the lab host prints them. OpenSSL 3.0.13 puts a space on each side of each `=`, as in `CN = Microsoft Windows Hardware Compatibility Publisher`. The command does not verify the signature. The SHA-256 in item 2 checks the files:

	```bash
	for cat in ~/deployarr-lab/drivers/{viostor,NetKVM,fwcfg}/*/amd64/*.cat ~/deployarr-lab/balloon/Balloon/*/amd64/*.cat; do echo "$cat"; openssl pkcs7 -inform DER -in "$cat" -print_certs -noout | grep subject=; done
	```

A later version can have a different hash. Then the table does not apply. Report the new file's name and SHA-256 with the result.

| Item | Value |
| --- | --- |
| File | `virtio-win-0.1.302.iso`, 877,373,440 bytes |
| SHA-256 | `303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d` |
| Driver version | Each INF below has `DriverVer = 07/22/2026,100.103.104.30200`. |

| Folder | INF class | Device | For |
| --- | --- | --- | --- |
| `viostor/w11/amd64` | SCSIAdapter | virtio disk | WinPE and Windows 11 |
| `viostor/w10/amd64` | SCSIAdapter | virtio disk | Windows 10 22H2 |
| `viostor/2k25/amd64` | SCSIAdapter | virtio disk | Windows Server 2025 |
| `NetKVM/w11/amd64` | Net | virtio-net | WinPE and Windows 11 on the UEFI VMs |
| `NetKVM/2k25/amd64` | Net | virtio-net | Windows Server 2025 on the UEFI VMs |
| `fwcfg/w11/amd64` | System | QEMU's `fw_cfg` device, `ACPI\QEMU0002` | Windows 11 |
| `Balloon/w11/amd64` | System | virtio balloon | Windows 11 on the UEFI VMs |
| `Balloon/w10/amd64` | System | virtio balloon | Windows 10 22H2 |
| `Balloon/2k25/amd64` | System | virtio balloon | Windows Server 2025 on the UEFI VMs |

The For column follows the folder names. For WinPE, the column is measured for WinPE 10.0.26100, where `drvload` loaded the `viostor` and `NetKVM` `w11` packages ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#result)). Microsoft's [Windows 11 release information](https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information) lists "Version 24H2 (OS build 26100)" (checked on 2026-12-10). The `w11` and `2k25` INFs list their devices under `NTamd64.10.0...16299`, so they apply from build 16299 on. The `w10` INF lists them under `NTamd64.10.0`. The INF values and the certificates were read from the files above on 2026-12-10, and those of `fwcfg/w11/amd64` and the `Balloon` folders on 2026-12-23. In 0.1.302, the `w11` and `2k25` folders of each driver hold byte-identical `.inf`, `.sys`, and `.cat` files ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#versions)). The `fwcfg/w11/amd64` row names only Windows 11, because the lab run of #807 tested it only there. Its class is System, which is outside the default WinPE driver set of [Injection and verification](architecture/drivers.md#injection-and-verification), item 1. The `Balloon` folders are in `~/deployarr-lab/balloon`, and the other folders in the lab driver folder. `Balloon/w11/amd64` and `Balloon/2k25/amd64` hold byte-identical files too. Each `Balloon` INF lists the device as `PCI\VEN_1AF4&DEV_1002&SUBSYS_00051AF4&REV_00` and `PCI\VEN_1AF4&DEV_1045&SUBSYS_11001AF4&REV_01`, and installs only `balloon.sys`. Each `Balloon` folder also holds `blnsvr.exe`, which the INF does not install. The lab runs Windows 10 22H2 only on the `bios` VM ([M3](roadmap.md#m3-bare-metal-deployment-from-boot-media)), and `LAB_BALLOON=1` refuses that VM, so no lab run uses `Balloon/w10/amd64` yet.

The README says "Windows 10+ drivers are signed with Microsoft attestation signature" and not with Microsoft's WHQL signature. Microsoft's [Driver signing offerings](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings#attestation-signed-drivers-for-testing-scenarios) says "Attestation signing only works on Windows 10 Desktop and later versions of Windows" (checked on 2026-12-10). The same page's [Windows Server signed drivers](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings#windows-server-signed-drivers) section says "Windows Server 2016 and greater only loads dashboard signed drivers that successfully pass the HLK tests" (checked on 2026-12-10). These statements are why the lab tested the packages in WinPE and in Windows Server 2025. The [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md) loaded `viostor/w11/amd64` in Windows Setup, with Secure Boot on (inferred from a read in the installed Windows, with the same firmware and keys). It installed `NetKVM/w11/amd64` in Windows 11 26300.9457, with Secure Boot on. The [lab run of #807](research/windows-11-26300.9457-virtio-win-0.1.302-fwcfg.md) installed `fwcfg/w11/amd64` there in the same way, with Secure Boot on, and it cleared the `fw_cfg` device's problem code. The [lab run of #821](https://github.com/Tsukidy/deployarr/issues/821) installed `Balloon/w11/amd64` there with `pnputil /add-driver`, with Secure Boot on. The balloon device started without a restart, and its `BALLOON` service ran. The lab test of [#631](https://github.com/Tsukidy/deployarr/issues/631) ran 0.1.302 on the `uefi` VM with Secure Boot on. `drvload` in base WinPE 10.0.26100 loaded `viostor/w11/amd64` and `NetKVM/w11/amd64`. Windows Server 2025 Setup loaded `viostor/2k25/amd64` through `DriverPaths`, and `pnputil` installed `NetKVM/2k25/amd64` in the installed Server. No package was refused ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#result), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#secure-boot)). The test does not show whether the packages are attestation-signed. Setup and the installed Server score their catalogs as WHQL ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#statements-in-the-virtio-drivers)).

## 7. Report the result

Comment on the issue that the lab run is for, with:

- the `~/deployarr-lab/checks/lab-check-<time>.zip` from step 5
- the contents of `~/deployarr-lab/tftp/manifest.txt` from step 6
- the host's CPU, and anything you did that this page does not say

Never attach the Windows files or a capture that holds file data.

## Run an experiment

[Run an experiment with the harness](#run-an-experiment-with-the-harness) says how `tools/lab/experiment.sh` runs all three from a config file. The steps below run them by hand.

An experiment runs the PXE prototype, a capture, and a VM, each in its own terminal. Start them in that order. On the lab host, the `uefi` VM sent its first DHCP Discover 1.4 seconds after `vm.sh` started, so the prototype and the capture must already run.

The commands in this section use the default lab network. To run an experiment beside another one, give it a lab network of its own, as [Run several lab networks](#run-several-lab-networks) says. Its VM folders are `~/deployarr-lab/lab<n>/<vm>`, and its VNC displays are `<n>1` to `<n>6`, such as `11` to `16` for lab network 1. A run whose result is a time or a rate takes the host for itself, as [Take the host for a timing run](#take-the-host-for-a-timing-run) says.

Run the PXE prototype with one of the TFTP folders. Its [README](../tools/pxe-prototype/README.md) gives the command for each experiment. In the lab, the address is `10.41.0.1`, the interface is `br-lab`, and the root is `~/deployarr-lab/tftp/2011` or `~/deployarr-lab/tftp/2023`. For example:

```bash
sudo python3 -B tools/pxe-prototype/pxe_prototype.py --server-ip 10.41.0.1 --interface br-lab --root ~/deployarr-lab/tftp/2011 --chain two-stage --log-file two-stage.log
```

`-B` stops Python from writing a `__pycache__` folder owned by root into the checkout.

Capture on the bridge, as the experiment issues ask. The captures go in `~/deployarr-lab/captures`, outside the repository, until you check them:

```bash
mkdir -p ~/deployarr-lab/captures
```

```bash
sudo dumpcap -i br-lab -f 'udp and udp[8:2] != 3' -w - > ~/deployarr-lab/captures/<name>.pcapng
```

The filter drops TFTP DATA packets and IP fragments, so the capture holds no file bytes.

`dumpcap` writes the capture to standard output, and your shell writes the file, so the file belongs to you. `dumpcap` cannot open a file in your home folder itself. It drops root's capabilities once it opens the interface, and Ubuntu's home folders are closed to other users.

Start a VM:

```bash
tools/lab/vm.sh uefi
```

Use `uefi2023`, `bios`, `uefi2`, `uefi3`, or `bios2` for the other VMs. On a desktop, the VM opens a window. On a server, the script prints a VNC address on `127.0.0.1`. Reach it through SSH, for example with `ssh -L 5901:127.0.0.1:5901 <host>`, and a VNC viewer. The firmware's console text goes to `~/deployarr-lab/<vm>/serial.log`. Close the window or press Ctrl-C to stop the VM.

A run that collects records inside base WinPE saves them to a disk as well as to `COM1`. In run P of #631, `mode COM1:115200,n,8,1` in base WinPE 10.0.26100 on the `uefi` VM printed `Illegal device name - COM1`, although the VM has a serial port. The cause is not known, and the result rests on one run ([virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#other-winpe-findings), [virtio-win 0.1.302 under Secure Boot in WinPE and Windows Server 2025](research/virtio-win-0.1.302.md#what-changes-in-deployarr)).

The VMs use the host's CPU model, because QEMU's default model lacks processor features that Windows 11 requires (#75). The SeaBIOS VM runs with `smbios-entry-point-type=32`. On the lab's versions, its iPXE ROM sends option 97 without that property too, and also when the guest has only a 64-bit SMBIOS entry point ([iPXE option 97 in the PXE lab](research/pxe-lab/ipxe-option-97.md#result)). The property stays for the older ROM in ipxe-qemu 1.21.1+git-20220113.fbbdc3926, from Ubuntu 24.04, which sends option 97 only with a 32-bit entry point (#56). OVMF sends option 97 too ([DHCP](architecture/pxe.md#dhcp)), so no lab VM sends a PXE request without option 97, and the lab does not test the reply to such a request. The UEFI VMs use a virtio network card with no option ROM, so OVMF's own PXE client runs with Secure Boot on.

Wait a few seconds after the last packet you need. Then press Ctrl-C in the capture's terminal to stop the capture, and in the prototype's terminal to stop the prototype. To stop the capture after a set time instead, add `-a duration:<seconds>` to the `dumpcap` command before `-w`.

Ubuntu 26.04 confines `tshark` with an AppArmor profile, `/etc/apparmor.d/tshark`. The profile lets `tshark` open capture files only in temporary folders such as `/tmp`, even as root. So give `tshark` the capture on standard input with `-r -`, and let your shell open the file. On the lab host's Linux 7.0 kernel, AppArmor does not recheck a file that your shell opened. To list the packets:

```bash
tshark -r - < ~/deployarr-lab/captures/<name>.pcapng
```

Each `tshark` run still adds an `apparmor="DENIED"` line for `/proc/sys/vm/nr_hugepages` to the kernel log, and a `ptrace` line when it runs as root. They do not stop `tshark`, and no line names the capture.

An experiment commits its captures with its research page, in `docs/research/pxe-lab/captures/`. Start each capture's name with the page's name, such as `single-stage-chain-uefi.pcapng` for `single-stage-chain.md`.

Before you commit a capture, check that it holds no TFTP data and no fragments. For a capture made with the filter above, this command prints nothing:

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

To give a UEFI VM a virtio balloon device, set `LAB_BALLOON=1`:

```bash
LAB_BALLOON=1 tools/lab/vm.sh uefi
```

The script then adds `-device virtio-balloon-pci` to the QEMU command line, and it prints `LAB_BALLOON=1, so uefi runs with a virtio-balloon-pci device.` The [M6 check](roadmap.md#m6-drivers) needs the device, and the `Balloon` packages of [The virtio drivers](#the-virtio-drivers) hold its driver. The variable works for `uefi`, `uefi2023`, `uefi2`, and `uefi3`. For `bios` and `bios2`, the script stops with exit code 2 before it creates or starts anything, and it prints a line that names the VM, such as `LAB_BALLOON=1 works only for the UEFI VMs, not for bios.` The M6 check runs on a UEFI VM, because only the UEFI VMs have a virtio network device. Unset or empty, the variable changes nothing, so the M1 to M5 VMs keep their devices. Any other value stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_BALLOON must be 1 or empty, not '<value>'.` The harness unsets the variable, and the [lab check](#5-check-the-lab) does not pass it to its VMs, so their VMs get no balloon device. In the [lab run of #821](https://github.com/Tsukidy/deployarr/issues/821), Windows 11 26300.9457 on a copy of the M1 VM listed the device as `PCI\VEN_1AF4&DEV_1002&SUBSYS_00051AF4&REV_00` with the variable set, and no balloon device without it.

To start a UEFI VM without its TPM, set `LAB_NO_TPM=1`:

```bash
LAB_NO_TPM=1 tools/lab/vm.sh uefi
```

The script then starts no `swtpm` and gives QEMU no TPM device, and it prints a line that says so. It leaves the TPM state in `~/deployarr-lab/uefi/tpm` as it is, so the next start without the variable gets the same TPM back. The variable works for `uefi`, `uefi2023`, `uefi2`, and `uefi3`, and changes nothing for `bios` and `bios2`, which have no TPM. The BitLocker check of [M7](roadmap.md#m7-applications) uses it to run the sequence on a PC with no TPM.

Unset or empty, the variable keeps the TPM. Any other value, `0` included, stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_NO_TPM must be 1 or empty, not '<value>'.` The script checks the value for `bios` and `bios2` too.

`vm.sh` gives each VM's network device `bootindex=1` and its disk `bootindex=2`, so the firmware tries the network first. To try the disk first, set `LAB_DISK_FIRST=1`:

```bash
LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

The script then gives the disk `bootindex=1` and the network device `bootindex=2`, and it prints `LAB_DISK_FIRST=1, so uefi boots from its disk before its network device.` A UEFI VM whose disk holds Windows then starts Windows Boot Manager with no network boot attempt first. In the lab run of #801 on the M1 VM, Windows Boot Manager was the first boot entry in `serial.log`, and Windows logged event 6005 about 16 seconds after the start. Each boot of the [M1 check of #658](research/m1-check-windows-11-26300.9457.md#timeline) took 4 min 21 s to 4 min 25 s, with the network first. Both values stay above 0, so a CD that the extra QEMU arguments give `bootindex=0`, as in [Start Setup](#start-setup), still comes first. In the same run, the Windows CD at `bootindex=0` came first beside `LAB_DISK_FIRST=1`. Its prompt timed out with no key pressed, and Windows Boot Manager then started from the disk with no network boot attempt.

Unset or empty, the variable changes nothing. Any other value stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_DISK_FIRST must be 1 or empty, not '<value>'.` The variable leaves nothing behind, so the next start without it tries the network first again. In the same run, a start without it tried the four network boot entries before Windows Boot Manager again, and logged event 6005 about 4 min 23 s after the start. At every boot, OVMF rewrites its `BootOrder` variable from QEMU's `bootindex` values. In upstream OVMF at tag `edk2-stable202511`, [`PlatformBootManagerAfterConsole`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/PlatformBootManagerLib/BdsPlatform.c#L1711) calls [`SetBootOrderFromQemu`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/QemuBootOrderLib/QemuBootOrderLib.c#L2172). The patches of the lab host's Ubuntu package, `ovmf 2025.11-3ubuntu7.3`, were not checked. `vm.sh` reads the variable for every VM name. The lab run confirmed the new boot order on the `uefi` VM only. For the other VMs, only the tests in `tools/lab/test_vm.py` cover it, so their boot order is inferred, not run. The harness unsets the variable, and the [lab check](#5-check-the-lab) does not pass it to its VMs, so their VMs keep the network first.

To start a VM with a boot ISO, set `LAB_BOOT_ISO` to the file:

```bash
LAB_BOOT_ISO=$HOME/deployarr-boot.iso tools/lab/vm.sh uefi
```

The script then gives the VM the ISO as a CD drive. The disk gets `bootindex=1`, the CD `bootindex=2`, and the network device `bootindex=3`, with or without `LAB_DISK_FIRST=1`. The script prints `LAB_BOOT_ISO=<file>, so uefi boots from its disk first, then the ISO, and its network device last.`

The ISO sits behind the disk because deployarr's boot ISO starts with no key press. An empty disk falls through to the ISO, which starts WinPE. After WinPE applies the image, the restart starts Windows from the disk. With the CD ahead of the disk, the restart would start WinPE again. The network device comes last because its boot attempts take minutes. In the [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-firmwares-boot-order-after-the-install), the CD came first and the disk last, and every boot of the installed VM waited for the four network entries. No lab run has started a VM with this variable yet, so how the firmware follows the order is inferred, and only the tests in `tools/lab/test_vm_boot_iso.py` cover it.

The variable works for every VM. If the file does not exist, the script stops with exit code 2 before it creates or starts anything, and it prints `LAB_BOOT_ISO names a file that does not exist: <file>`. Unset or empty, the variable changes nothing. The CD drive sits on the IDE bus `ide.0`, so a CD that you add with extra QEMU arguments needs another bus, such as `ide.1`. The harness unsets the variable, and the [lab check](#5-check-the-lab) does not pass it to its VMs.

`vm.sh` creates a VM's disk image, `disk.qcow2` in the VM's folder, with 64 GiB the first time the VM starts. To give a VM a disk of another size, stop the VM, delete its disk image, and start it with `LAB_DISK_BYTES` set to the size in bytes. The 32 GB disk runs of the [M3 check](roadmap.md#m3-bare-metal-deployment-from-boot-media) use 32,000,000,000 bytes, which is 32 GB in the [readiness check](architecture/readiness-check.md#readiness-check)'s unit of 10^9 bytes:

```bash
rm ~/deployarr-lab/bios/disk.qcow2
```

```bash
LAB_DISK_BYTES=32000000000 tools/lab/vm.sh bios
```

Give the size in bytes, not with a suffix. `qemu-img` reads `32G` as 32 GiB, which is larger than 32 GB. The script accepts only a whole number that is a multiple of 512, and it prints a line with the size. It creates the disk only when none exists, so start the VM with the same variable for the rest of the run. If the disk that exists has another size than `LAB_DISK_BYTES`, the script stops and says so. The variable works for every VM. Deleting the disk image erases the Windows install on it, and leaves the VM's firmware variables and TPM state as they are.

To go back to 64 GiB, stop the VM, delete its disk image again, and start it without `LAB_DISK_BYTES`. Resetting the VM's folder, as the next paragraph says, also brings back the 64 GiB disk.

To reset a VM, stop it and delete its folder, such as `~/deployarr-lab/uefi`, or `~/deployarr-lab/lab<n>/uefi` in lab network `<n>`. That removes its disk, its firmware variables, and its TPM state. The next start creates them again.

### Run an experiment with the harness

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

Bring the lab network up with the uplink off, as [Start the lab network](#4-start-the-lab-network) says. Then run the experiment as your user, not with `sudo`. It needs `sudo` without a password. It uses `sudo -n` to start the prototype under `timeout`, in `ip netns exec` on a lab network other than the default, and to start `dumpcap`. It also uses `sudo -n` to stop them with `kill` and `pkill`, to run `ss` and `network.sh status`, and to read the lab network's `dnsmasq.log` with `wc` and `tail`:

```bash
tools/lab/experiment.sh run ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control
```

`LAB_NET` picks the lab network, as for every script in `tools/lab/` ([Pick a lab network](#pick-a-lab-network)). The harness reads every name from `lab.conf`. To run on lab network 1, start it as [Start and stop a lab network](#start-and-stop-a-lab-network) says. Each run writes a folder that must not exist yet, so give the run its own section in the config, such as `[run uefi2023-standard-menu-control-net1]` with the same values as `[run uefi2023-standard-menu-control]`. Build its root as above, and run:

```bash
LAB_NET=1 tools/lab/experiment.sh run ~/deployarr-lab/runs/<ticket>/experiment.conf uefi2023-standard-menu-control-net1
```

On a lab network other than the default, the prototype runs in the lab network's namespace on `pxe0`, and the capture stays on the bridge in the host's network stack. The config file names no lab network, so one config serves every lab network.

`run` unsets `LAB_NO_TPM`, `LAB_DISK_BYTES`, `LAB_DISK_FIRST`, `LAB_BOOT_ISO`, `LAB_MEM_MIB`, `LAB_CORES`, and `LAB_BALLOON` before it checks the config, so it ignores them in the caller's shell. Each run's VM starts as `vm.sh` starts it with none of them set, so it has no balloon device and no CD drive. It runs at the default size, the 4096 MiB and 2 cores of `VM_MEM_MIB` and `VM_CORES` in `lab.conf`. The idle check counts room for a VM of that size, so its count matches the VM that the run starts. The run's `qemu-cmdline.txt` shows the size, and its `vm.out` holds no `LAB_MEM_MIB=` or `LAB_CORES=` line.

Before it starts anything, `run` checks the config again. It checks the root's links and store, that the checkout has no local change in `tools/lab/` or `tools/pxe-prototype/` and matches `lab_pin`, and that the run's folder does not exist. Then it takes two locks and runs the idle check of its lab network. The first lock is `<run_folder>/.run.lock`, which `run`, `derive`, and `copy` each take, so only one of them runs at a time in a run folder. The second is one per lab network, `~/deployarr-lab/runs/.lab-run.lock` for the default lab network and `~/deployarr-lab/runs/.lab<n>-run.lock` for lab network `<n>`. So a run on one lab network neither waits for a run on another nor refuses because of it. The harness never takes `/run/lock/deployarr-lab.lock`, which `vm.sh` holds only while it counts the lab VMs and starts one.

`tools/lab/experiment.sh idle` prints the idle check on its own, for the lab network that `LAB_NET` picks. It prints `IDLE` when all of these hold, and otherwise one `BUSY:` line for each that fails:

- No QEMU, `dumpcap`, swtpm, PXE prototype, or lab check of this lab network runs. The check finds each process by its own arguments, such as QEMU's `-name`, `dumpcap`'s bridge, or the prototype's `--server-ip`. It lists the processes of other lab networks, and those it cannot place in a lab network, as `OTHER` lines. They do not make this lab network busy.
- No other lab network holds the host for a timing run, and the host has room for one more lab VM, as [The limit on lab VMs](#the-limit-on-lab-vms) counts it. Such a `BUSY:` line starts `held for a timing run:` or `no room for one more lab VM:`, and passes once the other lab networks' runs end.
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
| `qmp-events.log`, `journal-boots.txt` | Every QMP event, with the `SHUTDOWN` event's `reason`, and the journal's boot list, for [the early-end rule](research/pxe-lab/standard-boot-menu.md#the-early-end-rule) |
| `vmfolder.txt`, `<vm>/` or `lab<n>/<vm>/` | The check that a UEFI VM's `vars.fd` is a fresh copy of its template, and the VM's own folder. `vm.sh` runs with `LAB_DIR` set to the run's folder, so the VM's folder is `<vm>/` on the default lab network and `lab<n>/<vm>/` on lab network `<n>`. |
| `*-proc.txt`, `qemu-cmdline.txt`, `leftovers.txt` | The command line of each process the run started, and every lab process after it. A `BUSY` line in `leftovers.txt` names a process of the run's lab network that still ran, and makes the run exit with code 3. `OTHER` lines name the processes of other lab networks. A `procs_rc=` line other than `0` or `1` means the process check failed, and the run exits with code 3 too. |
| `derived/` | From `derive`: `requests.txt`, `rrq-seq.txt`, `capture-checks.txt`, `tftp-rrq.tsv`, `dhcp-client.tsv`, `winpe-dhcp.txt`, `frames.txt`, `selected.txt`, `pngcheck.txt`, `early-end.txt`, `timer.txt`, `secure-boot.txt` for a UEFI VM, `root-files.sha256`, `commit-checks.txt`, `summary.txt`, and `derive-ok` when every check passed |

`python3 -I tools/lab/experiment.py judge <run folder>` applies the early-end rule to one run. `python3 -I tools/lab/experiment.py same <run folder> <repeat run folder>` compares a run with its repeat. `tools/lab/frames.py` prints the screendumps' text bands and compares two frames.

`python3 -I tools/lab/experiment.py timer <run folder> [<file>]` measures one run from its own files, as [The runs](research/pxe-lab/error-screen-shutdown.md#the-runs) of the error-screen shutdown page does. It finds the first request for `<file>` in `prototype.log`, `missing.sdi` by default. The first lit screendump at or after that request in `derived/frames.txt` is the first error-screen frame. The later of the request and the screendump before it is the earliest time the screen can have appeared. A `NOTE` line after `frame_before=` says so when the screendump before is lit with the same text set, since then the screen was already up before the request. The command lists the last screendump, each QMP `SHUTDOWN` and `RESET` event, the `qmp-events.log` reader's `EOF`, and the `vm-ended-early`, `stop`, `quit-sent`, and `vm-exited` stamps of `times.txt`. Each comes with its time from the first error-screen frame, from the earliest time, and from the request. The `error_frame=` and `last_shot=` lines also give the screendump's window from `shots/shots.tsv` as `taken=`, which no time difference uses. The end of the run is the one that `judge` takes for a `vm-ended-early` run, and the `stop` stamp for any other stop rule. The `END=` line, which only `NOTE` lines follow, is `guest-reset` when any `RESET` event came, `guest-shutdown` for a single `SHUTDOWN` event with `guest` true and reason `guest-shutdown`, `script-quit` for a single one with reason `host-qmp-quit` in a run whose stop rule is not `vm-ended-early`, and `other` otherwise. A missing part, such as no request, no lit screendump after it, or no QMP log, gives a line that names it. `derive` writes the same lines to `derived/timer.txt`. The timer changes neither what `judge` decides nor the checks of `derive`.

## Memory and cores of a VM

`vm.sh` starts a VM with 4096 MiB of memory and 2 cores, the values of `VM_MEM_MIB` and `VM_CORES` in `lab.conf`. That is the size of a VM that finishes a deployment, as the [Test lab](roadmap.md#test-lab) section asks, so keep it for such a VM. A VM that only boots WinPE needs less. To start a VM with another size, set `LAB_MEM_MIB` to its memory in MiB and `LAB_CORES` to its core count:

```bash
LAB_MEM_MIB=2048 LAB_CORES=1 tools/lab/vm.sh uefi2
```

Each variable works alone, and for every VM and lab network, except in a [harness run](#run-an-experiment-with-the-harness), which unsets both and starts its VM at the default size. Unset or empty, it leaves the default. `LAB_MEM_MIB` takes a whole number from 512 to 65536, and `LAB_CORES` one from 1 to 16, with no leading zero and no unit. Any other value stops the script with exit code 2 before it creates anything, with one line for each bad value:

```text
LAB_MEM_MIB must be a whole number of MiB from 512 to 65536, not '4G'.
LAB_CORES must be a whole number from 1 to 16, not '0'.
```

When a variable is set, the script prints the size it uses, such as `LAB_MEM_MIB=2048, so uefi2 runs with 2048 MiB of memory.` and `LAB_CORES=1, so uefi2 runs with 1 core.` The range catches typos only. Whether the host has room for the VM is [The limit on lab VMs](#the-limit-on-lab-vms).

The lab check starts its VMs with `WINPE_MEM_MIB` and `WINPE_CORES` from `lab.conf` instead, because they only network-boot. [5. Check the lab](#5-check-the-lab) says how to give it another size.

### Memory for WinPE-only runs

The lab measured the smallest memory with which each VM type boots WinPE over the network. Each VM ran with 1 core and PXE-booted the lab's `boot.wim` from `~/deployarr-lab/tftp/2023`, 572,691,590 bytes, through the single-stage chain, to the WinPE shell. `uefi2` and `uefi3` have the same firmware and keys as `uefi`, so they count as the `uefi` type, and `bios2` counts as the `bios` type.

The lab tried 2048, 1536, 1024, and 768 MiB, from large to small, and booted the three types at once at each size. Each run was set to end after 420 seconds. At 768 MiB the UEFI VMs powered themselves off after about 70 seconds, as the table says.

| VM type | 2048 MiB | 1536 MiB | 1024 MiB | 768 MiB |
| --- | --- | --- | --- | --- |
| `uefi` | WinPE shell | WinPE shell | WinPE shell | Boot manager error `0xc0000017`, "There isn't enough memory available to create a ramdisk device". The VM powers itself off about 60 seconds later. |
| `uefi2023` | WinPE shell | WinPE shell | WinPE shell | The same as `uefi` |
| `bios` | WinPE shell | WinPE shell | WinPE shell | `boot.wim` loads, then WinPE stops with the stop code `WIN32K_CRITICAL_FAILURE (0x164)`. The VM restarts and boots from the network again, in a loop. |

The smallest size that reached the WinPE shell is 1024 MiB for each type, so `lab.conf` sets `WINPE_MEM_MIB=1024`. No size below 768 MiB was tried. Then the four VMs PXE-booted at once, each with 1024 MiB and 1 core, and all four showed the WinPE shell at the same time. The lab host ran the measurement on 2026-12-22, with 6 CPUs, 15428 MiB of `MemTotal`, and QEMU 10.2.1. The UEFI error names the RAM disk that holds `boot.wim`, so measure again after a change to `boot.wim`.

## Turn on the uplink

The lab bridge has no uplink by default. The uplink lets the VMs reach the internet through the lab host. Only the [M7 check](roadmap.md#m7-applications) of the `InstallUpdates` step uses it, because a failed Windows Update search fails that step. Run every other check and experiment with the uplink off.

The uplink uses `nft`, which [step 1](#1-install-the-packages) installs with the `nftables` package.

The uplink works only on the default lab network. `up` with `LAB_UPLINK=1` and another lab network stops with `The uplink works only on the default lab network, 0.` before it changes anything.

Turn on the uplink:

```bash
sudo env LAB_UPLINK=1 tools/lab/network.sh up
```

`sudo` resets the environment, so the variable goes after `sudo env`. With `LAB_UPLINK=1 sudo tools/lab/network.sh up`, the script never sees the variable and leaves the uplink off. With a value that is not `0`, `1`, or empty, `up` stops with `LAB_UPLINK must be 0 or 1.` before it changes anything. An empty value counts as `0`.

With the variable, `up` builds the lab network as in [step 4](#4-start-the-lab-network), and then it does four more things:

1. It saves `net.ipv4.ip_forward` and `net.ipv4.conf.all.accept_redirects` in `/run/deployarr-lab/uplink-sysctl.conf`, unless an earlier `up` saved them already. So a second `up` keeps the values that the host had before the first.
2. It replaces the nftables table `ip deployarr_lab`, and deletes the table `ip deployarr_lab_isolate` from [step 4](#4-start-the-lab-network), in one transaction. So a second `up` adds no duplicate rule. The bridge is never without rules either. The isolation table cannot stay while the uplink is on, because a drop in any base chain on the forward hook ends the packet.
3. It turns on `net.ipv4.ip_forward`. The kernel then sets `net.ipv4.conf.all.accept_redirects` to `0`.
4. It starts dnsmasq again with DHCP option 6, unless dnsmasq already runs with it. The option names the DNS servers in `UPLINK_DNS` in `tools/lab/lab.conf`, which are `1.1.1.1` and `9.9.9.9`. The router option stays `10.41.0.1`.

The output shows `dnsmasq options: option:router,10.41.0.1 option:dns-server,1.1.1.1,9.9.9.9`. It ends with a line that starts with `The uplink is on`, and then the table's rules with their counters. `sudo tools/lab/network.sh status` shows the same lines. So does the `network.txt` of a check that runs with the uplink on, as [step 5](#5-check-the-lab) says.

With the uplink on:

- A VM reaches whatever the lab host reaches through the interface of its IPv4 default route. That is the internet and also the host's own network. The host masquerades the traffic, so it leaves with the host's address.
- The table forwards a packet from `br-lab` out of the uplink only when its source is in `10.41.0.0/24`, the lab's subnet. It drops a packet with any other source.
- The table drops a packet from `br-lab` out of the uplink when connection tracking marks it invalid. NAT does not rewrite such a packet, so without the drop it would leave with its address in `10.41.0.0/24`.
- Only replies come back in. The table drops every other packet that the host forwards into `br-lab`. So no connection that starts outside the lab host reaches a VM.
- Programs on the lab host itself still reach the VMs, as they do with the uplink off.
- The table never drops traffic between the ports of `br-lab`.
- Forwarding is on for the whole host, because `net.ipv4.ip_forward` turns on `forwarding` for every interface. So the host also forwards IPv4 that comes in on its other interfaces, such as from a machine on its network that uses the host as a gateway. The lab's table leaves that traffic to the host's own firewall, unless it goes into `br-lab` or its source is in `10.41.0.0/24`.
- The table drops a forwarded packet with a source in `10.41.0.0/24` that does not come in on `br-lab`. So a machine outside the bridge cannot use a VM's address through the uplink.
- The uplink is IPv4 only. Its table is an `ip` table, and `up` changes no IPv6 setting.

Turn on the uplink before you start a VM. A VM that already holds a lease gets the DNS server only from its next DHCP exchange, so restart it.

To turn off the uplink and keep the lab network, run `up` without the variable:

```bash
sudo tools/lab/network.sh up
```

`up` without the variable and `down` both put back the two settings that the first `up` saved. Then, in one transaction, both delete the table `ip deployarr_lab` and add the table `ip deployarr_lab_isolate` from [step 4](#4-start-the-lab-network) again. `down` then deletes `ip deployarr_lab_isolate`, after it removes the bridge. `up` also restarts dnsmasq without option 6. It ends with a line that starts with `The uplink is off`, a line that starts with `The host forwards no IPv4`, and the rules of `ip deployarr_lab_isolate`.

The uplink loads the kernel's connection tracking and NAT modules, such as `nf_conntrack`, `nf_nat`, `nft_ct`, and `nft_masq`. They stay loaded after the uplink is off, until the host restarts.

A host firewall can drop the forwarded traffic, and the lab's table cannot override that drop. nftables runs every base chain on the forward hook, and a drop in any of them ends the packet. The section `OVERALL EVALUATION OF THE RULESET` in `man nft` of nftables 1.1.6 says so. These two settings drop the traffic:

- ufw, when it is active. On Ubuntu 26.04, `/etc/default/ufw` sets `DEFAULT_FORWARD_POLICY="DROP"`. `sudo ufw status verbose` shows it as `deny (routed)` while forwarding is on, and as `disabled (routed)` while forwarding is off. Allow the lab's traffic with `sudo ufw route allow in on br-lab out on <interface>`. `<interface>` is the device that `ip -4 route show default` names. ufw's default rules already accept the replies.
- Docker, when it turns on IP forwarding itself. It then sets the policy of the iptables `FORWARD` chain to `DROP`, as [Docker with iptables](https://docs.docker.com/engine/network/firewall-iptables/#docker-and-iptables-chains) says. Accept the lab's traffic out with `sudo iptables -I DOCKER-USER -i br-lab -o <interface> -j ACCEPT`. That is the rule in [Allow forwarding between host interfaces](https://docs.docker.com/engine/network/firewall-iptables/#allow-forwarding-between-host-interfaces), with `br-lab` as `src_if` and `<interface>` as `dst_if`. It accepts only the traffic out. To accept the replies too, add `sudo iptables -I DOCKER-USER -m state --state RELATED,ESTABLISHED -j ACCEPT`, the rule in [Restrict external connections to containers](https://docs.docker.com/engine/network/firewall-iptables/#restrict-external-connections-to-containers). It accepts every packet of a connection that another rule accepted already.

To look for another firewall that drops forwarded traffic, look for a `hook forward` chain with `policy drop` in `sudo nft list ruleset`, or for `:FORWARD DROP` in `sudo iptables-save`.

## Run several lab networks

The lab host can run up to nine lab networks at once, as far as its memory and cores allow. Each lab network holds one experiment. Its VMs, DHCP server, PXE prototype, and captures see no DHCP or PXE packet of another lab network. The rest of this page uses the default lab network, number 0.

### Pick a lab network

The variable `LAB_NET` picks the lab network for every script in `tools/lab/`. Its value is a number from `1` to `8`. Empty, unset, or `0` picks the default lab network, with the values in the rest of this page. Any other value makes each script stop with `LAB_NET must be empty or a number from 0 to 8, not '<value>'.` and exit code 2.

`sudo` resets the environment, so a root command takes the variable after `sudo env`, as in `sudo env LAB_NET=1 tools/lab/network.sh up`. `vm.sh` needs no `sudo` on any lab network.

Each lab network has its own names, addresses, and folders. `lab.conf` derives them from the number. In the last column, `<o>` is `41 + <n>`.

| Value | Lab network 0, the default | Lab network 1 | Lab network `<n>` |
| --- | --- | --- | --- |
| Bridge | `br-lab`, with `10.41.0.1/24` | `br-lab1`, with no address | `br-lab<n>`, with no address |
| PXE prototype's address and interface | `10.41.0.1` on `br-lab`, in the host's network stack | `10.42.0.1` on `pxe0`, in the namespace `deployarr-lab1` | `10.<o>.0.1` on `pxe0`, in `deployarr-lab<n>` |
| Addresses that dnsmasq hands out | `10.41.0.100` to `10.41.0.199` | `10.42.0.100` to `10.42.0.199` | `10.<o>.0.100` to `10.<o>.0.199` |
| dnsmasq's namespace and address | `deployarr-lab-dhcp`, `10.41.0.2` | `deployarr-lab1-dhcp`, `10.42.0.2` | `deployarr-lab<n>-dhcp`, `10.<o>.0.2` |
| Folder of the dnsmasq log and leases | `/run/deployarr-lab` | `/run/deployarr-lab1` | `/run/deployarr-lab<n>` |
| nftables table | `ip deployarr_lab_isolate` | `netdev deployarr_lab1_isolate` | `netdev deployarr_lab<n>_isolate` |
| Tap devices | `tap-uefi`, `tap-uefi2023`, `tap-bios`, `tap-uefi2`, `tap-uefi3`, `tap-bios2` | `tap1-uefi`, `tap1-uefi2023`, `tap1-bios`, `tap1-uefi2`, `tap1-uefi3`, `tap1-bios2` | `tap<n>-<vm>` |
| MAC addresses of `uefi`, `uefi2023`, `bios`, `uefi2`, `uefi3`, `bios2` | `52:54:00:41:00:11`, `:12`, `:21`, `:13`, `:14`, `:22` | `52:54:00:42:00:11`, `:12`, `:21`, `:13`, `:14`, `:22` | `52:54:00:4<n+1>:00:11`, `:12`, `:21`, `:13`, `:14`, `:22` |
| SMBIOS UUIDs of `uefi`, `uefi2023`, `bios`, `uefi2`, `uefi3`, `bios2` | `4c414200-0000-4000-8000-000000000011`, `...0012`, `...0021`, `...0013`, `...0014`, `...0022` | `4c414200-0000-4000-8000-000000010011`, `...0012`, `...0021`, `...0013`, `...0014`, `...0022` | `4c414200-0000-4000-8000-0000000<n>0011`, `...0012`, `...0021`, `...0013`, `...0014`, `...0022` |
| VNC displays and ports | `1` to `6`, ports `5901` to `5906` | `11` to `16`, ports `5911` to `5916` | `<n>1` to `<n>6` |
| VM folders | `~/deployarr-lab/<vm>` | `~/deployarr-lab/lab1/<vm>` | `~/deployarr-lab/lab<n>/<vm>` |
| QEMU's name for a VM | `deployarr-lab-<vm>` | `deployarr-lab1-<vm>` | `deployarr-lab<n>-<vm>` |
| Check evidence | `~/deployarr-lab/checks/lab-check-<time>` | `~/deployarr-lab/checks/lab1-check-<time>` | `~/deployarr-lab/checks/lab<n>-check-<time>` |

The baseboard serial stays `DEPLOYARR-LAB-<VM>` on every lab network. Every lab network reads the same `OVMF_VARS_4M.win23.fd`, TFTP folders, and `venv` in `~/deployarr-lab`, and changes none of them.

### Start and stop a lab network

Start lab network 1:

```bash
sudo env LAB_NET=1 tools/lab/network.sh up
```

`up` creates the bridge, its table, and the tap devices. It creates the namespace of the PXE prototype and the namespace of dnsmasq, each joined to the bridge by a veth pair, and starts dnsmasq. It turns off IPv6 on the bridge, the tap devices, and the two veth ends on the bridge, so the host's network stack gives them no address. It ends with what `status` prints. The last lines show `The host takes no part in br-lab1. The rules:` and the rules of `netdev deployarr_lab1_isolate`.

`up`, `down`, and `status` act on one lab network and leave the others running. Each step of `up` and `down` is safe to run again. If a command fails during `up`, the script prints its line and the command. If the lab network did not exist before that `up`, the script removes what the `up` built. Otherwise it leaves the lab network as it is and names the `up` and `down` commands to run.

Show its state:

```bash
sudo env LAB_NET=1 tools/lab/network.sh status
```

Remove it:

```bash
sudo env LAB_NET=1 tools/lab/network.sh down
```

`down` stops dnsmasq, deletes the veth pairs, the namespaces, and the tap devices, and sets the bridge down. Then it deletes the table and the bridge, and the folder `/run/deployarr-lab1`. Stop the lab network's VMs and its PXE prototype first.

### Run an experiment on a lab network

The steps follow [Run an experiment](#run-an-experiment), with the lab network's own names. The harness takes `LAB_NET` too, as [Run an experiment with the harness](#run-an-experiment-with-the-harness) says. For lab network 1, run the PXE prototype in the namespace `deployarr-lab1`, on `pxe0` with `10.42.0.1`:

```bash
sudo ip netns exec deployarr-lab1 python3 -B tools/pxe-prototype/pxe_prototype.py --server-ip 10.42.0.1 --interface pxe0 --root ~/deployarr-lab/tftp/2011 --chain two-stage --log-file two-stage.log
```

Capture on the lab network's bridge, in the host's network stack:

```bash
sudo dumpcap -i br-lab1 -f 'udp and udp[8:2] != 3' -w - > ~/deployarr-lab/captures/<name>.pcapng
```

Start a VM. It needs no `sudo`:

```bash
LAB_NET=1 tools/lab/vm.sh uefi
```

On a server, its screen is on VNC at `127.0.0.1:5911`. Its console text goes to `~/deployarr-lab/lab1/uefi/serial.log`.

Check the lab network, with all six VMs or with the ones you name:

```bash
sudo env LAB_NET=1 tools/lab/check.sh uefi
```

The check runs the PXE prototype in the lab network's namespace, captures on its bridge, and writes its evidence to `~/deployarr-lab/checks/lab1-check-<time>`. Before it starts, it checks that no VM of its own lab network runs. VMs of other lab networks may run when the host has room for them beside the VMs that the check boots. On the lab host, a check of all six VMs takes every core, so it refuses to start while any other lab VM runs. Name fewer VMs to check beside another lab network, as the command above does.

The check's `network.txt` holds what `sudo env LAB_NET=1 tools/lab/network.sh status` prints. It has no uplink line and no `net.ipv4.ip_forward` value. In their place it shows `The host takes no part in br-lab1. The rules:` and the rules of `netdev deployarr_lab1_isolate`.

The uplink works only on the default lab network.

### How the lab networks stay apart

Each lab network has its own bridge, and Linux passes no frame from one bridge to another. The bridge of a lab network other than the default has no address. Its table `netdev deployarr_lab<n>_isolate` drops every frame that the bridge passes up to the host's network stack, and every frame that the host sends out through the bridge. Frames between the bridge's ports pass, so the VMs, dnsmasq, and the PXE prototype still reach each other. The host's network stack never takes part, so it routes no packet from one lab network to another.

Each PXE prototype is the only program on UDP ports 67 and 4011 in its network stack. The default lab network's prototype runs in the host's stack, and each other one runs in its lab network's namespace. So a VM's unicast request to port 4011 reaches the prototype of its own lab network, while other prototypes run.

A capture on a bridge records every frame of its lab network and none of another. It gets each frame before the table drops it. `status` prints the table's rules without counters. `sudo nft list table netdev deployarr_lab1_isolate` shows them with their counters.

### The limit on lab VMs

The scripts refuse a start that would overcommit the host's memory or cores. They count the lab VMs of every lab network. A lab VM is a QEMU process that `vm.sh` started, which QEMU names `deployarr-lab<n>-<vm>`. Each one takes the memory and cores on its QEMU command line, the values of `-m` and `-smp` that `vm.sh` gave it. When an option repeats, the largest value that the scripts can read counts. They skip a value they cannot read, such as `-m 12.5G`. Only an option with no value they can read counts as `VM_MEM_MIB=4096` or `VM_CORES=2` from `lab.conf`. The memory for lab VMs is `MemTotal` in `/proc/meminfo` minus `HOST_RESERVE_MIB=2048` MiB, and the cores are what `nproc` prints. A start fits when both of these hold:

- The memory of the running lab VMs plus the memory that the start needs is at most `MemTotal - 2048` MiB.
- The cores of the running lab VMs plus the cores that the start needs are at most the number of cores.

On the lab host, with 15428 MiB and 6 cores, 3 lab VMs of the default size fit at once and a fourth does not. Up to 6 VMs of `WINPE_MEM_MIB=1024` MiB and 1 core fit, or 4 of them beside 1 VM of the default size. So `lab.conf` defines 6 VMs. The [lab check](#5-check-the-lab) of all 6 takes every core, so nothing else fits beside it.

- `vm.sh` checks room for its VM before it creates any file.
- `network.sh up` checks room for one VM when it creates a lab network. An `up` of a lab network that runs already, such as to turn the uplink on or off, does not check.
- `check.sh` checks room for all the VMs it boots, before it starts the capture. Each `vm.sh` that it starts checks again.

A start in another lab network can take the room in the seconds between the check's count and its `vm.sh` calls. The `vm.sh` of a VM that has no room then refuses, and the summary gives one line for that VM in place of its tests, such as `FAIL bios: vm.sh refused to start it, so its tests did not run: Not starting bios in lab network 1: ...`. The `RESULT` line is then `FAIL`.

A refused start changes nothing, exits with code 1, and gives the numbers. For example, with 3 lab VMs running:

```text
Not starting bios in lab network 2: this host gives lab VMs 13380 MiB of memory and 6 cores. 3 lab VMs run, so 1092 MiB and 0 cores are free, and the start needs 4096 MiB and 2 cores.
```

`network.sh` starts its message with `Not starting lab network <n>` and ends it with `a lab network needs room for one VM, 4096 MiB and 2 cores.` `check.sh` starts with `Not starting the check of lab network <n>` and names what all its VMs need.

The lock file `/run/lock/deployarr-lab.lock` makes each count and the start that follows it one step. So two starts at the same moment cannot both pass the count. A script waits up to 60 seconds for the lock. Then it stops with `Another lab script held the lab lock /run/lock/deployarr-lab.lock for 60 seconds.`

The count misses a QEMU process that `vm.sh` did not start. It also misses memory and cores that extra QEMU arguments give a VM in two cases:

- A start of `vm.sh` checks room for `LAB_MEM_MIB` and `LAB_CORES` only. It does not read the `-m` or `-smp` among its own extra arguments, such as `tools/lab/vm.sh uefi2 -m 12288`, which come after its own `-m` and `-smp` on the QEMU command line. The next start counts that VM's larger size.
- For a VM that runs, the count skips an `-m` or `-smp` value that it cannot read, such as `-m 12.5G`.

### Take the host for a timing run

A run whose result is a time or a rate takes the lab host for itself, so other runs do not skew it. These runs do so:

- the TFTP transfer time runs, such as [TFTP transfer time in the PXE lab](research/pxe-lab/tftp-transfer-time.md#tftp-transfer-time-in-the-pxe-lab)
- the [M4 check](roadmap.md#m4-pxe)'s items that measure the time to transfer `boot.wim` and the time each VM takes to load it
- any other run whose result is a time or a rate

Take the host with the lab network that the run uses:

```bash
sudo env LAB_EXCLUSIVE=1 tools/lab/network.sh up
```

Add `LAB_NET=<n>` after `env` for another lab network. With a value of `LAB_EXCLUSIVE` that is not `0`, `1`, or empty, `up` stops with `LAB_EXCLUSIVE must be 0 or 1.` before it changes anything.

While another lab network runs, `up` makes no change. It prints one line for each lab network that runs, such as `Not taking the lab host for a timing run: lab network 1 runs. Stop it first with sudo env LAB_NET=1 tools/lab/network.sh down.`, and exits with code 1. A lab network runs when its bridge or one of its namespaces exists, or one of its VMs runs. `down` does not stop VMs, so after that line, one line names each VM of that lab network that runs, such as `Its VM uefi runs as PID 4242, and down does not stop VMs. Stop the VM too, such as with sudo kill 4242.`

Otherwise `up` builds the lab network as usual and writes its number to `/run/deployarr-lab.hold`, which every user can read. `status` of every lab network then ends with `The lab host is held for a timing run by lab network <n>.`, also of a lab network that is down or partly built. In place of each link that is missing, `status` prints a line such as `br-lab is missing` or `tap-uefi is missing`, goes on, and exits with code 0. While the hold lasts:

- `network.sh up` of any other lab network, and `vm.sh` and `check.sh` in it, refuse before they create anything. They print `The lab host is held for a timing run by lab network <n>. Wait for it to end, or end it with sudo env LAB_NET=<n> tools/lab/network.sh down.` and exit with code 1.
- The holding lab network's own `up`, `vm.sh`, and `check.sh` work.
- `down` of every lab network works, and so does `status` of every lab network.
- A hold file that the script cannot read counts as a hold. The script prints `Cannot read /run/deployarr-lab.hold, so a lab network may hold the lab host for a timing run.` with the `chmod` command that fixes it, and exits with code 1.

The hold ends when the holding lab network runs `up` without `LAB_EXCLUSIVE=1`, or runs `down`. `/run` does not survive a reboot, so a reboot ends it too.

## Install Windows 11 on the M1 VM

The [M1 check](roadmap.md#m1-engine-and-agent-in-a-running-windows) and the [M2 check](roadmap.md#m2-server-core) run in the `uefi` VM, with Windows 11 that a person installs with Windows Setup. [Test lab](roadmap.md#test-lab) says why it is the `uefi` VM. A lab run for #633 followed these steps on 2026-12-22, with `LAB_DIR` set as [Where the install lives](#where-the-install-lives) says. [Its record](research/windows-11-26300.9457-virtio-win-0.1.302-install.md) says what each step did. A step marked "inferred, not run" is one that the run did not reach or did not run as written.

You need:

- The lab network from [step 4](#4-start-the-lab-network). `vm.sh` connects the VM to the tap device that `up` creates.
- The Windows 11 ISO from [step 6](#6-get-the-windows-files), with its SHA-256 checked.
- The virtio-win ISO from [The virtio drivers](#the-virtio-drivers), with its SHA-256 checked. Setup reads the drivers from this ISO, which holds the virtio packages of the lab driver folder.
- No PXE server on the bridge, such as the PXE prototype, the [lab check](#5-check-the-lab), or deployarr. Setup and its restarts run without `LAB_DISK_FIRST`, so `vm.sh` puts the network device ahead of the disk in the boot order. With a PXE server running, the VM then boots from the network instead of from Windows. The starts after the install set `LAB_DISK_FIRST=1`, as [Start the VM after the install](#start-the-vm-after-the-install) says, so the firmware tries the disk first. A PXE server on the bridge then does not take the boot from Windows (inferred, not run).

### Start Setup

1. Start the `uefi` VM with both ISOs as CD drives. Use the paths of your downloads:

	```bash
	tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/Downloads/Windows11_Client_x64_en-us_26300_9457.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0,bootindex=0 \
	    -drive if=none,id=cd1,media=cdrom,readonly=on,file="$HOME/Downloads/virtio-win-0.1.302.iso" \
	    -device ide-cd,drive=cd1,bus=ide.1
	```

2. Open the VM's screen at once, as [Run an experiment](#run-an-experiment) says. The Windows CD shows `Press any key to boot from CD or DVD.` for about 4 seconds. Press a key. If the prompt passes, the VM tries the network for about 4 minutes and then the empty disk. It then shows the prompt once more and stops at `BdsDxe: No bootable option or device was found.` Press Ctrl-C in the terminal to stop the VM, and start it again (inferred, not run).

`vm.sh` passes every argument after the VM's name to QEMU, after its own arguments. The `uefi` VM uses the `q35` machine type, whose built-in SATA (AHCI) controller has the buses `ide.0` to `ide.5`. `bootindex=0` puts the Windows CD ahead of the network device, which `vm.sh` gives `bootindex=1`, and the disk, which it gives `bootindex=2`. The virtio-win CD has no `bootindex`. In a cloud session for #627, QEMU 8.2.2 from Ubuntu 24.04, run under TCG with SeaBIOS and no OVMF, accepted these arguments on `q35`. Its `info qtree` showed the Windows CD on `ide.0` and the virtio-win CD on `ide.1`. SeaBIOS read the boot order as the Windows CD, the network device, and then the disk. In the [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-cd-prompt-and-the-boot-order), QEMU 10.2.1 with OVMF accepted them too. Its `info qtree` showed the same buses, and OVMF tried the Windows CD, its four network boot entries, and then the disk.

### Run Setup

1. Choose the language and the keyboard. On the page Select setup option, choose Install Windows 11, and tick I agree everything will be deleted including files, apps, and settings. Next stays off until you tick it.
2. On the page that asks for a product key, choose I don't have a product key. Lab VMs install Windows with no product key, as [Test lab](roadmap.md#test-lab) says.
3. Choose Windows 11 Pro. The M1 and M2 checks name no edition, and Pro is one of the two editions that [Test lab](roadmap.md#test-lab) lists.
4. Accept the license terms.
5. The page that asks where to install Windows lists no disk, because Setup has no driver for the virtio disk. Choose Load driver, then Browse, and choose the folder `viostor\w11\amd64` on the virtio-win CD. Select the driver that Setup lists, because Install stays off until you do, and install it. The 64 GiB disk then shows as `Disk 0 Unallocated Space`, 64.0 GB.
6. Choose the disk, and let Setup install Windows.
7. Setup restarts the VM. Each time the Windows CD asks for a key, press none. The VM then tries the network device for about 4 minutes, which fails with no PXE server on the bridge, and starts Windows from the disk.

The `viostor` package is attestation-signed, and Secure Boot is on in the `uefi` VM. Setup loaded it in the [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#viostor-in-setup), with Secure Boot on (inferred from a read in the installed Windows, with the same firmware and keys, as [its Secure Boot section](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#secure-boot-in-the-installed-windows) says).

### Get through the out-of-box experience

Microsoft says "Windows 11 Pro for personal use and Windows 11 Home require internet connectivity and a Microsoft account during initial device setup" ([Windows 11 specifications](https://www.microsoft.com/en-us/windows/windows-11-specifications), quoted in [Ready-to-use OOBE settings](architecture/end-state.md#ready-to-use-oobe-settings)). The VM has no network here, because Windows has no driver for its virtio network device yet, and the lab bridge has no uplink. In the [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-out-of-box-experience), the page `Let's connect you to a network` offered no way on without a network. It had an `Install driver` button and a Next button that stayed off. These steps got past it:

1. On that page, press Shift+F10. A Command Prompt window opens.
2. Click inside the window, so that it takes the keys. In the run, keys typed before a click went to the page's `Install driver` button, which earlier Tab presses had focused.
3. Run `start ms-cxh:localonly`. A window opens with `Create a user for this PC`.
4. Type a user name, such as `labuser`. Leave both password fields empty, and choose Next. Windows asks no security questions.
5. Choose the privacy settings, and then Accept. The desktop follows, with no restart.

Windows is then not in audit mode. At each start, it signs in the user with no password prompt.

The owner reports that Home and Pro finish setup without internet through audit mode and the unattend file ([#25](https://github.com/Tsukidy/deployarr/issues/25#issuecomment-6837445895)). Microsoft's page [Boot Windows to audit mode or OOBE](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/boot-windows-to-audit-mode-or-oobe) says "At the OOBE screen, press CTRL + SHIFT + F3. Windows reboots the computer into audit mode" (checked on 2026-12-10). Its [Audit mode overview](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/audit-mode-overview) says "When you boot to Audit mode, you log into the system using the built-in administrator account" (checked on 2026-12-10). The lab run of #633 did not try audit mode, because the steps above reached a desktop first. The M1 check needs no answer on audit mode, because the VM runs Windows with the local account, and the [lab run of #658](research/m1-check-windows-11-26300.9457.md#result) did the M1 check in it. Whether the M2 check can run in audit mode, and how the VM leaves it without a network, stay unknown, because the M2 check has not run.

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

Microsoft's [PnPUtil command syntax](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/pnputil-command-syntax) gives `PNPUTIL /add-driver <filename.inf | *.inf> [/subdirs] [/install] [/reboot]`, where `/install` installs the driver on any matching device. In the [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#netkvm), Windows installed the attestation-signed `NetKVM` package with Secure Boot on and asked for no restart. The `Red Hat VirtIO Ethernet Adapter` started, and Windows got an address from the lab's DHCP server.

### Start the VM after the install

Shut down Windows. Then start the VM without the ISOs, with its disk first:

```bash
LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

`LAB_DISK_FIRST=1` puts the disk ahead of the network device, as [Run an experiment](#run-an-experiment) says. So the VM starts Windows from the disk with no network boot attempt. In the lab run of #801, Windows logged event 6005 about 16 seconds after the start, against 4 min 21 s to 4 min 25 s in the [M1 check of #658](research/m1-check-windows-11-26300.9457.md#timeline).

Without the variable, and with no PXE server on the bridge, the network boot fails after about 4 minutes, and the VM then starts Windows from the disk.

### Where the install lives

The install lives in the VM's disk image, `~/deployarr-lab/uefi/disk.qcow2`. The VM's firmware variables, `vars.fd`, and its TPM state, `tpm/`, sit in the same folder. Setup adds a boot entry, Windows Boot Manager, to the firmware variables. The [lab run of #633](research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-firmwares-boot-order-after-the-install) found it after the CD and the four network boot entries, so each start of the VM waits for the network attempts first, unless the start sets `LAB_DISK_FIRST=1`, as [Start the VM after the install](#start-the-vm-after-the-install) does.

These lab steps erase the install:

- Resetting the VM's folder, as [Run an experiment](#run-an-experiment) says.
- Deleting the disk image to change its size with `LAB_DISK_BYTES`, or to go back to 64 GiB.
- A deployment to the `uefi` VM from M3 on, which applies a new image to its disk (inferred).

To keep the install apart from other runs on the `uefi` VM, give it its own folder. Set `LAB_DIR` on every `vm.sh` command on this page, for example:

```bash
LAB_DIR=$HOME/deployarr-lab-m1 LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

`vm.sh` then keeps the disk image, the firmware variables, and the TPM state in `~/deployarr-lab-m1/uefi`, which the steps above do not touch unless they run with the same `LAB_DIR`. The VM keeps the `uefi` VM's MAC address, SMBIOS UUID, baseboard serial, and tap device. So it cannot run at the same time as the `uefi` VM, and a server sees the two as one PC (inferred).

## Put the agent and its task sequence on the M1 VM

The [M1 check](roadmap.md#m1-engine-and-agent-in-a-running-windows) runs `deployarr-agent` in the `uefi` VM with a task sequence from a local file. These steps put the agent's exe and the sequence file on the VM's disk. They work with the uplink off, and they do not use the VM's network, so they do not need `NetKVM`. A lab run for #658 followed these steps on 2026-12-22, with `LAB_DIR` set as [Where the install lives](#where-the-install-lives) says. [Its record](research/m1-check-windows-11-26300.9457.md#the-steps) says what each step did. A step marked "inferred, not run" is one that the run did not run as written.

You need:

- Windows 11 on the `uefi` VM, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm).
- The lab network from [step 4](#4-start-the-lab-network). `vm.sh` connects the VM to the tap device that `up` creates, even though these steps send nothing over it.
- No PXE server on the bridge, as the install how-to says. With one running, a start without `LAB_DISK_FIRST=1` boots from the network instead of from Windows.
- The task sequence for the run, as one JSON document in the [JSON format](architecture/core-data-shapes.md#json-format).
- The commit under test, pushed to GitHub, with a successful run of the Rust workflow.

### Get the agent build

The agent for a lab run comes from CI. The Windows job of the Rust workflow (`.github/workflows/rust.yml`) builds `deployarr-agent.exe` in release mode, checks its imports with `cargo xtask agent-imports`, and uploads it as the `deployarr-agent` artifact. So the exe in the lab is the one whose imports CI checked, and the lab host needs no Windows toolchain. The BCD stores of [step 6](#6-get-the-windows-files) also come from a CI artifact.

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

	The sample restarts Windows three times. Each step that writes appends a line with its step number to `C:\Windows\Temp\Deployarr\m1-check.txt`, beside the agent's log. [Agent](architecture/agent.md#agent) describes it.

2. Make an ISO from the folder, with Joliet names so that Windows reads the long file names:

	```bash
	xorriso -as mkisofs -o ~/deployarr-m1-media.iso -V DEPLOYARR_M1 -J -joliet-long -r ~/deployarr-m1-media
	```

	`xorriso` is the tool that [Boot image](architecture/boot-image.md#boot-image) names for deployarr's ISO. In a cloud session for #634, `xorriso` 1.5.6 made an ISO from a folder with a stand-in `deployarr-agent.exe` and `sequence.json`, and its Joliet tree held both names. In the lab run for #658, the lab's `xorriso` 1.5.6 from Ubuntu 26.04 made the ISO, and Windows read its long names. The ISO has no boot image, so the VM cannot boot from it.

Run both steps again after you change the sequence or download a new agent. In the same cloud session, a second run of the `xorriso` command replaced the existing ISO file, and the new ISO held the changed sequence.

### Attach the media and copy the files

1. Start the `uefi` VM with the ISO as a CD drive. Set the same `LAB_DIR` as the install. The command uses `$HOME/deployarr-lab-m1`, the example folder of [Where the install lives](#where-the-install-lives). Leave `LAB_DIR` out when the install used the default folder, `~/deployarr-lab/uefi`:

	```bash
	LAB_DIR=$HOME/deployarr-lab-m1 LAB_DISK_FIRST=1 tools/lab/vm.sh uefi \
	    -drive if=none,id=cd0,media=cdrom,readonly=on,file="$HOME/deployarr-m1-media.iso" \
	    -device ide-cd,drive=cd0,bus=ide.0
	```

	The CD has no `bootindex`, so the firmware does not try to boot from it. This follows from upstream OVMF's [`BootOrderComplete`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/QemuBootOrderLib/QemuBootOrderLib.c#L1998), which leaves out of `BootOrder` each PCI boot option that QEMU's `bootindex` values do not name. With `LAB_DISK_FIRST=1`, as in [Start the VM after the install](#start-the-vm-after-the-install), the VM starts Windows from the disk with no network boot attempt. The lab run for #779 confirmed both, with a CD attached the same way ([Timeline](research/m2-check-windows-11-26300.9457.md#timeline-of-run-2)).

2. In Windows, open Command Prompt as administrator. Copy the files from the CD to a folder on the VM's disk, with the CD's drive letter in place of the `D:` in the command:

	```bat
	xcopy D:\ C:\deployarr-m1\ /s /e /i /y
	```

	`/s` and `/e` copy the `content` folder too. The xcopy page says `/e` "Copies all subdirectories, even if they're empty" and to use it with `/s`.

	The run and its three reboots then read the files from the disk, not from the CD. Microsoft's [xcopy](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/xcopy) page says "By default, xcopy removes the read-only attribute" (checked on 2026-12-12). So the copies can change, even though the files on the CD are read-only.

`C:\deployarr-m1\deployarr-agent.exe` and `C:\deployarr-m1\sequence.json` then hold the agent and the sequence, and `C:\deployarr-m1\content` holds the sequence's content. `deployarr-agent install C:\deployarr-m1\sequence.json`, run as administrator, installs the `DeployarrAgent` service for the sequence and starts it, as [Agent](architecture/agent.md#agent) says. In the lab run for #658, the sample sequence then finished, and its log shows each step once ([Result](research/m1-check-windows-11-26300.9457.md#result)).

## Run the server on the lab host and point the M1 VM's agent at it

The [M2 check](roadmap.md#m2-server-core) runs `deployarr-agent` in the `uefi` VM with a task sequence from `deployarr-server` on the lab host. These steps start the server, give it the sample sequence and a pre-staged record for the VM, open the web UI, and register the VM's agent. A lab run for #779 followed these steps on 2026-12-29, on a copy of the M1 VM, and the sequence finished. [Its record](research/m2-check-windows-11-26300.9457.md#the-steps) says what each step did. A step marked "inferred, not run" is one that the run did not run as written.

You need:

- Windows 11 on the `uefi` VM, with the NetKVM driver, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm). The agent reaches the server over the VM's network.
- The default lab network from [step 4](#4-start-the-lab-network), with the uplink off. The server listens on the lab host's address on `br-lab`, `10.41.0.1`, which exists only while the network is up. On another lab network, the host's network stack takes no part in the bridge, as [How the lab networks stay apart](#how-the-lab-networks-stay-apart) says, so the VM does not reach a server that runs there.
- No PXE server on the bridge, as the install how-to says. `deployarr-server` has no PXE service yet.
- The `curl` package, which is not in the package list of [step 1](#1-install-the-packages). Install it with `sudo apt-get install -y curl` (inferred, not run).
- The commit under test, pushed to GitHub, with a successful run of the Rust workflow, and a checkout of that commit.

### Get the server build

The Rust workflow uploads the Linux build of the server as the `deployarr-server` artifact and the web UI's files as the `deployarr-ui` artifact, beside the `deployarr-agent` artifact. Take all three from one run, so that the server, the UI, and the agent come from the same commit.

1. Find the run and keep its ID in `run_id`, as step 1 of [Get the agent build](#get-the-agent-build) says.

2. In the same terminal, download the server and the UI:

	```bash
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-server --dir ~/deployarr-m2-server
	gh run download "$run_id" --repo Tsukidy/deployarr --name deployarr-ui --dir ~/deployarr-m2-server/ui
	```

	The server looks for the UI in the folder `ui` beside its executable, as [Config file](architecture/server.md#config-file) says.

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

	The first command creates the CA in the data folder. The [agent config file](architecture/server.md#agent-config-file) holds the server's URL and the CA certificate, and no secret. If you delete the data folder, the next start makes a new CA, so run both commands again and copy the new agent config file to the VM.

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

These commands call the [admin API](architecture/server.md#admin-api) from the lab host. The sample sequence is the one of the M1 check, `tools/lab/m1/sequence.json`. Its ID is `M1-THREE-RESTARTS`. Run the commands from the repository, in another terminal than the server's.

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

3. Add the pre-staged record of the `uefi` VM, by the MAC address in the table at the top of this page:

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

	The run set `LAB_DIR` to its copy of the VM. It also added the transfer disk of [Attach the transfer disk](#attach-the-transfer-disk) and three `-qmp` sockets ([The steps](research/m2-check-windows-11-26300.9457.md#the-steps)). With the transfer disk attached, the CD was `E:`.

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

	The command prints `Registered with https://10.41.0.1:8443, which sent deployment <id>, and started the DeployarrAgent service to run it.` The first restart starts less than a second later, so the message is easy to miss. The Deployments page then shows the deployment. Click it to see its steps and log lines live. The sample restarts Windows three times, and the service goes on after each restart, as [Agent](architecture/agent.md#agent) says. In the run, with `LAB_DISK_FIRST=1`, the sequence took just under 2 minutes. The UI can show the step that restarts Windows as the current step until Windows is back.

	The error `the server has no pre-staged record for the MAC addresses that the agent sent` names those addresses. Compare them with the record.

The agent sends the server its log at the end of the run. Read it on the lab host through the [admin API](architecture/server.md#admin-api), with the deployment's ID in place of `<id>` (inferred, not run):

```bash
curl --cacert ~/deployarr-m2-server/ca.pem 'https://127.0.0.1:8443/api/v1/admin/deployments/<id>/log'
```

The answer is 404 until the agent has sent its log. [Carry files out of the M1 VM](#carry-files-out-of-the-m1-vm) says how to bring other files to the host, or the agent's log from a run that sent none.

## Carry files out of the M1 VM

These steps bring files, such as the agent's log, out of the `uefi` VM on a small disk image. They do not use the VM's network. Windows begins to encrypt the disk in the boot that attaches it, so the steps turn BitLocker off on it before the VM shuts down. The lab run for #658 carried its files out this way on 2026-12-22, but it turned BitLocker off in a second boot. [BitLocker on the transfer disk](research/m1-check-windows-11-26300.9457.md#bitlocker-on-the-transfer-disk) says what the run did. The lab run for #779 followed the steps on 2026-12-29 with no second boot ([The steps](research/m2-check-windows-11-26300.9457.md#the-steps)). In these steps, "the run" is the run for #658.

You need:

- Windows 11 on the `uefi` VM, from [Install Windows 11 on the M1 VM](#install-windows-11-on-the-m1-vm), and the lab network, as [Put the agent and its task sequence on the M1 VM](#put-the-agent-and-its-task-sequence-on-the-m1-vm) says.
- The `fdisk` package, which holds `sfdisk`, and the `dosfstools` package, which holds `mkfs.fat`. Neither is in the package list of [step 1](#1-install-the-packages):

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

	The run used these arguments, with its own paths, and also three `-qmp` sockets ([Commands](research/m1-check-windows-11-26300.9457.md#commands)).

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

	Windows encrypts a data disk that is attached later. In the run, `manage-bde -status` showed the transfer disk at `Encryption in Progress`, with `XTS-AES 128` and `Protection Off`. The host's `cryptsetup` cannot open a volume that is still encrypting. It failed with `BITLK devices with type 'encrypt-on-write' cannot be activated.` ([BitLocker on the transfer disk](research/m1-check-windows-11-26300.9457.md#bitlocker-on-the-transfer-disk)). That run ran `manage-bde -off` in a second boot. The run for #779 ran it in the boot that copied the files, and the host then read the disk.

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

Extract the partition from the image, then the files from the partition. `7z` comes from the `7zip` package of step 1:

```bash
mkdir -p ~/deployarr-m1-xfer
7z x -tmbr ~/deployarr-m1-xfer.img -o"$HOME/deployarr-m1-xfer"
7z x -tfat ~/deployarr-m1-xfer/0.fat -o"$HOME/deployarr-m1-xfer/files"
```

The first command writes the partition as a file. In a cloud session for #805, 7-Zip 23.01 wrote the partition of an image made with the commands above as `0.fat`, and so did 7-Zip 26.00 on the lab host in the run for #779. If it writes another name, use that name in the second command. The run read its copy with its own tool, after the second boot. In the run, `7z` failed with `Can't open as archive` on a partition that BitLocker was still encrypting. The run then started the VM again with a copy of the transfer disk and ran steps 2 to 4 of [Copy the files and turn BitLocker off](#copy-the-files-and-turn-bitlocker-off) there, and the host read the files after that.

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `No usable /dev/kvm` | Turn on VT-x or AMD-V in the host's firmware settings. Run `sudo usermod -aG kvm "$USER"`, then sign out and sign in again. |
| `pip install virt-firmware` stops at `x86_64-linux-gnu-gcc`, `Python.h`, or `crypt.h` | The build packages are missing. Run the `apt-get install` command in step 3, then run the `pip install` again. |
| The check stops at `dumpcap or the PXE prototype failed to start` | Read `dumpcap.log` and `prototype.out` in the evidence folder. Often another program holds UDP port 69 or 4011, such as a PXE prototype that still runs. `sudo ss -ulpn 'sport = :69 or sport = :4011'` shows it. |
| `dumpcap` says that the file `could not be opened: Permission denied` | `dumpcap` cannot open a file in your home folder. Add `-w -` and redirect its output to the file, as in [Run an experiment](#run-an-experiment). |
| `tshark` says `You don't have permission to read the file` | The AppArmor profile for `tshark` blocks the path. Give the file on standard input with `tshark -r - < <file>`, as in [Run an experiment](#run-an-experiment). |
| The PXE prototype cannot bind port 67, or `sudo ss -ulpn 'sport = :67'` on the lab host shows a program | Another DHCP server holds port 67 in the lab host's network stack. The lab's dnsmasq runs in its own namespace and never shows here, except after an `up` with `LAB_HOST_DHCP=1`. To end that mode, run `sudo tools/lab/network.sh up`, as [Run the DHCP server on the lab host](#run-the-dhcp-server-on-the-lab-host) says. Common ones are the `dnsmasq` service and libvirt's `default` network. Stop it, or bind it to its own interface as the [prototype README](../tools/pxe-prototype/README.md#share-port-67-with-dnsmasq) says. |
| The check fails on `dnsmasq gave an address` for every VM | The lab host filters traffic that crosses the bridge. That happens when the `br_netfilter` module is loaded, which Docker does, and `cat /proc/sys/net/bridge/bridge-nf-call-iptables` prints `1`. Allow the bridged traffic with `sudo ufw route allow in on br-lab out on br-lab`, or set `net.bridge.bridge-nf-call-iptables` to `0`. |
| The check fails on `the PXE prototype answered on port 4011` for every VM | A firewall on the lab host drops the requests to the prototype. If `sudo ufw status` says `active`, run `sudo ufw allow in on br-lab`. |
| The check fails on `host CPU` | The line names each processor feature that the host's CPU lacks. The VMs use the host's CPU model, so Windows 11 in a lab VM lacks the same features. Use a host whose CPU has every feature in the [Test lab](roadmap.md#test-lab) section. |
| The check fails on option 97 for `bios` or `bios2` | The DISCOVER from the VM carried no option 97, or a UUID other than its own, such as `4c414200-0000-4000-8000-000000000021` for `bios`. On the lab's versions, the iPXE ROM sends option 97 with or without the SMBIOS setting, so a missing setting is not the cause ([iPXE option 97 in the PXE lab](research/pxe-lab/ipxe-option-97.md#result)). The ROM sends the guest's SMBIOS UUID, and without `-uuid`, QEMU gives the guest an all-zero UUID. Check that `tools/lab/vm.sh` and the `VM_UUID` entry for the VM in `tools/lab/lab.conf` are unchanged. |
| The check fails on `Access Denied` | Secure Boot is off in that VM. Delete `~/deployarr-lab/uefi/vars.fd`, `~/deployarr-lab/uefi2023/vars.fd`, `~/deployarr-lab/uefi2/vars.fd`, or `~/deployarr-lab/uefi3/vars.fd`, and redo step 3 for `uefi2023`. |
| `check.sh` stops with `LAB_CHECK_OUT must be an absolute path` | Give the folder as an absolute path, one that starts with `/`, or leave the variable out to write to `~/deployarr-lab/checks`. See [5. Check the lab](#5-check-the-lab). |
| `media.sh` says the ISO has no `sources/boot.wim` | The file is not a Windows installation ISO. Download it again. |
| `network.sh up` says `The host has no IPv4 default route, so the lab has no uplink.` | The uplink forwards out of the interface of the host's IPv4 default route. `ip -4 route show default` names no interface, or it names `br-lab`. Connect the host to a network that gives it a default route, then run the command again. Or run `up` without `LAB_UPLINK=1`. If the uplink was on before this `up`, it is still on, with its old rules, and `status` says `The uplink is on`. `up` without `LAB_UPLINK=1` or `down` turns it off. |
| `network.sh up` stops with `LAB_UPLINK must be 0 or 1.` | Set `LAB_UPLINK=1` to turn on the uplink, or leave the variable out to keep it off. See [Turn on the uplink](#turn-on-the-uplink). |
| With the uplink on, a VM gets no answer from the internet | Check first that the lab host itself reaches the internet. If it does, a host firewall may drop the forwarded traffic. Allow it as [Turn on the uplink](#turn-on-the-uplink) says. Or the VM took its lease before the uplink was on, so it has no DNS server. Restart the VM. |
| A script stops with `Not starting ...: this host gives lab VMs ...` | Lab VMs of all lab networks already take the memory or cores that the start needs. `pgrep -a -f '^qemu-system-x86_64 '` lists the QEMU processes. Stop a VM, then start again. [The limit on lab VMs](#the-limit-on-lab-vms) gives the rule. |
| A script stops with `The lab host is held for a timing run by lab network <n>.` | A timing run holds the host. Wait for it to end. If no run uses the host, end the hold with the `down` command that the message names. See [Take the host for a timing run](#take-the-host-for-a-timing-run). |
| A script stops with `LAB_NET must be empty or a number from 0 to 8` or `LAB_EXCLUSIVE must be 0 or 1.` | Give the variable a value that the message allows, or leave it out. |
| `vm.sh` stops with `<disk> has <n> bytes, not LAB_DISK_BYTES=<value>. Delete it, then start the VM again.` | The VM already has a disk of another size. To keep that disk, start the VM with `LAB_DISK_BYTES=<n>`, the size it has, or without the variable. To get the new size, stop the VM, delete the disk image that the message names, and start the VM again with the variable. Deleting the image erases the Windows install on it. See [Run an experiment](#run-an-experiment). |
| A script stops with `LAB_MEM_MIB must be a whole number of MiB` or `LAB_CORES must be a whole number` | Give a value in the range that the message names, or leave the variable out. See [Memory and cores of a VM](#memory-and-cores-of-a-vm). |
| `vm.sh` stops with `LAB_NO_TPM must be 1 or empty` | Set `LAB_NO_TPM=1` to start a UEFI VM without its TPM, or leave the variable out to keep the TPM. See [Run an experiment](#run-an-experiment). |
| `vm.sh` stops with `LAB_DISK_FIRST must be 1 or empty` | Set `LAB_DISK_FIRST=1` to boot the VM from its disk before its network device, or leave the variable out to try the network first. See [Run an experiment](#run-an-experiment). |
| `vm.sh` stops with `LAB_BOOT_ISO names a file that does not exist: <file>` | Give the path of the boot ISO, or leave the variable out to start the VM without a CD drive. See [Run an experiment](#run-an-experiment). |
| `vm.sh` stops with `LAB_DISK_BYTES must be a whole number of bytes that is a multiple of 512` | Give the size in bytes with no suffix, such as `LAB_DISK_BYTES=32000000000` for 32 GB, or leave the variable out. Without it, a new disk gets 64 GiB. See [Run an experiment](#run-an-experiment). |
| `vm.sh` stops with `LAB_BALLOON must be 1 or empty` | Set `LAB_BALLOON=1` to give a UEFI VM a virtio balloon device, or leave the variable out to start the VM without one. See [Run an experiment](#run-an-experiment). |
| `vm.sh` stops with `LAB_BALLOON=1 works only for the UEFI VMs, not for bios.` | Use the variable only with `uefi`, `uefi2023`, `uefi2`, or `uefi3`. Leave it out to start `bios` or `bios2`. See [Run an experiment](#run-an-experiment). |
| `network.sh up` stops with `The uplink works only on the default lab network, 0.` | Turn on the uplink without `LAB_NET`, as [Turn on the uplink](#turn-on-the-uplink) says. |
| A script stops with `Another lab script held the lab lock` | Another `network.sh`, `vm.sh`, or `check.sh` held `/run/lock/deployarr-lab.lock` for 60 seconds. `sudo lslocks -o PID,COMMAND,PATH` shows which process holds it. Wait for it, then run the command again. |

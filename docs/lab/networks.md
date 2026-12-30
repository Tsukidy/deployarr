# Lab networks

This page says how to run several lab networks at once, how to turn on the uplink of the default one, and how to run its DHCP server on the lab host. [Start the lab network](setup.md#4-start-the-lab-network) starts the default lab network, which most runs use.

## Run several lab networks

The lab host can run up to nine lab networks at once, as far as its memory and cores allow. Each lab network holds one experiment. Its VMs, DHCP server, PXE prototype, and captures see no DHCP or PXE packet of another lab network. The rest of the lab guide uses the default lab network, number 0.

### Pick a lab network

The variable `LAB_NET` picks the lab network for every script in `tools/lab/`. Its value is a number from `1` to `8`. Empty, unset, or `0` picks the default lab network, with the values in the rest of the lab guide. Any other value makes each script stop with `LAB_NET must be empty or a number from 0 to 8, not '<value>'.` and exit code 2.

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

The steps follow [Run an experiment by hand](pxe-experiment.md#run-an-experiment-by-hand), with the lab network's own names. The harness takes `LAB_NET` too, as [Run an experiment with the harness](pxe-experiment.md#run-an-experiment-with-the-harness) says. For lab network 1, run the PXE prototype in the namespace `deployarr-lab1`, on `pxe0` with `10.42.0.1`:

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

On the lab host, with 15428 MiB and 6 cores, 3 lab VMs of the default size fit at once and a fourth does not. Up to 6 VMs of `WINPE_MEM_MIB=1024` MiB and 1 core fit, or 4 of them beside 1 VM of the default size. So `lab.conf` defines 6 VMs. The [lab check](setup.md#5-check-the-lab) of all 6 takes every core, so nothing else fits beside it.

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

- the TFTP transfer time runs, such as [TFTP transfer time in the PXE lab](../research/pxe-lab/tftp-transfer-time.md#tftp-transfer-time-in-the-pxe-lab)
- the [M4 check](../roadmap.md#m4-pxe)'s items that measure the time to transfer `boot.wim` and the time each VM takes to load it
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

## Turn on the uplink

The lab bridge has no uplink by default. The uplink lets the VMs reach the internet through the lab host. Only the [M7 check](../roadmap.md#m7-applications) of the `InstallUpdates` step uses it, because a failed Windows Update search fails that step. Run every other check and experiment with the uplink off.

The uplink uses `nft`, which [step 1](setup.md#1-install-the-packages) installs with the `nftables` package.

The uplink works only on the default lab network. `up` with `LAB_UPLINK=1` and another lab network stops with `The uplink works only on the default lab network, 0.` before it changes anything.

Turn on the uplink:

```bash
sudo env LAB_UPLINK=1 tools/lab/network.sh up
```

`sudo` resets the environment, so the variable goes after `sudo env`. With `LAB_UPLINK=1 sudo tools/lab/network.sh up`, the script never sees the variable and leaves the uplink off. With a value that is not `0`, `1`, or empty, `up` stops with `LAB_UPLINK must be 0 or 1.` before it changes anything. An empty value counts as `0`.

With the variable, `up` builds the lab network as in [step 4](setup.md#4-start-the-lab-network), and then it does four more things:

1. It saves `net.ipv4.ip_forward` and `net.ipv4.conf.all.accept_redirects` in `/run/deployarr-lab/uplink-sysctl.conf`, unless an earlier `up` saved them already. So a second `up` keeps the values that the host had before the first.
2. It replaces the nftables table `ip deployarr_lab`, and deletes the table `ip deployarr_lab_isolate` from [step 4](setup.md#4-start-the-lab-network), in one transaction. So a second `up` adds no duplicate rule. The bridge is never without rules either. The isolation table cannot stay while the uplink is on, because a drop in any base chain on the forward hook ends the packet.
3. It turns on `net.ipv4.ip_forward`. The kernel then sets `net.ipv4.conf.all.accept_redirects` to `0`.
4. It starts dnsmasq again with DHCP option 6, unless dnsmasq already runs with it. The option names the DNS servers in `UPLINK_DNS` in `tools/lab/lab.conf`, which are `1.1.1.1` and `9.9.9.9`. The router option stays `10.41.0.1`.

The output shows `dnsmasq options: option:router,10.41.0.1 option:dns-server,1.1.1.1,9.9.9.9`. It ends with a line that starts with `The uplink is on`, and then the table's rules with their counters. `sudo tools/lab/network.sh status` shows the same lines. So does the `network.txt` of a check that runs with the uplink on, as [step 5](setup.md#5-check-the-lab) says.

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

`up` without the variable and `down` both put back the two settings that the first `up` saved. Then, in one transaction, both delete the table `ip deployarr_lab` and add the table `ip deployarr_lab_isolate` from [step 4](setup.md#4-start-the-lab-network) again. `down` then deletes `ip deployarr_lab_isolate`, after it removes the bridge. `up` also restarts dnsmasq without option 6. It ends with a line that starts with `The uplink is off`, a line that starts with `The host forwards no IPv4`, and the rules of `ip deployarr_lab_isolate`.

The uplink loads the kernel's connection tracking and NAT modules, such as `nf_conntrack`, `nf_nat`, `nft_ct`, and `nft_masq`. They stay loaded after the uplink is off, until the host restarts.

A host firewall can drop the forwarded traffic, and the lab's table cannot override that drop. nftables runs every base chain on the forward hook, and a drop in any of them ends the packet. The section `OVERALL EVALUATION OF THE RULESET` in `man nft` of nftables 1.1.6 says so. These two settings drop the traffic:

- ufw, when it is active. On Ubuntu 26.04, `/etc/default/ufw` sets `DEFAULT_FORWARD_POLICY="DROP"`. `sudo ufw status verbose` shows it as `deny (routed)` while forwarding is on, and as `disabled (routed)` while forwarding is off. Allow the lab's traffic with `sudo ufw route allow in on br-lab out on <interface>`. `<interface>` is the device that `ip -4 route show default` names. ufw's default rules already accept the replies.
- Docker, when it turns on IP forwarding itself. It then sets the policy of the iptables `FORWARD` chain to `DROP`, as [Docker with iptables](https://docs.docker.com/engine/network/firewall-iptables/#docker-and-iptables-chains) says. Accept the lab's traffic out with `sudo iptables -I DOCKER-USER -i br-lab -o <interface> -j ACCEPT`. That is the rule in [Allow forwarding between host interfaces](https://docs.docker.com/engine/network/firewall-iptables/#allow-forwarding-between-host-interfaces), with `br-lab` as `src_if` and `<interface>` as `dst_if`. It accepts only the traffic out. To accept the replies too, add `sudo iptables -I DOCKER-USER -m state --state RELATED,ESTABLISHED -j ACCEPT`, the rule in [Restrict external connections to containers](https://docs.docker.com/engine/network/firewall-iptables/#restrict-external-connections-to-containers). It accepts every packet of a connection that another rule accepted already.

To look for another firewall that drops forwarded traffic, look for a `hook forward` chain with `policy drop` in `sudo nft list ruleset`, or for `:FORWARD DROP` in `sudo iptables-save`.

## Run the DHCP server on the lab host

`LAB_HOST_DHCP=1` runs dnsmasq in the lab host's own network stack, bound only to `br-lab`, and makes it send option 60 `PXEClient`. Only the port 67 run of the [M4 check](../roadmap.md#m4-pxe) uses this mode. That run tests deployarr with the setting that skips port 67, beside a DHCP server on the same host ([DHCP](../architecture/pxe.md#dhcp)). Run every other check and experiment without it.

```bash
sudo env LAB_HOST_DHCP=1 tools/lab/network.sh up
```

The variable goes after `sudo env`, because `sudo` resets the environment. An empty value counts as `0`. `up` stops before it changes anything in these cases:

- The value is not `0`, `1`, or empty.
- `LAB_NET` picks another lab network. The mode works only on the default one.
- `LAB_UPLINK=1` is set too. No run needs both.

`up` builds the same network as without the variable, with the namespace and its veth pair, but dnsmasq does not run in the namespace. It hands out the same addresses, and its own address is `10.41.0.1`. `up` and `sudo tools/lab/network.sh status` then show these lines in place of the ones in [step 4](setup.md#4-start-the-lab-network):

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

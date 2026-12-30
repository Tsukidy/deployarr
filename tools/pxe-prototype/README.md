# Run the PXE prototype in the lab

`pxe_prototype.py` is a throwaway proxyDHCP and TFTP server for the PXE lab experiments, issues #27 to #32. It answers PXE clients the way [the PXE design](../../docs/architecture/pxe.md#pxe) describes, and it logs every packet. The lab uses it to choose deployarr's boot chain. The production server is the future `deployarr-pxe` crate, and it shares no code with this tool.

## Requirements

- Linux, with Python 3.10 or later. The tool uses only the standard library.
- Root, because it binds UDP ports 67, 69, and 4011.
- A DHCP server on the lab network that hands out addresses. The prototype never does.
- A PXE client that sends its GUID in option 97. The prototype logs a request without it as `dhcp-ignored` with `reason=no-option-97`. To boot a client that sends none, add `--answer-without-guid`. The replies then carry no option 97, and the `started` line says `answer_without_guid=true`. OVMF's own network stack sends option 97 and needs no flag. A SeaBIOS guest boots from QEMU's iPXE ROM. These facts decide whether that ROM sends option 97:
  - In a SeaBIOS guest, the iPXE ROM in ipxe-qemu 1.21.1+git-20220113.fbbdc3926, the version the measurements below used, finds the SMBIOS UUID only through the 32-bit SMBIOS entry point, `_SM_`. Its BIOS code never looks for the 64-bit entry point, `_SM3_` (`bios_find_smbios` and `find_smbios_entry` in iPXE `fbbdc3926`). Without a 32-bit entry point, that ROM sends no option 97.
  - The lab's ipxe-qemu, 1.21.1+git-20250829.969ce2c55 ([Versions](../../docs/research/pxe-lab/single-stage-chain.md#versions)), also looks for the 64-bit entry point. Its BIOS code tries the 32-bit entry point first and the 64-bit one next ([`bios_find_smbios`](https://github.com/ipxe/ipxe/blob/969ce2c55/src/arch/x86/interface/pcbios/bios_smbios.c#L100-L112), [`bios_find_smbios3`](https://github.com/ipxe/ipxe/blob/969ce2c55/src/arch/x86/interface/pcbios/bios_smbios.c#L70-L92) in iPXE `969ce2c55`). The lab measured this ROM with QEMU 10.2.1 and SeaBIOS 1.17.0 ([iPXE option 97 in the PXE lab](../../docs/research/pxe-lab/ipxe-option-97.md#result)). On `-machine pc` and `-machine q35`, the guest had only a 32-bit entry point, and the ROM sent option 97 in its DISCOVER, its lease REQUEST, and its boot file REQUEST. On `-machine pc,smbios-entry-point-type=64`, the guest had only a 64-bit entry point, and the ROM sent option 97 in all three too.
  - QEMU machine types 8.1 and 8.2 give a SeaBIOS guest only a 64-bit entry point. In QEMU 8.1 and 8.2, `pc` and `q35` name such machine types. QEMU starts `pc` when the command has no `-machine`. On Ubuntu 24.04, `pc` and `q35` name `pc-i440fx-noble` and `pc-q35-noble`, which behave the same. With no `-machine`, Ubuntu 24.04's QEMU starts `pc-i440fx-noble-v2` instead. Ubuntu's patches build it on the same 8.2 options, so it should also give only a 64-bit entry point (inferred, not measured). Machine types 8.0 and older give a 32-bit entry point. QEMU 10.2.1 keeps these defaults for machine types 8.2, 8.1, and 8.0 ([`hw/i386/pc_piix.c:499-536`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_piix.c#L499-L536), [`hw/i386/pc_q35.c:433-468`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_q35.c#L433-L468)).
  - In QEMU's source, machine types 9.0 and later default to `smbios-entry-point-type=auto` (QEMU commit `2c7c45b3d0ba`). That setting gives a 32-bit entry point when the 32-bit tables can describe the VM. Otherwise it gives a 64-bit one. QEMU 10.2.1 still does this ([`hw/i386/pc.c:1769`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc.c#L1769), [`hw/smbios/smbios.c:1215-1239`](https://github.com/qemu/qemu/blob/v10.2.1/hw/smbios/smbios.c#L1215-L1239)). In QEMU 10.2.1, the version the lab runs, `pc` and `q35` name the 10.2 machine types ([`hw/i386/pc_piix.c:409-410`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_piix.c#L409-L410), [`:446`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_piix.c#L446), [`hw/i386/pc_q35.c:346-347`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_q35.c#L346-L347), [`:382`](https://github.com/qemu/qemu/blob/v10.2.1/hw/i386/pc_q35.c#L382)). SeaBIOS at `rel-1.17.0` installs the entry point that QEMU gives it ([`src/fw/biostables.c:606-631`](https://github.com/coreboot/seabios/blob/rel-1.17.0/src/fw/biostables.c#L606-L631)). On the lab host, `qemu-system-x86_64 -machine help` lists `pc` and `q35` as aliases of `pc-i440fx-10.2` and `pc-q35-10.2`. With their default setting, `auto`, each gave the lab's SeaBIOS guest only a 32-bit entry point, and the lab's ROM sent option 97 ([iPXE option 97 in the PXE lab](../../docs/research/pxe-lab/ipxe-option-97.md#result)). Nobody has measured the `fbbdc3926` ROM on machine types 9.0 and later.
  - Either of two settings makes the `fbbdc3926` ROM send option 97. One is the machine property `smbios-entry-point-type=32`, as in `-machine pc,smbios-entry-point-type=32`. The [lab](../../docs/lab/vm-options.md#cpu-model-and-firmware-settings) uses it for its SeaBIOS VM. The other is a machine type of 8.0 or older, as in `-machine pc-i440fx-8.0` or `-machine pc-q35-8.0`.
  - Under libvirt, the machine type goes in the `machine` attribute of `<os><type>`, as in `<type arch='x86_64' machine='pc-i440fx-8.0'>hvm</type>`. Libvirt's domain XML has no element for `smbios-entry-point-type`. The `<qemu:commandline>` passthrough can add it as two arguments, `<qemu:arg value='-machine'/>` and `<qemu:arg value='smbios-entry-point-type=32'/>`. The passthrough works only when the `<domain>` element declares the `qemu` namespace with `xmlns:qemu='http://libvirt.org/schemas/domain/qemu/1.0'`. Libvirt's documentation calls the passthrough unsupported. Libvirt marks a domain that uses it as tainted with `custom-argv`.
  - The guest needs an SMBIOS UUID. Without `-uuid`, QEMU gives the guest an all-zero UUID. The ROM then sends that UUID in option 97. Libvirt always passes `-uuid`.
  - The `fbbdc3926` measurements used QEMU 8.2.2, SeaBIOS 1.16.3, ipxe-qemu 1.21.1+git-20220113.fbbdc3926 with the `pxe-e1000.rom` and `efi-e1000.rom` images, and libvirt 10.0.0, all from Ubuntu 24.04. Issue #71 holds the probes and the source citations. On the lab's versions, the lab's own SeaBIOS VM, on `pc` with `smbios-entry-point-type=32`, sent option 97 in the [single-stage chain run](../../docs/research/pxe-lab/single-stage-chain.md#dhcp-1).

## Fill the TFTP root

The prototype serves files from one folder. It ignores case and accepts `/` or `\` in a requested path, so the names on disk can have any case. It follows symbolic links.

| Path under the root | Source |
| --- | --- |
| `boot\x64\bootmgfw.efi` | `Windows\Boot\EFI\bootmgfw.efi` in the boot image |
| `boot\x64\wdsmgfw.efi`, `boot\x64\wdsnbp.com`, `boot\x64\pxeboot.n12` | `Windows\Boot\PXE` in the boot image |
| `boot\uefi.bcd`, `boot\bios.bcd` | The BCD stores from #26 |
| `bootmgr.exe`, `boot.sdi`, `boot.wim`, and the fonts | Wherever the boot programs and the BCD ask for them. Read the paths from the `tftp-received` log lines. |

The first two rows are fixed in `BOOT_TABLE` in `policy.py`. The BCD paths in the third row are the defaults of `--bcd-uefi` and `--bcd-bios`.

The prototype sends every file as raw bytes, whatever transfer mode the request names. Boot programs ask for `octet`. The `tftp` command asks for `netascii` unless you pass `-m binary`, and it then changes line endings in the file it saves. So check a file by hand with `tftp -m binary`.

Never commit these files. They are Microsoft files, and the repository does not hold them.

## Share port 67 with dnsmasq

Before you start the prototype, check how the lab's DHCP server holds UDP port 67:

```bash
sudo ss -ulpn 'sport = :67'
```

- libvirt's dnsmasq shows `0.0.0.0%<bridge>:67`. It needs no change.
- A standalone dnsmasq that shows `0.0.0.0:67` is in its default mode. No second program can share the port in that mode, and dnsmasq fails to start if the prototype already holds it. Add `bind-interfaces` or `bind-dynamic`, and exactly one `interface=<lab bridge>` line, to its config. Restart it. Its log then says `DHCP, sockets bound exclusively to interface <bridge>`.

This was measured with dnsmasq 2.91 on Linux 6.18. In those modes, both programs receive every broadcast DISCOVER whichever starts first, and dnsmasq keeps its unicast lease renewals.

If port 67 still cannot be shared, pass `--dhcp-ports 4011`. The prototype then serves the second stage, but it never sends an OFFER, so #31 cannot run.

`--interface` names the lab bridge, and `--server-ip` is one of the bridge's addresses. The prototype ignores DHCP requests that arrive on any other interface, and it sends every DHCP reply through the bridge, from that address. It logs an ignored request as `dhcp-ignored` with `reason=other-interface`.

On the default lab network, `--interface` is `br-lab` and the prototype runs in the lab host's network stack. On another lab network, the prototype runs in that network's namespace, with `sudo ip netns exec deployarr-lab<n>`, and `--interface` is `pxe0`, a veth end joined to the network's bridge. [Run several lab networks](../../docs/lab/networks.md#run-several-lab-networks) gives the commands and addresses.

On port 67 the prototype answers a DISCOVER, and a REQUEST only when it carries option 250. It does not answer the broadcast REQUEST with which a PC accepts the DHCP server's lease. It logs that REQUEST as `dhcp-ignored` with `reason=lease-request`. An ACK to it made OVMF decline its lease and stop with `PXE-E07`, because the prototype and dnsmasq share one address and the ACK has no client address. The PXE REQUEST that gets the boot file arrives on port 4011.

## Run an experiment

Every command needs the address of the lab bridge, the bridge name, the TFTP root, and the chain. Stop the prototype with Ctrl-C. Each command runs Python with `-B`, so a run as root writes no `__pycache__` folder owned by root into the checkout.

Single stage, for #27. The first ACK names the boot manager and carries option 252:

```bash
sudo python3 -B pxe_prototype.py --server-ip 192.168.100.1 --interface virbr1 --root /srv/pxe --chain single --log-file single.log
```

Two stages, for #28. The first ACK names the WDS network boot program and carries option 250. The `dhcp-received` line of the second request shows its port and its option 250 sub-options:

```bash
sudo python3 -B pxe_prototype.py --server-ip 192.168.100.1 --interface virbr1 --root /srv/pxe --chain two-stage --log-file two-stage.log
```

The log cannot show a second request that goes by unicast to port 67. While dnsmasq shares the port, the kernel gives every unicast datagram for port 67 to dnsmasq alone, and dnsmasq answers it with a NAK. Record the bridge as well, and read the second request from the capture:

```bash
sudo tcpdump -i virbr1 -w second.pcap 'udp port 67 or udp port 68 or udp port 4011'
```

Another BCD store, for #29. Put it in the root and name it with `--bcd-uefi` or `--bcd-bios`. The `started` line shows both BCD paths:

```bash
sudo python3 -B pxe_prototype.py --server-ip 192.168.100.1 --interface virbr1 --root /srv/pxe --chain single --bcd-uefi 'boot\nopath.bcd' --log-file nopath.log
```

Transfer timing, for #30. Each `transfer-finished` line gives the file, its size, the block size, the window size, and the seconds from the request to the last ACK. Its `options` field holds what the client asked for. Its `blksize` and `windowsize` fields hold the values the transfer used, after the prototype clamps them to 32768 and 32:

```bash
sudo python3 -B pxe_prototype.py --server-ip 192.168.100.1 --interface virbr1 --root /srv/pxe --chain single --no-block-log --log-file timing.log
```

```bash
grep transfer-finished timing.log
```

OFFER without option 43, for #31. Every OFFER the prototype sends has no option 43 and no boot file. Use either chain, keep port 67 in `--dhcp-ports`, and check that the `started` line lists `67` under `dhcp_ports`. The firmware accepted the OFFER if a REQUEST from the same MAC address follows on port 4011.

Another set of boot files, for #32. Put them in a second folder with the same layout and name it with `--root`:

```bash
sudo python3 -B pxe_prototype.py --server-ip 192.168.100.1 --interface virbr1 --root /srv/pxe-2023 --chain two-stage --log-file ca2023.log
```

## Read the log

Each line is one event: a UTC time in milliseconds, the event name, then `key=value` fields.

| Event | Meaning |
| --- | --- |
| `started` | What the run tests: the chain, the interface, the ports bound, the BCD paths, and the TFTP limits |
| `dhcp-received` | A DHCP packet, with its option 250 decoded when it has one |
| `dhcp-sent` | The OFFER or ACK, with the firmware type, the chain step, the boot file, and option 250 or option 252 |
| `dhcp-ignored` | A packet that got no reply, with the reason, such as `lease-request`, `no-option-97`, or `other-interface` |
| `tftp-received`, `tftp-sent` | Every TFTP packet. `--no-block-log` leaves out the DATA and ACK lines |
| `send-failed` | A reply that the kernel refused to send, with its error |
| `tftp-ignored` | A packet that got no answer: a repeated request for a transfer that is running, a packet from an unknown port, or a packet that the client of a running transfer should not send |
| `transfer-finished` | One line per transfer, with the outcome `complete`, `timeout`, `client-error`, `stopped`, or `error` |
| `internal-error` | A bug in the prototype. The server keeps running, and the transfer that hit it ends with the outcome `error`. |

The names of the option 250 sub-options in the log are inferred from WDS header names. Codes 1 to 9 and 11 to 16 have names, from `WdsBp.h`. Any other code shows as `unknown(<code>)`. A `0xFF` byte where a code would start ends the sub-options and shows as `end(255)`. Bytes that hold no sub-option, such as those after `end(255)`, show as `unparsed=`.

The DATA and ACK lines cost time, and they cost the most with a window. These are the medians of 5 runs each for a 64 MiB file, sent over loopback to a Python client with `blksize` 1456, on a cloud VM with 4 CPUs:

| Window size | With the lines | With `--no-block-log` |
| --- | --- | --- |
| 1 | 2.47 seconds | 2.26 seconds |
| 8 | 1.55 seconds | 0.46 seconds |

With the lines, the server's CPU time equals the transfer time, so writing the lines sets the speed. Use `--no-block-log` when you time transfers for #30.

## Differences from ConfigMgr

The reply layout follows `sccmpxe.exe` from ConfigMgr 2509. The prototype differs in these ways:

- It pads every reply to 300 bytes, the BOOTP minimum. `sccmpxe` does not pad, so its OFFER is 280 bytes.
- It zeros `sname` in every reply and `file` in an OFFER. `sccmpxe` echoes the request's bytes.
- It answers a second request whose option 250 has no sub-option 1. `sccmpxe` drops that request.
- It picks the second-stage boot file from option 93, through `_FIRMWARE_BY_ARCH` in `policy.py`. `sccmpxe` picks it from option 250 sub-option 1, as the [ConfigMgr 2509 reference](../../docs/research/configmgr-2509.md#two-stage-boot-chain) says. A BIOS PC sends option 93 = 0 whatever its CPU, so only sub-option 1 tells x64 from x86.
- On port 67 it does not answer a REQUEST that has no option 250. `sccmpxe` handles a REQUEST the same way on both ports.
- With `--answer-without-guid` it answers a request that has no option 97. `sccmpxe` drops that request.
- It never sends option 243, which holds ConfigMgr's variables file and key.
- It always sends the zero-touch replies. It has no order lookup, no `abortpxe.com`, and no key prompt.

## Run the tests

```bash
cd tools/pxe-prototype && python3 -m unittest
```

The tests use loopback and unprivileged ports. `reference.py` builds the requests and decodes the replies. It imports nothing from the tool.

`test_lab.py` needs root, Python 3.12 or later, and the `ip` command, and it is skipped without them. It builds two network namespaces shaped like the lab: a bridge whose port 67 a second socket shares the way dnsmasq does, a PC with no address, and a default route through another link. It checks that the OFFER reaches the PC as a broadcast on the bridge, and that the other socket keeps every unicast to port 67.

```bash
cd tools/pxe-prototype && sudo python3 -B -m unittest test_lab
```

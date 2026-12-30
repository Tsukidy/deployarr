# VM options

This page is the reference for the `LAB_*` variables that change a VM that `tools/lab/vm.sh` starts, and for the CPU and firmware settings of every VM. [Start the VM](pxe-experiment.md#start-the-vm) says how to start a VM and open its screen. [Pick a lab network](networks.md#pick-a-lab-network) describes `LAB_NET`, which every lab script reads. [Where the install lives](m1-m2-runs.md#where-the-install-lives) describes `LAB_DIR`, the folder that holds the VMs' folders.

## CPU model and firmware settings

The VMs use the host's CPU model, because QEMU's default model lacks processor features that Windows 11 requires (#75). The SeaBIOS VM runs with `smbios-entry-point-type=32`. On the lab's versions, its iPXE ROM sends option 97 without that property too, and also when the guest has only a 64-bit SMBIOS entry point ([iPXE option 97 in the PXE lab](../research/pxe-lab/ipxe-option-97.md#result)). The property stays for the older ROM in ipxe-qemu 1.21.1+git-20220113.fbbdc3926, from Ubuntu 24.04, which sends option 97 only with a 32-bit entry point (#56). OVMF sends option 97 too ([DHCP](../architecture/pxe.md#dhcp)), so no lab VM sends a PXE request without option 97, and the lab does not test the reply to such a request. The UEFI VMs use a virtio network card with no option ROM, so OVMF's own PXE client runs with Secure Boot on.

## `LAB_BALLOON`

To give a UEFI VM a virtio balloon device, set `LAB_BALLOON=1`:

```bash
LAB_BALLOON=1 tools/lab/vm.sh uefi
```

The script then adds `-device virtio-balloon-pci` to the QEMU command line, and it prints `LAB_BALLOON=1, so uefi runs with a virtio-balloon-pci device.` The [M6 check](../roadmap.md#m6-drivers) needs the device, and the `Balloon` packages of [The virtio drivers](windows-files.md#the-virtio-drivers) hold its driver. The variable works for `uefi`, `uefi2023`, `uefi2`, and `uefi3`. For `bios` and `bios2`, the script stops with exit code 2 before it creates or starts anything, and it prints a line that names the VM, such as `LAB_BALLOON=1 works only for the UEFI VMs, not for bios.` The M6 check runs on a UEFI VM, because only the UEFI VMs have a virtio network device. Unset or empty, the variable changes nothing, so the M1 to M5 VMs keep their devices. Any other value stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_BALLOON must be 1 or empty, not '<value>'.` The harness unsets the variable, and the [lab check](setup.md#5-check-the-lab) does not pass it to its VMs, so their VMs get no balloon device. In the [lab run of #821](https://github.com/Tsukidy/deployarr/issues/821), Windows 11 26300.9457 on a copy of the M1 VM listed the device as `PCI\VEN_1AF4&DEV_1002&SUBSYS_00051AF4&REV_00` with the variable set, and no balloon device without it.

## `LAB_NO_TPM`

To start a UEFI VM without its TPM, set `LAB_NO_TPM=1`:

```bash
LAB_NO_TPM=1 tools/lab/vm.sh uefi
```

The script then starts no `swtpm` and gives QEMU no TPM device, and it prints a line that says so. It leaves the TPM state in `~/deployarr-lab/uefi/tpm` as it is, so the next start without the variable gets the same TPM back. The variable works for `uefi`, `uefi2023`, `uefi2`, and `uefi3`, and changes nothing for `bios` and `bios2`, which have no TPM. The BitLocker check of [M7](../roadmap.md#m7-applications) uses it to run the sequence on a PC with no TPM.

Unset or empty, the variable keeps the TPM. Any other value, `0` included, stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_NO_TPM must be 1 or empty, not '<value>'.` The script checks the value for `bios` and `bios2` too.

## `LAB_DISK_FIRST`

`vm.sh` gives each VM's network device `bootindex=1` and its disk `bootindex=2`, so the firmware tries the network first. To try the disk first, set `LAB_DISK_FIRST=1`:

```bash
LAB_DISK_FIRST=1 tools/lab/vm.sh uefi
```

The script then gives the disk `bootindex=1` and the network device `bootindex=2`, and it prints `LAB_DISK_FIRST=1, so uefi boots from its disk before its network device.` A UEFI VM whose disk holds Windows then starts Windows Boot Manager with no network boot attempt first. In the lab run of #801 on the M1 VM, Windows Boot Manager was the first boot entry in `serial.log`, and Windows logged event 6005 about 16 seconds after the start. Each boot of the [M1 check of #658](../research/m1-check-windows-11-26300.9457.md#timeline) took 4 min 21 s to 4 min 25 s, with the network first. Both values stay above 0, so a CD that the extra QEMU arguments give `bootindex=0`, as in [Start Setup](m1-m2-runs.md#start-setup), still comes first. In the same run, the Windows CD at `bootindex=0` came first beside `LAB_DISK_FIRST=1`. Its prompt timed out with no key pressed, and Windows Boot Manager then started from the disk with no network boot attempt.

Unset or empty, the variable changes nothing. Any other value stops the script with exit code 2 before it creates or starts anything, and the script prints `LAB_DISK_FIRST must be 1 or empty, not '<value>'.` The variable leaves nothing behind, so the next start without it tries the network first again. In the same run, a start without it tried the four network boot entries before Windows Boot Manager again, and logged event 6005 about 4 min 23 s after the start. At every boot, OVMF rewrites its `BootOrder` variable from QEMU's `bootindex` values. In upstream OVMF at tag `edk2-stable202511`, [`PlatformBootManagerAfterConsole`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/PlatformBootManagerLib/BdsPlatform.c#L1711) calls [`SetBootOrderFromQemu`](https://github.com/tianocore/edk2/blob/edk2-stable202511/OvmfPkg/Library/QemuBootOrderLib/QemuBootOrderLib.c#L2172). The patches of the lab host's Ubuntu package, `ovmf 2025.11-3ubuntu7.3`, were not checked. `vm.sh` reads the variable for every VM name. The lab run confirmed the new boot order on the `uefi` VM only. For the other VMs, only the tests in `tools/lab/test_vm.py` cover it, so their boot order is inferred, not run. The harness unsets the variable, and the [lab check](setup.md#5-check-the-lab) does not pass it to its VMs, so their VMs keep the network first.

## `LAB_BOOT_ISO`

To start a VM with a boot ISO, set `LAB_BOOT_ISO` to the file:

```bash
LAB_BOOT_ISO=$HOME/deployarr-boot.iso tools/lab/vm.sh uefi
```

The script then gives the VM the ISO as a CD drive. The disk gets `bootindex=1`, the CD `bootindex=2`, and the network device `bootindex=3`, with or without `LAB_DISK_FIRST=1`. The script prints `LAB_BOOT_ISO=<file>, so uefi boots from its disk first, then the ISO, and its network device last.`

The ISO sits behind the disk because deployarr's boot ISO starts with no key press. An empty disk falls through to the ISO, which starts WinPE. After WinPE applies the image, the restart starts Windows from the disk. With the CD ahead of the disk, the restart would start WinPE again. The network device comes last because its boot attempts take minutes. In the [lab run of #633](../research/windows-11-26300.9457-virtio-win-0.1.302-install.md#the-firmwares-boot-order-after-the-install), the CD came first and the disk last, and every boot of the installed VM waited for the four network entries. No lab run has started a VM with this variable yet, so how the firmware follows the order is inferred, and only the tests in `tools/lab/test_vm_boot_iso.py` cover it.

The variable works for every VM. If the file does not exist, the script stops with exit code 2 before it creates or starts anything, and it prints `LAB_BOOT_ISO names a file that does not exist: <file>`. Unset or empty, the variable changes nothing. The CD drive sits on the IDE bus `ide.0`, so a CD that you add with extra QEMU arguments needs another bus, such as `ide.1`. The harness unsets the variable, and the [lab check](setup.md#5-check-the-lab) does not pass it to its VMs.

## `LAB_DISK_BYTES`

`vm.sh` creates a VM's disk image, `disk.qcow2` in the VM's folder, with 64 GiB the first time the VM starts. To give a VM a disk of another size, stop the VM, delete its disk image, and start it with `LAB_DISK_BYTES` set to the size in bytes. The 32 GB disk runs of the [M3 check](../roadmap.md#m3-bare-metal-deployment-from-boot-media) use 32,000,000,000 bytes, which is 32 GB in the [readiness check](../architecture/readiness-check.md#readiness-check)'s unit of 10^9 bytes:

```bash
rm ~/deployarr-lab/bios/disk.qcow2
```

```bash
LAB_DISK_BYTES=32000000000 tools/lab/vm.sh bios
```

Give the size in bytes, not with a suffix. `qemu-img` reads `32G` as 32 GiB, which is larger than 32 GB. The script accepts only a whole number that is a multiple of 512, and it prints a line with the size. It creates the disk only when none exists, so start the VM with the same variable for the rest of the run. If the disk that exists has another size than `LAB_DISK_BYTES`, the script stops and says so. The variable works for every VM. Deleting the disk image erases the Windows install on it, and leaves the VM's firmware variables and TPM state as they are.

To go back to 64 GiB, stop the VM, delete its disk image again, and start it without `LAB_DISK_BYTES`. Resetting the VM's folder, as [Reset a VM](#reset-a-vm) says, also brings back the 64 GiB disk.

## Memory and cores of a VM

`vm.sh` starts a VM with 4096 MiB of memory and 2 cores, the values of `VM_MEM_MIB` and `VM_CORES` in `lab.conf`. That is the size of a VM that finishes a deployment, as the [Test lab](../roadmap.md#test-lab) section asks, so keep it for such a VM. A VM that only boots WinPE needs less.

### `LAB_MEM_MIB` and `LAB_CORES`

To start a VM with another size, set `LAB_MEM_MIB` to its memory in MiB and `LAB_CORES` to its core count:

```bash
LAB_MEM_MIB=2048 LAB_CORES=1 tools/lab/vm.sh uefi2
```

Each variable works alone, and for every VM and lab network, except in a [harness run](pxe-experiment.md#run-an-experiment-with-the-harness), which unsets both and starts its VM at the default size. Unset or empty, it leaves the default. `LAB_MEM_MIB` takes a whole number from 512 to 65536, and `LAB_CORES` one from 1 to 16, with no leading zero and no unit. Any other value stops the script with exit code 2 before it creates anything, with one line for each bad value:

```text
LAB_MEM_MIB must be a whole number of MiB from 512 to 65536, not '4G'.
LAB_CORES must be a whole number from 1 to 16, not '0'.
```

When a variable is set, the script prints the size it uses, such as `LAB_MEM_MIB=2048, so uefi2 runs with 2048 MiB of memory.` and `LAB_CORES=1, so uefi2 runs with 1 core.` The range catches typos only. Whether the host has room for the VM is [The limit on lab VMs](networks.md#the-limit-on-lab-vms).

The lab check starts its VMs with `WINPE_MEM_MIB` and `WINPE_CORES` from `lab.conf` instead, because they only network-boot. [5. Check the lab](setup.md#5-check-the-lab) says how to give it another size.

### Memory for WinPE-only runs

The lab measured the smallest memory with which each VM type boots WinPE over the network. Each VM ran with 1 core and PXE-booted the lab's `boot.wim` from `~/deployarr-lab/tftp/2023`, 572,691,590 bytes, through the single-stage chain, to the WinPE shell. `uefi2` and `uefi3` have the same firmware and keys as `uefi`, so they count as the `uefi` type, and `bios2` counts as the `bios` type.

The lab tried 2048, 1536, 1024, and 768 MiB, from large to small, and booted the three types at once at each size. Each run was set to end after 420 seconds. At 768 MiB the UEFI VMs powered themselves off after about 70 seconds, as the table says.

| VM type | 2048 MiB | 1536 MiB | 1024 MiB | 768 MiB |
| --- | --- | --- | --- | --- |
| `uefi` | WinPE shell | WinPE shell | WinPE shell | Boot manager error `0xc0000017`, "There isn't enough memory available to create a ramdisk device". The VM powers itself off about 60 seconds later. |
| `uefi2023` | WinPE shell | WinPE shell | WinPE shell | The same as `uefi` |
| `bios` | WinPE shell | WinPE shell | WinPE shell | `boot.wim` loads, then WinPE stops with the stop code `WIN32K_CRITICAL_FAILURE (0x164)`. The VM restarts and boots from the network again, in a loop. |

The smallest size that reached the WinPE shell is 1024 MiB for each type, so `lab.conf` sets `WINPE_MEM_MIB=1024`. No size below 768 MiB was tried. Then the four VMs PXE-booted at once, each with 1024 MiB and 1 core, and all four showed the WinPE shell at the same time. The lab host ran the measurement on 2026-12-22, with 6 CPUs, 15428 MiB of `MemTotal`, and QEMU 10.2.1. The UEFI error names the RAM disk that holds `boot.wim`, so measure again after a change to `boot.wim`.

## Reset a VM

To reset a VM, stop it and delete its folder, such as `~/deployarr-lab/uefi`, or `~/deployarr-lab/lab<n>/uefi` in lab network `<n>`. That removes its disk, its firmware variables, and its TPM state. The next start creates them again.

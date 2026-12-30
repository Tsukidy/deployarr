# PXE lab guide

The lab guide says how to build the PXE lab and how to run checks and experiments in it. Its pages are in `docs/lab/`. The [Test lab](roadmap.md#test-lab) section of the roadmap says what the lab must provide.

## Pages

Read a page by outline first and then by section. A how-to for the lab runs of another milestone gets its own page here, with a line in this list.

- [Set up the PXE lab](lab/setup.md) gives the VMs, what the lab host needs, and the steps that install the packages, start the lab network, and check the lab.
- [Get the Windows files](lab/windows-files.md) says how to get the Windows 11, Windows 10, and Windows Server images and the virtio drivers, and how to build the TFTP folders.
- [VM options](lab/vm-options.md) describes the `LAB_*` variables that change a VM, the CPU and firmware settings of the VMs, and how to reset a VM.
- [Lab networks](lab/networks.md) covers several lab networks at once, the limit on lab VMs, timing runs, the uplink, and the DHCP server on the lab host.
- [Run a PXE experiment](lab/pxe-experiment.md) says how to run a PXE experiment by hand or with the harness, and how to check its capture.
- [Run the M1 and M2 checks](lab/m1-m2-runs.md) says how to install Windows 11 on a VM, put the agent on it, run the server on the lab host, and carry files out of the VM.
- [Troubleshooting](lab/troubleshooting.md) lists each fault of the lab with its cause and fix.

## Old anchors

The guide was one page, and issues and old comments link to its anchors. This table gives the page that now holds each of them. `python3 tools/doc_section.py docs/lab-setup.md <anchor>` reads the table and prints the section from its page. The variables of `vm.sh`, such as `LAB_DISK_BYTES`, were under `run-an-experiment` too, and [VM options](lab/vm-options.md) now holds them, with the steps that reset a VM. The steps that check a capture were there as well, and [Check and commit a capture](lab/pxe-experiment.md#check-and-commit-a-capture) now holds them.

| Old anchor | Page |
| --- | --- |
| `set-up-the-pxe-lab` | [Set up the PXE lab](lab/setup.md#set-up-the-pxe-lab) |
| `what-you-need` | [Set up the PXE lab](lab/setup.md#what-you-need) |
| `1-install-the-packages` | [Set up the PXE lab](lab/setup.md#1-install-the-packages) |
| `2-get-the-repository` | [Set up the PXE lab](lab/setup.md#2-get-the-repository) |
| `3-create-the-secure-boot-keys-for-the-2023-vm` | [Set up the PXE lab](lab/setup.md#3-create-the-secure-boot-keys-for-the-2023-vm) |
| `4-start-the-lab-network` | [Set up the PXE lab](lab/setup.md#4-start-the-lab-network) |
| `run-the-dhcp-server-on-the-lab-host` | [Lab networks](lab/networks.md#run-the-dhcp-server-on-the-lab-host) |
| `5-check-the-lab` | [Set up the PXE lab](lab/setup.md#5-check-the-lab) |
| `6-get-the-windows-files` | [Get the Windows files](lab/windows-files.md#get-the-windows-files) |
| `the-windows-10-and-windows-server-images` | [Get the Windows files](lab/windows-files.md#the-windows-10-and-windows-server-images) |
| `the-virtio-drivers` | [Get the Windows files](lab/windows-files.md#the-virtio-drivers) |
| `7-report-the-result` | [Set up the PXE lab](lab/setup.md#7-report-the-result) |
| `run-an-experiment` | [Run a PXE experiment](lab/pxe-experiment.md#run-an-experiment-by-hand) |
| `run-an-experiment-with-the-harness` | [Run a PXE experiment](lab/pxe-experiment.md#run-an-experiment-with-the-harness) |
| `memory-and-cores-of-a-vm` | [VM options](lab/vm-options.md#memory-and-cores-of-a-vm) |
| `memory-for-winpe-only-runs` | [VM options](lab/vm-options.md#memory-for-winpe-only-runs) |
| `turn-on-the-uplink` | [Lab networks](lab/networks.md#turn-on-the-uplink) |
| `run-several-lab-networks` | [Lab networks](lab/networks.md#run-several-lab-networks) |
| `pick-a-lab-network` | [Lab networks](lab/networks.md#pick-a-lab-network) |
| `start-and-stop-a-lab-network` | [Lab networks](lab/networks.md#start-and-stop-a-lab-network) |
| `run-an-experiment-on-a-lab-network` | [Lab networks](lab/networks.md#run-an-experiment-on-a-lab-network) |
| `how-the-lab-networks-stay-apart` | [Lab networks](lab/networks.md#how-the-lab-networks-stay-apart) |
| `the-limit-on-lab-vms` | [Lab networks](lab/networks.md#the-limit-on-lab-vms) |
| `take-the-host-for-a-timing-run` | [Lab networks](lab/networks.md#take-the-host-for-a-timing-run) |
| `install-windows-11-on-the-m1-vm` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#install-windows-11-on-the-m1-vm) |
| `start-setup` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#start-setup) |
| `run-setup` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#run-setup) |
| `get-through-the-out-of-box-experience` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#get-through-the-out-of-box-experience) |
| `set-the-time-zone-to-utc` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#set-the-time-zone-to-utc) |
| `install-netkvm` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#install-netkvm) |
| `start-the-vm-after-the-install` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#start-the-vm-after-the-install) |
| `where-the-install-lives` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#where-the-install-lives) |
| `put-the-agent-and-its-task-sequence-on-the-m1-vm` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#put-the-agent-and-its-task-sequence-on-the-m1-vm) |
| `get-the-agent-build` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#get-the-agent-build) |
| `make-the-media` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#make-the-media) |
| `attach-the-media-and-copy-the-files` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#attach-the-media-and-copy-the-files) |
| `run-the-server-on-the-lab-host-and-point-the-m1-vms-agent-at-it` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#run-the-server-on-the-lab-host-and-point-the-m1-vms-agent-at-it) |
| `get-the-server-build` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#get-the-server-build) |
| `start-the-server-on-the-lab-host` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#start-the-server-on-the-lab-host) |
| `save-the-sequence-its-content-and-the-vms-record` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#save-the-sequence-its-content-and-the-vms-record) |
| `open-the-ui` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#open-the-ui) |
| `copy-the-agent-and-its-config-file-to-the-vm` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#copy-the-agent-and-its-config-file-to-the-vm) |
| `register-the-agent` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#register-the-agent) |
| `carry-files-out-of-the-m1-vm` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#carry-files-out-of-the-m1-vm) |
| `make-the-transfer-disk` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#make-the-transfer-disk) |
| `attach-the-transfer-disk` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#attach-the-transfer-disk) |
| `copy-the-files-and-turn-bitlocker-off` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#copy-the-files-and-turn-bitlocker-off) |
| `read-the-files-on-the-host` | [Run the M1 and M2 checks](lab/m1-m2-runs.md#read-the-files-on-the-host) |
| `troubleshooting` | [Troubleshooting](lab/troubleshooting.md#troubleshooting) |

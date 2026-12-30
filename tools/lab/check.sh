#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Checks the PXE lab and collects the evidence in one zip.
# See docs/lab/setup.md.
#
# It checks that the host's CPU has the processor features that Windows 11
# needs, because the VMs run with -cpu host under KVM. It checks under TCG
# too, where the VMs do not see the host's CPU.
#
# It checks that every package that step 1 of docs/lab/setup.md installs is
# installed. tools/lab/packages.txt lists them.
#
# It boots each lab VM to its network boot while the PXE prototype runs, and
# checks that:
# - the VM gets an address from the lab's dnsmasq
# - its PXE DISCOVER carries option 93 and option 97, with the VM's UUID
# - the PXE prototype answers it on port 4011
# - a UEFI VM refuses an unsigned boot program, so Secure Boot is on
#
# Usage: sudo [env LAB_NET=<n>] tools/lab/check.sh [uefi] [uefi2023] [bios] [uefi2] [uefi3] [bios2]
# Run "sudo tools/lab/network.sh up" first. LAB_CHECK_SECONDS sets how long
# each VM runs, 60 by default. With no VM names, the check boots all six
# VMs. Each VM gets the memory and cores that WINPE_MEM_MIB and WINPE_CORES in
# lab.conf set, because it only network-boots. LAB_MEM_MIB and LAB_CORES, given
# through sudo env, set another size for every VM. The check stops on a value
# outside 512 to 65536 MiB or 1 to 16 cores, before it starts anything.
# It needs $LAB_DIR/OVMF_VARS_4M.win23.fd only when it boots uefi2023.
# It writes its evidence folder and zip to $LAB_DIR/checks, or to the folder
# that LAB_CHECK_OUT names, given through sudo env as an absolute path. It
# creates that folder when it is missing, and stops on a relative path
# before it starts anything.
# LAB_NET=<n> checks lab network <n>, whose PXE prototype runs in that
# network's namespace. The check refuses to start when the host has no room
# for its VMs, or while another lab network holds the host for a timing run.
# See "Run several lab networks" in docs/lab/networks.md.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

if [[ $(id -u) -ne 0 ]]; then
    echo "Run this with sudo." >&2
    exit 1
fi
user=${SUDO_USER:-root}
HOME=$(getent passwd "$user" | cut -d: -f6)
# shellcheck source=lab.conf
source "$here/lab.conf"
# shellcheck source=lib.sh
source "$here/lib.sh"
# The check boots each VM from the network, so a caller's LAB_DISK_FIRST or
# LAB_BOOT_ISO never reaches vm.sh.
unset LAB_DISK_FIRST
unset LAB_BOOT_ISO
# The check starts each VM without a balloon device, so a caller's LAB_BALLOON
# never reaches vm.sh. With LAB_BALLOON=1, vm.sh refuses to start a BIOS VM.
unset LAB_BALLOON

die() {
    echo "$*" >&2
    exit 1
}

usage="Usage: sudo [env LAB_NET=<n>] $0 [uefi] [uefi2023] [bios] [uefi2] [uefi3] [bios2]"
checked=()
for vm in "$@"; do
    [[ -n ${VM_FIRMWARE[$vm]:-} ]] || { echo "$usage" >&2; exit 2; }
    for seen in "${checked[@]}"; do
        [[ $seen != "$vm" ]] || { echo "$usage" >&2; exit 2; }
    done
    checked+=("$vm")
done
if ((${#checked[@]} == 0)); then
    checked=("${VMS[@]}")
fi
# The size of each VM that the check boots.
mem=${LAB_MEM_MIB:-$WINPE_MEM_MIB}
cores=${LAB_CORES:-$WINPE_CORES}
lab_size_check "$mem" "$cores" || exit 2
# The folder for the evidence folder and its zip.
out_dir=$(lab_check_out) || exit 2

# This lab network's VMs, and no other network's. Every UEFI VM's swtpm
# socket path holds its QEMU name, so the pattern starts at QEMU's own name.
own_vms="^qemu-system-x86_64 (.* )?-name $VM_PREFIX-(uefi|uefi2|uefi3|uefi2023|bios|bios2)( |\$)"

# A hold by another lab network also keeps this network down, so its message
# comes before the ones that say to run network.sh up. The check under the
# lock below still decides.
lab_check_hold || exit 1
for tool in dumpcap tshark qemu-system-x86_64 swtpm python3; do
    command -v "$tool" >/dev/null || die "Missing $tool. Install the packages in docs/lab/setup.md."
done
for vm in "${checked[@]}"; do
    ip link show "${VM_TAP[$vm]}" >/dev/null 2>&1 || die "Run $LAB_SUDO tools/lab/network.sh up first."
done
if [[ -n $PXE_NETNS && ! -e /run/netns/$PXE_NETNS ]]; then
    die "Namespace $PXE_NETNS is missing. Run $LAB_SUDO tools/lab/network.sh up first."
fi
if ! [[ -s $RUN_DIR/dnsmasq.pid ]] || ! kill -0 "$(cat "$RUN_DIR/dnsmasq.pid")" 2>/dev/null; then
    die "dnsmasq is not running. Run $LAB_SUDO tools/lab/network.sh up first."
fi
# After an "up" with LAB_HOST_DHCP=1, dnsmasq holds UDP 67 on the bridge and
# sends option 60, so the check's prototype would not run as in a normal lab.
if [[ $(ip netns identify "$(cat "$RUN_DIR/dnsmasq.pid")") != "$DHCP_NETNS" ]]; then
    die "dnsmasq holds UDP 67 on $BRIDGE in the lab host's network stack, the LAB_HOST_DHCP=1 mode, and the check does not run in it. Run $LAB_SUDO tools/lab/network.sh up without LAB_HOST_DHCP first."
fi
# Only a VM whose firmware variables template is OVMF_VARS_WIN23 reads it,
# which is uefi2023, so the check requires the file only when it boots one.
for vm in "${checked[@]}"; do
    if [[ ${VM_VARS[$vm]:-} == "$OVMF_VARS_WIN23" && ! -f $OVMF_VARS_WIN23 ]]; then
        die "Missing $OVMF_VARS_WIN23. docs/lab/setup.md says how to create it."
    fi
done
if pgrep -f "$own_vms" >/dev/null; then
    die "A VM of lab network $LAB_NUM is running. Stop it first."
fi
# The lock covers these two checks only. Each vm.sh below takes it again for
# its own start, so the capture and the prototype must not keep it.
lab_lock
lab_check_hold || exit 1
lab_host_room "starting the check of lab network $LAB_NUM" $((${#checked[@]} * mem)) $((${#checked[@]} * cores)) \
    "the check needs" || exit 1
exec 9<&-

seconds=${LAB_CHECK_SECONDS:-60}
out=$out_dir/lab$LAB_SUFFIX-check-$(date -u +%Y%m%dT%H%M%SZ)
# The folders that mkdir -p makes for the evidence, so that the cleanup gives
# the user those and nothing else that was there before.
mapfile -t out_new < <(lab_missing_dirs "$out_dir")
root=$(mktemp -d)
pids=()
vm_pids=()
cleanup() {
    for pid in "${pids[@]}"; do
        kill "$pid" 2>/dev/null || true
    done
    # Each VM runs under sudo and timeout. On the lab host both pass SIGTERM,
    # which kill sends, on to QEMU, and swtpm ends when QEMU does. SIGINT does
    # not reach QEMU, because bash starts background jobs with SIGINT ignored.
    for pid in "${vm_pids[@]}"; do
        kill "$pid" 2>/dev/null || true
    done
    if ((${#vm_pids[@]})); then
        for _ in $(seq 50); do
            pgrep -f "$own_vms" >/dev/null || break
            sleep 0.1
        done
        # The check started only when no VM of its lab network ran, so any
        # left now are its own.
        pkill -KILL -f "$own_vms" 2>/dev/null || true
    fi
    rm -rf "$root"
    # The evidence belongs to the user who ran sudo, also after a failed run:
    # the evidence folder, its zip, and each folder the check made for them.
    # Nothing else changes owner. The chown in Ubuntu 26.04, from uutils,
    # leaves the group unchanged for "user:", so the group is named.
    local owner f
    owner="$user:$(id -gn "$user")"
    chown -R "$owner" "$out" 2>/dev/null || true
    for f in "$out.zip" "${out_new[@]}"; do
        [[ ! -e $f ]] || chown "$owner" "$f" 2>/dev/null || true
    done
}
trap cleanup EXIT
mkdir -p "$out"
# The VMs that this check boots, for check_summary.py: name, MAC address,
# SMBIOS UUID, and the option 93 value that the VM's firmware sends.
for vm in "${checked[@]}"; do
    arch=7
    [[ ${VM_FIRMWARE[$vm]} == bios ]] && arch=0
    printf '%s\t%s\t%s\t%s\n' "$vm" "${VM_MAC[$vm]}" "${VM_UUID[$vm]}" "$arch"
done >"$out/vms.tsv"

# The two-stage chain sends wdsmgfw.efi to UEFI and wdsnbp.com to BIOS. Only
# the unsigned program is served, so a BIOS VM gets a TFTP error at that point.
mkdir -p "$root/boot/x64"
python3 -I "$here/unsigned_efi.py" "$root/boot/x64/wdsmgfw.efi"
chmod -R a+rX "$root"

echo "Writing the evidence to $out"
# The lab network's state as the VMs boot into it: whether the uplink is on,
# net.ipv4.ip_forward, and the DHCP options of dnsmasq. The record changes no
# test, so a failed status only warns.
"$here/network.sh" status >"$out/network.txt" 2>&1 ||
    echo "network.sh status failed. See $out/network.txt." >&2
# dumpcap drops root's capabilities once it opens the interface, so it cannot
# open a file in a home folder that only its owner can enter. It writes the
# capture to stdout, and this script opens the file.
dumpcap -q -i "$BRIDGE" -f 'udp and udp[8:2] != 3' -w - >"$out/capture.pcapng" 2>"$out/dumpcap.log" &
pids+=($!)
# The prototype of another lab network runs in that network's namespace.
in_netns=()
if [[ -n $PXE_NETNS ]]; then
    in_netns=(ip netns exec "$PXE_NETNS")
fi
"${in_netns[@]}" python3 -B "$repo/tools/pxe-prototype/pxe_prototype.py" \
    --server-ip "$SERVER_IP" --interface "$PXE_IF" --root "$root" \
    --chain two-stage --no-block-log --log-file "$out/prototype.log" >"$out/prototype.out" 2>&1 &
pids+=($!)
sleep 2
for pid in "${pids[@]}"; do
    kill -0 "$pid" 2>/dev/null || die "dumpcap or the PXE prototype failed to start. See $out."
done

echo "Booting ${checked[*]} for $seconds seconds, each with $mem MiB and $(lab_cores "$cores")"
for vm in "${checked[@]}"; do
    rm -f "$VM_HOME/$vm/serial.log"
    # The VM runs as the user, and root writes its log to the evidence folder.
    # shellcheck disable=SC2024
    sudo -u "$user" env LAB_DIR="$LAB_DIR" LAB_NET="$LAB_NUM" LAB_ALLOW_TCG="${LAB_ALLOW_TCG:-}" \
        LAB_MEM_MIB="$mem" LAB_CORES="$cores" timeout "$seconds" "$here/vm.sh" "$vm" -display none >"$out/qemu-$vm.log" 2>&1 &
    vm_pids+=($!)
done
wait "${vm_pids[@]}" || true
vm_pids=()
sleep 1
for pid in "${pids[@]}"; do
    kill -INT "$pid" 2>/dev/null || true
done
wait "${pids[@]}" 2>/dev/null || true
pids=()

for vm in "${checked[@]}"; do
    cp "$VM_HOME/$vm/serial.log" "$out/serial-$vm.log" 2>/dev/null || true
done
cp "$RUN_DIR/dnsmasq.log" "$out/dnsmasq.log"
# Ubuntu 26.04's AppArmor profile for tshark lets it open capture files only in
# temporary folders such as /tmp. tshark reads the capture from stdin, which
# this script opens.
read_capture() {
    tshark -r - "$@" <"$out/capture.pcapng" 2>>"$out/tshark.log" ||
        echo "tshark could not read the capture. See $out/tshark.log." >&2
}
read_capture -Y dhcp -V >"$out/dhcp-decode.txt"
read_capture -Y dhcp -T fields -E separator=/t -E occurrence=f \
    -e dhcp.hw.mac_addr -e dhcp.option.dhcp -e dhcp.option.client_system_architecture \
    -e dhcp.client_id.uuid -e dhcp.ip.your \
    >"$out/dhcp-fields.tsv"

{
    echo "date_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "repo_commit=$(git -C "$repo" rev-parse HEAD 2>/dev/null || echo unknown)"
    echo "kernel=$(uname -r)"
    echo "os=$(. /etc/os-release && echo "$PRETTY_NAME")"
    echo "cpu=$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ //')"
    echo "kvm=$([[ -e /dev/kvm ]] && echo yes || echo no)"
    # packages.txt lists the packages of step 1 in docs/lab/setup.md, and
    # check_summary.py fails for each one written as missing. dpkg-query also
    # finds a package that was removed and kept its configuration, so only the
    # status "installed" counts.
    while read -r pkg; do
        status=$(dpkg-query -W -f='${db:Status-Status} ${Version}' "$pkg" 2>/dev/null || true)
        if [[ $status == "installed "* ]]; then
            echo "package_$pkg=${status#installed }"
        else
            echo "package_$pkg=missing"
        fi
    done <"$here/packages.txt"
    echo "virt_firmware=$("$LAB_DIR/venv/bin/pip" show virt-firmware 2>/dev/null | sed -n 's/^Version: //p' || true)"
    for f in "$OVMF_CODE" "$OVMF_VARS_MS" "$OVMF_VARS_WIN23"; do
        # The check requires OVMF_VARS_WIN23 only when it boots uefi2023, so
        # the file can be missing. Its hash is written whenever it exists.
        [[ $f != "$OVMF_VARS_WIN23" || -f $f ]] || continue
        echo "sha256 $(sha256sum "$f")"
    done
} >"$out/versions.txt"
# Each logical processor has its own flags line. check_summary.py tests them.
grep '^flags[[:space:]]*:' /proc/cpuinfo >"$out/cpu-flags.txt" || true

summary=$out/summary.txt
python3 -I "$here/check_summary.py" "$out" >"$summary" || true
cat "$summary"

python3 -I -m zipfile -c "$out.zip" "$out"
echo "The evidence zip is $out.zip."
grep -q '^RESULT PASS' "$summary"

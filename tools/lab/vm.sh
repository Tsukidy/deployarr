#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR disable=SC2054 # QEMU options use commas.
# Starts one PXE lab VM. Run "sudo tools/lab/network.sh up" first.
# See docs/lab/vm-options.md.
# Usage: [LAB_NET=<n>] tools/lab/vm.sh uefi|uefi2023|bios|uefi2|uefi3|bios2 [extra QEMU arguments]
# The VM keeps its disk, firmware variables, TPM state, and serial log in
# $LAB_DIR/<name>. LAB_DIR defaults to ~/deployarr-lab.
# LAB_NET=<n>, from 1 to 8, starts the VM in that lab network, with its files
# in $LAB_DIR/lab<n>/<name>. It needs no sudo either. The script refuses to
# start the VM when the host has no room for one more lab VM, or while another
# lab network holds the host for a timing run. See "Run several lab networks"
# in docs/lab/networks.md.
# LAB_NO_TPM=1 starts a UEFI VM with no TPM: no swtpm and no TPM device. Its
# TPM state stays as it is for the next start. A BIOS VM has no TPM anyway.
# Unset or empty, a UEFI VM gets its TPM. Any other value, 0 included, stops
# the script with exit code 2 before it creates or starts anything.
# LAB_DISK_FIRST=1 puts the VM's disk ahead of its network device in the
# boot order, so a VM whose disk holds Windows starts it with no network boot
# attempt first. Unset or empty, the network device comes first. Any other
# value stops the script before it creates or starts anything.
# LAB_BOOT_ISO=<file> gives the VM that ISO as a CD drive. The disk comes first
# in the boot order, the CD second, and the network device last, so an empty
# disk falls through to the ISO, and a disk that holds Windows boots first.
# Unset or empty, the VM gets no CD. A file that does not exist stops the
# script before it creates or starts anything.
# LAB_DISK_BYTES=<bytes> sets the size of the VM's disk image, a multiple of
# 512, when the script creates it. Without it the disk is 64 GiB. The script
# creates the disk only when none exists, and it stops if an existing disk has
# another size than LAB_DISK_BYTES.
# LAB_MEM_MIB=<MiB> and LAB_CORES=<n> set the VM's memory and cores. Without
# them it gets 4096 MiB and 2 cores. The script stops on a value outside 512 to
# 65536 MiB or 1 to 16 cores, before it creates anything.
# LAB_BALLOON=1 adds a virtio-balloon-pci device to a UEFI VM, for the M6
# check. Unset or empty, the VM gets none. Any other value, or LAB_BALLOON=1
# for a BIOS VM, stops the script before it creates or starts anything.
set -euo pipefail
# shellcheck source=lab.conf
source "$(dirname "$0")/lab.conf"
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"

name=${1:-}
shift || true
if [[ -z $name || -z ${VM_FIRMWARE[$name]:-} ]]; then
    echo "Usage: $0 uefi|uefi2023|bios|uefi2|uefi3|bios2 [extra QEMU arguments]" >&2
    exit 2
fi
firmware=${VM_FIRMWARE[$name]}
dir=$VM_HOME/$name
mem=${LAB_MEM_MIB:-$VM_MEM_MIB}
cores=${LAB_CORES:-$VM_CORES}
lab_size_check "$mem" "$cores" || exit 2
lab_no_tpm_check "${LAB_NO_TPM:-}" || exit 2
boot_order=$(lab_boot_order "${LAB_DISK_FIRST:-}") || exit 2
read -r disk_boot net_boot <<<"$boot_order"
boot_iso=${LAB_BOOT_ISO:-}
cd_drive=()
if [[ -n $boot_iso ]]; then
    if [[ ! -f $boot_iso ]]; then
        echo "LAB_BOOT_ISO names a file that does not exist: $boot_iso" >&2
        exit 2
    fi
    disk_boot=1 net_boot=3
    cd_drive=(
        # In a QEMU option, two commas stand for one.
        -drive "if=none,id=bootiso,media=cdrom,readonly=on,file=${boot_iso//,/,,}"
        -device "ide-cd,drive=bootiso,bus=ide.0,bootindex=2"
    )
fi
case ${LAB_BALLOON:-} in
    '') balloon=() ;;
    1)
        if [[ $firmware != uefi ]]; then
            echo "LAB_BALLOON=1 works only for the UEFI VMs, not for $name." >&2
            exit 2
        fi
        balloon=(-device virtio-balloon-pci)
        ;;
    *)
        echo "LAB_BALLOON must be 1 or empty, not '$LAB_BALLOON'." >&2
        exit 2
        ;;
esac
# The lock holds from the count of the lab VMs until QEMU runs.
lab_lock
lab_check_hold || exit 1
lab_host_room "starting $name in lab network $LAB_NUM" "$mem" "$cores" "the start needs" || exit 1
mkdir -p "$dir"

if [[ -r /dev/kvm && -w /dev/kvm ]]; then
    accel=(-accel kvm -cpu host)
elif [[ ${LAB_ALLOW_TCG:-} == 1 ]]; then
    echo "No usable /dev/kvm. Running under TCG, which is slow." >&2
    accel=(-accel tcg -cpu max)
else
    echo "No usable /dev/kvm. Turn on virtualization in the host's firmware settings, and add your user to the kvm group." >&2
    exit 1
fi

if [[ -n ${DISPLAY:-}${WAYLAND_DISPLAY:-} ]]; then
    display=()
else
    vnc=${VM_VNC[$name]}
    display=(-display none -vnc "127.0.0.1:$vnc")
    echo "No desktop session. The VM's screen is on VNC at 127.0.0.1:$((5900 + vnc))." >&2
fi

disk=$dir/disk.qcow2
disk_bytes=${LAB_DISK_BYTES:-}
if [[ -n $disk_bytes ]] && ! [[ $disk_bytes =~ ^[1-9][0-9]*$ && $((disk_bytes % 512)) == 0 ]]; then
    echo "LAB_DISK_BYTES must be a whole number of bytes that is a multiple of 512, not $disk_bytes." >&2
    exit 2
fi
if [[ ! -f $disk ]]; then
    qemu-img create -q -f qcow2 "$disk" "${disk_bytes:-64G}"
elif [[ -n $disk_bytes ]]; then
    # -U reads the size even if another process holds the image's lock.
    have=$(qemu-img info -U --output=json "$disk" |
        python3 -I -c 'import json, sys; print(json.load(sys.stdin)["virtual-size"])')
    if [[ $have != "$disk_bytes" ]]; then
        echo "$disk has $have bytes, not LAB_DISK_BYTES=$disk_bytes. Delete it, then start the VM again." >&2
        exit 1
    fi
fi
if [[ -n $disk_bytes ]]; then
    echo "LAB_DISK_BYTES=$disk_bytes, so $name runs with a disk of $disk_bytes bytes." >&2
fi
if [[ -n ${LAB_MEM_MIB:-} ]]; then
    echo "LAB_MEM_MIB=$mem, so $name runs with $mem MiB of memory." >&2
fi
if [[ -n ${LAB_CORES:-} ]]; then
    echo "LAB_CORES=$cores, so $name runs with $(lab_cores "$cores")." >&2
fi
if [[ -n ${LAB_DISK_FIRST:-} ]]; then
    echo "LAB_DISK_FIRST=1, so $name boots from its disk before its network device." >&2
fi
if [[ -n $boot_iso ]]; then
    echo "LAB_BOOT_ISO=$boot_iso, so $name boots from its disk first, then the ISO, and its network device last." >&2
fi
if [[ -n ${LAB_BALLOON:-} ]]; then
    echo "LAB_BALLOON=1, so $name runs with a virtio-balloon-pci device." >&2
fi

args=(
    -name "$VM_PREFIX-$name"
    -smp "$cores" -m "$mem"
    -uuid "${VM_UUID[$name]}"
    -smbios "type=2,serial=DEPLOYARR-LAB-${name^^}"
    -netdev "tap,id=net0,ifname=${VM_TAP[$name]},script=no,downscript=no"
    -drive "if=none,id=disk0,format=qcow2,file=$disk"
    -device "virtio-blk-pci,drive=disk0,bootindex=$disk_boot"
    "${cd_drive[@]}"
    -serial "file:$dir/serial.log"
)

if [[ $firmware == uefi ]]; then
    vars=${VM_VARS[$name]}
    if [[ ! -f $dir/vars.fd ]]; then
        if [[ ! -f $vars ]]; then
            echo "Missing $vars. docs/lab/setup.md says how to create it." >&2
            exit 1
        fi
        cp "$vars" "$dir/vars.fd"
    fi
    if [[ ${LAB_NO_TPM:-} == 1 ]]; then
        echo "LAB_NO_TPM=1, so $name runs without a TPM." >&2
        tpm=()
    else
        mkdir -p "$dir/tpm"
        # A Unix socket path must be short, so the socket goes in /tmp. Ubuntu's
        # AppArmor profile for swtpm lets it create a socket there, and not in
        # $XDG_RUNTIME_DIR.
        sock=/tmp/$VM_PREFIX-$(id -u)-$name-swtpm.sock
        rm -f "$sock"
        swtpm socket --tpm2 --tpmstate "dir=$dir/tpm" \
            --ctrl "type=unixio,path=$sock" \
            --terminate --daemon --log "file=$dir/tpm/swtpm.log" 9<&-
        for _ in $(seq 50); do
            [[ -S $sock ]] && break
            sleep 0.1
        done
        tpm=(
            -chardev "socket,id=chrtpm,path=$sock"
            -tpmdev emulator,id=tpm0,chardev=chrtpm
            -device tpm-crb,tpmdev=tpm0
        )
    fi
    args+=(
        -machine q35,smm=on
        -global driver=cfi.pflash01,property=secure,value=on
        -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF_CODE"
        -drive "if=pflash,format=raw,unit=1,file=$dir/vars.fd"
        "${tpm[@]}"
        # romfile= leaves out QEMU's unsigned iPXE ROM, so OVMF's own
        # virtio-net driver and PXE client run with Secure Boot on.
        -device "virtio-net-pci,netdev=net0,mac=${VM_MAC[$name]},romfile=,bootindex=$net_boot"
        "${balloon[@]}"
    )
else
    args+=(
        # The lab's iPXE ROM, ipxe-qemu 969ce2c55, sends option 97 with or
        # without this property. The older fbbdc3926 ROM, from Ubuntu 24.04,
        # sends option 97 only with a 32-bit SMBIOS entry point (#56).
        -machine pc,smbios-entry-point-type=32
        -device "e1000,netdev=net0,mac=${VM_MAC[$name]},bootindex=$net_boot"
    )
fi

# A background process keeps the lock until QEMU runs, so the next start
# counts this VM. QEMU itself does not get the lock.
lab_hold_lock_until "$VM_PREFIX-$name"
exec 9<&-
exec qemu-system-x86_64 "${accel[@]}" "${args[@]}" "${display[@]}" "$@"

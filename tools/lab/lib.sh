# shellcheck shell=bash
# Shell functions that network.sh, vm.sh, and check.sh share. Source it after
# lab.conf. The functions that take numbers or text do no I/O of their own, so
# test_lab_networks.py tests them without root. See "Run several lab
# networks" in docs/lab/networks.md.

# Reads "pgrep -a -f" lines on stdin and prints
# "<net> <vm> <pid> <mem_mib> <cores>" for each lab VM, of every lab network.
# A lab VM is a QEMU process that vm.sh started: its command line starts with
# qemu-system-x86_64 and holds "-name deployarr-lab<suffix>-<vm>". So the
# swtpm, sudo, timeout, and bash processes around a VM do not count.
# <mem_mib> and <cores> are the values of the VM's -m and -smp options, the
# largest that it can read when an option repeats, so that extra QEMU
# arguments it can read only raise them. It skips a value that it cannot read,
# such as "12.5G". Only an option with no value it can read counts as
# VM_MEM_MIB or VM_CORES.
lab_vms() {
    local pid rest net vm word prev mem cores n
    local re='^qemu-system-x86_64 (.* )?-name deployarr-lab([1-8]?)-(uefi|uefi2|uefi3|uefi2023|bios|bios2)( |$)'
    local mem_re='^(size=)?([0-9]+)([MmGg]?)(,|$)'
    local cores_re='^(cpus=)?([0-9]+)(,|$)'
    local -a words
    while read -r pid rest; do
        if ! [[ $rest =~ $re ]]; then
            continue
        fi
        net=${BASH_REMATCH[2]:-0}
        vm=${BASH_REMATCH[3]}
        mem=0
        cores=0
        prev=
        read -ra words <<<"$rest"
        for word in "${words[@]}"; do
            if [[ $prev == -m && $word =~ $mem_re ]]; then
                n=$((10#${BASH_REMATCH[2]}))
                if [[ ${BASH_REMATCH[3]} == [Gg] ]]; then
                    n=$((n * 1024))
                fi
                if ((n > mem)); then
                    mem=$n
                fi
            elif [[ $prev == -smp && $word =~ $cores_re ]]; then
                n=$((10#${BASH_REMATCH[2]}))
                if ((n > cores)); then
                    cores=$n
                fi
            fi
            prev=$word
        done
        if ((mem == 0)); then
            mem=$VM_MEM_MIB
        fi
        if ((cores == 0)); then
            cores=$VM_CORES
        fi
        echo "$net $vm $pid $mem $cores"
    done
}

# lab_cores <n>
# Prints "<n> core" for 1 and "<n> cores" otherwise.
lab_cores() {
    if (($1 == 1)); then
        echo "1 core"
    else
        echo "$1 cores"
    fi
}

# lab_room <what> <mem_total_mib> <cpus> <need_mib> <need_cores> <need>
# Reads the lines of lab_vms on stdin: the lab VMs that run, with the memory
# and cores of each. Returns 0 when <need_mib> MiB and <need_cores> more cores
# fit next to them. Otherwise it prints why on stderr and returns 1. <what>
# follows "Not", such as "starting bios in lab network 2". <need> ends the
# message before the amounts, such as "the start needs".
lab_room() {
    local what=$1 total=$2 cpus=$3 need_mib=$4 need_cores=$5 need=$6
    local budget=$((total - HOST_RESERVE_MIB))
    local running=0 used_mib=0 used_cores=0 _net _vm _pid mem cores
    while read -r _net _vm _pid mem cores _; do
        if [[ -z $_net ]]; then
            continue
        fi
        running=$((running + 1))
        used_mib=$((used_mib + mem))
        used_cores=$((used_cores + cores))
    done
    if ((used_mib + need_mib <= budget && used_cores + need_cores <= cpus)); then
        return 0
    fi
    local free_mem=$((budget - used_mib)) free_cores=$((cpus - used_cores))
    if ((free_mem < 0)); then
        free_mem=0
    fi
    if ((free_cores < 0)); then
        free_cores=0
    fi
    local runs="$running lab VMs run"
    if ((running == 1)); then
        runs="1 lab VM runs"
    fi
    echo "Not $what: this host gives lab VMs $budget MiB of memory and $(lab_cores "$cpus"). $runs, so $free_mem MiB and $(lab_cores "$free_cores") are free, and $need $need_mib MiB and $(lab_cores "$need_cores")." >&2
    return 1
}

# lab_size_check <mem_mib> <cores>
# Returns 0 when <mem_mib> is a whole number from 512 to 65536 and <cores> one
# from 1 to 16, both with no leading zero. Otherwise it prints a line for each
# bad value, named as the variable that sets it, and returns 1.
lab_size_check() {
    local mem=$1 cores=$2 ok=0
    if ! [[ $mem =~ ^[1-9][0-9]{0,4}$ ]] || ((mem < 512 || mem > 65536)); then
        echo "LAB_MEM_MIB must be a whole number of MiB from 512 to 65536, not '$mem'." >&2
        ok=1
    fi
    if ! [[ $cores =~ ^[1-9][0-9]?$ ]] || ((cores > 16)); then
        echo "LAB_CORES must be a whole number from 1 to 16, not '$cores'." >&2
        ok=1
    fi
    return $ok
}

# lab_no_tpm_check <LAB_NO_TPM>
# Returns 0 when the value is empty or 1. Any other value, 0 included, prints a
# line that names the variable and returns 1.
lab_no_tpm_check() {
    case $1 in
        '' | 1) ;;
        *)
            echo "LAB_NO_TPM must be 1 or empty, not '$1'." >&2
            return 1
            ;;
    esac
}

# lab_boot_order <LAB_DISK_FIRST>
# Prints the bootindex of the VM's disk and of its network device. Empty gives
# "2 1", the network device first, and 1 gives "1 2", the disk first. Both
# stay above 0, so a device that extra QEMU arguments give bootindex=0, such
# as a Windows CD, still comes first. Any other value prints a line that names
# the variable and returns 1.
lab_boot_order() {
    case $1 in
        '') echo "2 1" ;;
        1) echo "1 2" ;;
        *)
            echo "LAB_DISK_FIRST must be 1 or empty, not '$1'." >&2
            return 1
            ;;
    esac
}

# lab_host_dhcp_check <LAB_HOST_DHCP> <LAB_UPLINK> <net>
# Returns 0 when lab network <net> can come up with these switches. Otherwise
# it prints why on stderr and returns 1. The host mode works only on the
# default lab network. It does not go with the uplink, because no run needs
# both.
lab_host_dhcp_check() {
    local host_dhcp=$1 uplink=$2 net=$3
    if [[ $host_dhcp != 0 && $host_dhcp != 1 ]]; then
        echo "LAB_HOST_DHCP must be 0 or 1." >&2
        return 1
    fi
    if [[ $host_dhcp == 1 && $net != 0 ]]; then
        echo "The DHCP server runs on the lab host only on the default lab network, 0." >&2
        return 1
    fi
    if [[ $host_dhcp == 1 && $uplink == 1 ]]; then
        echo "LAB_HOST_DHCP=1 and LAB_UPLINK=1 do not go together. Set only one of them." >&2
        return 1
    fi
}

# lab_dnsmasq_args <LAB_HOST_DHCP> <LAB_UPLINK>
# Prints the arguments that dnsmasq runs with, one per line. With
# LAB_HOST_DHCP=1, dnsmasq serves the bridge itself and sends option 60. The
# DNS server option follows the uplink switch.
lab_dnsmasq_args() {
    local interface=$DHCP_IF
    if [[ $1 == 1 ]]; then
        interface=$BRIDGE
    fi
    printf '%s\n' --conf-file=/dev/null --port=0 \
        --interface="$interface" --bind-interfaces \
        --dhcp-range="$DHCP_RANGE" \
        --dhcp-option=option:router,"$SERVER_IP"
    if [[ $1 == 1 ]]; then
        printf '%s\n' --dhcp-option-force=60,PXEClient
    fi
    if [[ $2 == 1 ]]; then
        printf '%s\n' --dhcp-option=option:dns-server,"$UPLINK_DNS"
    fi
    printf '%s\n' --dhcp-leasefile="$RUN_DIR/dnsmasq.leases" \
        --pid-file="$RUN_DIR/dnsmasq.pid" \
        --log-dhcp --log-facility="$RUN_DIR/dnsmasq.log"
}

# The "pgrep -a -f" lines of every QEMU process on the host.
lab_qemu_lines() {
    pgrep -a -f '^qemu-system-x86_64 ' || true
}

# lab_host_room <what> <need_mib> <need_cores> <need>
# lab_room with this host's memory, cores, and running lab VMs.
lab_host_room() {
    local total cpus
    total=$(awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo)
    cpus=$(nproc)
    lab_qemu_lines | lab_vms | lab_room "$1" "$total" "$cpus" "$2" "$3" "$4"
}

# lab_check_out
# Prints the folder that check.sh writes its evidence folder and zip to:
# LAB_CHECK_OUT when it is set and not empty, else $LAB_DIR/checks. A relative
# LAB_CHECK_OUT prints why on stderr and returns 2, because sudo keeps the
# caller's working directory, which can be a git worktree. realpath -m gives
# the real path of an absolute LAB_CHECK_OUT, also when it does not exist yet.
lab_check_out() {
    if [[ -z ${LAB_CHECK_OUT:-} ]]; then
        echo "$LAB_DIR/checks"
    elif [[ $LAB_CHECK_OUT != /* ]]; then
        echo "LAB_CHECK_OUT must be an absolute path, not '$LAB_CHECK_OUT'." >&2
        return 2
    else
        realpath -m -- "$LAB_CHECK_OUT"
    fi
}

# lab_missing_dirs <path>
# Prints <path> and each of its parents that does not exist, one per line,
# from <path> up. A symlink counts as existing, also when its target is
# missing, so a chown of the printed folders never follows one.
lab_missing_dirs() {
    local dir=$1
    while [[ ! -e $dir && ! -L $dir ]]; do
        echo "$dir"
        dir=$(dirname -- "$dir")
    done
}

# lab_hold_refusal <holder> <net>
# Returns 0 when <net> may start: no lab network holds the host, or <net>
# holds it. Otherwise it prints why on stderr and returns 1.
lab_hold_refusal() {
    local holder=$1 net=$2 down=
    if [[ -z $holder || $holder == "$net" ]]; then
        return 0
    fi
    if ! [[ $holder =~ ^[0-8]$ ]]; then
        echo "$LAB_HOLD_FILE holds '$holder', which names no lab network. Remove it with sudo rm $LAB_HOLD_FILE." >&2
        return 1
    fi
    down="sudo env LAB_NET=$holder tools/lab/network.sh down"
    echo "The lab host is held for a timing run by lab network $holder. Wait for it to end, or end it with $down." >&2
    return 1
}

# The lab network that holds the host, or nothing.
lab_holder() {
    if [[ -e $LAB_HOLD_FILE ]]; then
        head -n 1 "$LAB_HOLD_FILE"
    fi
}

# Returns 0 when this lab network may start. Otherwise it prints why. A hold
# file that this user cannot read counts as a hold, so the check never lets a
# start through that a hold would refuse.
lab_check_hold() {
    if [[ -e $LAB_HOLD_FILE && ! -r $LAB_HOLD_FILE ]]; then
        echo "Cannot read $LAB_HOLD_FILE, so a lab network may hold the lab host for a timing run. Make the file readable with sudo chmod 644 $LAB_HOLD_FILE, then start again." >&2
        return 1
    fi
    lab_hold_refusal "$(lab_holder)" "$LAB_NUM"
}

# lab_hold_write <net>
# Writes the hold file for lab network <net>, readable by every user, so that
# vm.sh, which runs as the user, sees the hold.
lab_hold_write() {
    (
        umask 022
        echo "$1" >"$LAB_HOLD_FILE.new"
        mv "$LAB_HOLD_FILE.new" "$LAB_HOLD_FILE"
    )
}

# lab_others <net>
# Reads "link <name>", "netns <name>", and "vm <net> [<vm> <pid> ...]" lines on
# stdin, and prints each other lab network that runs, once, in order. A lab
# network runs when its bridge or one of its namespaces exists, or one of its
# VMs runs.
lab_others() {
    local own=$1 kind name n
    local -A seen=()
    while read -r kind name _; do
        n=
        case $kind in
            link)
                [[ $name =~ ^br-lab([1-8]?)$ ]] && n=${BASH_REMATCH[1]:-0}
                ;;
            netns)
                if [[ $name =~ ^deployarr-lab([1-8]?)-dhcp$ ]]; then
                    n=${BASH_REMATCH[1]:-0}
                elif [[ $name =~ ^deployarr-lab([1-8])$ ]]; then
                    n=${BASH_REMATCH[1]}
                fi
                ;;
            vm)
                [[ $name =~ ^[0-8]$ ]] && n=$name
                ;;
        esac
        if [[ -n $n && $n != "$own" ]]; then
            seen[$n]=1
        fi
    done
    for n in 0 1 2 3 4 5 6 7 8; do
        if [[ -n ${seen[$n]:-} ]]; then
            echo "$n"
        fi
    done
}

# The lines that lab_others reads, from this host.
lab_running() {
    local name rest
    ip -o link show | while read -r _ name rest; do
        name=${name%:}
        echo "link ${name%%@*}"
    done
    ip netns list | while read -r name rest; do
        echo "netns $name"
    done
    lab_qemu_lines | lab_vms | while read -r name rest; do
        echo "vm $name $rest"
    done
}

# lab_take_refusal <net>
# Reads the lines of lab_running on stdin. Returns 0 when no other lab
# network runs, so <net> may take the host for a timing run. Otherwise it
# prints, for each other lab network, how to stop it, and returns 1. "down"
# does not stop VMs, so it names each VM that runs and its PID.
lab_take_refusal() {
    local own=$1 lines others n kind net vm pid
    lines=$(cat)
    others=$(lab_others "$own" <<<"$lines")
    if [[ -z $others ]]; then
        return 0
    fi
    for n in $others; do
        if [[ $n == 0 ]]; then
            echo "Not taking the lab host for a timing run: lab network 0 runs. Stop it first with sudo tools/lab/network.sh down." >&2
        else
            echo "Not taking the lab host for a timing run: lab network $n runs. Stop it first with sudo env LAB_NET=$n tools/lab/network.sh down." >&2
        fi
        while read -r kind net vm pid _; do
            if [[ $kind == vm && $net == "$n" ]]; then
                echo "Its VM $vm runs as PID $pid, and down does not stop VMs. Stop the VM too, such as with sudo kill $pid." >&2
            fi
        done <<<"$lines"
    done
    return 1
}

# Opens the lab lock on file descriptor 9 and waits up to 60 seconds for it.
# The file is created only when it is missing. With fs.protected_regular=2,
# an open with O_CREAT of a file that another user owns in the sticky
# /run/lock fails, even for root, and "exec 9<" has no O_CREAT. flock works
# on a descriptor that is open for reading.
lab_lock() {
    if [[ ! -e $LAB_LOCK ]]; then
        (umask 022 && : >>"$LAB_LOCK") 2>/dev/null || true
    fi
    if ! exec 9<"$LAB_LOCK"; then
        echo "Cannot open the lab lock $LAB_LOCK." >&2
        exit 1
    fi
    if ! flock -w 60 9; then
        echo "Another lab script held the lab lock $LAB_LOCK for 60 seconds." >&2
        exit 1
    fi
}

# lab_hold_lock_until <qemu name>
# Keeps the lab lock in a background process until a QEMU process with this
# -name runs, for at most 5 seconds. vm.sh calls it just before it closes
# descriptor 9 and runs QEMU, so the next start counts this VM.
lab_hold_lock_until() {
    local name=$1
    (
        for _ in $(seq 50); do
            if pgrep -f "^qemu-system-x86_64 (.* )?-name $name( |\$)" >/dev/null; then
                break
            fi
            sleep 0.1
        done
    ) </dev/null >/dev/null 2>&1 &
}

# shellcheck shell=bash
# Shell functions that network.sh, vm.sh, and check.sh share. Source it after
# lab.conf. The functions that take numbers or text do no I/O of their own, so
# test_lab_networks.py tests them without root. See "Run several lab
# networks" in docs/lab-setup.md.

# Reads "pgrep -a -f" lines on stdin and prints "<net> <vm> <pid>" for each
# lab VM, of every lab network. A lab VM is a QEMU process that vm.sh
# started: its command line starts with qemu-system-x86_64 and holds
# "-name deployarr-lab<suffix>-<vm>". So the swtpm, sudo, timeout, and bash
# processes around a VM do not count.
lab_vms() {
    local pid rest
    local re='^qemu-system-x86_64 (.* )?-name deployarr-lab([1-8]?)-(uefi|uefi2023|bios)( |$)'
    while read -r pid rest; do
        if [[ $rest =~ $re ]]; then
            echo "${BASH_REMATCH[2]:-0} ${BASH_REMATCH[3]} $pid"
        fi
    done
}

# lab_room <what> <mem_total_mib> <cpus> <running> <k> <need>
# Returns 0 when k more lab VMs fit next to the running ones. Otherwise it
# prints why on stderr and returns 1. <what> follows "Not", such as "starting
# bios in lab network 2". <need> ends the message before the amounts, such as
# "the start needs".
lab_room() {
    local what=$1 total=$2 cpus=$3 running=$4 k=$5 need=$6
    local budget=$((total - HOST_RESERVE_MIB))
    local after=$((running + k))
    if ((after * VM_MEM_MIB <= budget && after * VM_CORES <= cpus)); then
        return 0
    fi
    local free_mem=$((budget - running * VM_MEM_MIB)) free_cores=$((cpus - running * VM_CORES))
    ((free_mem < 0)) && free_mem=0
    ((free_cores < 0)) && free_cores=0
    local runs="$running lab VMs run"
    ((running == 1)) && runs="1 lab VM runs"
    echo "Not $what: this host gives lab VMs $budget MiB of memory and $cpus cores. $runs, so $free_mem MiB and $free_cores cores are free, and $need $((k * VM_MEM_MIB)) MiB and $((k * VM_CORES)) cores." >&2
    return 1
}

# The "pgrep -a -f" lines of every QEMU process on the host.
lab_qemu_lines() {
    pgrep -a -f '^qemu-system-x86_64 ' || true
}

# lab_host_room <what> <k> <need>
# lab_room with this host's memory, cores, and running lab VMs.
lab_host_room() {
    local total cpus running
    total=$(awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo)
    cpus=$(nproc)
    running=$(lab_qemu_lines | lab_vms | wc -l)
    lab_room "$1" "$total" "$cpus" "$running" "$2" "$3"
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
# Reads "link <name>", "netns <name>", and "vm <net> [<vm> <pid>]" lines on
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
        while read -r kind net vm pid; do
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

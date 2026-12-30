#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR disable=SC2024
# SC2024: the user's shell, not sudo, opens each output file, so it belongs to the user.
#
# Runs one PXE lab experiment from a config file, and derives its results.
# See docs/lab/pxe-experiment.md, section Run an experiment with the harness.
#
# LAB_NET picks the lab network, as for every script in tools/lab, such as
# LAB_NET=1 tools/lab/experiment.sh run <config> <run>. Every name comes from
# lab.conf. A run on one lab network neither waits for nor refuses because of
# a run on another.
#
# Usage:
#   [LAB_NET=<n>] tools/lab/experiment.sh idle
#       Print the idle check of the lab network: IDLE when no lab process of
#       it runs, the host has room for one more lab VM and no other lab
#       network holds it, its bridge is up, no socket holds UDP 67, 69, or
#       4011 in its PXE prototype's network stack, none of its VNC ports is in
#       use, network.sh status shows it ready (dnsmasq runs, every tap has no
#       carrier, and the uplink is off on the default lab network), and
#       /dev/kvm is writable. Lab processes of other lab networks are listed
#       as OTHER and do not make it busy. Exit 1 when busy.
#   tools/lab/experiment.sh root <config> <run>
#       Build the run's TFTP root from base and store (experiment.py root).
#   tools/lab/experiment.sh run <config> <run>
#       Run the experiment: the PXE prototype, the capture, and the VM under a
#       time limit, with screendumps and a QMP log, until a stop rule fires.
#   tools/lab/experiment.sh derive|copy <config> <run>
#       Derive the results, or copy the committed files into the worktree.
#
# run writes every file into <run_folder>/<run>/. It exits:
#   0  the run finished, whatever the boot did
#   2  the config, a path, or a file stops the run (experiment.py check).
#      Nothing was created or started.
#   4  refused by a guard: a lock is held or the lab network is not idle.
#      Nothing was started. A held lock prints which lock on stderr. A lab
#      network that is not idle prints its BUSY: lines on stderr, and the
#      idle check goes to <run_folder>/refused-<run>-<UTC>.txt. A reason
#      that starts "no room" or "held" names other lab networks' use of the
#      host, and passes when they end.
#   3  a lab fault after the start. The cleanup tried to stop what the run
#      started. A process it could not stop is stamped *-still-running in
#      times.txt and listed in leftovers.txt. When vm.sh refused the VM, such
#      as for no room, fault.txt starts "vm.sh refused to start the VM".
set -uo pipefail
export LC_ALL=C TZ=UTC
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
# shellcheck source=lab.conf
source "$here/lab.conf"
# lib.sh gives the hold and room checks that vm.sh makes. The harness never
# takes its lab lock, which vm.sh holds only while it counts and starts a VM.
# shellcheck source=lib.sh
source "$here/lib.sh"

# experiment.py reads LAB_NET from the environment, as this script does.
py() { python3 -I "$here/experiment.py" "$@"; }

idle() {
    local busy=() vm port out rc t us up sock line ss_in=() stack="the host stack" bridge_up=1 room
    t=$EPOCHREALTIME
    us=${t#*.}
    read -r up _ </proc/uptime
    printf '## idle check of lab network %s %(%FT%T)T.%sZ epoch=%s uptime=%s\n' "$LAB_NUM" "${t%.*}" "${us:0:3}" "$t" "$up"
    # By process name and argument vector, so a shell or an editor whose
    # command line names a lab program does not make the lab busy. Only the
    # processes of this lab network count.
    echo "## experiment.py procs"
    out=$(py procs 2>&1)
    rc=$?
    printf '%s\n' "$out"
    ((rc <= 1)) || busy+=("experiment.py procs failed with exit $rc")
    while IFS= read -r line; do
        busy+=("${line#BUSY }")
    done < <(grep '^BUSY ' <<<"$out")
    # The two host-wide refusals of vm.sh, so a run stops before it starts anything.
    echo "## lab_check_hold"
    if out=$(lab_check_hold 2>&1); then echo "not held"; else
        printf '%s\n' "$out"
        busy+=("held for a timing run: $out")
    fi
    echo "## lab_host_room"
    # lab_host_room takes the room as a count of VMs, <what> <k> <need>, or as
    # the memory and cores one VM needs, <what> <need_mib> <need_cores> <need>.
    # A body that reads a fourth argument takes the second form.
    room=(1)
    # shellcheck disable=SC2016 # the text "$4", not its value
    [[ $(declare -f lab_host_room) == *'"$4"'* ]] && room=("$VM_MEM_MIB" "$VM_CORES")
    if out=$(lab_host_room "starting a VM for a run in lab network $LAB_NUM" "${room[@]}" "the run needs" 2>&1); then
        echo "room for one more lab VM"
    else
        printf '%s\n' "$out"
        busy+=("no room for one more lab VM: $out")
    fi
    # The bridge decides whether the lab network is up. network.sh status is
    # read only for a lab network that is up, so its text describes a network
    # that a run could use.
    echo "## ip link show $BRIDGE"
    if ! ip -br link show "$BRIDGE" 2>&1; then
        bridge_up=0
        busy+=("lab network $LAB_NUM is down: no $BRIDGE. Start it with $LAB_SUDO tools/lab/network.sh up.")
    fi
    if [[ -n $PXE_NETNS ]]; then
        ss_in=(ip netns exec "$PXE_NETNS")
        stack="namespace $PXE_NETNS"
    fi
    if ((bridge_up)); then
        echo "## sudo -n ${ss_in[*]:+${ss_in[*]} }ss -ulpn 'sport = :67 or sport = :69 or sport = :4011'"
        out=$(sudo -n "${ss_in[@]}" ss -ulpn 'sport = :67 or sport = :69 or sport = :4011' 2>&1)
        rc=$?
        printf '%s\n' "$out"
        if ((rc != 0)); then
            busy+=("ss in $stack failed with exit $rc")
        elif (($(printf '%s\n' "$out" | sed 1d | grep -c .) > 0)); then
            busy+=("a socket holds UDP 67, 69, or 4011 in $stack")
        fi
    fi
    for vm in "${VMS[@]}"; do
        port=$((5900 + VM_VNC[$vm]))
        echo "## ss -ltn 'sport = :$port'"
        out=$(ss -ltn "sport = :$port" 2>&1)
        printf '%s\n' "$out"
        (($(printf '%s\n' "$out" | sed 1d | grep -c .) > 0)) && busy+=("VNC port $port of $vm is in use")
        # vm.sh removes a socket that an earlier swtpm left, so it is no sign of a busy lab.
        sock=/tmp/$VM_PREFIX-$(id -u)-$vm-swtpm.sock
        if [[ -e $sock ]]; then
            echo "NOTE swtpm-socket-left: $sock. vm.sh removes it. Not BUSY."
        fi
    done
    if ((bridge_up)); then
        echo "## sudo -n env LAB_NET=$LAB_NUM $here/network.sh status"
        out=$(sudo -n env LAB_NET="$LAB_NUM" "$here/network.sh" status 2>&1)
        rc=$?
        printf '%s\n' "$out"
        echo "status_rc=$rc"
        ((rc == 0)) || busy+=("network.sh status failed with exit $rc")
        echo "## experiment.py status-check"
        out=$(py status-check <<<"$out" 2>&1)
        rc=$?
        printf '%s\n' "$out"
        if ((rc > 1)); then
            busy+=("experiment.py status-check failed with exit $rc")
        elif ((rc == 1)); then
            while IFS= read -r line; do
                [[ -n $line ]] && busy+=("$line")
            done <<<"$out"
        fi
    fi
    echo "## test -w /dev/kvm"
    if test -w /dev/kvm; then echo kvm-ok; else busy+=("/dev/kvm is not writable"); fi
    if ((${#busy[@]})); then
        printf 'BUSY: %s\n' "${busy[@]}"
        return 1
    fi
    echo IDLE
}

cmd=${1:-}
case $cmd in
    idle)
        idle
        exit
        ;;
    root | derive | copy)
        [[ $# -eq 3 ]] || { echo "Usage: $0 $cmd <config> <run>" >&2; exit 2; }
        py "$cmd" "$2" "$3"
        exit
        ;;
    run) [[ $# -eq 3 ]] || { echo "Usage: $0 run <config> <run>" >&2; exit 2; } ;;
    *)
        echo "Usage: $0 idle | root|run|derive|copy <config> <run>" >&2
        exit 2
        ;;
esac

# ---------- The config. Nothing is created or started before it passes. ----------
# vm.sh adds a device for LAB_BALLOON, so a caller's value never reaches it.
unset LAB_BALLOON
if [[ $(id -u) -eq 0 ]]; then
    echo "Run this as your user. It uses sudo -n where it needs root." >&2
    exit 2
fi
unset LAB_NO_TPM LAB_DISK_BYTES LAB_DISK_FIRST LAB_BOOT_ISO LAB_MEM_MIB LAB_CORES DISPLAY WAYLAND_DISPLAY
values=$(py check "$2" "$3") || exit 2
# experiment.py check prints only shell-quoted assignments to these names.
ticket='' run_folder='' worktree='' branch='' name='' lab_pin='' run='' vm='' fw='' mac='' chain=''
root='' store_rel='' store_sha256='' loader_wait='' no_loader_cap='' hard_cap=''
qemu_timeout='' cap_seconds='' proto_seconds='' out='' vars='' config='' built='' quiet_after='' quiet_wait=''
vmdir='' lab_lock=''
eval "$values"
sock=$out/mon.sock
qsock=$out/qmp.sock
log=$out/prototype.log
times=$out/times.txt
shots=$out/shots
capture=$out/capture.pcapng
dumplog=$out/dumpcap.log
tap=${VM_TAP[$vm]}
vnc=$((5900 + VM_VNC[$vm]))
store_bytes=$(stat -c %s "$root/$store_rel")
proto_cmd_prefix="python3 -B $repo/tools/pxe-prototype/pxe_prototype.py "
proto_pattern="^python3 -B $repo/tools/pxe-prototype/pxe_prototype\\.py "

# The prototype of the default lab network runs in the host's network stack,
# and the prototype of another lab network in that network's namespace.
in_netns=()
[[ -n $PXE_NETNS ]] && in_netns=(ip netns exec "$PXE_NETNS")

# ---------- Guards ----------
# One command at a time in the run folder, and one lab run at a time on this
# lab network: lab_lock is <LAB_DIR>/runs/.lab<n>-run.lock, .lab-run.lock on
# the default one. Every child below gets 9>&- 8>&-, so no process outlives
# this script holding a lock.
exec 9>"$run_folder/.run.lock"
flock -n 9 || { echo "another command holds $run_folder/.run.lock" >&2; exit 4; }
exec 8>"$lab_lock"
flock -n 8 || { echo "another lab run on lab network $LAB_NUM holds $lab_lock" >&2; exit 4; }
utc=$(printf '%(%Y%m%dT%H%M%SZ)T' -1)
pre=$(idle 2>&1)
if ! grep -qx IDLE <<<"$pre"; then
    printf '%s\n' "$pre" >"$run_folder/refused-$run-$utc.txt"
    echo "REFUSED: lab network $LAB_NUM is not idle. See $run_folder/refused-$run-$utc.txt." >&2
    grep '^BUSY: ' <<<"$pre" >&2
    exit 4
fi
lab_head=$(git -C "$repo" rev-parse HEAD 2>&1)

mkdir -p "$out" "$vmdir" "$shots"
printf '%s\n' "$pre" >"$out/preflight.txt"
: >"$times"
: >"$log"
# The tools this run uses, from the checkout that lab_pin pins.
(cd "$repo" && sha256sum tools/lab/*.sh tools/lab/*.py tools/lab/lab.conf tools/pxe-prototype/*.py) >"$out/tools.sha256"

# stamp <label> [<EPOCHREALTIME reading>]: one line of times.txt. A stop
# rule passes the reading it counts from, so the stamp shows that time.
stamp() {
    local t=${2:-$EPOCHREALTIME} up _
    local us=${t#*.}
    read -r up _ </proc/uptime
    printf '%s %(%FT%T)T.%sZ epoch=%s uptime=%s\n' "$1" "${t%.*}" "${us:0:3}" "$t" "$up" >>"$times"
}
mon() { py mon "$sock" "$@"; }
fault() {
    stamp "lab-fault"
    echo "LAB FAULT in $run: $*" | tee -a "$out/fault.txt" >&2
}
# Counts the DISCOVERs of the run's VM per transaction ID (xid). A resend keeps
# its xid, so it counts once.
check_discovers() {
    local fields tshark_rc discovers
    fields=$(tshark -r - -Y "dhcp.option.dhcp == 1" -T fields -e eth.src -e dhcp.id <"$capture" 2>"$out/tshark-run.log")
    tshark_rc=$?
    discovers=$(py discovers "$mac" <<<"$fields")
    echo "capture_discovers=$discovers tshark_rc=$tshark_rc" >>"$times"
    if ((tshark_rc != 0 || discovers == 0)); then
        fault "tshark exited $tshark_rc, or the capture holds no DISCOVER from $mac."
        rc=3
    fi
}
alive() { [[ -n $1 && -e /proc/$1 ]]; }
running() { alive "$1" && [[ $(awk '/^State:/ {print $2}' "/proc/$1/status" 2>/dev/null) != Z ]]; }
descends() {
    local p=$1 n=0
    while [[ $p =~ ^[0-9]+$ ]] && ((p > 1 && n < 16)); do
        p=$(awk '/^PPid:/ {print $2}' "/proc/$p/status" 2>/dev/null)
        [[ $p == "$2" ]] && return 0
        n=$((n + 1))
    done
    return 1
}
# The one process that matches pgrep's arguments under a wrapper.
child_of() {
    local wrapper=$1 p found=''
    shift
    for p in $(pgrep "$@"); do
        [[ $p != "$wrapper" ]] && descends "$p" "$wrapper" && found+="$p "
    done
    found=${found% }
    [[ -n $found && $found != *' '* ]] && echo "$found"
}
record_proc() {
    local p=$2 k=0
    {
        echo "pid=$2 parent=$3"
        while [[ $p =~ ^[0-9]+$ ]] && ((p > 1 && k < 8)); do
            ps -o pid=,ppid=,user=,comm=,args= -p "$p" 2>&1
            [[ $p == "$3" ]] && break
            p=$(awk '/^PPid:/ {print $2}' "/proc/$p/status" 2>/dev/null)
            k=$((k + 1))
        done
        echo "## /proc/$2/cmdline"
        tr '\0' '\n' <"/proc/$2/cmdline"
    } >"$out/$1-proc.txt" 2>&1
    echo "$2" >"$out/$1.pid"
}
# True when the PID is still the process this run started.
ours() {
    local label=$1 pid=$2 parent=$3
    if [[ $label == swtpm ]]; then
        alive "$pid" && [[ $(cat "/proc/$pid/comm" 2>/dev/null) == swtpm ]] &&
            [[ $(tr '\0' ' ' 2>/dev/null <"/proc/$pid/cmdline") == *"dir=$vmdir/tpm"* ]]
        return
    fi
    alive "$pid" && descends "$pid" "$parent" || return 1
    case $label in
        prototype) [[ $(tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null) == "$proto_cmd_prefix"* ]] ;;
        dumpcap) [[ $(cat "/proc/$pid/comm" 2>/dev/null) == dumpcap ]] ;;
        qemu) [[ $(tr '\0' '\n' <"/proc/$pid/cmdline" 2>/dev/null | head -n 1) == qemu-system-x86_64 ]] ;;
        *) return 1 ;;
    esac
}
# Stop a process that runs as root under sudo: SIGINT, then TERM, each only
# to a PID that is still this run's.
stop_root() {
    local label=$1 pid=$2 wrapper=$3
    if [[ -z $pid ]] && running "$wrapper"; then
        case $label in
            prototype) pid=$(child_of "$wrapper" -f "$proto_pattern") ;;
            dumpcap) pid=$(child_of "$wrapper" -x dumpcap) ;;
        esac
        [[ -n $pid ]] && stamp "$label-found-late pid=$pid"
    fi
    if alive "$pid" && ! ours "$label" "$pid" "$wrapper"; then
        stamp "$label-pid-not-ours pid=$pid"
        pid=''
    fi
    if alive "$pid"; then
        stamp "$label-sigint pid=$pid"
        sudo -n kill -INT "$pid"
        for _ in $(seq 100); do alive "$pid" || break; sleep 0.1; done
        if ours "$label" "$pid" "$wrapper"; then
            stamp "$label-ignored-sigint"
            sudo -n kill -TERM "$pid"
            for _ in $(seq 50); do alive "$pid" || break; sleep 0.1; done
        fi
    elif running "$wrapper"; then
        stamp "$label-sigint-children-of wrapper=$wrapper"
        sudo -n pkill -INT -P "$wrapper"
    fi
    if [[ -n $wrapper ]]; then
        for _ in $(seq 150); do running "$wrapper" || break; sleep 0.1; done
        if running "$wrapper"; then
            stamp "$label-wrapper-still-running wrapper=$wrapper"
        else
            wait "$wrapper" 2>/dev/null
        fi
    fi
    if [[ -n $pid ]] && ours "$label" "$pid" "$wrapper"; then
        stamp "$label-still-running pid=$pid"
    elif ! running "$wrapper"; then
        stamp "$label-exited"
    fi
}
stop_vm() {
    [[ -S $sock ]] && mon quit >/dev/null 2>&1
    stamp quit-sent
    for _ in $(seq 150); do alive "$qpid" || break; sleep 0.1; done
    if ours qemu "$qpid" "$tpid"; then
        stamp quit-ignored
        kill "$qpid" 2>/dev/null
        for _ in $(seq 50); do alive "$qpid" || break; sleep 0.1; done
        if ours qemu "$qpid" "$tpid"; then
            stamp term-ignored
            kill -KILL "$qpid" 2>/dev/null
            for _ in $(seq 50); do alive "$qpid" || break; sleep 0.1; done
        fi
    fi
    alive "$qpid" || stamp vm-exited
}
stop_swtpm() {
    [[ $fw == uefi ]] || return 0
    [[ -z $spid ]] && spid=$(pgrep -x swtpm | while read -r p; do ours swtpm "$p" '' && echo "$p"; done | head -n 1)
    [[ -n $spid ]] || return 0
    # swtpm --terminate ends when QEMU closes its connection.
    for _ in $(seq 100); do ours swtpm "$spid" '' || break; sleep 0.1; done
    if ours swtpm "$spid" ''; then
        stamp "swtpm-did-not-exit pid=$spid"
        kill "$spid" 2>/dev/null
        for _ in $(seq 50); do ours swtpm "$spid" '' || break; sleep 0.1; done
        ours swtpm "$spid" '' && stamp "swtpm-still-running pid=$spid"
    else
        stamp swtpm-exited
    fi
}

tpid='' qpid='' spid='' proto_job='' proto_pid='' dump_job='' dump_pid='' qmp_job='' dnsmasq_lines=0 cleanup_done=0
cleanup() {
    # No signal may cut the cleanup short, and it counts as done only at its end.
    trap '' INT TERM HUP
    ((cleanup_done)) && return
    stamp cleanup
    [[ -z $qpid ]] && running "$tpid" && qpid=$(pgrep -P "$tpid" | head -n 1)
    if [[ -n $qpid ]] && ours qemu "$qpid" "$tpid"; then
        stop_vm
    fi
    if [[ -n $tpid ]]; then
        for _ in $(seq 20); do running "$tpid" || break; sleep 0.1; done
        if running "$tpid" && ! { [[ -n $qpid ]] && ours qemu "$qpid" "$tpid"; }; then
            stamp "timeout-term pid=$tpid"
            kill "$tpid" 2>/dev/null
        fi
        for _ in $(seq 200); do running "$tpid" || break; sleep 0.1; done
        if running "$tpid"; then
            stamp "timeout-still-running pid=$tpid"
        else
            wait "$tpid" 2>/dev/null
            echo "qemu_exit=$?" >>"$times"
        fi
    fi
    stop_swtpm
    # The QMP reader ends by itself when QEMU closes its socket.
    if [[ -n $qmp_job ]]; then
        for _ in $(seq 50); do running "$qmp_job" || break; sleep 0.1; done
        if running "$qmp_job"; then
            stamp "qmp-reader-term pid=$qmp_job"
            kill "$qmp_job" 2>/dev/null
            for _ in $(seq 50); do running "$qmp_job" || break; sleep 0.1; done
        fi
        if running "$qmp_job"; then
            stamp "qmp-reader-still-running pid=$qmp_job"
        else
            wait "$qmp_job" 2>/dev/null
            echo "qmp_reader_exit=$?" >>"$times"
        fi
        qmp_job=''
    fi
    # Let the last DHCP and TFTP packets reach the capture.
    sleep 2
    stop_root prototype "$proto_pid" "$proto_job"
    sleep 1
    stop_root dumpcap "$dump_pid" "$dump_job"
    tpid='' qpid='' proto_job='' proto_pid='' dump_job='' dump_pid=''
    if cp "$vmdir/serial.log" "$out/serial.log" 2>"$out/serial-copy.txt"; then stamp serial-copied; else stamp serial-copy-failed; fi
    sudo -n tail -n +"$((dnsmasq_lines + 1))" "$RUN_DIR/dnsmasq.log" >"$out/dnsmasq.log" 2>/dev/null
    stat -c '%w %y %s %n' "$vmdir"/* "$vmdir"/tpm/* >"$out/vmstate.txt" 2>&1
    rm -f "$sock" "$qsock"
    # The early-end rule's first proof: the same host boot, and no boot marker
    # in the journal between the VM's start and now.
    if [[ -n ${vm_start_epoch:-} ]]; then
        stamp "host-boot-after boot_id=$(cat /proc/sys/kernel/random/boot_id)"
        {
            echo "## journalctl --list-boots after the run"
            journalctl --list-boots --no-pager 2>&1 | tail -n 3
            echo "## journalctl --since @$vm_start_epoch, lines that start a boot"
            journalctl --since "@$vm_start_epoch" --no-pager -o short-iso 2>&1 | grep -E '^-- (Boot|Reboot)' || true
        } >>"$out/journal-boots.txt"
        echo "journal_boot_markers=$(journalctl --since "@$vm_start_epoch" --no-pager -o short-iso 2>/dev/null | grep -c -E '^-- (Boot|Reboot)')" >>"$times"
        echo "journal_window_lines=$(journalctl --since "@$vm_start_epoch" --no-pager -q 2>/dev/null | wc -l)" >>"$times"
    fi
    {
        echo "## after the run"
        py procs
        echo "procs_rc=$?"
        echo "## end"
    } >"$out/leftovers.txt" 2>&1
    stamp end
    cleanup_done=1
}
trap cleanup EXIT
trap 'exit 3' INT TERM HUP

# ---------- The run's record ----------
stamp start
{
    echo "ticket=$ticket run=$run vm=$vm fw=$fw chain=$chain name=$name"
    echo "config=$config sha256=$(sha256sum <"$config" | cut -c1-64)"
    echo "lab_net=$LAB_NUM bridge=$BRIDGE server_ip=$SERVER_IP pxe_netns=${PXE_NETNS:-host} pxe_if=$PXE_IF vm_prefix=$VM_PREFIX vmdir=$vmdir"
    echo "root=$root store=$store_rel store_sha256=$store_sha256 store_bytes=$store_bytes built=$built"
    echo "stop loader_wait=$loader_wait no_loader_cap=$no_loader_cap hard_cap=$hard_cap quiet_after=${quiet_after:-none} quiet_wait=$quiet_wait"
    echo "limits qemu_timeout=$qemu_timeout cap_seconds=$cap_seconds proto_seconds=$proto_seconds"
    printf 'stamp=%(%FT%T)TZ epoch=%s\n' -1 "$EPOCHREALTIME"
    echo "uptime=$(cut -d' ' -f1 /proc/uptime) boot=$(uptime -s 2>&1)"
    uname -r
    # shellcheck source=/dev/null
    (. /etc/os-release && echo "$PRETTY_NAME")
    echo "nproc=$(nproc)"
    free -m
    echo "lab_checkout=$repo lab_head=$lab_head lab_pin=$lab_pin pin_diff=none"
    echo "worktree=$worktree branch=$branch worktree_head=$(git -C "$worktree" rev-parse HEAD 2>&1)"
    echo "## git -C $worktree status --porcelain"
    git -C "$worktree" status --porcelain 2>&1
    timeout --version 2>&1 | head -n 1
    echo "## dpkg-query -W"
    dpkg-query -W qemu-system-x86 seabios ipxe-qemu ovmf swtpm dnsmasq-base tshark wireshark-common
    python3 --version
    echo "## firmware sha256"
    sha256sum "$OVMF_CODE" /usr/share/seabios/bios-256k.bin /usr/share/qemu/pxe-e1000.rom
    [[ $fw == uefi ]] && sha256sum "$vars"
    echo "## tools"
    cat "$out/tools.sha256"
    echo "## root files but boot.wim (size sha256 path)"
    (cd "$root" && find . -type f ! -name boot.wim -printf '%P\n' | sort | while IFS= read -r p; do
        printf '%s %s %s\n' "$(stat -c %s "$p")" "$(sha256sum <"$p" | cut -c1-64)" "$p"
    done)
    echo "boot.wim $(find "$root" -type f -name boot.wim -printf '%i %n %s %P\n')"
} >"$out/env.txt" 2>&1

# ---------- The fresh VM folder ----------
# vm.sh runs with LAB_DIR=$out, so the VM's folder is new for this run:
# $out/<vm>, or $out/lab<n>/<vm> on lab network n. A UEFI VM gets a checked
# copy of its variable store first, because vm.sh, with LAB_DIR moved, would
# not find the 2023 template.
{
    echo "vmdir=$vmdir (LAB_DIR=$out LAB_NET=$LAB_NUM for vm.sh)"
    ls -la "$vmdir"
    if [[ $fw == uefi ]]; then
        cp "$vars" "$vmdir/vars.fd"
        if cmp "$vars" "$vmdir/vars.fd"; then echo "vars.fd-is-template-copy"; fi
        sha256sum "$vars" "$vmdir/vars.fd"
        stat -c '%i %h %s %n' "$vars" "$vmdir/vars.fd"
    fi
} >"$out/vmfolder.txt" 2>&1
if [[ $fw == uefi ]] && ! grep -qx 'vars.fd-is-template-copy' "$out/vmfolder.txt"; then
    fault "the fresh vars.fd is not a copy of $vars"
    exit 3
fi

dnsmasq_lines=$(sudo -n wc -l "$RUN_DIR/dnsmasq.log" | cut -d' ' -f1)

# ---------- The PXE prototype ----------
# Under timeout, so it ends by itself even if this script is killed. ip netns
# exec runs the prototype in place of itself, so the process tree stays sudo,
# timeout, python3 on every lab network.
stamp prototype-start
sudo -n timeout -s INT -k 10 "$proto_seconds" "${in_netns[@]}" python3 -B "$repo/tools/pxe-prototype/pxe_prototype.py" \
    --server-ip "$SERVER_IP" --interface "$PXE_IF" --root "$root" --chain "$chain" --no-block-log \
    --log-file "$log" >"$out/prototype.out" 2>&1 9>&- 8>&- &
proto_job=$!
echo "$proto_job" >"$out/prototype-wrapper.pid"
for _ in $(seq 100); do grep -q ' started ' "$log" && break; alive "$proto_job" || break; sleep 0.1; done
proto_pid=$(child_of "$proto_job" -f "$proto_pattern")
if [[ -z $proto_pid ]]; then
    fault "no single prototype process under sudo wrapper $proto_job. See $out/prototype.out."
    exit 3
fi
record_proc prototype "$proto_pid" "$proto_job"
start_re=" started chain=$chain server_ip=${SERVER_IP//./\\.} interface=$PXE_IF root=$root dhcp_bind=0\\.0\\.0\\.0 dhcp_ports=67,4011 tftp=${SERVER_IP//./\\.}:69 bcd_uefi=boot\\\\uefi\\.bcd bcd_bios=boot\\\\bios\\.bcd .*answer_without_guid=false"
if ! grep -q "$start_re" "$log"; then
    fault "the prototype did not start with chain=$chain, root $root, ports 67 and 4011, and the default stores. See $out/prototype.out."
    exit 3
fi

# ---------- The capture ----------
stamp dumpcap-start
sudo -n dumpcap -i "$BRIDGE" -f 'udp and udp[8:2] != 3' -a "duration:$cap_seconds" -w - \
    >"$capture" 2>"$dumplog" 9>&- 8>&- &
dump_job=$!
echo "$dump_job" >"$out/dumpcap-wrapper.pid"
for _ in $(seq 100); do grep -q 'Capturing on' "$dumplog" && break; alive "$dump_job" || break; sleep 0.1; done
dump_pid=$(child_of "$dump_job" -x dumpcap)
if ! grep -q 'Capturing on' "$dumplog" || [[ -z $dump_pid ]]; then
    fault "dumpcap did not start. See $dumplog."
    exit 3
fi
record_proc dumpcap "$dump_pid" "$dump_job"
sleep 1

# ---------- The VM ----------
boot_id_before=$(cat /proc/sys/kernel/random/boot_id)
{
    echo "## journalctl --list-boots before the VM"
    journalctl --list-boots --no-pager 2>&1 | tail -n 3
} >"$out/journal-boots.txt"
stamp "host-boot-before boot_id=$boot_id_before"
vm_start_epoch=${EPOCHREALTIME%.*}
stamp vm-start
LAB_DIR=$out LAB_NET=$LAB_NUM timeout -k 15 "$qemu_timeout" "$here/vm.sh" "$vm" -display none \
    -monitor "unix:$sock,server,nowait" -qmp "unix:$qsock,server,nowait" >"$out/vm.out" 2>&1 9>&- 8>&- &
tpid=$!
echo "$tpid" >"$out/timeout.pid"
for _ in $(seq 300); do
    qpid=$(pgrep -P "$tpid" | head -n 1)
    [[ -S $sock && -n $qpid ]] && ours qemu "$qpid" "$tpid" && break
    running "$tpid" || break
    sleep 0.1
done
if [[ -z $qpid ]] || ! ours qemu "$qpid" "$tpid" || [[ ! -S $sock ]]; then
    # vm.sh refuses a start with no room for one more lab VM or under another
    # lab network's hold. Another lab network can take the room after the
    # idle check.
    refusal=$(grep -m 1 -E "^(Not starting |The lab host is held |Cannot read ${LAB_HOLD_FILE//./\\.}|Another lab script held the lab lock )" "$out/vm.out" 2>/dev/null)
    if [[ -n $refusal ]]; then
        fault "vm.sh refused to start the VM: $refusal"
    else
        fault "QEMU did not start within 30 s. See $out/vm.out."
    fi
    exit 3
fi
record_proc qemu "$qpid" "$tpid"
py qmp "$qsock" "$out/qmp-events.log" >"$out/qmp-reader.out" 2>&1 9>&- 8>&- &
qmp_job=$!
echo "$qmp_job" >"$out/qmp-reader.pid"
tr '\0' '\n' <"/proc/$qpid/cmdline" >"$out/qemu-cmdline.txt"
if ! { grep -qx "$VM_PREFIX-$vm" "$out/qemu-cmdline.txt" && grep -q "ifname=$tap," "$out/qemu-cmdline.txt" &&
    grep -qx "unix:$sock,server,nowait" "$out/qemu-cmdline.txt" && grep -qx "unix:$qsock,server,nowait" "$out/qemu-cmdline.txt" &&
    grep -q "mac=$mac" "$out/qemu-cmdline.txt"; }; then
    fault "the QEMU command line is not the $vm VM's with this run's monitor"
    exit 3
fi
ss -ltn "sport = :$vnc" >"$out/vnc.txt" 2>&1
if [[ $fw == uefi ]]; then
    grep -qx "if=pflash,format=raw,unit=1,file=$vmdir/vars.fd" "$out/qemu-cmdline.txt" ||
        { fault "QEMU does not use $vmdir/vars.fd"; exit 3; }
    for _ in $(seq 50); do
        spid=$(pgrep -x swtpm | while read -r p; do ours swtpm "$p" '' && echo "$p"; done | head -n 1)
        [[ -n $spid ]] && break
        sleep 0.1
    done
    if [[ -n $spid ]]; then record_proc swtpm "$spid" ''; else stamp no-swtpm-found; fi
fi

# ---------- Screendumps and the stop rule ----------
# A screendump about every second, one more at once when a new log line names
# a font, a .mui file, a \resources\ path, missing.sdi, or UnlockToken, and a
# last one before the stop.
n=0
shoot() {
    local why=$1 t0 t1 shot reply
    n=$((n + 1))
    shot=$(printf '%s/%04d.png' "$shots" "$n")
    t0=$EPOCHREALTIME
    reply=$(mon "screendump $shot -f png" 2>&1)
    t1=$EPOCHREALTIME
    printf '%s\t%s\t%s\t%s\t%s\n' "$n" "$t0" "$t1" "$why" "${reply//$'\n'/ }" >>"$shots/shots.tsv"
}
printf 'n\tepoch_before\tepoch_after\treason\thmp_reply\n' >"$shots/shots.tsv"
event_re='(kind=RRQ|transfer-finished).* file=[^ ]*(\\fonts\\|\\resources\\|\.ttf |\.mui |missing\.sdi |UnlockToken)'
quiet_re=''
[[ -n $quiet_after ]] && quiet_re="kind=RRQ file=[^ ]*${quiet_after//./\\.} "
# The stop rules count microseconds of real time from EPOCHREALTIME, so each
# value is a floor in real time from its start point. A rule can fire up to
# one pass of the loop, about 1 s, late.
realtime() {
    now_raw=$EPOCHREALTIME
    now_us=$((10#${now_raw//[!0-9]/}))
}
realtime
start=$now_us
done_at=0 quiet_at=0 seen=0 last_change=$now_us rule=''
while running "$qpid"; do
    shoot tick
    total=$(wc -l <"$log")
    if ((total > seen)); then
        new=$(tail -n +"$((seen + 1))" "$log" | head -n "$((total - seen))")
        seen=$total
        realtime
        last_change=$now_us
        ev=$(grep -i -E "$event_re" <<<"$new" | grep -o -E ' file=[^ ]*' | head -n 1)
        [[ -n $ev ]] && shoot "event${ev}"
        if ((done_at == 0)) && grep -q 'UnlockToken' <<<"$new"; then
            realtime
            done_at=$now_us
            stamp loader-request "$now_raw"
        fi
        if [[ -n $quiet_re ]] && ((quiet_at == 0)) && grep -q "$quiet_re" <<<"$new"; then
            realtime
            quiet_at=$now_us
            stamp quiet-request "$now_raw"
        fi
    fi
    realtime
    if ((done_at > 0 && now_us - done_at >= loader_wait * 1000000)); then rule="loader+$loader_wait"; break; fi
    if ((done_at == 0 && quiet_at > 0 && now_us - quiet_at >= quiet_wait * 1000000 && now_us - last_change >= quiet_wait * 1000000)); then
        rule="error-quiet+$quiet_wait"
        break
    fi
    if ((done_at == 0 && now_us - start >= no_loader_cap * 1000000)); then stamp no-loader-request "$now_raw"; rule="cap+$no_loader_cap"; break; fi
    if ((now_us - start >= hard_cap * 1000000)); then rule="hard-cap+$hard_cap"; break; fi
    sleep 1
done
if running "$qpid"; then
    shoot last
else
    stamp vm-ended-early
    rule="vm-ended-early"
fi
echo "stop-rule=$rule shots=$n" >>"$times"
stamp stop
stop_vm
cleanup
trap - EXIT
trap 'exit 3' INT TERM HUP

# ---------- Checks ----------
rc=0
if ! grep -q 'Packets received/dropped' "$dumplog"; then
    fault "dumpcap did not report its packet counts. See $dumplog."
    rc=3
fi
# Only a lab process of this lab network counts. Those of other lab networks
# are OTHER lines, the runs of other tickets.
if grep -q '^BUSY ' "$out/leftovers.txt"; then
    fault "a QEMU, dumpcap, swtpm, prototype, or lab check of lab network $LAB_NUM is still running. See $out/leftovers.txt."
    rc=3
elif ! grep -qE '^procs_rc=[01]$' "$out/leftovers.txt"; then
    fault "experiment.py procs failed after the run, so no process check was made. See $out/leftovers.txt."
    rc=3
fi
grep -q -E 'still-running|not-ours' "$times" && { fault "a process was not stopped cleanly. See $times."; rc=3; }
grep -q 'serial-copy-failed' "$times" && { fault "serial.log was not copied to $out. It is still in $vmdir."; rc=3; }
check_discovers
store_re="transfer-finished .* file=\\\\boot\\\\$fw\\.bcd path=$root/boot/$fw\\.bcd size=$store_bytes .*outcome=complete"
if grep -q "$store_re" "$log"; then echo "store_served=yes" >>"$times"; else echo "store_served=no" >>"$times"; fi
echo "run_exit=$rc" >>"$times"
exit "$rc"

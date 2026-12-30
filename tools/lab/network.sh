#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Creates or removes one PXE lab network: an isolated bridge, one tap device
# per lab VM, and a dnsmasq that only hands out addresses. dnsmasq runs in its
# own network namespace, joined to the bridge by a veth pair, so it does not
# hold UDP 67 in the lab host's network stack. When the uplink is off, "up"
# adds an nftables table before it creates the bridge. The table drops every
# IPv4 packet that the host forwards between the bridge and another interface,
# whatever net.ipv4.ip_forward says. "down" removes the table after the bridge.
# See docs/lab/setup.md and docs/lab/networks.md.
#
# LAB_NET=<n>, from 1 to 8, picks another lab network, and leaves the others
# as they are. Its bridge has no address, and an nftables netdev table drops
# every frame that the bridge passes up to the host's network stack or that
# the host sends out through the bridge. Its PXE prototype runs in its own
# namespace, joined to the bridge by a veth pair. See "Run several lab
# networks" in docs/lab/networks.md.
#
# "up" refuses to create a lab network when the host has no room for one more
# lab VM. LAB_EXCLUSIVE=1 makes "up" take the host for a timing run: it
# refuses while another lab network runs, and then no other lab network or
# lab VM starts until this one runs "up" without it, or "down".
#
# LAB_UPLINK=1 also gives the bridge an uplink for the M7 Windows Update check:
# the host forwards IPv4 from the bridge out of its default route with
# masquerade NAT, and dnsmasq hands out a DNS server. The uplink's table takes
# the place of the isolation table. It is off by default. An "up" without it
# removes an uplink that an earlier "up" added, and "down" always removes it.
#
# LAB_HOST_DHCP=1 runs dnsmasq in the lab host's own network stack, bound only
# to the bridge, and makes it send option 60 "PXEClient". Only the port 67 run
# of the M4 check uses it. It works only on the default lab network and not
# with LAB_UPLINK=1. An "up" without it moves dnsmasq back into its namespace.
# See "Run the DHCP server on the lab host" in docs/lab/networks.md.
# Usage: sudo [env LAB_NET=<n>] tools/lab/network.sh up|down|status
#        sudo env LAB_UPLINK=1 tools/lab/network.sh up
#        sudo env LAB_HOST_DHCP=1 tools/lab/network.sh up
#        sudo env LAB_EXCLUSIVE=1 [LAB_NET=<n>] tools/lab/network.sh up
set -euo pipefail
# shellcheck source=lab.conf
source "$(dirname "$0")/lab.conf"
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"

TAPS=("${VM_TAP[@]}")
PIDFILE=$RUN_DIR/dnsmasq.pid
# The host's settings as the first "up" with the uplink found them.
SAVED_SYSCTL=$RUN_DIR/uplink-sysctl.conf
UPLINK=${LAB_UPLINK:-0}
HOST_DHCP=${LAB_HOST_DHCP:-0}
EXCLUSIVE=${LAB_EXCLUSIVE:-0}

if [[ $(id -u) -ne 0 ]]; then
    echo "Run this with sudo." >&2
    exit 1
fi

dnsmasq_running() {
    [[ -s $PIDFILE ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null
}

stop_dnsmasq() {
    if dnsmasq_running; then
        kill "$(cat "$PIDFILE")"
        for _ in $(seq 50); do dnsmasq_running || break; sleep 0.1; done
    fi
    rm -f "$PIDFILE"
}

# The kernel gives a new link a random MAC. udev replaces it after "ip link
# add" returns, by the host's MACAddressPolicy= (systemd.link(5)). The kernel
# takes the link's IPv6 link-local from its MAC once the link is up and has
# carrier, and keeps it when the MAC changes later. A link that comes up
# before udev has set its MAC keeps a link-local from the old MAC, so "up"
# waits until udev has finished with each link before it raises the link. A
# link that an earlier "up" made is already finished, so the wait ends at
# once. Without a running systemd-udevd no link is ever finished, so each
# wait lasts the full 10 seconds.
wait_for_udev() {
    if ! udevadm wait --timeout=10 "/sys/class/net/$1"; then
        echo "udev did not finish with $1, so its MAC and link-local can change." >&2
    fi
}

uplink_on() {
    command -v nft >/dev/null && nft list table ip "$UPLINK_TABLE" >/dev/null 2>&1
}

isolated() {
    command -v nft >/dev/null && nft list table ip "$ISOLATE_TABLE" >/dev/null 2>&1
}

# The nft commands that replace the isolation table. The host forwards no IPv4
# packet between the bridge and another interface. A packet that comes in and
# goes out through the bridge passes. That covers a packet between two ports of
# the bridge. br_netfilter hands such a packet to this hook with the bridge as
# both devices (br_nf_forward_ip in the kernel's
# net/bridge/br_netfilter_hooks.c). It also covers a packet that the host
# routes back into the bridge, which stays in the lab. The host's own traffic
# with the bridge takes the input and output hooks, so the table never sees
# it. The rules match the bridge by name, so they work before the bridge
# exists.
isolation_nft() {
    cat <<NFT
table ip $ISOLATE_TABLE
delete table ip $ISOLATE_TABLE
table ip $ISOLATE_TABLE {
    chain forward {
        type filter hook forward priority filter; policy accept;
        iifname "$BRIDGE" oifname "$BRIDGE" accept
        iifname "$BRIDGE" counter drop
        oifname "$BRIDGE" counter drop
    }
}
NFT
}

add_uplink() {
    local out
    out=$(ip -4 route show default | awk '{ for (i = 1; i < NF; i++) if ($i == "dev") { print $(i + 1); exit } }')
    if [[ -z $out || $out == "$BRIDGE" ]]; then
        echo "The host has no IPv4 default route, so the lab has no uplink." >&2
        exit 1
    fi
    if [[ ! -e $SAVED_SYSCTL ]]; then
        # ip_forward comes first, because changing it also sets
        # all.accept_redirects to its opposite.
        {
            echo "net.ipv4.ip_forward = $(sysctl -n net.ipv4.ip_forward)"
            echo "net.ipv4.conf.all.accept_redirects = $(sysctl -n net.ipv4.conf.all.accept_redirects)"
        } >"$SAVED_SYSCTL.new"
        mv "$SAVED_SYSCTL.new" "$SAVED_SYSCTL"
    fi
    # One transaction replaces the whole table, so a second "up" adds no
    # duplicate rule. The policy stays accept, so other forwarded traffic on
    # the host is left to the host's own rules. NAT rewrites no packet that
    # connection tracking marks invalid, so the table drops such a packet from
    # the bridge instead of forwarding it with its lab address. A packet from
    # another interface with a source in the lab's subnet is forged, so the
    # table drops it before the masquerade can rewrite it and let replies in.
    # The same transaction deletes the isolation table. A drop in any base
    # chain on the forward hook ends the packet, so its drops would also stop
    # the uplink's traffic. The uplink's table drops the rest itself.
    nft -f - <<NFT
table ip $UPLINK_TABLE
delete table ip $UPLINK_TABLE
table ip $UPLINK_TABLE {
    chain forward {
        type filter hook forward priority filter; policy accept;
        iifname "$BRIDGE" oifname "$BRIDGE" accept
        iifname != "$BRIDGE" ip saddr $SUBNET counter drop
        iifname "$BRIDGE" oifname "$out" ct state invalid counter drop
        iifname "$BRIDGE" ip saddr $SUBNET oifname "$out" counter accept
        iifname "$out" oifname "$BRIDGE" ct state established,related counter accept
        iifname "$BRIDGE" counter drop
        oifname "$BRIDGE" counter drop
    }
    chain postrouting {
        type nat hook postrouting priority srcnat; policy accept;
        ip saddr $SUBNET oifname "$out" counter masquerade
    }
}
table ip $ISOLATE_TABLE
delete table ip $ISOLATE_TABLE
NFT
    sysctl -qw net.ipv4.ip_forward=1
}

remove_uplink() {
    # Forwarding goes back to its saved value before the rules go, so
    # forwarding that the uplink turned on never runs without the rules. One
    # transaction then puts the isolation table back and deletes the uplink's
    # table, so the bridge is never without rules.
    if [[ -e $SAVED_SYSCTL ]]; then
        sysctl -q -p "$SAVED_SYSCTL"
        rm -f "$SAVED_SYSCTL"
    fi
    if uplink_on; then
        {
            isolation_nft
            echo "table ip $UPLINK_TABLE"
            echo "delete table ip $UPLINK_TABLE"
        } | nft -f -
    fi
}

# Restarts a dnsmasq that runs in the wrong network stack or with other
# options, such as after the LAB_HOST_DHCP or uplink switch changed. Then
# starts dnsmasq if it does not run. "ip netns identify" prints nothing for a
# process in the host's network stack. dnsmasq does not keep the lab lock.
start_dnsmasq() {
    local pid netns=$DHCP_NETNS
    local -a args in_netns=(ip netns exec "$DHCP_NETNS")
    if [[ $HOST_DHCP == 1 ]]; then
        netns=
        in_netns=()
    fi
    mapfile -t args < <(lab_dnsmasq_args "$HOST_DHCP" "$UPLINK")
    if dnsmasq_running; then
        pid=$(cat "$PIDFILE")
        if [[ $(ip netns identify "$pid") != "$netns" ||
            $(tr '\0' '\n' <"/proc/$pid/cmdline" | tail -n +2) != "$(printf '%s\n' "${args[@]}")" ]]; then
            stop_dnsmasq
        fi
    fi
    if ! dnsmasq_running; then
        "${in_netns[@]}" dnsmasq "${args[@]}" 9<&-
    fi
}

# Turns off IPv6 on a link of another lab network before it comes up, so the
# host's stack gives the link no address and sends nothing through it.
no_ipv6() {
    if [[ -e /proc/sys/net/ipv6/conf/$1/disable_ipv6 ]]; then
        echo 1 >"/proc/sys/net/ipv6/conf/$1/disable_ipv6"
    fi
}

# Creates the veth pair <bridge end> <namespace end> into <namespace> and
# joins the bridge end to the bridge. A veth left from a namespace that is
# gone would block the new pair.
add_netns_veth() {
    local netns=$1 veth=$2 inner=$3
    if [[ ! -e /run/netns/$netns ]]; then
        if ip link show "$veth" >/dev/null 2>&1; then
            ip link del "$veth"
        fi
        ip netns add "$netns"
    fi
    if ! ip link show "$veth" >/dev/null 2>&1; then
        ip link add "$veth" type veth peer name "$inner" netns "$netns"
    fi
    wait_for_udev "$veth"
    if [[ $LAB_NUM != 0 ]]; then
        no_ipv6 "$veth"
    fi
    ip link set "$veth" master "$BRIDGE" up
    ip -n "$netns" link set lo up
}

# The nft commands that replace the table of another lab network. The table
# has a base chain on the bridge's ingress hook and one on its egress hook.
# The ingress chain drops every frame that the bridge passes up to the host's
# network stack. The egress chain drops every frame that the host sends out
# through the bridge. A frame that the bridge forwards from one port to
# another passes neither hook, because the bridge sends it out through the
# other port. A capture on the bridge gets a frame before the ingress hook.
netdev_isolation_nft() {
    cat <<NFT
table netdev $ISOLATE_TABLE
delete table netdev $ISOLATE_TABLE
table netdev $ISOLATE_TABLE {
    chain ingress {
        type filter hook ingress device "$BRIDGE" priority filter; policy drop;
        counter drop
    }
    chain egress {
        type filter hook egress device "$BRIDGE" priority filter; policy drop;
        counter drop
    }
}
NFT
}

netdev_isolated() {
    nft list table netdev "$ISOLATE_TABLE" >/dev/null 2>&1
}

# Builds another lab network. The bridge stays down until its table is in
# place, and it gets no address.
build_extra() {
    local owner=${SUDO_USER:-root}
    mkdir -p "$RUN_DIR"
    if ! ip link show "$BRIDGE" >/dev/null 2>&1; then
        ip link add "$BRIDGE" type bridge
    fi
    wait_for_udev "$BRIDGE"
    netdev_isolation_nft | nft -f -
    no_ipv6 "$BRIDGE"
    ip addr flush dev "$BRIDGE"
    ip link set "$BRIDGE" up
    for tap in "${TAPS[@]}"; do
        ip link show "$tap" >/dev/null 2>&1 || ip tuntap add dev "$tap" mode tap user "$owner"
        wait_for_udev "$tap"
        no_ipv6 "$tap"
        ip link set "$tap" master "$BRIDGE" up
    done
    add_netns_veth "$PXE_NETNS" "$PXE_VETH" "$PXE_IF"
    ip -n "$PXE_NETNS" addr replace "$SERVER_IP/$PREFIX" dev "$PXE_IF"
    ip -n "$PXE_NETNS" link set "$PXE_IF" up
    add_netns_veth "$DHCP_NETNS" "$DHCP_VETH" "$DHCP_IF"
    ip -n "$DHCP_NETNS" addr replace "$DHCP_IP/$PREFIX" dev "$DHCP_IF"
    ip -n "$DHCP_NETNS" link set "$DHCP_IF" up
    start_dnsmasq
}

# Removes another lab network. The table goes after the bridge is down and
# has no ports, and before the bridge goes.
remove_extra() {
    stop_dnsmasq
    for veth in "$DHCP_VETH" "$PXE_VETH"; do
        if ip link show "$veth" >/dev/null 2>&1; then
            ip link del "$veth"
        fi
    done
    for netns in "$DHCP_NETNS" "$PXE_NETNS"; do
        if [[ -e /run/netns/$netns ]]; then
            ip netns del "$netns"
        fi
    done
    for tap in "${TAPS[@]}"; do
        if ip link show "$tap" >/dev/null 2>&1; then
            ip link del "$tap"
        fi
    done
    if ip link show "$BRIDGE" >/dev/null 2>&1; then
        ip link set "$BRIDGE" down
    fi
    if netdev_isolated; then
        nft delete table netdev "$ISOLATE_TABLE"
    fi
    if ip link show "$BRIDGE" >/dev/null 2>&1; then
        ip link del "$BRIDGE"
    fi
    rm -rf "$RUN_DIR"
}

# Removes the hold file when it names this lab network.
release_hold() {
    if [[ $(lab_holder) == "$LAB_NUM" ]]; then
        rm -f "$LAB_HOLD_FILE"
    fi
}

# What "up" prints and does when a command fails: it names the command, and
# removes a lab network that this "up" began, so no half-built network stays.
up_failed() {
    local line=$1 command=$2
    set +e
    trap - ERR
    echo "network.sh up failed at line $line: $command" >&2
    if [[ $fresh == 1 ]]; then
        echo "Removing what this up built of lab network $LAB_NUM." >&2
        remove_network >/dev/null
        echo "Fix the cause, then run the same up command again." >&2
    else
        echo "Lab network $LAB_NUM ran before this up. Run the same up command again, or $LAB_SUDO $0 down to remove it." >&2
    fi
    exit 1
}

up() {
    if [[ $UPLINK != 0 && $UPLINK != 1 ]]; then
        echo "LAB_UPLINK must be 0 or 1." >&2
        exit 2
    fi
    if [[ $UPLINK == 1 && $LAB_NUM != 0 ]]; then
        echo "The uplink works only on the default lab network, 0." >&2
        exit 2
    fi
    lab_host_dhcp_check "$HOST_DHCP" "$UPLINK" "$LAB_NUM" || exit 2
    if [[ $EXCLUSIVE != 0 && $EXCLUSIVE != 1 ]]; then
        echo "LAB_EXCLUSIVE must be 0 or 1." >&2
        exit 2
    fi
    if ! command -v nft >/dev/null; then
        echo "The lab network needs nft. Install the nftables package." >&2
        exit 1
    fi
    lab_lock
    lab_check_hold || exit 1
    if [[ $EXCLUSIVE == 1 ]]; then
        lab_running | lab_take_refusal "$LAB_NUM" || exit 1
    fi
    fresh=0
    if ! ip link show "$BRIDGE" >/dev/null 2>&1; then
        fresh=1
        lab_host_room "starting lab network $LAB_NUM" "$VM_MEM_MIB" "$VM_CORES" "a lab network needs room for one VM," || exit 1
    fi
    set -E
    trap 'up_failed "$LINENO" "$BASH_COMMAND"' ERR
    if [[ $LAB_NUM == 0 ]]; then
        build_default
    else
        build_extra
    fi
    if [[ $EXCLUSIVE == 1 ]]; then
        lab_hold_write "$LAB_NUM"
    else
        release_hold
    fi
    trap - ERR
    set +E
    status
}

# Builds the default lab network.
build_default() {
    local owner=${SUDO_USER:-root}
    # The isolation table goes in before the bridge exists. An uplink that is
    # on keeps its own table until add_uplink or remove_uplink replaces it.
    if ! uplink_on; then
        isolation_nft | nft -f -
    fi
    mkdir -p "$RUN_DIR"
    ip link show "$BRIDGE" >/dev/null 2>&1 || ip link add "$BRIDGE" type bridge
    wait_for_udev "$BRIDGE"
    ip addr replace "$SERVER_IP/$PREFIX" dev "$BRIDGE"
    ip link set "$BRIDGE" up
    for tap in "${TAPS[@]}"; do
        ip link show "$tap" >/dev/null 2>&1 || ip tuntap add dev "$tap" mode tap user "$owner"
        wait_for_udev "$tap"
        ip link set "$tap" master "$BRIDGE" up
    done
    if [[ ! -e /run/netns/$DHCP_NETNS ]]; then
        # A veth left from a namespace that is gone would block the new pair.
        ip link show "$DHCP_VETH" >/dev/null 2>&1 && ip link del "$DHCP_VETH"
        ip netns add "$DHCP_NETNS"
    fi
    if ! ip link show "$DHCP_VETH" >/dev/null 2>&1; then
        ip link add "$DHCP_VETH" type veth peer name "$DHCP_IF" netns "$DHCP_NETNS"
    fi
    wait_for_udev "$DHCP_VETH"
    ip link set "$DHCP_VETH" master "$BRIDGE" up
    ip -n "$DHCP_NETNS" link set lo up
    ip -n "$DHCP_NETNS" addr replace "$DHCP_IP/$PREFIX" dev "$DHCP_IF"
    ip -n "$DHCP_NETNS" link set "$DHCP_IF" up
    if [[ $UPLINK == 1 ]]; then
        add_uplink
    else
        remove_uplink
    fi
    start_dnsmasq
}

# Removes the default lab network.
remove_default() {
    remove_uplink
    stop_dnsmasq
    ip link show "$DHCP_VETH" >/dev/null 2>&1 && ip link del "$DHCP_VETH"
    [[ -e /run/netns/$DHCP_NETNS ]] && ip netns del "$DHCP_NETNS"
    for tap in "${TAPS[@]}"; do
        ip link show "$tap" >/dev/null 2>&1 && ip link del "$tap"
    done
    ip link show "$BRIDGE" >/dev/null 2>&1 && ip link del "$BRIDGE"
    # The isolation table goes last, after the bridge that it guards.
    if isolated; then
        nft delete table ip "$ISOLATE_TABLE"
    fi
}

remove_network() {
    if [[ $LAB_NUM == 0 ]]; then
        remove_default
    else
        remove_extra
    fi
}

down() {
    lab_lock
    remove_network
    release_hold
    if [[ $LAB_NUM == 0 ]]; then
        echo "Lab network removed."
    else
        echo "Lab network $LAB_NUM removed."
    fi
}

status() {
    if [[ $LAB_NUM == 0 ]]; then
        status_default
    else
        status_extra
    fi
    if [[ -n $(lab_holder) ]]; then
        echo "The lab host is held for a timing run by lab network $(lab_holder)."
    fi
}

status_extra() {
    ip -br link show "$BRIDGE" 2>/dev/null || echo "$BRIDGE is missing"
    if [[ -e /proc/sys/net/ipv6/conf/$BRIDGE/disable_ipv6 ]]; then
        echo "net.ipv6.conf.$BRIDGE.disable_ipv6 = $(cat "/proc/sys/net/ipv6/conf/$BRIDGE/disable_ipv6")"
    fi
    for tap in "${TAPS[@]}"; do
        ip -br link show "$tap" 2>/dev/null || echo "$tap is missing"
    done
    for veth in "$PXE_VETH" "$DHCP_VETH"; do
        ip -br link show "$veth" 2>/dev/null || echo "$veth is missing"
    done
    if [[ -e /run/netns/$PXE_NETNS ]]; then
        echo "The PXE prototype of lab network $LAB_NUM runs in namespace $PXE_NETNS:"
        ip -n "$PXE_NETNS" -br addr show "$PXE_IF" 2>/dev/null || echo "$PXE_IF is missing in $PXE_NETNS"
    else
        echo "Namespace $PXE_NETNS is missing"
    fi
    if dnsmasq_running; then
        echo "dnsmasq is running in namespace $DHCP_NETNS at $DHCP_IP, pid $(cat "$PIDFILE"), log $RUN_DIR/dnsmasq.log, leases $RUN_DIR/dnsmasq.leases"
        echo "dnsmasq options: $(tr '\0' '\n' <"/proc/$(cat "$PIDFILE")/cmdline" | sed -n 's/^--dhcp-option=//p' | paste -sd ' ')"
        ip netns exec "$DHCP_NETNS" ss -ulpn 'sport = :67'
    else
        echo "dnsmasq is not running"
    fi
    if netdev_isolated; then
        # Without counters (-s), so two status runs give the same text.
        echo "The host takes no part in $BRIDGE. The rules:"
        nft -s list table netdev "$ISOLATE_TABLE"
    else
        echo "Found no table netdev $ISOLATE_TABLE, so the host's network stack can send and receive on $BRIDGE. Run $LAB_SUDO $0 up to add the table."
    fi
}

status_default() {
    ip -br addr show "$BRIDGE" 2>/dev/null || echo "$BRIDGE is missing"
    for tap in "${TAPS[@]}"; do
        ip -br link show "$tap" 2>/dev/null || echo "$tap is missing"
    done
    ip -br link show "$DHCP_VETH" 2>/dev/null || echo "$DHCP_VETH is missing"
    if dnsmasq_running; then
        local pid
        local -a in_netns=()
        pid=$(cat "$PIDFILE")
        if [[ $(ip netns identify "$pid") == "$DHCP_NETNS" ]]; then
            in_netns=(ip netns exec "$DHCP_NETNS")
            echo "dnsmasq is running in namespace $DHCP_NETNS at $DHCP_IP, pid $pid, log $RUN_DIR/dnsmasq.log, leases $RUN_DIR/dnsmasq.leases"
        else
            echo "dnsmasq is running in the lab host's network stack on $BRIDGE at $SERVER_IP, pid $pid, log $RUN_DIR/dnsmasq.log, leases $RUN_DIR/dnsmasq.leases"
        fi
        echo "dnsmasq options: $(tr '\0' '\n' <"/proc/$pid/cmdline" | sed -nE 's/^--dhcp-option(-force)?=//p' | paste -sd ' ')"
        "${in_netns[@]}" ss -ulpn 'sport = :67'
    else
        echo "dnsmasq is not running"
    fi
    if uplink_on; then
        echo "The uplink is on. net.ipv4.ip_forward = $(sysctl -n net.ipv4.ip_forward). Its rules:"
        nft list table ip "$UPLINK_TABLE"
    else
        echo "The uplink is off. net.ipv4.ip_forward = $(sysctl -n net.ipv4.ip_forward)."
        if isolated; then
            # Without counters (-s), so two status runs give the same text.
            echo "The host forwards no IPv4 packet between $BRIDGE and another interface. The rules:"
            nft -s list table ip "$ISOLATE_TABLE"
        else
            echo "Found no table ip $ISOLATE_TABLE, so no rule stops the host from forwarding IPv4 between $BRIDGE and another interface. Run sudo $0 up to add the table."
        fi
    fi
}

case ${1:-} in
    up) up ;;
    down) down ;;
    status) status ;;
    *) echo "Usage: sudo [env LAB_NET=<n>] $0 up|down|status" >&2; exit 2 ;;
esac

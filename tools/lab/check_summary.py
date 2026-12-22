"""Summarize a check.sh run: one PASS or FAIL line per check, then RESULT.

Usage: python3 check_summary.py <evidence folder>
The folder holds cpu-flags.txt, versions.txt, dhcp-fields.tsv,
prototype.log, vms.tsv, qemu-<vm>.log, and serial-<vm>.log, which check.sh
writes. vms.tsv names the VMs that the check booted, with the MAC address,
SMBIOS UUID, and option 93 value of each, in the VMs' lab network. A folder
from before vms.tsv checks the three VMs that a check booted before check.sh
wrote vms.tsv, with the values of the default lab network. When vm.sh refused
to start a VM, the summary gives vm.sh's reason for that VM in place of its
tests. Exits 1 when a check fails.
"""

import re
import sys
from pathlib import Path

# name: (MAC address, SMBIOS UUID, option 93 value) of the three VMs that a
# check booted before check.sh wrote vms.tsv, as lab.conf gives them for the
# default lab network. A check of the fourth VM, uefi2, always has vms.tsv.
VMS = {
    "uefi": ("52:54:00:41:00:11", "4c414200-0000-4000-8000-000000000011", "7"),
    "uefi2023": ("52:54:00:41:00:12", "4c414200-0000-4000-8000-000000000012", "7"),
    "bios": ("52:54:00:41:00:21", "4c414200-0000-4000-8000-000000000021", "0"),
}
DISCOVER, ACK = "1", "5"

# The packages that step 1 of docs/lab-setup.md installs, one per line.
# check.sh writes a package_<name> line to versions.txt for each.
PACKAGES_FILE = Path(__file__).with_name("packages.txt")

# The start of each message with which vm.sh refuses to start a VM, from
# lab_room and lab_check_hold in lib.sh. check.sh counts the room for its VMs
# before it starts the capture and the prototype, and another lab network can
# take that room before the check's vm.sh calls run.
REFUSAL = re.compile(r"^(Not starting \S+ in lab network \d|The lab host is held for a timing run|Cannot read \S+, so a lab network may hold)")

# The processor features that Windows 11 needs, with their flags in
# /proc/cpuinfo. The Test lab section of docs/roadmap.md lists the features.
# Linux names the flags in arch/x86/include/asm/cpufeatures.h.
CPU_FEATURES = {
    "PAE": "pae",
    "NX": "nx",
    "SSE4.1": "sse4_1",
    "CMPXCHG16B": "cx16",
    "LAHF/SAHF": "lahf_lm",
    "PrefetchW": "3dnowprefetch",
    "SSE4.2": "sse4_2",
    "POPCNT": "popcnt",
}


def join(names):
    """Join names as "a", "a and b", or "a, b, and c"."""
    if len(names) < 3:
        return " and ".join(names)
    return ", ".join(names[:-1]) + ", and " + names[-1]


def cpu_result(path):
    """The result for the host CPU, from the flags lines of /proc/cpuinfo.

    Each logical processor has its own flags line. A feature counts only when
    every flags line lists it.
    """
    text = path.read_text(errors="replace") if path.exists() else ""
    flag_sets = [set(m.group(1).split()) for m in re.finditer(r"^flags\s*:(.*)$", text, re.MULTILINE)]
    if not flag_sets:
        return False, f"host CPU: found no flags line in {path.name}"
    missing = [f"{name} ({flag})" for name, flag in CPU_FEATURES.items() if not all(flag in flags for flags in flag_sets)]
    if missing:
        return False, "host CPU: lacks " + join(missing)
    return True, "host CPU: has " + join(list(CPU_FEATURES))


def packages():
    """The packages in packages.txt, in order."""
    return PACKAGES_FILE.read_text().split()


def package_result(path):
    """The result for the step 1 packages, from the package_ lines of versions.txt.

    A package counts as missing when its line says missing or is not there.
    """
    text = path.read_text(errors="replace") if path.exists() else ""
    versions = dict(re.findall(r"^package_(\S+?)=(.*)$", text, re.MULTILINE))
    expected = packages()
    missing = [name for name in expected if versions.get(name, "missing") in ("missing", "")]
    if missing:
        return False, "packages: missing " + join(missing)
    return True, f"packages: all {len(expected)} packages of step 1 are installed"


def dhcp_rows(path):
    """Rows of chaddr, message type, option 93, option 97 UUID, yiaddr."""
    rows = []
    for line in path.read_text().splitlines():
        fields = (line.split("\t") + [""] * 5)[:5]
        rows.append([f.split(",")[0] for f in fields])
    return rows


def answered_on_4011(log_lines):
    """MAC addresses whose port 4011 REQUEST got an ACK from the prototype.

    Two VMs can use the same xid, so each ACK goes to the MAC address of the
    latest REQUEST with that xid. The prototype logs a reply right after the
    request it answers.
    """
    latest, answered = {}, set()
    for line in log_lines:
        received = re.search(r"dhcp-received port=4011 .*xid=(\w+) mac=([0-9a-f:]+)", line)
        if received:
            latest[received.group(1)] = received.group(2)
        sent = re.search(r"dhcp-sent port=4011 .*type=ACK xid=(\w+) ", line)
        if sent and sent.group(1) in latest:
            answered.add(latest[sent.group(1)])
    return answered


def checked_vms(out):
    """The VMs that the check booted, from vms.tsv, or VMS when it is missing."""
    path = out / "vms.tsv"
    if not path.exists():
        return VMS
    vms = {}
    for line in path.read_text().splitlines():
        if line.strip():
            name, mac, uuid, arch = line.split("\t")
            vms[name] = (mac, uuid, arch)
    return vms


def refusal(path):
    """vm.sh's message when it refused to start the VM, or None."""
    text = path.read_text(errors="replace") if path.exists() else ""
    for line in text.splitlines():
        if REFUSAL.match(line):
            return line
    return None


def main(out):
    rows = dhcp_rows(out / "dhcp-fields.tsv")
    answered = answered_on_4011((out / "prototype.log").read_text().splitlines())
    results = [cpu_result(out / "cpu-flags.txt"), package_result(out / "versions.txt")]
    for vm, (mac, uuid, arch) in checked_vms(out).items():
        refusal_line = refusal(out / f"qemu-{vm}.log")
        if refusal_line:
            results.append((False, f"{vm}: vm.sh refused to start it, so its tests did not run: {refusal_line}"))
            continue
        mine = [r for r in rows if r[0] == mac]
        results.append((
            any(r[1] == DISCOVER and r[2] == arch and r[3] == uuid for r in mine),
            f"{vm}: PXE DISCOVER from {mac} carries option 93 = {arch} and option 97 = {uuid}",
        ))
        leases = [r[4] for r in mine if r[1] == ACK and r[4] not in ("", "0.0.0.0")]
        results.append((bool(leases), f"{vm}: dnsmasq gave an address" + (f" ({leases[0]})" if leases else "")))
        results.append((mac in answered, f"{vm}: the PXE prototype answered on port 4011"))
        if arch == "7":
            serial = out / f"serial-{vm}.log"
            text = serial.read_text(errors="replace") if serial.exists() else ""
            refused = "NBP file downloaded successfully" in text and re.search(
                r"failed to load Boot\w+ .*Access Denied", text
            )
            results.append((bool(refused), f"{vm}: Secure Boot refused the unsigned boot program"))
    failed = sum(1 for ok, _ in results if not ok)
    for ok, text in results:
        print(("PASS " if ok else "FAIL ") + text)
    print("RESULT " + ("PASS" if failed == 0 else f"FAIL ({failed} checks failed)"))
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.exit(main(Path(sys.argv[1])))

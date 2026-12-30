"""Tests for check_summary.py, with evidence shaped like a real check.sh run."""

import re
import tempfile
import unittest.mock
import unittest
from pathlib import Path

import check_summary

LAB_SETUP = Path(__file__).resolve().parents[2] / "docs" / "lab" / "setup.md"

UEFI = ("52:54:00:41:00:11", "4c414200-0000-4000-8000-000000000011")
UEFI2023 = ("52:54:00:41:00:12", "4c414200-0000-4000-8000-000000000012")
BIOS = ("52:54:00:41:00:21", "4c414200-0000-4000-8000-000000000021")

DENIED = """>>Start PXE over IPv4.
  NBP filename is boot\\x64\\wdsmgfw.efi
  NBP file downloaded successfully.
BdsDxe: failed to load Boot0002 "UEFI PXEv4 (MAC:525400410011)" from PciRoot(0x0)/Pci(0x3,0x0): Access Denied
"""
STARTED = """>>Start PXE over IPv4.
  NBP file downloaded successfully.
BdsDxe: starting Boot0002 "UEFI PXEv4 (MAC:525400410011)" from PciRoot(0x0)/Pci(0x3,0x0)
"""

# The start of the flags line of an Intel Xeon in a cloud container. It has
# all eight processor features that Windows 11 needs.
FLAGS = (
    "fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 ss ht"
    " syscall nx pdpe1gb rdtscp lm constant_tsc rep_good nopl xtopology nonstop_tsc cpuid tsc_known_freq pni"
    " pclmulqdq ssse3 fma cx16 pcid sse4_1 sse4_2 x2apic movbe popcnt tsc_deadline_timer aes xsave avx f16c"
    " rdrand hypervisor lahf_lm abm 3dnowprefetch cpuid_fault ssbd ibrs ibpb stibp ibrs_enhanced fsgsbase"
    " tsc_adjust bmi1 hle avx2 smep bmi2 erms invpcid rtm avx512f avx512dq rdseed adx smap"
)
# Name and /proc/cpuinfo flag of each feature, as in the Test lab section.
FEATURES = (
    ("PAE", "pae"),
    ("NX", "nx"),
    ("SSE4.1", "sse4_1"),
    ("CMPXCHG16B", "cx16"),
    ("LAHF/SAHF", "lahf_lm"),
    ("PrefetchW", "3dnowprefetch"),
    ("SSE4.2", "sse4_2"),
    ("POPCNT", "popcnt"),
)


def cpu_flags(*lines):
    """The flags lines that check.sh copies from /proc/cpuinfo, one per processor."""
    return "".join(f"flags\t\t: {line}\n" for line in lines)


def without(flag, line=FLAGS):
    words = line.split()
    assert flag in words
    return " ".join(word for word in words if word != flag)


def versions(missing=()):
    """versions.txt as check.sh writes it, with the given packages missing."""
    lines = ["date_utc=2026-12-16T22:00:00Z", "kvm=yes"]
    for name in check_summary.packages():
        lines.append(f"package_{name}=" + ("missing" if name in missing else "1.0-1ubuntu1"))
    lines.append("virt_firmware=25.2")
    return "\n".join(lines) + "\n"


def step_1_packages():
    """The packages of the apt-get install command in step 1 of docs/lab/setup.md."""
    text = LAB_SETUP.read_text()
    section = text.split("\n## 1. Install the packages\n", 1)[1].split("\n## ", 1)[0]
    commands = re.findall(r"^sudo .*apt-get install -y (.+)$", section, re.MULTILINE)
    assert len(commands) == 1, commands
    return commands[0].split()


def dhcp_rows(bios_uuid=BIOS[1]):
    rows = []
    for (mac, uuid), arch, address in ((UEFI, "7", "10.41.0.176"), (UEFI2023, "7", "10.41.0.177"), (BIOS, "0", "10.41.0.192")):
        if mac == BIOS[0]:
            uuid = bios_uuid
            # iPXE's option 61 repeats the MAC address, so tshark can print it twice.
            mac_field = f"{mac},{mac}"
        else:
            mac_field = mac
        rows.append(f"{mac_field}\t1\t{arch}\t{uuid}\t0.0.0.0")
        rows.append(f"{mac}\t2\t\t\t{address}")
        rows.append(f"{mac}\t5\t\t\t{address}")
    return "\n".join(rows) + "\n"


def prototype_log(macs=(UEFI[0], UEFI2023[0], BIOS[0])):
    lines = []
    for mac in macs:
        # Both emulated UEFI VMs used the same xid in a real run.
        xid = "d876ad38" if mac == BIOS[0] else "3d7fb416"
        lines.append(f"t dhcp-received port=4011 source=x type=REQUEST xid={xid} mac={mac} arch=0007")
        lines.append(f"t dhcp-sent port=4011 destination=x type=ACK xid={xid} firmware=uefi-x64 step=first file=boot\\x64\\wdsmgfw.efi")
    return "\n".join(lines) + "\n"


class CheckSummaryTest(unittest.TestCase):
    def run_summary(
        self, fields, log, serial_uefi=DENIED, serial_uefi2023=DENIED, flags=cpu_flags(*[FLAGS] * 4), packages=versions()
    ):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            if flags is not None:
                (out / "cpu-flags.txt").write_text(flags)
            if packages is not None:
                (out / "versions.txt").write_text(packages)
            (out / "dhcp-fields.tsv").write_text(fields)
            (out / "prototype.log").write_text(log)
            (out / "serial-uefi.log").write_text(serial_uefi)
            (out / "serial-uefi2023.log").write_text(serial_uefi2023)
            with unittest.mock.patch("builtins.print") as printed:
                code = check_summary.main(out)
            lines = [call.args[0] for call in printed.call_args_list]
        return code, lines

    def test_a_good_run_passes(self):
        code, lines = self.run_summary(dhcp_rows(), prototype_log())
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], "RESULT PASS")
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 13)
        self.assertIn("PASS host CPU: has PAE, NX, SSE4.1, CMPXCHG16B, LAHF/SAHF, PrefetchW, SSE4.2, and POPCNT", lines)
        self.assertIn("PASS packages: all 16 packages of step 1 are installed", lines)

    def test_a_cpu_without_one_feature_fails(self):
        for name, flag in FEATURES:
            with self.subTest(flag=flag):
                code, lines = self.run_summary(dhcp_rows(), prototype_log(), flags=cpu_flags(*[without(flag)] * 4))
                self.assertEqual(code, 1)
                self.assertIn(f"FAIL host CPU: lacks {name} ({flag})", lines)
                self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")
                # The other tests still run, so one run reports every problem.
                self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 12)

    def test_a_cpu_without_several_features_names_each(self):
        code, lines = self.run_summary(
            dhcp_rows(), prototype_log(), flags=cpu_flags(without("3dnowprefetch", without("sse4_1")))
        )
        self.assertEqual(code, 1)
        self.assertIn("FAIL host CPU: lacks SSE4.1 (sse4_1) and PrefetchW (3dnowprefetch)", lines)

    def test_a_feature_missing_from_one_processor_fails(self):
        code, lines = self.run_summary(
            dhcp_rows(), prototype_log(), flags=cpu_flags(FLAGS, FLAGS, without("nx"), FLAGS)
        )
        self.assertEqual(code, 1)
        self.assertIn("FAIL host CPU: lacks NX (nx)", lines)

    def test_no_flags_line_fails(self):
        # On a CPU with VMX, /proc/cpuinfo also has a "vmx flags" line, which
        # is not the flags line.
        no_flags = "processor\t: 0\nmodel name\t: Intel(R) Xeon(R) Processor\nvmx flags\t: vnmi ept\n"
        for flags in (no_flags, "", None):
            with self.subTest(flags=flags):
                code, lines = self.run_summary(dhcp_rows(), prototype_log(), flags=flags)
                self.assertEqual(code, 1)
                self.assertIn("FAIL host CPU: found no flags line in cpu-flags.txt", lines)
                self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")

    def test_a_missing_package_fails(self):
        code, lines = self.run_summary(dhcp_rows(), prototype_log(), packages=versions(missing=("xorriso",)))
        self.assertEqual(code, 1)
        self.assertIn("FAIL packages: missing xorriso", lines)
        self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 12)

    def test_several_missing_packages_are_named(self):
        code, lines = self.run_summary(
            dhcp_rows(), prototype_log(), packages=versions(missing=("qemu-utils", "nftables", "xorriso"))
        )
        self.assertEqual(code, 1)
        self.assertIn("FAIL packages: missing qemu-utils, nftables, and xorriso", lines)

    def test_a_package_without_a_line_fails(self):
        without_git = "".join(line for line in versions().splitlines(True) if not line.startswith("package_git="))
        code, lines = self.run_summary(dhcp_rows(), prototype_log(), packages=without_git)
        self.assertEqual(code, 1)
        self.assertIn("FAIL packages: missing git", lines)

    def test_no_versions_file_fails_for_every_package(self):
        every = "FAIL packages: missing " + check_summary.join(check_summary.packages())
        for text in ("", None):
            with self.subTest(text=text):
                code, lines = self.run_summary(dhcp_rows(), prototype_log(), packages=text)
                self.assertEqual(code, 1)
                self.assertIn(every, lines)

    def test_a_bios_request_without_option_97_fails(self):
        code, lines = self.run_summary(dhcp_rows(bios_uuid=""), prototype_log())
        self.assertEqual(code, 1)
        self.assertIn(f"FAIL bios: PXE DISCOVER from {BIOS[0]} carries option 93 = 0 and option 97 = {BIOS[1]}", lines)

    def test_secure_boot_off_fails(self):
        code, lines = self.run_summary(dhcp_rows(), prototype_log(), serial_uefi2023=STARTED)
        self.assertEqual(code, 1)
        self.assertIn("FAIL uefi2023: Secure Boot refused the unsigned boot program", lines)
        self.assertIn("PASS uefi: Secure Boot refused the unsigned boot program", lines)

    def test_a_vm_the_prototype_did_not_answer_fails(self):
        code, lines = self.run_summary(dhcp_rows(), prototype_log(macs=(UEFI[0], BIOS[0])))
        self.assertEqual(code, 1)
        self.assertIn("FAIL uefi2023: the PXE prototype answered on port 4011", lines)
        self.assertIn("PASS uefi: the PXE prototype answered on port 4011", lines)


class PackageListTest(unittest.TestCase):
    def test_the_check_lists_the_packages_of_step_1(self):
        # check.sh and check_summary.py read packages.txt. A package added to
        # step 1 of docs/lab/setup.md and not to packages.txt, or the other
        # way round, fails here.
        self.assertEqual(check_summary.packages(), step_1_packages())

    def test_each_package_is_listed_once(self):
        names = check_summary.packages()
        self.assertEqual(len(names), len(set(names)))


# The VMs of lab network 1, as lab.conf gives them with LAB_NET=1.
NET1 = {
    "uefi": ("52:54:00:42:00:11", "4c414200-0000-4000-8000-000000010011", "7"),
    "uefi2023": ("52:54:00:42:00:12", "4c414200-0000-4000-8000-000000010012", "7"),
    "bios": ("52:54:00:42:00:21", "4c414200-0000-4000-8000-000000010021", "0"),
}
# The six VMs of the default lab network, as lab.conf gives them, in the
# order of VMS.
DEFAULT_VMS = {
    "uefi": ("52:54:00:41:00:11", "4c414200-0000-4000-8000-000000000011", "7"),
    "uefi2023": ("52:54:00:41:00:12", "4c414200-0000-4000-8000-000000000012", "7"),
    "bios": ("52:54:00:41:00:21", "4c414200-0000-4000-8000-000000000021", "0"),
    "uefi2": ("52:54:00:41:00:13", "4c414200-0000-4000-8000-000000000013", "7"),
    "uefi3": ("52:54:00:41:00:14", "4c414200-0000-4000-8000-000000000014", "7"),
    "bios2": ("52:54:00:41:00:22", "4c414200-0000-4000-8000-000000000022", "0"),
}


class VmsTsvTest(unittest.TestCase):
    """A check of some VMs, or of another lab network, names them in vms.tsv."""

    def run_summary(self, vms, write_tsv=True, qemu_logs=None, booted=None, serials=None):
        """booted names the VMs that ran and sent packets, all of vms by default.

        serials maps a UEFI VM's name to its serial log, DENIED by default.
        """
        fields, log = [], []
        for number, (vm, (mac, uuid, arch)) in enumerate(vms.items()):
            if booted is not None and vm not in booted:
                continue
            address = f"10.42.0.{150 + number}"
            fields.append(f"{mac}\t1\t{arch}\t{uuid}\t0.0.0.0")
            fields.append(f"{mac}\t5\t\t\t{address}")
            xid = f"0000000{number}"
            log.append(f"t dhcp-received port=4011 source=x type=REQUEST xid={xid} mac={mac} arch=0007")
            log.append(f"t dhcp-sent port=4011 destination=x type=ACK xid={xid} firmware=uefi-x64 step=first file=x")
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / "cpu-flags.txt").write_text(cpu_flags(FLAGS))
            (out / "versions.txt").write_text(versions())
            (out / "dhcp-fields.tsv").write_text("\n".join(fields) + "\n")
            (out / "prototype.log").write_text("\n".join(log) + "\n")
            for vm, (_, _, arch) in vms.items():
                if arch == "7":
                    (out / f"serial-{vm}.log").write_text((serials or {}).get(vm, DENIED))
            for vm, text in (qemu_logs or {}).items():
                (out / f"qemu-{vm}.log").write_text(text)
            if write_tsv:
                (out / "vms.tsv").write_text(
                    "".join(f"{vm}\t{mac}\t{uuid}\t{arch}\n" for vm, (mac, uuid, arch) in vms.items())
                )
            with unittest.mock.patch("builtins.print") as printed:
                code = check_summary.main(out)
            lines = [call.args[0] for call in printed.call_args_list]
        return code, lines

    def test_a_run_of_lab_network_1_passes(self):
        code, lines = self.run_summary(NET1)
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], "RESULT PASS")
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 13)
        self.assertIn(f"PASS bios: PXE DISCOVER from {NET1['bios'][0]} carries option 93 = 0 and option 97 = {NET1['bios'][1]}", lines)

    def test_a_run_of_one_vm_names_only_that_vm(self):
        code, lines = self.run_summary({"bios": NET1["bios"]})
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], "RESULT PASS")
        vm_lines = lines[2:-1]
        self.assertEqual(len(vm_lines), 3)
        for line in vm_lines:
            self.assertTrue(line.startswith("PASS bios: "), line)

    def test_a_vm_that_vm_sh_refused_names_the_reason(self):
        refusal = (
            "Not starting bios in lab network 1: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "3 lab VMs run, so 1092 MiB and 0 cores are free, and the start needs 4096 MiB and 2 cores."
        )
        code, lines = self.run_summary(NET1, qemu_logs={"bios": refusal + "\n"}, booted=("uefi", "uefi2023"))
        self.assertEqual(code, 1)
        self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")
        self.assertIn(f"FAIL bios: vm.sh refused to start it, so its tests did not run: {refusal}", lines)
        self.assertEqual([line for line in lines if line.startswith("FAIL")], [lines[-2]])
        # The host CPU test, the packages test, and the four tests of each of
        # uefi and uefi2023 pass.
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 10)

    def test_a_vm_that_a_hold_refused_names_the_reason(self):
        refusal = (
            "The lab host is held for a timing run by lab network 0. Wait for it to end, "
            "or end it with sudo env LAB_NET=0 tools/lab/network.sh down."
        )
        code, lines = self.run_summary({"uefi": NET1["uefi"]}, qemu_logs={"uefi": refusal + "\n"}, booted=())
        self.assertEqual(code, 1)
        self.assertEqual(lines[2:], [f"FAIL uefi: vm.sh refused to start it, so its tests did not run: {refusal}",
                                     "RESULT FAIL (1 checks failed)"])

    def test_a_qemu_log_of_a_vm_that_ran_changes_nothing(self):
        notice = "No desktop session. The VM's screen is on VNC at 127.0.0.1:5911.\n"
        code, lines = self.run_summary(NET1, qemu_logs={vm: notice for vm in NET1})
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], "RESULT PASS")

    def test_a_run_of_the_six_default_vms_passes(self):
        code, lines = self.run_summary(DEFAULT_VMS)
        self.assertEqual(code, 0)
        self.assertEqual(lines[-1], "RESULT PASS")
        # The host CPU, the packages, four tests for each UEFI VM, and three
        # for each BIOS VM.
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 24)
        mac, uuid, _ = DEFAULT_VMS["uefi2"]
        self.assertIn(f"PASS uefi2: PXE DISCOVER from {mac} carries option 93 = 7 and option 97 = {uuid}", lines)
        self.assertIn("PASS uefi2: dnsmasq gave an address (10.42.0.153)", lines)
        self.assertIn("PASS uefi2: the PXE prototype answered on port 4011", lines)
        self.assertIn("PASS uefi2: Secure Boot refused the unsigned boot program", lines)
        self.assertIn("PASS uefi3: Secure Boot refused the unsigned boot program", lines)
        mac, uuid, _ = DEFAULT_VMS["bios2"]
        self.assertIn(f"PASS bios2: PXE DISCOVER from {mac} carries option 93 = 0 and option 97 = {uuid}", lines)
        self.assertEqual(len([line for line in lines if line.startswith("PASS bios2: ")]), 3)

    def test_a_vm_without_secure_boot_fails(self):
        code, lines = self.run_summary(DEFAULT_VMS, serials={"uefi2": STARTED})
        self.assertEqual(code, 1)
        self.assertIn("FAIL uefi2: Secure Boot refused the unsigned boot program", lines)
        self.assertIn("PASS uefi: Secure Boot refused the unsigned boot program", lines)
        self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")

    def test_a_vm_that_did_not_boot_fails(self):
        # A VM that did not boot sent no packet and wrote no serial text.
        code, lines = self.run_summary(DEFAULT_VMS, booted=set(DEFAULT_VMS) - {"uefi2"}, serials={"uefi2": ""})
        self.assertEqual(code, 1)
        self.assertEqual(len([line for line in lines if line.startswith("FAIL uefi2: ")]), 4)
        self.assertEqual(len([line for line in lines if line.startswith("FAIL")]), 4)
        self.assertEqual(lines[-1], "RESULT FAIL (4 checks failed)")

    def test_one_of_the_default_vms_that_vm_sh_refused_names_the_reason(self):
        # The text that lab_room prints, as test_lab_networks.py checks.
        refusal = (
            "Not starting uefi2 in lab network 0: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "3 lab VMs run, so 7236 MiB and 3 cores are free, and the start needs 8192 MiB and 1 core."
        )
        log = "LAB_MEM_MIB=8192, so uefi2 runs with 8192 MiB of memory.\n"
        code, lines = self.run_summary(DEFAULT_VMS, qemu_logs={"uefi2": refusal + "\n"},
                                       booted=set(DEFAULT_VMS) - {"uefi2"})
        self.assertEqual(code, 1)
        self.assertEqual([line for line in lines if line.startswith("FAIL")],
                         [f"FAIL uefi2: vm.sh refused to start it, so its tests did not run: {refusal}"])
        self.assertEqual(lines[-1], "RESULT FAIL (1 checks failed)")
        # The size lines of a VM that ran change nothing.
        code, lines = self.run_summary(DEFAULT_VMS, qemu_logs={vm: log for vm in DEFAULT_VMS})
        self.assertEqual((code, lines[-1]), (0, "RESULT PASS"))

    def test_a_folder_without_vms_tsv_checks_the_default_vms(self):
        default = {vm: check_summary.VMS[vm] for vm in ("uefi", "uefi2023", "bios")}
        code, lines = self.run_summary(default, write_tsv=False)
        self.assertEqual(code, 0)
        self.assertEqual(len([line for line in lines if line.startswith("PASS")]), 13)
        self.assertIn("PASS uefi: dnsmasq gave an address (10.42.0.150)", lines)

    def test_a_folder_without_vms_tsv_fails_a_run_of_another_network(self):
        code, lines = self.run_summary(NET1, write_tsv=False)
        self.assertEqual(code, 1)
        self.assertIn("FAIL uefi: dnsmasq gave an address", lines)


if __name__ == "__main__":
    unittest.main()

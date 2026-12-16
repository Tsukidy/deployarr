"""Tests for lab.conf and lib.sh: the names of each lab network and the limits.

They run bash, source lab.conf and lib.sh, and need no root and no lab.
"""

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent

# The values of the default lab network before LAB_NET existed.
DEFAULT = {
    "BRIDGE": "br-lab",
    "SERVER_IP": "10.41.0.1",
    "PREFIX": "24",
    "SUBNET": "10.41.0.0/24",
    "DHCP_RANGE": "10.41.0.100,10.41.0.199,255.255.255.0,12h",
    "RUN_DIR": "/run/deployarr-lab",
    "DHCP_NETNS": "deployarr-lab-dhcp",
    "DHCP_VETH": "veth-lab-dhcp",
    "DHCP_IF": "dhcp0",
    "DHCP_IP": "10.41.0.2",
    "UPLINK_TABLE": "deployarr_lab",
    "UPLINK_DNS": "1.1.1.1,9.9.9.9",
    "ISOLATE_TABLE": "deployarr_lab_isolate",
    "ISOLATE_FAMILY": "ip",
    "PXE_NETNS": "",
    "PXE_IF": "br-lab",
    "VM_PREFIX": "deployarr-lab",
    "VM_MEM_MIB": "4096",
    "VM_CORES": "2",
    "VM_TAP[uefi]": "tap-uefi",
    "VM_TAP[uefi2023]": "tap-uefi2023",
    "VM_TAP[bios]": "tap-bios",
    "VM_MAC[uefi]": "52:54:00:41:00:11",
    "VM_MAC[uefi2023]": "52:54:00:41:00:12",
    "VM_MAC[bios]": "52:54:00:41:00:21",
    "VM_UUID[uefi]": "4c414200-0000-4000-8000-000000000011",
    "VM_UUID[uefi2023]": "4c414200-0000-4000-8000-000000000012",
    "VM_UUID[bios]": "4c414200-0000-4000-8000-000000000021",
    "VM_VNC[uefi]": "1",
    "VM_VNC[uefi2023]": "2",
    "VM_VNC[bios]": "3",
}
# Every value that must differ between two lab networks.
UNIQUE = [
    "BRIDGE", "SERVER_IP", "SUBNET", "RUN_DIR", "DHCP_NETNS", "DHCP_VETH", "DHCP_IP",
    "ISOLATE_TABLE", "VM_HOME", "VM_PREFIX",
    *(f"VM_{kind}[{vm}]" for kind in ("TAP", "MAC", "UUID", "VNC") for vm in ("uefi", "uefi2023", "bios")),
]
INTERFACES = ["BRIDGE", "DHCP_VETH", "PXE_VETH", "VM_TAP[uefi]", "VM_TAP[uefi2023]", "VM_TAP[bios]"]
NAMES = sorted(set(DEFAULT) | set(UNIQUE) | set(INTERFACES) | {"LAB_DIR", "VM_HOME", "PXE_VETH", "LAB_NUM"})


def bash(script, env_extra=None, unset=("LAB_NET", "LAB_DIR")):
    """Runs script after sourcing lab.conf and lib.sh, with HOME in a temp folder."""
    with tempfile.TemporaryDirectory() as home:
        env = {k: v for k, v in os.environ.items() if k not in unset}
        env["HOME"] = home
        env.update(env_extra or {})
        result = subprocess.run(
            ["bash", "-c", f'set -euo pipefail; source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; {script}'],
            env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False,
        )
        return result, home


def values(env_extra=None, unset=("LAB_NET", "LAB_DIR")):
    script = "".join(f'printf "%s=%s\\n" {name!r} "${{{name}}}"; ' for name in NAMES)
    result, home = bash(script, env_extra, unset)
    if result.returncode != 0:
        raise AssertionError(result.stderr)
    return dict(line.split("=", 1) for line in result.stdout.splitlines()), home


class LabNetworkNamesTest(unittest.TestCase):
    def test_no_lab_network_gives_the_default_values(self):
        cases = {"unset": None, "empty": {"LAB_NET": ""}, "zero": {"LAB_NET": "0"}}
        for case, env in cases.items():
            with self.subTest(case=case):
                got, home = values(env)
                for name, want in DEFAULT.items():
                    self.assertEqual(got[name], want, name)
                self.assertEqual(got["LAB_DIR"], f"{home}/deployarr-lab")
                self.assertEqual(got["VM_HOME"], f"{home}/deployarr-lab")
                self.assertEqual(got["LAB_NUM"], "0")

    def test_lab_dir_still_sets_the_folders(self):
        got, _ = values({"LAB_DIR": "/srv/lab", "LAB_NET": "2"})
        self.assertEqual(got["LAB_DIR"], "/srv/lab")
        self.assertEqual(got["VM_HOME"], "/srv/lab/lab2")

    def test_lab_network_1(self):
        got, home = values({"LAB_NET": "1"})
        want = {
            "BRIDGE": "br-lab1", "SERVER_IP": "10.42.0.1", "SUBNET": "10.42.0.0/24",
            "DHCP_RANGE": "10.42.0.100,10.42.0.199,255.255.255.0,12h", "RUN_DIR": "/run/deployarr-lab1",
            "DHCP_NETNS": "deployarr-lab1-dhcp", "DHCP_VETH": "veth-lab1-dhcp", "DHCP_IP": "10.42.0.2",
            "PXE_NETNS": "deployarr-lab1", "PXE_VETH": "veth-lab1-pxe", "PXE_IF": "pxe0",
            "ISOLATE_FAMILY": "netdev", "ISOLATE_TABLE": "deployarr_lab1_isolate",
            "VM_PREFIX": "deployarr-lab1", "VM_HOME": f"{home}/deployarr-lab/lab1",
            "VM_TAP[uefi2023]": "tap1-uefi2023", "VM_MAC[bios]": "52:54:00:42:00:21",
            "VM_UUID[uefi]": "4c414200-0000-4000-8000-000000010011", "VM_VNC[bios]": "13",
        }
        for name, value in want.items():
            self.assertEqual(got[name], value, name)

    def test_lab_networks_share_no_name(self):
        nets = {n: values({"LAB_NET": str(n)})[0] for n in range(9)}
        for name in UNIQUE:
            with self.subTest(name=name):
                # VM_HOME holds the temp HOME, which differs per run.
                seen = [re.sub(r"^.*/deployarr-lab", "", nets[n][name]) if name == "VM_HOME" else nets[n][name]
                        for n in range(9)]
                self.assertEqual(len(set(seen)), 9, seen)
        for n, got in nets.items():
            for name in INTERFACES:
                self.assertLessEqual(len(got[name].encode()), 15, (n, name, got[name]))
            for vm in ("uefi", "uefi2023", "bios"):
                self.assertRegex(got[f"VM_MAC[{vm}]"], r"^52:54:00:4[1-9]:00:(11|12|21)$")
                self.assertRegex(got[f"VM_UUID[{vm}]"], r"^4c414200-0000-4000-8000-[0-9a-f]{12}$")
            self.assertTrue(got["SUBNET"].startswith(f"10.{41 + n}."))

    def test_a_bad_lab_net_stops(self):
        for value in ("9", "-1", "1a", "01", " 1", "10"):
            with self.subTest(value=value):
                result, _ = bash("echo reached", {"LAB_NET": value})
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
                self.assertEqual(result.stderr.strip(), f"LAB_NET must be empty or a number from 0 to 8, not '{value}'.")


PGREP = """\
101 qemu-system-x86_64 -accel kvm -cpu host -name deployarr-lab-uefi -smp 2 -m 4096 -uuid x
102 qemu-system-x86_64 -accel kvm -cpu host -name deployarr-lab1-uefi2023 -smp 2 -m 4096
103 qemu-system-x86_64 -accel kvm -cpu host -name deployarr-lab8-bios
104 swtpm socket --tpm2 --ctrl type=unixio,path=/tmp/deployarr-lab-1000-uefi-swtpm.sock --terminate
105 timeout 60 /home/u/deployarr/tools/lab/vm.sh uefi -display none
106 bash /home/u/deployarr/tools/lab/vm.sh uefi
107 qemu-system-x86_64 -m 1024 -name other-vm
108 qemu-system-x86_64 -name deployarr-lab-uefix
109 /usr/bin/qemu-system-x86_64 -name deployarr-lab-bios
110 sudo -u u env LAB_NET=1 timeout 60 /x/vm.sh bios -name deployarr-lab1-bios
"""


class LabVmsTest(unittest.TestCase):
    def test_counts_lab_vms_of_every_network(self):
        result = subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_vms'],
            input=PGREP, capture_output=True, text=True, check=True,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )
        self.assertEqual(result.stdout.splitlines(), ["0 uefi 101", "1 uefi2023 102", "8 bios 103"])


class LabRoomTest(unittest.TestCase):
    def room(self, total, cpus, running, k):
        return bash(f'lab_room "starting bios in lab network 2" {total} {cpus} {running} {k} "the start needs"')[0]

    def test_fits(self):
        for running in (0, 1, 2):
            with self.subTest(running=running):
                result = self.room(15428, 6, running, 1)
                self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertEqual(self.room(15428, 6, 0, 3).returncode, 0)

    def test_a_fourth_vm_is_refused_with_the_numbers(self):
        result = self.room(15428, 6, 3, 1)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stderr.strip(),
            "Not starting bios in lab network 2: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "3 lab VMs run, so 1092 MiB and 0 cores are free, and the start needs 4096 MiB and 2 cores.",
        )

    def test_four_at_once_are_refused(self):
        result = self.room(15428, 6, 0, 4)
        self.assertEqual(result.returncode, 1)
        self.assertIn("0 lab VMs run, so 13380 MiB and 6 cores are free, and the start needs 16384 MiB and 8 cores.",
                      result.stderr)

    def test_cores_alone_refuse(self):
        result = self.room(65536, 4, 2, 1)
        self.assertEqual(result.returncode, 1)
        self.assertIn("2 lab VMs run, so 55296 MiB and 0 cores are free", result.stderr)

    def test_memory_alone_refuses(self):
        result = self.room(8192, 16, 1, 1)
        self.assertEqual(result.returncode, 1)
        self.assertIn("this host gives lab VMs 6144 MiB of memory and 16 cores. 1 lab VM runs, so 2048 MiB and 14 cores",
                      result.stderr)

    def test_free_amounts_never_go_below_zero(self):
        result = self.room(4096, 2, 2, 1)
        self.assertEqual(result.returncode, 1)
        self.assertIn("so 0 MiB and 0 cores are free", result.stderr)


class LabHoldTest(unittest.TestCase):
    def refusal(self, holder, net):
        return bash(f'lab_hold_refusal "{holder}" {net}')[0]

    def test_no_holder_passes(self):
        self.assertEqual(self.refusal("", 1).returncode, 0)

    def test_the_holder_passes(self):
        self.assertEqual(self.refusal("1", 1).returncode, 0)

    def test_another_holder_refuses(self):
        result = self.refusal("0", 1)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stderr.strip(),
            "The lab host is held for a timing run by lab network 0. Wait for it to end, "
            "or end it with sudo env LAB_NET=0 tools/lab/network.sh down.",
        )

    def test_a_bad_hold_file_refuses(self):
        result = self.refusal("x", 1)
        self.assertEqual(result.returncode, 1)
        self.assertIn("names no lab network", result.stderr)

    def test_check_hold_reads_the_hold_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            hold = Path(tmp) / "hold"
            hold.write_text("2\n")
            for net, code in (("1", 1), ("2", 0)):
                with self.subTest(net=net):
                    result, _ = bash(f'LAB_HOLD_FILE="{hold}"; lab_check_hold', {"LAB_NET": net})
                    self.assertEqual(result.returncode, code, result.stderr)
            result, _ = bash(f'LAB_HOLD_FILE="{tmp}/missing"; lab_check_hold', {"LAB_NET": "1"})
            self.assertEqual(result.returncode, 0)

    @unittest.skipIf(os.geteuid() == 0, "root reads every file")
    def test_a_hold_file_that_cannot_be_read_refuses(self):
        with tempfile.TemporaryDirectory() as tmp:
            hold = Path(tmp) / "hold"
            hold.write_text("2\n")
            hold.chmod(0)
            for net in ("1", "2"):
                with self.subTest(net=net):
                    result, _ = bash(f'LAB_HOLD_FILE="{hold}"; lab_check_hold', {"LAB_NET": net})
                    self.assertEqual(result.returncode, 1)
                    self.assertEqual(
                        result.stderr.strip(),
                        f"Cannot read {hold}, so a lab network may hold the lab host for a timing run. "
                        f"Make the file readable with sudo chmod 644 {hold}, then start again.",
                    )

    def test_the_hold_file_is_readable_by_every_user(self):
        with tempfile.TemporaryDirectory() as tmp:
            hold = Path(tmp) / "hold"
            result, _ = bash(f'umask 077; LAB_HOLD_FILE="{hold}"; lab_hold_write 2; umask')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), "0077")
            self.assertEqual(hold.read_text(), "2\n")
            self.assertEqual(hold.stat().st_mode & 0o777, 0o644)
            self.assertFalse(Path(f"{hold}.new").exists())


class LabOthersTest(unittest.TestCase):
    def others(self, net, lines):
        result = subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_others {net}'],
            input=lines, capture_output=True, text=True, check=True,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )
        return result.stdout.split()

    def test_another_bridge_and_namespace(self):
        lines = "link lo\nlink br-lab\nlink br-lab2\nlink tap-uefi\nnetns deployarr-lab2-dhcp\n"
        self.assertEqual(self.others(0, lines), ["2"])

    def test_the_own_network_alone(self):
        self.assertEqual(self.others(1, "link br-lab1\nnetns deployarr-lab1\nnetns deployarr-lab1-dhcp\n"), [])

    def test_a_vm_alone(self):
        self.assertEqual(self.others(0, "vm 3\n"), ["3"])

    def test_each_network_once_in_order(self):
        lines = "netns deployarr-lab5\nlink br-lab\nvm 5\nnetns deployarr-lab-dhcp\nlink br-lab10\nnetns other\n"
        self.assertEqual(self.others(2, lines), ["0", "5"])

    def test_a_vm_line_with_its_name_and_pid(self):
        self.assertEqual(self.others(0, "vm 2 uefi 4242\nvm 0 bios 4243\n"), ["2"])


class LabTakeRefusalTest(unittest.TestCase):
    def refusal(self, net, lines):
        return subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_take_refusal {net}'],
            input=lines, capture_output=True, text=True, check=False,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )

    def test_no_other_network_passes(self):
        result = self.refusal(1, "link lo\nlink br-lab1\nnetns deployarr-lab1\nvm 1 uefi 4242\n")
        self.assertEqual((result.returncode, result.stderr), (0, ""))

    def test_a_network_with_a_vm_names_the_vm_and_its_pid(self):
        # Network 2 was taken down while its VM ran, so only the VM is left.
        result = self.refusal(0, "link lo\nvm 2 uefi 4242\n")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.splitlines(), [
            "Not taking the lab host for a timing run: lab network 2 runs. "
            "Stop it first with sudo env LAB_NET=2 tools/lab/network.sh down.",
            "Its VM uefi runs as PID 4242, and down does not stop VMs. Stop the VM too, such as with sudo kill 4242.",
        ])

    def test_each_network_with_its_own_vms(self):
        lines = "link br-lab\nlink br-lab3\nvm 3 bios 7\nvm 0 uefi 5\nvm 3 uefi 6\nvm 1 uefi 8\n"
        result = self.refusal(1, lines)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.splitlines(), [
            "Not taking the lab host for a timing run: lab network 0 runs. Stop it first with sudo tools/lab/network.sh down.",
            "Its VM uefi runs as PID 5, and down does not stop VMs. Stop the VM too, such as with sudo kill 5.",
            "Not taking the lab host for a timing run: lab network 3 runs. "
            "Stop it first with sudo env LAB_NET=3 tools/lab/network.sh down.",
            "Its VM bios runs as PID 7, and down does not stop VMs. Stop the VM too, such as with sudo kill 7.",
            "Its VM uefi runs as PID 6, and down does not stop VMs. Stop the VM too, such as with sudo kill 6.",
        ])


if __name__ == "__main__":
    unittest.main()

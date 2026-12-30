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
    "WINPE_MEM_MIB": "1024",
    "WINPE_CORES": "1",
    "VM_TAP[uefi]": "tap-uefi",
    "VM_TAP[uefi2023]": "tap-uefi2023",
    "VM_TAP[bios]": "tap-bios",
    "VM_TAP[uefi2]": "tap-uefi2",
    "VM_TAP[uefi3]": "tap-uefi3",
    "VM_TAP[bios2]": "tap-bios2",
    "VM_MAC[uefi]": "52:54:00:41:00:11",
    "VM_MAC[uefi2023]": "52:54:00:41:00:12",
    "VM_MAC[bios]": "52:54:00:41:00:21",
    "VM_MAC[uefi2]": "52:54:00:41:00:13",
    "VM_MAC[uefi3]": "52:54:00:41:00:14",
    "VM_MAC[bios2]": "52:54:00:41:00:22",
    "VM_UUID[uefi]": "4c414200-0000-4000-8000-000000000011",
    "VM_UUID[uefi2023]": "4c414200-0000-4000-8000-000000000012",
    "VM_UUID[bios]": "4c414200-0000-4000-8000-000000000021",
    "VM_UUID[uefi2]": "4c414200-0000-4000-8000-000000000013",
    "VM_UUID[uefi3]": "4c414200-0000-4000-8000-000000000014",
    "VM_UUID[bios2]": "4c414200-0000-4000-8000-000000000022",
    "VM_VNC[uefi]": "1",
    "VM_VNC[uefi2023]": "2",
    "VM_VNC[bios]": "3",
    "VM_VNC[uefi2]": "4",
    "VM_VNC[uefi3]": "5",
    "VM_VNC[bios2]": "6",
}
LAB_VMS = ("uefi", "uefi2023", "bios", "uefi2", "uefi3", "bios2")
# Every value that must differ between two lab networks.
UNIQUE = [
    "BRIDGE", "SERVER_IP", "SUBNET", "RUN_DIR", "DHCP_NETNS", "DHCP_VETH", "DHCP_IP",
    "ISOLATE_TABLE", "VM_HOME", "VM_PREFIX",
    *(f"VM_{kind}[{vm}]" for kind in ("TAP", "MAC", "UUID", "VNC") for vm in LAB_VMS),
]
INTERFACES = ["BRIDGE", "DHCP_VETH", "PXE_VETH", *(f"VM_TAP[{vm}]" for vm in LAB_VMS)]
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
            "VM_TAP[uefi2]": "tap1-uefi2", "VM_MAC[uefi2]": "52:54:00:42:00:13",
            "VM_UUID[uefi2]": "4c414200-0000-4000-8000-000000010013", "VM_VNC[uefi2]": "14",
            "VM_TAP[uefi3]": "tap1-uefi3", "VM_MAC[uefi3]": "52:54:00:42:00:14",
            "VM_UUID[uefi3]": "4c414200-0000-4000-8000-000000010014", "VM_VNC[uefi3]": "15",
            "VM_TAP[bios2]": "tap1-bios2", "VM_MAC[bios2]": "52:54:00:42:00:22",
            "VM_UUID[bios2]": "4c414200-0000-4000-8000-000000010022", "VM_VNC[bios2]": "16",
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
        # No VM repeats a value of another VM, on its own lab network or on
        # another one.
        for kind in ("TAP", "MAC", "UUID", "VNC"):
            with self.subTest(kind=kind):
                seen = [got[f"VM_{kind}[{vm}]"] for got in nets.values() for vm in LAB_VMS]
                self.assertEqual(len(set(seen)), 9 * len(LAB_VMS), sorted(seen))
        for n, got in nets.items():
            for name in INTERFACES:
                self.assertLessEqual(len(got[name].encode()), 15, (n, name, got[name]))
            for vm in LAB_VMS:
                self.assertRegex(got[f"VM_MAC[{vm}]"], r"^52:54:00:4[1-9]:00:(11|12|13|14|21|22)$")
                self.assertRegex(got[f"VM_UUID[{vm}]"], r"^4c414200-0000-4000-8000-[0-9a-f]{12}$")
            self.assertTrue(got["SUBNET"].startswith(f"10.{41 + n}."))

    def test_the_vms_and_their_tables(self):
        script = (
            'echo "${VMS[*]}"; '
            'for vm in "${VMS[@]}"; do '
            'echo "$vm ${VM_FIRMWARE[$vm]} ${VM_TAP[$vm]:+tap} ${VM_MAC[$vm]:+mac} ${VM_UUID[$vm]:+uuid} '
            '${VM_VNC[$vm]:+vnc}"; done; '
            '[[ ${VM_VARS[uefi2]} == "${VM_VARS[uefi]}" && ${VM_VARS[uefi3]} == "${VM_VARS[uefi]}" ]] && echo same-vars'
        )
        result, _ = bash(script)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "uefi uefi2023 bios uefi2 uefi3 bios2",
            "uefi uefi tap mac uuid vnc",
            "uefi2023 uefi tap mac uuid vnc",
            "bios bios tap mac uuid vnc",
            "uefi2 uefi tap mac uuid vnc",
            "uefi3 uefi tap mac uuid vnc",
            "bios2 bios tap mac uuid vnc",
            "same-vars",
        ])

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
111 qemu-system-x86_64 -accel kvm -cpu host -name deployarr-lab-uefi2 -smp 1 -m 2048 -uuid x
112 qemu-system-x86_64 -name deployarr-lab3-uefi2 -smp 1 -m 2048 -display none -m 8192
113 qemu-system-x86_64 -name deployarr-lab4-bios -smp cpus=3,cores=3 -m size=3G
114 qemu-system-x86_64 -name deployarr-lab-uefi20 -m 1024
115 qemu-system-x86_64 -name deployarr-lab-uefi -smp cores=2 -m 1T
116 qemu-system-x86_64 -name deployarr-lab-uefi3 -smp 1 -m 1024 -uuid x
117 qemu-system-x86_64 -name deployarr-lab5-bios2 -smp 1 -m 1024 -uuid x
118 qemu-system-x86_64 -name deployarr-lab-bios20 -m 1024
"""


class LabVmsTest(unittest.TestCase):
    def test_counts_lab_vms_of_every_network(self):
        result = subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_vms'],
            input=PGREP, capture_output=True, text=True, check=True,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )
        self.assertEqual(result.stdout.splitlines(), [
            "0 uefi 101 4096 2",
            "1 uefi2023 102 4096 2",
            # No -m and no -smp count as VM_MEM_MIB and VM_CORES.
            "8 bios 103 4096 2",
            "0 uefi2 111 2048 1",
            # The largest -m counts.
            "3 uefi2 112 8192 1",
            "4 bios 113 3072 3",
            # Values that it cannot read count as VM_MEM_MIB and VM_CORES.
            "0 uefi 115 4096 2",
            "0 uefi3 116 1024 1",
            "5 bios2 117 1024 1",
        ])


def sized(n, mem=4096, cores=2):
    """lab_vms lines of n running lab VMs, each with mem MiB and cores cores."""
    return "".join(f"{i % 9} uefi {100 + i} {mem} {cores}\n" for i in range(n))


class LabRoomTest(unittest.TestCase):
    def room(self, total, cpus, lines, need_mib, need_cores, what="starting bios in lab network 2",
             need="the start needs"):
        return subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; '
                           f'lab_room "{what}" {total} {cpus} {need_mib} {need_cores} "{need}"'],
            input=lines, capture_output=True, text=True, check=False,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )

    def test_fits(self):
        for running in (0, 1, 2):
            with self.subTest(running=running):
                result = self.room(15428, 6, sized(running), 4096, 2)
                self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertEqual(self.room(15428, 6, "", 3 * 4096, 3 * 2).returncode, 0)

    def test_a_fourth_vm_is_refused_with_the_numbers(self):
        result = self.room(15428, 6, sized(3), 4096, 2)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stderr.strip(),
            "Not starting bios in lab network 2: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "3 lab VMs run, so 1092 MiB and 0 cores are free, and the start needs 4096 MiB and 2 cores.",
        )

    def test_four_at_once_are_refused(self):
        result = self.room(15428, 6, "", 4 * 4096, 4 * 2)
        self.assertEqual(result.returncode, 1)
        self.assertIn("0 lab VMs run, so 13380 MiB and 6 cores are free, and the start needs 16384 MiB and 8 cores.",
                      result.stderr)

    def test_the_check_of_four_winpe_vms_fits(self):
        result = self.room(15428, 6, "", 4 * 2048, 4 * 1)
        self.assertEqual((result.returncode, result.stderr), (0, ""))

    def test_the_vms_fill_the_lab_host_at_the_winpe_size(self):
        n = len(LAB_VMS)
        result = self.room(15428, 6, "", n * 1024, n)
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        # One VM more does not fit, and neither does the check of all the VMs
        # beside a VM that runs.
        result = self.room(15428, 6, sized(n, 1024, 1), 1024, 1)
        self.assertEqual(result.returncode, 1)
        self.assertIn("6 lab VMs run, so 7236 MiB and 0 cores are free, and the start needs 1024 MiB and 1 core.",
                      result.stderr)
        result = self.room(15428, 6, sized(1, 1024, 1), n * 1024, n)
        self.assertEqual(result.returncode, 1)
        self.assertIn("1 lab VM runs, so 12356 MiB and 5 cores are free, and the start needs 6144 MiB and 6 cores.",
                      result.stderr)

    def test_a_deployment_vm_fits_beside_four_winpe_vms(self):
        result = self.room(15428, 6, sized(4, 2048, 1), 4096, 2)
        self.assertEqual((result.returncode, result.stderr), (0, ""))

    def test_the_real_size_of_each_vm_counts(self):
        result = self.room(15428, 6, sized(4, 2048, 1), 8192, 2)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stderr.strip(),
            "Not starting bios in lab network 2: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "4 lab VMs run, so 5188 MiB and 2 cores are free, and the start needs 8192 MiB and 2 cores.",
        )

    def test_one_core_reads_as_one_core(self):
        result = self.room(15428, 6, sized(3, 2048, 1), 8192, 1, what="starting uefi2 in lab network 0")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stderr.strip(),
            "Not starting uefi2 in lab network 0: this host gives lab VMs 13380 MiB of memory and 6 cores. "
            "3 lab VMs run, so 7236 MiB and 3 cores are free, and the start needs 8192 MiB and 1 core.",
        )
        result = self.room(15428, 1, "", 1024, 2)
        self.assertIn("this host gives lab VMs 13380 MiB of memory and 1 core. 0 lab VMs run, so 13380 MiB and 1 core",
                      result.stderr)

    def test_cores_alone_refuse_beside_winpe_vms(self):
        result = self.room(15428, 6, sized(4, 2048, 1), 1024, 3)
        self.assertEqual(result.returncode, 1)
        self.assertIn("4 lab VMs run, so 5188 MiB and 2 cores are free, and the start needs 1024 MiB and 3 cores.",
                      result.stderr)

    def test_cores_alone_refuse(self):
        result = self.room(65536, 4, sized(2), 4096, 2)
        self.assertEqual(result.returncode, 1)
        self.assertIn("2 lab VMs run, so 55296 MiB and 0 cores are free", result.stderr)

    def test_memory_alone_refuses(self):
        result = self.room(8192, 16, sized(1), 4096, 2)
        self.assertEqual(result.returncode, 1)
        self.assertIn("this host gives lab VMs 6144 MiB of memory and 16 cores. 1 lab VM runs, so 2048 MiB and 14 cores",
                      result.stderr)

    def test_free_amounts_never_go_below_zero(self):
        result = self.room(4096, 2, sized(2), 4096, 2)
        self.assertEqual(result.returncode, 1)
        self.assertIn("so 0 MiB and 0 cores are free", result.stderr)

    def test_the_host_counts_its_own_lab_vms(self):
        # lab_host_room reads the same lines from pgrep through lab_vms.
        result = subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; '
                           'lab_qemu_lines() { cat; }; lab_host_room "starting x" 1048576 1048576 "the start needs"'],
            input=PGREP, capture_output=True, text=True, check=False,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("9 lab VMs run", result.stderr)


class LabSizeCheckTest(unittest.TestCase):
    MEM = "LAB_MEM_MIB must be a whole number of MiB from 512 to 65536, not '{}'."
    CORES = "LAB_CORES must be a whole number from 1 to 16, not '{}'."

    def check(self, mem, cores):
        return subprocess.run(
            ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_size_check "$1" "$2"', "x", mem, cores],
            capture_output=True, text=True, check=False,
            env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
        )

    def test_good_sizes_pass(self):
        for mem, cores in (("512", "1"), ("2048", "1"), ("4096", "2"), ("65536", "16")):
            with self.subTest(mem=mem, cores=cores):
                result = self.check(mem, cores)
                self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))

    def test_a_bad_memory_size_stops(self):
        for mem in ("", "abc", "0", "511", "65537", "02048", "4G", "2048.5", "-1", " 2048", "1000000"):
            with self.subTest(mem=mem):
                result = self.check(mem, "1")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stderr.splitlines(), [self.MEM.format(mem)])

    def test_a_bad_core_count_stops(self):
        for cores in ("", "0", "17", "x", "01", "1.5"):
            with self.subTest(cores=cores):
                result = self.check("2048", cores)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stderr.splitlines(), [self.CORES.format(cores)])

    def test_both_bad_print_both_memory_first(self):
        result = self.check("4G", "0")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.splitlines(), [self.MEM.format("4G"), self.CORES.format("0")])

    def test_the_harness_unsets_the_size(self):
        # Reads experiment.sh as text, because the harness does not run
        # without root and the lab.
        lines = (HERE / "experiment.sh").read_text().splitlines()
        check = next(i for i, line in enumerate(lines) if line.startswith("values=$(py check"))
        unsets = [set(line.split()[1:]) for line in lines[:check] if line.startswith("unset ")]
        self.assertTrue(any({"LAB_MEM_MIB", "LAB_CORES"} <= words for words in unsets), unsets)


class LabHostDhcpCheckTest(unittest.TestCase):
    def check(self, host_dhcp, uplink, net):
        result, _ = bash(f'lab_host_dhcp_check "{host_dhcp}" "{uplink}" {net}')
        return result.returncode, result.stderr.strip()

    def test_the_switches_that_pass(self):
        for args in (("0", "0", 0), ("0", "1", 0), ("0", "0", 3), ("1", "0", 0)):
            with self.subTest(args=args):
                self.assertEqual(self.check(*args), (0, ""))

    def test_a_bad_value_stops(self):
        for value in ("", "2", "yes", "01"):
            with self.subTest(value=value):
                self.assertEqual(self.check(value, "0", 0), (1, "LAB_HOST_DHCP must be 0 or 1."))

    def test_a_numbered_lab_network_refuses(self):
        for net in (1, 8):
            with self.subTest(net=net):
                self.assertEqual(self.check("1", "0", net), (
                    1, "The DHCP server runs on the lab host only on the default lab network, 0."))

    def test_the_uplink_refuses(self):
        self.assertEqual(self.check("1", "1", 0), (
            1, "LAB_HOST_DHCP=1 and LAB_UPLINK=1 do not go together. Set only one of them."))


class LabDnsmasqArgsTest(unittest.TestCase):
    def args(self, host_dhcp, uplink, net=""):
        result, _ = bash(f"lab_dnsmasq_args {host_dhcp} {uplink}", {"LAB_NET": net})
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        return result.stdout.splitlines()

    def want(self, interface, *options, run="/run/deployarr-lab", octet=41):
        return [
            "--conf-file=/dev/null", "--port=0", f"--interface={interface}", "--bind-interfaces",
            f"--dhcp-range=10.{octet}.0.100,10.{octet}.0.199,255.255.255.0,12h",
            f"--dhcp-option=option:router,10.{octet}.0.1", *options,
            f"--dhcp-leasefile={run}/dnsmasq.leases", f"--pid-file={run}/dnsmasq.pid",
            "--log-dhcp", f"--log-facility={run}/dnsmasq.log",
        ]

    def test_in_the_namespace(self):
        self.assertEqual(self.args(0, 0), self.want("dhcp0"))

    def test_in_the_lab_hosts_network_stack(self):
        self.assertEqual(self.args(1, 0), self.want("br-lab", "--dhcp-option-force=60,PXEClient"))

    def test_with_the_uplink(self):
        self.assertEqual(self.args(0, 1), self.want("dhcp0", "--dhcp-option=option:dns-server,1.1.1.1,9.9.9.9"))

    def test_on_a_numbered_lab_network(self):
        self.assertEqual(self.args(0, 0, net="2"), self.want("dhcp0", run="/run/deployarr-lab2", octet=43))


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

    def test_a_vm_line_with_its_size_still_names_its_pid(self):
        result = self.refusal(0, "link lo\nvm 2 uefi 4242 2048 1\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            "Its VM uefi runs as PID 4242, and down does not stop VMs. Stop the VM too, such as with sudo kill 4242.",
            result.stderr.splitlines(),
        )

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

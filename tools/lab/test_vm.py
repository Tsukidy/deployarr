"""Tests for vm.sh's boot order variable, LAB_DISK_FIRST.

They run bash, and run vm.sh with stub programs in place of QEMU, swtpm,
qemu-img, flock, and pgrep. So they need no root, no KVM, and no lab, and
they take no lab lock.
"""

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
VMS = ("uefi", "uefi2023", "bios", "uefi2", "uefi3", "bios2")
BIOS_VMS = ("bios", "bios2")
BAD = "LAB_DISK_FIRST must be 1 or empty, not '{}'."
ON = "LAB_DISK_FIRST=1, so {} boots from its disk before its network device."
# The variables of vm.sh and lab.conf that a caller's environment may hold.
CLEARED = (
    "LAB_NET", "LAB_DIR", "LAB_DISK_FIRST", "LAB_NO_TPM", "LAB_DISK_BYTES",
    "LAB_MEM_MIB", "LAB_CORES", "LAB_ALLOW_TCG", "DISPLAY", "WAYLAND_DISPLAY",
    "LAB_BALLOON", "LAB_BOOT_ISO",
)
# A timing hold of another lab network makes vm.sh refuse before QEMU.
HELD = os.path.exists("/run/deployarr-lab.hold")

STUBS = {
    "qemu-system-x86_64": 'printf \'%s\\n\' "$@" >"$STUB_OUT/qemu.args"\n: >"$STUB_OUT/qemu.ran"\n',
    "swtpm": ': >"$STUB_OUT/swtpm.ran"\n',
    "qemu-img": ': >"$STUB_OUT/qemu-img.ran"\n',
    # So the test never takes the host's lab lock.
    "flock": ': >"$STUB_OUT/flock.ran"\n',
    # So lab_host_room counts no lab VM, and lab_hold_lock_until ends at once.
    "pgrep": "",
}


def boot_order(value):
    return subprocess.run(
        ["bash", "-c", f'source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; lab_boot_order "$1"', "x", value],
        capture_output=True, text=True, check=False,
        env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
    )


def run_vm(vm, disk_first, extra=(), prepare=True):
    """Runs vm.sh <vm> with the stubs. Returns the result, QEMU's arguments
    (None when the stub QEMU did not run), and the names of the stubs that ran.
    disk_first None leaves LAB_DISK_FIRST unset."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        stubs, out, lab = tmp / "stubs", tmp / "out", tmp / "lab"
        stubs.mkdir()
        out.mkdir()
        for name, body in STUBS.items():
            path = stubs / name
            path.write_text("#!/bin/sh\n" + body + "exit 0\n")
            path.chmod(0o755)
        if prepare:
            (lab / vm).mkdir(parents=True)
            # Present files, so vm.sh creates no disk and copies no firmware
            # variables.
            (lab / vm / "disk.qcow2").touch()
            (lab / vm / "vars.fd").touch()
        env = {k: v for k, v in os.environ.items() if k not in CLEARED}
        env.update({
            "HOME": str(tmp),
            "LAB_DIR": str(lab),
            # No swtpm, so vm.sh removes no socket of a running uefi VM.
            "LAB_NO_TPM": "1",
            "LAB_ALLOW_TCG": "1",
            "LAB_MEM_MIB": "512",
            "LAB_CORES": "1",
            "STUB_OUT": str(out),
            "PATH": f"{stubs}:{os.environ.get('PATH', '/usr/bin:/bin')}",
        })
        if disk_first is not None:
            env["LAB_DISK_FIRST"] = disk_first
        result = subprocess.run(
            ["bash", str(HERE / "vm.sh"), vm, *extra],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, env=env, check=False,
        )
        args_file = out / "qemu.args"
        args = args_file.read_text().splitlines() if args_file.exists() else None
        ran = {p.name.removesuffix(".ran") for p in out.glob("*.ran")}
        result.lab_exists = lab.exists()
        return result, args, ran


def devices(args):
    return [args[i + 1] for i, arg in enumerate(args[:-1]) if arg == "-device"]


def bootindex(args, prefix):
    """The bootindex of the one -device argument that starts with prefix."""
    found = [d for d in devices(args) if d.split(",")[0] == prefix]
    if len(found) != 1:
        raise AssertionError(f"{len(found)} -device {prefix} arguments in {args}")
    match = re.search(r"(?:^|,)bootindex=(\d+)(?:,|$)", found[0])
    if not match:
        raise AssertionError(f"no bootindex in {found[0]}")
    return int(match.group(1))


def net_device(vm):
    return "e1000" if vm in BIOS_VMS else "virtio-net-pci"


def disk_first_lines(stderr):
    return [line for line in stderr.splitlines() if line.startswith("LAB_DISK_FIRST")]


class BootOrderTest(unittest.TestCase):
    def test_empty_keeps_the_network_first(self):
        result = boot_order("")
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "2 1\n", ""))

    def test_one_puts_the_disk_first(self):
        result = boot_order("1")
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "1 2\n", ""))

    def test_a_bad_value_stops(self):
        for value in ("0", "2", "yes", "true", "on", "01", " 1", "1 ", "-1", "11"):
            with self.subTest(value=value):
                result = boot_order(value)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertEqual(result.stderr.splitlines(), [BAD.format(value)])


@unittest.skipIf(HELD, "another lab network holds the host for a timing run")
class VmBootOrderTest(unittest.TestCase):
    def test_one_puts_the_disk_first(self):
        for vm in VMS:
            with self.subTest(vm=vm):
                result, args, _ = run_vm(vm, "1")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(bootindex(args, "virtio-blk-pci"), 1)
                self.assertEqual(bootindex(args, net_device(vm)), 2)
                self.assertEqual(disk_first_lines(result.stderr), [ON.format(vm)])

    def test_unset_or_empty_keeps_the_network_first(self):
        for vm in VMS:
            for value in (None, ""):
                with self.subTest(vm=vm, value=value):
                    result, args, _ = run_vm(vm, value)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(bootindex(args, "virtio-blk-pci"), 2)
                    self.assertEqual(bootindex(args, net_device(vm)), 1)
                    self.assertEqual(disk_first_lines(result.stderr), [])

    def test_a_cd_with_bootindex_0_still_comes_first(self):
        # The Windows CD as Start Setup in docs/lab/m1-m2-runs.md adds it.
        cd = (
            "-drive", "if=none,id=cd0,media=cdrom,readonly=on,file=/nonexistent.iso",
            "-device", "ide-cd,drive=cd0,bus=ide.0,bootindex=0",
        )
        for value in (None, "1"):
            with self.subTest(value=value):
                result, args, _ = run_vm("uefi", value, extra=cd)
                self.assertEqual(result.returncode, 0, result.stderr)
                values = [int(v) for v in re.findall(r"(?:^|,)bootindex=(\d+)(?:,|$)", "\n".join(args), re.M)]
                self.assertEqual(sorted(values), [0, 1, 2])
                self.assertEqual(bootindex(args, "ide-cd"), 0)
                self.assertGreater(bootindex(args, "virtio-blk-pci"), 0)
                self.assertGreater(bootindex(args, "virtio-net-pci"), 0)

    def test_a_bad_value_starts_nothing(self):
        for vm in VMS:
            with self.subTest(vm=vm):
                result, args, ran = run_vm(vm, "yes", prepare=False)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stderr.splitlines(), [BAD.format("yes")])
                self.assertEqual(result.stdout, "")
                self.assertIsNone(args)
                self.assertEqual(ran, set())
                self.assertFalse(result.lab_exists)


@unittest.skipIf(HELD, "another lab network holds the host for a timing run")
class VmIdentityTest(unittest.TestCase):
    def test_each_vm_has_its_own_baseboard_serial(self):
        for vm in VMS:
            with self.subTest(vm=vm):
                result, args, _ = run_vm(vm, None)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(("-smbios", f"type=2,serial=DEPLOYARR-LAB-{vm.upper()}"), list(zip(args, args[1:])))
                self.assertIn(("-name", f"deployarr-lab-{vm}"), list(zip(args, args[1:])))

    def test_the_usage_names_each_vm(self):
        result, args, ran = run_vm("uefi4", None, prepare=False)
        self.assertEqual(result.returncode, 2)
        self.assertRegex(result.stderr, rf"^Usage: \S+ {re.escape('|'.join(VMS))} \[extra QEMU arguments\]\n$")
        self.assertIsNone(args)
        self.assertEqual(ran, set())


class UnsetTest(unittest.TestCase):
    """These read the scripts as text, because neither script runs without
    root and the lab."""

    def test_the_harness_unsets_it(self):
        lines = (HERE / "experiment.sh").read_text().splitlines()
        check = next(i for i, line in enumerate(lines) if line.startswith("values=$(py check"))
        unsets = [line.split()[1:] for line in lines[:check] if line.startswith("unset ")]
        self.assertTrue(
            any({"LAB_DISK_FIRST", "LAB_NO_TPM", "LAB_DISK_BYTES"} <= set(words) for words in unsets),
            unsets,
        )

    def test_the_lab_check_unsets_it(self):
        lines = (HERE / "check.sh").read_text().splitlines()
        start = next(i for i, line in enumerate(lines) if '"$here/vm.sh"' in line)
        self.assertIn("unset LAB_DISK_FIRST", lines[:start])


if __name__ == "__main__":
    unittest.main()

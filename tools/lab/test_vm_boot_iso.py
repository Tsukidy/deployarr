"""Tests for vm.sh's boot ISO variable, LAB_BOOT_ISO.

They run vm.sh with the stub programs of test_vm.py, so they need no root, no
KVM, no lab, and no real ISO.
"""

import os
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import test_vm
from test_vm import HELD, HERE, VMS, bootindex, devices, net_device

ON = "LAB_BOOT_ISO={}, so {} boots from its disk first, then the ISO, and its network device last."
MISSING = "LAB_BOOT_ISO names a file that does not exist: {}"


def run_vm(vm, iso, disk_first=None, prepare=True):
    """test_vm.run_vm with LAB_BOOT_ISO set to iso, or unset for None.
    test_vm.CLEARED drops a caller's LAB_BOOT_ISO, so this lets the value
    through for the one call."""
    cleared = tuple(name for name in test_vm.CLEARED if name != "LAB_BOOT_ISO")
    with mock.patch.dict(os.environ), mock.patch.object(test_vm, "CLEARED", cleared):
        os.environ.pop("LAB_BOOT_ISO", None)
        if iso is not None:
            os.environ["LAB_BOOT_ISO"] = str(iso)
        return test_vm.run_vm(vm, disk_first, prepare=prepare)


def iso_lines(stderr):
    return [line for line in stderr.splitlines() if line.startswith("LAB_BOOT_ISO")]


def same_paths(args):
    """args with each run's temporary folder replaced, so two runs compare."""
    return [re.sub(re.escape(tempfile.gettempdir()) + r"/[^/,]+", "<tmp>", arg) for arg in args]


@unittest.skipIf(HELD, "another lab network holds the host for a timing run")
class VmBootIsoTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.iso = self.folder / "boot.iso"
        self.iso.touch()

    def test_the_iso_sits_between_the_disk_and_the_network(self):
        for vm in VMS:
            for disk_first in (None, "1"):
                with self.subTest(vm=vm, disk_first=disk_first):
                    result, args, _ = run_vm(vm, self.iso, disk_first)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(f"if=none,id=bootiso,media=cdrom,readonly=on,file={self.iso}", args)
                    self.assertIn("ide-cd,drive=bootiso,bus=ide.0,bootindex=2", devices(args))
                    self.assertEqual(bootindex(args, "virtio-blk-pci"), 1)
                    self.assertEqual(bootindex(args, net_device(vm)), 3)
                    self.assertEqual(iso_lines(result.stderr), [ON.format(self.iso, vm)])

    def test_the_iso_changes_only_the_cd_and_the_boot_order(self):
        for vm in VMS:
            with self.subTest(vm=vm):
                _, with_it, _ = run_vm(vm, self.iso)
                _, without, _ = run_vm(vm, None)
                at = with_it.index("ide-cd,drive=bootiso,bus=ide.0,bootindex=2")
                rest = with_it[:at - 3] + with_it[at + 1:]
                order = re.compile(r"bootindex=\d+")
                self.assertEqual(
                    [order.sub("", arg) for arg in same_paths(rest)],
                    [order.sub("", arg) for arg in same_paths(without)],
                )

    def test_unset_or_empty_adds_no_cd(self):
        for vm in VMS:
            for value in (None, ""):
                with self.subTest(vm=vm, value=value):
                    result, args, _ = run_vm(vm, value)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual([d.split(",")[0] for d in devices(args)], ["virtio-blk-pci", net_device(vm)])
                    self.assertNotIn("cdrom", "\n".join(args))
                    self.assertEqual(bootindex(args, "virtio-blk-pci"), 2)
                    self.assertEqual(bootindex(args, net_device(vm)), 1)
                    self.assertEqual(iso_lines(result.stderr), [])

    def test_a_comma_in_the_path_is_doubled_for_qemu(self):
        iso = self.folder / "a,b.iso"
        iso.touch()
        result, args, _ = run_vm("uefi", iso)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"if=none,id=bootiso,media=cdrom,readonly=on,file={self.folder}/a,,b.iso", args)

    def test_a_missing_file_starts_nothing(self):
        for vm in VMS:
            for path in (self.folder / "missing.iso", self.folder):
                with self.subTest(vm=vm, path=path):
                    result, args, ran = run_vm(vm, path, prepare=False)
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stderr.splitlines(), [MISSING.format(path)])
                    self.assertEqual(result.stdout, "")
                    self.assertIsNone(args)
                    self.assertEqual(ran, set())
                    self.assertFalse(result.lab_exists)


class UnsetTest(unittest.TestCase):
    """These read the scripts as text, because neither script runs without
    root and the lab."""

    def test_the_harness_unsets_it(self):
        lines = (HERE / "experiment.sh").read_text().splitlines()
        check = next(i for i, line in enumerate(lines) if line.startswith("values=$(py check"))
        unsets = [line.split()[1:] for line in lines[:check] if line.startswith("unset ")]
        self.assertTrue(any("LAB_BOOT_ISO" in words for words in unsets), unsets)

    def test_the_lab_check_unsets_it(self):
        lines = (HERE / "check.sh").read_text().splitlines()
        start = next(i for i, line in enumerate(lines) if '"$here/vm.sh"' in line)
        self.assertIn("unset LAB_BOOT_ISO", lines[:start])


if __name__ == "__main__":
    unittest.main()

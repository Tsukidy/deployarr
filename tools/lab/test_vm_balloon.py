"""Tests for vm.sh's balloon switch, LAB_BALLOON.

They run vm.sh with the stub programs of test_vm.py, so they need no root,
no KVM, and no lab, and they take no lab lock.
"""

import os
import re
import tempfile
import unittest
from unittest import mock

import test_vm
from test_vm import BIOS_VMS, HELD, HERE, VMS, devices, net_device

UEFI = ("uefi", "uefi2023", "uefi2", "uefi3")
ON = "LAB_BALLOON=1, so {} runs with a virtio-balloon-pci device."
BAD = "LAB_BALLOON must be 1 or empty, not '{}'."
BIOS = "LAB_BALLOON=1 works only for the UEFI VMs, not for {}."
TMP = re.escape(tempfile.gettempdir()) + r"/[^/,]+"


def run_vm(vm, balloon, prepare=True):
    """test_vm.run_vm with LAB_BALLOON set to balloon, or unset for None.
    test_vm.CLEARED drops a caller's LAB_BALLOON, so this lets the value
    through for the one call."""
    cleared = tuple(name for name in test_vm.CLEARED if name != "LAB_BALLOON")
    with mock.patch.dict(os.environ), mock.patch.object(test_vm, "CLEARED", cleared):
        os.environ.pop("LAB_BALLOON", None)
        if balloon is not None:
            os.environ["LAB_BALLOON"] = balloon
        return test_vm.run_vm(vm, None, prepare=prepare)


def kinds(args):
    return [d.split(",")[0] for d in devices(args)]


def balloon_lines(stderr):
    return [line for line in stderr.splitlines() if line.startswith("LAB_BALLOON")]


def same_paths(args):
    """args with each run's temporary folder replaced, so two runs compare."""
    return [re.sub(TMP, "<tmp>", arg) for arg in args]


@unittest.skipIf(HELD, "another lab network holds the host for a timing run")
class VmBalloonTest(unittest.TestCase):
    def test_one_adds_the_device_to_a_uefi_vm(self):
        for vm in UEFI:
            with self.subTest(vm=vm):
                result, args, _ = run_vm(vm, "1")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(kinds(args), ["virtio-blk-pci", "virtio-net-pci", "virtio-balloon-pci"])
                self.assertEqual(balloon_lines(result.stderr), [ON.format(vm)])

    def test_one_adds_only_the_device(self):
        for vm in UEFI:
            with self.subTest(vm=vm):
                _, with_it, _ = run_vm(vm, "1")
                _, without, _ = run_vm(vm, None)
                at = with_it.index("virtio-balloon-pci")
                self.assertEqual(with_it[at - 1], "-device")
                self.assertEqual(same_paths(with_it[:at - 1] + with_it[at + 1:]), same_paths(without))

    def test_unset_or_empty_adds_nothing(self):
        for vm in VMS:
            net = net_device(vm)
            for value in (None, ""):
                with self.subTest(vm=vm, value=value):
                    result, args, _ = run_vm(vm, value)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(kinds(args), ["virtio-blk-pci", net])
                    self.assertEqual(balloon_lines(result.stderr), [])

    def test_bios_stops_before_it_starts_anything(self):
        for vm in BIOS_VMS:
            with self.subTest(vm=vm):
                result, args, ran = run_vm(vm, "1", prepare=False)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stderr.splitlines(), [BIOS.format(vm)])
                self.assertEqual(result.stdout, "")
                self.assertIsNone(args)
                self.assertEqual(ran, set())
                self.assertFalse(result.lab_exists)

    def test_a_bad_value_starts_nothing(self):
        for vm in VMS:
            for value in ("0", "2", "yes", "true", " 1", "1 ", "11"):
                with self.subTest(vm=vm, value=value):
                    result, args, ran = run_vm(vm, value, prepare=False)
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stderr.splitlines(), [BAD.format(value)])
                    self.assertEqual(result.stdout, "")
                    self.assertIsNone(args)
                    self.assertEqual(ran, set())
                    self.assertFalse(result.lab_exists)


class HarnessUnsetTest(unittest.TestCase):
    """Reads experiment.sh as text, because it does not run without root and
    the lab."""

    def test_the_harness_unsets_it(self):
        lines = (HERE / "experiment.sh").read_text().splitlines()
        check = next(i for i, line in enumerate(lines) if line.startswith("values=$(py check"))
        unsets = [line.split()[1:] for line in lines[:check] if line.startswith("unset ")]
        self.assertTrue(any("LAB_BALLOON" in words for words in unsets), unsets)


if __name__ == "__main__":
    unittest.main()

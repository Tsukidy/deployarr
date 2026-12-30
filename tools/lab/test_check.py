"""Tests for the folder that check.sh writes its evidence to, and for its last lines.

They run bash, source lab.conf and lib.sh, and need no root and no lab.
"""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REFUSAL = "LAB_CHECK_OUT must be an absolute path, not '{}'.\n"


def bash(script, *args, check_out=None):
    """Runs script after sourcing lab.conf and lib.sh, with LAB_DIR=/srv/lab.

    check_out=None leaves LAB_CHECK_OUT unset.
    """
    env = {k: v for k, v in os.environ.items() if k not in ("LAB_NET", "LAB_CHECK_OUT")}
    env.update(HOME="/nonexistent", LAB_DIR="/srv/lab")
    if check_out is not None:
        env["LAB_CHECK_OUT"] = check_out
    return subprocess.run(
        ["bash", "-c", f'set -euo pipefail; source "{HERE}/lab.conf"; source "{HERE}/lib.sh"; {script}', "x", *args],
        env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False,
    )


class LabCheckOutTest(unittest.TestCase):
    def out(self, check_out):
        return bash("lab_check_out", check_out=check_out)

    def assert_prints(self, check_out, expected):
        result = self.out(check_out)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, expected + "\n", ""))

    def test_unset_or_empty_gives_the_checks_folder(self):
        for check_out in (None, ""):
            with self.subTest(check_out=check_out):
                self.assert_prints(check_out, "/srv/lab/checks")

    def test_an_absolute_path_prints_itself(self):
        self.assert_prints("/srv/lab/runs/835/check", "/srv/lab/runs/835/check")

    def test_repeated_and_trailing_slashes_go(self):
        self.assert_prints("/srv/lab//runs/835/check/", "/srv/lab/runs/835/check")

    def test_dot_dot_resolves(self):
        self.assert_prints("/srv/lab/runs/x/../835/check", "/srv/lab/runs/835/check")

    def test_a_symlink_resolves_to_its_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            top = os.path.realpath(tmp)
            os.mkdir(os.path.join(top, "real"))
            os.symlink(os.path.join(top, "real"), os.path.join(top, "link"))
            self.assert_prints(os.path.join(top, "link", "check"), os.path.join(top, "real", "check"))

    def test_a_relative_path_refuses(self):
        for check_out in ("check", "runs/835/check", "./check", "~/check"):
            with self.subTest(check_out=check_out):
                result = self.out(check_out)
                self.assertEqual((result.returncode, result.stdout, result.stderr),
                                 (2, "", REFUSAL.format(check_out)))


class LabMissingDirsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.top = os.path.realpath(tmp.name)

    def missing(self, path):
        result = bash('lab_missing_dirs "$1"', path)
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        return result.stdout.splitlines()

    def path(self, *parts):
        return os.path.join(self.top, *parts)

    def test_an_existing_folder_prints_nothing(self):
        self.assertEqual(self.missing(self.top), [])

    def test_a_missing_folder_prints_itself(self):
        self.assertEqual(self.missing(self.path("a")), [self.path("a")])

    def test_missing_parents_print_from_the_path_up(self):
        self.assertEqual(self.missing(self.path("a", "b", "c")),
                         [self.path("a", "b", "c"), self.path("a", "b"), self.path("a")])

    def test_an_existing_file_prints_nothing(self):
        Path(self.path("f")).write_text("x")
        self.assertEqual(self.missing(self.path("f")), [])

    def test_a_dangling_symlink_counts_as_existing(self):
        os.symlink(self.path("missing"), self.path("d"))
        self.assertEqual(self.missing(self.path("d", "x")), [self.path("d", "x")])


class CheckScriptTest(unittest.TestCase):
    """Reads check.sh as text, because no test runs it past its root check."""

    def setUp(self):
        self.lines = (HERE / "check.sh").read_text().splitlines()

    def first(self, predicate):
        return next(i for i, line in enumerate(self.lines) if predicate(line.strip()))

    def test_the_usage_and_the_vm_pattern_name_every_vm(self):
        vms = bash('echo "${VMS[*]}"').stdout.split()
        self.assertEqual(len(vms), 6)
        names = " ".join(f"[{vm}]" for vm in vms)
        self.assertIn(f"# Usage: sudo [env LAB_NET=<n>] tools/lab/check.sh {names}", self.lines)
        self.assertIn(f'usage="Usage: sudo [env LAB_NET=<n>] $0 {names}"', self.lines)
        pattern = self.lines[self.first(lambda line: line.startswith("own_vms="))]
        script = pattern + '\nprintf "%s\\n" "$@" | grep -E "$own_vms" || true'
        ours = [f"qemu-system-x86_64 -accel kvm -name deployarr-lab-{vm} -smp 1" for vm in vms]
        others = ["qemu-system-x86_64 -name deployarr-lab-uefi4", "qemu-system-x86_64 -name deployarr-lab1-bios2",
                  "qemu-system-x86_64 -name deployarr-lab-bios20"]
        result = bash(script, *ours, *others)
        self.assertEqual((result.returncode, result.stdout.splitlines(), result.stderr), (0, ours, ""))

    def test_the_path_rule_comes_before_the_check_starts_anything(self):
        rule = self.first(lambda line: line == "out_dir=$(lab_check_out) || exit 2")
        self.assertLess(rule, self.first(lambda line: line.startswith("lab_check_hold")))
        self.assertLess(rule, self.first(lambda line: line == "lab_lock"))
        self.assertLess(rule, self.first(lambda line: line.startswith("mkdir ")))

    def test_the_check_unsets_lab_balloon_before_it_starts_a_vm(self):
        start = self.first(lambda line: '"$here/vm.sh"' in line)
        self.assertIn("unset LAB_BALLOON", self.lines[:start])

    def test_the_missing_folders_are_recorded_before_mkdir(self):
        record = self.first(lambda line: line.startswith("mapfile -t out_new < <(lab_missing_dirs"))
        self.assertLess(record, self.first(lambda line: line == "trap cleanup EXIT"))
        self.assertLess(record, self.first(lambda line: line == 'mkdir -p "$out"'))

    def test_the_recursive_chown_covers_only_the_evidence_folder(self):
        chowns = [line.strip() for line in self.lines if "chown -R" in line and not line.strip().startswith("#")]
        self.assertTrue(chowns)
        for line in chowns:
            with self.subTest(line=line):
                self.assertIn('"$out"', line)
                self.assertNotIn("checks", line)


class CheckEndTest(unittest.TestCase):
    """Runs the end of check.sh, from the summary on, with a check_summary.py that prints a given result."""

    def end(self, result):
        """Return the finished process and the path of the zip."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        out = Path(tmp.name) / "lab-check-x"
        out.mkdir()
        (Path(tmp.name) / "check_summary.py").write_text(f'print("a test line")\nprint("{result}")\n')
        code = (HERE / "check.sh").read_text()
        end = code[code.index("\nsummary=$out/summary.txt\n"):]
        r = subprocess.run(["bash", "-c", f"set -euo pipefail; here=$1 out=$2\n{end}", "x", tmp.name, str(out)],
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False)
        self.assertEqual(r.stderr, "")
        self.assertTrue(Path(f"{out}.zip").is_file())
        return r, f"{out}.zip"

    def test_the_last_line_names_the_zip_after_the_result(self):
        for result, code in (("RESULT PASS", 0), ("RESULT FAIL", 1)):
            with self.subTest(result=result):
                r, zip_path = self.end(result)
                self.assertEqual(r.stdout.splitlines(),
                                 ["a test line", result, f"The evidence zip is {zip_path}."])
                self.assertEqual(r.returncode, code)


if __name__ == "__main__":
    unittest.main()

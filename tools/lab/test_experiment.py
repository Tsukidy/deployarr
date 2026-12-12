"""Tests for experiment.py and frames.py, the parts of the lab run harness that need no lab."""

import contextlib
import datetime
import io
import os
import re
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import experiment
import frames

HERE = Path(__file__).resolve().parent
TICKET = "570"
STORE = b"a store" * 100


def sh(*args, cwd):
    subprocess.run(args, cwd=cwd, check=True, capture_output=True)


def git_repo(path, files, branch):
    path.mkdir(parents=True)
    sh("git", "init", "-q", "-b", branch, cwd=path)
    for rel, text in files.items():
        (path / rel).parent.mkdir(parents=True, exist_ok=True)
        (path / rel).write_text(text)
    sh("git", "add", "-A", cwd=path)
    sh("git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "init", cwd=path)
    return subprocess.run(["git", "-C", path, "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()


def png_bytes(rows, extra=b""):
    """An 8-bit RGB PNG from rows of RGB bytes, with filter 0 on every row."""
    w, h = len(rows[0]) // 3, len(rows)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    raw = b"".join(b"\x00" + r for r in rows)
    return (frames.PNG_MAGIC + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + extra
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def screen(text_rows, w=8, h=6):
    """A black frame with white pixels on the given rows."""
    return [bytes([255] * 3 * w) if y in text_rows else bytes(3 * w) for y in range(h)]


def iso(t):
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).isoformat(timespec="milliseconds")


class Lab:
    """A temporary LAB_DIR, run folder, worktree, and harness checkout."""

    def __init__(self, base):
        self.base = Path(base)
        self.lab = self.base / "lab"
        self.run_folder = self.lab / "runs" / TICKET
        self.run_folder.mkdir(parents=True)
        tftp = self.lab / "tftp" / "2023"
        for rel, data in (("boot/uefi.bcd", b"lab store"), ("boot/bios.bcd", b"lab bios store"),
                          ("boot/fonts/wgl4_boot.ttf", b"font"), ("boot/x64/bootmgfw.efi", b"manager"),
                          ("boot/x64/boot.wim", b"wim")):
            (tftp / rel).parent.mkdir(parents=True, exist_ok=True)
            (tftp / rel).write_bytes(data)
        (self.lab / "tftp" / "manifest.txt").write_text(
            f"2023/boot/fonts/wgl4_boot.ttf 4 {experiment.sha256(tftp / 'boot/fonts/wgl4_boot.ttf')} -\n")
        (self.lab / "OVMF_VARS_4M.win23.fd").write_bytes(b"vars")
        (self.run_folder / "stores").mkdir()
        (self.run_folder / "stores" / "uefi-x.bcd").write_bytes(STORE)
        self.worktree = self.base / "wt"
        git_repo(self.worktree, {"docs/research/pxe-lab/captures/.keep": ""}, f"lab-{TICKET}-run-harness")
        self.checkout = self.base / "checkout"
        self.pin = git_repo(self.checkout, {"tools/lab/vm.sh": "vm\n", "tools/pxe-prototype/p.py": "p\n"}, "main")
        self.env = dict(os.environ, LAB_DIR=str(self.lab))
        old = os.environ.get("LAB_DIR")
        os.environ["LAB_DIR"] = str(self.lab)
        self.info = experiment.lab_info()
        if old is None:
            del os.environ["LAB_DIR"]
        else:
            os.environ["LAB_DIR"] = old

    def experiment(self, **over):
        values = {"ticket": TICKET, "run_folder": str(self.run_folder), "worktree": str(self.worktree),
                  "name": "test-page", "lab_pin": self.pin}
        values.update(over)
        return values

    def run_section(self, **over):
        values = {"vm": "uefi2023", "chain": "single", "base": "2023", "store": "stores/uefi-x.bcd",
                  "store_sha256": experiment.hashlib.sha256(STORE).hexdigest(), "loader_wait": "30",
                  "no_loader_cap": "240", "hard_cap": "300"}
        values.update(over)
        return values

    def write(self, exp=None, runs=None, where=None):
        exp = self.experiment() if exp is None else exp
        runs = {"x-control": self.run_section()} if runs is None else runs
        text = "[experiment]\n" + "".join(f"{k} = {v}\n" for k, v in exp.items() if v is not None)
        for name, sec in runs.items():
            text += f"\n[run {name}]\n" + "".join(f"{k} = {v}\n" for k, v in sec.items() if v is not None)
        path = Path(where) if where else self.run_folder / "experiment.conf"
        path.write_text(text)
        return str(path)

    def load(self, run="x-control", **kw):
        return experiment.load(self.write(**kw), run, self.info)


class ConfigTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lab = Lab(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def refused(self, pattern, **kw):
        with self.assertRaises(experiment.Refused) as cm:
            self.lab.load(**kw)
        self.assertRegex(str(cm.exception), pattern)
        return str(cm.exception)

    def test_a_good_config_gives_the_run_values(self):
        c = self.lab.load()
        self.assertEqual(c["run_folder"], str(self.lab.run_folder.resolve()))
        self.assertEqual(c["root"], str(self.lab.run_folder.resolve() / "roots" / "x-control"))
        self.assertEqual(c["fw"], "uefi")
        self.assertEqual(c["mac"], "52:54:00:41:00:12")
        self.assertEqual((c["qemu_timeout"], c["cap_seconds"], c["proto_seconds"]), (420, 600, 660))
        self.assertEqual(c["hold_screen"], "hold")
        values = experiment.shell(c)
        self.assertIn(f"run_folder={c['run_folder']}", values)
        self.assertIn("built=1", values)

    def test_shell_values_are_quoted(self):
        c = self.lab.load()
        c["name"] = "a b'$(touch x)"
        out = subprocess.run(["bash", "-c", experiment.shell(c) + '\nprintf %s "$name"'],
                             capture_output=True, text=True)
        self.assertEqual(out.stdout, "a b'$(touch x)")

    def test_each_missing_parameter_is_named(self):
        for key in experiment.EXPERIMENT_KEYS:
            with self.subTest(key=key):
                self.refused(rf"missing parameter {key} in \[experiment\]", exp=self.lab.experiment(**{key: None}))
        for key in experiment.RUN_REQUIRED:
            with self.subTest(key=key):
                self.refused(rf"missing parameter {key} in \[run x-control\]",
                             runs={"x-control": self.lab.run_section(**{key: None})})
        self.refused(r"missing parameter store in \[run x-control\]",
                     runs={"x-control": self.lab.run_section(store=None)})

    def test_an_unknown_parameter_or_section_is_refused(self):
        self.refused(r"unknown parameter wt in \[run x-control\]",
                     runs={"x-control": self.lab.run_section(wt="/tmp")})
        path = self.lab.write()
        Path(path).write_text(Path(path).read_text() + "\n[runs]\n")
        with self.assertRaisesRegex(experiment.Refused, r"unknown section \[runs\]"):
            experiment.load(path, "x-control", self.lab.info)

    def test_a_run_that_the_config_lacks_is_refused(self):
        self.refused(r"no \[run other\] section", run="other")

    def test_another_tickets_run_folder_is_refused(self):
        other = self.lab.lab / "runs" / "445"
        other.mkdir()
        self.refused(r"parameter run_folder = .*runs/445.*is not the ticket's run folder",
                     exp=self.lab.experiment(run_folder=str(other)))
        self.refused(r"parameter run_folder = .*runs/570/\.\./445", exp=self.lab.experiment(
            run_folder=str(self.lab.run_folder) + "/../445"))

    def test_a_ticket_that_does_not_match_the_run_folder_is_refused(self):
        self.refused(r"parameter run_folder = .*is not the ticket's run folder .*runs/571",
                     exp=self.lab.experiment(ticket="571"))

    def test_a_worktree_on_another_tickets_branch_is_refused(self):
        sh("git", "checkout", "-q", "-b", "lab-445-standard-menu-fonts", cwd=self.lab.worktree)
        self.refused(r"parameter worktree = .*branch lab-445-standard-menu-fonts, which does not name ticket 570")
        sh("git", "checkout", "-q", "-b", "lab-5700-x", cwd=self.lab.worktree)
        self.refused(r"parameter worktree = .*does not name ticket 570")

    def test_a_worktree_that_is_not_a_worktree_top_is_refused(self):
        self.refused(r"parameter worktree = .*/wt/docs in .*: is not the top of a git worktree",
                     exp=self.lab.experiment(worktree=str(self.lab.worktree / "docs")))
        self.refused(r"parameter worktree = /nonexistent in .*: does not exist",
                     exp=self.lab.experiment(worktree="/nonexistent"))

    def test_a_store_or_root_outside_the_run_folder_or_worktree_is_refused(self):
        outside = Path(self.tmp.name) / "elsewhere.bcd"
        outside.write_bytes(STORE)
        self.refused(r"parameter store = .*elsewhere\.bcd.*is outside",
                     runs={"x-control": self.lab.run_section(store=str(outside))})
        self.refused(r"parameter store = \.\./445/stores/uefi-x\.bcd.*is outside",
                     runs={"x-control": self.lab.run_section(store="../445/stores/uefi-x.bcd")})
        self.refused(r"parameter root = .*tftp/2023.*is outside", runs={"x-control": self.lab.run_section(
            base=None, store=None, root=str(self.lab.lab / "tftp" / "2023"))})
        # A link inside the run folder that points out of it is outside too.
        (self.lab.run_folder / "link.bcd").symlink_to(outside)
        self.refused(r"parameter store = link\.bcd.*is outside",
                     runs={"x-control": self.lab.run_section(store="link.bcd")})

    def test_a_store_in_the_worktree_is_inside(self):
        (self.lab.worktree / "s.bcd").write_bytes(STORE)
        c = self.lab.load(runs={"x-control": self.lab.run_section(store=str(self.lab.worktree / "s.bcd"))})
        self.assertEqual(c["store"], str((self.lab.worktree / "s.bcd").resolve()))

    def test_a_config_outside_the_run_folder_and_worktree_is_refused(self):
        self.refused(r"config .*/outside\.conf is outside the run folder", where=Path(self.tmp.name) / "outside.conf")

    def test_root_and_base_together_are_refused(self):
        self.refused(r"sets root and also base or store",
                     runs={"x-control": self.lab.run_section(root="roots/x")})

    def test_bad_values_are_named(self):
        cases = {
            "vm": ("uefi2024", r"parameter vm = uefi2024 .*not a VM of lab\.conf"),
            "chain": ("double", r"parameter chain = double .*not one of single, two-stage"),
            "store_sha256": ("abc", r"parameter store_sha256 = abc .*not a SHA-256"),
            "hard_cap": ("0", r"parameter hard_cap = 0 .*not a whole number"),
            "loader_wait": ("300", r"parameter loader_wait = 300 .*less than hard_cap"),
            "no_loader_cap": ("301", r"parameter no_loader_cap = 301 .*not be more than hard_cap"),
            "quiet_after": ("missing.sdi", r"quiet_after and quiet_wait .* go together"),
            "hold_screen": ("Menu!", r"parameter hold_screen = Menu! "),
            "base": ("../2023", r"parameter base = \.\./2023 .*folder name"),
        }
        for key, (value, pattern) in cases.items():
            with self.subTest(key=key):
                self.refused(pattern, runs={"x-control": self.lab.run_section(**{key: value})})
        self.refused(r"parameter lab_pin = main .*not a full commit ID", exp=self.lab.experiment(lab_pin="main"))
        self.refused(r"parameter ticket = 57x ", exp=self.lab.experiment(ticket="57x"))

    def test_a_long_run_folder_is_refused_for_its_sockets(self):
        run = "x" * 120
        self.refused(r"socket path .* longer than 107 bytes", run=run, runs={run: self.lab.run_section()})

    def test_chains_are_the_prototypes(self):
        sys.path.insert(0, str(HERE.parent / "pxe-prototype"))
        try:
            import policy
        finally:
            sys.path.pop(0)
        self.assertEqual(experiment.CHAINS, tuple(c.value for c in policy.Chain))


class RootTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lab = Lab(self.tmp.name)
        self.c = self.lab.load()

    def tearDown(self):
        self.tmp.cleanup()

    def build(self):
        with contextlib.redirect_stdout(io.StringIO()):
            return experiment.build_root(self.c)

    def test_the_root_links_the_base_and_copies_the_store(self):
        self.assertEqual(self.build(), 0)
        root = Path(self.c["root"])
        base = self.lab.lab / "tftp" / "2023"
        build = Path(self.c["root"] + "-build.txt").read_text().splitlines()
        self.assertEqual(build[-1], "ROOT-OK")
        self.assertIn("files=5 links=4 variants=1", build)
        self.assertEqual(os.stat(root / "boot/x64/boot.wim").st_ino, os.stat(base / "boot/x64/boot.wim").st_ino)
        st = os.stat(root / "boot/uefi.bcd")
        self.assertEqual(((root / "boot/uefi.bcd").read_bytes(), st.st_nlink, stat.S_IMODE(st.st_mode)),
                         (STORE, 1, 0o444))
        self.assertEqual((base / "boot/uefi.bcd").read_bytes(), b"lab store")
        experiment.check_root(self.c)

    def test_a_root_that_exists_is_not_built_again(self):
        self.build()
        with self.assertRaisesRegex(experiment.Refused, r"roots/x-control exists"):
            self.build()

    def test_a_store_with_another_hash_is_refused(self):
        (self.lab.run_folder / "stores" / "uefi-x.bcd").write_bytes(b"changed")
        with self.assertRaisesRegex(experiment.Refused, r"parameter store_sha256 = .*the store .* is "):
            self.build()
        self.assertFalse(os.path.exists(self.c["root"]))

    def test_a_changed_root_is_refused_before_a_run(self):
        self.build()
        root = Path(self.c["root"])
        f = root / "boot/fonts/wgl4_boot.ttf"
        f.unlink()
        f.write_bytes(b"font")
        with self.assertRaisesRegex(experiment.Refused, r"wgl4_boot\.ttf is no longer inode"):
            experiment.check_root(self.c)

    def test_an_added_file_is_refused_before_a_run(self):
        self.build()
        (Path(self.c["root"]) / "boot" / "extra").write_bytes(b"x")
        with self.assertRaisesRegex(experiment.Refused, r"are not the files of"):
            experiment.check_root(self.c)

    def test_a_missing_root_is_refused_before_a_run(self):
        with self.assertRaisesRegex(experiment.Refused, r"no TFTP root .*Build it with the root command"):
            experiment.check_root(self.c)

    def test_a_root_the_ticket_built_must_serve_the_store(self):
        root = self.lab.run_folder / "own-root"
        (root / "boot").mkdir(parents=True)
        (root / "boot/uefi.bcd").write_bytes(b"other")
        c = self.lab.load(runs={"x-control": self.lab.run_section(base=None, store=None, root="own-root")})
        with self.assertRaisesRegex(experiment.Refused, r"parameter store_sha256 = .*own-root/boot/uefi\.bcd is "):
            experiment.check_root(c)
        (root / "boot/uefi.bcd").write_bytes(STORE)
        experiment.check_root(c)


class CheckoutTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lab = Lab(self.tmp.name)
        self.c = self.lab.load()

    def tearDown(self):
        self.tmp.cleanup()

    def test_a_clean_pinned_checkout_passes(self):
        experiment.check_checkout(self.c, str(self.lab.checkout))

    def test_a_local_change_is_refused(self):
        (self.lab.checkout / "tools/lab/vm.sh").write_text("changed\n")
        with self.assertRaisesRegex(experiment.Refused, r"has local changes in tools/lab"):
            experiment.check_checkout(self.c, str(self.lab.checkout))

    def test_a_checkout_that_differs_from_the_pin_is_refused(self):
        (self.lab.checkout / "tools/lab/vm.sh").write_text("changed\n")
        sh("git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-am", "x",
           cwd=self.lab.checkout)
        with self.assertRaisesRegex(experiment.Refused, rf"parameter lab_pin = {self.lab.pin}: .*differ from it"):
            experiment.check_checkout(self.c, str(self.lab.checkout))

    def test_a_run_whose_folder_exists_is_refused(self):
        os.makedirs(self.c["out"])
        with self.assertRaisesRegex(experiment.Refused, r"the run's folder .*x-control exists"):
            experiment.check_run(self.c, str(self.lab.checkout))


class ShellRefusalTest(unittest.TestCase):
    """experiment.sh run stops on a bad config before it starts any process."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lab = Lab(self.tmp.name)
        self.bin = Path(self.tmp.name) / "bin"
        self.bin.mkdir()
        self.calls = Path(self.tmp.name) / "calls.txt"
        for tool in ("sudo", "dumpcap", "qemu-system-x86_64", "swtpm", "timeout", "tshark", "flock", "pgrep", "ss"):
            fake = self.bin / tool
            fake.write_text(f'#!/bin/sh\necho "{tool} $*" >> "{self.calls}"\n')
            fake.chmod(0o755)

    def tearDown(self):
        self.tmp.cleanup()

    def run_harness(self, config):
        env = dict(self.lab.env, PATH=f"{self.bin}:{os.environ['PATH']}")
        before = sorted(p.name for p in self.lab.run_folder.iterdir())
        r = subprocess.run(["bash", str(HERE / "experiment.sh"), "run", config, "x-control"],
                           capture_output=True, text=True, env=env)
        self.assertEqual(sorted(p.name for p in self.lab.run_folder.iterdir()), before)
        self.assertFalse(self.calls.exists(), self.calls.read_text() if self.calls.exists() else "")
        return r

    def test_a_missing_parameter_stops_the_run(self):
        r = self.run_harness(self.lab.write(runs={"x-control": self.lab.run_section(hard_cap=None)}))
        self.assertEqual(r.returncode, 2)
        self.assertIn("missing parameter hard_cap in [run x-control]", r.stderr)

    def test_a_path_outside_the_run_folder_stops_the_run(self):
        other = self.lab.lab / "runs" / "445"
        (other / "stores").mkdir(parents=True)
        (other / "stores" / "uefi-x.bcd").write_bytes(STORE)
        r = self.run_harness(self.lab.write(runs={"x-control": self.lab.run_section(
            store=str(other / "stores" / "uefi-x.bcd"))}))
        self.assertEqual(r.returncode, 2)
        self.assertRegex(r.stderr, r"parameter store = .*runs/445/stores/uefi-x\.bcd.*is outside")


class RequestsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "root"
        (self.root / "boot" / "fonts").mkdir(parents=True)
        (self.root / "boot" / "uefi.bcd").write_bytes(b"store")
        (self.root / "boot" / "fonts" / "wgl4_boot.ttf").write_bytes(b"font")
        self.log = Path(self.tmp.name) / "prototype.log"
        r = self.root
        self.log.write_text("\n".join([
            "2026-12-09T20:40:43.295+00:00 started chain=single root=x",
            r'2026-12-09T20:40:51.000+00:00 tftp-received client=10.41.0.177:1 kind=RRQ file=\boot\uefi.bcd mode=octet options="blksize=1456"',
            rf'2026-12-09T20:40:51.100+00:00 transfer-finished client=10.41.0.177:1 file=\boot\uefi.bcd path={r}/boot/uefi.bcd size=5 options="blksize=1456" seconds=0.1 blocks_sent=1 outcome=complete',
            r'2026-12-09T20:40:51.200+00:00 tftp-received client=10.41.0.177:2 kind=RRQ file=\EFI\Microsoft\Boot\fonts\segoe_slboot.ttf mode=octet options="tsize=0"',
            "2026-12-09T20:40:51.201+00:00 tftp-sent client=10.41.0.177:2 kind=ERROR code=1",
            r'2026-12-09T20:40:51.300+00:00 tftp-received client=10.41.0.177:3 kind=RRQ file=\boot\fonts\wgl4_boot.ttf mode=octet options="blksize=1456"',
            rf'2026-12-09T20:40:51.400+00:00 transfer-finished client=10.41.0.177:3 file=\boot\fonts\wgl4_boot.ttf path={r}/boot/fonts/wgl4_boot.ttf size=4 seconds=0.1 blocks_sent=1 outcome=complete',
            r'2026-12-09T20:41:51.000+00:00 tftp-received client=10.41.0.177:4 kind=RRQ file=\EFI\Microsoft\Boot\Policies\UnlockToken.pol mode=octet',
            "2026-12-09T20:41:51.001+00:00 tftp-sent client=10.41.0.177:4 kind=ERROR code=1",
        ]) + "\n")

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_table_and_summary(self):
        out = experiment.request_table(self.log, self.root, "uefi")
        self.assertIn("rrqs=4", out)
        self.assertIn(f"served 5 {experiment.hashlib.sha256(b'store').hexdigest()} boot/uefi.bcd", out)
        self.assertIn("fonts_requested=segoe_slboot.ttf,wgl4_boot.ttf", out)
        self.assertIn("other_fonts=segoe_slboot.ttf", out)
        self.assertIn(r"default_path_fonts=\EFI\Microsoft\Boot\fonts\segoe_slboot.ttf", out)
        self.assertIn("store_parsed=yes", out)
        self.assertIn("boot_wim_complete=no", out)
        self.assertIn("unlocktoken=yes", out)
        self.assertIn(r"\EFI\Microsoft\Boot\fonts\segoe_slboot.ttf tsize=0", experiment.request_seq(self.log))

    def test_a_path_outside_the_root_is_marked(self):
        out = experiment.request_table(self.log, Path(self.tmp.name) / "elsewhere", "uefi")
        self.assertTrue(any("OUTSIDE-ROOT:" in line for line in out))


class EarlyEndTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        (self.d / "derived").mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def times(self, rule, after="b0", markers=0):
        (self.d / "times.txt").write_text(
            "host-boot-before boot_id=b0 2026-12-09T20:40:44.561Z epoch=1796848844.561286 uptime=1\n"
            "vm-start 2026-12-09T20:40:44.561Z epoch=1796848844.561420 uptime=1\n"
            f"vm-ended-early 2026-12-09T20:42:44.000Z epoch=1796848964.000000 uptime=2\n"
            f"stop-rule={rule} shots=90\nqemu_exit=0\n"
            f"host-boot-after boot_id={after} 2026-12-09T20:42:17.298Z epoch=1796848937.298001 uptime=3\n"
            f"journal_boot_markers={markers}\njournal_window_lines=19\n")

    def test_a_run_that_a_stop_rule_ended(self):
        self.times("loader+30")
        out, verdict = experiment.judge(self.d)
        self.assertEqual(verdict, "none")
        self.assertEqual(out[-1], "EARLY-END=none host_same_boot=yes")

    def test_a_host_reboot_is_named(self):
        self.times("loader+30", after="b1")
        self.assertEqual(experiment.judge(self.d)[0][-1], "EARLY-END=none host_same_boot=NO")

    def test_an_early_end_without_proofs_stops(self):
        self.times("vm-ended-early")
        out, verdict = experiment.judge(self.d)
        self.assertEqual(verdict, "STOP")
        self.assertIn("proof2", out[2])
        self.assertTrue(out[2].endswith("FAIL"))

    def test_an_early_end_with_proofs(self):
        self.times("vm-ended-early")
        end = 1796848964.0
        (self.d / "qmp-events.log").write_text(
            '1.0 {"timestamp": {"seconds": %d, "microseconds": 0}, "event": "SHUTDOWN", '
            '"data": {"guest": true, "reason": "guest-shutdown"}}\n' % end)
        (self.d / "derived" / "frames.txt").write_text(
            "## segments: first-last frames, times, text-band set\n"
            f"0001-0010 {iso(end - 120)} to {iso(end - 61)} black frames=10\n"
            f"0011-0070 {iso(end - 60)} to {iso(end - 1)} text_set=abc frames=60\n")
        out, verdict = experiment.judge(self.d)
        self.assertEqual(verdict, "proofs-hold", out)


class FramesTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.shots = self.d / "shots"
        self.shots.mkdir()
        self.t = 1796848900.0

    def tearDown(self):
        self.tmp.cleanup()

    def log(self, unlock=True):
        t = self.t
        lines = [
            rf"{iso(t - 6)} tftp-received client=c:1 kind=RRQ file=\boot\uefi.bcd options=blksize=1456",
            rf"{iso(t - 5)} transfer-finished client=c:1 file=\boot\uefi.bcd outcome=complete",
            rf"{iso(t)} tftp-received client=c:2 kind=RRQ file=\boot\x64\boot.wim options=blksize=1456",
            rf"{iso(t + 10)} transfer-finished client=c:2 file=\boot\x64\boot.wim outcome=complete",
        ]
        if unlock:
            lines.append(rf"{iso(t + 11)} tftp-received client=c:3 kind=RRQ file=\EFI\Microsoft\Boot\Policies\UnlockToken.pol")
        p = self.d / "prototype.log"
        p.write_text("\n".join(lines) + "\n")
        return p

    def shot(self, n, at, rows, reason="tick"):
        p = self.shots / f"{n:04d}.png"
        p.write_bytes(png_bytes(screen(rows)))
        os.utime(p, (at, at))
        with open(self.shots / "shots.tsv", "a") as f:
            if n == 1:
                f.write("n\tepoch_before\tepoch_after\treason\thmp_reply\n")
            f.write(f"{n}\t{at}\t{at}\t{reason}\t\n")
        return str(p)

    def test_bands_and_compare(self):
        a = self.shot(1, self.t, {1, 2, 4})
        size, found, _ = frames.bands(a)
        self.assertEqual(size, (8, 6))
        self.assertEqual([(k, top, bottom) for k, top, bottom, *_ in found], [("text", 1, 2), ("text", 4, 4)])
        b = self.shot(2, self.t, {1, 2, 4})
        c = self.shot(3, self.t, {1})
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(frames.compare(a, b), 0)
            self.assertEqual(frames.compare(a, c), 1)

    def test_select_picks_the_hold_and_the_loading_screen(self):
        self.shot(1, self.t - 4.5, {0})
        hold = self.shot(2, self.t - 3, {1})
        self.shot(3, self.t + 0.5, {2})
        loading = self.shot(4, self.t + 2, {3})
        self.shot(5, self.t + 12, {4}, reason="last")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            frames.select(self.log(), self.shots, "menu")
        lines = out.getvalue().splitlines()
        self.assertTrue(lines[0].startswith(f"SELECT menu {hold} "), lines)
        self.assertTrue(lines[1].startswith(f"SELECT loading-files {loading} "), lines)
        self.assertTrue(lines[2].startswith(f"LAST {self.shots / '0005.png'} "), lines)

    def test_select_takes_the_last_screen_without_unlocktoken(self):
        self.shot(1, self.t + 2, {3})
        last = self.shot(2, self.t + 20, {1})
        self.shot(3, self.t + 21, set())
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            frames.select(self.log(unlock=False), self.shots)
        self.assertIn(f"SELECT last-screen {last} ", out.getvalue())

    def test_report_lists_segments(self):
        self.shot(1, self.t + 1, {1})
        self.shot(2, self.t + 2, {1})
        self.shot(3, self.t + 3, set())
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            frames.report(self.log(), self.shots)
        segs = out.getvalue().split("## segments")[1].splitlines()[1:]
        self.assertEqual(len(segs), 2)
        self.assertTrue(segs[0].startswith("0001-0002 ") and "frames=2" in segs[0])
        self.assertTrue(segs[1].startswith("0003-0003 ") and " black " in segs[1])

    def test_pngcheck_refuses_a_text_chunk(self):
        good = self.d / "good.png"
        good.write_bytes(png_bytes(screen({1})))
        bad = self.d / "bad.png"
        text = b"tEXtComment\x00x"
        bad.write_bytes(png_bytes(screen({1}), extra=struct.pack(">I", len(text) - 4) + text + b"\0\0\0\0"))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(frames.pngcheck([good]), 0)
            self.assertEqual(frames.pngcheck([good, bad]), 1)


class HashListTest(unittest.TestCase):
    def test_a_file_in_a_list_matches_and_an_empty_list_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "f"
            f.write_bytes(b"windows file")
            listed = Path(d) / "list"
            listed.write_text(f"{experiment.sha256(f)} f\n")
            other = Path(d) / "other"
            other.write_text("0" * 64 + "\n")
            self.assertEqual(experiment.hash_lists_match([f], [listed, other]), {f: [listed]})
            Path(d, "empty").write_text("")
            with self.assertRaisesRegex(experiment.Refused, "empty"):
                experiment.hash_lists_match([f], [listed, Path(d, "empty")])


class ProcessTest(unittest.TestCase):
    """The idle and leftover checks match lab processes by name and argument vector."""

    LAB = {
        "qemu-system-x86_64": (["qemu-system-x86_64", "-accel", "kvm", "-name", "deployarr-lab-uefi2023"],
                               "a lab VM runs"),
        "qemu-system-x86": (["/usr/bin/qemu-system-x86_64", "-name", "other"], "a QEMU runs"),
        "dumpcap": (["dumpcap", "-i", "br-lab", "-w", "-"], "a dumpcap runs"),
        "swtpm": (["swtpm", "socket", "--tpm2"], "a swtpm runs"),
        "python3": (["python3", "-B", "/x/tools/pxe-prototype/pxe_prototype.py", "--root", "r"],
                    "a PXE prototype runs"),
        "bash": (["bash", "tools/lab/check.sh"], "a lab check runs"),
    }
    # Command lines that name a lab program but run something else. A pgrep -f
    # pattern on the command line matches each of them.
    NOT_LAB = {
        "bash": ["bash", "-c", "tail -f dumpcap.log; grep pxe_prototype.py x; echo tools/lab/check.sh swtpm"],
        "less": ["less", "tools/lab/check.sh"],
        "grep": ["grep", "-r", "qemu-system.*deployarr-lab-", "."],
        "python3": ["python3", "-I", "tools/lab/experiment.py", "check", "pxe_prototype.py"],
        "sudo": ["sudo", "-n", "timeout", "660", "python3", "-B", "pxe_prototype.py"],
        "vim": ["vim", "dumpcap", "swtpm"],
        "qemu-img": ["qemu-img", "create", "-f", "qcow2", "deployarr-lab-x"],
    }

    def proc(self, root, entries):
        for pid, (comm, argv) in enumerate(entries, start=100):
            d = Path(root) / str(pid)
            d.mkdir()
            (d / "cmdline").write_bytes(b"".join(a.encode() + b"\0" for a in argv))
            (d / "comm").write_text(comm + "\n")
        (Path(root) / "self").mkdir()

    def test_each_lab_process_is_found(self):
        for comm, (argv, kind) in self.LAB.items():
            with self.subTest(comm=comm):
                self.assertEqual(experiment.process_kind(argv, comm), kind)

    def test_a_command_line_that_names_a_lab_program_is_not_busy(self):
        for comm, argv in self.NOT_LAB.items():
            with self.subTest(comm=comm):
                self.assertIsNone(experiment.process_kind(argv, comm))

    def test_procs_on_a_proc_tree(self):
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, list(self.NOT_LAB.items()))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(experiment.procs(root), 0)
            self.assertEqual(out.getvalue(), "")
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, list(self.NOT_LAB.items()) + [("dumpcap", self.LAB["dumpcap"][0])])
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(experiment.procs(root), 1)
            self.assertEqual(out.getvalue().splitlines(), ["107 dumpcap -i br-lab -w -", "BUSY a dumpcap runs"])


class NoPastTicketTest(unittest.TestCase):
    def test_the_harness_names_no_ticket_run_folder_or_worktree(self):
        pattern = re.compile(r"#[0-9]{2,}|runs/[0-9]|deployarr-wt/|worktrees/|lab-[0-9]+-")
        for name in ("experiment.sh", "experiment.py", "frames.py"):
            with self.subTest(name=name):
                self.assertEqual(pattern.findall((HERE / name).read_text()), [])


if __name__ == "__main__":
    unittest.main()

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
import unittest.mock
import zlib
from pathlib import Path

import experiment
import frames

HERE = Path(__file__).resolve().parent
TICKET = "9001"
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
        # The default lab network, whatever LAB_NET the tests run with.
        self.env = dict(os.environ, LAB_DIR=str(self.lab), LAB_NET="")
        self.info = self.lab_info()

    def lab_info(self, net=""):
        return experiment.lab_info(env={"LAB_DIR": str(self.lab), "LAB_NET": net})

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

    def load(self, run="x-control", info=None, **kw):
        return experiment.load(self.write(**kw), run, self.info if info is None else info)


class LabNetTest(unittest.TestCase):
    """lab_info reads the names of the lab network that LAB_NET picks from lab.conf."""

    def test_each_lab_network_has_its_names(self):
        cases = {
            "": ("br-lab", "10.41.0.1", "", "br-lab", "deployarr-lab", "52:54:00:41:00:12", 0),
            "0": ("br-lab", "10.41.0.1", "", "br-lab", "deployarr-lab", "52:54:00:41:00:12", 0),
            "1": ("br-lab1", "10.42.0.1", "deployarr-lab1", "pxe0", "deployarr-lab1", "52:54:00:42:00:12", 1),
            "8": ("br-lab8", "10.49.0.1", "deployarr-lab8", "pxe0", "deployarr-lab8", "52:54:00:49:00:12", 8),
        }
        for net, want in cases.items():
            with self.subTest(net=net):
                i = experiment.lab_info(env={"LAB_NET": net, "LAB_DIR": "/lab"})
                self.assertEqual((i["BRIDGE"], i["SERVER_IP"], i["PXE_NETNS"], i["PXE_IF"], i["VM_PREFIX"],
                                  i["vms"]["uefi2023"]["mac"], i["LAB_NUM"]), want)
                self.assertEqual(i["VM_HOME"], "/lab" if want[-1] == 0 else f"/lab/lab{net}")

    def test_a_bad_lab_net_is_refused_with_lab_confs_message(self):
        with self.assertRaisesRegex(experiment.Refused, r"LAB_NET must be empty or a number from 0 to 8, not '9'"):
            experiment.lab_info(env={"LAB_NET": "9"})

    def test_the_table_of_every_lab_network(self):
        nets = experiment.lab_nets()
        self.assertEqual(sorted(nets), list(range(9)))
        self.assertEqual(nets[0], {"bridge": "br-lab", "server_ip": "10.41.0.1", "vm_prefix": "deployarr-lab",
                                   "taps": {"uefi": "tap-uefi", "uefi2023": "tap-uefi2023", "bios": "tap-bios",
                                            "uefi2": "tap-uefi2", "uefi3": "tap-uefi3", "bios2": "tap-bios2"}})
        self.assertEqual((nets[1]["bridge"], nets[1]["server_ip"], nets[1]["vm_prefix"], nets[1]["taps"]["bios"]),
                         ("br-lab1", "10.42.0.1", "deployarr-lab1", "tap1-bios"))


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

    def test_the_vm_folder_and_lock_follow_the_lab_network(self):
        lab_dir = self.lab.lab.resolve()
        c = self.lab.load()
        values = experiment.shell(c).splitlines()
        self.assertIn(f"vmdir={c['out']}/uefi2023", values)
        self.assertIn(f"lab_lock={lab_dir}/runs/.lab-run.lock", values)
        c = self.lab.load(info=self.lab.lab_info("1"))
        values = experiment.shell(c).splitlines()
        self.assertIn(f"vmdir={c['out']}/lab1/uefi2023", values)
        self.assertIn(f"lab_lock={lab_dir}/runs/.lab1-run.lock", values)
        self.assertIn("mac=52:54:00:42:00:12", values)

    def test_each_vm_of_lab_conf_is_accepted(self):
        macs = {"uefi": "11", "uefi2023": "12", "bios": "21", "uefi2": "13", "uefi3": "14", "bios2": "22"}
        self.assertEqual(set(self.lab.info["vms"]), set(macs))
        for vm, last in macs.items():
            with self.subTest(vm=vm):
                c = self.lab.load(runs={"x-control": self.lab.run_section(vm=vm)})
                self.assertEqual((c["vm"], c["fw"], c["mac"]),
                                 (vm, "bios" if vm.startswith("bios") else "uefi", f"52:54:00:41:00:{last}"))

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
        other = self.lab.lab / "runs" / "9002"
        other.mkdir()
        self.refused(r"parameter run_folder = .*runs/9002.*is not the ticket's run folder",
                     exp=self.lab.experiment(run_folder=str(other)))
        self.refused(r"parameter run_folder = .*runs/9001/\.\./9002", exp=self.lab.experiment(
            run_folder=str(self.lab.run_folder) + "/../9002"))

    def test_a_ticket_that_does_not_match_the_run_folder_is_refused(self):
        self.refused(r"parameter run_folder = .*is not the ticket's run folder .*runs/9003",
                     exp=self.lab.experiment(ticket="9003"))

    def test_a_worktree_on_another_tickets_branch_is_refused(self):
        sh("git", "checkout", "-q", "-b", "lab-9002-other-page", cwd=self.lab.worktree)
        self.refused(r"parameter worktree = .*branch lab-9002-other-page, which does not name ticket 9001")
        sh("git", "checkout", "-q", "-b", "lab-90010-x", cwd=self.lab.worktree)
        self.refused(r"parameter worktree = .*does not name ticket 9001")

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
        self.refused(r"parameter store = \.\./9002/stores/uefi-x\.bcd.*is outside",
                     runs={"x-control": self.lab.run_section(store="../9002/stores/uefi-x.bcd")})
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
    """experiment.sh run stops for root or a bad config before it starts any process.

    A fake id gives the user ID, so the tests check the same refusals as root
    and as a normal user."""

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
        # The script calls id itself, so this fake does not write to calls.txt.
        fake = self.bin / "id"
        fake.write_text('#!/bin/sh\n[ "$*" = -u ] || exit 1\necho "$FAKE_UID"\n')
        fake.chmod(0o755)

    def tearDown(self):
        self.tmp.cleanup()

    def run_harness(self, config, uid=1000, **extra):
        env = dict(self.lab.env, PATH=f"{self.bin}:{os.environ['PATH']}", FAKE_UID=str(uid), **extra)
        before = sorted(p.name for p in self.lab.run_folder.iterdir())
        r = subprocess.run(["bash", str(HERE / "experiment.sh"), "run", config, "x-control"],
                           capture_output=True, text=True, env=env)
        self.assertEqual(sorted(p.name for p in self.lab.run_folder.iterdir()), before)
        self.assertFalse(self.calls.exists(), self.calls.read_text() if self.calls.exists() else "")
        return r

    def test_root_is_refused(self):
        r = self.run_harness(self.lab.write(), uid=0)
        self.assertEqual((r.returncode, r.stdout, r.stderr),
                         (2, "", "Run this as your user. It uses sudo -n where it needs root.\n"))

    def test_a_missing_parameter_stops_the_run(self):
        r = self.run_harness(self.lab.write(runs={"x-control": self.lab.run_section(hard_cap=None)}))
        self.assertEqual(r.returncode, 2)
        self.assertIn("missing parameter hard_cap in [run x-control]", r.stderr)

    def test_a_path_outside_the_run_folder_stops_the_run(self):
        other = self.lab.lab / "runs" / "9002"
        (other / "stores").mkdir(parents=True)
        (other / "stores" / "uefi-x.bcd").write_bytes(STORE)
        r = self.run_harness(self.lab.write(runs={"x-control": self.lab.run_section(
            store=str(other / "stores" / "uefi-x.bcd"))}))
        self.assertEqual(r.returncode, 2)
        self.assertRegex(r.stderr, r"parameter store = .*runs/9002/stores/uefi-x\.bcd.*is outside")

    def test_a_bad_lab_net_stops_the_run(self):
        r = self.run_harness(self.lab.write(), LAB_NET="9")
        self.assertEqual(r.returncode, 2)
        self.assertIn("LAB_NET must be empty or a number from 0 to 8, not '9'.", r.stderr)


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


T0 = 1796848900.0


def timer_run(d, rule, shots, rrqs, qmp=None, stamps=None, eof=None):
    """A run folder for the timer: times.txt, prototype.log, derived/frames.txt, shots/shots.tsv, qmp-events.log.

    shots: (n, time, text_set or None for black). rrqs: (time, file). qmp: (time, event, guest, reason).
    stamps: {name: time}. qmp=None writes no QMP log."""
    d = Path(d)
    (d / "derived").mkdir(parents=True, exist_ok=True)
    (d / "shots").mkdir(exist_ok=True)
    lines = [f"vm-start {iso(T0 - 10)[:-6]}Z epoch={T0 - 10:.6f} uptime=1"]
    if rule:
        lines.append(f"stop-rule={rule} shots={len(shots)}")
    for name, t in (stamps or {}).items():
        lines.append(f"{name} {iso(t)[:-6]}Z epoch={t:.6f} uptime=2")
    (d / "times.txt").write_text("\n".join(lines) + "\n")
    (d / "prototype.log").write_text("".join(
        f'{iso(t)} tftp-received client=c:{i} kind=RRQ file={f} mode=octet options="tsize=0"\n'
        for i, (t, f) in enumerate(rrqs)))
    rows = ["n\ttime\treason\tblack\ttext_set\tbar\tlast_tftp_line"]
    segs = []
    for n, t, tid in shots:
        rows.append(f"{n}\t{iso(t)}\ttick\t{'-' if tid else 'black'}\t{tid or 'f0'}\t-\t-")
        if segs and segs[-1]["tid"] == tid:
            segs[-1].update(b=n, tb=t, count=segs[-1]["count"] + 1)
        else:
            segs.append({"tid": tid, "a": n, "ta": t, "b": n, "tb": t, "count": 1})
    rows.append("## segments: first-last frames, times, text-band set")
    for g in segs:
        rows.append(f"{g['a']:04d}-{g['b']:04d} {iso(g['ta'])} to {iso(g['tb'])} "
                    f"{'text_set=' + g['tid'] if g['tid'] else 'black'} frames={g['count']}")
    (d / "derived" / "frames.txt").write_text("\n".join(rows) + "\n")
    (d / "shots" / "shots.tsv").write_text("n\tepoch_before\tepoch_after\treason\thmp_reply\n" + "".join(
        f"{n}\t{t - 0.03:.6f}\t{t + 0.01:.6f}\ttick\t\n" for n, t, _ in shots))
    if qmp is not None:
        text = f"{T0 - 10:.6f} CONNECTED {d}/qmp.sock\n"
        for t, ev, guest, reason in qmp:
            e = {"timestamp": {"seconds": int(t), "microseconds": round((t - int(t)) * 1e6)}, "event": ev,
                 "data": {"guest": guest, "reason": reason}}
            text += f"{t + 0.0001:.6f} {experiment.json.dumps(e)}\n"
        if eof is not None:
            text += f"{eof:.6f} EOF\n"
        (d / "qmp-events.log").write_text(text)
    return str(d)


class TimerTest(unittest.TestCase):
    """The timer measures from the first error-screen frame to each end of the run, from the run's own files."""

    # A lit frame before the request, a black one, the error screen from T0 + 0.5, its last frame at T0 + 59.5.
    SHOTS = [(1, T0 - 2, "aaa"), (2, T0 - 1, None), (3, T0 + 0.5, "bbb"), (4, T0 + 30, "bbb"), (5, T0 + 59.5, "bbb")]
    RRQS = [(T0 - 1.5, r"\boot\bios.bcd"), (T0 + 0.2, r"\boot\fonts\wgl4_boot.ttf"), (T0, r"\boot\missing.sdi")]

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name) / "run"

    def tearDown(self):
        self.tmp.cleanup()

    @staticmethod
    def line(out, start):
        found = [x for x in out if x.startswith(start)]
        if len(found) != 1:
            raise AssertionError(f"{len(found)} lines start with {start!r}: {out}")
        return found[0]

    def judge_end(self, d):
        proof3 = next(x for x in experiment.judge(d)[0] if x.startswith("proof3 "))
        return re.search(r" end=(\S+) \((\S+)\)", proof3).groups()

    def test_a_run_that_the_vm_ended_with_a_guest_shutdown(self):
        d = timer_run(self.d, "vm-ended-early", self.SHOTS, self.RRQS,
                      qmp=[(T0 + 60.5, "SHUTDOWN", True, "guest-shutdown")],
                      stamps={"vm-ended-early": T0 + 60.75, "stop": T0 + 60.75, "quit-sent": T0 + 60.75,
                              "vm-exited": T0 + 60.8}, eof=T0 + 60.502)
        out = experiment.timer(d)
        self.assertEqual(out[1], "stop-rule=vm-ended-early")
        self.assertEqual(self.line(out, "request "), rf"request file=missing.sdi time={iso(T0)} logged=\boot\missing.sdi")
        self.assertEqual(self.line(out, "error_frame="),
                         f"error_frame=0003 time={iso(T0 + 0.5)} text_set=bbb taken={iso(T0 + 0.47)} to "
                         f"{iso(T0 + 0.51)} request_to_frame=0.500")
        self.assertEqual(self.line(out, "frame_before="), f"frame_before=0002 time={iso(T0 - 1)} text_set=f0 black")
        self.assertEqual(self.line(out, "error_earliest="),
                         f"error_earliest={iso(T0)} (the later of the request and the frame before)")
        self.assertTrue(self.line(out, "last_shot=").startswith(f"last_shot=0005 time={iso(T0 + 59.5)} "))
        self.assertTrue(self.line(out, "last_shot=").endswith(" from_error=59.000 from_earliest=59.500 from_request=59.500"))
        self.assertEqual(self.line(out, "qmp SHUTDOWN"),
                         f"qmp SHUTDOWN guest=true reason=guest-shutdown time={iso(T0 + 60.5)} "
                         "from_error=60.000 from_earliest=60.500 from_request=60.500")
        self.assertEqual(self.line(out, "qmp EOF"),
                         f"qmp EOF time={iso(T0 + 60.502)} from_error=60.002 from_earliest=60.502 from_request=60.502")
        self.assertIn("shutdown_events=1 reset_events=0", out)
        self.assertEqual(self.line(out, "stamp vm-ended-early"),
                         f"stamp vm-ended-early time={iso(T0 + 60.75)} from_error=60.250 from_earliest=60.750 "
                         "from_request=60.750")
        self.assertEqual(self.line(out, "run_end="),
                         f"run_end={iso(T0 + 60.5)} epoch={T0 + 60.5:.3f} source=qmp-shutdown "
                         "from_error=60.000 from_earliest=60.500 from_request=60.500")
        self.assertEqual(out[-1], "END=guest-shutdown")
        # The end is the one judge takes.
        self.assertEqual(self.judge_end(d), (f"{T0 + 60.5:.3f}", "qmp-shutdown"))

    def test_a_run_that_the_vm_ended_with_no_qmp_log(self):
        d = timer_run(self.d, "vm-ended-early", self.SHOTS, self.RRQS, stamps={"vm-ended-early": T0 + 60.75})
        out = experiment.timer(d)
        self.assertIn("qmp_log=missing", out)
        self.assertIn("qmp EOF none", out)
        self.assertIn("shutdown_events=0 reset_events=0", out)
        self.assertIn("stamp stop none", out)
        self.assertEqual(self.line(out, "run_end="),
                         f"run_end={iso(T0 + 60.75)} epoch={T0 + 60.75:.3f} source=vm-ended-early-stamp "
                         "from_error=60.250 from_earliest=60.750 from_request=60.750")
        self.assertEqual(out[-1], "END=other")
        self.assertEqual(self.judge_end(d), (f"{T0 + 60.75:.3f}", "vm-ended-early-stamp"))

    def test_a_run_that_the_script_stopped(self):
        d = timer_run(self.d, "error-quiet+185", self.SHOTS, self.RRQS,
                      qmp=[(T0 + 185.35, "SHUTDOWN", False, "host-qmp-quit")],
                      stamps={"stop": T0 + 185.25, "quit-sent": T0 + 185.3, "vm-exited": T0 + 185.4}, eof=T0 + 185.36)
        out = experiment.timer(d)
        self.assertEqual(out[1], "stop-rule=error-quiet+185")
        self.assertIn("stamp vm-ended-early none", out)
        self.assertEqual(self.line(out, "stamp quit-sent"),
                         f"stamp quit-sent time={iso(T0 + 185.3)} from_error=184.800 from_earliest=185.300 "
                         "from_request=185.300")
        self.assertEqual(self.line(out, "qmp SHUTDOWN"),
                         f"qmp SHUTDOWN guest=false reason=host-qmp-quit time={iso(T0 + 185.35)} "
                         "from_error=184.850 from_earliest=185.350 from_request=185.350")
        self.assertEqual(self.line(out, "run_end="),
                         f"run_end={iso(T0 + 185.25)} epoch={T0 + 185.25:.3f} source=stop-stamp "
                         "from_error=184.750 from_earliest=185.250 from_request=185.250")
        self.assertEqual(out[-1], "END=script-quit")
        # judge still gives no measure for a run that a stop rule ended.
        self.assertEqual(experiment.judge(d)[1], "none")

    def test_a_reset_event_is_listed_and_named(self):
        d = timer_run(self.d, "error-quiet+185", self.SHOTS, self.RRQS,
                      qmp=[(T0 + 30.25, "RESET", True, "guest-reset"),
                           (T0 + 185.35, "SHUTDOWN", False, "host-qmp-quit")],
                      stamps={"stop": T0 + 185.25})
        out = experiment.timer(d)
        reset = self.line(out, "qmp RESET")
        self.assertEqual(reset, f"qmp RESET guest=true reason=guest-reset time={iso(T0 + 30.25)} "
                                "from_error=29.750 from_earliest=30.250 from_request=30.250")
        self.assertLess(out.index(reset), out.index(self.line(out, "qmp SHUTDOWN")))
        self.assertIn("shutdown_events=1 reset_events=1", out)
        self.assertEqual(out[-1], "END=guest-reset")

    def test_the_first_frame_and_the_earliest_time(self):
        # A black frame after the request: the screen appeared after it, not after the request.
        shots = [(1, T0 - 2, "aaa"), (2, T0 + 0.25, None), (3, T0 + 0.75, "bbb"), (4, T0 + 10, "bbb")]
        d = timer_run(self.d, "error+180", shots, self.RRQS, stamps={"stop": T0 + 10.5})
        out = experiment.timer(d)
        self.assertTrue(self.line(out, "error_frame=").startswith(f"error_frame=0003 time={iso(T0 + 0.75)} "))
        self.assertTrue(self.line(out, "error_frame=").endswith(" request_to_frame=0.750"))
        self.assertEqual(self.line(out, "frame_before="), f"frame_before=0002 time={iso(T0 + 0.25)} text_set=f0 black")
        self.assertEqual(self.line(out, "error_earliest="),
                         f"error_earliest={iso(T0 + 0.25)} (the later of the request and the frame before)")
        self.assertTrue(self.line(out, "run_end=").endswith(" from_error=9.750 from_earliest=10.250 from_request=10.500"))
        # The first frame of the run is lit: it has no frame before, so the request is the earliest time.
        d = timer_run(Path(self.tmp.name) / "first", "error+180", [(1, T0 + 0.75, "bbb")], self.RRQS,
                      stamps={"stop": T0 + 10.5})
        out = experiment.timer(d)
        self.assertIn("frame_before=none", out)
        self.assertEqual(self.line(out, "error_earliest="),
                         f"error_earliest={iso(T0)} (the later of the request and the frame before)")

    def test_a_screen_that_was_up_before_the_request_gives_a_note(self):
        note = "NOTE the first lit frame at or after the request continues a screen that was up before it"
        # The screen before the request is still up in the first frame after it. The frame chosen stays.
        shots = [(1, T0 - 1, "aaa"), (2, T0 + 0.4, "aaa"), (3, T0 + 1.4, "bbb")]
        d = timer_run(self.d, "error+180", shots, self.RRQS, stamps={"stop": T0 + 10.5})
        out = experiment.timer(d)
        self.assertTrue(self.line(out, "error_frame=").startswith(f"error_frame=0002 time={iso(T0 + 0.4)} text_set=aaa "))
        self.assertEqual(out[out.index(self.line(out, "frame_before=")) + 1], note)
        # A lit frame before with another text set, or a black one, gives no note.
        for name, first in (("other", "ccc"), ("black", None)):
            d = timer_run(Path(self.tmp.name) / name, "error+180", [(1, T0 - 1, first)] + shots[1:], self.RRQS,
                          stamps={"stop": T0 + 10.5})
            self.assertNotIn(note, experiment.timer(d))

    def test_a_missing_part_gives_a_line_that_names_it(self):
        self.d.mkdir()
        (self.d / "times.txt").write_text("stop-rule=error+180 shots=0\n")
        out = experiment.timer(str(self.d))
        for line in ("request file=missing.sdi none: no prototype.log", "error_frame=none: no derived/frames.txt",
                     "frame_before=none", "error_earliest=none", "last_shot=none: no derived/frames.txt",
                     "qmp_log=missing", "qmp EOF none", "shutdown_events=0 reset_events=0", "stamp stop none",
                     "run_end=none: no stop stamp", "END=other"):
            self.assertIn(line, out)
        # No times.txt at all.
        empty = Path(self.tmp.name) / "empty"
        empty.mkdir()
        out = experiment.timer(str(empty))
        for line in ("stop-rule=missing", "run_end=none: no stop-rule in times.txt", "NOTE no times.txt"):
            self.assertIn(line, out)
        # A request, but every lit frame is before it. Deltas from the frame are none, from the request not.
        d = timer_run(Path(self.tmp.name) / "early", "error+180", [(1, T0 - 2, "aaa"), (2, T0 + 1, None)],
                      self.RRQS, stamps={"stop": T0 + 10.5})
        out = experiment.timer(d)
        self.assertIn("error_frame=none: no lit frame at or after the request", out)
        self.assertTrue(self.line(out, "run_end=").endswith(" from_error=none from_earliest=none from_request=10.500"))
        # No request for the file.
        d = timer_run(Path(self.tmp.name) / "norrq", "error+180", self.SHOTS, self.RRQS[:1])
        out = experiment.timer(d)
        self.assertIn("request file=missing.sdi none: no RRQ for missing.sdi in prototype.log", out)
        self.assertIn("error_frame=none: no request to measure from", out)
        # A QMP line that does not parse, and an empty frames.txt.
        d = timer_run(Path(self.tmp.name) / "badqmp", "error+180", self.SHOTS, self.RRQS, qmp=[])
        with open(Path(d) / "qmp-events.log", "a") as f:
            f.write('1.0 {"event": "SHUTDOWN", \n')
        (Path(d) / "derived" / "frames.txt").write_text("")
        out = experiment.timer(d)
        self.assertIn('NOTE unreadable QMP line 1.0 {"event": "SHUTDOWN", ', out)
        self.assertIn("error_frame=none: no frame rows in derived/frames.txt", out)

    def test_another_file_to_measure_from(self):
        d = timer_run(self.d, "error+180", self.SHOTS, self.RRQS, stamps={"stop": T0 + 10.5})
        for name in ("wgl4_boot.ttf", "WGL4_BOOT.TTF", r"\boot\fonts\wgl4_boot.ttf"):
            out = experiment.timer(d, name)
            self.assertEqual(self.line(out, "request "),
                             rf"request file=wgl4_boot.ttf time={iso(T0 + 0.2)} logged=\boot\fonts\wgl4_boot.ttf")
            self.assertTrue(self.line(out, "error_frame=").endswith(" request_to_frame=0.300"))

    def test_the_command(self):
        d = timer_run(self.d, "error+180", self.SHOTS, self.RRQS, stamps={"stop": T0 + 10.5})
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(experiment.main(["experiment.py", "timer", str(Path(self.tmp.name) / "none")]), 2)
        self.assertIn("is not a folder", err.getvalue())
        for args in ([d], [d, "wgl4_boot.ttf"]):
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(experiment.main(["experiment.py", "timer", *args]), 0)
            self.assertEqual(out.getvalue().splitlines(), experiment.timer(*args))

    @unittest.skipUnless(experiment.shutil.which("file"), "derive runs the file command")
    def test_derive_writes_the_timer_file(self):
        lab = Lab(self.tmp.name)
        c = lab.load(runs={"x-control": lab.run_section(vm="bios")})
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(experiment.build_root(c), 0)
        out = Path(c["out"])
        out.mkdir()
        (out / "capture.pcapng").write_bytes(b"not a capture")
        timer_run(out, "error-quiet+185", self.SHOTS, self.RRQS,
                  qmp=[(T0 + 185.35, "SHUTDOWN", False, "host-qmp-quit")], stamps={"stop": T0 + 185.25})
        # derive makes derived/ itself, and frames.py reads the screendumps.
        (out / "derived" / "frames.txt").unlink()
        (out / "derived").rmdir()
        for n, t, tid in self.SHOTS:
            p = out / "shots" / f"{n:04d}.png"
            p.write_bytes(png_bytes(screen({1, 2} if tid == "bbb" else {4} if tid else set())))
            os.utime(p, (t, t))
        with unittest.mock.patch.object(experiment, "tshark", return_value=(0, "")), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            # The mocked tshark reads no packet, so derive fails its capture checks.
            self.assertEqual(experiment.derive(c), 1)
        derived = out / "derived"
        self.assertEqual((derived / "timer.txt").read_text().splitlines(), experiment.timer(str(out)))
        self.assertIn("END=script-quit", (derived / "timer.txt").read_text().splitlines())
        self.assertRegex((derived / "early-end.txt").read_text(), r"(?m)^EARLY-END=none ")
        self.assertFalse((derived / "derive-ok").exists())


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
    """The idle and leftover checks match lab processes by name and argument vector, with their lab network."""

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
    PROTO = ["python3", "-B", "/x/tools/pxe-prototype/pxe_prototype.py"]
    QEMU = ["qemu-system-x86_64", "-accel", "kvm"]
    # (comm, argv, parent argv or None, kind, lab network)
    NETS = [
        ("qemu-system-x86", QEMU + ["-name", "deployarr-lab-uefi2023"], None, "a lab VM runs", 0),
        ("qemu-system-x86", QEMU + ["-name", "deployarr-lab1-bios"], None, "a lab VM runs", 1),
        ("qemu-system-x86", QEMU + ["-name", "deployarr-lab2-uefi"], None, "a lab VM runs", 2),
        # A QEMU that vm.sh did not name is a lab VM of no lab network, unless it uses a tap of one.
        ("qemu-system-x86", QEMU + ["-name", "deployarr-lab-x"], None, "a QEMU runs", None),
        ("qemu-system-x86", QEMU + ["-netdev", "tap,id=net0,ifname=tap1-uefi,script=no"], None, "a QEMU runs", 1),
        ("qemu-system-x86", QEMU + ["-netdev", "tap,id=net0,ifname=tap1-uefi2"], None, "a QEMU runs", 1),
        ("qemu-system-x86", QEMU + ["-netdev", "tap,id=net0,ifname=tap1-uefi4"], None, "a QEMU runs", None),
        ("dumpcap", ["dumpcap", "-i", "br-lab", "-w", "-"], None, "a dumpcap runs", 0),
        ("dumpcap", ["dumpcap", "-ibr-lab1", "-w", "-"], None, "a dumpcap runs", 1),
        ("dumpcap", ["dumpcap", "-q", "-i", "br-lab2", "-f", "udp"], None, "a dumpcap runs", 2),
        ("dumpcap", ["dumpcap", "-i", "eth0"], None, "a dumpcap runs", None),
        ("swtpm", ["swtpm", "socket", "--ctrl", "type=unixio,path=/tmp/deployarr-lab2-1000-uefi2023-swtpm.sock"],
         None, "a swtpm runs", 2),
        ("swtpm", ["swtpm", "socket", "--ctrl", "type=unixio,path=/tmp/deployarr-lab-1000-uefi-swtpm.sock"],
         None, "a swtpm runs", 0),
        ("python3", PROTO + ["--server-ip", "10.43.0.1", "--interface", "pxe0"], None, "a PXE prototype runs", 2),
        ("python3", PROTO + ["--server-ip=10.41.0.1"], None, "a PXE prototype runs", 0),
        ("python3", PROTO + ["--server-ip", "10.41.0.10"], None, "a PXE prototype runs", None),
        ("bash", ["bash", "tools/lab/check.sh", "uefi"], ["sudo", "env", "LAB_NET=2", "tools/lab/check.sh", "uefi"],
         "a lab check runs", 2),
        ("bash", ["bash", "tools/lab/check.sh"], ["sudo", "tools/lab/check.sh"], "a lab check runs", 0),
        ("bash", ["bash", "tools/lab/check.sh"], None, "a lab check runs", 0),
    ]

    def proc(self, root, entries):
        """A fake /proc: entries of (comm, argv) or (comm, argv, parent PID), from PID 100 on."""
        for pid, entry in enumerate(entries, start=100):
            comm, argv, ppid = (*entry, 1) if len(entry) == 2 else entry
            d = Path(root) / str(pid)
            d.mkdir()
            (d / "cmdline").write_bytes(b"".join(a.encode() + b"\0" for a in argv))
            (d / "comm").write_text(comm + "\n")
            (d / "status").write_text(f"Name:\t{comm}\nState:\tS (sleeping)\nPPid:\t{ppid}\n")
        (Path(root) / "self").mkdir()

    def procs(self, root, **kw):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = experiment.procs(root, **kw)
        return rc, out.getvalue().splitlines()

    def test_each_lab_process_is_found(self):
        for comm, (argv, kind) in self.LAB.items():
            with self.subTest(comm=comm):
                self.assertEqual(experiment.process_kind(argv, comm)[0], kind)

    def test_each_lab_process_has_its_lab_network(self):
        for comm, argv, parent, kind, net in self.NETS:
            with self.subTest(argv=argv, parent=parent):
                self.assertEqual(experiment.process_kind(argv, comm, parent), (kind, net))

    def test_a_command_line_that_names_a_lab_program_is_not_busy(self):
        for comm, argv in self.NOT_LAB.items():
            with self.subTest(comm=comm):
                self.assertEqual(experiment.process_kind(argv, comm), (None, None))

    def test_procs_on_a_proc_tree(self):
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, list(self.NOT_LAB.items()))
            self.assertEqual(self.procs(root, own=0), (0, []))
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, list(self.NOT_LAB.items()) + [("dumpcap", self.LAB["dumpcap"][0])])
            self.assertEqual(self.procs(root, own=0),
                             (1, ["107 net=0 dumpcap -i br-lab -w -", "BUSY a dumpcap runs in lab network 0"]))

    def test_only_the_own_lab_networks_processes_are_busy(self):
        entries = [("dumpcap", ["dumpcap", "-i", "br-lab", "-w", "-"]),
                   ("dumpcap", ["dumpcap", "-i", "br-lab1", "-w", "-"]),
                   ("qemu-system-x86", ["qemu-system-x86_64", "-name", "other"]),
                   ("sudo", ["sudo", "env", "LAB_NET=1", "tools/lab/check.sh"]),
                   ("bash", ["bash", "tools/lab/check.sh"], 103)]
        lines = ["100 net=0 dumpcap -i br-lab -w -", "101 net=1 dumpcap -i br-lab1 -w -",
                 "102 net=none qemu-system-x86_64 -name other", "104 net=1 bash tools/lab/check.sh"]
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, entries)
            self.assertEqual(self.procs(root, own=0), (1, lines + [
                "BUSY a dumpcap runs in lab network 0", "OTHER a dumpcap runs in lab network 1",
                "OTHER a QEMU runs in no lab network", "OTHER a lab check runs in lab network 1"]))
            with unittest.mock.patch.dict(os.environ, {"LAB_NET": "1"}):
                self.assertEqual(self.procs(root), (1, lines + [
                    "BUSY a dumpcap runs in lab network 1", "BUSY a lab check runs in lab network 1",
                    "OTHER a dumpcap runs in lab network 0", "OTHER a QEMU runs in no lab network"]))
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, [entries[1], entries[2], entries[3], ("bash", ["bash", "tools/lab/check.sh"], 102)])
            rc, out = self.procs(root, own=0)
            self.assertEqual(rc, 0, out)
            self.assertFalse([x for x in out if x.startswith("BUSY ")], out)

    def test_a_subshell_of_a_lab_check_has_its_checks_lab_network(self):
        # check.sh forks subshells for $(...) and pipelines. Each has check.sh's
        # argv, and its parent is check.sh or another such subshell.
        check = ["bash", "tools/lab/check.sh", "uefi2023"]
        entries = [("sudo", ["sudo", "env", "LAB_NET=1", "tools/lab/check.sh", "uefi2023"]),
                   ("bash", check, 100), ("bash", check, 101), ("bash", check, 102)]
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, entries)
            self.assertEqual(self.procs(root, own=0), (0, [
                "101 net=1 bash tools/lab/check.sh uefi2023", "102 net=1 bash tools/lab/check.sh uefi2023",
                "103 net=1 bash tools/lab/check.sh uefi2023", "OTHER a lab check runs in lab network 1"]))
            self.assertEqual(self.procs(root, own=1)[0], 1)
        # A loop of parents, which /proc never shows, ends the walk on the default lab network.
        with tempfile.TemporaryDirectory() as root:
            self.proc(root, [("bash", check, 101), ("bash", check, 100)])
            self.assertEqual(self.procs(root, own=1), (0, [
                "100 net=0 bash tools/lab/check.sh uefi2023", "101 net=0 bash tools/lab/check.sh uefi2023",
                "OTHER a lab check runs in lab network 0"]))


# What network.sh status printed on the lab host for a lab network that is
# ready, copied from the lab runs of the isolated lab networks. The tap-uefi2
# and tap1-uefi2 lines come from the lab run of #720, which added the VM, and
# the uefi3 and bios2 lines from the lab run of #981, which added those two.
STATUS_NET0 = """\
br-lab           UP             10.41.0.1/24 fe80::64c4:eff:fe81:828d/64
tap-uefi2        DOWN           aa:f5:47:c2:b2:ff <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap-uefi3        DOWN           0a:32:b9:c3:5e:e1 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap-uefi         DOWN           ce:77:03:b1:23:92 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap-bios2        DOWN           e6:b6:92:f9:10:f8 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap-uefi2023     DOWN           0a:2c:b6:18:11:fe <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap-bios         DOWN           72:35:3f:22:e9:d9 <NO-CARRIER,BROADCAST,MULTICAST,UP>
veth-lab-dhcp@if2 UP             02:e8:44:cd:27:3b <BROADCAST,MULTICAST,UP,LOWER_UP>
dnsmasq is running in namespace deployarr-lab-dhcp at 10.41.0.2, pid 8189, log /run/deployarr-lab/dnsmasq.log, leases /run/deployarr-lab/dnsmasq.leases
dnsmasq options: option:router,10.41.0.1
State  Recv-Q Send-Q Local Address:Port Peer Address:PortProcess
UNCONN 0      0      0.0.0.0%dhcp0:67        0.0.0.0:*    users:(("dnsmasq",pid=8189,fd=4))
The uplink is off. net.ipv4.ip_forward = 0.
The host forwards no IPv4 packet between br-lab and another interface. The rules:
table ip deployarr_lab_isolate {
\tchain forward {
\t\ttype filter hook forward priority filter; policy accept;
\t\tiifname "br-lab" oifname "br-lab" accept
\t\tiifname "br-lab" counter drop
\t\toifname "br-lab" counter drop
\t}
}
"""
STATUS_NET1 = """\
br-lab1          UP             d2:25:ec:d7:45:81 <BROADCAST,MULTICAST,UP,LOWER_UP>
net.ipv6.conf.br-lab1.disable_ipv6 = 1
tap1-uefi2       DOWN           ee:06:58:7d:55:33 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap1-uefi3       DOWN           ca:da:4c:1f:35:41 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap1-uefi        DOWN           c6:13:13:e3:e0:7f <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap1-bios2       DOWN           42:b6:cf:6b:9e:51 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap1-uefi2023    DOWN           de:65:d2:eb:bd:56 <NO-CARRIER,BROADCAST,MULTICAST,UP>
tap1-bios        DOWN           52:0f:15:41:02:2c <NO-CARRIER,BROADCAST,MULTICAST,UP>
veth-lab1-pxe@if2 UP             ae:6d:aa:81:d8:7c <BROADCAST,MULTICAST,UP,LOWER_UP>
veth-lab1-dhcp@if2 UP             9a:c8:22:e6:46:d2 <BROADCAST,MULTICAST,UP,LOWER_UP>
The PXE prototype of lab network 1 runs in namespace deployarr-lab1:
pxe0@if57        UP             10.42.0.1/24 fe80::185f:aff:fe6e:92b6/64
dnsmasq is running in namespace deployarr-lab1-dhcp at 10.42.0.2, pid 14774, log /run/deployarr-lab1/dnsmasq.log, leases /run/deployarr-lab1/dnsmasq.leases
dnsmasq options: option:router,10.42.0.1
State  Recv-Q Send-Q Local Address:Port Peer Address:PortProcess
UNCONN 0      0      0.0.0.0%dhcp0:67        0.0.0.0:*    users:(("dnsmasq",pid=14774,fd=4))
The host takes no part in br-lab1. The rules:
table netdev deployarr_lab1_isolate {
\tchain ingress {
\t\ttype filter hook ingress device "br-lab1" priority filter; policy drop;
\t\tcounter drop
\t}

\tchain egress {
\t\ttype filter hook egress device "br-lab1" priority filter; policy drop;
\t\tcounter drop
\t}
}
"""


class StatusCheckTest(unittest.TestCase):
    """status_check reads network.sh status of one lab network and names what is not ready."""

    @classmethod
    def setUpClass(cls):
        cls.net0 = experiment.lab_info(env={"LAB_NET": ""})
        cls.net1 = experiment.lab_info(env={"LAB_NET": "1"})

    def changed(self, text, old, new):
        self.assertIn(old, text)
        return text.replace(old, new)

    def test_a_ready_lab_network_gives_no_reason(self):
        self.assertEqual(experiment.status_check(STATUS_NET0, self.net0), [])
        self.assertEqual(experiment.status_check(STATUS_NET1, self.net1), [])
        # ip -br ends each line with a space, which the texts above leave out.
        for text, info in ((STATUS_NET0, self.net0), (STATUS_NET1, self.net1)):
            spaced = re.sub(r"(?m)^(\S+\s+(UP|DOWN)\s.*)$", r"\1 ", text)
            self.assertNotEqual(spaced, text)
            self.assertEqual(experiment.status_check(spaced, info), [])

    def test_one_lab_networks_status_does_not_pass_for_another(self):
        self.assertIn("br-lab1 is not UP", experiment.status_check(STATUS_NET0, self.net1))
        self.assertIn("br-lab is not UP with 10.41.0.1/24", experiment.status_check(STATUS_NET1, self.net0))

    def test_the_default_lab_network(self):
        cases = [
            ("The uplink is off. net.ipv4.ip_forward = 0.\n",
             "The uplink is on. net.ipv4.ip_forward = 1. Its rules:\n",
             "no line starts with 'The uplink is off'"),
            ("The host forwards no IPv4 packet between br-lab and another interface. The rules:\n", "",
             "no isolation table line: the host may forward IPv4 from br-lab"),
            ("tap-uefi2023     DOWN           0a:2c:b6:18:11:fe <NO-CARRIER,BROADCAST,MULTICAST,UP>",
             "tap-uefi2023     UP             0a:2c:b6:18:11:fe <BROADCAST,MULTICAST,UP,LOWER_UP>",
             "tap-uefi2023 of uefi2023 is missing or has a carrier"),
            ("tap-uefi2        DOWN           aa:f5:47:c2:b2:ff <NO-CARRIER,BROADCAST,MULTICAST,UP>\n",
             "tap-uefi2 is missing\n", "tap-uefi2 of uefi2 is missing or has a carrier"),
            ("tap-bios2        DOWN           e6:b6:92:f9:10:f8 <NO-CARRIER,BROADCAST,MULTICAST,UP>\n",
             "tap-bios2 is missing\n", "tap-bios2 of bios2 is missing or has a carrier"),
            ("dnsmasq is running in namespace deployarr-lab-dhcp at 10.41.0.2,", "dnsmasq is not running\nx",
             "dnsmasq is not running in deployarr-lab-dhcp at 10.41.0.2"),
            ("dnsmasq is running in namespace deployarr-lab-dhcp at 10.41.0.2,",
             "dnsmasq is running in the lab host's network stack on br-lab at 10.41.0.1,",
             "dnsmasq runs in the lab host's network stack, the LAB_HOST_DHCP=1 mode. "
             "Run sudo tools/lab/network.sh up without LAB_HOST_DHCP"),
            ("veth-lab-dhcp@if2 UP             02:e8:44:cd:27:3b <BROADCAST,MULTICAST,UP,LOWER_UP>",
             "veth-lab-dhcp is missing", "status says: veth-lab-dhcp is missing"),
            ("10.41.0.1/24 fe80", "10.41.0.10/24 fe80", "br-lab is not UP with 10.41.0.1/24"),
        ]
        for old, new, reason in cases:
            with self.subTest(reason=reason):
                self.assertIn(reason, experiment.status_check(self.changed(STATUS_NET0, old, new), self.net0))

    def test_lab_network_1(self):
        cases = [
            ("The PXE prototype of lab network 1 runs in namespace deployarr-lab1:\n"
             "pxe0@if57        UP             10.42.0.1/24 fe80::185f:aff:fe6e:92b6/64\n",
             "Namespace deployarr-lab1 is missing\n", "status says: Namespace deployarr-lab1 is missing"),
            ("10.42.0.1/24 fe80", "fe80", "pxe0 in deployarr-lab1 is not UP with 10.42.0.1/24"),
            ("The host takes no part in br-lab1. The rules:",
             "Found no table netdev deployarr_lab1_isolate, so the host's network stack can send and receive on br-lab1.",
             "no isolation table line: the host may take part in br-lab1"),
            ("tap1-bios        DOWN           52:0f:15:41:02:2c <NO-CARRIER,BROADCAST,MULTICAST,UP>\n",
             "tap1-bios is missing\n", "tap1-bios of bios is missing or has a carrier"),
        ]
        for old, new, reason in cases:
            with self.subTest(reason=reason):
                self.assertIn(reason, experiment.status_check(self.changed(STATUS_NET1, old, new), self.net1))

    def test_a_hold_by_another_lab_network_is_a_reason(self):
        held = "The lab host is held for a timing run by lab network {}.\n"
        self.assertEqual(experiment.status_check(STATUS_NET1 + held.format(2), self.net1),
                         ["the lab host is held for a timing run by lab network 2"])
        self.assertEqual(experiment.status_check(STATUS_NET1 + held.format(1), self.net1), [])


class ShellIdleTest(unittest.TestCase):
    """experiment.sh idle checks its own lab network, with fake sudo, ip, and ss first on PATH.

    The process list, the hold, the room, and /dev/kvm come from the machine
    that runs the test, so the test reads only the lines it controls."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        self.bin, self.calls, self.status = d / "bin", d / "calls.txt", d / "status.txt"
        self.bin.mkdir()
        fakes = {
            # ip -br link show <bridge> fails unless the bridge is in FAKE_BRIDGES.
            "ip": 'echo "ip $*" >> "$CALLS"\ncase " $FAKE_BRIDGES " in *" $4 "*) echo "$4 UP";; '
                  '*) echo "Device \\"$4\\" does not exist." >&2; exit 1;; esac\n',
            "ss": 'echo "ss $*" >> "$CALLS"\necho "State Recv-Q Send-Q Local Address:Port"\n',
            # sudo -n env LAB_NET=<n> .../network.sh status prints FAKE_STATUS, and
            # sudo -n [ip netns exec <ns>] ss prints ss's header.
            "sudo": 'echo "sudo $*" >> "$CALLS"\ncase "$*" in *network.sh\\ status) cat "$FAKE_STATUS";; '
                    '*" ss "*) echo "State Recv-Q Send-Q Local Address:Port";; *) exit 1;; esac\n',
        }
        for tool, body in fakes.items():
            (self.bin / tool).write_text("#!/bin/sh\n" + body)
            (self.bin / tool).chmod(0o755)

    def tearDown(self):
        self.tmp.cleanup()

    def idle(self, net, bridges, status=""):
        self.status.write_text(status)
        self.calls.write_text("")
        env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}", LAB_NET=net, CALLS=str(self.calls),
                   FAKE_BRIDGES=bridges, FAKE_STATUS=str(self.status))
        r = subprocess.run(["bash", str(HERE / "experiment.sh"), "idle"], capture_output=True, text=True, env=env)
        return r, [x[len("BUSY: "):] for x in r.stdout.splitlines() if x.startswith("BUSY: ")], self.calls.read_text()

    def test_a_lab_network_that_is_down_is_named_and_status_is_not_asked(self):
        r, busy, calls = self.idle("1", "")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("lab network 1 is down: no br-lab1. Start it with sudo env LAB_NET=1 tools/lab/network.sh up.",
                      busy)
        self.assertNotIn("network.sh status", calls)
        self.assertNotIn("ss -ulpn", calls)
        r, busy, calls = self.idle("", "br-lab1")
        self.assertIn("lab network 0 is down: no br-lab. Start it with sudo tools/lab/network.sh up.", busy)
        self.assertNotIn("network.sh status", calls)

    def test_lab_network_1_is_checked_in_its_namespace_and_with_its_status(self):
        r, busy, calls = self.idle("1", "br-lab br-lab1", STATUS_NET1)
        self.assertIn("sudo -n ip netns exec deployarr-lab1 ss -ulpn sport = :67 or sport = :69 or sport = :4011",
                      calls)
        self.assertRegex(calls, r"sudo -n env LAB_NET=1 \S+/tools/lab/network\.sh status")
        self.assertIn("status_rc=0", r.stdout)
        self.assertEqual([x for x in busy if re.search(r"br-lab|pxe0|dnsmasq|tap|status|socket|ss ", x)], [])
        r, busy, _ = self.idle("1", "br-lab1", STATUS_NET1.replace("The host takes no part in br-lab1.", "x"))
        self.assertIn("no isolation table line: the host may take part in br-lab1", busy)

    def test_the_default_lab_network_is_checked_in_the_host_stack(self):
        r, busy, calls = self.idle("", "br-lab", STATUS_NET0)
        self.assertIn("sudo -n ss -ulpn sport = :67 or sport = :69 or sport = :4011", calls)
        self.assertRegex(calls, r"sudo -n env LAB_NET=0 \S+/tools/lab/network\.sh status")
        self.assertEqual([x for x in busy if re.search(r"br-lab|dnsmasq|tap|uplink|status|socket|ss ", x)], [])
        r, busy, _ = self.idle("", "br-lab", STATUS_NET0.replace("The uplink is off.", "The uplink is on."))
        self.assertIn("no line starts with 'The uplink is off'", busy)

    def test_the_hold_and_room_checks_run_with_lib_sh(self):
        # They call lib.sh's functions. A call that no longer fits their
        # arguments shows as shell error text in the check's own section.
        r, _, _ = self.idle("", "")
        lines = r.stdout.splitlines()
        hold = lines[lines.index("## lab_check_hold") + 1]
        self.assertRegex(hold, r"^(not held|The lab host is held for a timing run by lab network [1-8]\.|Cannot read )")
        room = lines[lines.index("## lab_host_room") + 1]
        self.assertRegex(room, r"^(room for one more lab VM|Not starting a VM for a run in lab network 0: )")
        self.assertNotRegex(r.stdout + r.stderr, r"unbound variable|syntax error|command not found|: line [0-9]+: ")


class DiscoversTest(unittest.TestCase):
    """capture_discovers= counts the VM's DISCOVERs per xid. A fake tshark prints the fields."""

    MAC = "52:54:00:43:00:21"
    OTHER = "52:54:00:43:00:22"

    def check(self, frames, tshark_rc=0):
        """Run experiment.sh's check_discovers. Return (exit, times.txt, faults)."""
        code = (HERE / "experiment.sh").read_text()
        body = re.search(r"^check_discovers\(\) \{\n.*?^\}\n", code, re.M | re.S).group(0)
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "fields.txt").write_text("".join(f"{mac}\t{xid}\n" for mac, xid in frames))
            (d / "capture.pcapng").write_bytes(b"")
            script = f"""set -uo pipefail
                py() {{ python3 -I "{HERE}/experiment.py" "$@"; }}
                fault() {{ echo "$*" >>"$out/fault.txt"; }}
                tshark() {{ echo "$*" >"$out/args.txt"; cat "$out/fields.txt"; return {tshark_rc}; }}
                out=$1 capture=$1/capture.pcapng times=$1/times.txt mac=$2 rc=0
                {body}
                check_discovers
                exit "$rc" """
            r = subprocess.run(["bash", "-c", script, "x", tmp, self.MAC], capture_output=True, text=True)
            self.assertEqual(r.stderr, "")
            self.assertIn("-T fields -e eth.src -e dhcp.id", (d / "args.txt").read_text())
            fault = d / "fault.txt"
            return r.returncode, (d / "times.txt").read_text(), fault.read_text() if fault.exists() else ""

    def test_a_resend_with_the_same_xid_counts_once(self):
        self.assertEqual(self.check([(self.MAC, "0x5fe50630")] * 2), (0, "capture_discovers=1 tshark_rc=0\n", ""))

    def test_two_xids_count_apart(self):
        self.assertEqual(self.check([(self.MAC, "0x5fe50630"), (self.MAC, "0x5fe50631")]),
                         (0, "capture_discovers=2 tshark_rc=0\n", ""))

    def test_another_mac_address_does_not_count(self):
        self.assertEqual(self.check([(self.OTHER, "0x00000001"), (self.MAC, "0x5fe50630")]),
                         (0, "capture_discovers=1 tshark_rc=0\n", ""))

    def test_no_discover_from_the_vm_faults_the_run(self):
        for frames_ in ([], [(self.OTHER, "0x00000001")]):
            rc, times, fault = self.check(frames_)
            self.assertEqual((rc, times), (3, "capture_discovers=0 tshark_rc=0\n"))
            self.assertIn(f"the capture holds no DISCOVER from {self.MAC}", fault)

    def test_a_failing_tshark_faults_the_run(self):
        rc, times, fault = self.check([(self.MAC, "0x5fe50630")], tshark_rc=2)
        self.assertEqual((rc, times), (3, "capture_discovers=1 tshark_rc=2\n"))
        self.assertIn("tshark exited 2", fault)


class OursSwtpmTest(unittest.TestCase):
    """ours swtpm tells this run's swtpm from others. A shell named swtpm stands in for it."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.top = Path(tmp.name)

    def start(self, state_dir, name="swtpm"):
        """Start a process called name with swtpm's arguments. It runs until stop()."""
        exe = self.top / name
        if not exe.exists():
            exe.symlink_to("/bin/bash")
        p = subprocess.Popen([exe, "-c", "echo ready; read -r _", name, "socket", "--tpm2",
                              "--tpmstate", f"dir={state_dir}", "--terminate"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop, p)
        # Its name and arguments are in /proc once it prints.
        self.assertEqual(p.stdout.readline(), "ready\n")
        return p

    def stop(self, p):
        p.stdin.close()
        p.wait()
        p.stdout.close()

    def ours(self, pid, vmdir, stubs=""):
        """Run experiment.sh's ours swtpm. Return its result."""
        code = (HERE / "experiment.sh").read_text()
        body = "".join(re.search(rf"^{name}\(\) \{{.*?\}}\n(?=\S)", code, re.M | re.S).group(0)
                       for name in ("alive", "ours"))
        script = f"""set -uo pipefail
            vmdir=$2
            {body}
            {stubs}
            ours swtpm "$1" '' && echo yes || echo no"""
        r = subprocess.run(["bash", "-c", script, "x", str(pid), str(vmdir)], capture_output=True, text=True)
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        self.assertIn(r.stdout, ("yes\n", "no\n"))
        return r.stdout == "yes\n"

    def test_the_runs_own_swtpm_is_ours(self):
        p = self.start("/lab/uefi/tpm")
        self.assertTrue(self.ours(p.pid, "/lab/uefi"))

    def test_an_swtpm_with_another_folder_is_not_ours(self):
        p = self.start("/lab/uefi2/tpm")
        self.assertFalse(self.ours(p.pid, "/lab/uefi"))

    def test_the_folder_is_text_and_not_a_pattern(self):
        p = self.start("/lab/uefi/tpm")
        for vmdir in ("/lab/*", "/lab/uef?", "/lab/uef[i]", "/lab/uef."):
            with self.subTest(vmdir=vmdir):
                self.assertFalse(self.ours(p.pid, vmdir))
        p = self.start("/lab/[a]*/tpm")
        self.assertTrue(self.ours(p.pid, "/lab/[a]*"))

    def test_another_program_with_the_folder_is_not_ours(self):
        p = self.start("/lab/uefi/tpm", name="other")
        self.assertFalse(self.ours(p.pid, "/lab/uefi"))

    def test_a_pid_that_is_gone_is_not_ours(self):
        p = self.start("/lab/uefi/tpm")
        self.stop(p)
        self.assertFalse(self.ours(p.pid, "/lab/uefi"))

    def test_an_swtpm_that_ends_during_the_check_is_not_ours(self):
        p = self.start("/lab/uefi/tpm")
        self.stop(p)
        # The process was there for the first two reads, and not for its command line.
        self.assertFalse(self.ours(p.pid, "/lab/uefi", stubs="alive() { true; }; cat() { echo swtpm; }"))


class DeriveNetTest(unittest.TestCase):
    """derive takes the lab network, the MAC, and the VM folder from the run's own record."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.lab = Lab(self.tmp.name)
        self.c = self.lab.load()
        os.makedirs(self.c["out"])
        self.env_txt = Path(self.c["out"]) / "env.txt"

    def tearDown(self):
        self.tmp.cleanup()

    def record(self, net=1, vmdir=None):
        vmdir = vmdir or f"{self.c['out']}/lab{net}/uefi2023"
        self.env_txt.write_text(
            "ticket=9001 run=x-control vm=uefi2023 fw=uefi chain=single name=test-page\n"
            f"config={self.c['config']} sha256={'0' * 64}\n"
            f"lab_net={net} bridge=br-lab{net} server_ip=10.4{net + 1}.0.1 pxe_netns=deployarr-lab{net} "
            f"pxe_if=pxe0 vm_prefix=deployarr-lab{net} vmdir={vmdir}\n"
            "root=x\n")

    def test_the_recorded_lab_network_gives_its_mac_and_vm_folder(self):
        self.record(1)
        self.assertEqual(experiment.run_lab_net(self.c, {}),
                         {"net": 1, "mac": "52:54:00:42:00:12", "vmdir": f"{self.c['out']}/lab1/uefi2023"})
        self.assertEqual(experiment.run_lab_net(self.c, {"LAB_NET": "1"})["net"], 1)

    def test_a_run_with_no_record_ran_on_the_default_lab_network(self):
        self.assertEqual(experiment.run_lab_net(self.c, {}),
                         {"net": 0, "mac": "52:54:00:41:00:12", "vmdir": f"{self.c['out']}/uefi2023"})
        self.env_txt.write_text("ticket=9001 run=x-control\n")
        self.assertEqual(experiment.run_lab_net(self.c, {"LAB_NET": "0"})["net"], 0)

    def test_another_lab_net_is_refused(self):
        self.record(1)
        with self.assertRaisesRegex(experiment.Refused, r"ran on lab network 1, not LAB_NET=0\. Unset LAB_NET\."):
            experiment.run_lab_net(self.c, {"LAB_NET": "0"})

    def test_a_recorded_vm_folder_that_differs_is_refused(self):
        self.record(1, vmdir="/elsewhere/uefi2023")
        with self.assertRaisesRegex(experiment.Refused, r"recorded the VM folder /elsewhere/uefi2023"):
            experiment.run_lab_net(self.c, {})


class CopyLockTest(unittest.TestCase):
    """copy takes the run folder's lock, as run and derive do."""

    def test_copy_is_refused_while_the_lock_is_held(self):
        with tempfile.TemporaryDirectory() as tmp:
            c = Lab(tmp).load()
            held = experiment.lock(c)
            with self.assertRaisesRegex(experiment.Refused, r"holds .*/runs/9001/\.run\.lock"):
                experiment.copy_run(c)
            held.close()
            # Without the lock, copy gets past it to its own first check, and lets it go again.
            with self.assertRaisesRegex(experiment.Refused, r"derive-ok\. Derive the run first\."):
                experiment.copy_run(c)
            experiment.lock(c).close()


class NoPastTicketTest(unittest.TestCase):
    def test_the_harness_names_no_ticket_run_folder_or_worktree(self):
        pattern = re.compile(r"#[0-9]{2,}|runs/[0-9]|deployarr-wt/|worktrees/|lab-[0-9]+-")
        for name in ("experiment.sh", "experiment.py", "frames.py"):
            with self.subTest(name=name):
                self.assertEqual(pattern.findall((HERE / name).read_text()), [])


if __name__ == "__main__":
    unittest.main()

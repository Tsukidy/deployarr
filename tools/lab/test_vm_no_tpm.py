"""Tests for vm.sh's TPM variable, LAB_NO_TPM.

They run bash, and run vm.sh with the stub programs of test_vm.py in place of
QEMU, swtpm, qemu-img, flock, and pgrep, and a stub id. So they need no root,
no KVM, and no lab, and they take no lab lock.
"""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

# A module import, so unittest does not run test_vm's classes twice.
import test_vm

BAD = "LAB_NO_TPM must be 1 or empty, not '{}'."
ON = "LAB_NO_TPM=1, so {} runs without a TPM."
UEFI = ("uefi", "uefi2023", "uefi2", "uefi3")
# test_vm's stubs, with an id that names no real user, and a swtpm that keeps
# its arguments and creates the socket of its --ctrl path. vm.sh puts the uid
# in the path of the swtpm socket that it removes, so it removes no socket of a
# running VM. It finds the stub's socket at once, so it does not wait for it.
STUBS = {
    **test_vm.STUBS,
    "id": 'echo "$STUB_UID"\n',
    "swtpm": test_vm.STUBS["swtpm"] + """printf '%s\\n' "$@" >"$STUB_OUT/swtpm.args"
for arg; do
    case $arg in
        type=unixio,path=*)
            python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "${arg#*path=}" ;;
    esac
done
""",
}


def check(value):
    return subprocess.run(
        ["bash", "-c", f'source "{test_vm.HERE}/lab.conf"; source "{test_vm.HERE}/lib.sh"; lab_no_tpm_check "$1"', "x", value],
        capture_output=True, text=True, check=False,
        env={**{k: v for k, v in os.environ.items() if k != "LAB_NET"}, "HOME": "/nonexistent"},
    )


def run_vm(vm, no_tpm, prepare=True):
    """Runs vm.sh <vm> with the stubs. Returns the result, QEMU's arguments
    (None when the stub QEMU did not run), and the names of the stubs that ran.
    no_tpm None leaves LAB_NO_TPM unset. The result's uid is the one that the
    stub id printed, new for each run, and its swtpm_args are the stub swtpm's
    arguments, None when it did not run."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        stubs, out, lab = tmp / "stubs", tmp / "out", tmp / "lab"
        uid = f"stub_{tmp.name}"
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
        env = {k: v for k, v in os.environ.items() if k not in test_vm.CLEARED}
        env.update({
            "HOME": str(tmp),
            "LAB_DIR": str(lab),
            "LAB_ALLOW_TCG": "1",
            "LAB_MEM_MIB": "512",
            "LAB_CORES": "1",
            "STUB_OUT": str(out),
            "STUB_UID": uid,
            "PATH": f"{stubs}:{os.environ.get('PATH', '/usr/bin:/bin')}",
        })
        if no_tpm is not None:
            env["LAB_NO_TPM"] = no_tpm
        try:
            result = subprocess.run(
                ["bash", str(test_vm.HERE / "vm.sh"), vm],
                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, env=env, check=False,
            )
        finally:
            # Only this run's socket has this uid in its name.
            for sock in Path("/tmp").glob(f"*-{uid}-*-swtpm.sock"):
                sock.unlink()
        args_file = out / "qemu.args"
        args = args_file.read_text().splitlines() if args_file.exists() else None
        ran = {p.name.removesuffix(".ran") for p in out.glob("*.ran")}
        result.lab_exists = lab.exists()
        result.uid = uid
        swtpm_file = out / "swtpm.args"
        result.swtpm_args = swtpm_file.read_text().splitlines() if swtpm_file.exists() else None
        return result, args, ran


def no_tpm_lines(stderr):
    return [line for line in stderr.splitlines() if line.startswith("LAB_NO_TPM")]


def tpm_args(args):
    return [arg for arg in args if "tpm" in arg.lower()]


class CheckTest(unittest.TestCase):
    def test_empty_and_one_pass(self):
        for value in ("", "1"):
            with self.subTest(value=value):
                result = check(value)
                self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))

    def test_a_bad_value_stops(self):
        for value in ("0", "2", "yes", "true", "no", "on", "01", " 1", "1 ", "-1", "11"):
            with self.subTest(value=value):
                result = check(value)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertEqual(result.stderr.splitlines(), [BAD.format(value)])


@unittest.skipIf(test_vm.HELD, "another lab network holds the host for a timing run")
class VmNoTpmTest(unittest.TestCase):
    def test_a_bad_value_starts_nothing(self):
        for vm in test_vm.VMS:
            for value in ("0", "yes", "true"):
                with self.subTest(vm=vm, value=value):
                    result, args, ran = run_vm(vm, value, prepare=False)
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stderr.splitlines(), [BAD.format(value)])
                    self.assertEqual(result.stdout, "")
                    self.assertIsNone(args)
                    self.assertEqual(ran, set())
                    self.assertFalse(result.lab_exists)

    def test_one_drops_the_tpm(self):
        for vm in UEFI:
            with self.subTest(vm=vm):
                result, args, ran = run_vm(vm, "1")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIsNotNone(args)
                self.assertNotIn("swtpm", ran)
                self.assertEqual(tpm_args(args), [])
                self.assertEqual(no_tpm_lines(result.stderr), [ON.format(vm)])

    def test_unset_or_empty_gives_a_uefi_vm_its_tpm(self):
        for vm in UEFI:
            for value in (None, ""):
                with self.subTest(vm=vm, value=value):
                    result, args, ran = run_vm(vm, value)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIsNotNone(args)
                    self.assertEqual(no_tpm_lines(result.stderr), [])
                    self.assertIn("swtpm", ran)
                    self.assertIn("--tpm2", result.swtpm_args)
                    ctrl = result.swtpm_args[result.swtpm_args.index("--ctrl") + 1]
                    # The path of the stub uid, not of the real user.
                    sock = f"/tmp/deployarr-lab-{result.uid}-{vm}-swtpm.sock"
                    self.assertEqual(ctrl, f"type=unixio,path={sock}")
                    options = list(zip(args, args[1:]))
                    self.assertIn(("-chardev", f"socket,id=chrtpm,path={sock}"), options)
                    self.assertIn(("-tpmdev", "emulator,id=tpm0,chardev=chrtpm"), options)
                    self.assertIn(("-device", "tpm-crb,tpmdev=tpm0"), options)

    def test_one_changes_nothing_for_bios(self):
        for vm in test_vm.BIOS_VMS:
            with self.subTest(vm=vm):
                result, args, _ = run_vm(vm, "1")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIsNotNone(args)
                self.assertEqual(tpm_args(args), [])
                self.assertEqual(no_tpm_lines(result.stderr), [])

    def test_unset_or_empty_passes_for_bios(self):
        for vm in test_vm.BIOS_VMS:
            for value in (None, ""):
                with self.subTest(vm=vm, value=value):
                    result, args, _ = run_vm(vm, value)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIsNotNone(args)
                    self.assertEqual(no_tpm_lines(result.stderr), [])


if __name__ == "__main__":
    unittest.main()

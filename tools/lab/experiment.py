"""The parts of the lab run harness that need no lab. experiment.sh calls them.

Usage: python3 -I experiment.py <command> ...

  check <config> <run>       Check the config and the run's files before a
                             run, and print the run's values as shell
                             assignments. Starts no lab process.
  root <config> <run>        Build the run's TFTP root from a lab root and the
                             run's store, and prove it.
  derive <config> <run>      Derive the results of a finished run.
  copy <config> <run>        Copy a derived run's committed files into the
                             worktree, with checks before and after.
  judge <run folder>         Apply the early-end rule to one run.
  same <run folder> <repeat run folder>
                             Check that a run and its repeat ended the same.
  timer <run folder> [<file>]
                             Measure from the first error-screen frame after
                             the run's first request for <file> (missing.sdi
                             by default) to each end of the run.
  qmp <socket> <log>         Log every QMP event of a VM. experiment.sh only.
  mon <socket> <command...>  Send one HMP command. experiment.sh only.
  procs                      List the lab processes: QEMU, dumpcap, swtpm, the
                             PXE prototype, and the lab check, each with its lab
                             network. Exit 1 when one runs in LAB_NET's lab network.
  status-check               Read network.sh status on stdin and print each
                             reason that LAB_NET's lab network is not ready for
                             a run. Exit 1 when there is one.
  discovers <mac>            Read a "<source MAC>\\t<xid>" line for each DISCOVER
                             frame on stdin and print how many xids <mac> sent.
                             experiment.sh only.

LAB_NET picks the lab network, as for every script in tools/lab. check prints
the run's VM folder and lock for it. derive takes the lab network that the
run recorded in its env.txt, and refuses a LAB_NET that names another.

docs/lab/pxe-experiment.md, section Run an experiment with the harness,
describes the config file and the run folder. In short, the config is an INI file:

  [experiment]
  ticket = <issue number>
  run_folder = <LAB_DIR>/runs/<ticket>
  worktree = <the ticket's git worktree>
  name = <research page name, the prefix of every capture and committed file>
  lab_pin = <commit that tools/lab and tools/pxe-prototype must match>

  [run <run name>]
  vm = <a VM of lab.conf>
  chain = single | two-stage
  base = <a lab root under LAB_DIR/tftp>  and  store = <the run's BCD store>
     or root = <a TFTP root that the ticket built in the run folder>
  store_sha256 = <SHA-256 of the store the root serves at boot/<fw>.bcd>
  loader_wait = <s to run on after the first UnlockToken request>
  no_loader_cap = <s after the VM start to stop when no UnlockToken came>
  hard_cap = <s after the VM start to stop in any case>
  quiet_after = <file name>, quiet_wait = <s>   (optional, both or neither)
  hold_screen = <name of the hold screen, default hold>   (optional)

Exit 0 on success, 1 when a derived check or a root proof fails, 2 when the
config, a path, or the state of a file stops the command. Every refusal names
the value that caused it.
"""

import configparser
import datetime
import fcntl
import hashlib
import json
import os
import re
import shlex
import shutil
import socket
import subprocess
import sys
import time

sys.dont_write_bytecode = True

HERE = os.path.dirname(os.path.abspath(__file__))
# python3 -I leaves the script's folder out of sys.path.
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import frames  # noqa: E402
REPO = os.path.dirname(os.path.dirname(HERE))
# The values of policy.Chain in tools/pxe-prototype/policy.py.
CHAINS = ("single", "two-stage")
EXPERIMENT_KEYS = ("ticket", "run_folder", "worktree", "name", "lab_pin")
RUN_REQUIRED = ("vm", "chain", "store_sha256", "loader_wait", "no_loader_cap", "hard_cap")
RUN_OPTIONAL = ("root", "base", "store", "quiet_after", "quiet_wait", "hold_screen")
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]*$")
FILE_RE = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9._-]*$")
# A Unix socket path holds at most 107 bytes and a NUL.
SOCKET_MAX = 107
# The lab guide's capture checks: TFTP data or IPv4 fragments, raw TFTP DATA,
# and IPv6 fragments.
LEAK_FILTERS = ("tftp.opcode == 3 or ip.flags.mf == 1 or ip.frag_offset > 0",
                "udp.payload[0:2] == 00:03",
                "ipv6.fragment or ipv6.fraghdr")
COMMIT_RE = r"(\.pcapng|-dhcp\.txt|-[a-z0-9-]+\.png|-font-[a-z0-9_]+\.png)"
EARLY_WINDOW = (55.0, 65.0)


class Refused(Exception):
    """A value or a file state that stops the command."""


# ---------- lab.conf ----------

LAB_CONF = os.path.join(HERE, "lab.conf")
# The names that lab_info reads from lab.conf. LAB_NET picks the lab network
# whose names they are.
LAB_NAMES = ("LAB_DIR", "LAB_NUM", "LAB_SUFFIX", "BRIDGE", "SERVER_IP", "PREFIX", "RUN_DIR", "PXE_NETNS",
             "PXE_IF", "DHCP_NETNS", "DHCP_IP", "VM_PREFIX", "VM_HOME")


def lab_info(lab_conf=LAB_CONF, env=None):
    """Read lab.conf with bash, as the lab scripts do.

    env adds to or replaces variables of this process's environment, such as
    LAB_NET or LAB_DIR. A bad LAB_NET raises Refused with lab.conf's message."""
    script = "set -eu\nsource \"$1\"\n" + "".join(f"printf '{k}\\t%s\\n' \"${k}\"\n" for k in LAB_NAMES) + r'''
for v in "${VMS[@]}"; do
    printf 'VM\t%s\t%s\t%s\t%s\t%s\t%s\n' "$v" "${VM_FIRMWARE[$v]}" "${VM_MAC[$v]}" "${VM_TAP[$v]}" \
        "${VM_VNC[$v]}" "${VM_VARS[$v]:-}"
done
'''
    r = subprocess.run(["bash", "-c", script, "lab.conf", lab_conf], capture_output=True, text=True,
                       env=dict(os.environ, **(env or {})))
    if r.returncode != 0:
        raise Refused(f"cannot read {lab_conf}: {r.stderr.strip()}")
    info = {"vms": {}}
    for line in r.stdout.splitlines():
        p = line.split("\t")
        if p[0] == "VM":
            info["vms"][p[1]] = {"firmware": p[2], "mac": p[3], "tap": p[4], "vnc": p[5], "vars": p[6]}
        else:
            info[p[0]] = p[1]
    info["LAB_NUM"] = int(info["LAB_NUM"])
    return info


_NETS = {}


def lab_nets(lab_conf=LAB_CONF):
    """The names of every lab network, 0 to 8, from lab.conf: {n: {bridge, server_ip, vm_prefix, taps}}.

    taps maps each VM of lab.conf to its tap device."""
    if lab_conf in _NETS:
        return _NETS[lab_conf]
    script = r'''
set -eu
for n in 0 1 2 3 4 5 6 7 8; do
    (
        LAB_NET=$n
        source "$1"
        printf 'NET\t%s\t%s\t%s\t%s' "$LAB_NUM" "$BRIDGE" "$SERVER_IP" "$VM_PREFIX"
        for v in "${VMS[@]}"; do printf '\t%s=%s' "$v" "${VM_TAP[$v]}"; done
        printf '\n'
    )
done
'''
    r = subprocess.run(["bash", "-c", script, "lab.conf", lab_conf], capture_output=True, text=True)
    if r.returncode != 0:
        raise Refused(f"cannot read the lab networks of {lab_conf}: {r.stderr.strip()}")
    nets = {}
    for line in r.stdout.splitlines():
        p = line.split("\t")
        nets[int(p[1])] = {"bridge": p[2], "server_ip": p[3], "vm_prefix": p[4],
                           "taps": dict(x.split("=", 1) for x in p[5:])}
    _NETS[lab_conf] = nets
    return nets


# ---------- The config ----------

def inside(path, folder):
    return path == folder or path.startswith(folder.rstrip("/") + "/")


def real(value):
    return os.path.realpath(os.path.expanduser(value))


def git(path, *args):
    r = subprocess.run(["git", "-C", path, *args], capture_output=True, text=True)
    return r.returncode, r.stdout.strip(), r.stderr.strip()


def load(config_path, run, info):
    """Read and check the config for one run. Return a dict of its values."""
    where = f"{config_path}"
    if not os.path.isfile(config_path):
        raise Refused(f"config {config_path} is not a file")
    cp = configparser.ConfigParser(interpolation=None, inline_comment_prefixes=("#",), strict=True)
    try:
        with open(config_path, encoding="utf-8") as f:
            cp.read_file(f)
    except configparser.Error as e:
        raise Refused(f"cannot read config {where}: {e}") from None
    if not cp.has_section("experiment"):
        raise Refused(f"config {where} has no [experiment] section")
    for section in cp.sections():
        if section != "experiment" and not section.startswith("run "):
            raise Refused(f"config {where} has an unknown section [{section}]")
    section = f"run {run}"
    if not NAME_RE.match(run):
        raise Refused(f"run name {run!r} must match {NAME_RE.pattern}")
    if not cp.has_section(section):
        raise Refused(f"config {where} has no [{section}] section")
    c = {"config": os.path.realpath(config_path), "run": run}
    for sec, required, optional in (("experiment", EXPERIMENT_KEYS, ()),
                                    (section, RUN_REQUIRED, RUN_OPTIONAL)):
        for key in cp[sec]:
            if key not in required + optional:
                raise Refused(f"unknown parameter {key} in [{sec}] of {where}")
        for key in required:
            value = cp[sec].get(key, "").strip()
            if not value:
                raise Refused(f"missing parameter {key} in [{sec}] of {where}")
            c[key] = value
        for key in optional:
            value = cp[sec].get(key, "").strip()
            if value:
                c[key] = value

    def bad(key, why):
        raise Refused(f"parameter {key} = {c[key]} in {where}: {why}")

    if not re.fullmatch(r"[1-9][0-9]*", c["ticket"]):
        bad("ticket", "not an issue number")
    if not NAME_RE.match(c["name"]):
        bad("name", f"must match {NAME_RE.pattern}")
    if not re.fullmatch(r"[0-9a-f]{40}", c["lab_pin"]):
        bad("lab_pin", "not a full commit ID")
    lab_dir = real(info["LAB_DIR"])
    want = os.path.join(lab_dir, "runs", c["ticket"])
    if not os.path.isabs(os.path.expanduser(c["run_folder"])):
        bad("run_folder", "not an absolute path")
    if real(c["run_folder"]) != want:
        bad("run_folder", f"is not the ticket's run folder {want}")
    if not os.path.isdir(want):
        bad("run_folder", "does not exist")
    c["run_folder"] = want
    if not os.path.isabs(os.path.expanduser(c["worktree"])):
        bad("worktree", "not an absolute path")
    wt = real(c["worktree"])
    if not os.path.isdir(wt):
        bad("worktree", "does not exist")
    if inside(wt, want) or inside(want, wt):
        bad("worktree", f"overlaps the run folder {want}")
    rc, top, err = git(wt, "rev-parse", "--show-toplevel")
    if rc != 0 or os.path.realpath(top) != wt:
        bad("worktree", f"is not the top of a git worktree ({err or top})")
    rc, branch, _ = git(wt, "branch", "--show-current")
    if not re.search(rf"(^|[^0-9]){c['ticket']}([^0-9]|$)", branch):
        bad("worktree", f"is on branch {branch or '(none)'}, which does not name ticket {c['ticket']}")
    c["worktree"], c["branch"] = wt, branch
    if not (inside(c["config"], want) or inside(c["config"], wt)):
        raise Refused(f"config {config_path} is outside the run folder {want} and the worktree {wt}")

    if c["vm"] not in info["vms"]:
        bad("vm", f"not a VM of lab.conf ({', '.join(info['vms'])})")
    vm = info["vms"][c["vm"]]
    c["fw"] = vm["firmware"]
    if c["chain"] not in CHAINS:
        bad("chain", f"not one of {', '.join(CHAINS)}")
    if not re.fullmatch(r"[0-9a-f]{64}", c["store_sha256"]):
        bad("store_sha256", "not a SHA-256")
    for key in ("loader_wait", "no_loader_cap", "hard_cap", "quiet_wait"):
        if key in c:
            if not re.fullmatch(r"[1-9][0-9]{0,3}", c[key]):
                bad(key, "not a whole number of seconds from 1 to 9999")
            c[key] = int(c[key])
    if c["loader_wait"] >= c["hard_cap"]:
        bad("loader_wait", f"must be less than hard_cap {c['hard_cap']}")
    if c["no_loader_cap"] > c["hard_cap"]:
        bad("no_loader_cap", f"must not be more than hard_cap {c['hard_cap']}")
    if ("quiet_after" in c) != ("quiet_wait" in c):
        raise Refused(f"parameters quiet_after and quiet_wait in [{section}] of {where} go together")
    if "quiet_after" in c and not FILE_RE.match(c["quiet_after"]):
        bad("quiet_after", "must be a file name")
    c.setdefault("hold_screen", "hold")
    if not NAME_RE.match(c["hold_screen"]):
        bad("hold_screen", f"must match {NAME_RE.pattern}")

    def path(key, folders):
        value = os.path.expanduser(c[key])
        p = os.path.realpath(value if os.path.isabs(value) else os.path.join(want, value))
        if not any(inside(p, f) for f in folders):
            bad(key, f"is outside {' and '.join(folders)}")
        return p

    if "root" in c:
        if "base" in c or "store" in c:
            raise Refused(f"[{section}] of {where} sets root and also base or store. Set root, or base and store.")
        c["root"] = path("root", [want])
        c["built"] = False
    else:
        for key in ("base", "store"):
            if key not in c:
                raise Refused(f"missing parameter {key} in [{section}] of {where} (or set root)")
        if not FILE_RE.match(c["base"]):
            bad("base", "must be a folder name under LAB_DIR/tftp")
        c["base_dir"] = os.path.join(lab_dir, "tftp", c["base"])
        c["store"] = path("store", [want, wt])
        c["root"] = os.path.join(want, "roots", run)
        c["built"] = True
    c["out"] = os.path.join(want, run)
    for sock in ("mon.sock", "qmp.sock"):
        if len(os.path.join(c["out"], sock).encode()) > SOCKET_MAX:
            bad("run_folder", f"makes the socket path {os.path.join(c['out'], sock)} longer than {SOCKET_MAX} bytes")
    c["lab_dir"] = lab_dir
    c["mac"] = vm["mac"]
    c["vars"] = vm["vars"]
    # vm.sh runs with LAB_DIR set to the run's folder, so the VM's folder is
    # new for the run: <out>/<vm> on the default lab network, and
    # <out>/lab<n>/<vm> on lab network n.
    c["vmdir"] = vm_dir(c["out"], c["vm"], info["LAB_NUM"])
    # One harness run at a time on each lab network.
    c["lab_lock"] = os.path.join(lab_dir, "runs", f".lab{info['LAB_SUFFIX']}-run.lock")
    # The time limits around the stop rule, as in the earlier run scripts:
    # QEMU's timeout 120 s after the hard cap, the capture's 300 s after it,
    # and the prototype's 60 s after the capture's.
    c["qemu_timeout"] = c["hard_cap"] + 120
    c["cap_seconds"] = c["hard_cap"] + 300
    c["proto_seconds"] = c["cap_seconds"] + 60
    c["store_rel"] = f"boot/{c['fw']}.bcd"
    return c


def vm_dir(out, vm, net):
    """VM_HOME/<vm> of lab.conf for lab network net, with LAB_DIR set to out."""
    return os.path.join(lab_info(env={"LAB_DIR": out, "LAB_NET": str(net)})["VM_HOME"], vm)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def check_checkout(c, checkout=REPO):
    """The harness's own checkout: no local change and the pinned commit."""
    paths = ("tools/lab", "tools/pxe-prototype")
    rc, dirty, err = git(checkout, "status", "--porcelain", "--", *paths)
    if rc != 0:
        raise Refused(f"git status failed in the checkout {checkout}: {err}")
    if dirty:
        raise Refused(f"the checkout {checkout} has local changes in tools/lab or tools/pxe-prototype:\n{dirty}")
    rc, diff, err = git(checkout, "diff", "--stat", c["lab_pin"], "HEAD", "--", *paths)
    if rc != 0:
        raise Refused(f"parameter lab_pin = {c['lab_pin']}: git diff failed in {checkout}: {err}")
    if diff:
        raise Refused(f"parameter lab_pin = {c['lab_pin']}: tools/lab or tools/pxe-prototype in {checkout} "
                      f"differ from it:\n{diff}")


def root_files(root):
    out = []
    for d, dirs, files in os.walk(root):
        dirs.sort()
        for f in sorted(files):
            out.append(os.path.relpath(os.path.join(d, f), root))
    return sorted(out)


def check_root(c):
    """The root serves the store, and a built root still has its links."""
    root = c["root"]
    if not os.path.isdir(os.path.join(root, "boot")):
        raise Refused(f"no TFTP root {root} with a boot folder" + (". Build it with the root command." if c["built"] else ""))
    store = os.path.join(root, c["store_rel"])
    if not os.path.isfile(store):
        raise Refused(f"the root has no {c['store_rel']}")
    got = sha256(store)
    if got != c["store_sha256"]:
        raise Refused(f"parameter store_sha256 = {c['store_sha256']}: {store} is {got}")
    if not c["built"]:
        return
    build = root + "-build.txt"
    try:
        with open(build, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except OSError:
        raise Refused(f"no {build}. Build the root with the root command.") from None
    if not lines or lines[-1] != "ROOT-OK":
        raise Refused(f"{build} does not end ROOT-OK")
    listed = []
    for line in lines:
        p = line.split(" ")
        if p[0] == "LINK":
            ino, rel, src = p[1], p[3], p[5]
            listed.append(rel)
            for f in (os.path.join(root, rel), src):
                try:
                    if str(os.lstat(f).st_ino) != ino:
                        raise Refused(f"{f} is no longer inode {ino} of {build}")
                except FileNotFoundError:
                    raise Refused(f"{f} of {build} is missing") from None
        elif p[0] == "VARIANT":
            listed.append(p[4])
            st = os.lstat(os.path.join(root, p[4]))
            if str(st.st_ino) != p[1] or st.st_nlink != 1:
                raise Refused(f"{os.path.join(root, p[4])} is not the one-link copy of {build}")
    if root_files(root) != sorted(listed):
        raise Refused(f"the files in {root} are not the files of {build}")


def check_run(c, checkout=REPO):
    """Everything a run needs before it starts any process."""
    if os.path.lexists(c["out"]):
        raise Refused(f"the run's folder {c['out']} exists. Move it aside first.")
    check_root(c)
    if c["fw"] == "uefi" and not os.path.isfile(c["vars"]):
        raise Refused(f"no variable store template {c['vars']} for {c['vm']}")
    check_checkout(c, checkout)


def shell(c):
    keys = ("ticket", "run_folder", "worktree", "branch", "name", "lab_pin", "run", "vm", "fw", "mac", "chain",
            "root", "store_rel", "store_sha256", "loader_wait", "no_loader_cap", "hard_cap",
            "qemu_timeout", "cap_seconds", "proto_seconds", "out", "vars", "config", "vmdir", "lab_lock")
    lines = [f"{k}={shlex.quote(str(c[k]))}" for k in keys]
    lines.append(f"built={1 if c['built'] else 0}")
    lines.append(f"quiet_after={shlex.quote(c.get('quiet_after', ''))}")
    lines.append(f"quiet_wait={c.get('quiet_wait', 0)}")
    return "\n".join(lines)


# ---------- The root ----------

def build_root(c):
    """Hard links to the lab root, with the run's store as the only new file."""
    if not c["built"]:
        raise Refused(f"[run {c['run']}] sets root, so the ticket builds its root. The root command needs base and store.")
    root, base, store = c["root"], c["base_dir"], c["store"]
    log_path = root + "-build.txt"
    for p in (root, log_path):
        if os.path.lexists(p):
            raise Refused(f"{p} exists")
    if not os.path.isdir(base):
        raise Refused(f"parameter base = {c['base']}: no lab root {base}")
    if not os.path.isfile(os.path.join(base, c["store_rel"])):
        raise Refused(f"parameter base = {c['base']}: {base} has no {c['store_rel']}")
    if not os.path.isfile(store):
        raise Refused(f"parameter store = {store}: not a file")
    got = sha256(store)
    if got != c["store_sha256"]:
        raise Refused(f"parameter store_sha256 = {c['store_sha256']}: the store {store} is {got}")
    os.makedirs(os.path.dirname(root), exist_ok=True)
    if os.stat(os.path.dirname(root)).st_dev != os.stat(base).st_dev:
        raise Refused(f"{os.path.dirname(root)} is not on the file system of {base}, so it cannot hold hard links")
    fail = []
    with open(log_path, "x", encoding="utf-8") as log:
        def out(text):
            log.write(text + "\n")
        now = time.time()
        out(f"## experiment.py root {c['run']} {iso(now)} epoch={now:.6f}")
        out(f"base={base} store={store} serves={c['store_rel']} want={c['store_sha256']}")
        for d, dirs, files in os.walk(base):
            dirs.sort()
            rel = os.path.relpath(d, base)
            os.makedirs(os.path.join(root, rel), exist_ok=True)
            for f in sorted(files) + [x for x in dirs if os.path.islink(os.path.join(d, x))]:
                src = os.path.join(d, f)
                if os.path.islink(src) or not os.path.isfile(src):
                    fail.append(f"{src} is not a regular file")
                    continue
                os.link(src, os.path.join(root, rel, f))
        out("+ linked every file of the base")
        dst = os.path.join(root, c["store_rel"])
        os.unlink(dst)
        shutil.copyfile(store, dst)
        os.chmod(dst, 0o444)
        out(f"+ rm {c['store_rel']}; cp {store} {c['store_rel']}; chmod 0444 {c['store_rel']}")
        out("## links (LINK <inode> <links> <path> = <source>, VARIANT <inode> <links> <sha256> <path>)")
        links = 0
        for rel in root_files(root):
            st = os.lstat(os.path.join(root, rel))
            src = os.path.join(base, rel)
            if rel == c["store_rel"]:
                h = sha256(os.path.join(root, rel))
                out(f"VARIANT {st.st_ino} {st.st_nlink} {h} {rel}")
                if h != c["store_sha256"] or st.st_nlink != 1 or st.st_ino == os.lstat(src).st_ino:
                    fail.append("the store is not a one-link copy of the run's store")
            elif os.path.isfile(src) and os.lstat(src).st_ino == st.st_ino:
                out(f"LINK {st.st_ino} {st.st_nlink} {rel} = {src}")
                links += 1
            else:
                out(f"NOT-A-LINK {rel}")
                fail.append(f"{rel} is not a link to the base")
        out(f"files={len(root_files(root))} links={links} variants=1")
        if root_files(root) == root_files(base):
            out("same-tree")
        else:
            fail.append(f"the tree differs from {base}")
        for f in fail:
            out(f"FAIL {f}")
        out("ROOT-FAILED" if fail else "ROOT-OK")
    print(f"{'ROOT-FAILED' if fail else 'ROOT-OK'} {c['run']} {root}")
    for f in fail:
        print(f"FAIL {f}")
    return 1 if fail else 0


# ---------- TFTP requests from the prototype log ----------

LOG_LINE = re.compile(r"^(\S+) (\S+) (.*)$")
FIELD = re.compile(r'(\w+)=("(?:[^"\\]|\\.)*"|\S*)')


def parse_log(log):
    with open(log, encoding="utf-8", errors="replace") as f:
        for line in f:
            m = LOG_LINE.match(line.rstrip("\n"))
            if m:
                fields = {k: (v[1:-1] if v.startswith('"') else v) for k, v in FIELD.findall(m.group(3))}
                yield m.group(1), m.group(2), fields


def requests(log):
    """Every RRQ of the log, with the line that closed it."""
    reqs, open_by_client = [], {}
    for t, ev, f in parse_log(log):
        client = f.get("client")
        if ev == "tftp-received" and f.get("kind") == "RRQ":
            r = {"seq": len(reqs) + 1, "time": t, "client": client, "file": f.get("file", ""),
                 "options": f.get("options", ""), "outcome": "no-outcome", "size": "",
                 "blocks": "", "seconds": "", "path": ""}
            reqs.append(r)
            open_by_client[client] = r
        elif ev == "tftp-sent" and f.get("kind") == "ERROR" and client in open_by_client:
            r = open_by_client.pop(client)
            code = f.get("code")
            r["outcome"] = {"1": "file-not-found", "2": "access-violation"}.get(
                code, f"server-error:{code} {f.get('message', '')}")
        elif ev == "transfer-finished" and client in open_by_client:
            r = open_by_client.pop(client)
            out = f.get("outcome", "")
            if out == "client-error":
                out = f"client-error:{f.get('client_error', '')}"
            r.update(outcome=out, size=f.get("size", ""), blocks=f.get("blocks_sent", ""),
                     seconds=f.get("seconds", ""), path=f.get("path", ""))
    return reqs


def base_name(name):
    return name.replace("/", "\\").rsplit("\\", 1)[-1].lower()


def is_font(name):
    n = name.replace("/", "\\").lower()
    return "\\fonts\\" in n or n.endswith(".ttf")


def in_store_fontpath(name):
    return name.replace("/", "\\").lower().lstrip("\\").startswith("boot\\fonts\\")


def request_table(log, root, fw):
    """The lines of requests.txt: a TSV of every RRQ, then the summary."""
    root = os.path.realpath(root)
    reqs = requests(log)
    hashes = {}
    out = ["seq\ttime\tclient\tfile\toptions\toutcome\tsize\tblocks_sent\tseconds\tpath\tsha256"]
    for r in reqs:
        rel, digest = "", ""
        if r["path"]:
            p = os.path.realpath(r["path"])
            rel = os.path.relpath(p, root) if p.startswith(root + os.sep) else "OUTSIDE-ROOT:" + p
            if r["outcome"] == "complete" and not rel.startswith("OUTSIDE"):
                if rel not in hashes and not rel.endswith("boot.wim"):
                    hashes[rel] = sha256(p)
                digest = hashes.get(rel, "boot.wim-not-hashed-see-link-proof")
        r["rel"] = rel
        out.append("\t".join(str(r[k]) for k in ("seq", "time", "client", "file", "options", "outcome",
                                                  "size", "blocks", "seconds")) + f"\t{rel}\t{digest}")
    out.append(f"rrqs={len(reqs)}")
    fonts = [r for r in reqs if is_font(r["file"])]
    for r in fonts:
        out.append(f"font {r['file']} {r['outcome']} options={r['options']} time={r['time']}")
    names = sorted({base_name(r["file"]) for r in fonts})
    out.append(f"fonts_requested={','.join(names) or 'none'}")
    out.append(f"other_fonts={','.join(n for n in names if n != 'wgl4_boot.ttf') or 'none'}")
    for r in reqs:
        if r["file"].lower().endswith(".mui"):
            out.append(f"mui {r['file']} {r['outcome']} time={r['time']}")
    for r in reqs:
        if "\\resources\\" in r["file"].lower():
            out.append(f"resources {r['file']} {r['outcome']} time={r['time']}")
    store_name = f"\\boot\\{fw}.bcd"
    store_done = None
    for r in reqs:
        if r["file"].lower() == store_name:
            out.append(f"store {r['file']} {r['outcome']} size={r['size']} path={r['rel']} time={r['time']}")
            if r["outcome"] == "complete" and store_done is None:
                store_done = r["seq"]
    for rel in sorted({r["rel"] for r in reqs if r["outcome"] == "complete" and r["rel"]}):
        p = os.path.join(root, rel)
        size = os.path.getsize(p) if os.path.exists(p) else "missing"
        out.append(f"served {size} {hashes.get(rel, '-')} {rel}")
    # Only a request under the store's own font path or a complete boot.wim
    # shows that the boot manager read the store.
    wim = any(r["file"].lower().endswith("boot.wim") and r["outcome"] == "complete" for r in reqs)
    after = [r for r in reqs if store_done is not None and r["seq"] > store_done]
    for r in after:
        f = r["file"].lower()
        kind = ("store-fontpath" if in_store_fontpath(r["file"]) else "other-font" if is_font(r["file"])
                else "mui" if f.endswith(".mui") else "resources" if "\\resources\\" in f
                else "missing.sdi" if f.endswith("missing.sdi") else "boot.sdi" if f.endswith("boot.sdi")
                else "boot.wim" if f.endswith("boot.wim") else "")
        if kind:
            out.append(f"store_evidence {kind} {r['file']} {r['outcome']} time={r['time']}")
    parsed = store_done is not None and (wim or any(in_store_fontpath(r["file"]) for r in after))
    out.append(f"store_parsed={'yes' if parsed else 'no'}")
    out.append(f"default_path_fonts={','.join(r['file'] for r in fonts if not in_store_fontpath(r['file'])) or 'none'}")
    out.append(f"boot_wim_complete={'yes' if wim else 'no'}")
    out.append(f"unlocktoken={'yes' if any('unlocktoken' in r['file'].lower() for r in reqs) else 'no'}")
    return out


def request_seq(log):
    return [f"{r['file']} {r['options']}" for r in requests(log)]


# ---------- The early-end rule ----------

def read(p):
    try:
        with open(p, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def iso(t):
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).isoformat(timespec="milliseconds")


def iso_epoch(s):
    return datetime.datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()


def judge(d):
    """The early-end rule of docs/research/pxe-lab/standard-boot-menu.md for one run.

    Returns the lines and the verdict: none, proofs-hold, or STOP."""
    out = []
    times = read(os.path.join(d, "times.txt")) or ""
    rule = re.search(r"^stop-rule=(\S+)", times, re.M)
    rule = rule.group(1) if rule else "missing"
    out.append(f"stop-rule={rule}")
    b1 = re.search(r"^host-boot-before .*boot_id=(\S+)", times, re.M)
    b2 = re.search(r"^host-boot-after .*boot_id=(\S+)", times, re.M)
    marks = re.search(r"^journal_boot_markers=(\d+)", times, re.M)
    lines = re.search(r"^journal_window_lines=(\d+)", times, re.M)
    p1 = bool(b1 and b2 and b1.group(1) == b2.group(1) and marks and marks.group(1) == "0"
              and lines and int(lines.group(1)) > 0)
    out.append(f"proof1 host_boot_before={b1.group(1) if b1 else 'missing'} "
               f"host_boot_after={b2.group(1) if b2 else 'missing'} "
               f"journal_boot_markers={marks.group(1) if marks else 'missing'} "
               f"journal_window_lines={lines.group(1) if lines else 'missing'} -> {'pass' if p1 else 'FAIL'}")
    if rule != "vm-ended-early":
        out.append(f"EARLY-END=none host_same_boot={'yes' if p1 else 'NO'}")
        return out, "none"
    qexit = re.search(r"^qemu_exit=(\d+)", times, re.M)
    signal = "terminating on signal" in (read(os.path.join(d, "vm.out")) or "")
    bad_stamp = re.search(r"^(timeout-term|\S*still-running|\S*not-ours)", times, re.M)
    events = []
    for line in (read(os.path.join(d, "qmp-events.log")) or "").splitlines():
        parts = line.split(" ", 1)
        if len(parts) == 2 and parts[1].startswith("{"):
            try:
                events.append(json.loads(parts[1]))
            except ValueError:
                pass
    shut = [e for e in events if e.get("event") == "SHUTDOWN"]
    guest = [e for e in shut if e.get("data", {}).get("guest") is True
             and e.get("data", {}).get("reason") == "guest-shutdown"]
    p2 = bool(qexit and qexit.group(1) == "0" and not signal and not bad_stamp and guest and len(shut) == 1)
    out.append(f"proof2 qemu_exit={qexit.group(1) if qexit else 'missing'} signal_line={'yes' if signal else 'no'} "
               f"bad_stamp={bad_stamp.group(1) if bad_stamp else 'none'} "
               f"shutdown_events={json.dumps([e.get('data') for e in shut])} -> {'pass' if p2 else 'FAIL'}")
    frames_txt = read(os.path.join(d, "derived", "frames.txt")) or ""
    segs = re.findall(r"^(\d{4})-(\d{4}) (\S+) to (\S+) (text_set=\S+|black) frames=(\d+)$", frames_txt, re.M)
    lit = [s for s in segs if s[4] != "black"]
    if guest:
        stamp = guest[0]["timestamp"]
        end, end_src = stamp["seconds"] + stamp["microseconds"] / 1e6, "qmp-shutdown"
    else:
        m = re.search(r"^vm-ended-early .*epoch=(\S+)", times, re.M)
        end, end_src = (float(m.group(1)) if m else None), "vm-ended-early-stamp"
    if lit and end is not None and segs[-1] == lit[-1]:
        first, last = lit[-1][0], lit[-1][1]
        delta = end - iso_epoch(lit[-1][2])
        p3 = EARLY_WINDOW[0] <= delta <= EARLY_WINDOW[1]
        out.append(f"proof3 last_lit_segment={first}-{last} first_seen={lit[-1][2]} end={end:.3f} ({end_src}) "
                   f"delta={delta:.3f} s window={EARLY_WINDOW[0]:g}-{EARLY_WINDOW[1]:g} -> {'pass' if p3 else 'FAIL'}")
        out.append(f"READ shots/{first}.png and shots/{last}.png: is it a boot manager error screen?")
    else:
        p3 = False
        out.append("proof3 no last lit segment that ends the run, or no end time -> FAIL")
    verdict = "proofs-hold" if p1 and p2 and p3 else "STOP"
    out.append(f"EARLY-END={verdict}")
    return out, verdict


def same(a, b):
    la, va = judge(a)
    lb, vb = judge(b)
    out = [f"## {a}"] + la + [f"## {b}"] + lb
    sa = read(os.path.join(a, "derived", "rrq-seq.txt"))
    seq_same = sa is not None and sa == read(os.path.join(b, "derived", "rrq-seq.txt"))
    out.append(f"rrq_seq_same={'yes' if seq_same else 'NO'}")
    fa, fb = (re.search(r"^SELECT last-screen (\S+)", read(os.path.join(d, "derived", "selected.txt")) or "", re.M)
              for d in (a, b))
    bands = "missing"
    if fa and fb:
        bands = "equal" if frames.compare(fa.group(1), fb.group(1)) == 0 else "DIFFER"
    out.append(f"last_screen_bands={bands}")
    out.append("SAME-END" if va == vb == "proofs-hold" and seq_same and bands == "equal" else "DIFFERENT-END")
    return out


# ---------- The timer ----------

TIMER_STAMPS = ("vm-ended-early", "stop", "quit-sent", "vm-exited")


def frame_rows(text, notes):
    """The per-frame rows of frames.txt that have a time: [{n, t, time, black, tid}]."""
    rows = []
    for line in text.splitlines():
        p = line.split("\t")
        if len(p) >= 5 and p[0].isdigit() and p[1] != "-":
            try:
                t = iso_epoch(p[1])
            except ValueError:
                notes.append(f"NOTE unreadable frame row {line[:80]}")
                continue
            rows.append({"n": int(p[0]), "t": t, "time": p[1], "black": p[3] == "black", "tid": p[4]})
    return rows


def shot_times(text):
    """{n: (epoch_before, epoch_after)} from shots/shots.tsv."""
    taken = {}
    for line in text.splitlines():
        p = line.split("\t")
        if len(p) >= 3 and p[0].isdigit():
            try:
                taken[int(p[0])] = (float(p[1]), float(p[2]))
            except ValueError:
                pass
    return taken


def qmp_events(text, notes):
    """The SHUTDOWN and RESET events of qmp-events.log in log order, as (event, guest, reason, time)."""
    events = []
    for line in text.splitlines():
        parts = line.split(" ", 1)
        if len(parts) != 2 or not parts[1].startswith("{"):
            continue
        try:
            e = json.loads(parts[1])
        except ValueError:
            notes.append(f"NOTE unreadable QMP line {line[:80]}")
            continue
        if not isinstance(e, dict) or e.get("event") not in ("SHUTDOWN", "RESET"):
            continue
        data = e.get("data") if isinstance(e.get("data"), dict) else {}
        try:
            t = e["timestamp"]["seconds"] + e["timestamp"]["microseconds"] / 1e6
        except (KeyError, TypeError):
            notes.append(f"NOTE QMP {e['event']} event with no timestamp {line[:80]}")
            continue
        events.append((e["event"], data.get("guest"), data.get("reason"), t))
    return events


def timer(d, request="missing.sdi"):
    """Measure one run from its own files, from the first error-screen frame to each end of the run.

    The method is The runs of docs/research/pxe-lab/error-screen-shutdown.md.
    The first lit screendump at or after the run's first request for the file
    is the first error-screen frame. The later of the request and the
    screendump before it is the earliest time the screen can have appeared.
    Returns the lines. A missing part gives a line that names it."""
    want = base_name(request)
    out = ["## timer: from the first error-screen frame to each end of the run, from the run's own files"]
    notes = []
    times = read(os.path.join(d, "times.txt"))
    if times is None:
        notes.append("NOTE no times.txt")
        times = ""
    rule = re.search(r"^stop-rule=(\S+)", times, re.M)
    rule = rule.group(1) if rule else None
    out.append(f"stop-rule={rule or 'missing'}")

    # The request.
    log, rrq, r = os.path.join(d, "prototype.log"), None, None
    if not os.path.isfile(log):
        out.append(f"request file={want} none: no prototype.log")
    else:
        try:
            r = next((x for x in requests(log) if base_name(x["file"]) == want), None)
            if r is None:
                out.append(f"request file={want} none: no RRQ for {want} in prototype.log")
        except OSError as e:
            out.append(f"request file={want} none: cannot read prototype.log ({e})")
    if r is not None:
        try:
            rrq = iso_epoch(r["time"])
            out.append(f"request file={want} time={r['time']} logged={r['file']}")
        except ValueError:
            out.append(f"request file={want} none: unreadable time {r['time']} in prototype.log")

    # The frames.
    frames_txt = read(os.path.join(d, "derived", "frames.txt"))
    rows = frame_rows(frames_txt or "", notes)
    taken = shot_times(read(os.path.join(d, "shots", "shots.tsv")) or "")
    no_rows = ("no derived/frames.txt" if frames_txt is None
               else "no frame rows in derived/frames.txt" if not rows else None)

    def when(row):
        w = taken.get(row["n"])
        return f"taken={iso(w[0])} to {iso(w[1])}" if w else "taken=none"

    err = prev = None
    if no_rows:
        out.append(f"error_frame=none: {no_rows}")
    elif rrq is None:
        out.append("error_frame=none: no request to measure from")
    else:
        i = next((i for i, f in enumerate(rows) if not f["black"] and f["t"] >= rrq), None)
        if i is None:
            out.append("error_frame=none: no lit frame at or after the request")
        else:
            err, prev = rows[i], (rows[i - 1] if i > 0 else None)
            out.append(f"error_frame={err['n']:04d} time={err['time']} text_set={err['tid']} {when(err)} "
                       f"request_to_frame={err['t'] - rrq:.3f}")
    if prev is not None:
        black = " black" if prev["black"] else ""
        out.append(f"frame_before={prev['n']:04d} time={prev['time']} text_set={prev['tid']}{black}")
        # A lit frame before with the same text set: the screen was already up before the request.
        if not prev["black"] and prev["tid"] == err["tid"]:
            out.append("NOTE the first lit frame at or after the request continues a screen that was up before it")
    else:
        out.append("frame_before=none")
    t_err = err["t"] if err else None
    t_early = (max(rrq, prev["t"]) if prev else rrq) if err else None
    if t_early is not None:
        out.append(f"error_earliest={iso(t_early)} (the later of the request and the frame before)")
    else:
        out.append("error_earliest=none")

    def deltas(t):
        return " ".join(f"{k}={t - ref:.3f}" if t is not None and ref is not None else f"{k}=none"
                        for k, ref in (("from_error", t_err), ("from_earliest", t_early), ("from_request", rrq)))

    if no_rows:
        out.append(f"last_shot=none: {no_rows}")
    else:
        last = rows[-1]
        out.append(f"last_shot={last['n']:04d} time={last['time']} {when(last)} {deltas(last['t'])}")

    # QMP.
    qmp_text = read(os.path.join(d, "qmp-events.log"))
    out.append("qmp_log=missing" if qmp_text is None else "qmp_log=yes")
    events = qmp_events(qmp_text or "", notes)
    for ev, guest, reason, t in events:
        out.append(f"qmp {ev} guest={json.dumps(guest)} reason={reason} time={iso(t)} {deltas(t)}")
    eof = re.search(r"^(\S+) EOF$", qmp_text or "", re.M)
    try:
        t_eof = float(eof.group(1)) if eof else None
    except ValueError:
        t_eof = None
    out.append(f"qmp EOF time={iso(t_eof)} {deltas(t_eof)}" if t_eof is not None else "qmp EOF none")
    shut = [e for e in events if e[0] == "SHUTDOWN"]
    resets = [e for e in events if e[0] == "RESET"]
    out.append(f"shutdown_events={len(shut)} reset_events={len(resets)}")

    # The stamps of times.txt.
    stamps = {}
    for name in TIMER_STAMPS:
        m = re.search(r"^" + re.escape(name) + r" .*?epoch=(\S+)", times, re.M)
        try:
            stamps[name] = float(m.group(1)) if m else None
        except ValueError:
            stamps[name] = None
            notes.append(f"NOTE unreadable {name} stamp in times.txt")
        t = stamps[name]
        out.append(f"stamp {name} time={iso(t)} {deltas(t)}" if t is not None else f"stamp {name} none")

    # The end of the run. For vm-ended-early it is the end that judge takes.
    guest = [e for e in shut if e[1] is True and e[2] == "guest-shutdown"]
    end, src = None, None
    if rule is None:
        why = "no stop-rule in times.txt"
    elif rule == "vm-ended-early":
        why = "no SHUTDOWN or vm-ended-early stamp"
        if guest:
            end, src = guest[0][3], "qmp-shutdown"
        elif stamps["vm-ended-early"] is not None:
            end, src = stamps["vm-ended-early"], "vm-ended-early-stamp"
    else:
        why = "no stop stamp"
        if stamps["stop"] is not None:
            end, src = stamps["stop"], "stop-stamp"
    if end is None:
        out.append(f"run_end=none: {why}")
    else:
        out.append(f"run_end={iso(end)} epoch={end:.3f} source={src} {deltas(end)}")

    if resets:
        kind = "guest-reset"
    elif len(shut) == 1 and guest:
        kind = "guest-shutdown"
    elif len(shut) == 1 and shut[0][2] == "host-qmp-quit" and rule != "vm-ended-early":
        kind = "script-quit"
    else:
        kind = "other"
    out.append(f"END={kind}")
    return out + notes


# ---------- Derive ----------

def lock(c):
    """The run folder's lock, which the run also holds. Refuse while it is held."""
    f = open(os.path.join(c["run_folder"], ".run.lock"), "a")
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        f.close()
        raise Refused(f"a run or another command holds {c['run_folder']}/.run.lock") from None
    return f


def tshark(args, src, log, dst=None):
    """Run tshark on a capture that this process opens. Return (exit, stdout)."""
    with open(src, "rb") as fin, open(log, "ab") as ferr:
        r = subprocess.run(["tshark", "-r", "-", *args], stdin=fin, stderr=ferr,
                           stdout=dst if dst is not None else subprocess.PIPE)
    return r.returncode, ("" if dst is not None else r.stdout.decode("utf-8", "replace"))


def count_lines(text):
    return sum(1 for line in text.splitlines() if line)


def hash_lists_match(paths, lists):
    """For each file, the lists whose text holds its SHA-256. Unreadable lists raise."""
    texts = {}
    for l in lists:
        text = read(l)
        if not text:
            raise Refused(f"hash list {l} is missing or empty")
        texts[l] = text
    return {p: [l for l, t in texts.items() if sha256(p) in t] for p in paths}


def root_hash_list(root):
    """SHA-256 and path of every file of the root but boot.wim, whose hash the lab manifest holds."""
    return [f"{sha256(os.path.join(root, rel))} {rel}" for rel in root_files(root)
            if not rel.endswith("boot.wim")]


RECORD_NET = re.compile(r"^lab_net=([0-8]) .*$", re.M)


def run_lab_net(c, environ=None):
    """The lab network a finished run ran on, and its VM's MAC and folder.

    The run's env.txt records it in its lab_net= line. A run with no such line
    ran before the harness knew lab networks, so on the default one. LAB_NET,
    when set to another number, is refused, so a derive never mixes the names
    of two lab networks. Returns {"net", "mac", "vmdir"}."""
    environ = os.environ if environ is None else environ
    line = RECORD_NET.search(read(os.path.join(c["out"], "env.txt")) or "")
    net = int(line.group(1)) if line else 0
    asked = environ.get("LAB_NET", "")
    if asked and asked != str(net):
        raise Refused(f"the run {c['run']} ran on lab network {net}, not LAB_NET={asked}. Unset LAB_NET.")
    info = lab_info(env={"LAB_DIR": c["out"], "LAB_NET": str(net)})
    vmdir = os.path.join(info["VM_HOME"], c["vm"])
    recorded = re.search(r" vmdir=(.*)$", line.group(0)) if line else None
    if recorded and recorded.group(1) != vmdir:
        raise Refused(f"the run {c['run']} recorded the VM folder {recorded.group(1)} in env.txt, not {vmdir}")
    return {"net": net, "mac": info["vms"][c["vm"]]["mac"], "vmdir": vmdir}


def derive(c):
    out, name = c["out"], f"{c['name']}-{c['run']}"
    net = run_lab_net(c)
    d = os.path.join(out, "derived")
    commit = os.path.join(c["run_folder"], "commit")
    full, dumplog = os.path.join(out, "capture.pcapng"), os.path.join(out, "dumpcap.log")
    copy, decode = os.path.join(commit, f"{name}.pcapng"), os.path.join(commit, f"{name}-dhcp.txt")
    log, shots = os.path.join(out, "prototype.log"), os.path.join(out, "shots")
    held = lock(c)
    for p in (full, log, os.path.join(shots, "shots.tsv")):
        if not os.path.isfile(p) or os.path.getsize(p) == 0:
            raise Refused(f"the run has no {p}")
    if os.path.lexists(d):
        raise Refused(f"{d} exists. Derive once per run.")
    staged = re.compile(rf"^{re.escape(name)}{COMMIT_RE}$")
    if os.path.isdir(commit) and any(staged.match(f) for f in os.listdir(commit)):
        raise Refused(f"a committed file of {c['run']} exists in {commit}")
    os.makedirs(d)
    os.makedirs(commit, exist_ok=True)
    tlog = os.path.join(d, "tshark.log")
    fail, notes = [], []

    def tcount(src, flt=None):
        rc, text = tshark(["-Y", flt] if flt else [], src, tlog)
        if rc != 0:
            fail.append(f"tshark exited {rc} reading {src} with filter '{flt or 'none'}'")
            return -1, text
        return count_lines(text), text

    # The capture: the committed copy without TFTP ACKs, the checks, the decode.
    with open(copy, "wb") as dst:
        rc, _ = tshark(["-Y", "not tftp.opcode == 4", "-w", "-"], full, tlog, dst)
    if rc != 0:
        fail.append(f"tshark exited {rc} writing the copy {copy}")
    counts = {}
    lines = []
    for cap in (full, copy):
        k = {}
        lines.append(f"== {cap}")
        for key, flt in (("packets", None), ("tftp_acks", "tftp.opcode == 4"), ("tftp_rrqs", "tftp.opcode == 1"),
                         ("tftp_oacks", "tftp.opcode == 6"), ("tftp_errors", "tftp.opcode == 5"),
                         ("dhcp_packets", "dhcp")):
            k[key], _ = tcount(cap, flt)
            lines.append(f"{key}={k[key]}")
            if key == "packets":
                lines.append(f"bytes={os.path.getsize(cap)}")
                lines.append(f"sha256={sha256(cap)}")
        leaks = []
        for title, flt in zip(("lab guide TFTP data and fragment check", "raw payload check udp.payload[0:2] == 00:03",
                               "IPv6 fragment check ipv6.fragment or ipv6.fraghdr"), LEAK_FILTERS):
            lines.append(f"--- {title}, matching packets follow:")
            n, text = tcount(cap, flt)
            if text.strip():
                lines.append(text.rstrip("\n"))
            leaks.append(n)
        lines.append(f"--- end of checks, data_or_fragments={leaks[0]} raw_data={leaks[1]} ipv6_fragments={leaks[2]}")
        if leaks != [0, 0, 0]:
            fail.append(f"{cap} holds TFTP data or IP fragments, or tshark could not read it {tuple(leaks)}")
        counts[cap] = k
    dumpcap_text = read(dumplog) or ""
    lines += ["== dumpcap log", dumpcap_text.rstrip("\n")]
    m = re.findall(r"dropped on interface '[^']*': [0-9]*/[0-9]*", dumpcap_text)
    dropped = m[-1] if m else ""
    lines.append(f"dumpcap {dropped}")
    write(os.path.join(d, "capture-checks.txt"), lines)
    if counts[full]["packets"] <= 0:
        fail.append("the full capture holds no packets that tshark reads")
    if not (counts[copy]["packets"] == counts[full]["packets"] - counts[full]["tftp_acks"]
            and counts[copy]["tftp_acks"] == 0):
        fail.append(f"the copy holds {counts[copy]['packets']} packets and {counts[copy]['tftp_acks']} ACKs, not the "
                    f"full capture's {counts[full]['packets']} less its {counts[full]['tftp_acks']} ACKs")
    if not dropped.endswith("/0"):
        notes.append(f"NOTE dumpcap reports dropped packets or no count: '{dropped}'. The page must give the count.")
    with open(decode, "wb") as dst:
        rc, _ = tshark(["-Y", "dhcp", "-V"], copy, tlog, dst)
    if rc != 0:
        fail.append(f"tshark exited {rc} writing {decode}")

    # The requests.
    table = request_table(log, c["root"], c["fw"])
    write(os.path.join(d, "requests.txt"), table)
    write(os.path.join(d, "rrq-seq.txt"), request_seq(log))
    rc, text = tshark(["-Y", "tftp.opcode == 1", "-T", "fields", "-e", "frame.number", "-e", "frame.time_epoch",
                       "-e", "ip.src", "-e", "udp.srcport", "-e", "tftp.source_file", "-e", "tftp.option.name",
                       "-e", "tftp.option.value"], full, tlog)
    if rc != 0:
        fail.append(f"tshark exited {rc} writing tftp-rrq.tsv")
    write(os.path.join(d, "tftp-rrq.tsv"), text.splitlines())
    log_rrqs = next(x for x in table if x.startswith("rrqs=")).split("=")[1]
    if log_rrqs != str(count_lines(text)):
        notes.append(f"NOTE the log has {log_rrqs} RRQs and the capture {count_lines(text)}. Read both before the page.")
    if any("OUTSIDE-ROOT" in x for x in table):
        fail.append("a served path is outside the run's root")

    # The VM's DHCP packets, and WinPE's own (option 60 MSFT 5.0).
    rc, text = tshark(["-Y", f"dhcp && eth.src == {net['mac']}", "-T", "fields", "-E", "separator=/t",
                       "-e", "frame.number", "-e", "frame.time_epoch", "-e", "dhcp.option.dhcp",
                       "-e", "dhcp.option.vendor_class_id"], copy, tlog)
    if rc != 0:
        fail.append(f"tshark exited {rc} writing dhcp-client.tsv")
    write(os.path.join(d, "dhcp-client.tsv"), text.splitlines())
    winpe = [x for x in text.splitlines() if len(x.split("\t")) > 3 and x.split("\t")[3].startswith("MSFT 5.0")]
    write(os.path.join(d, "winpe-dhcp.txt"),
          ["## client DHCP packets whose option 60 starts MSFT 5.0 (frame, epoch, type, option 60)"]
          + winpe + [f"winpe_dhcp={len(winpe)}"])

    # The frames.
    pngs = []
    with open(os.path.join(d, "frames.txt"), "w", encoding="utf-8") as f:
        if run_quiet(f, frames.report, log, shots) != 0:
            fail.append("frames.py report failed")
    with open(os.path.join(d, "selected.txt"), "w", encoding="utf-8") as f:
        if run_quiet(f, frames.select, log, shots, c["hold_screen"]) != 0:
            fail.append("frames.py select failed")
    for line in (read(os.path.join(d, "selected.txt")) or "").splitlines():
        p = line.split(" ")
        if p[0] == "SELECT":
            dst = os.path.join(commit, f"{name}-{p[1]}.png")
            shutil.copyfile(p[2], dst)
            pngs.append(dst)
    if not pngs:
        fail.append("no frame was selected")
    else:
        with open(os.path.join(d, "pngcheck.txt"), "w", encoding="utf-8") as f:
            if run_quiet(f, frames.pngcheck, pngs) != 0:
                fail.append("a selected PNG holds a chunk other than IHDR, IDAT, IEND")

    # The early-end rule.
    early, verdict = judge(out)
    write(os.path.join(d, "early-end.txt"), early)
    if verdict == "STOP":
        notes.append("NOTE EARLY-END=STOP: an early end without all three proofs. Stop, restore the idle lab, "
                     "report. Nothing is rerun.")
    elif verdict == "proofs-hold":
        notes.append("NOTE EARLY-END=proofs-hold: read the READ frames. For a boot error screen, run the one repeat, "
                     "then experiment.py same.")
    if any("host_same_boot=NO" in x for x in early):
        notes.append("NOTE the host boot ID or journal changed during the run. Stop and report.")

    # The timer, from the first error-screen frame to each end of the run.
    write(os.path.join(d, "timer.txt"), timer(out))

    # Secure Boot, for a UEFI VM.
    if c["fw"] == "uefi":
        tool = os.path.join(c["lab_dir"], "venv", "bin", "virt-fw-vars")
        vars_fd = os.path.join(net["vmdir"], "vars.fd")
        sb = ["## the copy check before the run (vmfolder.txt)", (read(os.path.join(out, "vmfolder.txt")) or "").rstrip("\n"),
              f"## virt-fw-vars --print of {vars_fd} after the run"]
        for extra in ([], ["--verbose"]):
            r = subprocess.run([tool, "--input", vars_fd, "--print", *extra], stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True)
            text = r.stdout
            if extra:
                sb.append("## subject CN lines (--print --verbose)")
                text = "\n".join(x for x in text.splitlines() if "subject CN=" in x)
            sb.append(text.rstrip("\n"))
        write(os.path.join(d, "secure-boot.txt"), sb)
        if "vars.fd-is-template-copy" not in "\n".join(sb):
            fail.append("the run's vars.fd was not a checked copy of the template")
        if not re.search(r"^SecureBootEnable +: bool: ON", "\n".join(sb), re.M):
            notes.append("NOTE SecureBootEnable is not ON in the run's vars.fd. Unexpected: stop and report.")

    # What is committed: no file may be a Windows file or a store.
    commits = [copy, decode] + pngs
    root_list = os.path.join(d, "root-files.sha256")
    write(root_list, root_hash_list(c["root"]))
    lists = [os.path.join(c["lab_dir"], "tftp", "manifest.txt"), root_list]
    cc = ["## file"]
    r = subprocess.run(["file", *commits], capture_output=True, text=True)
    cc.append(r.stdout.rstrip("\n"))
    cc.append("## sha256 of each committed file, and any match in the lab manifest or the root")
    try:
        matches = hash_lists_match(commits, lists)
    except Refused as e:
        matches = {}
        fail.append(str(e))
    for p in commits:
        cc.append(f"{sha256(p)} {p}")
        for l in matches.get(p, []):
            cc.append(f"MATCH {p} in {l}")
    write(os.path.join(d, "commit-checks.txt"), cc)
    if any(matches.values()):
        fail.append("a committed file's SHA-256 is a Windows file's or a store's")
    for line in r.stdout.splitlines():
        f, _, kind = line.partition(": ")
        kind = kind.strip()
        ok = ((f.endswith(".pcapng") and kind.startswith("pcapng")) or (f.endswith("-dhcp.txt") and "text" in kind)
              or (f.endswith(".png") and kind.startswith("PNG image data")))
        if not ok:
            fail.append(f"unexpected file type: {line}")

    # The summary.
    times = read(os.path.join(out, "times.txt")) or ""
    summary = [f"== {c['run']} ({name})"]
    summary += [x for x in times.splitlines() if re.match(r"^(stop-rule|capture_discovers|store_served|run_exit|qemu_exit)", x)]
    summary += [x for x in read(os.path.join(d, "capture-checks.txt")).splitlines()
                if re.match(r"^(packets|bytes|sha256|tftp_\w+|dhcp_packets)=", x)]
    summary.append(f"dumpcap {dropped}")
    summary += table[next(i for i, x in enumerate(table) if x.startswith("rrqs=")):]
    summary.append(f"winpe_dhcp={len(winpe)}")
    summary += (read(os.path.join(d, "selected.txt")) or "").splitlines()
    summary += early
    if c["fw"] == "uefi":
        summary += [x for x in read(os.path.join(d, "secure-boot.txt")).splitlines()
                    if re.match(r"^(SecureBootEnable|PK|db) ", x)]
    summary += [f"{sha256(p)}  {p}" for p in commits]
    summary += [f"FAIL {f}" for f in fail] + notes
    rc = 3 if fail else 0
    summary.append(f"derive_exit={rc}")
    write(os.path.join(d, "summary.txt"), summary)
    print("\n".join(summary))
    if rc:
        print(f"DO NOT COMMIT anything of {c['run']}", file=sys.stderr)
        held.close()
        return 1
    write(os.path.join(d, "derive-ok"), [f"{sha256(p)}  {p}" for p in commits])
    held.close()
    return 0


def write(path, lines):
    with open(path, "w", encoding="utf-8") as f:
        f.write("".join(f"{x}\n" for x in lines))


def run_quiet(f, fn, *args):
    """Run fn with stdout in f. Return its status, 1 on an exception."""
    import contextlib
    import traceback
    with contextlib.redirect_stdout(f):
        try:
            return fn(*args)
        except Exception:
            traceback.print_exc(file=f)
            return 1


# ---------- Copy ----------

def copy_run(c):
    """Copy the run's committed files into the worktree, under the run folder's lock."""
    held = lock(c)
    try:
        return copy_locked(c)
    finally:
        held.close()


def copy_locked(c):
    d = os.path.join(c["out"], "derived")
    name = f"{c['name']}-{c['run']}"
    dest = os.path.join(c["worktree"], "docs", "research", "pxe-lab", "captures")
    ok_file = os.path.join(d, "derive-ok")
    if not os.path.isfile(ok_file):
        raise Refused(f"no {ok_file}. Derive the run first.")
    if not os.path.isdir(dest):
        raise Refused(f"parameter worktree = {c['worktree']}: no {dest}")
    report = os.path.join(d, "copy.txt")
    if os.path.lexists(report):
        raise Refused(f"{report} exists")
    tlog = os.path.join(d, "tshark.log")
    lines, copied = [f"## experiment.py copy {c['run']} {iso(time.time())}"], []

    def leaks(cap):
        found = []
        for flt in LEAK_FILTERS:
            rc, text = tshark(["-Y", flt], cap, tlog)
            if rc != 0:
                found.append(f"tshark-failed {cap}")
            found += [x for x in text.splitlines() if x]
        return found

    def done(ok, why=""):
        if not ok:
            for p in copied:
                os.unlink(p)
            lines.append(f"NOT-COPIED {c['run']}: {why}")
        else:
            lines.append(f"COPIED {c['run']}")
        write(report, lines)
        print("\n".join(lines))
        return 0 if ok else 1

    summary = (read(os.path.join(d, "summary.txt")) or "").splitlines()
    if not summary or summary[-1] != "derive_exit=0":
        return done(False, "derive_exit is not 0")
    entries = [x.split("  ", 1) for x in (read(ok_file) or "").splitlines() if x]
    staged = re.compile(rf"^{re.escape(name)}{COMMIT_RE}$")
    for h, p in entries:
        if not os.path.isfile(p) or sha256(p) != h:
            return done(False, f"{p} changed since derive")
        if not staged.match(os.path.basename(p)) or os.path.dirname(p) != os.path.join(c["run_folder"], "commit"):
            return done(False, f"unexpected staged file {p}")
    lines.append(f"derive-ok checks: {len(entries)} files")
    try:
        matches = hash_lists_match([p for _, p in entries],
                                   [os.path.join(c["lab_dir"], "tftp", "manifest.txt"),
                                    os.path.join(d, "root-files.sha256")])
    except Refused as e:
        return done(False, str(e))
    if any(matches.values()):
        return done(False, "a staged file has the SHA-256 of a lab file")
    cap = os.path.join(c["run_folder"], "commit", f"{name}.pcapng")
    found = leaks(cap)
    if found:
        return done(False, f"the staged capture leaks: {found[:3]}")
    for _, p in entries:
        dst = os.path.join(dest, os.path.basename(p))
        if os.path.lexists(dst):
            return done(False, f"{dst} exists")
        shutil.copyfile(p, dst)
        copied.append(dst)
        if sha256(dst) != sha256(p):
            return done(False, f"{dst} differs from {p}")
    repo_cap = os.path.join(dest, f"{name}.pcapng")
    found = leaks(repo_cap)
    if found:
        return done(False, f"the repository capture leaks: {found[:3]}")
    rc, text = tshark(["-Y", "dhcp", "-V"], repo_cap, tlog)
    if rc != 0 or text != read(os.path.join(dest, f"{name}-dhcp.txt")):
        return done(False, "the decode does not match the repository capture")
    pngs = [p for p in copied if p.endswith(".png")]
    for p in pngs:
        magic, kinds = frames.png_chunks(p)
        if not magic or set(kinds) - {"IHDR", "IDAT", "IEND"}:
            return done(False, f"{p} holds a chunk other than IHDR, IDAT, IEND")
    lines += [f"{sha256(p)}  {p}" for p in copied]
    return done(True)


# ---------- Lab processes ----------

def option(argv, name):
    """The value of a long or short option, as "-i x", "-ix", "--opt x", or "--opt=x", or None."""
    for i, a in enumerate(argv):
        if a == name and i + 1 < len(argv):
            return argv[i + 1]
        if name.startswith("--") and a.startswith(name + "="):
            return a[len(name) + 1:]
        if not name.startswith("--") and a.startswith(name) and len(a) > len(name):
            return a[len(name):]
    return None


def process_kind(argv, comm, parent_argv=None, nets=None):
    """The lab process that a process is, and its lab network: (kind, net), or (None, None).

    Only the program and its own arguments count, never a word anywhere in a
    command line, so a shell, an editor, or a grep that names check.sh,
    dumpcap, swtpm, or pxe_prototype.py is not a lab process. The lab network
    comes from a name of lab.conf in the process's own arguments, matched
    whole: QEMU's -name or tap, dumpcap's bridge, swtpm's socket, or the
    prototype's server address. A lab check takes it from LAB_NET=<n> in its
    parent's arguments, as "sudo env LAB_NET=<n> tools/lab/check.sh" gives,
    and otherwise is the default lab network's, because sudo resets the
    environment. lab_processes passes the first ancestor that is not a lab
    check as the parent, so a subshell of check.sh gets its check's lab
    network. net is None when no lab network's name matches."""
    if not argv:
        return None, None
    nets = lab_nets() if nets is None else nets
    prog = os.path.basename(argv[0])
    if prog.startswith("qemu-system"):
        name = argv[argv.index("-name") + 1] if "-name" in argv[:-1] else ""
        for n, x in nets.items():
            if name in {f"{x['vm_prefix']}-{vm}" for vm in x["taps"]}:
                return "a lab VM runs", n
        parts = {p for a in argv for p in a.split(",")}
        return "a QEMU runs", next((n for n, x in nets.items()
                                    if any(f"ifname={t}" in parts for t in x["taps"].values())), None)
    if comm == "dumpcap":
        iface = option(argv[1:], "-i") or option(argv[1:], "--interface")
        return "a dumpcap runs", next((n for n, x in nets.items() if x["bridge"] == iface), None)
    if comm == "swtpm":
        parts = {p for a in argv for p in a.split(",")}
        for n, x in nets.items():
            for vm in x["taps"]:
                pat = re.compile(rf"path=/tmp/{re.escape(x['vm_prefix'])}-[0-9]+-{re.escape(vm)}-swtpm\.sock")
                if any(pat.fullmatch(p) for p in parts):
                    return "a swtpm runs", n
        return "a swtpm runs", None
    script = next((a for a in argv[1:] if not a.startswith("-")), "")
    if prog.startswith("python") and os.path.basename(script) == "pxe_prototype.py":
        ip = option(argv[1:], "--server-ip")
        return "a PXE prototype runs", next((n for n, x in nets.items() if x["server_ip"] == ip), None)
    if is_lab_check(argv):
        net = 0
        for a in parent_argv or []:
            m = re.fullmatch(r"LAB_NET=([0-8]?)", a)
            if m:
                net = int(m.group(1) or 0)
        return "a lab check runs", net
    return None, None


def is_lab_check(argv):
    """True when argv runs check.sh in bash or sh, as a lab check does."""
    script = next((a for a in argv[1:] if not a.startswith("-")), "")
    return bool(argv) and os.path.basename(argv[0]) in ("bash", "sh") and os.path.basename(script) == "check.sh"


def lab_processes(proc="/proc"):
    """(pid, kind, net, argv) of each lab process under proc."""
    def argv_of(pid):
        with open(os.path.join(proc, pid, "cmdline"), "rb") as f:
            return [a.decode("utf-8", "replace") for a in f.read().split(b"\0")[:-1]]

    def ppid_of(pid):
        try:
            with open(os.path.join(proc, pid, "status"), encoding="utf-8", errors="replace") as f:
                ppid = next((x.split()[1] for x in f if x.startswith("PPid:")), "")
        except (OSError, IndexError):
            return None
        return ppid if ppid.isdigit() and ppid != "0" else None

    def parent_argv_of(pid):
        # A subshell that check.sh forks has check.sh's argv, and its parent is
        # check.sh. So skip each lab check above the process, and return the
        # first ancestor that is not one, such as "sudo env LAB_NET=<n> ...".
        seen = {pid}
        ppid = ppid_of(pid)
        while ppid and ppid not in seen:
            seen.add(ppid)
            try:
                argv = argv_of(ppid)
            except OSError:
                return None
            if not is_lab_check(argv):
                return argv
            ppid = ppid_of(ppid)
        return None

    out = []
    for pid in sorted((d for d in os.listdir(proc) if d.isdigit()), key=int):
        try:
            argv = argv_of(pid)
            with open(os.path.join(proc, pid, "comm"), encoding="utf-8", errors="replace") as f:
                comm = f.read().strip()
        except OSError:
            continue
        kind, net = process_kind(argv, comm, parent_argv_of(pid))
        if kind:
            out.append((int(pid), kind, net, argv))
    return out


def procs(proc="/proc", own=None):
    """Print each lab process with its lab network, then one line per kind.

    A BUSY line names a kind that runs in this lab network, own, which is
    LAB_NET's. An OTHER line names a kind that runs in another lab network or
    in none, and does not make this one busy. Exit 1 when a BUSY line exists."""
    own = lab_info()["LAB_NUM"] if own is None else own
    found = lab_processes(proc)
    for pid, kind, net, argv in found:
        print(f"{pid} net={'none' if net is None else net} {' '.join(argv)}")
    busy = list(dict.fromkeys(k for _, k, n, _ in found if n == own))
    for kind in busy:
        print(f"BUSY {kind} in lab network {own}")
    for kind, net in dict.fromkeys((k, n) for _, k, n, _ in found if n != own):
        print(f"OTHER {kind} " + ("in no lab network" if net is None else f"in lab network {net}"))
    return 1 if busy else 0


def status_check(text, info):
    """The reasons that network.sh status text shows a lab network that is not ready for a run.

    info is lab_info() of that lab network. No reason means ready."""
    lines = text.splitlines()
    net, bridge, ip = info["LAB_NUM"], info["BRIDGE"], re.escape(info["SERVER_IP"])
    reasons = []

    def has(pattern):
        return any(re.search(pattern, x) for x in lines)

    if has(r"^dnsmasq is running in the lab host's network stack"):
        reasons.append("dnsmasq runs in the lab host's network stack, the LAB_HOST_DHCP=1 mode. "
                       "Run sudo tools/lab/network.sh up without LAB_HOST_DHCP")
    elif not any(f"dnsmasq is running in namespace {info['DHCP_NETNS']} at {info['DHCP_IP']}," in x for x in lines):
        reasons.append(f"dnsmasq is not running in {info['DHCP_NETNS']} at {info['DHCP_IP']}")
    for vm, v in info["vms"].items():
        if not has(rf"^{re.escape(v['tap'])}\s.*NO-CARRIER"):
            reasons.append(f"{v['tap']} of {vm} is missing or has a carrier")
    for x in lines:
        if x.rstrip().endswith("is missing") or x.startswith("Namespace "):
            reasons.append(f"status says: {x.strip()}")
        m = re.match(r"^The lab host is held for a timing run by lab network (\S+)\.$", x)
        if m and m.group(1) != str(net):
            reasons.append(f"the lab host is held for a timing run by lab network {m.group(1)}")
    if net == 0:
        if not has(rf"^{re.escape(bridge)}\s+UP\s+{ip}/{info['PREFIX']}(\s|$)"):
            reasons.append(f"{bridge} is not UP with {info['SERVER_IP']}/{info['PREFIX']}")
        if not has(r"^The uplink is off"):
            reasons.append("no line starts with 'The uplink is off'")
        if not has(rf"^The host forwards no IPv4 packet between {re.escape(bridge)} and another interface"):
            reasons.append(f"no isolation table line: the host may forward IPv4 from {bridge}")
    else:
        if not has(rf"^{re.escape(bridge)}\s+UP\s"):
            reasons.append(f"{bridge} is not UP")
        if not has(rf"^{re.escape(info['PXE_IF'])}(@\S+)?\s+UP\s+{ip}/{info['PREFIX']}(\s|$)"):
            reasons.append(f"{info['PXE_IF']} in {info['PXE_NETNS']} is not UP with {info['SERVER_IP']}/{info['PREFIX']}")
        if not has(rf"^The host takes no part in {re.escape(bridge)}\. The rules:"):
            reasons.append(f"no isolation table line: the host may take part in {bridge}")
    return reasons


def discover_count(text, mac):
    """The number of distinct xids among the DISCOVER frames from a MAC address.

    text is tshark's field output, one "<source MAC>\\t<xid>" line per DISCOVER."""
    rows = [line.split("\t") for line in text.splitlines() if line]
    return len({xid for src, xid in rows if src == mac})


# ---------- QEMU sockets ----------

def qmp(path, out):
    """Log every QMP message. Sends only qmp_capabilities, so it cannot change the VM."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    for _ in range(100):
        try:
            s.connect(path)
            break
        except OSError:
            time.sleep(0.1)
    else:
        with open(out, "a", encoding="utf-8") as f:
            f.write(f"{time.time():.6f} CONNECT-FAILED {path}\n")
        return 2
    buf, sent = b"", False
    with open(out, "a", buffering=1, encoding="utf-8") as f:
        f.write(f"{time.time():.6f} CONNECTED {path}\n")
        while True:
            data = s.recv(65536)
            if not data:
                f.write(f"{time.time():.6f} EOF\n")
                break
            buf += data
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                f.write(f"{time.time():.6f} {line.decode('utf-8', 'replace').strip()}\n")
                if not sent:
                    s.sendall(b'{"execute": "qmp_capabilities"}\n')
                    sent = True
    return 0


def mon(path, cmd):
    """Send one HMP command and print the reply without the prompt and the echo."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(5)
    s.connect(path)

    def drain(wait):
        end, buf = time.time() + wait, b""
        while time.time() < end:
            try:
                chunk = s.recv(65536)
            except socket.timeout:
                break
            if not chunk:
                break
            buf += chunk
            if buf.rstrip().endswith(b"(qemu)"):
                break
        return buf

    drain(1.0)
    s.sendall(cmd.encode() + b"\n")
    out = drain(5.0)
    s.close()
    text = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", out.decode(errors="replace")).replace("\r", "")
    print("\n".join(x for x in text.split("\n")
                    if x.strip() and not x.strip().endswith(cmd) and x.strip() != "(qemu)"))
    return 0


# ---------- Main ----------

def main(argv):
    a = argv[1:]
    try:
        if len(a) == 3 and a[0] in ("check", "root", "derive", "copy"):
            c = load(a[1], a[2], lab_info())
            if a[0] == "check":
                check_run(c)
                print(shell(c))
                return 0
            if a[0] == "root":
                return build_root(c)
            if a[0] == "derive":
                return derive(c)
            return copy_run(c)
        if len(a) == 2 and a[0] == "judge":
            print("\n".join(judge(a[1])[0]))
            return 0
        if len(a) == 3 and a[0] == "same":
            print("\n".join(same(a[1], a[2])))
            return 0
        if len(a) in (2, 3) and a[0] == "timer":
            if not os.path.isdir(a[1]):
                raise Refused(f"{a[1]} is not a folder")
            print("\n".join(timer(*a[1:])))
            return 0
        if len(a) == 1 and a[0] == "procs":
            return procs()
        if len(a) == 1 and a[0] == "status-check":
            reasons = status_check(sys.stdin.read(), lab_info())
            print("\n".join(reasons))
            return 1 if reasons else 0
        if len(a) == 2 and a[0] == "discovers":
            print(discover_count(sys.stdin.read(), a[1]))
            return 0
        if len(a) == 3 and a[0] == "qmp":
            return qmp(a[1], a[2])
        if len(a) >= 3 and a[0] == "mon":
            return mon(a[1], " ".join(a[2:]))
    except Refused as e:
        print(f"experiment.py: refused: {e}", file=sys.stderr)
        return 2
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

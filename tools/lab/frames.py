"""Read the screendumps of one lab run: text bands, segments, and selection.

experiment.py imports this module. It also runs on its own:

  python3 -I frames.py report <prototype.log> <shots dir>
  python3 -I frames.py select <prototype.log> <shots dir> [<hold screen name>]
  python3 -I frames.py compare <a.png> <b.png>
  python3 -I frames.py pngcheck <png>...

A band is a run of rows that hold a non-black pixel. The progress bar is the
band whose first row has 600 or more non-black pixels. Every other band is a
text band. A frame's text set is the hash of its size and its text bands, so
two frames with the same text set show the same text.

report prints one line per frame (number, file time in UTC, reason, black or
not, text set, bar or not, and the last TFTP line of the prototype log before
it), then the segments: runs of frames with the same text set.

select applies the selection rule and prints one "SELECT <screen> <frame>
<time> fonts=<fonts complete before it> text_set=<id> <note>" line per
screen, or "NONE <screen> <note>", then one "LAST" line for the run's last
screendump, which is never committed. A frame's time is its file's mtime.

  hold (or the name given, such as menu): the longest gap of 3 s or more
      between two TFTP lines while no transfer is open, after the store's
      complete transfer and before the boot.wim RRQ with blksize. With no
      such RRQ, the time after the last TFTP line is the hold. The frame is
      the first lit frame from 1 s after the gap's start to its end.
  loading-files: the first lit frame from 1 s after the boot.wim RRQ with
      blksize to that transfer's complete transfer-finished line.
  last-screen: only when the log has no UnlockToken request. The last lit
      frame, or the last frame. When the VM sent a DHCP DISCOVER again after
      the store's complete transfer, only frames before it count.
  font-<name>: for each font other than wgl4_boot.ttf whose transfer
      completed, the first lit frame from 1 s after the completion, when no
      frame selected above lies in that frame's segment.

compare prints the text bands of two frames and exits 1 when they differ.
pngcheck exits 1 when a PNG holds a chunk other than IHDR, IDAT, or IEND.
Only the standard library is used.
"""

import datetime
import hashlib
import os
import re
import struct
import sys
import zlib

PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
LINE = re.compile(r"^(\S+) (tftp-received|tftp-sent|transfer-finished) .*?client=(\S+)(.*)$")


def decode(path):
    """Return width, height, and the RGB bytes of each row of an 8-bit PNG."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != PNG_MAGIC:
        raise ValueError(f"{path}: not a PNG")
    pos, idat, w, h, bpp = 8, b"", 0, 0, 3
    while pos + 8 <= len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if kind == b"IHDR":
            w, h, depth, ctype, _, _, inter = struct.unpack(">IIBBBBB", body)
            if depth != 8 or ctype not in (2, 6) or inter != 0:
                raise ValueError(f"{path}: unsupported PNG {depth=} {ctype=} {inter=}")
            bpp = 3 if ctype == 2 else 4
        elif kind == b"IDAT":
            idat += body
    raw = zlib.decompress(idat)
    stride = w * bpp
    prev = bytearray(stride)
    rows = []
    i = 0
    for _ in range(h):
        f = raw[i]
        line = bytearray(raw[i + 1:i + 1 + stride])
        i += 1 + stride
        if f:
            for x in range(stride):
                a = line[x - bpp] if x >= bpp else 0
                b = prev[x]
                c = prev[x - bpp] if x >= bpp else 0
                if f == 1:
                    line[x] = (line[x] + a) & 255
                elif f == 2:
                    line[x] = (line[x] + b) & 255
                elif f == 3:
                    line[x] = (line[x] + ((a + b) >> 1)) & 255
                elif f == 4:
                    p = a + b - c
                    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                    line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(bytes(line) if bpp == 3 else bytes(v for j, v in enumerate(line) if j % 4 != 3))
        prev = line
    return w, h, rows


def lit(row):
    return sum(1 for x in range(0, len(row), 3) if row[x] or row[x + 1] or row[x + 2])


def bands(path):
    """Return the size, the bands (kind, top, bottom, left, right, sha256), and the rows."""
    w, h, rows = decode(path)
    out, start = [], None
    for y in range(h + 1):
        on = y < h and any(rows[y])
        if on and start is None:
            start = y
        elif not on and start is not None:
            top, bottom = start, y - 1
            cols = [x for yy in range(top, bottom + 1) for x in range(w)
                    if any(rows[yy][3 * x:3 * x + 3])]
            kind = "bar" if lit(rows[top]) >= 600 else "text"
            digest = hashlib.sha256(b"".join(rows[top:bottom + 1])).hexdigest()
            out.append((kind, top, bottom, min(cols), max(cols), digest))
            start = None
    return (w, h), out, rows


def show(path, size, found):
    print(f"{path} {size[0]}x{size[1]}")
    for kind, top, bottom, left, right, digest in found:
        print(f"  {kind} rows {top}-{bottom} cols {left}-{right} sha256 {digest}")


def compare(a, b):
    size_a, found_a, rows_a = bands(a)
    size_b, found_b, rows_b = bands(b)
    show(a, size_a, found_a)
    show(b, size_b, found_b)
    text_a = [x for x in found_a if x[0] == "text"]
    text_b = [x for x in found_b if x[0] == "text"]
    same = size_a == size_b and text_a == text_b
    if not same and size_a == size_b:
        for band in text_a + text_b:
            _, top, bottom, left, right, _ = band
            diff = sum(1 for y in range(top, bottom + 1) for x in range(3 * left, 3 * right + 3, 3)
                       if rows_a[y][x:x + 3] != rows_b[y][x:x + 3])
            print(f"  rows {top}-{bottom} cols {left}-{right}: {diff} pixels differ")
    print("text bands equal" if same else "text bands differ")
    return 0 if same else 1


def ts(text):
    return datetime.datetime.fromisoformat(text).timestamp()


def iso(t):
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).isoformat(timespec="milliseconds")


def tftp_lines(log):
    out = []
    with open(log, encoding="utf-8", errors="replace") as lines:
        for line in lines:
            m = LINE.match(line.rstrip("\n"))
            if not m:
                continue
            t, ev, client, rest = m.groups()
            f = re.search(r" file=(\S+)", rest)
            out.append({"t": ts(t), "ev": ev, "client": client, "file": f.group(1) if f else "",
                        "rrq": ev == "tftp-received" and " kind=RRQ" in rest,
                        "notfound": ev == "tftp-sent" and " kind=ERROR" in rest,
                        "done": ev == "transfer-finished",
                        "complete": ev == "transfer-finished" and "outcome=complete" in rest,
                        "blksize": "blksize=" in rest})
    return out


def discovers(log):
    """Times of the DHCP DISCOVER lines the prototype logged, as (time, mac)."""
    out = []
    with open(log, encoding="utf-8", errors="replace") as lines:
        for line in lines:
            m = re.match(r"^(\S+) dhcp-received .*? type=DISCOVER .*?mac=(\S+)", line)
            if m:
                out.append((ts(m.group(1)), m.group(2)))
    return out


def frames(shots):
    out = []
    with open(os.path.join(shots, "shots.tsv"), encoding="utf-8") as tsv:
        rows = [line.rstrip("\n").split("\t") for line in tsv]
    for p in rows:
        if not p or p[0] == "n":
            continue
        path = os.path.join(shots, f"{int(p[0]):04d}.png")
        if not os.path.exists(path):
            out.append({"n": int(p[0]), "path": path, "reason": p[3], "missing": True})
            continue
        size, found, _ = bands(path)
        text = tuple(b for b in found if b[0] == "text")
        tid = hashlib.sha256(repr((size, text)).encode()).hexdigest()[:12]
        out.append({"n": int(p[0]), "path": path, "reason": p[3], "missing": False,
                    "t": os.stat(path).st_mtime, "black": not found, "tid": tid,
                    "bar": any(b[0] == "bar" for b in found), "size": size, "text": text})
    return out


def last_line_before(lines, t):
    prev = None
    for ln in lines:
        if ln["t"] > t:
            break
        prev = ln
    if prev is None:
        return "-"
    kind = "RRQ" if prev["rrq"] else ("not-found" if prev["notfound"] else prev["ev"])
    return f"{kind} {prev['file'] or prev['client']}"


def segments(fr):
    """Runs of consecutive frames with the same (black, text set)."""
    out, seg = [], None
    for f in fr + [None]:
        key = None if f is None or f["missing"] else (f["black"], f["tid"])
        if seg and (f is None or key != seg["key"]):
            out.append(seg)
            seg = None
        if f is None or f["missing"]:
            continue
        if seg is None:
            seg = {"key": key, "a": f, "b": f, "count": 1}
        else:
            seg["b"], seg["count"] = f, seg["count"] + 1
    return out


def report(log, shots):
    lines = tftp_lines(log)
    fr = frames(shots)
    print("n\ttime\treason\tblack\ttext_set\tbar\tlast_tftp_line")
    for f in fr:
        if f["missing"]:
            print(f"{f['n']}\t-\t{f['reason']}\tMISSING")
            continue
        print(f"{f['n']}\t{iso(f['t'])}\t{f['reason']}\t{'black' if f['black'] else '-'}\t"
              f"{f['tid']}\t{'bar' if f['bar'] else '-'}\t{last_line_before(lines, f['t'])}")
    print("## segments: first-last frames, times, text-band set")
    for seg in segments(fr):
        print(f"{seg['a']['n']:04d}-{seg['b']['n']:04d} {iso(seg['a']['t'])} to {iso(seg['b']['t'])} "
              f"{'black' if seg['key'][0] else 'text_set=' + seg['key'][1]} frames={seg['count']}")
    return 0


def store_done_at(lines):
    return next((ln["t"] for ln in lines if ln["complete"]
                 and re.search(r"\\boot\\(uefi|bios)\.bcd$", ln["file"], re.I)), None)


def rediscover_at(log, lines):
    """The first DISCOVER after the store's complete transfer, or None."""
    sd = store_done_at(lines)
    if sd is None:
        return None
    return next((t for t, _ in discovers(log) if t > sd), None)


def windows(lines, again=None):
    """The hold and the boot.wim window, as (start, end) times or None.
    again: the time of a DISCOVER after the store (PXE started again), or None."""
    store_done = store_done_at(lines)
    wim_rrq = next((ln["t"] for ln in lines if ln["rrq"] and ln["blksize"]
                    and ln["file"].lower().endswith("boot.wim")), None)
    wim_end = None
    if wim_rrq is not None:
        wim_end = next((ln["t"] for ln in lines if ln["complete"] and ln["t"] >= wim_rrq
                        and ln["file"].lower().endswith("boot.wim")), None)
    hold = None
    if store_done is not None:
        limit = min(x for x in (wim_rrq, again, float("inf")) if x is not None)
        open_clients = set()
        prev_t = None
        best = None
        for ln in lines:
            if ln["t"] < store_done:
                continue
            if ln["t"] > limit:
                break
            if prev_t is not None and not open_clients and ln["t"] - prev_t >= 3:
                if best is None or ln["t"] - prev_t > best[1] - best[0]:
                    best = (prev_t, ln["t"])
            if ln["rrq"]:
                open_clients.add(ln["client"])
            elif ln["notfound"] or ln["done"]:
                open_clients.discard(ln["client"])
            prev_t = ln["t"]
        # With no boot.wim RRQ (an error, or a menu that waits for a key), the
        # screen after the last TFTP line is the hold, up to a new DISCOVER.
        if wim_rrq is None and prev_t is not None and not open_clients:
            best = (prev_t, again if again is not None else float("inf"))
        hold = best
    loading = (wim_rrq, wim_end) if wim_rrq is not None and wim_end is not None else None
    return hold, loading


def fonts_before(lines, t):
    return sorted({ln["file"].replace("/", "\\").rsplit("\\", 1)[-1].lower() for ln in lines
                   if ln["complete"] and ln["t"] <= t
                   and ("\\fonts\\" in ln["file"].lower() or ln["file"].lower().endswith(".ttf"))})


def pick(fr, a, b):
    for f in fr:
        if not f["missing"] and not f["black"] and a + 1 <= f["t"] < b:
            return f
    return None


def segment_of(fr, f):
    good = [x for x in fr if not x["missing"]]
    i = good.index(f)
    key = (f["black"], f["tid"])
    a = i
    while a > 0 and (good[a - 1]["black"], good[a - 1]["tid"]) == key:
        a -= 1
    b = i
    while b + 1 < len(good) and (good[b + 1]["black"], good[b + 1]["tid"]) == key:
        b += 1
    return good[a:b + 1]


def safe(name):
    return re.sub(r"[^a-z0-9_]", "_", name.lower().removesuffix(".ttf"))


def selection(log, shots, hold_name="hold"):
    lines = tftp_lines(log)
    fr = frames(shots)
    again = rediscover_at(log, lines)
    hold, loading = windows(lines, again)
    picks = []
    if hold:
        f = pick(fr, *hold)
        end = "log end" if hold[1] == float("inf") else iso(hold[1])
        picks.append((hold_name, f, f"gap {iso(hold[0])} to {end} ({hold[1] - hold[0]:.3f} s)"))
    else:
        picks.append((hold_name, None, "no gap of 3 s or more after the store"))
    if loading:
        picks.append(("loading-files", pick(fr, *loading), f"boot.wim {iso(loading[0])} to {iso(loading[1])}"))
    else:
        picks.append(("loading-files", None, "no complete boot.wim transfer"))
    if not any("unlocktoken" in ln["file"].lower() for ln in lines if ln["rrq"]):
        good = [f for f in fr if not f["missing"]]
        note = "no UnlockToken request"
        if again is not None:
            good = [f for f in good if f["t"] < again]
            note += f", frames before the DISCOVER at {iso(again)} (PXE started again)"
        lit_frames = [f for f in good if not f["black"]]
        f = (lit_frames or good or [None])[-1]
        picks.append(("last-screen", f, note + ("" if lit_frames else ", every frame black")))
    chosen = [f for _, f, _ in picks if f is not None]
    done = {}
    for ln in lines:
        if ln["complete"] and ("\\fonts\\" in ln["file"].lower() or ln["file"].lower().endswith(".ttf")):
            b = ln["file"].replace("/", "\\").rsplit("\\", 1)[-1].lower()
            if b != "wgl4_boot.ttf" and b not in done:
                done[b] = ln["t"]
    for b, tc in done.items():
        f0 = next((f for f in fr if not f["missing"] and not f["black"] and f["t"] >= tc + 1), None)
        if f0 is None:
            picks.append((f"font-{safe(b)}", None, f"no lit frame from 1 s after {b} completed at {iso(tc)}"))
            continue
        if any(c in segment_of(fr, f0) for c in chosen):
            continue
        picks.append((f"font-{safe(b)}", f0, f"first lit frame from 1 s after {b} completed at {iso(tc)}"))
        chosen.append(f0)
    return lines, fr, picks


def select(log, shots, hold_name="hold"):
    lines, fr, picks = selection(log, shots, hold_name)
    for screen, f, note in picks:
        if f is None:
            print(f"NONE {screen} {note}")
        else:
            print(f"SELECT {screen} {f['path']} {iso(f['t'])} fonts={','.join(fonts_before(lines, f['t'])) or 'none'} "
                  f"text_set={f['tid']} {note}")
    good = [f for f in fr if not f["missing"]]
    last = next((f for f in reversed(good) if f["reason"] == "last"), good[-1] if good else None)
    if last is None:
        print("LAST none (no screendump)")
    else:
        print(f"LAST {last['path']} {iso(last['t'])} reason={last['reason']} "
              f"{'black' if last['black'] else 'lit'} text_set={last['tid']} "
              f"fonts={','.join(fonts_before(lines, last['t'])) or 'none'}")
    return 0


def png_chunks(path):
    with open(path, "rb") as f:
        data = f.read()
    kinds, pos = [], 8
    while pos + 8 <= len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        kinds.append(kind.decode("latin-1"))
        pos += 12 + n
    return data[:8] == PNG_MAGIC, kinds


def pngcheck(paths):
    bad = False
    for p in paths:
        magic, kinds = png_chunks(p)
        extra = sorted(set(kinds) - {"IHDR", "IDAT", "IEND"})
        bad |= bool(extra) or not magic
        print(f"{p} chunks={','.join(sorted(set(kinds)))} {'EXTRA ' + ','.join(extra) if extra else 'ok'}"
              f"{'' if magic else ' NOT-PNG'}")
    return 1 if bad else 0


def main(a):
    sys.dont_write_bytecode = True
    if len(a) == 3 and a[0] == "report":
        return report(a[1], a[2])
    if len(a) in (3, 4) and a[0] == "select":
        return select(*a[1:])
    if len(a) == 3 and a[0] == "compare":
        return compare(a[1], a[2])
    if len(a) >= 2 and a[0] == "pngcheck":
        return pngcheck(a[1:])
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

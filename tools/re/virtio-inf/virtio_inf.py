#!/usr/bin/env python3
"""Helpers for reproduce.sh. Run as: python3 -I virtio_inf.py <command> ...

Commands:
  catalog <products.xml> <file-name-part>
      Print the FilePath, FileName, Size, and Sha1 of the one en-us x64 ESD in the
      Media Creation Tool catalog whose FileName holds <file-name-part>, tab separated.
  images <wim>
      Print each image in the WIM's XML as index, EDITIONID, INSTALLATIONTYPE,
      version, ARCH, and NAME, tab separated. A missing value prints as -.
  select <wim> <edition/installation-type> ...
      Print the index of each image that matches one of the pairs, one per line.
      A * matches any value. Fail when a pair matches no image.
  inf-paths <wim-listing> <index> ...
      Print the path of every .inf file in the chosen images, as 7-Zip names it,
      one per line.
  check-unpacked <list> <files-dir> <wim-label> <index>
      Fail when the .inf files under <files-dir> are not the paths in <list>, the
      output of inf-paths for one image, that 7-Zip unpacked into <files-dir>.
  scan <files-dir> <out-dir> <name> <wim-label> <index>
      Read every .inf file under <files-dir>, which holds the files that inf-paths
      named for one image, unpacked at those paths. Append the matches to
      <out-dir>/<name>-virtio.tsv and the counts to <out-dir>/<name>-summary.txt.
"""
import re
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import NamedTuple

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "full-os"))

from full_os_dlls import parse_listing, wim_xml  # noqa: E402

# 7-Zip prefixes each path with the image index when a WIM holds more than one image.
INF_PATH = re.compile(r"^(?:([0-9]+)/)?(.+\.inf)$", re.I)
INF_FOLDER = re.compile(r"^Windows/INF/", re.I)
DRIVER_STORE = re.compile(r"^Windows/System32/DriverStore/FileRepository/", re.I)
# The hardware IDs and the vendor-specific compatible IDs of a virtio PCI device
# start with PCI\VEN_1AF4.
VIRTIO_ID = re.compile(r"PCI\\VEN_1AF4[^\s,;\"]*", re.I)
# The class-code compatible IDs, PCI\CC_ccss and PCI\CC_ccsspp, carry no vendor. QEMU
# gives virtio-blk-pci class 0x0100 and virtio-net-pci class 0x0200, so this matches
# PCI\CC_0100 and PCI\CC_0200 with any programming interface.
CLASS_ID = re.compile(r"PCI\\CC_0[12]00(?:[0-9A-F]{2})?(?![0-9A-F])[^\s,;\"]*", re.I)
# A wider net: the vendor ID with any bus prefix, or 1AF4 as the subsystem vendor.
VIRTIO_WIDE = re.compile(r"VEN_1AF4|SUBSYS_[0-9A-F]{4}1AF4", re.I)
# A control: the Intel 82540EM (e1000) ID, which QEMU's e1000 device reports.
# A count above zero shows that the search decoded the INF files it read.
CONTROL_ID = re.compile(r"PCI\\VEN_8086&DEV_100E", re.I)


class Image(NamedTuple):
    index: int
    edition: str
    installation_type: str
    version: str
    arch: str
    name: str


def images(root: ET.Element) -> list[Image]:
    found = []
    for img in root.findall("IMAGE"):
        parts = [img.findtext(f"WINDOWS/VERSION/{t}") for t in ("MAJOR", "MINOR", "BUILD", "SPBUILD")]
        found.append(
            Image(
                int(img.get("INDEX", "0")),
                img.findtext("WINDOWS/EDITIONID") or "-",
                img.findtext("WINDOWS/INSTALLATIONTYPE") or "-",
                ".".join(parts) if all(parts) else "-",
                img.findtext("WINDOWS/ARCH") or "-",
                img.findtext("NAME") or "-",
            )
        )
    if not found:
        raise ValueError("the WIM XML lists no image")
    return found


def select(found: list[Image], pairs: list[str]) -> list[int]:
    chosen: list[int] = []
    for pair in pairs:
        edition, sep, kind = pair.partition("/")
        if not sep:
            raise ValueError(f"{pair!r} is not <edition>/<installation-type>")
        hits = [
            img.index
            for img in found
            if edition in ("*", img.edition) and kind in ("*", img.installation_type)
        ]
        if not hits:
            raise ValueError(f"no image matches {pair!r}")
        chosen += [i for i in hits if i not in chosen]
    return sorted(chosen)


def catalog_esd(xml_text: str, name_part: str) -> dict[str, str]:
    files: dict[str, dict[str, str]] = {}
    for node in ET.fromstring(xml_text).iter("File"):
        fields = {child.tag: (child.text or "").strip() for child in node}
        if fields.get("LanguageCode") != "en-us" or fields.get("Architecture") != "x64":
            continue
        if name_part in fields.get("FileName", ""):
            files.setdefault(fields["FilePath"], fields)
    if len(files) != 1:
        raise ValueError(f"{len(files)} en-us x64 files in the catalog hold {name_part!r}, expected 1")
    return next(iter(files.values()))


def inf_paths(entries: list[tuple[str, bool]], indexes: list[int]) -> list[str]:
    """Return the .inf files of the chosen images. A WIM with one image has no index prefix."""
    paths = []
    for path, folder in entries:
        if folder or path.startswith("["):
            continue
        m = INF_PATH.match(path.replace("\\", "/"))
        if not m:
            continue
        index = indexes[0] if m.group(1) is None and len(indexes) == 1 else m.group(1)
        if index is None:
            raise ValueError(f"path {path!r} names no image, but more than one was chosen")
        if int(index) in indexes:
            paths.append(path)
    return paths


def unpacked_mismatch(listed: list[str], files_dir: Path) -> str | None:
    """Compare the .inf files under files_dir with the paths that inf-paths listed.

    7-Zip exits with code 0 when a listed name is not in the archive, so a missed
    file only shows on disk. Return None when the folder holds each listed path as
    a file and no other .inf file, and else a message that names the first
    missing or extra path.
    """
    unpacked = {
        p.relative_to(files_dir).as_posix()
        for p in files_dir.rglob("*")
        if p.is_file() and p.name.lower().endswith(".inf")
    }
    if len(listed) == len(unpacked) and set(listed) == unpacked:
        return None
    counts = f"{len(listed)} .inf paths listed, {len(unpacked)} .inf files unpacked"
    missing = sorted(set(listed) - unpacked)
    extra = sorted(unpacked - set(listed))
    if missing:
        return f"{counts}, {len(missing)} missing, first {missing[0]!r}"
    if extra:
        return f"{counts}, {len(extra)} not listed, first {extra[0]!r}"
    return f"{counts}, the list names a path more than once"


def is_delta(data: bytes) -> bool:
    """Tell whether the file holds a PA30 or PA31 delta, not INF text.

    Component store folders under Windows/WinSxS hold deltas in subfolders such as r.
    Such a delta starts with PA30 or PA31, after a 4-byte checksum or without one.
    """
    return data[:4] in (b"PA30", b"PA31") or data[4:8] in (b"PA30", b"PA31")


def decode_inf(data: bytes) -> tuple[str, str]:
    """Decode INF text. Return the text and the encoding the bytes were read as."""
    if data.startswith(b"\xff\xfe"):
        return data[2:].decode("utf-16-le", errors="replace"), "utf-16-le"
    if data.startswith(b"\xfe\xff"):
        return data[2:].decode("utf-16-be", errors="replace"), "utf-16-be"
    if data.startswith(b"\xef\xbb\xbf"):
        return data[3:].decode("utf-8", errors="replace"), "utf-8"
    # UTF-16 text with no byte order mark puts a zero byte beside each ASCII byte.
    if len(data) >= 2 and len(data) % 2 == 0 and data[1::2].count(0) > len(data) // 4:
        return data.decode("utf-16-le", errors="replace"), "utf-16-le"
    # Any 8-bit code page keeps ASCII as is, and the IDs are ASCII.
    return data.decode("latin-1"), "8-bit"


def folder_of(rel: str) -> str:
    if INF_FOLDER.match(rel):
        return "inf"
    if DRIVER_STORE.match(rel):
        return "driverstore"
    return "other"


def scan(files_dir: Path, index: int) -> tuple[dict[str, int], dict[str, int], list[tuple[str, str, str]]]:
    """Return INF counts by folder and by encoding, and the matches of one image.

    The counts by folder also hold "control", the INFs that name the control ID.
    The counts by encoding hold "delta_<folder>" for the deltas, which it does not read,
    and "delta_unmatched" for the deltas whose file name names no INF that it read.

    7-Zip puts the files of a WIM with more than one image under a folder named
    after the image index. The paths this returns leave that folder out.
    """
    counts: dict[str, int] = {}
    encodings: dict[str, int] = {}
    matches: list[tuple[str, str, str]] = []
    prefix = f"{index}/"
    read_names: set[str] = set()
    delta_names: list[str] = []
    for f in sorted(p for p in files_dir.rglob("*") if p.is_file()):
        rel = f.relative_to(files_dir).as_posix()
        if not rel.lower().endswith(".inf"):
            continue
        rel = rel.removeprefix(prefix)
        folder = folder_of(rel)
        counts[folder] = counts.get(folder, 0) + 1
        data = f.read_bytes()
        if is_delta(data):
            encodings[f"delta_{folder}"] = encodings.get(f"delta_{folder}", 0) + 1
            delta_names.append(f.name.lower())
            continue
        read_names.add(f.name.lower())
        text, encoding = decode_inf(data)
        encodings[encoding] = encodings.get(encoding, 0) + 1
        if CONTROL_ID.search(text):
            counts["control"] = counts.get("control", 0) + 1
        ids = sorted({x.upper() for x in VIRTIO_ID.findall(text)})
        for hw in ids:
            matches.append((rel, "pci_ven_1af4", hw))
        for cc in sorted({x.upper() for x in CLASS_ID.findall(text)}):
            matches.append((rel, "pci_cc_class", cc))
        if not ids:
            for line in text.splitlines():
                if VIRTIO_WIDE.search(line):
                    matches.append((rel, "wide", line.strip()[:200]))
    encodings["delta_unmatched"] = sum(1 for n in delta_names if n not in read_names)
    return counts, encodings, matches


def cmd_scan(files_dir: Path, out: Path, name: str, label: str, index: int) -> None:
    counts, encodings, matches = scan(files_dir, index)
    out.mkdir(parents=True, exist_ok=True)
    tsv = out / f"{name}-virtio.tsv"
    new = not tsv.exists()
    with tsv.open("a", encoding="utf-8", newline="\n") as f:
        if new:
            f.write("wim\timage\tpath\tkind\tmatch\n")
        for path, kind, text in matches:
            f.write(f"{label}\t{index}\t{path}\t{kind}\t{text}\n")
    key = f"{label}_image_{index}"
    hits = {p for p, k, _ in matches if k == "pci_ven_1af4"}
    wide = {p for p, k, _ in matches if k == "wide"}
    classes = {p for p, k, _ in matches if k == "pci_cc_class"}
    with (out / f"{name}-summary.txt").open("a", encoding="utf-8", newline="\n") as f:
        f.write(f"{key}_inf_files: {sum(n for k, n in counts.items() if k != 'control')}\n")
        for folder in ("inf", "driverstore", "other"):
            f.write(f"{key}_inf_files_{folder}: {counts.get(folder, 0)}\n")
        for enc in ("utf-16-le", "utf-16-be", "utf-8", "8-bit"):
            f.write(f"{key}_inf_files_read_as_{enc}: {encodings.get(enc, 0)}\n")
        for folder in ("inf", "driverstore", "other"):
            f.write(f"{key}_inf_files_{folder}_deltas_not_read: {encodings.get(f'delta_{folder}', 0)}\n")
        f.write(f"{key}_deltas_whose_name_no_read_inf_has: {encodings['delta_unmatched']}\n")
        f.write(f"{key}_infs_naming_pci_ven_1af4: {len(hits)}\n")
        f.write(f"{key}_infs_with_only_a_wide_match: {len(wide)}\n")
        f.write(f"{key}_infs_naming_pci_cc_0100_or_0200: {len(classes)}\n")
        f.write(f"{key}_infs_naming_control_pci_ven_8086_dev_100e: {counts.get('control', 0)}\n")


def main(argv: list[str]) -> None:
    if len(argv) < 3:
        raise SystemExit(__doc__)
    cmd, args = argv[1], argv[2:]
    if cmd == "catalog" and len(args) == 2:
        fields = catalog_esd(Path(args[0]).read_text(encoding="utf-8"), args[1])
        print("\t".join(fields.get(k, "") for k in ("FilePath", "FileName", "Size", "Sha1")))
    elif cmd == "images" and len(args) == 1:
        for img in images(wim_xml(Path(args[0]))):
            print("\t".join(str(v) for v in img))
    elif cmd == "select" and len(args) >= 2:
        for index in select(images(wim_xml(Path(args[0]))), args[1:]):
            print(index)
    elif cmd == "inf-paths" and len(args) >= 2:
        entries = parse_listing(Path(args[0]).read_text(encoding="utf-8", errors="replace"))
        for path in inf_paths(entries, [int(a) for a in args[1:]]):
            print(path)
    elif cmd == "check-unpacked" and len(args) == 4:
        listed = Path(args[0]).read_text(encoding="utf-8").splitlines()
        problem = unpacked_mismatch(listed, Path(args[1]))
        if problem:
            sys.exit(f"virtio_inf.py: {args[2]} image {args[3]}: {problem}")
    elif cmd == "scan" and len(args) == 5:
        cmd_scan(Path(args[0]), Path(args[1]), args[2], args[3], int(args[4]))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    try:
        main(sys.argv)
    except (ValueError, KeyError, struct.error, OSError, ET.ParseError) as e:
        sys.exit(f"virtio_inf.py: {type(e).__name__}: {e}")

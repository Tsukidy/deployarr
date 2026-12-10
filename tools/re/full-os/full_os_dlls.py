#!/usr/bin/env python3
"""Helpers for reproduce.sh. Run as: python3 -I full_os_dlls.py <command> ...

Commands:
  schema-paths <install.wim> <wim-listing>
      Print the path of Windows/System32/apisetschema.dll in each image, one per line.
  build <install.wim> <wim-listing> <files-dir> <out-dir> <list-name> [key=value ...]
      Write <list-name>-x64-dlls.txt, the names that every image of the WIM has,
      and the other outputs, to <out-dir>. <files-dir> holds the apisetschema.dll
      files that schema-paths named, unpacked at those paths.
"""
import re
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import NamedTuple

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "winpe"))

from winpe_dlls import ApiSetSchema, apiset_section, parse_apiset_section  # noqa: E402

LIST_NAME = re.compile(r"[a-z0-9][a-z0-9.-]*")
# 7-Zip prefixes each path with the image index when a WIM holds more than one image.
SYSTEM32_FILE = re.compile(r"^(?:([0-9]+)[\\/])?Windows[\\/]System32[\\/]([^\\/]+)$", re.I)
MODULE = re.compile(r"\.(?:dll|drv)$", re.I)


class Image(NamedTuple):
    index: int
    name: str
    edition: str
    installation_type: str
    version: str
    arch: str


def wim_xml(wim: Path) -> ET.Element:
    """Read the XML data that the WIM header points to."""
    with wim.open("rb") as f:
        header = f.read(208)
        if header[:8] != b"MSWIM\0\0\0":
            raise ValueError(f"{wim} is not a WIM file")
        size = int.from_bytes(header[0x48:0x4F], "little")
        (offset,) = struct.unpack_from("<Q", header, 0x50)
        f.seek(offset)
        data = f.read(size)
    if len(data) != size:
        raise ValueError("the WIM XML data ends early")
    return ET.fromstring(data.decode("utf-16"))


def parse_listing(text: str) -> list[tuple[str, bool]]:
    _, _, body = text.partition("\n----------\n")
    entries: list[tuple[str, bool]] = []
    for line in body.split("\n"):
        if line.startswith("Path = "):
            entries.append((line[7:], False))
        elif line.startswith("Folder = ") and entries:
            entries[-1] = (entries[-1][0], line[9:] == "+")
    return entries


def images(root: ET.Element) -> list[Image]:
    found = []
    for img in root.findall("IMAGE"):
        ver = ".".join(img.findtext(f"WINDOWS/VERSION/{t}") or "-" for t in ("MAJOR", "MINOR", "BUILD", "SPBUILD"))
        found.append(
            Image(
                int(img.get("INDEX", "0")),
                img.findtext("NAME") or "",
                img.findtext("WINDOWS/EDITIONID") or "",
                img.findtext("WINDOWS/INSTALLATIONTYPE") or "",
                ver,
                img.findtext("WINDOWS/ARCH") or "",
            )
        )
    if not found:
        raise ValueError("the WIM XML lists no image")
    for img in found:
        if img.arch != "9":
            raise ValueError(f"image {img.index} has ARCH {img.arch!r}, expected 9 (x64)")
    return found


def system32_files(entries: list[tuple[str, bool]], indexes: list[int]) -> dict[int, list[str]]:
    """Map each image index to the files at the top of its Windows/System32."""
    files: dict[int, list[str]] = {i: [] for i in indexes}
    for path, folder in entries:
        m = SYSTEM32_FILE.match(path)
        if folder or not m:
            continue
        if m.group(1) is None:
            if len(indexes) != 1:
                raise ValueError(f"path {path!r} names no image, but the WIM holds {len(indexes)}")
            index = indexes[0]
        else:
            index = int(m.group(1))
        if index not in files:
            raise ValueError(f"path {path!r} names image {index}, which the XML lacks")
        files[index].append(m.group(2))
    return files


def schema_paths(entries: list[tuple[str, bool]], indexes: list[int]) -> dict[int, str]:
    paths: dict[int, str] = {}
    for path, folder in entries:
        m = SYSTEM32_FILE.match(path)
        if folder or not m or m.group(2).lower() != "apisetschema.dll":
            continue
        index = indexes[0] if m.group(1) is None else int(m.group(1))
        if index in paths:
            raise ValueError(f"image {index} holds two apisetschema.dll files")
        paths[index] = path
    missing = [i for i in indexes if i not in paths]
    if missing:
        raise ValueError(f"images {missing} hold no Windows/System32/apisetschema.dll")
    return paths


def hash_table_check(section: bytes, schema: ApiSetSchema) -> tuple[int, int]:
    """Count the hash table values that equal the hash of the hashed name and of the full name.

    The hash is the one the schema's hash factor defines. Each character is lower-cased,
    then hash = hash * factor + character, kept to 32 bits.
    """
    _v, _size, _flags, count, _entry_off, hash_off, factor = struct.unpack_from("<7I", section, 0)

    def name_hash(name: str) -> int:
        h = 0
        for unit in name.lower().encode("utf-16-le")[::2]:
            h = (h * factor + unit) & 0xFFFFFFFF
        return h

    prefix = full = 0
    for i in range(count):
        value, index = struct.unpack_from("<2I", section, hash_off + 8 * i)
        entry = schema.entries[index]
        prefix += value == name_hash(entry.hashed_name)
        full += value == name_hash(entry.name)
    return prefix, full


def cut_at_last_hyphen(name: str) -> str:
    return name[: name.rfind("-")]


def cmd_build(wim: Path, listing: Path, files_dir: Path, out: Path, list_name: str, facts: list[str]) -> None:
    if not LIST_NAME.fullmatch(list_name):
        raise ValueError(f"unexpected list name {list_name!r}")
    entries = parse_listing(listing.read_text(encoding="utf-8", errors="replace"))
    imgs = images(wim_xml(wim))
    indexes = [img.index for img in imgs]
    files = system32_files(entries, indexes)
    schemas = schema_paths(entries, indexes)

    summary: list[tuple[str, str]] = [tuple(f.split("=", 1)) for f in facts]  # type: ignore[misc]
    summary.append(("image_count", str(len(imgs))))
    per_image: dict[int, set[str]] = {}
    modules_per_image: dict[int, set[str]] = {}
    schema_bytes: dict[int, bytes] = {}
    apiset_rows: list[str] = ["image\tname\thashed_name\tdefault_host\tresolvable"]
    for img in imgs:
        modules = {n.lower() for n in files[img.index] if MODULE.search(n)}
        section = apiset_section((files_dir / schemas[img.index]).read_bytes())
        schema_bytes[img.index] = section
        schema = parse_apiset_section(section)
        bad = [s.name for s in schema.entries if not s.name.startswith(("api-", "ext-"))]
        if bad:
            raise ValueError(f"unexpected API set names: {bad[:5]}")
        ends_at_hyphen = sum(s.hashed_name == cut_at_last_hyphen(s.name) for s in schema.entries)
        prefix_hashes, full_hashes = hash_table_check(section, schema)
        ok = {s.name.lower() for s in schema.entries if s.resolvable(modules)}
        for s in schema.entries:
            apiset_rows.append(
                "\t".join(
                    (str(img.index), s.name, s.hashed_name, s.default_host or "", "yes" if s.name.lower() in ok else "no")
                )
            )
        modules_per_image[img.index] = modules
        per_image[img.index] = modules | {f"{n}.dll" for n in ok}
        p = f"image_{img.index}"
        summary += [
            (f"{p}_name", img.name),
            (f"{p}_editionid", img.edition),
            (f"{p}_installationtype", img.installation_type),
            (f"{p}_version", img.version),
            (f"{p}_system32_module_count", str(len(modules))),
            (f"{p}_apiset_schema_version", str(schema.version)),
            (f"{p}_apiset_entry_count", str(len(schema.entries))),
            (f"{p}_apiset_api_count", str(sum(s.name.startswith("api-") for s in schema.entries))),
            (f"{p}_apiset_ext_count", str(sum(s.name.startswith("ext-") for s in schema.entries))),
            (f"{p}_apisets_resolvable", str(len(ok))),
            (f"{p}_apiset_hashed_length_ends_at_last_hyphen", str(ends_at_hyphen)),
            (f"{p}_apiset_hash_values_of_hashed_name", str(prefix_hashes)),
            (f"{p}_apiset_hash_values_of_full_name", str(full_hashes)),
            (f"{p}_list_count", str(len(per_image[img.index]))),
        ]

    first = schema_bytes[indexes[0]]
    summary.append(("apiset_sections_identical", "yes" if all(b == first for b in schema_bytes.values()) else "no"))
    names = sorted(set.intersection(*per_image.values()))
    modules = sorted(set.intersection(*modules_per_image.values()))
    union = set.union(*per_image.values())
    summary += [
        ("system32_modules_in_every_image", str(len(modules))),
        ("names_in_every_image", str(len(names))),
        ("names_in_some_images_only", str(len(union) - len(names))),
    ]

    out.mkdir(parents=True, exist_ok=True)
    (out / f"{list_name}-x64-dlls.txt").write_text("".join(f"{n}\n" for n in names), encoding="utf-8", newline="\n")
    (out / f"{list_name}-apisets.tsv").write_text("\n".join(apiset_rows) + "\n", encoding="utf-8", newline="\n")
    diff = ["name\t" + "\t".join(f"image_{i}" for i in indexes)]
    for n in sorted(union - set(names)):
        diff.append(n + "\t" + "\t".join("yes" if n in per_image[i] else "no" for i in indexes))
    (out / f"{list_name}-image-differences.tsv").write_text("\n".join(diff) + "\n", encoding="utf-8", newline="\n")
    (out / f"{list_name}-summary.txt").write_text(
        "".join(f"{k}: {v}\n" for k, v in summary), encoding="utf-8", newline="\n"
    )


def main(argv: list[str]) -> None:
    if len(argv) < 3:
        raise SystemExit(__doc__)
    cmd, args = argv[1], argv[2:]
    if cmd == "schema-paths":
        entries = parse_listing(Path(args[1]).read_text(encoding="utf-8", errors="replace"))
        indexes = [img.index for img in images(wim_xml(Path(args[0])))]
        for path in schema_paths(entries, indexes).values():
            print(path)
    elif cmd == "build" and len(args) >= 5:
        cmd_build(Path(args[0]), Path(args[1]), Path(args[2]), Path(args[3]), args[4], args[5:])
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    try:
        main(sys.argv)
    except (ValueError, KeyError, struct.error, OSError) as e:
        sys.exit(f"full_os_dlls.py: {type(e).__name__}: {e}")

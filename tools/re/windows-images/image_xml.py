"""Print the XML values of the Windows images in Supported Windows releases.

Usage: python3 -I image_xml.py <workdir> [--iso <link>]

For each source in SOURCES, the script finds each WIM or ESD and requests only
the 256 KiB blocks that hold its 208-byte header and its XML data, through HTTP
range requests. It finds a WIM inside an ISO with pycdlib, which reads the
blocks that hold the ISO's UDF structures. It downloads the two Media Creation
Tool catalog CABs into <workdir> and unpacks them there with 7z. It writes
nothing else.

With --iso, it reads only the ISO at <link>, such as a download link that a
person copied from Microsoft's Windows 10 download page, and skips CATALOGS and ISOS.

It prints the URL each link resolved to, the file size, the hashes the catalog
gives, and the ETag and Last-Modified headers. It checks no hash of a whole file.

Needs: Python 3.10 or later, pycdlib 1.14.0, and 7z.
"""

from __future__ import annotations

import datetime
import importlib.metadata
import os
import platform
import struct
import subprocess
import sys
import urllib.request
import xml.etree.ElementTree as ET
from dataclasses import dataclass

import pycdlib

# The Media Creation Tool catalogs: Windows 10 22H2 and Windows 11 24H2.
CATALOGS = [
    ("Windows 10 22H2 ESD", "https://go.microsoft.com/fwlink/?linkid=841361"),
    ("Windows 11 24H2 ESD", "https://go.microsoft.com/fwlink/?linkid=2156292"),
]
CATALOG_LANGUAGE = "en-us"
CATALOG_ARCH = "x64"

# The English evaluation ISOs, and the WIMs to read in each.
ISOS = [
    ("Windows Server 2016 evaluation ISO", "https://go.microsoft.com/fwlink/p/?LinkID=2195174"),
    ("Windows Server 2025 evaluation ISO", "https://go.microsoft.com/fwlink/?linkid=2293312"),
]
ISO_WIMS = ["/sources/install.wim", "/sources/boot.wim"]

WIM_MAGIC = b"MSWIM\0\0\0"
WIM_HEADER_SIZE = 208
XML_RESHDR_OFFSET = 72
BLOCK = 256 * 1024
USER_AGENT = "deployarr-image-xml/1"


def die(msg: str) -> None:
    sys.exit(msg)


def request(url: str, start: int | None = None, length: int | None = None):
    headers = {"User-Agent": USER_AGENT}
    if start is not None:
        end = "" if length is None else str(start + length - 1)
        headers["Range"] = f"bytes={start}-{end}"
    return urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=120)


@dataclass
class Remote:
    """What a link resolved to, from a one-byte range request."""

    link: str
    url: str
    size: int
    etag: str
    last_modified: str


def resolve(link: str) -> Remote:
    with request(link, 0, 1) as r:
        if r.status != 206:
            die(f"{link}: expected HTTP 206 for a range request, got {r.status}")
        content_range = r.headers.get("Content-Range", "")
        total = content_range.rpartition("/")[2]
        if not total.isdigit():
            die(f"{link}: no total size in Content-Range {content_range!r}")
        r.read()
        return Remote(
            link=link,
            url=r.url,
            size=int(total),
            etag=r.headers.get("ETag", ""),
            last_modified=r.headers.get("Last-Modified", ""),
        )


class RangeFile:
    """A read-only, seekable file over HTTP range requests, with a block cache."""

    def __init__(self, remote: Remote):
        self.remote = remote
        self.pos = 0
        self.cache: dict[int, bytes] = {}
        self.requests = 0

    def seek(self, offset: int, whence: int = os.SEEK_SET) -> int:
        if whence == os.SEEK_SET:
            self.pos = offset
        elif whence == os.SEEK_CUR:
            self.pos += offset
        elif whence == os.SEEK_END:
            self.pos = self.remote.size + offset
        else:
            raise ValueError(whence)
        return self.pos

    def tell(self) -> int:
        return self.pos

    def _block(self, index: int) -> bytes:
        if index not in self.cache:
            start = index * BLOCK
            length = min(BLOCK, self.remote.size - start)
            self.requests += 1
            with request(self.remote.url, start, length) as r:
                data = r.read()
                if r.status != 206 or len(data) != length:
                    die(f"{self.remote.url}: range {start}+{length} gave HTTP {r.status} and {len(data)} bytes")
            if len(self.cache) > 256:
                self.cache.clear()
            self.cache[index] = data
        return self.cache[index]

    def pread(self, offset: int, size: int) -> bytes:
        size = max(0, min(size, self.remote.size - offset))
        out = bytearray()
        while len(out) < size:
            at = offset + len(out)
            block = self._block(at // BLOCK)
            skip = at % BLOCK
            out += block[skip : skip + size - len(out)]
        return bytes(out)

    def read(self, size: int = -1) -> bytes:
        if size is None or size < 0:
            size = self.remote.size - self.pos
        data = self.pread(self.pos, size)
        self.pos += len(data)
        return data


class Slice:
    """A file inside an ISO, as a list of (offset in file, offset in ISO, length) runs."""

    def __init__(self, base: RangeFile, runs: list[tuple[int, int, int]]):
        self.base = base
        self.runs = runs

    def pread(self, offset: int, size: int) -> bytes:
        out = bytearray()
        for file_off, iso_off, length in self.runs:
            lo = max(offset, file_off)
            hi = min(offset + size, file_off + length)
            if lo < hi:
                out += self.base.pread(iso_off + lo - file_off, hi - lo)
        if len(out) != size:
            die(f"read {offset}+{size} crosses the end of the file")
        return bytes(out)


def extent_types(reader: RangeFile, entry, block_size: int) -> list[int]:
    """Read the extent type of each allocation descriptor from the raw file entry.

    pycdlib 1.14.0 masks the type bits out of a short descriptor's length before
    it keeps them, so the script reads them from the ISO (ECMA-167 4/14.9, 4/14.14).
    """
    raw = reader.pread(entry.orig_extent_loc * block_size, block_size)
    (tag_id,) = struct.unpack_from("<H", raw, 0)
    (icb_flags,) = struct.unpack_from("<H", raw, 34)
    if tag_id == 261:  # File Entry
        ea_at, ad_at = 168, 176
    elif tag_id == 266:  # Extended File Entry
        ea_at, ad_at = 208, 216
    else:
        die(f"file entry tag {tag_id}, expected 261 or 266")
    len_ea, len_ad = struct.unpack_from("<LL", raw, ea_at)
    ad_size = {0: 8, 1: 16}.get(icb_flags & 0x7)
    if ad_size is None:
        die(f"allocation descriptor kind {icb_flags & 0x7}, expected short (0) or long (1)")
    start = ad_at + len_ea
    if start + len_ad > len(raw):
        die("the allocation descriptors run past the file entry's block")
    return [struct.unpack_from("<L", raw, start + i)[0] >> 30 for i in range(0, len_ad, ad_size)]


def udf_runs(
    iso: pycdlib.PyCdlib, reader: RangeFile, path: str, block_size: int
) -> tuple[int, list[tuple[int, int, int]]]:
    """Map a UDF file to its runs in the ISO, from its allocation descriptors."""
    entry = iso.get_record(udf_path=path)
    descs = entry.alloc_descs
    if not descs or entry.inode is None:
        die(f"{path}: no allocation descriptors")
    types = extent_types(reader, entry, block_size)
    if len(types) != len(descs):
        die(f"{path}: {len(types)} raw allocation descriptors, pycdlib parsed {len(descs)}")
    # pycdlib places the inode at the partition start plus the first descriptor's block.
    part_start = entry.inode.extent_location() - descs[0].log_block_num
    runs = []
    file_off = 0
    for d, kind in zip(descs, types):
        if kind != 0:
            die(f"{path}: an allocation descriptor has extent type {kind}, not recorded and allocated (0)")
        # A long descriptor's length keeps the type bits, which are 0 here.
        length = d.extent_length & 0x3FFFFFFF
        runs.append((file_off, (part_start + d.log_block_num) * block_size, length))
        file_off += length
    size = entry.get_data_length()
    if file_off != size:
        die(f"{path}: descriptors cover {file_off} bytes, the file entry gives {size}")
    return size, runs


def parse_reshdr(data: bytes) -> tuple[int, int, int, int]:
    size_and_flags, offset, original = struct.unpack("<QQQ", data)
    return size_and_flags & 0x00FFFFFFFFFFFFFF, size_and_flags >> 56, offset, original


def read_wim_xml(reader, file_size: int) -> tuple[int, ET.Element]:
    header = reader.pread(0, WIM_HEADER_SIZE)
    if header[:8] != WIM_MAGIC:
        die(f"not a WIM: magic {header[:8]!r}")
    (header_size,) = struct.unpack_from("<I", header, 8)
    if header_size != WIM_HEADER_SIZE:
        die(f"WIM header size {header_size}, expected {WIM_HEADER_SIZE}")
    (image_count,) = struct.unpack_from("<I", header, 44)
    size, flags, offset, original = parse_reshdr(header[XML_RESHDR_OFFSET : XML_RESHDR_OFFSET + 24])
    if flags & 0x04:
        die(f"the XML data is compressed (resource flags {flags:#x})")
    if size != original or offset + size > file_size:
        die(f"bad XML resource: size {size}, original {original}, offset {offset}, file {file_size}")
    raw = reader.pread(offset, size)
    text = raw.decode("utf-16")
    return image_count, ET.fromstring(text)


def text(node: ET.Element, path: str) -> str:
    found = node.find(path)
    return "-" if found is None or found.text is None else found.text.strip()


def print_images(image_count: int, root: ET.Element) -> None:
    images = root.findall("IMAGE")
    print(f"  header image count: {image_count}, XML images: {len(images)}")
    print("  index\tINSTALLATIONTYPE\tEDITIONID\tARCH\tversion\tSPBUILD\tSPLEVEL\tNAME")
    for img in images:
        version = ".".join(text(img, f"WINDOWS/VERSION/{k}") for k in ("MAJOR", "MINOR", "BUILD"))
        print(
            "  "
            + "\t".join(
                [
                    img.get("INDEX", "-"),
                    text(img, "WINDOWS/INSTALLATIONTYPE"),
                    text(img, "WINDOWS/EDITIONID"),
                    text(img, "WINDOWS/ARCH"),
                    version,
                    text(img, "WINDOWS/VERSION/SPBUILD"),
                    text(img, "WINDOWS/VERSION/SPLEVEL"),
                    text(img, "NAME"),
                ]
            )
        )


def print_remote(remote: Remote) -> None:
    print(f"  link: {remote.link}")
    print(f"  url: {remote.url}")
    print(f"  size: {remote.size}")
    print(f"  etag: {remote.etag or '-'}")
    print(f"  last-modified: {remote.last_modified or '-'}")


def catalog_files(work: str, label: str, link: str) -> list[dict[str, str]]:
    folder = os.path.join(work, "catalog", link.rpartition("=")[2])
    os.makedirs(folder, exist_ok=True)
    cab = os.path.join(folder, "products.cab")
    with request(link) as r:
        catalog_url = r.url
        data = r.read()
    with open(cab, "wb") as f:
        f.write(data)
    out = os.path.join(folder, "x")
    done = subprocess.run(["7z", "x", "-y", f"-o{out}", cab], capture_output=True, stdin=subprocess.DEVNULL, text=True)
    if done.returncode != 0:
        die(f"7z could not unpack {cab}:\n{done.stdout}{done.stderr}")
    xml_path = os.path.join(out, "products.xml")
    print(f"# {label} catalog")
    print(f"  link: {link}")
    print(f"  url: {catalog_url}")
    print(f"  size: {len(data)}")
    files: dict[str, dict[str, str]] = {}
    for node in ET.parse(xml_path).getroot().iter("File"):
        fields = {child.tag: (child.text or "").strip() for child in node}
        if fields.get("LanguageCode") != CATALOG_LANGUAGE or fields.get("Architecture") != CATALOG_ARCH:
            continue
        files.setdefault(fields["FilePath"], fields)
    if not files:
        die(f"{link}: no {CATALOG_LANGUAGE} {CATALOG_ARCH} file in the catalog")
    print(f"  {CATALOG_LANGUAGE} {CATALOG_ARCH} files: {len(files)}")
    print()
    return list(files.values())


def measure_esd(label: str, fields: dict[str, str]) -> None:
    remote = resolve(fields["FilePath"])
    print(f"# {label} {fields['FileName']}")
    print_remote(remote)
    print(f"  catalog size: {fields.get('Size', '-')}")
    print(f"  catalog sha1: {fields.get('Sha1', '-')}")
    if fields.get("Size") and int(fields["Size"]) != remote.size:
        die(f"{remote.url}: server size {remote.size}, catalog size {fields['Size']}")
    reader = RangeFile(remote)
    print_images(*read_wim_xml(reader, remote.size))
    print()


def measure_iso(label: str, link: str) -> None:
    remote = resolve(link)
    print(f"# {label}")
    print_remote(remote)
    reader = RangeFile(remote)
    iso = pycdlib.PyCdlib()
    iso.open_fp(reader)
    try:
        if not iso.has_udf():
            die(f"{remote.url}: no UDF file system")
        for path in ISO_WIMS:
            size, runs = udf_runs(iso, reader, path, iso.logical_block_size)
            print(f"  {path}: {size} bytes in {len(runs)} extents")
            print_images(*read_wim_xml(Slice(reader, runs), size))
    finally:
        iso.close()
    print()


def main() -> None:
    args = sys.argv[1:]
    if len(args) == 3 and args[1] == "--iso":
        iso_link = args[2]
    elif len(args) == 1:
        iso_link = None
    else:
        die("usage: image_xml.py <workdir> [--iso <link>]")
    work = args[0]
    os.makedirs(work, exist_ok=True)
    print(f"date: {datetime.datetime.now(datetime.timezone.utc):%Y-%m-%d}")
    print(f"python: {platform.python_version()}")
    print(f"pycdlib: {importlib.metadata.version('pycdlib')}")
    print()
    if iso_link is not None:
        measure_iso("ISO from --iso", iso_link)
        return
    for label, link in CATALOGS:
        for fields in catalog_files(work, label, link):
            measure_esd(label, fields)
    for label, link in ISOS:
        measure_iso(label, link)


if __name__ == "__main__":
    main()

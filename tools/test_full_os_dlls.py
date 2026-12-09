"""Tests for tools/re/full-os/full_os_dlls.py, the full-OS module list builder."""

import importlib.util
import struct
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("full_os_dlls", HERE / "re" / "full-os" / "full_os_dlls.py")
assert SPEC is not None and SPEC.loader is not None
full_os_dlls = importlib.util.module_from_spec(SPEC)
sys.modules["full_os_dlls"] = full_os_dlls
SPEC.loader.exec_module(full_os_dlls)


def schema_section(entries: list[tuple[str, int, str]], factor: int = 31, hash_hashed_name: bool = True) -> bytes:
    """Build an API set schema version 6 section.

    Each entry is (name, hashed length in characters, default host). The hash table
    holds the hash of the hashed name, or of the full name when hash_hashed_name is false.
    """
    header_size, entry_size, value_size, hash_size = 28, 24, 20, 8
    count = len(entries)
    entry_off = header_size
    value_off = entry_off + entry_size * count
    hash_off = value_off + value_size * count
    strings = bytearray()
    string_base = hash_off + hash_size * count
    entry_bytes = bytearray()
    value_bytes = bytearray()
    hashes = []
    for i, (name, hashed_len, host) in enumerate(entries):
        name_off = string_base + len(strings)
        strings += name.encode("utf-16-le")
        host_off = string_base + len(strings)
        strings += host.encode("utf-16-le")
        entry_bytes += struct.pack("<6I", 0, name_off, 2 * len(name), 2 * hashed_len, value_off + value_size * i, 1)
        value_bytes += struct.pack("<5I", 0, 0, 0, host_off, 2 * len(host))
        key = name[:hashed_len] if hash_hashed_name else name
        h = 0
        for ch in key.lower():
            h = (h * factor + ord(ch)) & 0xFFFFFFFF
        hashes.append((h, i))
    hash_bytes = b"".join(struct.pack("<2I", h, i) for h, i in sorted(hashes))
    size = string_base + len(strings)
    header = struct.pack("<7I", 6, size, 0, count, entry_off, hash_off, factor)
    return header + bytes(entry_bytes) + bytes(value_bytes) + hash_bytes + bytes(strings)


class System32FilesTest(unittest.TestCase):
    def test_reads_the_image_index_from_the_path(self) -> None:
        entries = [
            ("1/Windows/System32/KERNEL32.DLL", False),
            ("2/Windows/System32/kernel32.dll", False),
            ("2/Windows/System32/drivers", True),
            ("2/Windows/System32/drivers/tpm.sys", False),
            ("[DELETED]/89/Windows/System32/gone.dll", False),
        ]
        files = full_os_dlls.system32_files(entries, [1, 2])
        self.assertEqual(files, {1: ["KERNEL32.DLL"], 2: ["kernel32.dll"]})

    def test_a_path_without_an_index_belongs_to_the_only_image(self) -> None:
        files = full_os_dlls.system32_files([("Windows/System32/winspool.drv", False)], [1])
        self.assertEqual(files, {1: ["winspool.drv"]})

    def test_a_path_without_an_index_is_an_error_with_two_images(self) -> None:
        with self.assertRaises(ValueError):
            full_os_dlls.system32_files([("Windows/System32/a.dll", False)], [1, 2])

    def test_an_index_the_xml_lacks_is_an_error(self) -> None:
        with self.assertRaises(ValueError):
            full_os_dlls.system32_files([("3/Windows/System32/a.dll", False)], [1, 2])


class SchemaTest(unittest.TestCase):
    ENTRIES = [
        ("api-ms-win-core-synch-l1-2-1", len("api-ms-win-core-synch-l1-2"), "kernelbase.dll"),
        ("ext-ms-win-ntuser-window-l1-1-0", len("ext-ms-win-ntuser-window-l1-1"), "user32.dll"),
    ]

    def test_hash_table_check_counts_prefix_hashes(self) -> None:
        section = schema_section(self.ENTRIES)
        schema = full_os_dlls.parse_apiset_section(section)
        self.assertEqual(full_os_dlls.hash_table_check(section, schema), (2, 0))

    def test_hash_table_check_counts_full_name_hashes(self) -> None:
        section = schema_section(self.ENTRIES, hash_hashed_name=False)
        schema = full_os_dlls.parse_apiset_section(section)
        self.assertEqual(full_os_dlls.hash_table_check(section, schema), (0, 2))

    def test_cut_at_last_hyphen(self) -> None:
        self.assertEqual(full_os_dlls.cut_at_last_hyphen("api-ms-win-core-synch-l1-2-1"), "api-ms-win-core-synch-l1-2")


if __name__ == "__main__":
    unittest.main()

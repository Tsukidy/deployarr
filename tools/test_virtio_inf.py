"""Tests for tools/re/virtio-inf/virtio_inf.py, the INF search for virtio IDs."""

import importlib.util
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("virtio_inf", HERE / "re" / "virtio-inf" / "virtio_inf.py")
assert SPEC is not None and SPEC.loader is not None
virtio_inf = importlib.util.module_from_spec(SPEC)
sys.modules["virtio_inf"] = virtio_inf
SPEC.loader.exec_module(virtio_inf)

WIM_XML = """<WIM>
<IMAGE INDEX="1"><NAME>Windows Setup Media</NAME></IMAGE>
<IMAGE INDEX="2"><NAME>Microsoft Windows PE (amd64)</NAME><WINDOWS><ARCH>9</ARCH>
<EDITIONID>WindowsPE</EDITIONID><INSTALLATIONTYPE>WindowsPE</INSTALLATIONTYPE>
<VERSION><MAJOR>10</MAJOR><MINOR>0</MINOR><BUILD>26100</BUILD><SPBUILD>4349</SPBUILD></VERSION></WINDOWS></IMAGE>
<IMAGE INDEX="3"><NAME>Windows 11 Pro</NAME><WINDOWS><ARCH>9</ARCH>
<EDITIONID>Professional</EDITIONID><INSTALLATIONTYPE>Client</INSTALLATIONTYPE>
<VERSION><MAJOR>10</MAJOR><MINOR>0</MINOR><BUILD>26100</BUILD><SPBUILD>4349</SPBUILD></VERSION></WINDOWS></IMAGE>
</WIM>"""

CATALOG = """<MCT><Catalogs><Catalog><PublishedMedia><Files>
<File><FileName>a_CLIENTCONSUMER_RET_x64FRE_en-us.esd</FileName><LanguageCode>en-us</LanguageCode>
<Architecture>x64</Architecture><Size>10</Size><Sha1>ab</Sha1><FilePath>http://x/a.esd</FilePath></File>
<File><FileName>a_CLIENTCONSUMER_RET_x64FRE_en-us.esd</FileName><LanguageCode>en-us</LanguageCode>
<Architecture>x64</Architecture><Size>10</Size><Sha1>ab</Sha1><FilePath>http://x/a.esd</FilePath></File>
<File><FileName>a_CLIENTBUSINESS_VOL_x64FRE_en-us.esd</FileName><LanguageCode>en-us</LanguageCode>
<Architecture>x64</Architecture><Size>11</Size><Sha1>cd</Sha1><FilePath>http://x/b.esd</FilePath></File>
<File><FileName>a_CLIENTCONSUMER_RET_x86FRE_en-us.esd</FileName><LanguageCode>en-us</LanguageCode>
<Architecture>x86</Architecture><Size>12</Size><Sha1>ef</Sha1><FilePath>http://x/c.esd</FilePath></File>
</Files></PublishedMedia></Catalog></Catalogs></MCT>"""


class ImagesTest(unittest.TestCase):
    def test_an_image_without_windows_values_reads_as_dashes(self) -> None:
        found = virtio_inf.images(ET.fromstring(WIM_XML))
        self.assertEqual(found[0][1:], ("-", "-", "-", "-", "Windows Setup Media"))
        self.assertEqual(found[1].version, "10.0.26100.4349")

    def test_select_matches_pairs_with_a_star(self) -> None:
        found = virtio_inf.images(ET.fromstring(WIM_XML))
        self.assertEqual(virtio_inf.select(found, ["*/WindowsPE", "Professional/Client"]), [2, 3])

    def test_select_fails_when_a_pair_matches_nothing(self) -> None:
        found = virtio_inf.images(ET.fromstring(WIM_XML))
        with self.assertRaises(ValueError):
            virtio_inf.select(found, ["Core/Client"])


class CatalogTest(unittest.TestCase):
    def test_picks_the_one_en_us_x64_file(self) -> None:
        fields = virtio_inf.catalog_esd(CATALOG, "CLIENTCONSUMER_RET")
        self.assertEqual((fields["FilePath"], fields["Sha1"]), ("http://x/a.esd", "ab"))

    def test_fails_when_no_file_matches(self) -> None:
        with self.assertRaises(ValueError):
            virtio_inf.catalog_esd(CATALOG, "SERVER")


class InfPathsTest(unittest.TestCase):
    def test_reads_the_image_index_from_the_path(self) -> None:
        entries = [
            ("2/Windows/INF/netkvm.INF", False),
            ("3/Windows/INF/machine.inf", False),
            ("2/Windows/INF", True),
            ("2/Windows/INF/machine.PNF", False),
            ("[DELETED]/2/Windows/INF/gone.inf", False),
        ]
        self.assertEqual(virtio_inf.inf_paths(entries, [2]), ["2/Windows/INF/netkvm.INF"])

    def test_a_path_without_an_index_belongs_to_the_only_image(self) -> None:
        self.assertEqual(virtio_inf.inf_paths([("Windows/INF/a.inf", False)], [1]), ["Windows/INF/a.inf"])


class UnpackedTest(unittest.TestCase):
    LISTED = ["2/Windows/INF/a.inf", "2/Windows/System32/DriverStore/FileRepository/b.inf_x/b.INF"]

    def unpack(self, root: Path, paths: list[str]) -> None:
        for rel in paths:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_bytes(b"[Version]\r\n")

    def test_a_folder_that_holds_each_listed_file_matches(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.unpack(root, self.LISTED)
            self.assertIsNone(virtio_inf.unpacked_mismatch(self.LISTED, root))

    def test_a_listed_file_that_was_not_unpacked_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.unpack(root, self.LISTED[:1])
            self.assertEqual(
                virtio_inf.unpacked_mismatch(self.LISTED, root),
                "2 .inf paths listed, 1 .inf files unpacked, 1 missing, first "
                "'2/Windows/System32/DriverStore/FileRepository/b.inf_x/b.INF'",
            )

    def test_a_listed_path_that_is_a_folder_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.unpack(root, self.LISTED[:1])
            (root / self.LISTED[1]).mkdir(parents=True)
            self.assertIn("1 missing", virtio_inf.unpacked_mismatch(self.LISTED, root) or "")

    def test_an_inf_file_the_list_does_not_name_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.unpack(root, [*self.LISTED, "2/Windows/INF/c.Inf", "2/Windows/INF/c.PNF"])
            self.assertEqual(
                virtio_inf.unpacked_mismatch(self.LISTED, root),
                "2 .inf paths listed, 3 .inf files unpacked, 1 not listed, first '2/Windows/INF/c.Inf'",
            )

    def test_a_path_listed_twice_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.unpack(root, self.LISTED)
            self.assertEqual(
                virtio_inf.unpacked_mismatch([*self.LISTED, self.LISTED[0]], root),
                "3 .inf paths listed, 2 .inf files unpacked, the list names a path more than once",
            )


class DecodeTest(unittest.TestCase):
    def test_reads_each_encoding(self) -> None:
        text = "[M]\r\n%D% = S, PCI\\VEN_1AF4&DEV_1000\r\n"
        cases = [
            (b"\xff\xfe" + text.encode("utf-16-le"), "utf-16-le"),
            (b"\xfe\xff" + text.encode("utf-16-be"), "utf-16-be"),
            (b"\xef\xbb\xbf" + text.encode("utf-8"), "utf-8"),
            (text.encode("utf-16-le"), "utf-16-le"),
            (text.encode("cp1252"), "8-bit"),
        ]
        for data, encoding in cases:
            with self.subTest(encoding=encoding):
                self.assertEqual(virtio_inf.decode_inf(data), (text, encoding))


class DeltaTest(unittest.TestCase):
    def test_finds_the_delta_signature_with_and_without_a_checksum(self) -> None:
        self.assertTrue(virtio_inf.is_delta(b"PA30\x00"))
        self.assertTrue(virtio_inf.is_delta(b"\xff\xfe\x00\x01PA31\x00"))
        self.assertFalse(virtio_inf.is_delta(b"\xff\xfe[\x00V\x00"))


class ScanTest(unittest.TestCase):
    def test_finds_ids_in_any_case_and_counts_folders(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {
                "2/Windows/INF/a.inf": b"\xff\xfe" + "%D% = S, pci\\ven_1af4&dev_1001&subsys_00021af4\r\n".encode("utf-16-le"),
                "2/Windows/System32/DriverStore/FileRepository/b.inf_x/b.inf": b"%D% = S, PCI\\VEN_8086&DEV_100E\r\n",
                "2/Windows/WinSxS/c/c.inf": b"; HDAUDIO\\FUNC_01&VEN_1AF4\r\n",
                "2/Windows/INF/d.PNF": b"PCI\\VEN_1AF4",
                "2/Windows/WinSxS/e/r/e.inf": b"\x01\x02\x03\x04PA31\x00PCI\\VEN_1AF4",
            }
            for rel, data in files.items():
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_bytes(data)
            counts, encodings, matches = virtio_inf.scan(root, 2)
        self.assertEqual(counts, {"inf": 1, "driverstore": 1, "other": 2, "control": 1})
        self.assertEqual(encodings, {"utf-16-le": 1, "8-bit": 2, "delta_other": 1, "delta_unmatched": 1})
        self.assertEqual(
            matches,
            [
                ("Windows/INF/a.inf", "pci_ven_1af4", "PCI\\VEN_1AF4&DEV_1001&SUBSYS_00021AF4"),
                ("Windows/WinSxS/c/c.inf", "wide", "; HDAUDIO\\FUNC_01&VEN_1AF4"),
            ],
        )

    def test_finds_the_virtio_class_codes_and_no_other(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {
                "Windows/INF/disk.inf": b"%D% = S, PCI\\CC_010000\r\n%D% = S, PCI\\CC_010601\r\n",
                "Windows/INF/net.inf": b"\xff\xfe" + "%D% = S, pci\\cc_0200&DT_0000\r\n".encode("utf-16-le"),
                "Windows/INF/prog.inf": b"%D% = S, PCI\\CC_020001\r\n",
                "Windows/INF/other.inf": b"%D% = S, PCI\\CC_01000\r\n%D% = S, PCI\\CC_0100011\r\n",
            }
            for rel, data in files.items():
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_bytes(data)
            _, _, matches = virtio_inf.scan(root, 1)
        self.assertEqual(
            matches,
            [
                ("Windows/INF/disk.inf", "pci_cc_class", "PCI\\CC_010000"),
                ("Windows/INF/net.inf", "pci_cc_class", "PCI\\CC_0200&DT_0000"),
                ("Windows/INF/prog.inf", "pci_cc_class", "PCI\\CC_020001"),
            ],
        )


if __name__ == "__main__":
    unittest.main()

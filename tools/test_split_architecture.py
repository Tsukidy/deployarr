"""Tests for split_architecture.py. Run with: python3 -m unittest discover -s tools -p 'test_*.py'"""
import os
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import split_architecture  # noqa: E402
from split_architecture import check, relink_text, split  # noqa: E402

OLD = """# Architecture

Intro with a [roadmap](roadmap.md) link.

## Alpha

See [Beta detail](#beta-detail), [Alpha detail](#alpha-detail), and [MDT](research/mdt.md#x).

### Alpha detail

A [script](../tools/run.sh) and a `[code span](#beta)`.

```
## Not a heading [fenced](#beta)
```

## Beta

Back to [Alpha](architecture.md#alpha) and [the web](https://example.com/a.md#b).

### Beta detail

Last line.
"""

ABOUTS = """- [Alpha](architecture/alpha.md) covers alpha.
- [Beta](architecture/beta.md) covers beta.
"""


class SplitTest(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.root)
        os.mkdir(os.path.join(self.root, "docs"))
        self.write("docs/architecture.md", ABOUTS)
        split(OLD, self.root)

    def write(self, path, text):
        with open(os.path.join(self.root, path), "w", encoding="utf-8") as handle:
            handle.write(text)

    def read(self, path):
        with open(os.path.join(self.root, path), encoding="utf-8") as handle:
            return handle.read()

    def test_each_section_becomes_a_page_with_headings_one_level_up(self):
        alpha = self.read("docs/architecture/alpha.md")
        self.assertTrue(alpha.startswith("# Alpha\n"))
        self.assertIn("\n## Alpha detail\n", alpha)
        self.assertIn("## Not a heading [fenced](#beta)\n", alpha)
        self.assertTrue(alpha.endswith("```\n"))
        self.assertTrue(self.read("docs/architecture/beta.md").endswith("## Beta detail\n\nLast line.\n"))

    def test_links_are_fixed_for_the_new_folder(self):
        alpha = self.read("docs/architecture/alpha.md")
        self.assertIn("[Beta detail](beta.md#beta-detail)", alpha)
        self.assertIn("[Alpha detail](#alpha-detail)", alpha)
        self.assertIn("[MDT](../research/mdt.md#x)", alpha)
        self.assertIn("[script](../../tools/run.sh)", alpha)
        self.assertIn("`[code span](#beta)`", alpha)
        beta = self.read("docs/architecture/beta.md")
        self.assertIn("[Alpha](alpha.md#alpha)", beta)
        self.assertIn("[the web](https://example.com/a.md#b)", beta)

    def test_the_index_keeps_the_intro_and_maps_every_old_anchor(self):
        index = self.read("docs/architecture.md")
        self.assertTrue(index.startswith("# Architecture\n\nIntro with a [roadmap](roadmap.md) link.\n\n## Pages\n"))
        self.assertIn("- [Alpha](architecture/alpha.md) covers alpha.\n", index)
        self.assertEqual(
            split_architecture.map_table(index),
            {"alpha": "alpha", "alpha-detail": "alpha", "beta": "beta", "beta-detail": "beta"},
        )

    def test_check_passes_on_the_split(self):
        self.assertEqual(check(OLD, self.root), [])

    def test_check_finds_a_changed_line(self):
        self.write("docs/architecture/beta.md", self.read("docs/architecture/beta.md").replace("Last line.", "Last line!"))
        self.assertEqual(
            check(OLD, self.root),
            ["docs/architecture/beta.md:7: differs from the old section beyond heading levels and link paths"],
        )

    def test_check_finds_a_lost_line_and_a_wrong_map_row(self):
        self.write("docs/architecture/beta.md", self.read("docs/architecture/beta.md").replace("\n\nLast line.", ""))
        self.write("docs/architecture.md", self.read("docs/architecture.md").replace("beta.md#beta-detail", "alpha.md#beta-detail"))
        problems = check(OLD, self.root)
        self.assertIn("docs/architecture/beta.md: holds 5 lines, the old section 7", problems)
        self.assertIn("docs/architecture.md: the map does not send beta-detail to beta.md", problems)

    def test_split_needs_a_line_for_each_page(self):
        self.write("docs/architecture.md", ABOUTS.splitlines()[0] + "\n")
        with self.assertRaises(SystemExit) as raised:
            split(OLD, self.root)
        self.assertIn("no line for beta", str(raised.exception))

    def test_relink_points_old_anchors_at_their_pages(self):
        owner = split_architecture.page_anchors(self.root)
        text, unknown = relink_text(
            "[a](../docs/architecture.md#alpha-detail) `docs/architecture.md#beta` [i](architecture.md)"
            " docs/architecture.md#nope",
            owner,
        )
        self.assertEqual(
            text,
            "[a](../docs/architecture/alpha.md#alpha-detail) `docs/architecture/beta.md#beta` [i](architecture.md)"
            " docs/architecture.md#nope",
        )
        self.assertEqual(unknown, ["nope"])


if __name__ == "__main__":
    unittest.main()

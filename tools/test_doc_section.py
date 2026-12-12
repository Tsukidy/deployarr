"""Tests for doc_section.py and the docs check's file list. Run with: python3 -m unittest discover -s tools -p 'test_*.py'"""
import contextlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import check_docs  # noqa: E402
import doc_section  # noqa: E402
from doc_section import find, main, outline  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "tools", "doc_section.py")

DOC = """Preamble text.

# Title

Intro.

## Alpha

Alpha text.

### Alpha detail

Detail text.

#### Deepest

Deep text.

## Beta ##

```sh
# Not a heading
## Also not a heading
```

~~~~
### Tilde fence, not a heading
~~~~

Beta after the fences.

## Alpha

Second alpha text.

<!--
## Commented out
-->

### Alpha detail

Second detail text.

# Appendix

Last line."""


def run(*argv):
    """Run main() in process and return (exit code, stdout, stderr)."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(list(argv))
    return code, out.getvalue(), err.getvalue()


class OutlineTest(unittest.TestCase):
    def setUp(self):
        self.sections = outline(DOC)

    def section(self, anchor):
        found = find(self.sections, anchor)
        self.assertIsNotNone(found, anchor)
        return found.text

    def test_outline_lists_levels_anchors_and_lines(self):
        self.assertEqual(
            [(s.level, s.anchor, s.line) for s in self.sections],
            [
                (1, "title", 3),
                (2, "alpha", 7),
                (3, "alpha-detail", 11),
                (4, "deepest", 15),
                (2, "beta", 19),
                (2, "alpha-1", 32),
                (3, "alpha-detail-1", 40),
                (1, "appendix", 44),
            ],
        )

    def test_section_includes_its_subsections_and_stops_at_the_same_level(self):
        text = self.section("alpha")
        self.assertTrue(text.startswith("## Alpha\n"))
        self.assertIn("### Alpha detail", text)
        self.assertIn("Deep text.", text)
        self.assertNotIn("## Beta", text)

    def test_section_stops_at_a_higher_level(self):
        text = self.section("deepest")
        self.assertEqual(text, "#### Deepest\n\nDeep text.\n\n")
        self.assertEqual(self.section("alpha-detail-1"), "### Alpha detail\n\nSecond detail text.\n\n")

    def test_top_level_section_runs_to_the_next_top_level_heading(self):
        text = self.section("title")
        self.assertTrue(text.startswith("# Title\n"))
        self.assertIn("Second detail text.", text)
        self.assertNotIn("# Appendix", text)

    def test_last_section_runs_to_the_end(self):
        self.assertEqual(self.section("appendix"), "# Appendix\n\nLast line.")

    def test_duplicate_headings_get_numbered_anchors_in_order(self):
        self.assertIn("Alpha text.", self.section("alpha"))
        self.assertNotIn("Second alpha text.", self.section("alpha"))
        self.assertIn("Second alpha text.", self.section("alpha-1"))
        self.assertIn("Detail text.", self.section("alpha-detail"))
        self.assertIn("Second detail text.", self.section("alpha-detail-1"))

    def test_a_repeated_anchor_resolves_to_the_first_heading(self):
        # "Foo 1" slugs to foo-1, the anchor the second "Foo" already took.
        sections = outline("## Foo\n\none\n\n## Foo\n\ntwo\n\n## Foo 1\n\nthree\n")
        self.assertEqual([s.anchor for s in sections], ["foo", "foo-1", "foo-1"])
        self.assertIn("two", find(sections, "foo-1").text)

    def test_hash_lines_inside_fences_are_not_headings(self):
        anchors = {s.anchor for s in self.sections}
        self.assertNotIn("not-a-heading", anchors)
        self.assertNotIn("also-not-a-heading", anchors)
        self.assertNotIn("tilde-fence-not-a-heading", anchors)
        text = self.section("beta")
        self.assertIn("# Not a heading", text)
        self.assertIn("### Tilde fence, not a heading", text)
        self.assertIn("Beta after the fences.", text)
        self.assertNotIn("Second alpha text.", text)

    def test_headings_inside_comments_are_not_headings(self):
        self.assertIsNone(find(self.sections, "commented-out"))
        self.assertIn("## Commented out", self.section("alpha-1"))

    def test_line_breaks_inside_a_comment_keep_later_sections_in_place(self):
        # str.splitlines() breaks on all of these, so each one inside a comment is a line.
        for brk in ("\n", "\r\n", "\r", "\v", "\f", "\x1c", "\x85", "\u2028", "\u2029"):
            with self.subTest(brk=brk):
                sections = outline(f"# A\n<!-- x{brk}y -->\n## B\nbody b\n## C\nbody c\n")
                self.assertEqual([(s.anchor, s.line) for s in sections], [("a", 1), ("b", 4), ("c", 6)])
                self.assertEqual(find(sections, "b").text, "## B\nbody b\n")
                self.assertEqual(find(sections, "c").text, "## C\nbody c\n")

    def test_a_lone_carriage_return_before_a_comment_keeps_later_sections_in_place(self):
        for text, line in (("x\r<!--\ny-->\n## B\nbody\n", 4), ("x\r<!-- y -->\n## B\nbody\n", 3)):
            with self.subTest(text=text):
                [section] = outline(text)
                self.assertEqual((section.anchor, section.line, section.text), ("b", line, "## B\nbody\n"))

    def test_size_is_the_section_byte_count(self):
        for s in self.sections:
            self.assertEqual(s.size, len(s.text.encode("utf-8")))
        top = [s for s in self.sections if s.level == 1]
        preamble = DOC[: DOC.index("# Title")]
        self.assertEqual(sum(s.size for s in top) + len(preamble), len(DOC.encode("utf-8")))

    def test_size_counts_bytes_not_characters(self):
        [section] = outline("# Café\n\né\n")
        self.assertEqual(section.anchor, "café")
        self.assertEqual(section.size, len("# Café\n\né\n".encode("utf-8")))


class CommandTest(unittest.TestCase):
    def setUp(self):
        handle = tempfile.NamedTemporaryFile("w", suffix=".md", delete=False, encoding="utf-8", newline="")
        with handle:
            handle.write(DOC)
        self.path = handle.name
        self.addCleanup(os.unlink, self.path)

    def test_outline(self):
        code, out, err = run(self.path)
        self.assertEqual((code, err), (0, ""))
        lines = out.splitlines()
        self.assertIn(f"{len(DOC.encode('utf-8'))} bytes, 8 headings", lines[0])
        self.assertRegex(lines[4], r"^\s+7\s+\d+  ## alpha$")
        self.assertRegex(lines[-1], r"^\s+44\s+\d+  # appendix$")

    def test_section(self):
        code, out, err = run(self.path, "alpha-1")
        self.assertEqual((code, err), (0, ""))
        self.assertTrue(out.startswith("## Alpha\n\nSecond alpha text."))
        self.assertTrue(out.endswith("Second detail text.\n\n"))

    def test_link_forms(self):
        expected = run(self.path, "beta")
        self.assertEqual(run(self.path, "#beta"), expected)
        self.assertEqual(run(f"{self.path}#beta"), expected)

    def test_github_links_resolve_against_the_repository(self):
        root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, root)
        os.mkdir(os.path.join(root, "docs"))
        shutil.copy(self.path, os.path.join(root, "docs", "sample.md"))
        expected = run(self.path, "beta")
        url = "https://github.com/Tsukidy/deployarr/blob/main/docs/sample.md"
        with mock.patch.object(doc_section, "ROOT", root):
            self.assertEqual(run(url + "#beta"), expected)
            self.assertEqual(run(url + "?plain=1#beta"), expected)
            self.assertEqual(run(url, "beta"), expected)
            self.assertEqual(run(url + "#alpha", "beta"), expected)
            code, out, err = run(url)
            self.assertEqual((code, err), (0, ""))
            self.assertIn("8 headings", out.splitlines()[0])
            code, out, err = run("https://github.com/Tsukidy/deployarr/blob/main/docs/missing.md#beta")
            self.assertEqual((code, out), (2, ""))
            self.assertIn("No such file", err)

    def test_an_anchor_can_start_with_a_dash(self):
        with open(self.path, "w", encoding="utf-8", newline="") as handle:
            handle.write("# Flags\n\n## `--dry-run`\n\nNo changes.\n\n## `-v`\n\nMore output.\n")
        self.assertEqual(run(self.path, "--dry-run"), (0, "## `--dry-run`\n\nNo changes.\n\n", ""))
        self.assertEqual(run(self.path, "-v"), (0, "## `-v`\n\nMore output.\n", ""))
        self.assertEqual(run(self.path, "--", "-v"), (0, "## `-v`\n\nMore output.\n", ""))
        self.assertEqual(run(self.path, "#--dry-run"), run(self.path, "--dry-run"))

    def test_unknown_anchor_fails_and_lists_anchors(self):
        code, out, err = run(self.path, "gamma")
        self.assertEqual(code, 1)
        self.assertEqual(out, "")
        self.assertIn("'gamma'", err)
        listed = [line.strip() for line in err.splitlines()[1:]]
        self.assertEqual(listed, [s.anchor for s in outline(DOC)])

    def test_crlf_file_keeps_its_bytes(self):
        with open(self.path, "w", encoding="utf-8", newline="") as handle:
            handle.write("# A\r\n\r\ntext\r\n# B\r\n")
        code, out, _ = run(self.path)
        self.assertEqual(code, 0)
        self.assertIn(f": {os.path.getsize(self.path)} bytes, 2 headings", out)
        self.assertEqual(run(self.path, "a"), (0, "# A\r\n\r\ntext\r\n", ""))

    def test_missing_file_fails(self):
        code, out, err = run(self.path + ".missing")
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("No such file", err)

    def test_runs_as_a_command(self):
        # -I leaves the script's folder off sys.path, so this also checks that it finds check_docs.py.
        result = subprocess.run(
            [sys.executable, "-I", SCRIPT, self.path, "beta"],
            capture_output=True, text=True, encoding="utf-8", check=False, cwd=tempfile.gettempdir(),
        )
        self.assertEqual((result.returncode, result.stdout, result.stderr), run(self.path, "beta"))


class MarkdownFilesTest(unittest.TestCase):
    """check_docs.markdown_files(), the file list that the docs check and RepositoryDocsTest share."""

    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.root)

    def make(self, *paths):
        """Create each path under the root. A path that ends in a slash is a folder, and any other is an empty file."""
        for path in paths:
            full = os.path.join(self.root, *path.split("/"))
            if path.endswith("/"):
                os.makedirs(full, exist_ok=True)
            else:
                os.makedirs(os.path.dirname(full), exist_ok=True)
                open(full, "w", encoding="utf-8").close()

    def files(self):
        return sorted(check_docs.markdown_files(self.root))

    @staticmethod
    def paths(*paths):
        return sorted(os.path.join(*path.split("/")) for path in paths)

    def test_skips_folders_that_hold_a_git_file_or_folder(self):
        self.make(
            ".git/",
            "README.md",
            # A worktree or a submodule holds a .git file.
            ".claude/worktrees/wt/.git",
            ".claude/worktrees/wt/README.md",
            ".claude/worktrees/wt/docs/roadmap.md",
            # A clone holds a .git folder.
            "tools/re/clone/.git/",
            "tools/re/clone/notes.md",
            "tools/re/clone/docs/deep.md",
        )
        self.assertEqual(self.files(), self.paths("README.md"))

    def test_yields_files_under_dot_claude_outside_nested_checkouts(self):
        self.make(
            ".git/",
            ".claude/CLAUDE.md",
            ".claude/rules/style.md",
            ".claude/worktrees/wt/.git",
            ".claude/worktrees/wt/.claude/rules/style.md",
        )
        self.assertEqual(self.files(), self.paths(".claude/CLAUDE.md", ".claude/rules/style.md"))

    def test_yields_every_file_of_a_tree_with_no_git(self):
        # Such as an export made with git archive.
        self.make("README.md", "docs/a.md", "docs/deep/b.md", "docs/notes.txt", ".claude/rules/style.md")
        self.assertEqual(
            self.files(),
            self.paths("README.md", "docs/a.md", "docs/deep/b.md", ".claude/rules/style.md"),
        )

    def test_walks_a_root_that_holds_a_git_file(self):
        # A run from inside a worktree, whose root holds a .git file.
        self.make(".git", "README.md", "docs/a.md")
        self.assertEqual(self.files(), self.paths("README.md", "docs/a.md"))

    def test_still_skips_the_skip_dirs(self):
        self.make("README.md", ".git/x.md", "target/doc/x.md", "node_modules/pkg/README.md", "crates/a/target/x.md")
        self.assertEqual(self.files(), self.paths("README.md"))

    def test_the_docs_check_reports_a_worktree_only_from_inside_it(self):
        self.make(".git/", "README.md", ".claude/worktrees/wt/.git")
        worktree = os.path.join(self.root, ".claude", "worktrees", "wt")
        with open(os.path.join(worktree, "README.md"), "w", encoding="utf-8") as handle:
            handle.write("[plan](missing.md)\n")
        with open(os.path.join(worktree, "notes.md"), "wb") as handle:
            handle.write(b"caf\xe9\n")  # ISO-8859-1
        self.assertEqual(check_docs.check(self.root), (["README.md"], []))
        self.assertEqual(
            check_docs.check(worktree),
            (
                ["README.md", "notes.md"],
                ["notes.md: not UTF-8 (invalid continuation byte)", "README.md:1: missing file missing.md"],
            ),
        )


class MovedSectionTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.dir)
        os.mkdir(os.path.join(self.dir, "pages"))
        self.index = os.path.join(self.dir, "index.md")
        with open(self.index, "w", encoding="utf-8") as handle:
            handle.write(
                "# Index\n\n## Old anchors\n\n| Old anchor | Page |\n| --- | --- |\n"
                "| `alpha` | [Alpha](pages/alpha.md#alpha) |\n"
                "| `alpha-detail` | [Alpha](pages/alpha.md#alpha-detail) |\n"
                "| `gone` | [Alpha](pages/alpha.md#gone) |\n"
            )
        with open(os.path.join(self.dir, "pages", "alpha.md"), "w", encoding="utf-8") as handle:
            handle.write("# Alpha\n\nAlpha text.\n\n## Alpha detail\n\nDetail text.\n")

    def test_a_mapped_anchor_prints_the_section_from_its_page(self):
        self.assertEqual(run(self.index, "alpha-detail"), (0, "## Alpha detail\n\nDetail text.\n", ""))
        self.assertEqual(run(self.index + "#alpha")[1], "# Alpha\n\nAlpha text.\n\n## Alpha detail\n\nDetail text.\n")

    def test_a_heading_of_the_index_wins_over_the_map(self):
        self.assertEqual(run(self.index, "old-anchors")[1].splitlines()[0], "## Old anchors")

    def test_a_map_row_to_a_missing_anchor_fails(self):
        code, out, err = run(self.index, "gone")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("has no anchor 'gone'", err)

    def test_an_unmapped_anchor_still_fails(self):
        code, _, err = run(self.index, "beta")
        self.assertEqual(code, 1)
        self.assertIn("has no anchor 'beta'", err)

    def test_every_old_architecture_anchor_resolves(self):
        index = os.path.join(ROOT, "docs", "architecture.md")
        with open(index, encoding="utf-8") as handle:
            rows = [match["anchor"] for match in map(doc_section.MAP_ROW.match, handle.read().splitlines()) if match]
        self.assertGreater(len(rows), 0)
        for anchor in rows:
            with self.subTest(anchor=anchor):
                code, out, err = run(index, anchor)
                self.assertEqual((code, err), (0, ""))
                self.assertEqual(check_docs.slug(check_docs.HEADING.match(out.splitlines()[0]).group(2)), anchor)


class RepositoryDocsTest(unittest.TestCase):
    def test_every_anchor_resolves_and_matches_the_docs_check(self):
        files = sorted(check_docs.markdown_files(ROOT))
        self.assertGreater(len(files), 0)
        for path in files:
            with self.subTest(path=path):
                full = os.path.join(ROOT, path)
                with open(full, encoding="utf-8", newline="") as handle:
                    text = handle.read()
                sections = outline(text)
                expected = check_docs.anchors(check_docs.read(full))
                self.assertEqual({s.anchor for s in sections}, expected)
                lines = text.splitlines(keepends=True)
                starts = {s.line: s.level for s in sections}
                for anchor in expected:
                    section = find(sections, anchor)
                    self.assertIsNotNone(section, anchor)
                    # The section starts at its own heading line.
                    count = len(section.text.splitlines())
                    self.assertEqual(section.text, "".join(lines[section.line - 1:section.line - 1 + count]))
                    match = check_docs.HEADING.match(lines[section.line - 1])
                    self.assertIsNotNone(match, anchor)
                    base = check_docs.slug(match.group(2))
                    self.assertTrue(anchor == base or anchor.startswith(base + "-"), anchor)
                    # It ends at the end of the file or at a heading of the same or a higher level.
                    after = section.line + count
                    self.assertTrue(after == len(lines) + 1 or starts.get(after, 7) <= section.level, anchor)


if __name__ == "__main__":
    unittest.main()

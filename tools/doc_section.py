#!/usr/bin/env python3
"""Print a Markdown doc's outline, or one of its sections.

Read a large doc by outline first, then read only the sections you need:

    python3 tools/doc_section.py docs/architecture.md
    python3 tools/doc_section.py docs/architecture.md agent

The outline gives each heading's line number, the byte size of its section,
its level as `#` marks, and its anchor. A section runs from its heading to the
next heading of the same or a higher level, so it includes its subsections.

The anchor is the one a link uses, such as `agent` in
`docs/architecture/agent.md#agent`. That link also works as a single argument, and
so does a GitHub link to a file in this repository, such as
`https://github.com/Tsukidy/deployarr/blob/main/docs/architecture/agent.md#agent`.
The second argument is always an anchor, even when it starts with `-`.
Headings, anchors, and the numbering of repeated anchors come from
`check_docs.py`, so every anchor the docs check accepts works here. A `#` line
inside a code fence or an HTML comment is not a heading. When two headings
share an anchor, the first one wins, as it does in a browser.

A doc whose sections moved to other pages can keep a map of its old anchors,
as `docs/architecture.md` does. A map row is a table row whose first cell is
the old anchor in code font and that links to the anchor on its new page, such
as `` | `agent` | [Agent](architecture/agent.md#agent) | ``. When the file has
no heading with the anchor, a map row for it sends the tool to that page, and
it prints the section from there.

An unknown anchor exits with status 1 and lists the file's anchors.
"""
import argparse
import os
import re
import sys
import urllib.parse
from typing import NamedTuple

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from check_docs import headings  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# A link to a file of this repository, or of a fork, on one branch or commit.
GITHUB_LINK = re.compile(
    r"^https://github\.com/[^/]+/deployarr/blob/[^/]+/(?P<path>[^?#]+)(?:\?[^#]*)?(?:#(?P<anchor>.*))?$"
)

# A row of a map of old anchors: the anchor in code font, then a link to its new page.
MAP_ROW = re.compile(r"^\|\s*`(?P<anchor>[^`]+)`\s*\|[^\n]*?\]\((?P<path>[^)#\s]+)#(?P<target>[^)\s]+)\)")


class Section(NamedTuple):
    anchor: str
    level: int
    line: int
    text: str

    @property
    def size(self):
        return len(self.text.encode("utf-8"))


def outline(text):
    """Return a Section for each heading in `text`, in document order."""
    lines = text.splitlines(keepends=True)
    found = list(headings(text))
    sections = []
    for index, (line, level, anchor) in enumerate(found):
        end = next((later for later, depth, _ in found[index + 1:] if depth <= level), len(lines) + 1)
        sections.append(Section(anchor, level, line, "".join(lines[line - 1:end - 1])))
    return sections


def find(sections, anchor):
    """Return the first section with `anchor`, or None."""
    return next((section for section in sections if section.anchor == anchor), None)


def moved(text, anchor):
    """Return (the path, relative to the doc, and the anchor) that the doc's map gives for `anchor`, or None."""
    for line in text.splitlines():
        row = MAP_ROW.match(line)
        if row and row["anchor"] == anchor:
            return urllib.parse.unquote(row["path"]), row["target"]
    return None


def read_doc(path):
    """Return the text of the doc at `path`, or print the error and return None."""
    try:
        with open(path, encoding="utf-8", newline="") as handle:
            return handle.read()
    except OSError as error:
        print(f"doc_section.py: {error}", file=sys.stderr)
    except UnicodeDecodeError as error:
        print(f"doc_section.py: {path}: not UTF-8 ({error.reason})", file=sys.stderr)
    return None


def render_outline(path, text, sections):
    total = len(text.encode("utf-8"))
    width = max(len(str(total)), 5)
    out = [
        f"{path}: {total} bytes, {len(sections)} headings",
        f"Print a section with: python3 tools/doc_section.py {path} <anchor>",
        f"{'line':>5}  {'bytes':>{width}}  anchor",
    ]
    for s in sections:
        out.append(f"{s.line:>5}  {s.size:>{width}}  {'#' * s.level} {s.anchor}")
    return "\n".join(out) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(
        prog="doc_section.py",
        description="Print a Markdown doc's outline, or the section under one heading anchor.",
    )
    parser.add_argument("file", help="the Markdown file, FILE#ANCHOR, or a GitHub link to a file in this repository")
    parser.add_argument("anchor", nargs="?", help="the heading anchor whose section to print")
    argv = list(sys.argv[1:] if argv is None else argv)
    # The heading `--dry-run` has the anchor --dry-run, so read the second argument as an anchor, not an option.
    if len(argv) == 2 and not argv[0].startswith("-") and argv[1] != "--":
        argv.insert(1, "--")
    args = parser.parse_args(argv)
    path, anchor = args.file, args.anchor
    link = GITHUB_LINK.match(path)
    if link:
        path = os.path.relpath(os.path.join(ROOT, urllib.parse.unquote(link["path"])))
        if anchor is None:
            anchor = link["anchor"]
    elif anchor is None and "#" in path and not os.path.exists(path):
        path, anchor = path.split("#", 1)
    text = read_doc(path)
    if text is None:
        return 2
    sections = outline(text)
    if anchor is None:
        sys.stdout.write(render_outline(path, text, sections))
        return 0
    anchor = anchor.removeprefix("#")
    section = find(sections, anchor)
    target = moved(text, anchor) if section is None else None
    if target is not None:
        page = os.path.normpath(os.path.join(os.path.dirname(path), target[0]))
        page_text = read_doc(page)
        if page_text is None:
            return 2
        section = find(outline(page_text), target[1])
        if section is None:
            print(f"doc_section.py: the map in {path} sends {anchor!r} to {page}, which has no anchor {target[1]!r}", file=sys.stderr)
            return 1
    if section is None:
        print(f"doc_section.py: {path} has no anchor {anchor!r}. Its anchors:", file=sys.stderr)
        for s in sections:
            print(f"  {s.anchor}", file=sys.stderr)
        return 1
    sys.stdout.write(section.text if section.text.endswith("\n") else section.text + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())

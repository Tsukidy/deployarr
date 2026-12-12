#!/usr/bin/env python3
"""Split the single-page architecture doc into one page per `##` section, and check the split.

`docs/architecture.md` was one file of about 584 KB. Each of its `##`
sections now lives, with its subsections, in its own page under
`docs/architecture/`, named after the section's anchor. `docs/architecture.md`
is an index. It keeps the old file's text above the first `##` heading, lists
the pages, and maps every old anchor to its page.

    python3 tools/split_architecture.py split OLD
    python3 tools/split_architecture.py relink
    python3 tools/split_architecture.py check OLD

OLD is the single-page file, such as the output of
`git show 83a4a62:docs/architecture.md`.

`split` writes the pages and the index from OLD. Each heading moves up one
level, so a section's `##` heading becomes its page's title, and anchors stay
the same. A relative link is fixed for the new folder, and a link to an
anchor of OLD points at the page that now holds it. The index keeps the one
line on each page that its page list already holds, and stops with an error
when a section has none.

`relink` rewrites every reference in the repository's tracked text files to
`architecture.md#<anchor>`, such as a Markdown link or a Rust doc comment
that names `docs/architecture.md#conditions`, to the page that holds the
anchor. A reference to the index itself, with no anchor, stays.

`check` shows that the pages together hold every line of OLD's sections, in
order, with only the heading levels and the relative link paths changed. It
undoes those two changes on each page and compares the result with OLD's
section. It also checks that the index starts with OLD's text above the first
section, lists the pages in OLD's order, and maps every anchor of OLD to the
page that holds it. It exits with status 1 when any of that fails.
"""
import argparse
import os
import posixpath
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from check_docs import CODE_SPAN, LINK, SCHEME, headings, outside_fences, uncommented_lines  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INDEX = "docs/architecture.md"
PAGES = "docs/architecture"
PAGE_LIST = "Pages"
MAP = "Old anchors"
# A page list line: `- [Title](architecture/<anchor>.md) <one line on the page>`.
PAGE_LINE = re.compile(r"^- \[[^\]]*\]\(architecture/(?P<anchor>[^)#/]+)\.md\) (?P<about>.+)$")
# A reference to an anchor of the old page, with any path before it.
REFERENCE = re.compile(r"(?<![\w.-])(?P<path>(?:[\w.-]+/)*)architecture\.md#(?P<anchor>[\w-]+)")


class Section:
    def __init__(self, anchor, title, lines):
        self.anchor = anchor
        self.title = title
        self.lines = lines

    @property
    def page(self):
        return f"{PAGES}/{self.anchor}.md"


def split_old(text):
    """Return (the lines above the first `##` heading, [Section for each `##` section], {anchor: section anchor})."""
    lines = text.splitlines(keepends=True)
    found = list(headings(text))
    starts = [(line, anchor) for line, level, anchor in found if level == 2]
    if not starts:
        raise SystemExit("split_architecture.py: the old file has no ## sections")
    sections = []
    for index, (line, anchor) in enumerate(starts):
        end = starts[index + 1][0] if index + 1 < len(starts) else len(lines) + 1
        title = lines[line - 1].strip()[3:].strip()
        sections.append(Section(anchor, title, lines[line - 1:end - 1]))
    owner, current = {}, None
    for line, level, anchor in found:
        if level == 2:
            current = anchor
        if level >= 2:
            owner[anchor] = current
    return lines[:starts[0][0] - 1], sections, owner


def heading_lines(text):
    """Return the line numbers of the headings in `text`, as check_docs finds them."""
    return {line for line, _, _ in headings(text)}


def link_lines(text):
    """Return the line numbers of the lines whose links check_docs reads: outside code fences and comments."""
    lines, _ = outside_fences(uncommented_lines(text))
    return {number for number, _ in lines}


def map_links(line, change):
    """Return `line` with each link target outside code spans replaced by change(target)."""
    spans = [match.span() for match in CODE_SPAN.finditer(line)]
    out, last = [], 0
    for match in LINK.finditer(line):
        start, end = match.span(1)
        if any(a <= match.start() < b for a, b in spans):
            continue
        out.append(line[last:start])
        out.append(change(match.group(1)))
        last = end
    out.append(line[last:])
    return "".join(out)


def transform(lines, *, shift, change):
    """Return `lines` with each heading's level moved by `shift` and each link target replaced by change(target)."""
    text = "".join(lines)
    heads, linked = heading_lines(text), link_lines(text)
    out = []
    for number, line in enumerate(lines, 1):
        if number in heads:
            hashes = len(line) - len(line.lstrip("#"))
            line = "#" * (hashes + shift) + line[hashes:]
        if number in linked:
            line = map_links(line, change)
        out.append(line)
    return out


def to_page(owner, here):
    """Return a function that fixes a link target of the old file for the page of section `here`."""
    def change(target):
        if SCHEME.match(target):
            return target
        path, hash_, fragment = target.partition("#")
        if not path:
            section = owner.get(fragment)
            if section is None or section == here:
                return target
            return f"{section}.md#{fragment}"
        resolved = posixpath.normpath(posixpath.join("docs", path))
        if resolved == INDEX and fragment in owner:
            return f"{owner[fragment]}.md#{fragment}"
        return posixpath.relpath(resolved, PAGES) + hash_ + fragment
    return change


def from_page(pages):
    """Return a function that undoes to_page for a link target on a page, given the set of page anchors."""
    def change(target):
        if SCHEME.match(target):
            return target
        path, hash_, fragment = target.partition("#")
        if not path:
            return target
        if path.endswith(".md") and "/" not in path and path[:-3] in pages and fragment:
            return f"#{fragment}"
        resolved = posixpath.normpath(posixpath.join(PAGES, path))
        return posixpath.relpath(resolved, "docs") + hash_ + fragment
    return change


def self_links(target):
    """Return `#anchor` for a link target of the old file that names the old file and an anchor, else the target."""
    path, _, fragment = target.partition("#")
    if path and fragment and not SCHEME.match(target) and posixpath.normpath(posixpath.join("docs", path)) == INDEX:
        return f"#{fragment}"
    return target


def page_text(section, owner):
    lines = transform(section.lines, shift=-1, change=to_page(owner, section.anchor))
    return "".join(lines).rstrip("\n") + "\n"


def read_abouts(index_text):
    """Return {page anchor: its line in the index's page list}."""
    abouts = {}
    for line in index_text.splitlines():
        match = PAGE_LINE.match(line)
        if match:
            abouts[match["anchor"]] = match["about"]
    return abouts


def index_text(preamble, sections, owner, abouts):
    missing = [s.anchor for s in sections if s.anchor not in abouts]
    if missing:
        raise SystemExit(
            "split_architecture.py: the index's page list has no line for "
            + ", ".join(missing)
            + ". Add a line such as `- [Title](architecture/<anchor>.md) covers ...` under "
            + f"## {PAGE_LIST} in {INDEX}, then run split again."
        )
    titles = {s.anchor: s.title for s in sections}
    out = "".join(preamble).rstrip("\n") + "\n\n"
    out += f"## {PAGE_LIST}\n\n"
    out += "Each page holds one part of the design. Read a page by outline first and then by section.\n\n"
    out += "".join(f"- [{s.title}](architecture/{s.anchor}.md) {abouts[s.anchor]}\n" for s in sections)
    out += f"\n## {MAP}\n\n"
    out += (
        "The design was one page, and issues and old comments link to its anchors."
        " This table gives the page that now holds each of them."
        f" `python3 tools/doc_section.py {INDEX} <anchor>` reads the table and prints the section from its page.\n\n"
    )
    out += "| Old anchor | Page |\n| --- | --- |\n"
    for anchor, section in owner.items():
        out += f"| `{anchor}` | [{titles[section]}](architecture/{section}.md#{anchor}) |\n"
    return out


def split(old_text, root):
    preamble, sections, owner = split_old(old_text)
    index_path = os.path.join(root, INDEX)
    with open(index_path, encoding="utf-8") as handle:
        abouts = read_abouts(handle.read())
    index = index_text(preamble, sections, owner, abouts)
    os.makedirs(os.path.join(root, PAGES), exist_ok=True)
    for section in sections:
        with open(os.path.join(root, section.page), "w", encoding="utf-8", newline="") as handle:
            handle.write(page_text(section, owner))
    with open(index_path, "w", encoding="utf-8", newline="") as handle:
        handle.write(index)
    return sections


def map_table(index):
    """Return {old anchor: page anchor} from the index's map table."""
    found = {}
    row = re.compile(r"^\| `(?P<old>[\w-]+)` \| \[[^\]]*\]\(architecture/(?P<page>[\w-]+)\.md#(?P<anchor>[\w-]+)\) \|$")
    for line in index.splitlines():
        match = row.match(line)
        if match and match["old"] == match["anchor"]:
            found[match["old"]] = match["page"]
    return found


def check(old_text, root):
    """Return a list of problems with the split pages and the index under root, against the old file."""
    preamble, sections, owner = split_old(old_text)
    problems = []
    pages = {s.anchor for s in sections}
    on_disk = {name[:-3] for name in os.listdir(os.path.join(root, PAGES)) if name.endswith(".md")}
    for extra in sorted(on_disk - pages):
        problems.append(f"{PAGES}/{extra}.md: no section of the old file has this anchor")
    for section in sections:
        path = os.path.join(root, section.page)
        if not os.path.exists(path):
            problems.append(f"{section.page}: missing")
            continue
        with open(path, encoding="utf-8", newline="") as handle:
            page = handle.read().splitlines(keepends=True)
        back = transform(page, shift=1, change=from_page(pages))
        # A link from the old file to its own anchor by file name reads back as a bare #anchor.
        old_lines = transform(section.lines, shift=0, change=self_links)
        want = "".join(old_lines).rstrip("\n").splitlines()
        got = "".join(back).rstrip("\n").splitlines()
        for number, (a, b) in enumerate(zip(want, got), 1):
            if a != b:
                problems.append(f"{section.page}:{number}: differs from the old section beyond heading levels and link paths")
                break
        else:
            if len(want) != len(got):
                problems.append(f"{section.page}: holds {len(got)} lines, the old section {len(want)}")
    with open(os.path.join(root, INDEX), encoding="utf-8", newline="") as handle:
        index = handle.read()
    head = "".join(preamble).rstrip("\n")
    if not index.startswith(head):
        problems.append(f"{INDEX}: does not start with the old file's text above its first section")
    listed = [match["anchor"] for match in map(PAGE_LINE.match, index.splitlines()) if match]
    if listed != [s.anchor for s in sections]:
        problems.append(f"{INDEX}: the page list does not name each page once, in the old file's order")
    table = map_table(index)
    for anchor, section in owner.items():
        if table.get(anchor) != section:
            problems.append(f"{INDEX}: the map does not send {anchor} to {section}.md")
    for anchor in sorted(set(table) - set(owner)):
        problems.append(f"{INDEX}: the map names {anchor}, which the old file lacks")
    index_anchors = {anchor for _, _, anchor in headings(index)}
    for anchor in sorted(index_anchors & set(owner)):
        problems.append(f"{INDEX}: its heading {anchor} hides the map row for the old anchor")
    return problems


def page_anchors(root):
    """Return {anchor: page anchor} for every heading of every page under root."""
    owner = {}
    folder = os.path.join(root, PAGES)
    for name in sorted(os.listdir(folder)):
        if name.endswith(".md"):
            with open(os.path.join(folder, name), encoding="utf-8") as handle:
                for _, _, anchor in headings(handle.read()):
                    owner.setdefault(anchor, name[:-3])
    return owner


def relink_text(text, owner):
    """Return (text with each reference to an old anchor pointed at its page, [unknown anchors])."""
    unknown = []

    def change(match):
        anchor = match["anchor"]
        if anchor not in owner:
            unknown.append(anchor)
            return match.group(0)
        return f"{match['path']}architecture/{owner[anchor]}.md#{anchor}"

    return REFERENCE.sub(change, text), unknown


def tracked_files(root):
    out = subprocess.run(["git", "-C", root, "ls-files", "-z"], check=True, capture_output=True).stdout
    return [name for name in out.decode("utf-8").split("\0") if name]


def relink(root):
    """Rewrite references to old anchors in the tracked text files under root. Return (changed files, problems)."""
    owner = page_anchors(root)
    skip = {INDEX, "tools/split_architecture.py", "tools/test_split_architecture.py"}
    changed, problems = [], []
    for name in tracked_files(root):
        if name in skip or name.startswith(PAGES + "/"):
            continue
        path = os.path.join(root, name)
        try:
            with open(path, encoding="utf-8", newline="") as handle:
                text = handle.read()
        except (UnicodeDecodeError, OSError):
            continue
        new, unknown = relink_text(text, owner)
        problems += [f"{name}: no page has the anchor {anchor}" for anchor in unknown]
        if new != text:
            with open(path, "w", encoding="utf-8", newline="") as handle:
                handle.write(new)
            changed.append(name)
    return changed, problems


def main(argv=None):
    parser = argparse.ArgumentParser(prog="split_architecture.py", description=__doc__.splitlines()[0])
    parser.add_argument("command", choices=["split", "relink", "check"])
    parser.add_argument("old", nargs="?", help="the single-page architecture doc, for split and check")
    args = parser.parse_args(argv)
    if args.command != "relink" and not args.old:
        parser.error(f"{args.command} needs the old file")
    old = None
    if args.old:
        with open(args.old, encoding="utf-8", newline="") as handle:
            old = handle.read()
    if args.command == "split":
        sections = split(old, ROOT)
        print(f"wrote {len(sections)} pages under {PAGES} and the index {INDEX}")
        return 0
    if args.command == "relink":
        changed, problems = relink(ROOT)
        for name in changed:
            print(f"relinked {name}")
        for problem in problems:
            print(problem)
        return 1 if problems else 0
    problems = check(old, ROOT)
    for problem in problems:
        print(problem)
    print(f"checked the split of {args.old}, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())

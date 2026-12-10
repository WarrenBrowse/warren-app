#!/usr/bin/env python3
"""Fails when a string a shipped iOS screen looks up is missing from its string
catalog, or lacks one of the app's languages there.

    python3 scripts/check-string-catalogs.py <ios dir> <DerivedData dir>

The DerivedData dir is either one build's directory (the one holding Build/)
or the folder Xcode keeps them in, where the newest WarrenVPN-* is read.

Run it after a build: it reads two sources of keys.

1. What the compiler extracts into `.stringsdata` files (SwiftUI literals,
   `String(localized:)`, `LocalizedStringResource`), with the table each one
   names. The test bundles and the mock data target are skipped, and so is
   every key the compiler places on a `#Preview` line: preview text never
   ships.
2. What the compiler does not extract: `NSLocalizedString` calls, read from
   the Swift sources. Calls inside comments and `#Preview` blocks are skipped,
   and so are keys built by interpolation, which only exist at run time.

A missing key ships as its English text to every reader, and Xcode's catalog
sync only ever adds English, so neither the build nor the catalog says so.
This reports each one with the files that look it up. Read-only.
"""

import glob
import json
import os
import re
import sys
from collections import defaultdict

LANGUAGES = [
    "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb", "nl",
    "pl", "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-Hans", "zh-Hant",
]
SKIPPED_TARGETS = re.compile(r"Tests\.build$|MockData\.build$")
SKIPPED_SOURCES = re.compile(r"(^|/)[^/]*Tests/|(^|/)WarrenMockData/|(^|/)build/")

LITERAL = r'"((?:[^"\\\n]|\\.)*)"'
NS_LOCALIZED = re.compile(
    r"NSLocalizedString\(\s*(" + LITERAL + r"(?:\s*\+\s*" + LITERAL + r")*)"
    r"(?:\s*,\s*tableName:\s*\"(\w+)\")?"
)
PART = re.compile(LITERAL)


def catalog_path(ios, target, table):
    if table == "InfoPlist":
        return os.path.join(ios, "WarrenVPN/Supporting Files/InfoPlist.xcstrings")
    if target == "PacketTunnel" and table == "Localizable":
        return os.path.join(ios, "PacketTunnel/Localizable.xcstrings")
    return os.path.join(ios, "Assets", table + ".xcstrings")


def unescape(literal):
    return literal.replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\")


def preview_spans(text):
    """(start, end) offsets of every `#Preview` block, braces matched."""
    spans = []
    for match in re.finditer(r"^\s*#Preview\b", text, re.MULTILINE):
        opening = text.find("{", match.end())
        if opening < 0:
            continue
        depth, index = 0, opening
        while index < len(text):
            if text[index] == "{":
                depth += 1
            elif text[index] == "}":
                depth -= 1
                if depth == 0:
                    break
            index += 1
        spans.append((match.start(), index))
    return spans


def comment_spans(text):
    """(start, end) offsets of block comments and of lines that are a comment.
    A `//` after code on the same line is left alone: a URL in a string
    literal reads the same way."""
    spans = [(m.start(), m.end()) for m in re.finditer(r"/\*.*?\*/", text, re.DOTALL)]
    spans += [(m.start(), m.end()) for m in re.finditer(r"^[ \t]*//[^\n]*", text, re.MULTILINE)]
    return spans


def inside(offset, spans):
    return any(start <= offset < end for start, end in spans)


def build_directory(derived_data):
    """The build directory itself, or the newest WarrenVPN-* under Xcode's folder."""
    if os.path.isdir(os.path.join(derived_data, "Build")):
        return derived_data
    builds = glob.glob(os.path.join(derived_data, "WarrenVPN-*"))
    if not builds:
        sys.exit(f"no WarrenVPN build under {derived_data}: build the app first")
    return max(builds, key=os.path.getmtime)


def compiler_keys(ios, derived_data, uses):
    pattern = os.path.join(derived_data, "Build/Intermediates.noindex/**/*.stringsdata")
    for path in glob.glob(pattern, recursive=True):
        target_dir = path.split("/Intermediates.noindex/", 1)[1].split("/")[2]
        if SKIPPED_TARGETS.search(target_dir):
            continue
        target = target_dir[: -len(".build")]
        data = json.load(open(path, encoding="utf-8"))
        source = os.path.realpath(data["source"])
        if not os.path.exists(source):
            continue  # a file deleted since that build
        relative = os.path.relpath(source, ios)
        lines = open(source, encoding="utf-8").read().split("\n")
        for table, entries in data["tables"].items():
            for entry in entries:
                line = entry.get("location", {}).get("startingLine", 0)
                if 0 < line <= len(lines) and lines[line - 1].lstrip().startswith("#Preview"):
                    continue
                if entry["key"]:
                    uses[(catalog_path(ios, target, table), entry["key"])].add(relative)


def source_keys(ios, uses):
    for path in glob.glob(os.path.join(ios, "**/*.swift"), recursive=True):
        relative = os.path.relpath(path, ios)
        if SKIPPED_SOURCES.search(relative):
            continue
        text = open(path, encoding="utf-8").read()
        if "NSLocalizedString" not in text:
            continue
        skipped = preview_spans(text) + comment_spans(text)
        target = "PacketTunnel" if relative.startswith("PacketTunnel/") else "WarrenVPN"
        for match in NS_LOCALIZED.finditer(text):
            if inside(match.start(), skipped):
                continue
            key = unescape("".join(PART.findall(match.group(1))))
            if "\\(" in key:
                continue
            table = match.group(4) or "Localizable"
            uses[(catalog_path(ios, target, table), key)].add(relative)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    ios = os.path.realpath(sys.argv[1])
    derived_data = build_directory(os.path.realpath(sys.argv[2]))
    uses = defaultdict(set)
    compiler_keys(ios, derived_data, uses)
    if not uses:
        sys.exit(f"no .stringsdata under {derived_data}: build the app first")
    source_keys(ios, uses)

    catalogs = {}
    problems = []
    for (path, key), sources in sorted(uses.items()):
        if path not in catalogs:
            catalogs[path] = json.load(open(path, encoding="utf-8"))["strings"] if os.path.exists(path) else None
        catalog = catalogs[path]
        name = os.path.relpath(path, ios)
        where = ", ".join(sorted(sources))
        if catalog is None:
            problems.append(f"{name} does not exist: {key!r} ({where})")
        elif key not in catalog:
            problems.append(f"{name} lacks {key!r} ({where})")
        elif catalog[key].get("shouldTranslate") is not False:
            lacking = [lang for lang in LANGUAGES if lang not in catalog[key].get("localizations", {})]
            if lacking:
                problems.append(f"{name}: {key!r} lacks {', '.join(lacking)} ({where})")

    if problems:
        print(f"{len(problems)} string(s) a shipped screen looks up are not translated:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        sys.exit(1)
    print(f"{len(uses)} looked-up strings, each in its catalog in {len(LANGUAGES)} languages")


if __name__ == "__main__":
    main()

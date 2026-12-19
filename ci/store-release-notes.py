#!/usr/bin/env python3
"""Write the store release notes of one mobile platform from the CHANGELOG set.

    python3 ci/store-release-notes.py <ios|android> <version> <out dir> --style <appstore|play>

The App Store and Google Play show these notes to every user who updates, so
each language keeps only the items tagged for the platform shipped (or
untagged), without their `[Platform]` tag, within the store's length limit.
`appstore` writes `<locale>.txt` for ci/appstore-release.py; `play` writes
`whatsnew-<locale>`, the names r0adkll/upload-google-play reads.

The section of each changelog comes from ci/extract-changelog-section.sh, the
reader every other release-notes surface shares.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

# Changelog suffix -> store locale. Both stores spell these three the same.
LOCALES = {"": "en-US", "fr": "fr-FR", "ro": "ro"}

# Play refuses notes over 500 characters per language; App Store "What's New"
# allows 4000.
LIMITS = {"appstore": 4000, "play": 500}

# The App Store refuses an update with empty notes, and a platform can ship a
# release none of whose items names it.
FALLBACK = {
    "": "Fixes and improvements.",
    "fr": "Corrections et améliorations.",
    "ro": "Remedieri și îmbunătățiri.",
}

_ITEM = re.compile(r"^- (?:\[([^\]]+)\]\s*)?(.*)$")


def platform_items(section: str, platform: str) -> list[str]:
    """The items of a changelog section that apply to `platform`, tags removed."""
    items: list[tuple[set[str] | None, list[str]]] = []
    for line in section.splitlines():
        match = _ITEM.match(line)
        if match:
            tags = match.group(1)
            platforms = {t.strip().lower() for t in tags.split(",")} if tags else None
            items.append((platforms, [match.group(2).strip()]))
        elif line.startswith((" ", "\t")) and line.strip() and items:
            items[-1][1].append(line.strip())
        elif not line.strip() or line.startswith("#"):
            continue
    wanted = platform.lower()
    return [" ".join(words) for platforms, words in items if platforms is None or wanted in platforms]


def render(items: list[str], limit: int, fallback: str) -> str:
    """Bullet the items, keeping whole items while the text fits in `limit`."""
    if not items:
        return fallback
    lines: list[str] = []
    for item in items:
        line = f"• {item}"
        if len("\n".join(lines + [line])) <= limit:
            lines.append(line)
        elif not lines:
            cut = line[: limit - 1].rsplit(" ", 1)[0]
            lines.append(cut + "…")
            break
        else:
            break
    return "\n".join(lines)


def changelog_section(path: Path, version: str, repo: Path) -> str:
    result = subprocess.run(
        ["bash", str(repo / "ci" / "extract-changelog-section.sh"), str(path), version],
        capture_output=True, text=True, check=True,
    )
    return result.stdout


def write_notes(root: Path, platform: str, version: str, out: Path, style: str) -> None:
    repo = Path(__file__).resolve().parent.parent
    out.mkdir(parents=True, exist_ok=True)
    for suffix, locale in LOCALES.items():
        changelog = root / (f"CHANGELOG.{suffix}.md" if suffix else "CHANGELOG.md")
        section = changelog_section(changelog, version, repo) if changelog.exists() else ""
        if not section.strip():
            if not suffix:
                raise SystemExit(f"no [{version}] section in {changelog}")
            continue
        notes = render(platform_items(section, platform), LIMITS[style], FALLBACK[suffix])
        # The upload action sends a Play file verbatim, so a trailing newline
        # would count against the 500 characters.
        name, ending = (f"whatsnew-{locale}", "") if style == "play" else (f"{locale}.txt", "\n")
        (out / name).write_text(notes + ending, encoding="utf-8")
        print(f"wrote {out / name} ({len(notes)} characters)")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("platform", choices=["ios", "android"])
    parser.add_argument("version")
    parser.add_argument("out_dir")
    parser.add_argument("--style", choices=sorted(LIMITS), required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    write_notes(root, args.platform, args.version, Path(args.out_dir), args.style)


if __name__ == "__main__":
    sys.exit(main())

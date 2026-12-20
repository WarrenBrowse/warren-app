#!/usr/bin/env python3
"""Refuse a release asset that no CI job of the run that built it reported.

    ci/release-provenance.py <evidence file> <asset>...

The evidence is any text holding `<sha256>  <name>` lines, as `sha256sum`
prints them (with or without the timestamp a job log puts in front, with the
` *` binary marker of Git Bash): the logs of the source run's jobs, the
checksums of its artifacts, the sums a calling workflow handed over. Each
asset passes only when its own checksum is listed under its own name.

Exit 0 when every asset is accounted for, 1 otherwise.
"""

import hashlib
import re
import sys
from pathlib import Path

LINE = re.compile(r"(?:^|\s)([0-9a-f]{64}) [ *]([^\s/\\]+)\s*$")


def evidence(text):
    found = set()
    for line in text.splitlines():
        match = LINE.search(line)
        if match:
            found.add((match.group(1), match.group(2)))
    return found


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def main(argv):
    if len(argv) < 2:
        print("usage: release-provenance.py <evidence file> <asset>...", file=sys.stderr)
        return 1
    known = evidence(Path(argv[0]).read_text(errors="replace"))
    unproven = []
    for asset in map(Path, argv[1:]):
        if (sha256(asset), asset.name) in known:
            print(f"ok   {asset.name}: built by the source run")
        else:
            unproven.append(asset.name)
    for name in unproven:
        print(f"::error::{name} matches nothing the source run's jobs reported: not signing it", file=sys.stderr)
    return 1 if unproven else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

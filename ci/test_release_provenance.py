#!/usr/bin/env python3
"""Unit tests for ci/release-provenance.py.

The release signer puts WARRENBROWSE's signature on whatever a draft release
holds, and a draft can be written by anyone with write access to its
repository. So every asset must be one a CI job of the run that built the
release reported, byte for byte and under its name, before anything is signed.
"""

import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).with_name("release-provenance.py")


def sha(data):
    return hashlib.sha256(data).hexdigest()


class Provenance(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.assets = self.root / "assets"
        self.assets.mkdir()
        self.evidence = self.root / "evidence.txt"

    def tearDown(self):
        self.tmp.cleanup()

    def asset(self, name, data):
        path = self.assets / name
        path.write_bytes(data)
        return path

    def check(self, evidence, *assets):
        self.evidence.write_text(evidence)
        return subprocess.run(
            [sys.executable, "-I", str(CHECK), str(self.evidence), *map(str, assets)],
            capture_output=True,
            text=True,
        )

    def test_accepts_assets_whose_checksums_a_job_logged(self):
        pkg = self.asset("Warren-Helper.pkg", b"pkg")
        exe = self.asset("Warren-Helper-Setup.exe", b"exe")
        log = (
            "2026-12-19T05:25:59.1234567Z Run node scripts/release-host.mjs finalize\n"
            f"2026-12-19T05:26:00.0000000Z {sha(b'pkg')}  Warren-Helper.pkg\n"
            f"2026-12-19T05:26:00.0000001Z {sha(b'exe')}  Warren-Helper-Setup.exe\n"
        )
        result = self.check(log, pkg, exe)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_reads_the_binary_mode_marker_of_git_bash(self):
        exe = self.asset("warren-proxy-0.4.1-windows-x86_64.zip", b"zip")
        result = self.check(f"{sha(b'zip')} *warren-proxy-0.4.1-windows-x86_64.zip\n", exe)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_refuses_an_asset_no_job_reported(self):
        pkg = self.asset("Warren-Helper.pkg", b"swapped after the build")
        result = self.check(f"{sha(b'pkg')}  Warren-Helper.pkg\n", pkg)
        self.assertEqual(result.returncode, 1)
        self.assertIn("Warren-Helper.pkg", result.stderr)

    def test_refuses_known_bytes_under_another_name(self):
        renamed = self.asset("Warren-Helper-Setup.exe", b"pkg")
        result = self.check(f"{sha(b'pkg')}  Warren-Helper.pkg\n", renamed)
        self.assertEqual(result.returncode, 1)

    def test_refuses_to_pass_with_no_evidence_at_all(self):
        pkg = self.asset("Warren-Helper.pkg", b"pkg")
        result = self.check("nothing that looks like a checksum\n", pkg)
        self.assertEqual(result.returncode, 1)


if __name__ == "__main__":
    unittest.main()

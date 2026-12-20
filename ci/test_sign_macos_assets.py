#!/usr/bin/env python3
"""Unit tests for ci/sign-macos-assets.py.

The signer rewrites release assets in place, so what it must never do matters
as much as what it does: a tarball keeps every other member, its order and its
metadata; a Linux artifact or a checksum list is not touched; a package whose
payload it cannot re-sign is refused rather than half-signed.

Apple's tools are stand-ins that record their calls and mark the bytes they
"sign", so the suite runs on any host. A fake package is the "xar!" magic
followed by a tar of its expanded tree, which the pkgutil stand-in expands and
flattens.
"""

import io
import os
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SIGNER = Path(__file__).with_name("sign-macos-assets.py")
APP_ID = "Developer ID Application: WARRENBROWSE SRL (QMZ7W8K34G)"
INSTALLER_ID = "Developer ID Installer: WARRENBROWSE SRL (QMZ7W8K34G)"
PKG_MAGIC = b"xar!\0\x1c\0\x01"

STANDINS = {
    "codesign": """#!/bin/bash
echo "codesign $*" >> "$TOOL_LOG"
f="${@: -1}"
[ -n "$CODESIGN_FAILS" ] && { echo "$f: errSecInternalComponent" >&2; exit 1; }
printf '\\nCODESIGNED' >> "$f"
""",
    "pkgutil": """#!/bin/bash
echo "pkgutil $*" >> "$TOOL_LOG"
case "$1" in
--expand) mkdir -p "$3" && tail -c +9 "$2" | tar -xf - -C "$3" ;;
--flatten) { printf 'xar!\\0\\034\\0\\001'; tar -cf - -C "$2" .; } > "$3" ;;
*) exit 99 ;;
esac
""",
    "productsign": """#!/bin/bash
echo "productsign $*" >> "$TOOL_LOG"
in="${@: -2:1}"; out="${@: -1}"
cp "$in" "$out" && printf 'PRODUCTSIGNED' >> "$out"
""",
    "ditto": """#!/bin/bash
echo "ditto $*" >> "$TOOL_LOG"
src="${@: -2:1}"; out="${@: -1}"
(cd "$(dirname "$src")" && find "$(basename "$src")" -type f | sort) > "$out"
""",
    "notarize": """#!/bin/bash
echo "notarize $*" >> "$TOOL_LOG"
[ -n "$NOTARY_FAILS" ] && exit 1
cp "$1" "$TOOL_DIR/submitted-$(basename "$1")"
case "$1" in *.pkg) printf 'STAPLED' >> "$1" ;; esac
""",
}


def macho(tag=b""):
    return struct.pack("<IiiIIIII", 0xFEEDFACF, 0x0100000C, 0, 2, 0, 0, 0, 0) + b"\0" * 32 + tag


def elf():
    return b"\x7fELF\x02\x01\x01" + b"\0" * 57


def tar_gz(members):
    """members: (name, data or None for a directory, mode, uid, mtime)."""
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz", format=tarfile.PAX_FORMAT) as tar:
        for name, data, mode, uid, mtime in members:
            info = tarfile.TarInfo(name)
            info.mode, info.uid, info.gid, info.mtime = mode, uid, uid, mtime
            info.uname = info.gname = "builder" if uid else "root"
            if data is None:
                info.type = tarfile.DIRTYPE
                tar.addfile(info)
            else:
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def read_tar(path):
    with tarfile.open(path) as tar:
        return [
            (m.name, m.type, m.mode, m.uid, m.gid, m.uname, m.mtime, tar.extractfile(m).read() if m.isfile() else None)
            for m in tar.getmembers()
        ]


def fake_pkg(tree):
    """tree: {relative path: bytes}"""
    with tempfile.TemporaryDirectory() as tmp:
        for rel, data in tree.items():
            path = Path(tmp, rel)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            path.chmod(0o755)
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w") as tar:
            tar.add(tmp, arcname=".")
        return PKG_MAGIC + buf.getvalue()


def read_pkg(path):
    data = Path(path).read_bytes()
    assert data.startswith(PKG_MAGIC)
    body = data[len(PKG_MAGIC):]
    trailer = b""
    if body.endswith(b"STAPLED"):
        body, trailer = body[: -len(b"STAPLED")], b"STAPLED" + trailer
    if body.endswith(b"PRODUCTSIGNED"):
        body, trailer = body[: -len(b"PRODUCTSIGNED")], b"PRODUCTSIGNED" + trailer
    with tarfile.open(fileobj=io.BytesIO(body)) as tar:
        files = {m.name.removeprefix("./"): tar.extractfile(m).read() for m in tar.getmembers() if m.isfile()}
    return files, trailer


class Signer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, body in STANDINS.items():
            tool = self.bin / name
            tool.write_text(body)
            tool.chmod(tool.stat().st_mode | stat.S_IXUSR)
        self.log = self.root / "tools.log"
        self.log.write_text("")
        self.keychain = self.root / "signing.keychain-db"
        self.keychain.write_text("")
        self.assets = self.root / "assets"
        self.assets.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def asset(self, name, data):
        path = self.assets / name
        path.write_bytes(data)
        return path

    def sign(self, **env):
        full = dict(
            os.environ,
            PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
            TOOL_LOG=str(self.log),
            TOOL_DIR=str(self.root),
            WARREN_SIGN_KEYCHAIN=str(self.keychain),
            WARREN_NOTARIZE_SCRIPT=str(self.bin / "notarize"),
        )
        full.update(env)
        return subprocess.run(
            [sys.executable, "-I", str(SIGNER), str(self.assets)], env=full, capture_output=True, text=True
        )

    def calls(self, tool):
        return [line for line in self.log.read_text().splitlines() if line.startswith(tool + " ")]

    def assertSigned(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


class BareBinary(Signer):
    def test_signs_it_with_the_application_identity_hardened_and_timestamped(self):
        path = self.asset("warren-host-macos-universal", macho())
        self.assertSigned(self.sign())
        self.assertTrue(path.read_bytes().endswith(b"CODESIGNED"))
        (call,) = self.calls("codesign")
        self.assertIn("--options runtime", call)
        self.assertIn("--timestamp", call)
        self.assertIn(f"--sign {APP_ID}", call)
        self.assertIn(f"--keychain {self.keychain}", call)

    def test_submits_it_for_notarization_in_a_zip_and_staples_nothing(self):
        self.asset("warren-host-macos-universal", macho())
        self.assertSigned(self.sign())
        (call,) = self.calls("notarize")
        self.assertTrue(call.endswith(".zip"), call)
        listing = next(self.root.glob("submitted-*.zip")).read_text()
        self.assertIn("warren-host-macos-universal", listing)


class Tarball(Signer):
    MEMBERS = [
        ("warren-headless-1.1.76-macos-universal/", None, 0o755, 0, 1766140000),
        ("warren-headless-1.1.76-macos-universal/install.sh", b"#!/bin/sh\n", 0o755, 0, 1766140001),
        ("warren-headless-1.1.76-macos-universal/bin/", None, 0o755, 0, 1766140002),
        ("warren-headless-1.1.76-macos-universal/bin/warren-daemon", macho(b"daemon"), 0o755, 0, 1766140003),
        ("warren-headless-1.1.76-macos-universal/resources.json", b"{}", 0o644, 0, 1766140004),
        ("warren-headless-1.1.76-macos-universal/bin/warren", macho(b"cli"), 0o755, 0, 1766140005),
    ]

    def test_signs_every_binary_inside_and_keeps_every_other_member_as_it_was(self):
        path = self.asset("warren-headless-1.1.76-macos-universal.tar.gz", tar_gz(self.MEMBERS))
        before = read_tar(path)
        self.assertSigned(self.sign())
        after = read_tar(path)
        self.assertEqual([m[:7] for m in after], [m[:7] for m in before])
        for (name, _, _, _, _, _, _, old), (_, _, _, _, _, _, _, new) in zip(before, after):
            if name.endswith(("/warren-daemon", "/warren")):
                self.assertEqual(new, old + b"\nCODESIGNED", name)
            else:
                self.assertEqual(new, old, name)

    def test_signs_each_binary_under_its_own_file_name(self):
        # codesign takes a bare binary's identifier from its file name.
        self.asset("warren-headless-1.1.76-macos-universal.tar.gz", tar_gz(self.MEMBERS))
        self.assertSigned(self.sign())
        signed = sorted(Path(call.split()[-1]).name for call in self.calls("codesign"))
        self.assertEqual(signed, ["warren", "warren-daemon"])

    def test_keeps_the_owner_of_a_member_built_by_a_user(self):
        path = self.asset(
            "warren-proxy-0.4.0-macos-aarch64.tar.gz", tar_gz([("warren-proxy", macho(), 0o755, 501, 1766140000)])
        )
        self.assertSigned(self.sign())
        ((name, _, mode, uid, gid, uname, _, data),) = read_tar(path)
        self.assertEqual((name, mode, uid, gid, uname), ("warren-proxy", 0o755, 501, 501, "builder"))
        self.assertTrue(data.endswith(b"CODESIGNED"))

    def test_submits_the_binaries_it_holds_for_notarization(self):
        self.asset("warren-headless-1.1.76-macos-universal.tar.gz", tar_gz(self.MEMBERS))
        self.assertSigned(self.sign())
        listing = next(self.root.glob("submitted-*.zip")).read_text()
        self.assertIn("bin/warren-daemon", listing)
        self.assertIn("bin/warren\n", listing)

    def test_leaves_a_linux_tarball_byte_for_byte(self):
        data = tar_gz([("warren-proxy", elf(), 0o755, 0, 1766140000)])
        path = self.asset("warren-proxy-0.4.0-linux-x86_64-musl.tar.gz", data)
        self.assertSigned(self.sign())
        self.assertEqual(path.read_bytes(), data)
        self.assertEqual(self.calls("codesign") + self.calls("notarize"), [])


class InstallerPackage(Signer):
    TREE = {
        "Distribution": b"<installer-gui-script/>",
        "helper.pkg/PackageInfo": b"<pkg-info/>",
        "helper.pkg/Scripts/postinstall": b"#!/bin/sh\n",
        "helper.pkg/Scripts/warren-host": macho(b"host"),
    }

    def test_signs_the_binary_its_scripts_carry_then_the_package(self):
        path = self.asset("Warren-Helper.pkg", fake_pkg(self.TREE))
        self.assertSigned(self.sign())
        files, trailer = read_pkg(path)
        self.assertEqual(files["helper.pkg/Scripts/warren-host"], macho(b"host") + b"\nCODESIGNED")
        for rel in ("Distribution", "helper.pkg/PackageInfo", "helper.pkg/Scripts/postinstall"):
            self.assertEqual(files[rel], self.TREE[rel], rel)
        self.assertTrue(trailer.startswith(b"PRODUCTSIGNED"))
        (call,) = self.calls("productsign")
        self.assertIn(f"--sign {INSTALLER_ID}", call)
        self.assertIn("--timestamp", call)
        self.assertIn(f"--keychain {self.keychain}", call)

    def test_notarizes_and_staples_the_signed_package(self):
        path = self.asset("Warren-Helper.pkg", fake_pkg(self.TREE))
        self.assertSigned(self.sign())
        self.assertIn(f"notarize {path}", self.calls("notarize"))
        self.assertTrue(path.read_bytes().endswith(b"PRODUCTSIGNEDSTAPLED"))

    def test_refuses_a_package_with_a_payload_and_leaves_it_alone(self):
        # Re-signing a payload means rebuilding its archive and bill of
        # materials: a package that has one is signed by the build that made it.
        tree = dict(self.TREE, **{"helper.pkg/Payload": b"payload"})
        data = fake_pkg(tree)
        path = self.asset("Warren-Helper.pkg", data)
        result = self.sign()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("payload", result.stderr)
        self.assertEqual(path.read_bytes(), data)


class Boundaries(Signer):
    def test_touches_nothing_that_is_not_a_macos_artifact(self):
        files = {
            "SHA256SUMS": b"0" * 64 + b"  x\n",
            "install.sh": b"#!/bin/sh\n",
            "Warren-Helper-Setup.exe": b"MZ" + b"\0" * 62,
            "warren-host-linux-x86_64": elf(),
        }
        for name, data in files.items():
            self.asset(name, data)
        self.assertSigned(self.sign())
        for name, data in files.items():
            self.assertEqual((self.assets / name).read_bytes(), data, name)
        self.assertEqual(self.log.read_text(), "")

    def test_fails_when_codesign_fails(self):
        self.asset("warren-proxy", macho())
        result = self.sign(CODESIGN_FAILS="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.calls("notarize"), [])

    def test_fails_when_the_notary_service_refuses(self):
        self.asset("warren-proxy", macho())
        self.assertNotEqual(self.sign(NOTARY_FAILS="1").returncode, 0)

    def test_refuses_to_start_without_a_signing_keychain(self):
        path = self.asset("warren-proxy", macho())
        result = self.sign(WARREN_SIGN_KEYCHAIN="")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(path.read_bytes(), macho())


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Unit tests for ci/sign-windows-assets.py.

The signer rewrites release assets in place with the Certum certificate that
SimplySign opens on the runner. It signs only what carries no signature at
all: the drivers the headless bundle takes from their vendors keep the
vendor's. A zip keeps every other member and its metadata.

signtool is a stand-in that writes a fake certificate table into the PE it
"signs", so the suite runs on any host.
"""

import io
import os
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

SIGNER = Path(__file__).with_name("sign-windows-assets.py")
THUMBPRINT = "0123456789ABCDEF0123456789ABCDEF01234567"
OPTIONAL = 0x40 + 4 + 20
SECURITY_ENTRY = OPTIONAL + 112 + 4 * 8

SIGNTOOL = f"""#!/usr/bin/env python3
import os, struct, sys
args = sys.argv[1:]
with open(os.environ["TOOL_LOG"], "a") as log:
    log.write("signtool " + " ".join(args) + "\\n")
valued = {{"-tr", "-td", "-fd", "-d", "-du", "-sha1"}}
files, i = [], 1
while i < len(args):
    if args[i] in valued:
        i += 2
    elif args[i].startswith("-"):
        i += 1
    else:
        files.append(args[i]); i += 1
counter = os.environ.get("SIGNTOOL_FAILURES_FILE")
if args[0] == "sign" and counter and os.path.exists(counter):
    left = int(open(counter).read())
    if left > 0:
        open(counter, "w").write(str(left - 1))
        print("SignTool Error: The specified timestamp server either could not be reached", file=sys.stderr)
        sys.exit(1)
for f in files:
    data = bytearray(open(f, "rb").read())
    if args[0] == "sign":
        struct.pack_into("<II", data, {SECURITY_ENTRY}, len(data), 8)
        data += b"CERTUM!!"
        open(f, "wb").write(data)
    elif args[0] == "verify":
        if os.environ.get("VERIFY_FAILS") or struct.unpack_from("<II", data, {SECURITY_ENTRY})[1] == 0:
            print("SignTool Error: No signature found.", file=sys.stderr)
            sys.exit(1)
"""


def pe(tag=b"", signed=False):
    data = bytearray(b"MZ" + b"\0" * 0x3A + struct.pack("<I", 0x40))
    data += b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, 0, 0, 0, 0, 240, 0x22)
    optional = bytearray(240)
    struct.pack_into("<H", optional, 0, 0x20B)
    struct.pack_into("<I", optional, 108, 16)
    data += optional + tag
    if signed:
        struct.pack_into("<II", data, SECURITY_ENTRY, len(data), 8)
        data += b"VENDOR!!"
    return bytes(data)


def has_certificate(data):
    return struct.unpack_from("<II", data, SECURITY_ENTRY)[1] != 0


def zip_of(members):
    """members: (name, data or None for a directory, date_time, unix mode)."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, data, date_time, mode in members:
            info = zipfile.ZipInfo(name, date_time)
            info.external_attr = mode << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, b"" if data is None else data)
    return buf.getvalue()


def read_zip(path):
    with zipfile.ZipFile(path) as z:
        return [(i.filename, i.date_time, i.external_attr, z.read(i)) for i in z.infolist()]


class Signer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.signtool = self.root / "signtool"
        self.signtool.write_text(SIGNTOOL)
        self.signtool.chmod(self.signtool.stat().st_mode | stat.S_IXUSR)
        self.log = self.root / "tools.log"
        self.log.write_text("")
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
            TOOL_LOG=str(self.log),
            WARREN_SIGNTOOL=str(self.signtool),
            SIMPLYSIGN_CERT_SHA1="01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67",
            WARREN_SIGN_DESCRIPTION="Warren Helper",
            WARREN_SIGN_URL="https://github.com/WarrenBrowse/warren-sdk-ts",
            WARREN_SIGN_RETRY_SECONDS="0",
        )
        full.update(env)
        return subprocess.run(
            [sys.executable, "-I", str(SIGNER), str(self.assets)], env=full, capture_output=True, text=True
        )

    def calls(self, verb):
        return [line for line in self.log.read_text().splitlines() if line.startswith(f"signtool {verb} ")]

    def assertSigned(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


class BareExecutable(Signer):
    def test_signs_it_with_the_certum_certificate_and_an_rfc3161_timestamp(self):
        path = self.asset("Warren-Helper-Setup.exe", pe())
        self.assertSigned(self.sign())
        self.assertTrue(has_certificate(path.read_bytes()))
        (call,) = self.calls("sign")
        for part in (
            f"-sha1 {THUMBPRINT}",
            "-tr http://timestamp.digicert.com",
            "-td sha256",
            "-fd sha256",
            "-d Warren Helper",
            "-du https://github.com/WarrenBrowse/warren-sdk-ts",
        ):
            self.assertIn(part, call)

    def test_verifies_what_it_signed(self):
        path = self.asset("Warren-Helper-Setup.exe", pe())
        self.assertSigned(self.sign())
        (call,) = self.calls("verify")
        self.assertIn("-pa", call)
        self.assertTrue(call.endswith(path.name), call)

    def test_retries_a_timestamp_server_that_did_not_answer(self):
        counter = self.root / "failures"
        counter.write_text("2")
        path = self.asset("warren.exe", pe())
        self.assertSigned(self.sign(SIGNTOOL_FAILURES_FILE=str(counter)))
        self.assertEqual(len(self.calls("sign")), 3)
        self.assertTrue(has_certificate(path.read_bytes()))

    def test_gives_up_after_three_attempts(self):
        counter = self.root / "failures"
        counter.write_text("3")
        self.asset("warren.exe", pe())
        result = self.sign(SIGNTOOL_FAILURES_FILE=str(counter))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.calls("sign")), 3)

    def test_fails_when_the_signature_does_not_verify(self):
        self.asset("warren.exe", pe())
        self.assertNotEqual(self.sign(VERIFY_FAILS="1").returncode, 0)

    def test_leaves_an_executable_that_already_carries_a_signature(self):
        data = pe(signed=True)
        path = self.asset("warren.exe", data)
        self.assertSigned(self.sign())
        self.assertEqual(path.read_bytes(), data)
        self.assertEqual(self.calls("sign"), [])


class Zip(Signer):
    MEMBERS = [
        ("warren-headless-1.1.76-windows-x64/", None, (2026, 12, 19, 10, 51, 0), 0o40755),
        ("warren-headless-1.1.76-windows-x64/BUNDLE-INFO", b"version 1.1.76\n", (2026, 12, 19, 10, 51, 2), 0o644),
        ("warren-headless-1.1.76-windows-x64/warren-daemon.exe", pe(b"daemon"), (2026, 12, 19, 10, 51, 4), 0o755),
        ("warren-headless-1.1.76-windows-x64/wintun.dll", pe(b"wintun", signed=True), (2026, 12, 19, 10, 51, 6), 0o644),
        ("warren-headless-1.1.76-windows-x64/winfw.dll", pe(b"winfw"), (2026, 12, 19, 10, 51, 8), 0o644),
    ]

    def test_signs_the_unsigned_executables_and_keeps_every_other_member_as_it_was(self):
        path = self.asset("warren-headless-1.1.76-windows-x64.zip", zip_of(self.MEMBERS))
        before = read_zip(path)
        self.assertSigned(self.sign())
        after = read_zip(path)
        self.assertEqual([m[:3] for m in after], [m[:3] for m in before])
        for (name, _, _, old), (_, _, _, new) in zip(before, after):
            if name.endswith(("warren-daemon.exe", "winfw.dll")):
                self.assertTrue(has_certificate(new), name)
                self.assertTrue(new.startswith(old[: SECURITY_ENTRY]), name)
            else:
                self.assertEqual(new, old, name)

    def test_signs_all_of_an_archives_executables_in_one_call(self):
        self.asset("warren-headless-1.1.76-windows-x64.zip", zip_of(self.MEMBERS))
        self.assertSigned(self.sign())
        (call,) = self.calls("sign")
        self.assertIn("warren-daemon.exe", call)
        self.assertIn("winfw.dll", call)
        self.assertNotIn("wintun.dll", call)

    def test_leaves_a_zip_with_nothing_to_sign_byte_for_byte(self):
        data = zip_of([("wintun.dll", pe(signed=True), (2026, 12, 19, 10, 51, 6), 0o644)])
        path = self.asset("vendor.zip", data)
        self.assertSigned(self.sign())
        self.assertEqual(path.read_bytes(), data)


class Boundaries(Signer):
    def test_touches_nothing_that_is_not_a_windows_artifact(self):
        files = {
            "SHA256SUMS": b"0" * 64 + b"  x\n",
            "install.ps1": b"Write-Host hi\n",
            "Warren-Helper.pkg": b"xar!\0\x1c\0\x01" + b"\0" * 32,
            "warren-host-linux-x86_64": b"\x7fELF" + b"\0" * 60,
            "warren-host-macos-universal": struct.pack(">II", 0xCAFEBABE, 2) + b"\0" * 56,
        }
        for name, data in files.items():
            self.asset(name, data)
        self.assertSigned(self.sign())
        for name, data in files.items():
            self.assertEqual((self.assets / name).read_bytes(), data, name)
        self.assertEqual(self.log.read_text(), "")

    def test_refuses_to_start_without_the_certificate_thumbprint(self):
        data = pe()
        path = self.asset("warren.exe", data)
        result = self.sign(SIMPLYSIGN_CERT_SHA1="")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(path.read_bytes(), data)


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Refuse a release that carries an unsigned macOS or Windows artifact.

    ci/check-release-signatures.py [--platform macos|windows]... [--require macos|windows]... <file>...

Every file is read for what it is, whatever its name: an installer package, a
Mach-O binary, a PE file, or a .tar.gz / .zip holding any of them (each member
is checked in turn, and a package's scripts and payload too). Anything else
(Linux binaries, checksum lists, scripts) is not this gate's business.

* Mach-O: a valid signature by "Developer ID Application: WARRENBROWSE SRL
  (QMZ7W8K34G)" on every slice, the hardened runtime, a secure timestamp, and
  a notary ticket Gatekeeper finds (`spctl --assess --type install`, the only
  assessment that answers for a command-line tool: `--type exec` calls it "not
  an app", and Apple staples no ticket to a bare binary).
* Installer package: signed by "Developer ID Installer: WARRENBROWSE SRL
  (QMZ7W8K34G)" with a trusted timestamp, notarized, the ticket stapled, and
  every Mach-O it carries held to the rule above.
* PE: an Authenticode signature by WARRENBROWSE S.R.L. that verifies against
  the trust store, with an RFC 3161 timestamp, so it outlives the certificate.
  The two drivers the headless bundle takes from their vendors (wintun.dll,
  WireGuard LLC; mullvad-split-tunnel.sys, Mullvad VPN AB) keep their own
  signature and are only required to carry one.

`--require <platform>` fails when no artifact of that platform is among the
files at all: a release whose macOS asset vanished must not pass as one with
nothing unsigned in it. `--platform <platform>` checks that platform's
artifacts only (default: both); a beta release signs macOS only, as the beta
app does.

Exit 0 when every artifact passes, 1 when one does not, 2 when the check could
not run (a tool is missing, a required platform is absent).

The trust store for Authenticode is macOS's system roots unless
WARREN_SIGNATURE_CA_FILE names a PEM bundle.
"""

import argparse
import os
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

APPLE_TEAM = "QMZ7W8K34G"
APPLE_APPLICATION = f"Developer ID Application: WARRENBROWSE SRL ({APPLE_TEAM})"
APPLE_INSTALLER = f"Developer ID Installer: WARRENBROWSE SRL ({APPLE_TEAM})"
WINDOWS_SIGNER = "WARRENBROWSE S.R.L."
THIRD_PARTY_PE = {"wintun.dll", "mullvad-split-tunnel.sys"}
SYSTEM_ROOTS = "/System/Library/Keychains/SystemRootCertificates.keychain"

MACHO_MAGICS = {0xFEEDFACE, 0xFEEDFACF, 0xCEFAEDFE, 0xCFFAEDFE}
FAT_MAGICS = {0xCAFEBABE, 0xCAFEBABF}


class Unrunnable(Exception):
    """The check cannot reach a verdict (a missing tool)."""


def kind(path):
    """What a file is: 'pkg', 'macho', 'pe', 'tar', 'zip' or None."""
    try:
        with open(path, "rb") as f:
            head = f.read(64)
    except OSError:
        return None
    if head[:4] == b"xar!":
        return "pkg"
    if len(head) >= 8:
        (magic,) = struct.unpack_from(">I", head)
        if magic in MACHO_MAGICS:
            return "macho"
        # 0xCAFEBABE also opens a Java class file, whose next word is a version
        # number far above any plausible slice count.
        if magic in FAT_MAGICS and 0 < struct.unpack_from(">I", head, 4)[0] <= 16:
            return "macho"
    if head[:2] == b"MZ" and len(head) >= 0x40:
        offset = struct.unpack_from("<I", head, 0x3C)[0]
        with open(path, "rb") as f:
            f.seek(offset)
            if f.read(4) == b"PE\0\0":
                return "pe"
    if head[:2] == b"\x1f\x8b" and tarfile.is_tarfile(path):
        return "tar"
    if head[:4] == b"PK\x03\x04" and zipfile.is_zipfile(path):
        return "zip"
    return None


def run(tool, *args):
    exe = shutil.which(tool)
    if exe is None:
        raise Unrunnable(f"{tool} is not on PATH")
    result = subprocess.run([exe, *args], capture_output=True, text=True)
    return result.returncode, result.stdout + result.stderr


class Gate:
    def __init__(self, ca_file, checked):
        self.ca_file = ca_file
        self.checked = checked
        self.failures = []
        self.platforms = set()

    def fail(self, label, reason):
        self.failures.append(f"{label}: {reason}")
        print(f"FAIL {label}: {reason}", file=sys.stderr)

    def ok(self, label, what):
        print(f"ok   {label}: {what}")

    def check(self, path, label):
        found = kind(path)
        platform = {"macho": "macos", "pkg": "macos", "pe": "windows"}.get(found)
        if platform and platform not in self.checked:
            return
        if found == "macho":
            self.platforms.add("macos")
            self.macho(path, label)
        elif found == "pkg":
            self.platforms.add("macos")
            self.pkg(path, label)
        elif found == "pe":
            self.platforms.add("windows")
            self.pe(path, label)
        elif found in ("tar", "zip"):
            self.archive(path, label, found)

    def macho(self, path, label):
        code, out = run("codesign", "--verify", "--strict", "--all-architectures", str(path))
        if code != 0:
            why = (out.strip().splitlines() or ["codesign failed"])[-1].split(": ", 1)[-1]
            self.fail(label, f"not signed with a valid signature ({why})")
            return
        _, archs = run("lipo", "-archs", str(path))
        reasons = []
        for arch in archs.split() or [""]:
            args = ["-dv", "--verbose=4"] + (["--arch", arch] if arch else []) + [str(path)]
            _, info = run("codesign", *args)
            slice_name = f" ({arch} slice)" if arch else ""
            if f"Authority={APPLE_APPLICATION}" not in info or f"TeamIdentifier={APPLE_TEAM}" not in info:
                reasons.append(f"not signed by {APPLE_APPLICATION}{slice_name}")
            elif not re.search(r"flags=0x[0-9a-f]+\([^)]*\bruntime\b", info):
                reasons.append(f"no hardened runtime{slice_name}")
            elif not re.search(r"^Timestamp=", info, re.M):
                reasons.append(f"no secure timestamp{slice_name}")
        if reasons:
            self.fail(label, "; ".join(reasons))
            return
        if not self.notarized(path):
            self.fail(label, "Gatekeeper finds no notarization ticket for it")
            return
        self.ok(label, "Developer ID, hardened runtime, timestamped, notarized")

    def notarized(self, path):
        code, out = run("spctl", "--assess", "-vv", "--type", "install", str(path))
        return code == 0 and "source=Notarized Developer ID" in out

    def pkg(self, path, label):
        _, out = run("pkgutil", "--check-signature", str(path))
        reasons = []
        if "Status: signed by a developer certificate issued by Apple for distribution" not in out:
            reasons.append(f"not signed by {APPLE_INSTALLER}")
        elif not re.search(r"^\s*1\. " + re.escape(APPLE_INSTALLER) + r"$", out, re.M):
            reasons.append(f"not signed by {APPLE_INSTALLER}")
        elif "Signed with a trusted timestamp" not in out:
            reasons.append("no trusted timestamp")
        elif "Notarization: trusted by the Apple notary service" not in out or not self.notarized(path):
            reasons.append("not notarized")
        else:
            code, _ = run("xcrun", "stapler", "validate", str(path))
            if code != 0:
                reasons.append("no stapled notarization ticket")
        if reasons:
            self.fail(label, "; ".join(reasons))
        else:
            self.ok(label, "Developer ID Installer, timestamped, notarized, ticket stapled")
        with tempfile.TemporaryDirectory() as tmp:
            expanded = Path(tmp) / "expanded"
            code, out = run("pkgutil", "--expand-full", str(path), str(expanded))
            if code != 0:
                self.fail(label, f"cannot be expanded ({out.strip()})")
                return
            self.tree(expanded, label)

    def pe(self, path, label):
        if Path(path).name in THIRD_PARTY_PE:
            # osslsigncode refuses an -out that exists, /dev/null included.
            with tempfile.TemporaryDirectory() as tmp:
                code, _ = run(
                    "osslsigncode", "extract-signature", "-in", str(path), "-out", str(Path(tmp) / "sig.der")
                )
            if code != 0:
                self.fail(label, "carries no Authenticode signature (its vendor signs it)")
            else:
                self.ok(label, "vendor-signed third-party driver")
            return
        code, out = run(
            "osslsigncode", "verify", "-CAfile", self.ca_file, "-TSA-CAfile", self.ca_file, "-in", str(path)
        )
        signer = re.search(r"Signer #0:\s*\n\s*Subject: (.*)", out)
        if code != 0 or signer is None:
            self.fail(label, "no Authenticode signature that verifies")
        elif not re.search(r"(^|,)CN=" + re.escape(WINDOWS_SIGNER) + r"(,|$)", signer.group(1)):
            self.fail(label, f"signed by {signer.group(1)}, not {WINDOWS_SIGNER}")
        elif not re.search(r"^\s*Timestamp time: ", out, re.M):
            self.fail(label, "its Authenticode signature carries no timestamp")
        else:
            self.ok(label, f"Authenticode by {WINDOWS_SIGNER}, timestamped")

    def archive(self, path, label, found):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            if found == "tar":
                with tarfile.open(path) as tar:
                    members = [m for m in tar.getmembers() if m.isfile() or m.isdir()]
                    for member in members:
                        target = (root / member.name).resolve()
                        if root.resolve() not in target.parents and target != root.resolve():
                            self.fail(label, f"member {member.name} escapes the archive")
                            return
                    safe = {"filter": "data"} if hasattr(tarfile, "data_filter") else {}
                    tar.extractall(root, members=members, **safe)
            else:
                with zipfile.ZipFile(path) as z:
                    z.extractall(root)
            self.tree(root, label)

    def tree(self, root, label):
        for path in sorted(p for p in Path(root).rglob("*") if p.is_file() and not p.is_symlink()):
            self.check(path, f"{label}!{path.relative_to(root).as_posix()}")


def ca_file(tmp):
    given = os.environ.get("WARREN_SIGNATURE_CA_FILE")
    if given:
        return given
    code, out = run("security", "find-certificate", "-a", "-p", SYSTEM_ROOTS)
    if code != 0 or "BEGIN CERTIFICATE" not in out:
        raise Unrunnable("cannot read the system root certificates")
    path = Path(tmp) / "roots.pem"
    path.write_text(out)
    return str(path)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--platform", action="append", choices=["macos", "windows"], default=[])
    parser.add_argument("--require", action="append", choices=["macos", "windows"], default=[])
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args(argv)
    checked = set(args.platform or ["macos", "windows"])
    try:
        with tempfile.TemporaryDirectory() as tmp:
            gate = Gate(ca_file(tmp) if "windows" in checked else "", checked)
            for path in args.files:
                gate.check(path, path.name)
    except Unrunnable as e:
        print(f"::error::the signature check cannot run: {e}", file=sys.stderr)
        return 2
    missing = sorted(set(args.require) - gate.platforms)
    if gate.failures:
        print(f"::error::{len(gate.failures)} artifact(s) are not signed for release:", file=sys.stderr)
        for failure in gate.failures:
            print(f"::error::  {failure}", file=sys.stderr)
        return 1
    if missing:
        print(f"::error::no {' and no '.join(missing)} artifact among the files checked", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

#!/usr/bin/env python3
"""Sign and notarize, in place, the macOS artifacts of a release directory.

    ci/sign-macos-assets.py <dir>

Every file directly in <dir> is read for what it is:

* a Mach-O binary is signed with the Developer ID Application identity, the
  hardened runtime and a secure timestamp, Apple's three conditions for
  notarization;
* a .tar.gz is rewritten with each Mach-O member signed that way, and every
  other member, the order, the modes, the owners and the times left as they
  were;
* a flat installer package has the binaries its scripts carry signed, is
  flattened again and signed with the Developer ID Installer identity. A
  package with a payload is refused: re-signing a payload means rebuilding its
  archive and bill of materials, so such a package is signed by the build that
  makes it, as the app's is.

Anything else (Linux binaries, Windows files, checksum lists) is left alone.

Then every package is notarized and its ticket stapled, and every binary goes
to the notary service in one zip. Apple staples no ticket to a bare binary:
Gatekeeper fetches it online by the binary's code hash.

Environment:
  WARREN_SIGN_KEYCHAIN            keychain holding both identities (required)
  WARREN_SIGN_APP_IDENTITY        default "Developer ID Application: WARRENBROWSE SRL (QMZ7W8K34G)"
  WARREN_SIGN_INSTALLER_IDENTITY  default "Developer ID Installer: WARRENBROWSE SRL (QMZ7W8K34G)"
  WARREN_NOTARIZE_SCRIPT          default ci/notarize-pkg.sh, run once per submission

Exit 0 when everything was signed and notarized, 1 on a failure, 2 when the
signer cannot start.
"""

import os
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEAM = "WARRENBROWSE SRL (QMZ7W8K34G)"
MACHO_MAGICS = {0xFEEDFACE, 0xFEEDFACF, 0xCEFAEDFE, 0xCFFAEDFE}
FAT_MAGICS = {0xCAFEBABE, 0xCAFEBABF}


class Refused(Exception):
    pass


def is_macho(head):
    if len(head) < 8:
        return False
    magic, second = struct.unpack_from(">II", head)
    # 0xCAFEBABE also opens a Java class file, whose next word is a version
    # number far above any plausible slice count.
    return magic in MACHO_MAGICS or (magic in FAT_MAGICS and 0 < second <= 16)


def head_of(path, size=8):
    with open(path, "rb") as f:
        return f.read(size)


def run(*args):
    result = subprocess.run(list(args), capture_output=True, text=True)
    if result.stdout:
        print(result.stdout, end="")
    if result.returncode != 0:
        raise Refused(f"{Path(args[0]).name} failed ({result.returncode}): {result.stderr.strip()}")
    return result


class MacSigner:
    def __init__(self, keychain, app_identity, installer_identity, notarize):
        self.keychain = keychain
        self.app_identity = app_identity
        self.installer_identity = installer_identity
        self.notarize_script = notarize
        self.binaries = []
        self.packages = []

    def codesign(self, path, label):
        run(
            "codesign", "--force", "--options", "runtime", "--timestamp",
            "--sign", self.app_identity, "--keychain", self.keychain, str(path),
        )
        self.binaries.append((label, Path(path)))
        print(f"signed {label}")

    def sign_file(self, path, work):
        head = head_of(path, 64)
        if is_macho(head):
            keep = work / "binaries" / path.name
            keep.parent.mkdir(parents=True, exist_ok=True)
            self.codesign(path, path.name)
            shutil.copy2(path, keep)
            self.binaries[-1] = (path.name, keep)
        elif head[:4] == b"xar!":
            self.sign_package(path, work)
        elif head[:2] == b"\x1f\x8b" and tarfile.is_tarfile(path):
            self.sign_tarball(path, work)

    def sign_tarball(self, path, work):
        with tarfile.open(path) as tar:
            members = tar.getmembers()
            targets = [m for m in members if m.isfile() and is_macho(tar.extractfile(m).read(64))]
            if not targets:
                return
            stage = work / "tar" / path.name
            signed = {}
            for index, member in enumerate(targets):
                # Each binary keeps its own file name: codesign takes a bare
                # binary's identifier from it.
                file = stage / str(index) / Path(member.name).name
                file.parent.mkdir(parents=True)
                with tar.extractfile(member) as src, open(file, "wb") as dst:
                    shutil.copyfileobj(src, dst)
                self.codesign(file, f"{path.name}!{member.name}")
                signed[member.name] = file
            rewritten = path.with_name(path.name + ".signing")
            with tarfile.open(rewritten, "w:gz", format=tarfile.PAX_FORMAT) as out:
                for member in members:
                    if member.name in signed:
                        file = signed[member.name]
                        member.size = file.stat().st_size
                        with open(file, "rb") as data:
                            out.addfile(member, data)
                    elif member.isfile():
                        out.addfile(member, tar.extractfile(member))
                    else:
                        out.addfile(member)
        os.replace(rewritten, path)

    def sign_package(self, path, work):
        expanded = work / "pkg" / path.name
        expanded.parent.mkdir(parents=True, exist_ok=True)
        run("pkgutil", "--expand", str(path), str(expanded))
        payloads = [p for p in expanded.rglob("Payload") if p.is_file()]
        if payloads:
            raise Refused(
                f"{path.name} has a payload ({payloads[0].relative_to(expanded)}): a package with a payload "
                "is signed by the build that makes it"
            )
        for scripts in sorted(p for p in expanded.rglob("Scripts") if p.is_dir()):
            for file in sorted(p for p in scripts.rglob("*") if p.is_file() and not p.is_symlink()):
                if is_macho(head_of(file, 64)):
                    self.codesign(file, f"{path.name}!{file.relative_to(expanded).as_posix()}")
        flat = work / "pkg" / f"unsigned-{path.name}"
        run("pkgutil", "--flatten", str(expanded), str(flat))
        signed = path.with_name(path.name + ".signing")
        run(
            "productsign", "--sign", self.installer_identity, "--keychain", self.keychain,
            "--timestamp", str(flat), str(signed),
        )
        os.replace(signed, path)
        self.packages.append(path)
        print(f"signed {path.name}")

    def notarize(self, work):
        for package in self.packages:
            run("bash", self.notarize_script, str(package))
        if not self.binaries:
            return
        stage = work / "notarize" / "warren-binaries"
        for index, (label, file) in enumerate(self.binaries):
            rel = label.split("!", 1)[-1]
            target = stage / str(index) / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(file, target)
        archive = work / "notarize" / "warren-binaries.zip"
        run("ditto", "-c", "-k", "--norsrc", "--noextattr", "--keepParent", str(stage), str(archive))
        run("bash", self.notarize_script, str(archive))


def main(argv):
    if len(argv) != 1 or not Path(argv[0]).is_dir():
        print("usage: sign-macos-assets.py <dir>", file=sys.stderr)
        return 2
    keychain = os.environ.get("WARREN_SIGN_KEYCHAIN", "")
    if not keychain or not Path(keychain).exists():
        print("::error::WARREN_SIGN_KEYCHAIN does not name a keychain", file=sys.stderr)
        return 2
    signer = MacSigner(
        keychain,
        os.environ.get("WARREN_SIGN_APP_IDENTITY") or f"Developer ID Application: {TEAM}",
        os.environ.get("WARREN_SIGN_INSTALLER_IDENTITY") or f"Developer ID Installer: {TEAM}",
        os.environ.get("WARREN_NOTARIZE_SCRIPT") or str(HERE / "notarize-pkg.sh"),
    )
    files = sorted(p for p in Path(argv[0]).iterdir() if p.is_file() and not p.is_symlink())
    try:
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            for path in files:
                signer.sign_file(path, work)
            signer.notarize(work)
    except Refused as e:
        print(f"::error::{e}", file=sys.stderr)
        return 1
    if not signer.binaries and not signer.packages:
        print("no macOS artifact to sign")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

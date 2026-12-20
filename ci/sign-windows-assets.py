#!/usr/bin/env python3
"""Sign with Authenticode, in place, the Windows artifacts of a release directory.

    ci/sign-windows-assets.py <dir>

Run on a Windows runner after ci/codemagic/simplysign-login.ps1 has opened the
Certum certificate: its key stays in Certum's cloud and signtool reaches it by
thumbprint through SimplySign's virtual smart card.

Every file directly in <dir> is read for what it is. A PE file (.exe, .dll,
.sys) that carries no signature at all is signed, with an RFC 3161 timestamp
so the signature outlives the certificate. A .zip is rewritten with each such
member signed and every other member, the order and the metadata left as they
were. A PE that already carries a signature keeps it: the drivers the headless
bundle takes from their vendors (wintun.dll, mullvad-split-tunnel.sys) are
signed by them. Anything else is left alone.

Environment:
  SIMPLYSIGN_CERT_SHA1        SHA-1 thumbprint of the certificate (required)
  WARREN_SIGNTOOL             signtool.exe (default: signtool on PATH)
  WARREN_SIGN_DESCRIPTION     the signature's description (default "Warren")
  WARREN_SIGN_URL             its "more information" URL
  WARREN_SIGN_TIMESTAMP_URL   default http://timestamp.digicert.com
  WARREN_SIGN_RETRY_SECONDS   pause between two signing attempts (15)

Exit 0 when everything was signed and verifies, 1 on a failure, 2 when the
signer cannot start.
"""

import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

ATTEMPTS = 3


class Refused(Exception):
    pass


def pe_signature_state(data):
    """None when `data` is not a PE file, else whether it has a certificate table."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        return None
    offset = struct.unpack_from("<I", data, 0x3C)[0]
    if data[offset : offset + 4] != b"PE\0\0":
        return None
    optional = offset + 24
    if len(data) < optional + 2:
        return None
    magic = struct.unpack_from("<H", data, optional)[0]
    if magic == 0x10B:
        count_at, directories = optional + 92, optional + 96
    elif magic == 0x20B:
        count_at, directories = optional + 108, optional + 112
    else:
        return None
    count = struct.unpack_from("<I", data, count_at)[0]
    if count <= 4:
        return False
    size = struct.unpack_from("<I", data, directories + 4 * 8 + 4)[0]
    return size != 0


def unsigned_pe(path):
    with open(path, "rb") as f:
        return pe_signature_state(f.read()) is False


class WindowsSigner:
    def __init__(self, signtool, thumbprint, description, url, timestamp_url, pause):
        self.signtool = signtool
        self.thumbprint = thumbprint
        self.description = description
        self.url = url
        self.timestamp_url = timestamp_url
        self.pause = pause
        self.signed = 0

    def signtool_run(self, *args):
        result = subprocess.run([self.signtool, *args], capture_output=True, text=True)
        print(result.stdout, end="")
        if result.returncode != 0:
            print(result.stderr, end="", file=sys.stderr)
        return result.returncode == 0

    def sign_files(self, files, label):
        names = [str(f) for f in files]
        options = ["-tr", self.timestamp_url, "-td", "sha256", "-fd", "sha256", "-d", self.description]
        if self.url:
            options += ["-du", self.url]
        options += ["-sha1", self.thumbprint]
        for attempt in range(1, ATTEMPTS + 1):
            if self.signtool_run("sign", *options, *names):
                break
            if attempt == ATTEMPTS:
                raise Refused(f"signtool could not sign {label} in {ATTEMPTS} attempts")
            print(f"::warning::signing {label} failed (attempt {attempt} of {ATTEMPTS}), retrying")
            time.sleep(self.pause)
        if not self.signtool_run("verify", "-pa", *names):
            raise Refused(f"the signature of {label} does not verify")
        self.signed += len(files)
        for f in files:
            print(f"signed {label}!{Path(f).name}" if f.name != label else f"signed {label}")

    def sign_file(self, path, work):
        with open(path, "rb") as f:
            head = f.read(4)
        if head[:2] == b"MZ":
            if unsigned_pe(path):
                self.sign_files([path], path.name)
        elif head == b"PK\x03\x04" and zipfile.is_zipfile(path):
            self.sign_zip(path, work)

    def sign_zip(self, path, work):
        stage = work / path.name
        with zipfile.ZipFile(path) as z:
            infos = z.infolist()
            targets = {}
            for index, info in enumerate(infos):
                if info.is_dir():
                    continue
                data = z.read(info)
                if pe_signature_state(data) is False:
                    file = stage / str(index) / Path(info.filename).name
                    file.parent.mkdir(parents=True)
                    file.write_bytes(data)
                    targets[info.filename] = file
            if not targets:
                return
            self.sign_files(list(targets.values()), path.name)
            rewritten = path.with_name(path.name + ".signing")
            with zipfile.ZipFile(rewritten, "w") as out:
                for info in infos:
                    if info.filename in targets:
                        out.writestr(info, targets[info.filename].read_bytes())
                    else:
                        out.writestr(info, z.read(info))
        os.replace(rewritten, path)


def main(argv):
    if len(argv) != 1 or not Path(argv[0]).is_dir():
        print("usage: sign-windows-assets.py <dir>", file=sys.stderr)
        return 2
    thumbprint = re.sub(r"[\s:]", "", os.environ.get("SIMPLYSIGN_CERT_SHA1", "")).upper()
    if not re.fullmatch(r"[0-9A-F]{40}", thumbprint):
        print("::error::SIMPLYSIGN_CERT_SHA1 does not hold a SHA-1 thumbprint", file=sys.stderr)
        return 2
    signtool = os.environ.get("WARREN_SIGNTOOL") or shutil.which("signtool")
    if not signtool:
        print("::error::no signtool: set WARREN_SIGNTOOL", file=sys.stderr)
        return 2
    signer = WindowsSigner(
        signtool,
        thumbprint,
        os.environ.get("WARREN_SIGN_DESCRIPTION") or "Warren",
        os.environ.get("WARREN_SIGN_URL", ""),
        os.environ.get("WARREN_SIGN_TIMESTAMP_URL") or "http://timestamp.digicert.com",
        float(os.environ.get("WARREN_SIGN_RETRY_SECONDS") or 15),
    )
    files = sorted(p for p in Path(argv[0]).iterdir() if p.is_file() and not p.is_symlink())
    try:
        with tempfile.TemporaryDirectory() as tmp:
            for path in files:
                signer.sign_file(path, Path(tmp))
    except Refused as e:
        print(f"::error::{e}", file=sys.stderr)
        return 1
    if not signer.signed:
        print("no unsigned Windows executable to sign")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

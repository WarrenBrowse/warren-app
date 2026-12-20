#!/usr/bin/env python3
"""Unit tests for ci/check-release-signatures.py.

The gate stands between a production release and its users: a macOS or
Windows artifact that is not signed (Developer ID and notarized on macOS,
Authenticode by WARRENBROWSE S.R.L. with a timestamp on Windows) must fail the
release instead of reaching a download page. The helper, the proxy, the
bolthole and the headless bundles all shipped unsigned before it existed.

Apple's and the Authenticode tools are replaced by stand-ins that answer from a
marker in the file, with the output the real tools print (recorded on
2026-12-20 from the published warren-app 1.1.76 assets and the unsigned helper
0.1.16), so the suite runs on any host.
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
import zipfile
from pathlib import Path

CHECK = Path(__file__).with_name("check-release-signatures.py")

MH_MAGIC_64 = 0xFEEDFACF
CPU_ARM64 = 0x0100000C
CPU_X86_64 = 0x01000007

SIGNED_MACHO = """Executable=$1
Identifier=warren
Format=Mach-O thin (arm64)
CodeDirectory v=20500 size=11314 flags=0x10000(runtime) hashes=343+7 location=embedded
Authority=Developer ID Application: WARRENBROWSE SRL (QMZ7W8K34G)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
Timestamp=19 Dec 2026 at 11:04:21
TeamIdentifier=QMZ7W8K34G
Runtime Version=26.5.0"""

ADHOC_MACHO = """Executable=$1
Identifier=warren-host
Format=Mach-O universal (x86_64 arm64)
CodeDirectory v=20400 size=90037 flags=0x20002(adhoc,linker-signed) hashes=2810+0 location=embedded
Signature=adhoc
TeamIdentifier=not set"""

SIGNED_PKG = """Package "$f":
   Status: signed by a developer certificate issued by Apple for distribution
   Notarization: trusted by the Apple notary service
   Signed with a trusted timestamp on: 2026-12-19 10:04:52 +0000
   Certificate Chain:
    1. Developer ID Installer: WARRENBROWSE SRL (QMZ7W8K34G)
       Expires: 2028-01-14 00:20:13 +0000
    2. Developer ID Certification Authority
    3. Apple Root CA"""

SIGNED_PE = """Signature Index: 0  (Primary Signature)
Message digest algorithm  : SHA256
Signer's certificate:
	------------------
	Signer #0:
		Subject: CN=WARRENBROWSE S.R.L.,O=WARRENBROWSE S.R.L.,L=Bucuresti,ST=Bucuresti,C=RO
		Issuer : CN=Certum Code Signing 2021 CA,O=Asseco Data Systems S.A.,C=PL
	------------------
	Signer #1:
		Subject: CN=Certum Code Signing 2021 CA,O=Asseco Data Systems S.A.,C=PL
		Issuer : CN=Certum Trusted Network CA 2,OU=Certum Certification Authority,O=Unizeto Technologies S.A.,C=PL
Countersignatures:
	Timestamp time: Dec 19 09:53:14 2026 GMT
	Signing time: Dec 19 09:53:14 2026 GMT
Signature verification: ok

Number of verified signatures: 1
Succeeded"""

UNTIMESTAMPED_PE = """Signer's certificate:
	------------------
	Signer #0:
		Subject: CN=WARRENBROWSE S.R.L.,O=WARRENBROWSE S.R.L.,L=Bucuresti,ST=Bucuresti,C=RO
		Issuer : CN=Certum Code Signing 2021 CA,O=Asseco Data Systems S.A.,C=PL
Signature verification: ok

Number of verified signatures: 1
Succeeded"""

OTHER_SIGNER_PE = """Signer's certificate:
	------------------
	Signer #0:
		Subject: CN=Someone Else Ltd,O=Someone Else Ltd,C=US
		Issuer : CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1,O=DigiCert\\, Inc.,C=US
Countersignatures:
	Timestamp time: Dec 19 09:53:14 2026 GMT
Signature verification: ok
Succeeded"""

UNSIGNED_PE = """Unable to extract existing signature
Current PE checksum   : 00000000
Calculated PE checksum: 00D5EAF6
Warning: invalid PE checksum
Failed"""

# Each stand-in reads the marker the fixture carries. WARREN-SIGNED is a file
# signed the way a release must be; a suffix names the one thing it lacks.
STANDINS = {
    "codesign": f"""#!/bin/bash
f="${{@: -1}}"
echo "codesign $*" >> "$TOOL_LOG"
signed() {{ grep -q WARREN-SIGNED "$f"; }}
case "$1" in
--verify)
    signed || {{ echo "$f: code object is not signed at all" >&2; exit 1; }}
    exit 0 ;;
-dv)
    arch=""
    [ "$3" = --arch ] && arch="$4"
    if signed && ! {{ [ "$arch" = x86_64 ] && grep -q WARREN-SIGNED-ARM64-ONLY "$f"; }}; then
        out='{SIGNED_MACHO}'
        grep -q WARREN-SIGNED-NORUNTIME "$f" && out="${{out//flags=0x10000(runtime)/flags=0x0(none)}}"
        grep -q WARREN-SIGNED-OTHERTEAM "$f" && out="${{out//WARRENBROWSE SRL (QMZ7W8K34G)/Someone Else (ABCDE12345)}}" && out="${{out//TeamIdentifier=QMZ7W8K34G/TeamIdentifier=ABCDE12345}}"
        grep -q WARREN-SIGNED-NOTIMESTAMP "$f" && out="${{out//Timestamp=19 Dec 2026 at 11:04:21/Signed Time=19 Dec 2026 at 11:04:21}}"
    else
        out='{ADHOC_MACHO}'
    fi
    printf '%s\\n' "${{out//\\$1/$f}}" >&2
    exit 0 ;;
esac
exit 99
""",
    "lipo": """#!/bin/bash
f="${@: -1}"
if grep -q WARREN-UNIVERSAL "$f"; then echo "x86_64 arm64"; else echo "arm64"; fi
""",
    "spctl": """#!/bin/bash
f="${@: -1}"
echo "spctl $*" >> "$TOOL_LOG"
if grep -q WARREN-SIGNED "$f" && ! grep -q WARREN-SIGNED-NOTNOTARIZED "$f"; then
    echo "$f: accepted"; echo "source=Notarized Developer ID"; exit 0
fi
if grep -q WARREN-SIGNED "$f"; then
    echo "$f: accepted"; echo "source=Developer ID"; exit 0
fi
echo "$f: rejected" >&2; echo "source=no usable signature" >&2; exit 3
""",
    "pkgutil": f"""#!/bin/bash
echo "pkgutil $*" >> "$TOOL_LOG"
case "$1" in
--check-signature)
    f="$2"
    if grep -q WARREN-SIGNED "$f"; then
        out='{SIGNED_PKG}'
        grep -q WARREN-SIGNED-NOTNOTARIZED "$f" && out="${{out//   Notarization: trusted by the Apple notary service$'\\n'/}}"
        printf '%s\\n' "${{out//\\$f/$f}}"; exit 0
    fi
    printf 'Package "%s":\\n   Status: no signature\\n' "$f"; exit 1 ;;
--expand-full)
    mkdir -p "$3" && cp -R "$2.contents/." "$3/" ;;
*) exit 99 ;;
esac
""",
    "xcrun": """#!/bin/bash
f="${@: -1}"
echo "xcrun $*" >> "$TOOL_LOG"
[ "$1 $2" = "stapler validate" ] || exit 99
echo "Processing: $f"
if grep -q WARREN-SIGNED "$f" && ! grep -q WARREN-SIGNED-NOSTAPLE "$f"; then echo "The validate action worked!"; exit 0; fi
exit 66
""",
    "osslsigncode": f"""#!/bin/bash
echo "osslsigncode $*" >> "$TOOL_LOG"
f="${{@: -1}}"
case "$1" in
verify)
    if grep -q WARREN-SIGNED-NOTIMESTAMP "$f"; then cat <<'OUT'; exit 0; fi
{UNTIMESTAMPED_PE}
OUT
    if grep -q WARREN-SIGNED "$f"; then cat <<'OUT'; exit 0; fi
{SIGNED_PE}
OUT
    if grep -q OTHER-SIGNED "$f"; then cat <<'OUT'; exit 0; fi
{OTHER_SIGNER_PE}
OUT
    if grep -q THIRDPARTY-SIGNED "$f"; then echo "Timestamp Server Signature verification: failed"; echo Failed; exit 1; fi
    cat <<'OUT'; exit 1 ;;
{UNSIGNED_PE}
OUT
extract-signature)
    # As osslsigncode 2.x: an existing -out (even /dev/null) is refused.
    f="$3"; out="$5"
    [ -e "$out" ] && {{ echo "Overwriting an existing file is not supported."; echo Failed; exit 255; }}
    grep -qE 'SIGNED' "$f" || {{ echo "Unable to extract existing signature"; exit 1; }}
    echo signature > "$out"
    exit 0 ;;
esac
exit 99
""",
}


def macho(marker="", cpu=CPU_ARM64):
    header = struct.pack("<IiiIIIII", MH_MAGIC_64, cpu, 0, 2, 0, 0, 0, 0)
    return header + b"\0" * 64 + marker.encode()


def pe(marker=""):
    head = bytearray(b"MZ" + b"\0" * 0x3E)
    struct.pack_into("<I", head, 0x3C, 0x40)
    return bytes(head) + b"PE\0\0" + b"\0" * 64 + marker.encode()


def pkg(marker=""):
    return b"xar!\0\x1c\0\x01" + b"\0" * 32 + marker.encode()


def tar_gz(members):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for name, data in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o755
            tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def zip_of(members):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, data in members.items():
            z.writestr(name, data)
    return buf.getvalue()


class Gate(unittest.TestCase):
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
        self.ca = self.root / "roots.pem"
        self.ca.write_text("")
        self.assets = self.root / "assets"
        self.assets.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def asset(self, name, data):
        path = self.assets / name
        path.write_bytes(data)
        return path

    def gate(self, *args):
        env = dict(
            os.environ,
            PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
            TOOL_LOG=str(self.log),
            WARREN_SIGNATURE_CA_FILE=str(self.ca),
        )
        return subprocess.run(
            [sys.executable, "-I", str(CHECK), *map(str, args)],
            env=env,
            capture_output=True,
            text=True,
        )

    def assertRefused(self, result, *needles):
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        for needle in needles:
            self.assertIn(needle, result.stdout + result.stderr)

    def assertAccepted(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


class MachO(Gate):
    def test_accepts_a_developer_id_binary_with_the_runtime_and_a_notary_ticket(self):
        self.assertAccepted(self.gate(self.asset("warren-host-macos-universal", macho("WARREN-SIGNED"))))

    def test_refuses_an_ad_hoc_binary(self):
        result = self.gate(self.asset("warren-host-macos-universal", macho()))
        self.assertRefused(result, "warren-host-macos-universal", "not signed")

    def test_refuses_a_binary_without_the_hardened_runtime(self):
        result = self.gate(self.asset("warren-proxy", macho("WARREN-SIGNED-NORUNTIME")))
        self.assertRefused(result, "hardened runtime")

    def test_refuses_another_teams_signature(self):
        result = self.gate(self.asset("warren-proxy", macho("WARREN-SIGNED-OTHERTEAM")))
        self.assertRefused(result, "Developer ID Application: WARRENBROWSE SRL (QMZ7W8K34G)")

    def test_refuses_a_signature_without_a_secure_timestamp(self):
        result = self.gate(self.asset("warren-proxy", macho("WARREN-SIGNED-NOTIMESTAMP")))
        self.assertRefused(result, "timestamp")

    def test_refuses_a_binary_the_notary_service_never_saw(self):
        result = self.gate(self.asset("warren-proxy", macho("WARREN-SIGNED-NOTNOTARIZED")))
        self.assertRefused(result, "notar")

    def test_inspects_every_slice_of_a_universal_binary(self):
        result = self.gate(self.asset("warren", macho("WARREN-SIGNED WARREN-SIGNED-ARM64-ONLY WARREN-UNIVERSAL")))
        self.assertRefused(result, "x86_64")


class Pkg(Gate):
    def pkg_with(self, name, marker, inner):
        path = self.asset(name, pkg(marker))
        contents = self.assets / f"{name}.contents" / "helper.pkg" / "Scripts"
        contents.mkdir(parents=True)
        (contents / "postinstall").write_text("#!/bin/sh\n")
        (contents / "warren-host").write_bytes(inner)
        return path

    def test_accepts_a_notarized_stapled_installer_holding_signed_code(self):
        self.assertAccepted(self.gate(self.pkg_with("Warren-Helper.pkg", "WARREN-SIGNED", macho("WARREN-SIGNED"))))

    def test_refuses_an_unsigned_installer(self):
        result = self.gate(self.pkg_with("Warren-Helper.pkg", "", macho("WARREN-SIGNED")))
        self.assertRefused(result, "Warren-Helper.pkg", "Developer ID Installer")

    def test_refuses_an_installer_with_no_stapled_ticket(self):
        result = self.gate(self.pkg_with("Warren-Helper.pkg", "WARREN-SIGNED-NOSTAPLE", macho("WARREN-SIGNED")))
        self.assertRefused(result, "stapled")

    def test_refuses_an_installer_the_notary_service_never_saw(self):
        result = self.gate(self.pkg_with("Warren-Helper.pkg", "WARREN-SIGNED-NOTNOTARIZED", macho("WARREN-SIGNED")))
        self.assertRefused(result, "notar")

    def test_refuses_a_signed_installer_carrying_an_unsigned_binary(self):
        result = self.gate(self.pkg_with("Warren-Helper.pkg", "WARREN-SIGNED", macho()))
        self.assertRefused(result, "Warren-Helper.pkg!helper.pkg/Scripts/warren-host")


class Windows(Gate):
    def test_accepts_an_executable_signed_and_timestamped_by_warrenbrowse(self):
        self.assertAccepted(self.gate(self.asset("Warren-Helper-Setup.exe", pe("WARREN-SIGNED"))))

    def test_refuses_an_unsigned_executable(self):
        result = self.gate(self.asset("Warren-Helper-Setup.exe", pe()))
        self.assertRefused(result, "Warren-Helper-Setup.exe", "Authenticode")

    def test_refuses_a_signature_without_a_timestamp(self):
        result = self.gate(self.asset("warren.exe", pe("WARREN-SIGNED-NOTIMESTAMP")))
        self.assertRefused(result, "timestamp")

    def test_refuses_another_signer(self):
        result = self.gate(self.asset("warren.exe", pe("OTHER-SIGNED")))
        self.assertRefused(result, "WARRENBROWSE S.R.L.")

    def test_checks_against_the_trust_store_it_is_given(self):
        self.gate(self.asset("warren.exe", pe("WARREN-SIGNED")))
        self.assertIn(f"-CAfile {self.ca}", self.log.read_text())


class Archives(Gate):
    def test_accepts_a_macos_tarball_whose_binaries_are_signed(self):
        data = tar_gz({"warren-proxy": macho("WARREN-SIGNED")})
        self.assertAccepted(self.gate(self.asset("warren-proxy-0.4.0-macos-aarch64.tar.gz", data)))

    def test_refuses_a_macos_tarball_holding_an_unsigned_binary(self):
        data = tar_gz(
            {
                "warren-headless-1.1.76-macos-universal/bin/warren": macho("WARREN-SIGNED"),
                "warren-headless-1.1.76-macos-universal/bin/warren-daemon": macho(),
                "warren-headless-1.1.76-macos-universal/install.sh": b"#!/bin/sh\n",
            }
        )
        result = self.gate(self.asset("warren-headless-1.1.76-macos-universal.tar.gz", data))
        self.assertRefused(
            result, "warren-headless-1.1.76-macos-universal.tar.gz!warren-headless-1.1.76-macos-universal/bin/warren-daemon"
        )

    def test_refuses_a_windows_zip_holding_an_unsigned_executable(self):
        data = zip_of({"warren-proxy.exe": pe()})
        result = self.gate(self.asset("warren-proxy-0.4.0-windows-x86_64.zip", data))
        self.assertRefused(result, "warren-proxy-0.4.0-windows-x86_64.zip!warren-proxy.exe")

    def test_lets_third_party_drivers_keep_their_own_vendor_signature(self):
        data = zip_of(
            {
                "b/warren-daemon.exe": pe("WARREN-SIGNED"),
                "b/winfw.dll": pe("WARREN-SIGNED"),
                "b/wintun.dll": pe("THIRDPARTY-SIGNED"),
                "b/mullvad-split-tunnel.sys": pe("THIRDPARTY-SIGNED"),
            }
        )
        self.assertAccepted(self.gate(self.asset("warren-headless-1.1.76-windows-x64.zip", data)))

    def test_refuses_an_unsigned_third_party_driver(self):
        data = zip_of({"b/warren-daemon.exe": pe("WARREN-SIGNED"), "b/wintun.dll": pe()})
        result = self.gate(self.asset("warren-headless-1.1.76-windows-x64.zip", data))
        self.assertRefused(result, "wintun.dll")

    def test_ignores_linux_artifacts_and_checksum_lists(self):
        elf = b"\x7fELF" + b"\0" * 60
        self.asset("warren-proxy-0.4.0-linux-x86_64-musl.tar.gz", tar_gz({"warren-proxy": elf}))
        self.asset("SHA256SUMS", b"0" * 64 + b"  x\n")
        self.asset("install.sh", b"#!/bin/sh\n")
        result = self.gate(*sorted(self.assets.iterdir()))
        self.assertAccepted(result)
        self.assertEqual(self.log.read_text(), "")


class Requirements(Gate):
    def test_refuses_a_release_missing_the_platform_it_must_carry(self):
        # A release whose macOS asset vanished (a rename, an empty glob) must
        # not pass as a release with nothing unsigned in it.
        exe = self.asset("Warren-Helper-Setup.exe", pe("WARREN-SIGNED"))
        result = self.gate("--require", "macos", "--require", "windows", exe)
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("macos", result.stderr)

    def test_passes_when_every_required_platform_is_present_and_signed(self):
        exe = self.asset("Warren-Helper-Setup.exe", pe("WARREN-SIGNED"))
        host = self.asset("warren-host-macos-universal", macho("WARREN-SIGNED"))
        self.assertAccepted(self.gate("--require", "macos", "--require", "windows", exe, host))

    def test_checks_only_the_platforms_it_is_asked_to(self):
        # A beta release signs macOS only, as the beta app does: its Windows
        # files are not this check's business, its macOS ones still are.
        self.asset("Warren-Helper-Setup.exe", pe())
        host = self.asset("warren-host-macos-universal", macho("WARREN-SIGNED"))
        self.assertAccepted(self.gate("--platform", "macos", "--require", "macos", *sorted(self.assets.iterdir())))
        host.write_bytes(macho())
        result = self.gate("--platform", "macos", *sorted(self.assets.iterdir()))
        self.assertRefused(result, "warren-host-macos-universal")
        self.assertNotIn("Warren-Helper-Setup.exe", result.stdout + result.stderr)

    def test_cannot_pass_without_its_tools(self):
        env = dict(os.environ, PATH="/nonexistent", WARREN_SIGNATURE_CA_FILE=str(self.ca))
        exe = self.asset("Warren-Helper-Setup.exe", pe("WARREN-SIGNED"))
        result = subprocess.run(
            [sys.executable, "-I", str(CHECK), str(exe)], env=env, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("osslsigncode", result.stderr)


if __name__ == "__main__":
    unittest.main()

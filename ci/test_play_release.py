#!/usr/bin/env python3
"""Unit tests for ci/play-release.py.

The promotion moves the newest internal-track build onto the production track
once the Play listing is public, with no human in the Play Console. It must
never act before Google's first review has published the app (a production
change then would replace the release under review), never move production
backwards, and send the notes of the version it promotes. The OAuth assertion
is checked with a real openssl RSA signature.
"""

import base64
import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "play_release", Path(__file__).with_name("play-release.py")
)
pr = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(pr)

PACKAGE = "com.warrenbrowse.vpn"


def unb64url(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


class Assertion(unittest.TestCase):
    def test_is_an_rs256_jwt_openssl_verifies_with_the_play_scope(self):
        with tempfile.TemporaryDirectory() as tmp:
            key = Path(tmp) / "key.pem"
            pub = Path(tmp) / "pub.pem"
            subprocess.run(["openssl", "genrsa", "-out", str(key), "2048"], check=True, capture_output=True)
            subprocess.run(["openssl", "rsa", "-in", str(key), "-pubout", "-out", str(pub)],
                           check=True, capture_output=True)
            account = {"client_email": "play@example.iam.gserviceaccount.com",
                       "private_key": key.read_text(), "token_uri": "https://oauth2.googleapis.com/token"}
            assertion = pr.make_assertion(account, 1_000_000)
            header, claims, signature = assertion.split(".")
            self.assertEqual(json.loads(unb64url(header)), {"alg": "RS256", "typ": "JWT"})
            payload = json.loads(unb64url(claims))
            self.assertEqual(payload["iss"], account["client_email"])
            self.assertEqual(payload["scope"], "https://www.googleapis.com/auth/androidpublisher")
            self.assertEqual(payload["aud"], account["token_uri"])
            self.assertLessEqual(payload["exp"] - payload["iat"], 3600)
            (Path(tmp) / "data").write_bytes(f"{header}.{claims}".encode())
            (Path(tmp) / "sig").write_bytes(unb64url(signature))
            verified = subprocess.run(
                ["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature", str(Path(tmp) / "sig"),
                 str(Path(tmp) / "data")], capture_output=True, text=True)
            self.assertEqual(verified.returncode, 0, verified.stdout + verified.stderr)


class VersionName(unittest.TestCase):
    def test_reads_a_stable_version_back_from_its_code(self):
        self.assertEqual(pr.version_name(1019076), "1.1.76")
        self.assertEqual(pr.version_name(2129000), "2.12.0")

    def test_refuses_a_code_that_is_not_a_stable_release(self):
        with self.assertRaises(ValueError):
            pr.version_name(1011005)


class FakePlay:
    def __init__(self, tracks):
        self.tracks = {name: list(releases) for name, releases in tracks.items()}
        self.staged = None
        self.committed = False
        self.deleted = False
        self.calls = []

    def call(self, method, path, body=None):
        self.calls.append((method, path))
        base = f"/androidpublisher/v3/applications/{PACKAGE}/edits"
        if (method, path) == ("POST", base):
            self.staged = {k: list(v) for k, v in self.tracks.items()}
            return {"id": "e1"}
        if method == "GET" and path.startswith(f"{base}/e1/tracks/"):
            name = path.rsplit("/", 1)[1]
            return {"track": name, "releases": self.staged.get(name, [])}
        if method == "PUT" and path.startswith(f"{base}/e1/tracks/"):
            self.staged[path.rsplit("/", 1)[1]] = body["releases"]
            return body
        if (method, path) == ("POST", f"{base}/e1:commit"):
            self.tracks, self.committed = self.staged, True
            return {"id": "e1"}
        if (method, path) == ("DELETE", f"{base}/e1"):
            self.deleted = True
            return None
        raise AssertionError(f"unexpected {method} {path}")


def release(code, status="completed"):
    return {"versionCodes": [str(code)], "status": status}


NOTES = {"en-US": "• English.", "fr-FR": "• Français."}


class Promote(unittest.TestCase):
    def test_does_nothing_before_the_listing_is_public(self):
        play = FakePlay({"internal": [release(1019076)], "production": [release(1019075)]})
        self.assertFalse(pr.promote(play, PACKAGE, "internal", "production", lambda _v: NOTES, listed=False))
        self.assertEqual(play.calls, [])

    def test_never_moves_production_backwards_or_sideways(self):
        for production in (1019076, 1019077):
            with self.subTest(production=production):
                play = FakePlay({"internal": [release(1019076)], "production": [release(production)]})
                self.assertFalse(pr.promote(play, PACKAGE, "internal", "production", lambda _v: NOTES, listed=True))
                self.assertFalse(play.committed)
                self.assertTrue(play.deleted)

    def test_puts_the_newest_internal_build_on_production_with_its_notes(self):
        play = FakePlay({"internal": [release(1019075), release(1019076)], "production": [release(1019075)]})
        asked = []
        promoted = pr.promote(play, PACKAGE, "internal", "production",
                              lambda version: asked.append(version) or NOTES, listed=True)
        self.assertTrue(promoted)
        self.assertTrue(play.committed)
        self.assertEqual(asked, ["1.1.76"])
        self.assertEqual(play.tracks["production"], [{
            "name": "1.1.76", "versionCodes": ["1019076"], "status": "completed",
            "releaseNotes": [{"language": "en-US", "text": "• English."},
                             {"language": "fr-FR", "text": "• Français."}],
        }])

    def test_a_dry_run_reads_the_tracks_even_unlisted_and_never_commits(self):
        play = FakePlay({"internal": [release(1019076)], "production": [release(1019075)]})
        self.assertTrue(pr.promote(play, PACKAGE, "internal", "production", lambda _v: NOTES,
                                   listed=False, dry_run=True))
        self.assertFalse(play.committed)
        self.assertTrue(play.deleted)
        self.assertEqual(play.tracks["production"], [release(1019075)])

    def test_ignores_an_internal_release_that_is_not_completed(self):
        play = FakePlay({"internal": [release(1019077, "draft"), release(1019076)],
                         "production": [release(1019075)]})
        pr.promote(play, PACKAGE, "internal", "production", lambda _v: NOTES, listed=True)
        self.assertEqual(play.tracks["production"][0]["versionCodes"], ["1019076"])


class Track(unittest.TestCase):
    def test_a_release_goes_to_production_once_the_listing_is_public(self):
        self.assertEqual(pr.release_track(listed=True), "production")

    def test_a_release_waits_on_internal_while_the_first_review_is_pending(self):
        # A production change then would replace the release under review.
        self.assertEqual(pr.release_track(listed=False), "internal")


class Errors(unittest.TestCase):
    def test_an_api_error_names_its_status_but_never_the_token(self):
        def transport(method, url, headers, data):
            return 403, json.dumps({"error": {"code": 403, "status": "PERMISSION_DENIED",
                                              "message": "The caller does not have permission"}}).encode()

        play = pr.Play(transport=transport, token=lambda: "secret-token")
        with self.assertRaises(pr.ApiError) as raised:
            play.call("POST", f"/androidpublisher/v3/applications/{PACKAGE}/edits")
        self.assertIn("403", str(raised.exception))
        self.assertIn("PERMISSION_DENIED", str(raised.exception))
        self.assertNotIn("secret-token", str(raised.exception))


if __name__ == "__main__":
    unittest.main()

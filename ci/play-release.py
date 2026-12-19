#!/usr/bin/env python3
"""Move the newest internal-track build of the Play app to production.

    python3 ci/play-release.py track --package <id>
    python3 ci/play-release.py promote --package <id> [--from internal] [--to production]

`track` prints the track a production tag uploads its bundle to: production
once the listing is public, internal while Google's first review is pending,
when a production change would replace the release under review.

`promote` then moves such a build: it does nothing until the listing is
public, and it never moves production backwards; once it has moved a build,
Play reviews it and publishes on approval.

The notes are the ones ci/store-release-notes.py renders for the version the
build carries, read back from its versionCode. Authentication is the
service account JSON in GOOGLE_PLAY_SERVICE_ACCOUNT_JSON, the one the upload
uses; the RS256 assertion is signed by the openssl binary.
"""

from __future__ import annotations

import argparse
import base64
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlencode

API = "https://androidpublisher.googleapis.com"
SCOPE = "https://www.googleapis.com/auth/androidpublisher"


class ApiError(Exception):
    def __init__(self, status: int, detail: str):
        super().__init__(f"Google Play answered {status} {detail}")
        self.status = status


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def openssl_sign(private_key_pem: str, data: bytes) -> bytes:
    with tempfile.TemporaryDirectory() as tmp:
        key = Path(tmp) / "key.pem"
        key.touch(mode=0o600)
        key.write_text(private_key_pem, encoding="utf-8")
        result = subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(key)],
                                input=data, capture_output=True, check=False)
    if result.returncode != 0:
        raise SystemExit("openssl could not sign the Google Play assertion with the service account key")
    return result.stdout


def make_assertion(account: dict, now: int, sign=openssl_sign) -> str:
    header = b64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    claims = b64url(json.dumps({"iss": account["client_email"], "scope": SCOPE,
                                "aud": account["token_uri"], "iat": now, "exp": now + 3600}).encode())
    signature = sign(account["private_key"], f"{header}.{claims}".encode())
    return f"{header}.{claims}.{b64url(signature)}"


def urllib_transport(method: str, url: str, headers: dict, data: bytes | None) -> tuple[int, bytes]:
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()
    except (urllib.error.URLError, TimeoutError, ConnectionError):
        return 0, b""


def access_token(account: dict, transport=urllib_transport) -> str:
    form = urlencode({"grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
                      "assertion": make_assertion(account, int(time.time()))}).encode()
    status, payload = transport("POST", account["token_uri"],
                                {"Content-Type": "application/x-www-form-urlencoded"}, form)
    if status != 200:
        raise ApiError(status, "while exchanging the service account assertion")
    return json.loads(payload)["access_token"]


class Play:
    def __init__(self, transport=urllib_transport, token=None, pause=time.sleep):
        self._transport = transport
        self._token = token
        self._pause = pause

    def call(self, method: str, path: str, body: dict | None = None) -> dict | None:
        data = json.dumps(body).encode() if body is not None else None
        for attempt in range(4):
            headers = {"Authorization": f"Bearer {self._token()}", "Content-Type": "application/json"}
            status, payload = self._transport(method, API + path, headers, data)
            if (status == 0 or status >= 500) and attempt < 3:
                self._pause(10 * (attempt + 1))
                continue
            break
        if status == 0:
            raise ApiError(0, "no answer")
        if status >= 400:
            detail = ""
            try:
                error = json.loads(payload)["error"]
                detail = f"{error.get('status', '')}: {error.get('message', '')}"
            except (ValueError, KeyError):
                pass
            raise ApiError(status, detail)
        return json.loads(payload) if payload else None


def version_name(code: int) -> str:
    """The X.Y.Z a stable release's versionCode encodes (mullvad-version, versionCode)."""
    text = str(code)
    if len(text) < 7 or text[-4] != "9":
        raise ValueError(f"versionCode {code} is not a stable release")
    return f"{int(text[:-6])}.{int(text[-6:-4])}.{int(text[-3:])}"


def newest_code(releases: list[dict], statuses: set[str]) -> int | None:
    codes = [int(c) for r in releases if r.get("status") in statuses for c in r.get("versionCodes", [])]
    return max(codes) if codes else None


def promote(play, package: str, source: str, target: str, notes_for, listed: bool,
            dry_run: bool = False) -> bool:
    """Returns whether `source` holds a build to move; a dry run reports it and deletes its edit."""
    if not listed and not dry_run:
        print(f"{package} has no public listing yet: Google's first review is still pending, nothing to do")
        return False
    edits = f"/androidpublisher/v3/applications/{package}/edits"
    edit = play.call("POST", edits)["id"]
    candidate = newest_code(play.call("GET", f"{edits}/{edit}/tracks/{source}").get("releases", []),
                            {"completed"})
    current = newest_code(play.call("GET", f"{edits}/{edit}/tracks/{target}").get("releases", []),
                          {"completed", "inProgress", "halted"})
    if candidate is None or (current is not None and candidate <= current):
        play.call("DELETE", f"{edits}/{edit}")
        print(f"{target} already holds {current}; {source} offers {candidate}: nothing to do")
        return False
    version = version_name(candidate)
    notes = notes_for(version)
    if dry_run:
        play.call("DELETE", f"{edits}/{edit}")
        print(f"dry run: would move {version} ({candidate}) from {source} to {target} "
              f"(listing public: {listed}), notes in {', '.join(notes)}")
        return True
    play.call("PUT", f"{edits}/{edit}/tracks/{target}", {"track": target, "releases": [{
        "name": version, "versionCodes": [str(candidate)], "status": "completed",
        "releaseNotes": [{"language": lang, "text": text} for lang, text in notes.items()],
    }]})
    play.call("POST", f"{edits}/{edit}:commit")
    print(f"moved {version} ({candidate}) from {source} to {target}; Play publishes it on approval")
    return True


def release_track(listed: bool) -> str:
    return "production" if listed else "internal"


def is_listed(package: str) -> bool:
    url = f"https://play.google.com/store/apps/details?{urlencode({'id': package, 'hl': 'en'})}"
    status, _ = urllib_transport("GET", url, {"User-Agent": "warren-release"}, None)
    if status not in (200, 404):
        raise SystemExit(f"the Play listing answered {status}; try again later")
    return status == 200


def play_notes(version: str) -> dict[str, str]:
    here = Path(__file__).resolve().parent
    spec = importlib.util.spec_from_file_location("store_release_notes", here / "store-release-notes.py")
    notes = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(notes)
    with tempfile.TemporaryDirectory() as tmp:
        notes.write_notes(here.parent, "android", version, Path(tmp), "play")
        return {p.name[len("whatsnew-"):]: p.read_text(encoding="utf-8").strip()
                for p in sorted(Path(tmp).iterdir())}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    move = commands.add_parser("promote")
    move.add_argument("--package", required=True)
    move.add_argument("--from", dest="source", default="internal")
    move.add_argument("--to", dest="target", default="production")
    move.add_argument("--dry-run", action="store_true",
                      help="read the tracks and report the decision, then delete the edit")
    pick = commands.add_parser("track")
    pick.add_argument("--package", required=True)
    args = parser.parse_args()

    if args.command == "track":
        print(release_track(is_listed(args.package)))
        return
    raw = os.environ.get("GOOGLE_PLAY_SERVICE_ACCOUNT_JSON", "")
    if not raw:
        raise SystemExit("missing GOOGLE_PLAY_SERVICE_ACCOUNT_JSON")
    account = json.loads(raw)
    token = access_token(account)
    promote(Play(token=lambda: token), args.package, args.source, args.target, play_notes,
            listed=is_listed(args.package), dry_run=args.dry_run)


if __name__ == "__main__":
    try:
        main()
    except ApiError as error:
        sys.exit(str(error))

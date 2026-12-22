#!/usr/bin/env python3
"""Put a production iOS build in front of App Review, with no human in App Store Connect.

    python3 ci/appstore-release.py marketing-version --bundle-id <id> --default <YYYY.N>
    python3 ci/appstore-release.py submit --bundle-id <id> --build-number <X.Y.Z> \\
        --marketing-version <YYYY.N> --notes-dir <dir> [--timeout-minutes 90]
    python3 ci/appstore-release.py status --bundle-id <id>

`status` only reads: every version with its state and build, and the review
submission in progress (the "App Store status" workflow runs it).

`marketing-version` prints the version a release must be archived under:
App Store Connect closes a version's build train once that version is
released, so the next release takes the next calendar number (YYYY.N+1, or
the new year's .1). A version still in preparation or in review is reused.

`submit` runs after the TestFlight upload: it waits for Apple to process the
build, opens the App Store version if needed, attaches the build (replacing
one still in review), sets the release to happen on approval, writes each
locale's "What's New" from `<dir>/<locale>.txt` (ci/store-release-notes.py),
gives a version without App Review notes those of the latest version that has
them, and submits the version for review. A version App Review rejected goes
back with its rejected item marked resolved.

Authentication is the App Store Connect API key the TestFlight upload and the
notarization use: APPSTORECONNECT_API_KEY_ID, APPSTORECONNECT_API_ISSUER_ID and
APPSTORECONNECT_API_KEY_PATH (the `.p8`). The ES256 token is signed by the
openssl binary, so the script needs nothing beyond the Python standard library.
"""

from __future__ import annotations

import argparse
import base64
import datetime
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlencode

API = "https://api.appstoreconnect.apple.com"

# Version states (`appVersionState`) in which the version still takes a build.
EDITABLE = {
    "PREPARE_FOR_SUBMISSION", "READY_FOR_REVIEW", "DEVELOPER_REJECTED", "REJECTED",
    "METADATA_REJECTED", "INVALID_BINARY",
}
# A submission is active: the build can only change once it is cancelled.
IN_REVIEW = {"WAITING_FOR_REVIEW", "IN_REVIEW", "WAITING_FOR_EXPORT_COMPLIANCE"}
# Every other state means the version was approved or released, which closes
# its build train.
OPEN_TRAIN = EDITABLE | IN_REVIEW

ACTIVE_SUBMISSIONS = "WAITING_FOR_REVIEW,IN_REVIEW,UNRESOLVED_ISSUES"
REUSABLE_SUBMISSIONS = "READY_FOR_REVIEW,UNRESOLVED_ISSUES"

# App Review information carried from one version to the next. The notes hold
# the reviewer voucher and the VPN data answers App Review asked for, which
# live nowhere else.
REVIEW_FIELDS = (
    "contactFirstName", "contactLastName", "contactPhone", "contactEmail",
    "demoAccountName", "demoAccountPassword", "demoAccountRequired", "notes",
)

POLL_SECONDS = 30


class ApiError(Exception):
    def __init__(self, status: int, code: str, detail: str):
        super().__init__(f"App Store Connect answered {status} {code}: {detail}")
        self.status = status
        self.code = code


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def der_to_raw_ecdsa(der: bytes, size: int = 32) -> bytes:
    """An ECDSA signature as openssl writes it (DER) to the JWS form (r || s)."""

    def read_length(at: int) -> tuple[int, int]:
        length = der[at]
        if length < 0x80:
            return length, at + 1
        count = length & 0x7F
        return int.from_bytes(der[at + 1:at + 1 + count], "big"), at + 1 + count

    if len(der) < 8 or der[0] != 0x30:
        raise ValueError("not a DER ECDSA signature")
    _, at = read_length(1)
    halves = []
    for _ in range(2):
        if der[at] != 0x02:
            raise ValueError("not a DER ECDSA signature")
        length, at = read_length(at + 1)
        value = der[at:at + length].lstrip(b"\0")
        if len(value) > size:
            raise ValueError("ECDSA integer longer than the curve")
        halves.append(value.rjust(size, b"\0"))
        at += length
    return halves[0] + halves[1]


def openssl_sign(key_path: Path, data: bytes) -> bytes:
    result = subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(key_path)],
                            input=data, capture_output=True, check=False)
    if result.returncode != 0:
        raise SystemExit("openssl could not sign the App Store Connect token with the API key")
    return result.stdout


def make_token(key_id: str, issuer: str, key_path: Path, now: int, sign=openssl_sign) -> str:
    header = b64url(json.dumps({"alg": "ES256", "kid": key_id, "typ": "JWT"}).encode())
    # Apple refuses a token whose lifetime exceeds 20 minutes.
    claims = {"iss": issuer, "iat": now, "exp": now + 1140, "aud": "appstoreconnect-v1"}
    payload = b64url(json.dumps(claims).encode())
    signing_input = f"{header}.{payload}".encode()
    return f"{header}.{payload}.{b64url(der_to_raw_ecdsa(sign(key_path, signing_input)))}"


def urllib_transport(method: str, url: str, headers: dict, data: bytes | None) -> tuple[int, bytes]:
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()
    except (urllib.error.URLError, TimeoutError, ConnectionError):
        return 0, b""


class Connect:
    def __init__(self, key_id: str, issuer: str, key_path: Path, transport=urllib_transport,
                 token=None, clock=time.time, pause=time.sleep):
        self._key = (key_id, issuer, key_path)
        self._transport = transport
        self._token = token or self._fresh_token
        self._clock = clock
        self._pause = pause
        self._cached: tuple[float, str] | None = None

    def _fresh_token(self) -> str:
        now = self._clock()
        if self._cached is None or now - self._cached[0] > 900:
            self._cached = (now, make_token(*self._key, int(now)))
        return self._cached[1]

    def call(self, method: str, path: str, body: dict | None = None) -> dict | None:
        data = json.dumps(body).encode() if body is not None else None
        for attempt in range(4):
            headers = {"Authorization": f"Bearer {self._token()}", "Content-Type": "application/json"}
            status, payload = self._transport(method, API + path, headers, data)
            if status in (0, 429) or status >= 500:
                if attempt < 3:
                    self._pause(10 * (attempt + 1))
                    continue
            break
        if status == 0:
            raise ApiError(0, "NETWORK", "no answer")
        if status >= 400:
            code, detail = "UNKNOWN", ""
            try:
                first = json.loads(payload)["errors"][0]
                code = first.get("code", code)
                detail = first.get("detail") or first.get("title", "")
            except (ValueError, KeyError, IndexError):
                pass
            raise ApiError(status, code, detail)
        return json.loads(payload) if payload else None


def version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def next_marketing_version(versions: list[tuple[str, str]], default: str, year: int) -> str:
    if not versions:
        return default
    latest, state = max(versions, key=lambda v: version_tuple(v[0]))
    if state in OPEN_TRAIN:
        return latest
    latest_year, number = version_tuple(latest)[:2]
    bumped = f"{year}.1" if year > latest_year else f"{latest_year}.{number + 1}"
    return max(bumped, default, key=version_tuple)


def path(base: str, **query: str) -> str:
    return f"{base}?{urlencode(query)}" if query else base


def app_id(api, bundle_id: str) -> str:
    apps = api.call("GET", path("/v1/apps", **{"filter[bundleId]": bundle_id}))["data"]
    if not apps:
        raise SystemExit(f"no App Store Connect app has the bundle id {bundle_id}")
    return apps[0]["id"]


def app_versions(api, app: str) -> list[dict]:
    data = api.call("GET", path(f"/v1/apps/{app}/appStoreVersions",
                                **{"filter[platform]": "IOS", "limit": "200"}))["data"]
    return [{"id": v["id"], "versionString": v["attributes"]["versionString"],
             "state": v["attributes"].get("appVersionState") or v["attributes"].get("appStoreState")}
            for v in data]


def version_state(api, version: str) -> str:
    attributes = api.call("GET", f"/v1/appStoreVersions/{version}")["data"]["attributes"]
    return attributes.get("appVersionState") or attributes.get("appStoreState")


def wait_for_build(api, app: str, build_number: str, marketing: str, timeout: float, sleep, clock) -> str:
    start = clock()
    query = {"filter[app]": app, "filter[version]": build_number,
             "filter[preReleaseVersion.version]": marketing, "limit": "1"}
    while True:
        builds = api.call("GET", path("/v1/builds", **query))["data"]
        state = builds[0]["attributes"]["processingState"] if builds else "NOT_VISIBLE_YET"
        if state == "VALID":
            return builds[0]["id"]
        if state in ("FAILED", "INVALID"):
            raise SystemExit(f"App Store Connect could not process build {build_number}: {state}")
        if clock() - start >= timeout:
            raise SystemExit(f"build {build_number} ({marketing}) is still {state} "
                             f"after {int(timeout // 60)} minutes")
        print(f"build {build_number}: {state}, next look in {POLL_SECONDS} s", flush=True)
        sleep(POLL_SECONDS)


def notes_for(locale: str, notes: dict[str, str]) -> str | None:
    if locale in notes:
        return notes[locale]
    language = locale.split("-")[0]
    for key, text in notes.items():
        if key.split("-")[0] == language:
            return text
    return notes.get("en-US")


def cancel_review(api, app: str, version: str, timeout: float, sleep, clock) -> None:
    submissions = api.call("GET", path("/v1/reviewSubmissions", **{
        "filter[app]": app, "filter[platform]": "IOS", "filter[state]": ACTIVE_SUBMISSIONS}))["data"]
    for submission in submissions:
        items = api.call("GET", path(f"/v1/reviewSubmissions/{submission['id']}/items",
                                     include="appStoreVersion"))["data"]
        if any(i["relationships"]["appStoreVersion"]["data"]["id"] == version for i in items):
            print(f"cancelling review submission {submission['id']} to replace its build", flush=True)
            api.call("PATCH", f"/v1/reviewSubmissions/{submission['id']}", {"data": {
                "type": "reviewSubmissions", "id": submission["id"], "attributes": {"canceled": True}}})
    start = clock()
    while (state := version_state(api, version)) not in EDITABLE:
        if clock() - start >= timeout:
            raise SystemExit(f"the version is still {state} after cancelling its review")
        sleep(POLL_SECONDS)


def review_detail(api, version: str) -> dict | None:
    try:
        answer = api.call("GET", f"/v1/appStoreVersions/{version}/appStoreReviewDetail")
    except ApiError as error:
        if error.status == 404:
            return None
        raise
    return (answer or {}).get("data")


def ensure_review_notes(api, target: str, versions: list[dict]) -> None:
    current = review_detail(api, target)
    if current and current["attributes"].get("notes"):
        return
    earlier = sorted((v for v in versions if v["id"] != target),
                     key=lambda v: version_tuple(v["versionString"]), reverse=True)
    for version in earlier:
        source = review_detail(api, version["id"])
        if source and source["attributes"].get("notes"):
            break
    else:
        raise SystemExit("no App Store version carries App Review notes (the reviewer voucher): "
                         "write them once in App Store Connect, App Review Information")
    attributes = {k: source["attributes"][k] for k in REVIEW_FIELDS if source["attributes"].get(k) is not None}
    if current:
        api.call("PATCH", f"/v1/appStoreReviewDetails/{current['id']}", {"data": {
            "type": "appStoreReviewDetails", "id": current["id"], "attributes": attributes}})
    else:
        api.call("POST", "/v1/appStoreReviewDetails", {"data": {
            "type": "appStoreReviewDetails", "attributes": attributes,
            "relationships": {"appStoreVersion": {"data": {"type": "appStoreVersions", "id": target}}}}})
    print(f"copied the App Review information of {version['versionString']}", flush=True)


def submit(api, bundle_id: str, build_number: str, marketing: str, notes: dict[str, str],
           timeout: float, sleep=time.sleep, clock=time.monotonic) -> None:
    app = app_id(api, bundle_id)
    build = wait_for_build(api, app, build_number, marketing, timeout, sleep, clock)
    versions = app_versions(api, app)
    target = next((v for v in versions if v["versionString"] == marketing), None)
    if target is None:
        in_flight = [v["versionString"] for v in versions if v["state"] in OPEN_TRAIN]
        if in_flight:
            raise SystemExit(f"version {in_flight[0]} is still in flight; {marketing} cannot open beside it")
        created = api.call("POST", "/v1/appStoreVersions", {"data": {
            "type": "appStoreVersions",
            "attributes": {"platform": "IOS", "versionString": marketing, "releaseType": "AFTER_APPROVAL"},
            "relationships": {"app": {"data": {"type": "apps", "id": app}}}}})
        target = {"id": created["data"]["id"], "versionString": marketing, "state": "PREPARE_FOR_SUBMISSION"}
        print(f"opened App Store version {marketing}", flush=True)
    if target["state"] not in OPEN_TRAIN:
        raise SystemExit(f"App Store version {marketing} is {target['state']}: archive the release "
                         f"under the version `marketing-version` prints")

    attached = (api.call("GET", f"/v1/appStoreVersions/{target['id']}/build") or {}).get("data")
    if target["state"] in IN_REVIEW:
        if attached and attached["id"] == build:
            print(f"{marketing} ({build_number}) is already {target['state']}", flush=True)
            return
        cancel_review(api, app, target["id"], timeout, sleep, clock)

    api.call("PATCH", f"/v1/appStoreVersions/{target['id']}", {"data": {
        "type": "appStoreVersions", "id": target["id"],
        "attributes": {"releaseType": "AFTER_APPROVAL"},
        "relationships": {"build": {"data": {"type": "builds", "id": build}}}}})
    print(f"attached build {build_number} to {marketing}, released on approval", flush=True)

    # App Store Connect takes "What's New" only once an earlier version exists.
    if any(v["id"] != target["id"] for v in versions):
        localizations = api.call("GET", f"/v1/appStoreVersions/{target['id']}/appStoreVersionLocalizations")
        for localization in localizations["data"]:
            text = notes_for(localization["attributes"]["locale"], notes)
            if text:
                api.call("PATCH", f"/v1/appStoreVersionLocalizations/{localization['id']}", {"data": {
                    "type": "appStoreVersionLocalizations", "id": localization["id"],
                    "attributes": {"whatsNew": text}}})
                print(f"wrote What's New for {localization['attributes']['locale']}", flush=True)

    ensure_review_notes(api, target["id"], versions)

    drafts = api.call("GET", path("/v1/reviewSubmissions", **{
        "filter[app]": app, "filter[platform]": "IOS", "filter[state]": REUSABLE_SUBMISSIONS}))["data"]
    if drafts:
        submission = drafts[0]["id"]
        items = api.call("GET", path(f"/v1/reviewSubmissions/{submission}/items",
                                     include="appStoreVersion"))["data"]
        mine = [i for i in items if i["relationships"]["appStoreVersion"]["data"]["id"] == target["id"]]
        holds = bool(mine)
        # A rejected submission goes back to review only once its rejected
        # item is marked resolved ("Update Review" in App Store Connect).
        for item in mine:
            if (item.get("attributes") or {}).get("state") == "REJECTED":
                api.call("PATCH", f"/v1/reviewSubmissionItems/{item['id']}", {"data": {
                    "type": "reviewSubmissionItems", "id": item["id"], "attributes": {"resolved": True}}})
                print(f"marked the rejected {marketing} resolved", flush=True)
    else:
        created = api.call("POST", "/v1/reviewSubmissions", {"data": {
            "type": "reviewSubmissions", "attributes": {"platform": "IOS"},
            "relationships": {"app": {"data": {"type": "apps", "id": app}}}}})
        submission, holds = created["data"]["id"], False
    if not holds:
        api.call("POST", "/v1/reviewSubmissionItems", {"data": {
            "type": "reviewSubmissionItems", "relationships": {
                "reviewSubmission": {"data": {"type": "reviewSubmissions", "id": submission}},
                "appStoreVersion": {"data": {"type": "appStoreVersions", "id": target["id"]}}}}})
    api.call("PATCH", f"/v1/reviewSubmissions/{submission}", {"data": {
        "type": "reviewSubmissions", "id": submission, "attributes": {"submitted": True}}})
    print(f"submitted {marketing} ({build_number}) for App Review", flush=True)


def status_lines(api, bundle_id: str) -> list[str]:
    app = app_id(api, bundle_id)
    lines = []
    for version in sorted(app_versions(api, app), key=lambda v: version_tuple(v["versionString"]), reverse=True):
        build = (api.call("GET", f"/v1/appStoreVersions/{version['id']}/build") or {}).get("data")
        attached = f"build {build['attributes']['version']}" if build else "no build attached"
        lines.append(f"version {version['versionString']}: {version['state']}, {attached}")
    submissions = api.call("GET", path("/v1/reviewSubmissions", **{
        "filter[app]": app, "filter[platform]": "IOS", "filter[state]": ACTIVE_SUBMISSIONS}))["data"]
    for submission in submissions:
        attributes = submission["attributes"]
        lines.append(f"review submission: {attributes['state']}, sent {attributes.get('submittedDate')}")
    return lines


def connect_from_env() -> Connect:
    missing = [name for name in ("APPSTORECONNECT_API_KEY_ID", "APPSTORECONNECT_API_ISSUER_ID",
                                 "APPSTORECONNECT_API_KEY_PATH") if not os.environ.get(name)]
    if missing:
        raise SystemExit(f"missing {', '.join(missing)}")
    return Connect(os.environ["APPSTORECONNECT_API_KEY_ID"], os.environ["APPSTORECONNECT_API_ISSUER_ID"],
                   Path(os.environ["APPSTORECONNECT_API_KEY_PATH"]))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    pick = commands.add_parser("marketing-version")
    pick.add_argument("--bundle-id", required=True)
    pick.add_argument("--default", required=True)
    send = commands.add_parser("submit")
    send.add_argument("--bundle-id", required=True)
    send.add_argument("--build-number", required=True)
    send.add_argument("--marketing-version", required=True)
    send.add_argument("--notes-dir", required=True)
    send.add_argument("--timeout-minutes", type=int, default=90)
    read = commands.add_parser("status")
    read.add_argument("--bundle-id", required=True)
    args = parser.parse_args()

    api = connect_from_env()
    if args.command == "status":
        print("\n".join(status_lines(api, args.bundle_id)))
        return
    if args.command == "marketing-version":
        versions = [(v["versionString"], v["state"]) for v in app_versions(api, app_id(api, args.bundle_id))]
        year = datetime.datetime.now(datetime.timezone.utc).year
        print(next_marketing_version(versions, args.default, year))
        return
    notes = {p.stem: p.read_text(encoding="utf-8").strip() for p in Path(args.notes_dir).glob("*.txt")}
    submit(api, args.bundle_id, args.build_number, args.marketing_version, notes,
           timeout=args.timeout_minutes * 60)


if __name__ == "__main__":
    try:
        main()
    except ApiError as error:
        sys.exit(str(error))

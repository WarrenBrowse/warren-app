#!/usr/bin/env python3
"""Unit tests for ci/appstore-release.py.

A production tag puts the iOS build in front of App Review with no human in
App Store Connect: the version the build is archived under, the build
attached to it, the release notes, the release type and the review
submission all come from this script. A wrong decision either ships nothing
(a build left in TestFlight) or replaces a build already in review, so each
state App Store Connect can be in is exercised against an in-memory model of
its API. The JWT is checked with a real openssl signature, the one boundary
that differs between the macOS (LibreSSL) and Linux (OpenSSL) runners.
"""

import base64
import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

_SPEC = importlib.util.spec_from_file_location(
    "appstore_release", Path(__file__).with_name("appstore-release.py")
)
asr = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(asr)

BUNDLE = "com.warrenbrowse.vpn.ios"


def unb64url(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def der_signature(r: bytes, s: bytes) -> bytes:
    def integer(value: bytes) -> bytes:
        value = value.lstrip(b"\0") or b"\0"
        if value[0] & 0x80:
            value = b"\0" + value
        return b"\x02" + bytes([len(value)]) + value

    body = integer(r) + integer(s)
    return b"\x30" + bytes([len(body)]) + body


class DerToRaw(unittest.TestCase):
    def test_pads_each_half_to_32_bytes_and_drops_the_sign_byte(self):
        r = b"\x80" + b"\x11" * 31  # high bit set: DER prepends 0x00
        s = b"\x00\x00" + b"\x22" * 30  # leading zeros: DER drops them
        self.assertEqual(asr.der_to_raw_ecdsa(der_signature(r, s)), r + s)

    def test_refuses_what_is_not_a_der_sequence(self):
        with self.assertRaises(ValueError):
            asr.der_to_raw_ecdsa(b"\x31\x00")


class Token(unittest.TestCase):
    def test_carries_the_key_issuer_audience_and_a_lifetime_apple_accepts(self):
        token = asr.make_token("KEY123", "issuer-uuid", Path("unused.p8"), 1_000_000,
                               sign=lambda _key, _data: der_signature(b"\x01" * 32, b"\x02" * 32))
        header, payload, signature = token.split(".")
        self.assertEqual(json.loads(unb64url(header)), {"alg": "ES256", "kid": "KEY123", "typ": "JWT"})
        claims = json.loads(unb64url(payload))
        self.assertEqual(claims["iss"], "issuer-uuid")
        self.assertEqual(claims["aud"], "appstoreconnect-v1")
        self.assertEqual(claims["iat"], 1_000_000)
        # App Store Connect refuses a token that lives more than 20 minutes.
        self.assertLessEqual(claims["exp"] - claims["iat"], 1200)
        self.assertEqual(unb64url(signature), b"\x01" * 32 + b"\x02" * 32)

    def test_signs_with_openssl_in_a_form_openssl_verifies(self):
        with tempfile.TemporaryDirectory() as tmp:
            key = Path(tmp) / "AuthKey.p8"
            pub = Path(tmp) / "pub.pem"
            subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout",
                            "-out", str(Path(tmp) / "ec.pem")], check=True, capture_output=True)
            subprocess.run(["openssl", "pkcs8", "-topk8", "-nocrypt", "-in", str(Path(tmp) / "ec.pem"),
                            "-out", str(key)], check=True, capture_output=True)
            subprocess.run(["openssl", "ec", "-in", str(key), "-pubout", "-out", str(pub)],
                           check=True, capture_output=True)
            token = asr.make_token("KEY123", "issuer", key, 1_000_000)
            header, payload, signature = token.split(".")
            raw = unb64url(signature)
            self.assertEqual(len(raw), 64)
            (Path(tmp) / "data").write_bytes(f"{header}.{payload}".encode())
            (Path(tmp) / "sig").write_bytes(der_signature(raw[:32], raw[32:]))
            verified = subprocess.run(
                ["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature",
                 str(Path(tmp) / "sig"), str(Path(tmp) / "data")],
                capture_output=True, text=True,
            )
            self.assertEqual(verified.returncode, 0, verified.stdout + verified.stderr)


class MarketingVersion(unittest.TestCase):
    def test_takes_the_project_default_for_an_app_with_no_version(self):
        self.assertEqual(asr.next_marketing_version([], "2026.3", 2026), "2026.3")

    def test_reuses_a_version_whose_train_is_still_open(self):
        for state in ("PREPARE_FOR_SUBMISSION", "WAITING_FOR_REVIEW", "IN_REVIEW", "REJECTED"):
            with self.subTest(state=state):
                self.assertEqual(
                    asr.next_marketing_version([("2026.3", state)], "2026.3", 2026), "2026.3"
                )

    def test_moves_past_a_released_version_within_its_year(self):
        versions = [("2026.3", "READY_FOR_DISTRIBUTION"), ("2026.10", "READY_FOR_SALE")]
        self.assertEqual(asr.next_marketing_version(versions, "2026.3", 2026), "2026.11")

    def test_opens_the_new_year_at_one(self):
        self.assertEqual(
            asr.next_marketing_version([("2026.4", "READY_FOR_SALE")], "2026.3", 2027), "2027.1"
        )

    def test_never_goes_below_a_project_default_bumped_by_hand(self):
        self.assertEqual(
            asr.next_marketing_version([("2026.3", "READY_FOR_SALE")], "2026.7", 2026), "2026.7"
        )


class FakeConnect:
    """App Store Connect's API, as far as the script uses it."""

    def __init__(self, versions=(), builds=(), localizations=("en-US",), review_notes="Reviewer voucher."):
        self.versions = {}
        # version id -> App Review information. A version the API creates has
        # none: the script cannot count on App Store Connect copying it.
        self.review = {}
        for i, (string, state, build) in enumerate(versions):
            self.versions[f"v{i}"] = {"versionString": string, "state": state, "build": build,
                                      "releaseType": "MANUAL"}
            if review_notes is not None:
                self.review[f"v{i}"] = {"id": f"rd-v{i}", "attributes": {
                    "contactEmail": "support@example.com", "demoAccountRequired": False,
                    "notes": review_notes}}
        # build id -> {"version", "marketing", "states": [processingState per poll]}
        self.builds = {b["id"]: dict(b) for b in builds}
        self.locales = list(localizations)
        self.whats_new = {}
        self.submissions = {}
        self.calls = []

    def add_submission(self, state, version_id, item_state="READY_FOR_REVIEW"):
        sid = f"s{len(self.submissions)}"
        self.submissions[sid] = {"state": state, "items": [version_id], "item_states": {version_id: item_state}}
        return sid

    def call(self, method, path, body=None):
        self.calls.append((method, path))
        url = urlsplit(path)
        query = {k: v[0] for k, v in parse_qs(url.query).items()}
        parts = url.path.strip("/").split("/")[1:]
        handler = getattr(self, f"{method.lower()}_{parts[0]}")
        return handler(parts[1:], query, body)

    def get_apps(self, rest, query, body):
        if not rest:
            return {"data": [{"id": "app1"}] if query["filter[bundleId]"] == BUNDLE else []}
        return {"data": [
            {"id": vid, "attributes": {"versionString": v["versionString"], "appVersionState": v["state"]}}
            for vid, v in self.versions.items()
        ]}

    def get_builds(self, rest, query, body):
        for bid, build in self.builds.items():
            if (build["version"], build["marketing"]) == (
                query["filter[version]"], query["filter[preReleaseVersion.version]"]
            ):
                states = build["states"]
                state = states.pop(0) if len(states) > 1 else states[0]
                if state is None:
                    return {"data": []}
                return {"data": [{"id": bid, "attributes": {"processingState": state}}]}
        return {"data": []}

    def get_appStoreVersions(self, rest, query, body):
        version = self.versions[rest[0]]
        if rest[1:] == ["build"]:
            if not version["build"]:
                return {"data": None}
            number = self.builds.get(version["build"], {}).get("version")
            return {"data": {"type": "builds", "id": version["build"], "attributes": {"version": number}}}
        if rest[1:] == ["appStoreVersionLocalizations"]:
            return {"data": [{"id": f"{rest[0]}-{loc}", "attributes": {"locale": loc}} for loc in self.locales]}
        if rest[1:] == ["appStoreReviewDetail"]:
            if rest[0] not in self.review:
                raise asr.ApiError(404, "NOT_FOUND", "There is no resource of type 'appStoreReviewDetails'")
            detail = self.review[rest[0]]
            return {"data": {"id": detail["id"], "attributes": dict(detail["attributes"])}}
        return {"data": {"id": rest[0], "attributes": {"appVersionState": version["state"]}}}

    def post_appStoreReviewDetails(self, rest, query, body):
        vid = body["data"]["relationships"]["appStoreVersion"]["data"]["id"]
        self.review[vid] = {"id": f"rd-{vid}", "attributes": dict(body["data"]["attributes"])}
        return {"data": {"id": f"rd-{vid}"}}

    def patch_appStoreReviewDetails(self, rest, query, body):
        detail = next(d for d in self.review.values() if d["id"] == rest[0])
        detail["attributes"].update(body["data"]["attributes"])
        return {"data": {"id": rest[0]}}

    def post_appStoreVersions(self, rest, query, body):
        attributes = body["data"]["attributes"]
        vid = f"v{len(self.versions)}"
        self.versions[vid] = {"versionString": attributes["versionString"], "state": "PREPARE_FOR_SUBMISSION",
                              "build": None, "releaseType": attributes.get("releaseType", "MANUAL")}
        return {"data": {"id": vid}}

    def patch_appStoreVersions(self, rest, query, body):
        version = self.versions[rest[0]]
        if version["state"] not in asr.EDITABLE:
            raise asr.ApiError(409, "STATE_ERROR", "the version cannot be edited in review")
        data = body["data"]
        version["releaseType"] = data.get("attributes", {}).get("releaseType", version["releaseType"])
        build = data.get("relationships", {}).get("build", {}).get("data")
        if build:
            version["build"] = build["id"]
        return {"data": {"id": rest[0]}}

    def patch_appStoreVersionLocalizations(self, rest, query, body):
        self.whats_new[rest[0]] = body["data"]["attributes"]["whatsNew"]
        return {"data": {"id": rest[0]}}

    def get_reviewSubmissions(self, rest, query, body):
        if rest and rest[1] == "items":
            submission = self.submissions[rest[0]]
            return {"data": [
                {"id": f"{rest[0]}-{vid}", "attributes": {"state": submission["item_states"][vid]},
                 "relationships": {"appStoreVersion": {"data": {"type": "appStoreVersions", "id": vid}}}}
                for vid in submission["items"]
            ]}
        wanted = set(query["filter[state]"].split(","))
        return {"data": [{"id": sid, "attributes": {"state": s["state"], "submittedDate": "2026-12-20T10:00:00Z"}}
                         for sid, s in self.submissions.items() if s["state"] in wanted]}

    def post_reviewSubmissions(self, rest, query, body):
        sid = f"s{len(self.submissions)}"
        self.submissions[sid] = {"state": "READY_FOR_REVIEW", "items": [], "item_states": {}}
        return {"data": {"id": sid}}

    def post_reviewSubmissionItems(self, rest, query, body):
        relationships = body["data"]["relationships"]
        sid = relationships["reviewSubmission"]["data"]["id"]
        vid = relationships["appStoreVersion"]["data"]["id"]
        self.submissions[sid]["items"].append(vid)
        self.submissions[sid]["item_states"][vid] = "READY_FOR_REVIEW"
        self.versions[vid]["state"] = "READY_FOR_REVIEW"
        return {"data": {"id": f"{sid}-{vid}"}}

    def patch_reviewSubmissionItems(self, rest, query, body):
        sid, vid = rest[0].split("-", 1)
        if body["data"]["attributes"].get("resolved"):
            self.submissions[sid]["item_states"][vid] = "READY_FOR_REVIEW"
        return {"data": {"id": rest[0]}}

    def patch_reviewSubmissions(self, rest, query, body):
        submission = self.submissions[rest[0]]
        attributes = body["data"]["attributes"]
        if attributes.get("submitted"):
            if "REJECTED" in submission["item_states"].values():
                raise asr.ApiError(409, "STATE_ERROR", "a rejected item must be resolved before resubmission")
            submission["state"] = "WAITING_FOR_REVIEW"
            for vid in submission["items"]:
                self.versions[vid]["state"] = "WAITING_FOR_REVIEW"
        if attributes.get("canceled"):
            submission["state"] = "COMPLETE"
            for vid in submission["items"]:
                self.versions[vid]["state"] = "DEVELOPER_REJECTED"
        return {"data": {"id": rest[0]}}


class Clock:
    def __init__(self):
        self.now = 0.0

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


def run_submit(api, build="1.1.80", marketing="2026.4", notes=None, timeout=600):
    clock = Clock()
    return asr.submit(api, BUNDLE, build, marketing, notes or {}, timeout=timeout,
                      sleep=clock.sleep, clock=clock.time)


class Submit(unittest.TestCase):
    def test_first_version_gets_its_processed_build_and_goes_to_review(self):
        api = FakeConnect(
            versions=[("2026.3", "PREPARE_FOR_SUBMISSION", None)],
            builds=[{"id": "b76", "version": "1.1.76", "marketing": "2026.3",
                     "states": [None, "PROCESSING", "VALID"]}],
        )
        run_submit(api, "1.1.76", "2026.3", {"en-US": "• Notes."})
        version = api.versions["v0"]
        self.assertEqual(version["build"], "b76")
        self.assertEqual(version["releaseType"], "AFTER_APPROVAL")
        self.assertEqual(version["state"], "WAITING_FOR_REVIEW")
        # A first version has no "What's New" for App Store Connect to accept.
        self.assertEqual(api.whats_new, {})

    def test_an_update_creates_its_version_and_writes_the_notes_of_each_locale(self):
        api = FakeConnect(
            versions=[("2026.3", "READY_FOR_SALE", "b76")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
            localizations=("en-US", "fr-FR", "de-DE"),
        )
        run_submit(api, notes={"en-US": "• English.", "fr-FR": "• Français."})
        created = [v for v in api.versions.values() if v["versionString"] == "2026.4"]
        self.assertEqual(len(created), 1)
        self.assertEqual(created[0]["build"], "b80")
        self.assertEqual(created[0]["releaseType"], "AFTER_APPROVAL")
        self.assertEqual(created[0]["state"], "WAITING_FOR_REVIEW")
        self.assertEqual(api.whats_new, {"v1-en-US": "• English.", "v1-fr-FR": "• Français.",
                                         "v1-de-DE": "• English."})

    def test_a_build_already_in_review_is_left_alone(self):
        api = FakeConnect(
            versions=[("2026.4", "WAITING_FOR_REVIEW", "b80")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
        )
        sid = api.add_submission("WAITING_FOR_REVIEW", "v0")
        run_submit(api)
        self.assertEqual(api.submissions[sid]["state"], "WAITING_FOR_REVIEW")
        self.assertFalse([c for c in api.calls if c[0] != "GET"])

    def test_a_newer_build_replaces_the_one_in_review(self):
        api = FakeConnect(
            versions=[("2026.4", "WAITING_FOR_REVIEW", "b79")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
        )
        old = api.add_submission("WAITING_FOR_REVIEW", "v0")
        run_submit(api)
        self.assertEqual(api.submissions[old]["state"], "COMPLETE")
        self.assertEqual(api.versions["v0"]["build"], "b80")
        self.assertEqual(api.versions["v0"]["state"], "WAITING_FOR_REVIEW")

    def test_a_draft_submission_is_reused(self):
        api = FakeConnect(
            versions=[("2026.4", "READY_FOR_REVIEW", "b80")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
        )
        draft = api.add_submission("READY_FOR_REVIEW", "v0")
        run_submit(api)
        self.assertEqual(list(api.submissions), [draft])
        self.assertEqual(api.submissions[draft]["items"], ["v0"])
        self.assertEqual(api.submissions[draft]["state"], "WAITING_FOR_REVIEW")

    def test_a_rejected_version_takes_the_new_build_and_goes_back_to_review(self):
        api = FakeConnect(
            versions=[("2026.4", "REJECTED", "b79")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
        )
        rejected = api.add_submission("UNRESOLVED_ISSUES", "v0", item_state="REJECTED")
        run_submit(api)
        self.assertEqual(list(api.submissions), [rejected])
        self.assertEqual(api.versions["v0"]["build"], "b80")
        self.assertEqual(api.submissions[rejected]["state"], "WAITING_FOR_REVIEW")
        self.assertEqual(api.versions["v0"]["state"], "WAITING_FOR_REVIEW")

    def test_a_new_version_takes_the_review_information_of_the_latest_one(self):
        api = FakeConnect(
            versions=[("2026.3", "READY_FOR_SALE", "b76"), ("2026.10", "READY_FOR_SALE", "b79")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.11", "states": ["VALID"]}],
        )
        api.review["v0"]["attributes"]["notes"] = "Old voucher."
        api.review["v1"]["attributes"]["notes"] = "Current voucher."
        run_submit(api, marketing="2026.11")
        created = next(vid for vid, v in api.versions.items() if v["versionString"] == "2026.11")
        self.assertEqual(api.review[created]["attributes"],
                         {"contactEmail": "support@example.com", "demoAccountRequired": False,
                          "notes": "Current voucher."})
        self.assertEqual(api.versions[created]["state"], "WAITING_FOR_REVIEW")

    def test_a_version_with_no_review_notes_anywhere_is_not_submitted(self):
        api = FakeConnect(
            versions=[("2026.4", "PREPARE_FOR_SUBMISSION", None)],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
            review_notes=None,
        )
        with self.assertRaisesRegex(SystemExit, "App Review notes"):
            run_submit(api)
        self.assertFalse(api.submissions)

    def test_a_build_apple_could_not_process_stops_the_release(self):
        api = FakeConnect(
            versions=[("2026.4", "PREPARE_FOR_SUBMISSION", None)],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["INVALID"]}],
        )
        with self.assertRaisesRegex(SystemExit, "INVALID"):
            run_submit(api)

    def test_a_build_that_never_appears_stops_the_release_at_the_deadline(self):
        api = FakeConnect(versions=[("2026.4", "PREPARE_FOR_SUBMISSION", None)])
        with self.assertRaisesRegex(SystemExit, "1.1.80"):
            run_submit(api, timeout=120)

    def test_a_version_already_released_is_refused(self):
        api = FakeConnect(
            versions=[("2026.4", "READY_FOR_SALE", "b79")],
            builds=[{"id": "b80", "version": "1.1.80", "marketing": "2026.4", "states": ["VALID"]}],
        )
        with self.assertRaisesRegex(SystemExit, "2026.4"):
            run_submit(api)


class Status(unittest.TestCase):
    def test_names_each_version_newest_first_with_its_state_and_build(self):
        api = FakeConnect(
            versions=[("2026.3", "READY_FOR_DISTRIBUTION", "b1"), ("2026.10", "REJECTED", None)],
            builds=[{"id": "b1", "version": "1.1.78", "marketing": "2026.3", "states": ["VALID"]}],
        )
        self.assertEqual(asr.status_lines(api, BUNDLE), [
            "version 2026.10: REJECTED, no build attached",
            "version 2026.3: READY_FOR_DISTRIBUTION, build 1.1.78",
        ])

    def test_names_the_active_review_submission_and_when_it_was_sent(self):
        api = FakeConnect(versions=[("2026.3", "IN_REVIEW", None)])
        api.add_submission("UNRESOLVED_ISSUES", "v0")
        self.assertIn("review submission: UNRESOLVED_ISSUES, sent 2026-12-20T10:00:00Z",
                      asr.status_lines(api, BUNDLE))

    def test_changes_nothing(self):
        api = FakeConnect(versions=[("2026.3", "WAITING_FOR_REVIEW", None)])
        api.add_submission("WAITING_FOR_REVIEW", "v0")
        asr.status_lines(api, BUNDLE)
        self.assertEqual({method for method, _ in api.calls}, {"GET"})


class Errors(unittest.TestCase):
    def test_an_api_error_names_its_status_and_code_but_never_the_token(self):
        def transport(method, url, headers, data):
            return 403, json.dumps({"errors": [{"status": "403", "code": "FORBIDDEN_ERROR",
                                                "title": "Not allowed"}]}).encode()

        api = asr.Connect("KEY", "issuer", Path("k.p8"), transport=transport,
                          token=lambda: "secret-token")
        with self.assertRaises(asr.ApiError) as raised:
            api.call("GET", "/v1/apps")
        self.assertIn("403", str(raised.exception))
        self.assertIn("FORBIDDEN_ERROR", str(raised.exception))
        self.assertNotIn("secret-token", str(raised.exception))


if __name__ == "__main__":
    unittest.main()

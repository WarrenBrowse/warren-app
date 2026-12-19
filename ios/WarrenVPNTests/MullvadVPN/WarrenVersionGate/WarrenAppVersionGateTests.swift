//
//  WarrenAppVersionGateTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenRustRuntime
@testable import WarrenVPN

final class WarrenAppVersionGateTests: XCTestCase {
    private let day: TimeInterval = 24 * 60 * 60

    // MARK: - Check throttling

    func testCheckIsDueWhenNeverChecked() {
        XCTAssertTrue(warrenVersionCheckIsDue(lastCheck: nil, now: Date(), interval: day))
    }

    func testCheckIsNotDueWithinInterval() {
        let now = Date()
        XCTAssertFalse(
            warrenVersionCheckIsDue(lastCheck: now.addingTimeInterval(-60), now: now, interval: day)
        )
    }

    func testCheckIsDueAfterInterval() {
        let now = Date()
        XCTAssertTrue(
            warrenVersionCheckIsDue(
                lastCheck: now.addingTimeInterval(-day - 1),
                now: now,
                interval: day
            )
        )
    }

    func testCheckIsDueOnClockRollback() {
        let now = Date()
        XCTAssertTrue(
            warrenVersionCheckIsDue(lastCheck: now.addingTimeInterval(3600), now: now, interval: day)
        )
    }

    // MARK: - Gate decision

    func testGateFailsOpenWithoutSnapshot() {
        XCTAssertFalse(warrenUpdateGateShouldBlock(snapshot: nil, currentAppVersion: "2026.3"))
    }

    func testGateBlocksUnsupportedVersion() {
        let snapshot = WarrenVersionGateSnapshot(
            supported: false,
            latestVersion: "2026.9",
            checkedAppVersion: "2026.3"
        )
        XCTAssertTrue(warrenUpdateGateShouldBlock(snapshot: snapshot, currentAppVersion: "2026.3"))
    }

    func testGateAllowsSupportedVersion() {
        let snapshot = WarrenVersionGateSnapshot(
            supported: true,
            latestVersion: "2026.9",
            checkedAppVersion: "2026.3"
        )
        XCTAssertFalse(warrenUpdateGateShouldBlock(snapshot: snapshot, currentAppVersion: "2026.3"))
    }

    func testGateIgnoresSnapshotFromAnotherAppVersion() {
        // The app was updated since the blocking verdict was cached: fail
        // open until the next check re-evaluates the new version.
        let snapshot = WarrenVersionGateSnapshot(
            supported: false,
            latestVersion: "2026.9",
            checkedAppVersion: "2026.3"
        )
        XCTAssertFalse(warrenUpdateGateShouldBlock(snapshot: snapshot, currentAppVersion: "2026.9"))
    }

    // MARK: - Account refused for this build (`update_required`)

    private func gate(accountRefused: @escaping @Sendable () -> Bool) throws -> WarrenAppVersionGate {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "WarrenAppVersionGateTests.\(UUID())"))
        return WarrenAppVersionGate(
            defaults: defaults,
            currentAppVersion: "2026.3",
            accountRefused: accountRefused
        )
    }

    func testAnAccountRefusedForThisBuildBlocksWithoutAnyManifest() throws {
        let gate = try gate(accountRefused: { true })
        XCTAssertTrue(gate.accountUpdateRequired)
        XCTAssertTrue(gate.isBlocked, "a build the API no longer signs in must update")
    }

    func testNoRefusalLeavesTheManifestDecision() throws {
        let gate = try gate(accountRefused: { false })
        XCTAssertFalse(gate.accountUpdateRequired)
        XCTAssertFalse(gate.isBlocked, "no manifest and no refusal never blocks")
    }

    func testTheRustFlagIsDownInAProcessTheApiNeverRefused() {
        XCTAssertFalse(warren_account_update_required())
    }

    /// The app configured its device over the App Group container at launch,
    /// which is where a refusal is kept: one an earlier launch of this build
    /// met, or the extension, blocks the relaunched app before any call of
    /// its own, and an updated build does not inherit it. The record is the
    /// one `warren-standing` writes (`UPDATE_REQUIRED_FILE`).
    func testARefusalKeptByAnEarlierLaunchOfThisBuildBlocksTheRelaunchOnly() throws {
        let directory = try XCTUnwrap(
            WarrenDeviceLaunch.configuredDirectory,
            "the test host configures its device at launch"
        )
        let version = try XCTUnwrap(
            Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        )
        let kept = URL(fileURLWithPath: directory).appendingPathComponent("warren-update-required.json")
        defer { try? FileManager.default.removeItem(at: kept) }
        XCTAssertFalse(warren_account_update_required())

        try Data(#"{"refused_version":"\#(version)"}"#.utf8).write(to: kept)
        XCTAssertTrue(warren_account_update_required(), "the relaunched build is still refused")
        XCTAssertTrue(try gate(accountRefused: { warren_account_update_required() }).isBlocked)

        try Data(#"{"refused_version":"0.0.1"}"#.utf8).write(to: kept)
        XCTAssertFalse(warren_account_update_required(), "an updated build does not inherit the refusal")
    }

    func testTheRefusalIsExplainedInEveryShippedLanguageWithoutALongDash() throws {
        let data = try Data(contentsOf: Self.iosDir.appendingPathComponent("Assets/Localizable.xcstrings"))
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: Any])
        let entry = try XCTUnwrap(strings["account_update_required"] as? [String: Any])
        let localizations = try XCTUnwrap(entry["localizations"] as? [String: Any])
        let values: [String: String] = localizations.reduce(into: [:]) { values, localization in
            let unit = (localization.value as? [String: Any])?["stringUnit"] as? [String: Any]
            values[localization.key] = unit?["value"] as? String
        }

        XCTAssertEqual(
            values["en"],
            "Update required: this account now signs in with its post-quantum key. Update Warren to keep using it."
        )
        // The generic message of the same screen, which ships in every language.
        let generic =
            "This version of Warren is no longer supported. "
            + "To keep your connection protected, you must update the app to keep using it."
        let reference = try XCTUnwrap(strings[generic] as? [String: Any])
        let languages = try XCTUnwrap(reference["localizations"] as? [String: Any]).keys
        for language in languages {
            XCTAssertFalse((values[language] ?? "").isEmpty, "\(language): untranslated")
        }
        let longDashes = ["\u{2013}", "\u{2014}"]
        for (language, value) in values where longDashes.contains(where: value.contains) {
            XCTFail("\(language): a long dash in the refusal")
        }

        let source = try String(
            contentsOf: Self.iosDir.appendingPathComponent("WarrenVPN/Classes/WarrenAppVersionGate.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains("\"account_update_required\""), "the screen reads another key")
    }

    /// `ios/WarrenVPNTests/MullvadVPN/WarrenVersionGate/WarrenAppVersionGateTests.swift`
    private static let iosDir = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()

    // MARK: - What the manifest request tells the server

    /// The store listings promise that the version check sends no identifier,
    /// no app version and no system version. URLSession fills in what a request
    /// leaves unset: its default User-Agent names the app, its build number and
    /// the CFNetwork and Darwin versions, its Accept-Language the user's
    /// languages, the cookie store and the cache add cookies and validators.
    func testTheManifestRequestNamesNoVersionNoDeviceAndCarriesNoCookieOrValidator() async throws {
        let sent = SentRequests()
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "WarrenAppVersionGateTests.\(UUID())"))
        let gate = WarrenAppVersionGate(
            defaults: defaults,
            currentAppVersion: "2026.3",
            accountRefused: { false },
            fetch: { request in
                sent.append(request)
                throw URLError(.notConnectedToInternet)
            }
        )

        _ = await gate.refreshIfDue()

        let request = try XCTUnwrap(sent.only)
        XCTAssertEqual(
            request.url?.absoluteString,
            "\(WarrenProductAnchors.current.apiURL)/updates/desktop/ios.json"
        )
        XCTAssertEqual(request.allHTTPHeaderFields, ["User-Agent": "warren-app", "Accept-Language": "*"])
        XCTAssertFalse(request.httpShouldHandleCookies)
        XCTAssertEqual(request.cachePolicy, .reloadIgnoringLocalCacheData)
    }

    // MARK: - Where an update comes from

    /// The App Store updates the build it distributes, and App Review refuses
    /// an app that sends its users elsewhere for one: the gate opens the store
    /// listing there, and the update banner is never raised.
    func testTheStoreBuildUpdatesFromItsAppStoreListingOnly() throws {
        let prod = try ClientRulesFixtures.productRow("prod")

        XCTAssertEqual(WarrenAppStoreListing.url(for: prod).absoluteString, "https://apps.apple.com/app/id6846878515")
        XCTAssertFalse(WarrenAppStoreListing.raisesUpdateBanner(for: prod))
    }

    func testABuildOutsideTheStoreUpdatesFromItsChannelDownloadPage() throws {
        let beta = try ClientRulesFixtures.productRow("beta")

        XCTAssertEqual(WarrenAppStoreListing.url(for: beta).absoluteString, beta.downloadURL)
        XCTAssertTrue(WarrenAppStoreListing.raisesUpdateBanner(for: beta))
    }

    // MARK: - Soft update-available path

    func testUpdateAvailableWhenManifestListsNewerVersion() {
        let snapshot = WarrenVersionGateSnapshot(
            supported: true,
            latestVersion: "2026.4",
            checkedAppVersion: "2026.3"
        )
        XCTAssertEqual(
            warrenUpdateAvailableVersion(snapshot: snapshot, currentAppVersion: "2026.3"),
            "2026.4"
        )
    }

    func testNoUpdateAvailableWhenUpToDate() {
        let snapshot = WarrenVersionGateSnapshot(
            supported: true,
            latestVersion: "2026.3",
            checkedAppVersion: "2026.3"
        )
        XCTAssertNil(warrenUpdateAvailableVersion(snapshot: snapshot, currentAppVersion: "2026.3"))
    }

    func testNoUpdateAvailableWithoutSnapshot() {
        XCTAssertNil(warrenUpdateAvailableVersion(snapshot: nil, currentAppVersion: "2026.3"))
    }

    // MARK: - Route decision

    func testBlockedUpdateRoutePreemptsEverything() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: true,
                agreedToTOS: false,
                onboardingComplete: false,
                isRevoked: true,
                walletExists: false,
                isExpired: true
            ),
            [.blockedUpdate]
        )
    }

    // MARK: - Manifest verification through the Rust FFI

    /// Real `ios.json` snapshot carrying the legacy signature alone
    /// (minimum_supported_version 2026.3, latest release 2026.3,
    /// `metadata_expiry` 2027-01-06). Every channel pins that legacy key; only
    /// prod also requires the composite signature. The accepting and blocking
    /// paths are covered in Rust (`warren_version_ffi` tests) against a test
    /// trust, since a manifest signed by the real composite key would be a
    /// replayable production artifact.
    private var fixtureManifest: Data {
        get throws {
            let url = try XCTUnwrap(
                Bundle(for: Self.self).url(forResource: "ios-manifest", withExtension: "json"),
                "ios-manifest.json fixture must be bundled with the test target"
            )
            return try Data(contentsOf: url)
        }
    }

    func testTheLegacySignatureAloneIsTrustedOnlyWhereTheChannelAcceptsIt() throws {
        let verified = WarrenVersionManifestVerifier.verify(
            manifest: try fixtureManifest,
            currentVersion: "2026.3"
        )
        if WarrenProductAnchors.current.isProd {
            XCTAssertNil(verified, "prod requires the composite signature beside the legacy one")
        } else {
            let info = try XCTUnwrap(verified)
            XCTAssertTrue(info.supported)
            XCTAssertEqual(info.latestVersion, "2026.3")
        }
    }

    func testTheVerifierResultDecodesBothVerdictsOfTheRustSide() throws {
        let decoder = JSONDecoder()
        XCTAssertEqual(
            try decoder.decode(
                WarrenVerifiedVersionInfo.self,
                from: Data(#"{"supported":true,"latest_version":"2026.3"}"#.utf8)
            ),
            WarrenVerifiedVersionInfo(supported: true, latestVersion: "2026.3")
        )
        XCTAssertEqual(
            try decoder.decode(
                WarrenVerifiedVersionInfo.self,
                from: Data(#"{"supported":false}"#.utf8)
            ),
            WarrenVerifiedVersionInfo(supported: false, latestVersion: nil)
        )
    }

    func testVerifierRejectsTamperedManifest() throws {
        var json = try XCTUnwrap(String(data: fixtureManifest, encoding: .utf8))
        json = json.replacingOccurrences(
            of: "\"minimum_supported_version\": \"2026.3\"",
            with: "\"minimum_supported_version\": \"9999.0.0\""
        )
        XCTAssertNil(
            WarrenVersionManifestVerifier.verify(
                manifest: Data(json.utf8),
                currentVersion: "2026.3"
            )
        )
    }

    func testVerifierRejectsGarbage() {
        XCTAssertNil(
            WarrenVersionManifestVerifier.verify(
                manifest: Data("not a manifest".utf8),
                currentVersion: "2026.3"
            )
        )
    }
}

private final class SentRequests: @unchecked Sendable {
    private let lock = NSLock()
    private var requests: [URLRequest] = []

    func append(_ request: URLRequest) {
        lock.withLock { requests.append(request) }
    }

    var only: URLRequest? {
        lock.withLock { requests.count == 1 ? requests.first : nil }
    }
}

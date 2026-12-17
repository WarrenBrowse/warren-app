//
//  WarrenAppVersionGate.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Forced-update gate driven by the signed `ios.json` update manifest,
//  the same Ed25519-signed metadata the desktop daemon and Android use.
//  The manifest is fetched at most once per day with URLSession, verified
//  in Rust (`WarrenVersionManifestVerifier`), and the verified verdict is
//  cached so the gate decision is available synchronously at launch.
//
//  Failure policy: no manifest (network error, never fetched) means no
//  gate, so a flaky network can never lock users out. A manifest that
//  fails signature verification is treated as absent too, but logged:
//  its content is never trusted in either direction.
//
//  The API can also refuse this build's sign-in (`update_required`: the
//  account now signs in with its post-quantum key). Rust raises a process
//  flag on that refusal and keeps it in the App Group container for the
//  next launches of the same build; it blocks too, with its own explanation.
//

import Foundation
import WarrenLogging
import WarrenRustRuntime
import WarrenTypes

/// Where the forced-update gate and the "update available" notice send the
/// user to get a newer build.
///
/// The App Store updates the build it distributes, and App Review refuses an
/// app that sends its users elsewhere for one, so that build opens its own
/// listing and raises no update banner (the Play build does the same). The
/// other builds are installed from their channel's download page, the one
/// Android ships as `download_url`.
enum WarrenAppStoreListing {
    static let appleID = "6846878515"

    static let url = url(for: .current)

    static func url(for anchors: WarrenProductAnchors) -> URL {
        URL(string: anchors.isStoreBuild ? "https://apps.apple.com/app/id\(appleID)" : anchors.downloadURL)!
    }

    static func raisesUpdateBanner(for anchors: WarrenProductAnchors) -> Bool {
        !anchors.isStoreBuild
    }
}

/// Last verified manifest verdict, persisted across launches.
struct WarrenVersionGateSnapshot: Codable, Equatable {
    /// Verdict of the shared minimum-version rule for `checkedAppVersion`.
    let supported: Bool
    /// Highest version listed in the manifest, if any.
    let latestVersion: String?
    /// App version the manifest was evaluated against. A snapshot taken
    /// for another version (the app got updated since) is stale.
    let checkedAppVersion: String
}

/// Whether a manifest fetch is due: never checked, or the last check is
/// older than `interval`. A future `lastCheck` (clock rollback) counts as
/// due rather than silencing checks for an arbitrary while.
func warrenVersionCheckIsDue(lastCheck: Date?, now: Date, interval: TimeInterval) -> Bool {
    guard let lastCheck else { return true }
    let elapsed = now.timeIntervalSince(lastCheck)
    return elapsed < 0 || elapsed >= interval
}

/// Whether the forced-update gate must engage. Fail-open: no snapshot, or
/// a snapshot taken for a different app version, never blocks.
func warrenUpdateGateShouldBlock(
    snapshot: WarrenVersionGateSnapshot?,
    currentAppVersion: String
) -> Bool {
    guard let snapshot, snapshot.checkedAppVersion == currentAppVersion else { return false }
    return !snapshot.supported
}

/// The forced-update screen's explanation when the API refused this build's
/// sign-in (`update_required`): the account now signs in with its
/// post-quantum key, and only a newer build can.
var warrenAccountUpdateRequiredMessage: String {
    NSLocalizedString(
        "account_update_required",
        value: "Update required: this account now signs in with its post-quantum key. Update Warren to keep using it.",
        comment: "Forced-update screen, when the account server refused this app version's sign-in."
    )
}

/// Latest manifest version strictly newer than the running one, for the
/// soft "update available" notice. `nil` when up to date or unknown.
func warrenUpdateAvailableVersion(
    snapshot: WarrenVersionGateSnapshot?,
    currentAppVersion: String
) -> String? {
    guard let latest = snapshot?.latestVersion else { return nil }
    let isNewer = latest.compare(currentAppVersion, options: .numeric) == .orderedDescending
    return isNewer ? latest : nil
}

/// Fetches, verifies and caches the signed iOS update manifest, and
/// answers the gate + update-available questions from the cached verdict.
final class WarrenAppVersionGate: @unchecked Sendable {
    static let shared = WarrenAppVersionGate()

    /// Same base as the other platforms' manifests
    /// (`mullvad-update::defaults::WARREN_RELEASES_URL`), resolved from the
    /// product anchors rather than written out: the literal here was the
    /// PRODUCTION host, so a beta build asked production whether it was too
    /// old to run. Both names resolve to the same box today, which is what
    /// keeps a wrong binding invisible until production splits off.
    private static var manifestURL: URL {
        URL(string: "\(WarrenProductAnchors.current.apiURL)/updates/desktop/ios.json")!
    }

    /// The store listings promise that the check sends no identifier, no app
    /// version and no system version, so every header URLSession would fill in
    /// from the device is set here to a value all installs share, and the
    /// cookie store and the cache (whose validators can tag one install) stay out.
    private static var manifestRequest: URLRequest {
        var request = URLRequest(url: manifestURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.httpShouldHandleCookies = false
        request.setValue("Warren", forHTTPHeaderField: "User-Agent")
        request.setValue("*", forHTTPHeaderField: "Accept-Language")
        return request
    }
    private static let checkInterval: TimeInterval = Duration.days(1).timeInterval
    private static let snapshotKey = "WarrenVersionGateSnapshot"
    private static let lastCheckKey = "WarrenVersionGateLastCheck"

    private let logger = Logger(label: "WarrenAppVersionGate")
    private let defaults: UserDefaults
    private let currentAppVersion: String
    private let accountRefused: @Sendable () -> Bool
    private let fetch: @Sendable (URLRequest) async throws -> Data

    init(
        defaults: UserDefaults = .standard,
        currentAppVersion: String = Bundle.main.productVersion,
        accountRefused: @escaping @Sendable () -> Bool = { warren_account_update_required() },
        fetch: @escaping @Sendable (URLRequest) async throws -> Data = { try await URLSession.shared.data(for: $0).0 }
    ) {
        self.defaults = defaults
        self.currentAppVersion = currentAppVersion
        self.accountRefused = accountRefused
        self.fetch = fetch
    }

    /// Whether the API refused this build's sign-in with `update_required`:
    /// in this process, or kept in the App Group container by an earlier
    /// launch of this build or by the extension (the Rust flag and one small
    /// file). It stays raised until the app is updated or the API accepts
    /// this build again.
    var accountUpdateRequired: Bool {
        accountRefused()
    }

    /// Synchronous gate decision: the cached verified verdict, or the API's
    /// refusal of this build.
    var isBlocked: Bool {
        accountUpdateRequired
            || warrenUpdateGateShouldBlock(snapshot: loadSnapshot(), currentAppVersion: currentAppVersion)
    }

    /// Newer manifest version for the soft "update available" notice.
    var updateAvailableVersion: String? {
        warrenUpdateAvailableVersion(snapshot: loadSnapshot(), currentAppVersion: currentAppVersion)
    }

    /// Fetches and verifies the manifest when the daily check is due, then
    /// returns the (possibly refreshed) gate decision.
    func refreshIfDue() async -> Bool {
        let due = warrenVersionCheckIsDue(
            lastCheck: defaults.object(forKey: Self.lastCheckKey) as? Date,
            now: Date(),
            interval: Self.checkInterval
        )
        guard due else { return isBlocked }

        do {
            let data = try await fetch(Self.manifestRequest)

            if let verified = WarrenVersionManifestVerifier.verify(
                manifest: data,
                currentVersion: currentAppVersion
            ) {
                storeSnapshot(
                    WarrenVersionGateSnapshot(
                        supported: verified.supported,
                        latestVersion: verified.latestVersion,
                        checkedAppVersion: currentAppVersion
                    )
                )
                defaults.set(Date(), forKey: Self.lastCheckKey)
            } else {
                // The content is untrusted, so it neither blocks nor clears
                // a previous block, but a signature failure on a healthy
                // fetch is suspicious enough to log. Marking the check done
                // avoids hammering a broken (or hostile) endpoint.
                logger.error("Update manifest failed signature verification; ignoring it")
                defaults.set(Date(), forKey: Self.lastCheckKey)
            }
        } catch {
            // Fail open, and leave the last-check timestamp untouched so the
            // next launch retries instead of waiting out the full interval.
            logger.debug("Update manifest fetch failed: \(error.localizedDescription)")
        }

        return isBlocked
    }

    private func loadSnapshot() -> WarrenVersionGateSnapshot? {
        guard let data = defaults.data(forKey: Self.snapshotKey) else { return nil }
        return try? JSONDecoder().decode(WarrenVersionGateSnapshot.self, from: data)
    }

    private func storeSnapshot(_ snapshot: WarrenVersionGateSnapshot) {
        guard let data = try? JSONEncoder().encode(snapshot) else { return }
        defaults.set(data, forKey: Self.snapshotKey)
    }
}

//
//  WarrenPinMaintenanceNotificationProviderTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Network
import PacketTunnelCore
import WarrenREST
import WarrenRustRuntime
import WarrenTypes
import XCTest

@testable import WarrenVPN

/// When the app says the pinned location is under maintenance: the location
/// picker keeps the pin while the session runs elsewhere, so this notice is
/// what says where the traffic leaves.
final class WarrenPinMaintenanceNotificationProviderTests: XCTestCase {
    func testASessionOutsideItsPinnedLocationIsAnnouncedWhileConnected() {
        XCTAssertTrue(
            WarrenPinMaintenanceNotificationProvider.shows(
                outsidePinnedLocation: true,
                tunnelState: .connected(relays(), isPostQuantum: false, isDaita: false)))
    }

    func testASessionOnItsPinnedLocationSaysNothing() {
        XCTAssertFalse(
            WarrenPinMaintenanceNotificationProvider.shows(
                outsidePinnedLocation: false,
                tunnelState: .connected(relays(), isPostQuantum: false, isDaita: false)))
    }

    /// A level left over from a session that went down says nothing about
    /// the next state: the tunnel-status notice owns it.
    func testATunnelThatIsNotConnectedLeavesTheNoticeToTheTunnelStatus() {
        XCTAssertFalse(
            WarrenPinMaintenanceNotificationProvider.shows(
                outsidePinnedLocation: true,
                tunnelState: .disconnected))
    }

    /// The catalog carries the desktop's translations: an entry missing from
    /// it would show the English key, which an English-only check cannot see.
    func testTheNoticeIsTranslatedAsTheDesktopTranslatesIt() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj"))
        let french = try XCTUnwrap(Bundle(path: path))

        XCTAssertEqual(
            french.localizedString(forKey: "SERVER MAINTENANCE", value: nil, table: "Settings"),
            "MAINTENANCE DU SERVEUR"
        )
        let body =
            "The servers of the location you chose are under maintenance. You are connected through another location until they are back."
        XCTAssertNotEqual(french.localizedString(forKey: body, value: nil, table: "Settings"), body)
    }

    private func relays() -> SelectedRelays {
        SelectedRelays(
            entry: nil,
            exit: SelectedRelay(
                endpoint: SelectedEndpoint(
                    socketAddress: .ipv4(IPv4Endpoint(ip: .loopback, port: 1300)),
                    ipv4Gateway: .loopback,
                    ipv6Gateway: .loopback,
                    publicKey: WireGuard.PrivateKey().publicKey.rawValue,
                    obfuscation: .off
                ),
                hostname: "zz-exit-1",
                location: Location(
                    country: "Testland",
                    countryCode: "zz",
                    city: "Testcity",
                    cityCode: "zz1",
                    latitude: 0,
                    longitude: 0
                ),
                isIPOverridden: false,
                features: nil
            ),
            retryAttempt: 0
        )
    }
}

/// Every usable exit withdrawn, outside the pin too: the user is told no
/// server is available, in the words the Android app uses, rather than to
/// change a setting that would not help.
final class NoServerAvailableReasonTests: XCTestCase {
    private let text =
        "No server is available right now. Check your connection, or try again in a few minutes."

    /// The reason is this sentence in whatever language the device runs.
    func testTheReasonSaysNoServerIsAvailable() {
        XCTAssertEqual(
            BlockedStateReason.noServerAvailable.localizedReason,
            Bundle.main.localizedString(forKey: text, value: nil, table: nil)
        )
    }

    /// Every language the app ships says it in its own words: a language
    /// missing the key would show the English sentence.
    func testEveryShippedLanguageSaysNoServerIsAvailableInItsOwnWords() throws {
        let shipped: Set<String> = [
            "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb", "nl", "pl",
            "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-Hans", "zh-Hant",
        ]
        XCTAssertEqual(
            Set(Bundle.main.localizations).subtracting(["en", "Base"]), shipped,
            "the languages the app ships"
        )

        var untranslated: [String] = []
        for language in shipped.sorted() {
            let path = try XCTUnwrap(
                Bundle.main.path(forResource: language, ofType: "lproj"), language)
            let bundle = try XCTUnwrap(Bundle(path: path), language)
            let said = bundle.localizedString(forKey: text, value: nil, table: nil)
            if said == text || said.isEmpty { untranslated.append(language) }
        }

        XCTAssertEqual(untranslated, [])
    }

    func testTheReasonIsTranslatedAsAndroidTranslatesIt() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj"))
        let french = try XCTUnwrap(Bundle(path: path))

        XCTAssertEqual(
            french.localizedString(forKey: text, value: nil, table: nil),
            "Aucun serveur n'est disponible pour le moment. Vérifiez votre connexion ou réessayez dans quelques minutes."
        )
    }
}

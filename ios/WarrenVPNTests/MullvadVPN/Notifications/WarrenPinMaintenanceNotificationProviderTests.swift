//
//  WarrenPinMaintenanceNotificationProviderTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Network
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

    func testTheNoticeSaysWhatTheDesktopSays() {
        XCTAssertEqual(WarrenPinMaintenanceNotificationProvider.title, "SERVER MAINTENANCE")
        XCTAssertFalse(WarrenPinMaintenanceNotificationProvider.body.isEmpty)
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

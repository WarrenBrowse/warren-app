//
//  DeviceBannerRoutingTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import PacketTunnelCore
import XCTest

@testable import WarrenVPN

/// The blocked-state banners that open the account's devices (warren-core doc
/// 115 section 7.1): the device limit and a session no token admits.
final class DeviceBannerRoutingTests: XCTestCase {
    func testTheDeviceLimitAndNoSessionTokenBannersOfferManageDevices() {
        XCTAssertEqual(TunnelStatusNotificationProvider.action(for: .tooManyDevices), .manageDevices)
        XCTAssertEqual(TunnelStatusNotificationProvider.action(for: .noSessionToken), .manageDevices)
    }

    func testOtherBlockedStatesKeepTheirOwnActionOrNone() {
        XCTAssertEqual(TunnelStatusNotificationProvider.action(for: .noRelaysSatisfyingPortConstraints), .showVPNSettings)
        XCTAssertNil(TunnelStatusNotificationProvider.action(for: .accountBanned))
        XCTAssertNil(TunnelStatusNotificationProvider.action(for: .invalidAccount))
    }

    func testManageDevicesOpensTheDeviceList() {
        XCTAssertEqual(
            ApplicationCoordinator.route(forTunnelStatusAction: TunnelStatusNotificationProvider.ActionIdentifier.manageDevices.rawValue),
            .devices
        )
        XCTAssertEqual(
            ApplicationCoordinator.route(forTunnelStatusAction: TunnelStatusNotificationProvider.ActionIdentifier.showVPNSettings.rawValue),
            .settings(.vpnSettings)
        )
    }

    /// The tap target has to be visible: the banner names it in its body.
    func testTheBannerBodyNamesManageDevices() {
        let body = TunnelStatusNotificationProvider.bodyText(for: .noSessionToken)

        XCTAssertEqual(
            body,
            "This device has no session credentials right now. Another device of your account may be holding them.\n**Manage devices**"
        )
        XCTAssertFalse(TunnelStatusNotificationProvider.bodyText(for: .accountBanned).contains("Manage devices"))
    }

    /// Two exits refused this device's time: the fix is in the system
    /// settings, so the banner names the clock and opens nothing.
    func testTheClockSkewBannerNamesTheDeviceClock() {
        XCTAssertNil(TunnelStatusNotificationProvider.action(for: .clockSkew))
        XCTAssertEqual(
            TunnelStatusNotificationProvider.bodyText(for: .clockSkew),
            "This device’s clock is off: set it right to connect."
        )
    }

    /// An exit below the seal floor with no other exit to go to: the banner
    /// says this exit must be updated, and opens nothing.
    func testTheExitBelowFloorBannerSaysTheExitMustBeUpdated() {
        XCTAssertNil(TunnelStatusNotificationProvider.action(for: .exitBelowFloor))
        XCTAssertEqual(
            TunnelStatusNotificationProvider.bodyText(for: .exitBelowFloor),
            "This server must be updated before you can connect to it: it does not offer quantum-resistant encryption."
        )
    }

    /// A revocation the account did not sign: the banner says the wallet was
    /// kept, and opens nothing.
    func testAnUnconfirmedRevocationSaysNothingWasErased() {
        XCTAssertNil(TunnelStatusNotificationProvider.action(for: .deviceRevocationUnconfirmed))
        XCTAssertEqual(
            TunnelStatusNotificationProvider.bodyText(for: .deviceRevocationUnconfirmed),
            "The server says this device was disconnected from your account, but your account did not confirm it. Nothing was erased from this device."
        )
    }

    func testTheRevokedScreenSaysAnotherDeviceOfTheAccountDisconnectedIt() {
        XCTAssertEqual(
            RevokedDeviceView.bodyText,
            "This device was disconnected from another device of your account. Sign in with your recovery phrase to use it again."
        )
    }
}

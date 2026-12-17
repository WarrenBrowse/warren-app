//
//  NewAppVersionSystemNotificationHandlerTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenMockData
@testable import WarrenREST
@testable import WarrenSettings

/// The packet tunnel keeps the settings it started with for as long as it
/// runs, which can be days, and the update notice only matters while "Force
/// all apps" is on: updating then cuts the device off. So the notice follows
/// the setting as it is when the update is found.
final class NewAppVersionSystemNotificationHandlerTests: XCTestCase {
    func testAnUpdateFoundAfterForceAllAppsWasToggledFollowsTheSettingAsItIsThen() {
        let listener = TunnelSettingsListener()
        let appVersionService = AppVersionService(
            urlSession: URLSessionStub(response: (Data(), URLResponse())),
            appPreferences: AppPreferences(),
            mainAppBundleIdentifier: "com.warrenbrowse.vpn.tests"
        )
        var notices = 0
        let handler = NewAppVersionSystemNotificationHandler(
            appVersionService: appVersionService,
            settingsUpdater: SettingsUpdater(listener: listener),
            tunnelSettings: LatestTunnelSettings(),
            notify: { notices += 1 }
        )
        var forceAllApps = LatestTunnelSettings()
        forceAllApps.includeAllNetworks.includeAllNetworksState = .on

        listener.onNewSettings?(forceAllApps)
        appVersionService.onNewAppVersion?()
        XCTAssertEqual(notices, 1, "turned on after the tunnel started")

        listener.onNewSettings?(LatestTunnelSettings())
        appVersionService.onNewAppVersion?()
        XCTAssertEqual(notices, 1, "turned off again")

        withExtendedLifetime(handler) {}
    }
}

//
//  SceneryScreenshotQA.swift
//  WarrenVPNUITests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  On-demand visual QA driver for the Bula connect screen: provisions a
//  local wallet (no backend), walks the tunnel state machine (the simulator
//  fakes the tunnel) and writes full-screen captures to the directory given
//  in WARREN_QA_SHOT_DIR, for a human or an agent to inspect. Run with:
//
//    xcodebuild test -scheme WarrenVPNUITests \
//      -only-testing:WarrenVPNUITests/SceneryScreenshotQA \
//      TEST_RUNNER_WARREN_QA_SHOT_DIR=/tmp/warren-shots
//
//  and TEST_RUNNER_WARREN_QA_LANGUAGE, _LOCALE and _TEXT_SIZE to sweep it in
//  another language or at another text size.
//
//  Without that variable the test skips, so plan-wide runs are unaffected.
//

import Foundation
import UIKit
import XCTest

class ScreenshotSweepTestCase: WalletFlowUITestCase {
    var shotDir: String!

    func snap(_ name: String) {
        let data = XCUIScreen.main.screenshot().pngRepresentation
        let url = URL(fileURLWithPath: shotDir).appendingPathComponent("\(name).png")
        XCTAssertNoThrow(try data.write(to: url), "Failed writing \(url.path)")
    }

    /// Sleeps without blocking the run loop, so in-flight UI animations
    /// (crossfade, blur, zoom) actually progress while we wait.
    func pause(_ seconds: TimeInterval) {
        let expectation = XCTestExpectation(description: "pause")
        DispatchQueue.global().asyncAfter(deadline: .now() + seconds) { expectation.fulfill() }
        _ = XCTWaiter.wait(for: [expectation], timeout: seconds + 2)
    }
}

final class SceneryScreenshotQA: ScreenshotSweepTestCase {
    func testSceneryPhaseSweep() throws {
        guard let dir = ProcessInfo.processInfo.environment["WARREN_QA_SHOT_DIR"] else {
            throw XCTSkip("WARREN_QA_SHOT_DIR not set; this sweep is on-demand visual QA only")
        }
        shotDir = dir
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)

        XCTAssertTrue(
            landsOnWalletLoginChooser(),
            "Expected the wallet login chooser (onboarding-complete is pre-seeded and no wallet exists)"
        )
        snap("00-wallet-chooser")

        WalletLoginPage(app)
            .tapCreateWalletButton()
        WalletMnemonicDisplayPage(app)
            .tapConfirmWrittenDownButton()

        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .default) {
            NotificationPromptPage(app).tapSkipButton()
        }

        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.connectButton].existsAfterWait(timeout: .long),
            "Expected the connect screen after wallet provisioning"
        )
        // Let the scenery crossfade and the header settle before capturing.
        pause(2.0)
        snap("01-disconnected")

        TunnelControlPage(app).tapConnectButton()
        pause(0.7)
        snap("02-connecting-early")
        pause(2.5)
        snap("03-connecting-blur")

        XCTAssertTrue(
            app.staticTexts[AccessibilityIdentifier.connectionStatusConnectedLabel]
                .existsAfterWait(timeout: .veryLong),
            "Tunnel (simulated) should reach the connected state"
        )
        pause(2.0)
        snap("04-connected")

        TunnelControlPage(app).tapRelayStatusExpandCollapseButton()
        pause(1.2)
        snap("05-connected-expanded")
        TunnelControlPage(app).tapRelayStatusExpandCollapseButton()
        pause(0.8)

        TunnelControlPage(app).tapDisconnectButton()
        pause(0.8)
        snap("06-disconnecting")
        pause(1.7)
        snap("07-disconnected-again")
    }
}

/// The App Store screenshots of the build under test, on demand: on a new
/// wallet, the location picker, the connected home (the simulator fakes the
/// tunnel), the home once disconnected, the settings and the account, written
/// at the device's native resolution to the directory given in
/// WARREN_STORE_SHOT_DIR. Run
/// the Release configuration, the one the store receives:
///
///    xcodebuild test -scheme WarrenVPNUITests -configuration Release \
///      -only-testing:WarrenVPNUITests/StoreScreenshots \
///      TEST_RUNNER_WARREN_STORE_SHOT_DIR=/tmp/store-shots
///
/// TEST_RUNNER_WARREN_STORE_VOUCHER_FILE names a file holding a voucher to
/// redeem first, so the shots show an account with time. The code is pasted,
/// never typed: a typed string lands in the test's activity log.
/// TEST_RUNNER_WARREN_STORE_COUNTRY names the location to connect to, by its
/// name in the picker; without it the shot shows the default location.
final class StoreScreenshots: ScreenshotSweepTestCase {
    func testStoreScreenshots() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let dir = environment["WARREN_STORE_SHOT_DIR"] else {
            throw XCTSkip("WARREN_STORE_SHOT_DIR not set; the store screenshots are taken on demand only")
        }
        shotDir = dir
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        useFullScreenAppsOnIPad()

        XCTAssertTrue(landsOnWalletLoginChooser(), "the login chooser is not the first screen")
        WalletLoginPage(app).tapCreateWalletButton()
        WalletMnemonicDisplayPage(app).tapConfirmWrittenDownButton()
        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .default) {
            NotificationPromptPage(app).tapSkipButton()
        }

        if let path = environment["WARREN_STORE_VOUCHER_FILE"] {
            try redeemVoucher(fromFile: path)
        }

        TunnelControlPage(app).tapSelectLocationButton()
        SelectLocationPage(app)
        pause(2.0)
        snap("02-locations")
        if let country = environment["WARREN_STORE_COUNTRY"], !country.isEmpty {
            // Picking a location connects to it.
            SelectLocationPage(app).tapLocationCell(withName: country)
        } else {
            SelectLocationPage(app).tapDoneButton()
            TunnelControlPage(app).tapConnectButton()
        }
        TunnelControlPage(app).waitForConnectedLabel()
        pause(2.5)
        snap("03-connected")

        // The home is shot after the connection, so it names the location
        // the connected shot shows.
        TunnelControlPage(app).tapDisconnectButton()
        XCTAssertTrue(
            app.staticTexts[AccessibilityIdentifier.connectionStatusNotConnectedLabel]
                .existsAfterWait(timeout: .long),
            "the tunnel did not come down"
        )
        pause(2.5)
        snap("01-home")

        HeaderBar(app).settingsButton.tapWhenHittable(
            timeout: .long, description: "the settings button cannot be reached on the main screen")
        SettingsPage(app)
        pause(1.5)
        snap("04-settings")
        SettingsPage(app).tapDoneButton()

        HeaderBar(app).accountButton.tapWhenHittable(
            timeout: .long, description: "the account button cannot be reached on the main screen")
        AccountPage(app)
        pause(1.5)
        snap("05-account")
    }

    /// A new iPad simulator runs windowed apps, which put the app's name in
    /// the status bar and a resize handle in the window's corner. The store
    /// shows the app full screen, so the system setting is switched first
    /// (the labels are the English ones) and the app launched again.
    private func useFullScreenAppsOnIPad() {
        guard UIDevice.current.userInterfaceIdiom == .pad else { return }
        let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
        settings.launch()
        let section = settings.staticTexts["Multitasking & Gestures"]
        for _ in 0..<6 where !section.isHittable {
            settings.swipeUp()
        }
        section.tapWhenHittable(timeout: .long, description: "Settings has no Multitasking & Gestures")
        settings.staticTexts["Full Screen Apps"].firstMatch.tapWhenHittable(
            timeout: .long, description: "Multitasking & Gestures offers no Full Screen Apps")
        pause(1.0)
        settings.terminate()
        app.launch()
        agreeToTermsOfServiceIfShown()
    }

    /// Redeems from the access screen a new wallet lands on, or from the
    /// account screen when the home shows first.
    private func redeemVoucher(fromFile path: String) throws {
        let code = try String(contentsOfFile: path, encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let fromAccount = !app.otherElements[.outOfTimeView].existsAfterWait(timeout: .long)
        if fromAccount {
            HeaderBar(app).accountButton.tapWhenHittable(
                timeout: .long, description: "the account button cannot be reached on the main screen")
            AccountPage(app)
        }
        app.buttons[AccessibilityIdentifier.redeemVoucherButton.asString].tapWhenHittable(
            timeout: .long, description: "no Redeem voucher button")
        let field = app.textFields.firstMatch
        XCTAssertTrue(field.existsAfterWait(timeout: .long), "the voucher field is missing")
        field.paste(code, in: app)
        app.buttons[NSLocalizedString("Redeem", comment: "")].tapWhenHittable(
            timeout: .long, description: "the Redeem button cannot be reached")
        let confirmation = app.buttons[NSLocalizedString("Got it!", comment: "")]
        let gate = app.otherElements[.outOfTimeView]
        let deadline = Date().addingTimeInterval(60)
        while !confirmation.exists, fromAccount || gate.exists, Date() < deadline {
            pause(0.5)
        }
        if !confirmation.exists, !fromAccount {
            XCTAssertFalse(gate.exists, "the voucher was not redeemed")
            // The credit lifts the out-of-time gate, and the coordinator that owns the voucher sheet
            // goes with it: the sheet stays on its form, without a confirmation.
            try closeOrphanedVoucherSheet()
            return
        }
        confirmation.tapWhenHittable(timeout: .long, description: "the voucher was not redeemed")
        if fromAccount {
            app.navigationBars.buttons[NSLocalizedString("Done", comment: "")].tapWhenHittable(
                timeout: .long, description: "the account screen cannot be closed")
        }
    }

    /// Cancel first, as a user would; a relaunch when Cancel no longer answers.
    private func closeOrphanedVoucherSheet() throws {
        app.buttons[NSLocalizedString("Cancel", comment: "")].tapWhenHittable(
            timeout: .long, description: "the voucher sheet has no Cancel button")
        pause(2.0)
        guard app.textFields.firstMatch.exists else {
            print("StoreScreenshots: Cancel closed the voucher sheet left open by the credit")
            return
        }
        print("StoreScreenshots: the voucher sheet left open by the credit ignores Cancel, relaunching")
        try app.relaunch()
    }
}

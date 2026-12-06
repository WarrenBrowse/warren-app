//
//  WalletFlowTests.swift
//  WarrenVPNUITests
//
//  Created by Warren on 2026-06-14.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Client-side wallet (BIP39) identity flow: create, restore, logout.
//  Unlike the deleted Mullvad account-number UI tests, this flow needs
//  NO partner API and NO temporary backend account: provisioning a
//  wallet is local (Rust BIP39 generation + iOS Keychain), so these
//  tests are deterministic.
//
//  Reachability precondition: the app routes to the wallet login chooser
//  (`WarrenWalletLoginCoordinator`) when TOS is agreed AND no wallet
//  exists in the Keychain (see `nextWarrenRoutes`; login now precedes
//  the onboarding wizard, desktop parity). `AppResetManager.resetKeychain()`
//  wipes the wallet Keychain when the `.settings` reset key is set, so a
//  `.forceLoggedOut` + reset-all launch guarantees the no-wallet half.
//  Onboarding-complete is pre-seeded via `appPreferencesSeed` so that
//  AFTER the wallet is provisioned these tests land directly on `.main`
//  instead of walking the wizard (covered by `OnboardingWizardTests`).
//  TOS is auto-agreed by the base `setUp`.
//

import Foundation
import XCTest

/// Base case that drives the app to the wallet login chooser: force
/// logged-out, reset everything (which also wipes the wallet Keychain), and
/// pre-seed onboarding-complete so the route evaluator picks `.login`.
class WalletFlowUITestCase: BaseUITestCase {
    override class var authenticationState: LaunchArguments.AuthenticationState {
        .forceLoggedOut
    }

    /// Reset the settings store (which also wipes the wallet Keychain via
    /// `AppResetManager`) so no wallet survives between runs.
    override class var settingsResetPolicy: UITestSettingsResetPolicy {
        .all
    }

    /// Reset every app preference, then pre-seed onboarding-complete below.
    override class var appPreferencesPolicy: UITestAppPreferencesPolicy {
        .all
    }

    /// Pre-seed onboarding-complete so the app routes to the wallet login
    /// chooser instead of replaying the onboarding wizard (a reset-only
    /// policy cannot SET this flag, only clear it).
    override class var appPreferencesSeed: Set<UITestAppPreferencesKey> {
        [.hasCompletedWarrenOnboarding]
    }

    /// A known-valid 12-word BIP39 test vector (the canonical all-"abandon"
    /// vector with the correct checksum word "about"). Used by the restore
    /// test so no real seed is ever committed.
    static let knownTestMnemonic =
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"

    /// The 24-word twin of `knownTestMnemonic`, the length a new wallet is
    /// drawn on: the all-"abandon" vector of 256 bits, whose checksum word
    /// is "art".
    static let knownTestMnemonic24 =
        Array(repeating: "abandon", count: 23).joined(separator: " ") + " art"

    /// Returns true if the wallet login chooser is currently shown. With the
    /// onboarding-complete pre-seed in place this is the expected landing
    /// screen, so callers assert on it rather than skip. Detected by the
    /// create-wallet button (the chooser's stable, queryable anchor).
    func landsOnWalletLoginChooser() -> Bool {
        app.buttons[AccessibilityIdentifier.walletCreateButton].existsAfterWait(timeout: .extremelyLong)
    }
}

final class WalletFlowTests: WalletFlowUITestCase {
    /// Create wallet: chooser -> generate -> the phrase shown -> confirm
    /// "I have written them down" -> wallet provisioned (leaves the
    /// chooser).
    func testCreateWalletShowsMnemonicAndConfirms() throws {
        XCTAssertTrue(
            landsOnWalletLoginChooser(),
            "Expected the wallet login chooser (onboarding-complete is pre-seeded and no wallet exists)"
        )

        WalletLoginPage(app)
            .tapCreateWalletButton()

        // The generated phrase is displayed directly with a backup gate.
        let display = WalletMnemonicDisplayPage(app)
        let words = display.displayedWordCount()
        XCTAssertTrue(
            [12, 24].contains(words),
            "The backup grid shows \(words) words, a length no BIP39 reader here accepts"
        )
        snap("create-\(words)-grid")
        display.tapConfirmWrittenDownButton()

        // The wallet is provisioned once the app has left the login flow for
        // its main screen, as in the restore tests.
        TunnelControlPage(app)
        snap("create-\(words)-main")
    }

    /// Restore wallet: chooser -> "I already have a recovery phrase" ->
    /// type a known 12-word phrase -> Restore -> wallet provisioned.
    func testRestoreWalletWithKnownPhrase() throws {
        restoreWallet(from: Self.knownTestMnemonic, words: 12)
    }

    /// The same way in with 24 words, the length a new wallet is drawn on:
    /// a wallet created on 12 words and one created on 24 enter by one field.
    func testRestoreWalletWithATwentyFourWordPhrase() throws {
        restoreWallet(from: Self.knownTestMnemonic24, words: 24)
    }

    /// Optional visual QA: when `WARREN_QA_SHOT_DIR` is set (pass as
    /// `TEST_RUNNER_WARREN_QA_SHOT_DIR` to xcodebuild), write a PNG of
    /// the current screen there. No-op in normal test runs.
    private func snap(_ name: String) {
        guard let dir = ProcessInfo.processInfo.environment["WARREN_QA_SHOT_DIR"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func restoreWallet(from phrase: String, words: Int) {
        XCTAssertTrue(
            landsOnWalletLoginChooser(),
            "Expected the wallet login chooser (onboarding-complete is pre-seeded and no wallet exists)"
        )

        WalletLoginPage(app)
            .tapRestoreWalletButton()

        let input = WalletMnemonicInputPage(app)
            .enterFullPhrase(phrase)
        let counter = app.staticTexts["walletMnemonicWordCount"]
        XCTAssertTrue(counter.existsAfterWait(), "The word counter is missing under the phrase field")
        XCTAssertTrue(
            counter.label.hasSuffix("\(words) / \(words)"),
            "The counter reads \(counter.label) under a \(words)-word phrase"
        )
        snap("restore-\(words)-typed")
        input.tapRestoreWalletButton()

        // The wallet is provisioned once the app has left the login flow for
        // its main screen. The chooser being gone proves nothing: the import
        // screen covers it from the first tap.
        TunnelControlPage(app)
        snap("restore-\(words)-main")
    }

    /// The chooser exposes both entry points.
    func testLoginChooserExposesCreateAndRestore() throws {
        XCTAssertTrue(
            landsOnWalletLoginChooser(),
            "Expected the wallet login chooser (onboarding-complete is pre-seeded and no wallet exists)"
        )

        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.walletCreateButton].existsAfterWait(),
            "Create-wallet button missing from the login chooser"
        )
        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.walletRestoreButton].existsAfterWait(),
            "Restore-wallet button missing from the login chooser"
        )
    }
}

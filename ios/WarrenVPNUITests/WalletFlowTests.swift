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
import WarrenRustRuntime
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

    /// A misspelled word is named by its position as soon as the next word
    /// starts, and Restore stays off until it is corrected.
    func testAMisspelledWordIsNamedByItsPositionAndHoldsRestore() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "Expected the wallet login chooser")
        WalletLoginPage(app).tapRestoreWalletButton()

        let misspelled = Array(repeating: "abandon", count: 11).joined(separator: " ") + " abuot "
        let input = WalletMnemonicInputPage(app).enterFullPhrase(misspelled)
        let message = app.staticTexts["walletMnemonicUnknownWord"]
        XCTAssertTrue(message.existsAfterWait(), "no message names the misspelled word")
        // In view: on screen and above the Restore bar, which the keyboard
        // pushes up. (A static text reports no reliable `isHittable`.)
        let restore = app.buttons[AccessibilityIdentifier.walletMnemonicRestoreSubmitButton]
        let inView = XCTNSPredicateExpectation(
            predicate: NSPredicate { _, _ in
                message.frame.minY >= 0 && message.frame.maxY <= restore.frame.minY
            }, object: nil)
        let seen = XCTWaiter().wait(for: [inView], timeout: 3) == .completed
        keepScreenshot("the misspelled word named")
        XCTAssertTrue(seen, "the message is out of view: \(message.frame), Restore at \(restore.frame)")
        XCTAssertTrue(message.label.contains("12"), "the message reads \(message.label)")
        XCTAssertFalse(message.label.contains("abuot"), "the message shows the word back")
        XCTAssertFalse(input.isRestoreEnabled, "Restore is offered for a phrase with a misspelled word")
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

/// The primary action of a phrase screen sits in a bar pinned under its
/// content, so it is in reach without scrolling on the smallest iPhone at the
/// largest text size, in a language of long words, and above the keyboard
/// while the phrase is typed. Run on the smallest simulator the app supports.
final class WalletPhraseReachTests: WalletFlowUITestCase {
    override class var extraLaunchArguments: [String] {
        [
            "-AppleLanguages", "(de)", "-AppleLocale", "de_DE",
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
        ]
    }

    func testTheBackupButtonsAreInReachWithoutScrolling() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "Expected the wallet login chooser")
        WalletLoginPage(app).tapCreateWalletButton()

        let confirm = app.buttons[AccessibilityIdentifier.walletMnemonicConfirmButton]
        XCTAssertTrue(confirm.existsAfterWait(timeout: .long))
        assertInReach(confirm, "the confirm button of the backup grid")

        let toggle = app.buttons[AccessibilityIdentifier.walletBackupAcknowledgeToggle]
        toggle.tap()
        confirm.tap()

        let check = app.buttons[AccessibilityIdentifier.walletBackupCheckContinueButton]
        XCTAssertTrue(check.existsAfterWait())
        assertInReach(check, "the continue button of the backup check")

        let field = app.textFields.matching(
            identifier: AccessibilityIdentifier.walletBackupCheckWordField.asString
        ).firstMatch
        field.tap()
        field.typeText("abandon")
        assertAboveTheKeyboard(check, "the continue button of the backup check")
    }

    func testTheRestoreButtonStaysAboveTheKeyboard() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "Expected the wallet login chooser")
        WalletLoginPage(app).tapRestoreWalletButton()

        let restore = app.buttons[AccessibilityIdentifier.walletMnemonicRestoreSubmitButton]
        XCTAssertTrue(restore.existsAfterWait())
        assertInReach(restore, "the restore button")

        WalletMnemonicInputPage(app).enterFullPhrase(Self.knownTestMnemonic24)
        assertAboveTheKeyboard(restore, "the restore button")
    }

    /// On screen as the screen opens, with no scroll: inside the window and
    /// tappable where it is.
    private func assertInReach(
        _ button: XCUIElement, _ name: String, file: StaticString = #filePath, line: UInt = #line
    ) {
        keepScreenshot(name)
        let window = app.windows.firstMatch.frame
        XCTAssertTrue(button.isHittable, "\(name) is out of reach", file: file, line: line)
        XCTAssertTrue(
            window.contains(button.frame), "\(name) lies outside the window: \(button.frame)", file: file, line: line)
    }

    private func assertAboveTheKeyboard(
        _ button: XCUIElement, _ name: String, file: StaticString = #filePath, line: UInt = #line
    ) {
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.existsAfterWait(), "no on-screen keyboard to measure against", file: file, line: line)
        keepScreenshot("\(name) with the keyboard up")
        XCTAssertTrue(button.isHittable, "\(name) is out of reach with the keyboard up", file: file, line: line)
        XCTAssertLessThanOrEqual(
            button.frame.maxY, keyboard.frame.minY + 0.5,
            "\(name) is under the keyboard: \(button.frame) against \(keyboard.frame)", file: file, line: line)
    }
}

/// Where a phrase that has no time on the backend lands once imported on a
/// fresh install: onboarding done, on the out-of-time screen that offers a
/// subscription. Each run imports a phrase drawn for it, so the account is
/// unknown to the backend whatever anyone did with an earlier one: the public
/// BIP-39 test phrases were granted beta time by someone, and the test that
/// imported them stopped saying anything about the app. Opt-in,
/// `TEST_RUNNER_WARREN_FRESH_PHRASE_IMPORT=1`: it asks the backend the build
/// talks to.
final class WalletFreshPhraseImportTests: BaseUITestCase {
    override class var authenticationState: LaunchArguments.AuthenticationState { .forceLoggedOut }
    override class var settingsResetPolicy: UITestSettingsResetPolicy { .all }
    override class var appPreferencesPolicy: UITestAppPreferencesPolicy { .all }
    override class var assumeSubscribed: Bool { false }

    override func setUp() async throws {
        guard ProcessInfo.processInfo.environment["WARREN_FRESH_PHRASE_IMPORT"] != nil else {
            throw XCTSkip("set TEST_RUNNER_WARREN_FRESH_PHRASE_IMPORT=1 to import a fresh phrase")
        }
        try await super.setUp()
    }

    func testAFreshTwelveWordPhraseLandsOnTheOutOfTimeScreen() throws {
        importLandsOnOutOfTime(try FreshPhrase.twelveWords(), words: 12)
    }

    func testAFreshTwentyFourWordPhraseLandsOnTheOutOfTimeScreen() throws {
        importLandsOnOutOfTime(try FreshPhrase.twentyFourWords(), words: 24)
    }

    /// No screenshot is taken while the phrase is on screen.
    private func importLandsOnOutOfTime(_ phrase: String, words: Int) {
        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.walletCreateButton].existsAfterWait(timeout: .extremelyLong),
            "a fresh install does not open on the wallet chooser")
        snap("d13-\(words)-1-chooser")
        WalletLoginPage(app).tapRestoreWalletButton()
        let input = WalletMnemonicInputPage(app).pasteFullPhrase(phrase)
        let counter = app.staticTexts["walletMnemonicWordCount"]
        XCTAssertTrue(
            counter.label.hasSuffix("\(words) / \(words)"),
            "the pasted \(words)-word phrase reads \(counter.label) under the field")
        input.tapRestoreWalletButton()

        let outOfTime = app.otherElements[.outOfTimeView]
        let landed = outOfTime.existsAfterWait(timeout: .extremelyLong)
        // The notification prompt a fresh install shows once, over whatever
        // screen it lands on.
        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .default) {
            snap("d13-\(words)-3-notification-prompt")
            NotificationPromptPage(app).tapSkipButton()
        }
        snap("d13-\(words)-4-landed")
        XCTAssertTrue(
            landed, "the import of a \(words)-word phrase with no time did not land on the out-of-time screen")
        XCTAssertFalse(
            app.buttons[AccessibilityIdentifier.onboardingWalletContinueButton].exists,
            "the import replays the onboarding wizard")
    }

    private func snap(_ name: String) {
        guard let dir = ProcessInfo.processInfo.environment["WARREN_QA_SHOT_DIR"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }
}

/// The account screen's public key card, scrolled into view: at the largest
/// text sizes its name wraps and the shortened address wraps beside the copy
/// button instead of running under it (`AccountContentViewTests` measures the
/// layout). The wallet is the public all-"abandon" test vector. The language
/// and the text size come from `TEST_RUNNER_WARREN_QA_LANGUAGE`, `_LOCALE` and
/// `_TEXT_SIZE`, and the screen is kept as `TEST_RUNNER_WARREN_QA_SHOT_NAME` in
/// `TEST_RUNNER_WARREN_QA_SHOT_DIR`.
final class AccountPublicKeyCardTests: WalletFlowUITestCase {
    override class var extraLaunchArguments: [String] {
        let environment = ProcessInfo.processInfo.environment
        var arguments: [String] = []
        if let language = environment["WARREN_QA_LANGUAGE"] {
            arguments += ["-AppleLanguages", "(\(language))"]
        }
        if let locale = environment["WARREN_QA_LOCALE"] {
            arguments += ["-AppleLocale", locale]
        }
        if let size = environment["WARREN_QA_TEXT_SIZE"] {
            arguments += ["-UIPreferredContentSizeCategoryName", size]
        }
        return arguments
    }

    func testThePublicKeyCardStaysOnScreenAtTheChosenTextSize() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "the login chooser is not the first screen")
        WalletLoginPage(app).tapRestoreWalletButton()
        WalletMnemonicInputPage(app)
            .enterFullPhrase(Self.knownTestMnemonic)
            .tapRestoreWalletButton()
        TunnelControlPage(app)
        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .short) {
            NotificationPromptPage(app).tapSkipButton()
        }
        HeaderBar(app).accountButton.tapWhenHittable(
            timeout: .long, description: "the account button cannot be reached on the main screen")
        AccountPage(app)

        let card = app.descendants(matching: .any)[AccessibilityIdentifier.accountPagePublicKeyRow.asString]
        XCTAssertTrue(card.existsAfterWait(), "the public key card is missing")
        // Dragged by the distance between the card's centre and the screen's,
        // held at the end so no momentum carries it past.
        let window = app.windows.firstMatch
        let screen = window.frame
        for _ in 0..<8 where !screen.contains(card.frame) {
            let offset = card.frame.midY - screen.midY
            let step = max(-screen.height * 0.4, min(screen.height * 0.4, offset))
            let start = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            let end = start.withOffset(CGVector(dx: 0, dy: -step))
            start.press(forDuration: 0.1, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.5)
        }
        keepScreen()
        XCTAssertTrue(screen.contains(card.frame), "the public key card does not fit the screen")
    }

    private func keepScreen() {
        keepScreenshot("public key card")
        let environment = ProcessInfo.processInfo.environment
        guard let dir = environment["WARREN_QA_SHOT_DIR"], let name = environment["WARREN_QA_SHOT_NAME"] else {
            return
        }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }
}

/// The beta build's out-of-time screen, against the beta backend: a phrase the
/// server has never seen lands on it, and it offers the beta refresh and no
/// purchase or voucher button, as on desktop and Android (the body is
/// `OutOfTimeBetaCopyTests`' business). The language and the text size come from
/// `TEST_RUNNER_WARREN_QA_LANGUAGE`, `_LOCALE` and `_TEXT_SIZE`, and the screen
/// is kept as `TEST_RUNNER_WARREN_QA_SHOT_NAME` in `TEST_RUNNER_WARREN_QA_SHOT_DIR`.
/// Opt-in, `TEST_RUNNER_WARREN_FRESH_PHRASE_IMPORT=1`: it asks the backend the
/// build talks to.
final class OutOfTimeBetaScreenTests: BaseUITestCase {
    override class var authenticationState: LaunchArguments.AuthenticationState { .forceLoggedOut }
    override class var settingsResetPolicy: UITestSettingsResetPolicy { .all }
    override class var appPreferencesPolicy: UITestAppPreferencesPolicy { .all }
    override class var assumeSubscribed: Bool { false }

    override class var extraLaunchArguments: [String] {
        let environment = ProcessInfo.processInfo.environment
        var arguments: [String] = []
        if let language = environment["WARREN_QA_LANGUAGE"] {
            arguments += ["-AppleLanguages", "(\(language))"]
        }
        if let locale = environment["WARREN_QA_LOCALE"] {
            arguments += ["-AppleLocale", locale]
        }
        if let size = environment["WARREN_QA_TEXT_SIZE"] {
            arguments += ["-UIPreferredContentSizeCategoryName", size]
        }
        return arguments
    }

    override func setUp() async throws {
        guard ProcessInfo.processInfo.environment["WARREN_FRESH_PHRASE_IMPORT"] != nil else {
            throw XCTSkip("set TEST_RUNNER_WARREN_FRESH_PHRASE_IMPORT=1 to import a fresh phrase")
        }
        try await super.setUp()
    }

    func testAnUnknownPhraseLandsOnTheBetaRefreshWithoutAPurchasePath() throws {
        try XCTSkipUnless(isBetaBuild, "Only a beta build offers the beta refresh")
        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.walletCreateButton].existsAfterWait(timeout: .extremelyLong),
            "a fresh install does not open on the wallet chooser")
        WalletLoginPage(app).tapRestoreWalletButton()
        WalletMnemonicInputPage(app).pasteFullPhrase(try FreshPhrase.twelveWords()).tapRestoreWalletButton()

        let outOfTime = app.otherElements[.outOfTimeView]
        let landed = outOfTime.existsAfterWait(timeout: .extremelyLong)
        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .default) {
            NotificationPromptPage(app).tapSkipButton()
        }
        XCTAssertTrue(landed, "a phrase with no time did not land on the out-of-time screen")

        let refresh = app.buttons[AccessibilityIdentifier.betaRefreshAccessButton]
        let offersRefresh = refresh.existsAfterWait(timeout: .long)
        keepScreen()
        XCTAssertTrue(offersRefresh, "the beta out-of-time screen offers no beta refresh")
        for purchasePath in [
            AccessibilityIdentifier.purchaseButton, .webCheckoutButton, .redeemVoucherButton,
        ] {
            XCTAssertFalse(
                app.buttons[purchasePath].exists, "the beta out-of-time screen still offers \(purchasePath)")
        }
        // At the largest text sizes the refresh sits below the fold: a user
        // scrolls to it, and so does the test.
        var swipes = 0
        while !refresh.isHittable, swipes < 4 {
            outOfTime.swipeUp()
            swipes += 1
        }
        if swipes > 0 {
            keepScreen(suffix: "-scrolled")
        }
        XCTAssertTrue(refresh.isHittable, "the beta refresh cannot be reached at this text size")
    }

    private func keepScreen(suffix: String = "") {
        let environment = ProcessInfo.processInfo.environment
        guard let dir = environment["WARREN_QA_SHOT_DIR"], let name = environment["WARREN_QA_SHOT_NAME"] else {
            return
        }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name)\(suffix).png"))
    }
}

/// A wallet created on the login screen of a beta build, onboarding already
/// done, so no wizard step grants the beta access: the grant runs in the
/// background, and the first subscription read can find no subscription
/// before it answers. The out-of-time screen must never show on the way to
/// the main screen. Opt-in, `TEST_RUNNER_WARREN_BETA_CREATE_GRANT=1`: it
/// creates an account on the backend the build talks to. No screenshot is
/// taken while the phrase is on screen.
final class WalletBetaCreateGrantTests: WalletFlowUITestCase {
    override class var assumeSubscribed: Bool { false }

    override func setUp() async throws {
        guard ProcessInfo.processInfo.environment["WARREN_BETA_CREATE_GRANT"] != nil else {
            throw XCTSkip("set TEST_RUNNER_WARREN_BETA_CREATE_GRANT=1 to create a wallet on the backend")
        }
        try await super.setUp()
    }

    func testAWalletCreatedOutsideTheWizardNeverShowsTheOutOfTimeScreen() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "the login chooser is not the first screen")
        snap("create-0-chooser")
        WalletLoginPage(app).tapCreateWalletButton()
        WalletMnemonicDisplayPage(app).tapConfirmWrittenDownButton()
        // The phrase leaves the screen before the first screenshot.
        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.walletMnemonicConfirmButton].waitForNonExistence(timeout: 10),
            "the phrase is still on screen")

        let outOfTime = app.otherElements[.outOfTimeView]
        let watchSeconds = Double(ProcessInfo.processInfo.environment["WARREN_BETA_CREATE_WATCH_SECONDS"] ?? "") ?? 30
        let start = Date()
        var frame = 1
        var sawOutOfTime = false
        while Date().timeIntervalSince(start) < watchSeconds {
            if app.otherElements[.notificationPromptView].exists {
                snap(String(format: "create-%03d-notification-prompt", frame))
                NotificationPromptPage(app).tapSkipButton()
            }
            if outOfTime.exists {
                sawOutOfTime = true
            }
            snap(String(format: "create-%03d-%04.1fs%@", frame, Date().timeIntervalSince(start),
                        outOfTime.exists ? "-OUT-OF-TIME" : ""))
            frame += 1
        }
        snap("create-999-landed")
        XCTAssertFalse(sawOutOfTime, "the out-of-time screen showed while the beta grant was on its way")
        // Waits for the main screen, and fails the test when it never shows.
        TunnelControlPage(app)
    }

    private func snap(_ name: String) {
        guard let dir = ProcessInfo.processInfo.environment["WARREN_QA_SHOT_DIR"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }
}

/// The account screen is the same on the three clients: a beta build names the
/// free capped network under its BETA chip and offers no payment (payments are
/// closed on beta), a prod build offers both and names no beta. The wallet is
/// the public all-"abandon" test vector. The language and the text size come
/// from `TEST_RUNNER_WARREN_QA_LANGUAGE`, `_LOCALE` and `_TEXT_SIZE`, and the
/// screen is kept as `TEST_RUNNER_WARREN_QA_SHOT_NAME` in
/// `TEST_RUNNER_WARREN_QA_SHOT_DIR`.
final class AccountScreenTests: WalletFlowUITestCase {
    override class var extraLaunchArguments: [String] {
        let environment = ProcessInfo.processInfo.environment
        var arguments: [String] = []
        if let language = environment["WARREN_QA_LANGUAGE"] {
            arguments += ["-AppleLanguages", "(\(language))"]
        }
        if let locale = environment["WARREN_QA_LOCALE"] {
            arguments += ["-AppleLocale", locale]
        }
        if let size = environment["WARREN_QA_TEXT_SIZE"] {
            arguments += ["-UIPreferredContentSizeCategoryName", size]
        }
        return arguments
    }

    func testTheAccountScreenOffersPaymentOnProdOnlyAndNamesTheBetaOnBetaOnly() throws {
        XCTAssertTrue(landsOnWalletLoginChooser(), "the login chooser is not the first screen")
        WalletLoginPage(app).tapRestoreWalletButton()
        WalletMnemonicInputPage(app)
            .enterFullPhrase(Self.knownTestMnemonic)
            .tapRestoreWalletButton()
        TunnelControlPage(app)
        if app.otherElements[.notificationPromptView].existsAfterWait(timeout: .short) {
            NotificationPromptPage(app).tapSkipButton()
        }
        keepScreen(suffix: "-main")
        HeaderBar(app).accountButton.tapWhenHittable(
            timeout: .long, description: "the account button cannot be reached on the main screen")
        AccountPage(app)

        let notice = app.descendants(matching: .any)[AccessibilityIdentifier.accountBetaNotice.asString]
        let purchase = app.buttons[AccessibilityIdentifier.purchaseButton.asString]
        let redeem = app.buttons[AccessibilityIdentifier.redeemVoucherButton.asString]
        XCTAssertTrue(
            app.buttons[AccessibilityIdentifier.backupKeysButton.asString].existsAfterWait(),
            "the recovery phrase entry is missing")

        if isBetaBuild {
            XCTAssertTrue(notice.existsAfterWait(), "a beta build does not name the beta")
            // The line under the chip lands with the server's answer.
            let answered = NSPredicate(format: "value != nil AND value != ''")
            _ = XCTWaiter.wait(for: [expectation(for: answered, evaluatedWith: notice)], timeout: 15)
            XCTAssertFalse(purchase.exists, "a beta build offers a purchase")
            XCTAssertFalse(redeem.exists, "a beta build offers a voucher")
        } else {
            XCTAssertTrue(purchase.existsAfterWait(), "a prod build offers no purchase")
            XCTAssertTrue(redeem.exists, "a prod build offers no voucher")
            XCTAssertFalse(notice.exists, "a prod build names the beta")
        }
        keepScreen()
        app.otherElements[.accountView].swipeUp()
        keepScreen(suffix: "-scrolled")
    }

    private func keepScreen(suffix: String = "") {
        keepScreenshot("account screen\(suffix)")
        let environment = ProcessInfo.processInfo.environment
        guard let dir = environment["WARREN_QA_SHOT_DIR"], let name = environment["WARREN_QA_SHOT_NAME"] else {
            return
        }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name)\(suffix).png"))
    }
}

/// A phrase no account has used, drawn by the engine inside the test process
/// for one run. It is never printed, logged or written anywhere: it reaches
/// the app through the pasteboard, which typing would put in the activity log.
enum FreshPhrase {
    /// The length a new wallet is drawn on.
    static func twentyFourWords() throws -> String {
        let wallet = try WarrenWallet.generate()
        defer { wallet.forgetSecret() }
        return wallet.revealMnemonic()
    }

    /// The engine draws 24 words only. Eleven of them carry the entropy, and
    /// the twelfth is the first word of further draws that completes a
    /// checksum the engine accepts: one word in sixteen does.
    static func twelveWords() throws -> String {
        let head = try twentyFourWords().split(separator: " ").prefix(11).joined(separator: " ")
        for _ in 0..<8 {
            for word in try twentyFourWords().split(separator: " ") {
                let candidate = head + " " + word
                if let wallet = try? WarrenWallet.fromMnemonic(candidate) {
                    wallet.forgetSecret()
                    return candidate
                }
            }
        }
        throw WarrenWalletError.generationFailed
    }
}

extension XCTestCase {
    /// The screen as a test measured it, kept in the result bundle.
    func keepScreenshot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}

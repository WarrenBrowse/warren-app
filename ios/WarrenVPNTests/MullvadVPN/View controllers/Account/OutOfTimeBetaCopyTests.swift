//
//  OutOfTimeBetaCopyTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

/// What the out-of-time screen says and offers on each build. A beta build
/// sells nothing: its body names neither a purchase nor a voucher, and its only
/// way back is the beta refresh, as on desktop and Android. The App Store build
/// sells nothing either (guidelines 3.1.1 and 3.1.3): it keeps the voucher and
/// a re-check of time bought elsewhere, and names no purchase, as the Play
/// build does. A build that sells in the app keeps its purchase paths.
@MainActor
final class OutOfTimeBetaCopyTests: XCTestCase {
    func testABuildThatSellsTimeOffersBuyingOrAVoucher() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, offersPurchase: true, isSecured: false), .buyOrRedeem)
    }

    func testABetaBuildOffersNeitherCreditNorAVoucher() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: true, offersPurchase: true, isSecured: false), .none)
    }

    func testTheStoreBuildBodyPointsAtNoPurchase() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, offersPurchase: false, isSecured: false), .none)
    }

    /// The refresh reaches the API like a purchase does, so while the tunnel
    /// holds the traffic every build asks to disconnect first.
    func testEveryBuildAsksToDisconnectWhileSecured() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: true, offersPurchase: true, isSecured: true), .disconnect)
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, offersPurchase: true, isSecured: true), .disconnect)
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, offersPurchase: false, isSecured: true), .disconnect)
    }

    func testABetaBuildShowsTheRefreshInPlaceOfThePurchaseButtons() {
        let contentView = OutOfTimeContentView()

        contentView.showActions(OutOfTimeActions(isBeta: true, offersPurchase: true))

        XCTAssertTrue(contentView.purchaseButton.isHidden)
        XCTAssertTrue(contentView.webCheckoutButton.isHidden)
        XCTAssertTrue(contentView.redeemVoucherButton.isHidden)
        XCTAssertTrue(contentView.recheckButton.isHidden)
        XCTAssertFalse(contentView.betaRefreshButton.isHidden)
        XCTAssertFalse(contentView.betaMessageLabel.isHidden)
    }

    /// The refresh is the beta screen's one way back: it takes the success
    /// style desktop gives it and Android its positive button, and its label
    /// wraps rather than lose its end at the largest text sizes.
    func testTheBetaRefreshTakesTheSuccessStyleAndWrapsItsLabel() {
        let button = OutOfTimeContentView().betaRefreshButton

        XCTAssertEqual(button.style, .success)
        XCTAssertEqual(button.configuration?.titleLineBreakMode, .byWordWrapping)
    }

    func testABuildThatSellsTimeKeepsItsPurchaseButtons() {
        let contentView = OutOfTimeContentView()

        contentView.showActions(OutOfTimeActions(isBeta: false, offersPurchase: true))

        XCTAssertFalse(contentView.purchaseButton.isHidden)
        XCTAssertFalse(contentView.webCheckoutButton.isHidden)
        XCTAssertFalse(contentView.redeemVoucherButton.isHidden)
        XCTAssertTrue(contentView.recheckButton.isHidden)
        XCTAssertTrue(contentView.betaRefreshButton.isHidden)
        XCTAssertTrue(contentView.betaMessageLabel.isHidden)
    }

    func testTheStoreBuildOffersAVoucherAndARecheckAndNeverAPurchase() {
        let contentView = OutOfTimeContentView()

        contentView.showActions(OutOfTimeActions(isBeta: false, offersPurchase: false))

        XCTAssertTrue(contentView.purchaseButton.isHidden)
        XCTAssertTrue(contentView.webCheckoutButton.isHidden)
        XCTAssertFalse(contentView.redeemVoucherButton.isHidden)
        XCTAssertFalse(contentView.recheckButton.isHidden)
        XCTAssertEqual(contentView.recheckButton.title(for: .normal), NSLocalizedString("Check again", comment: ""))
        XCTAssertTrue(contentView.betaRefreshButton.isHidden)
    }

    /// The re-check reaches the API like the voucher does, so it waits for the
    /// tunnel to let the traffic out.
    func testTheRecheckIsDisabledWhileTheTunnelHoldsTheTraffic() {
        let contentView = OutOfTimeContentView()

        contentView.enablePurchaseButtons(false)

        XCTAssertFalse(contentView.recheckButton.isEnabled)
    }

    /// The beta lines are the desktop wording, translated in every language
    /// the app ships, so no beta user reads them in English.
    func testTheBetaLinesAreTranslatedInEveryLanguage() throws {
        XCTAssertEqual(try untranslated(Self.betaKeys, table: "Localizable"), [])
    }

    /// The store build's own lines take the Android wording and are read in
    /// every language too.
    func testTheStoreBuildLinesAreTranslatedInEveryLanguage() throws {
        XCTAssertEqual(try untranslated(["Check again"], table: "Localizable"), [])
        XCTAssertEqual(try untranslated(Self.storeOnboardingKeys, table: "Onboarding"), [])
    }

    private func untranslated(_ keys: [String], table: String) throws -> [String] {
        let catalog = try WarrenStringCatalog.load(table: table)
        var failures: [String] = []
        for key in keys {
            guard let localizations = catalog[key] else {
                failures.append("absent: \(key.prefix(50))")
                continue
            }
            for language in Self.languages {
                let value = localizations[language] ?? ""
                if value.isEmpty || value == key {
                    failures.append("\(language): untranslated \(key.prefix(50))")
                } else if value.contains("\u{2014}") || value.contains("\u{2013}") {
                    failures.append("\(language): a dash in \(key.prefix(50))")
                }
            }
        }
        return failures
    }

    private static let betaKeys = [
        "This app uses the free Warren beta: no payment needed. Refresh your beta access to continue.",
        "Could not refresh the beta access. Check your connection and try again.",
        "Refresh beta access",
    ]

    private static let storeOnboardingKeys = [
        "You don't have an active subscription yet.",
        "No active subscription found.",
    ]

    private static let languages = [
        "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb",
        "nl", "pl", "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-Hans", "zh-Hant",
    ]
}

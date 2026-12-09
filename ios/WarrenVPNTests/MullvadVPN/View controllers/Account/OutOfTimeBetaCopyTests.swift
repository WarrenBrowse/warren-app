//
//  OutOfTimeBetaCopyTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

/// The out-of-time screen of a beta build sells nothing: its body names neither
/// a purchase nor a voucher, and its only way back is the beta refresh, as on
/// desktop and Android. A build that sells time keeps its purchase paths.
@MainActor
final class OutOfTimeBetaCopyTests: XCTestCase {
    func testABuildThatSellsTimeOffersBuyingOrAVoucher() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, isSecured: false), .buyOrRedeem)
    }

    func testABetaBuildOffersNeitherCreditNorAVoucher() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: true, isSecured: false), .none)
    }

    /// The refresh reaches the API like a purchase does, so while the tunnel
    /// holds the traffic every build asks to disconnect first.
    func testEveryBuildAsksToDisconnectWhileSecured() {
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: true, isSecured: true), .disconnect)
        XCTAssertEqual(OutOfTimeRecoveryHint(isBeta: false, isSecured: true), .disconnect)
    }

    func testABetaBuildShowsTheRefreshInPlaceOfThePurchaseButtons() {
        let contentView = OutOfTimeContentView()

        contentView.showBetaAccess(true)

        XCTAssertTrue(contentView.purchaseButton.isHidden)
        XCTAssertTrue(contentView.webCheckoutButton.isHidden)
        XCTAssertTrue(contentView.redeemVoucherButton.isHidden)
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

        contentView.showBetaAccess(false)

        XCTAssertFalse(contentView.purchaseButton.isHidden)
        XCTAssertFalse(contentView.webCheckoutButton.isHidden)
        XCTAssertFalse(contentView.redeemVoucherButton.isHidden)
        XCTAssertTrue(contentView.betaRefreshButton.isHidden)
        XCTAssertTrue(contentView.betaMessageLabel.isHidden)
    }

    /// The beta lines are the desktop wording, translated in every language
    /// the app ships, so no beta user reads them in English.
    func testTheBetaLinesAreTranslatedInEveryLanguage() throws {
        let catalog = try WarrenStringCatalog.load(table: "Localizable")
        var failures: [String] = []
        for key in Self.betaKeys {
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
        XCTAssertEqual(failures, [], "\(failures.count) beta out-of-time lines are not translated")
    }

    private static let betaKeys = [
        "This app uses the free Warren beta: no payment needed. Refresh your beta access to continue.",
        "Could not refresh the beta access. Check your connection and try again.",
        "Refresh beta access",
    ]

    private static let languages = [
        "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb",
        "nl", "pl", "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-Hans", "zh-Hant",
    ]
}

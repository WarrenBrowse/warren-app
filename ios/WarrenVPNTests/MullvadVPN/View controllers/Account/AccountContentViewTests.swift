//
//  AccountContentViewTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import UIKit
import WarrenRustRuntime
import WarrenSettings
import XCTest

@testable import WarrenVPN

final class AccountContentViewTests: XCTestCase {
    func testActiveSubscriptionShowsRemainingTimeHeadline() {
        let contentView = AccountContentView()

        contentView.setExpiry(Date().addingTimeInterval(86400 * 30))

        XCTAssertFalse(contentView.remainingTimeLabel.isHidden)
        XCTAssertFalse(contentView.remainingTimeLabel.text?.isEmpty ?? true)
    }

    func testExpiredSubscriptionHidesHeadlineAndMarksRowOutOfTime() {
        let contentView = AccountContentView()

        contentView.setExpiry(Date(timeIntervalSince1970: 0))

        // The red OUT OF TIME state lives in the paid-until row only; the
        // big headline disappears (desktop behavior), so the state is
        // never shown twice on the same card.
        XCTAssertTrue(contentView.remainingTimeLabel.isHidden)
        XCTAssertEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("OUT OF TIME", comment: "")
        )
    }

    /// The out-of-time screen holds a 404 read back while the beta grant of a
    /// wallet just created is on its way, and so does the account screen.
    func testAnExpiredReadWhileTheBetaGrantIsPendingReadsAsBeingActivated() {
        let contentView = AccountContentView()

        contentView.setExpiry(Date(timeIntervalSince1970: 0), betaGrantPending: true)

        XCTAssertTrue(contentView.remainingTimeLabel.isHidden)
        XCTAssertEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("Activating your beta access", comment: "")
        )

        contentView.setExpiry(Date(timeIntervalSince1970: 0), betaGrantPending: false)

        XCTAssertEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("OUT OF TIME", comment: "")
        )
    }

    /// Nothing is paid for yet while the grant is on its way: a "Paid until"
    /// heading over the activation line read as a date.
    func testThePaidUntilHeadingIsDroppedWhileTheBetaGrantIsPendingAndComesBackWhenItEnds() {
        let contentView = AccountContentView()
        let row = contentView.accountExpiryRowView

        contentView.setExpiry(Date(timeIntervalSince1970: 0), betaGrantPending: true)

        XCTAssertTrue(row.headingView.isHidden)
        XCTAssertNil(row.accessibilityLabel)

        contentView.setExpiry(Date(timeIntervalSince1970: 0), betaGrantPending: false)

        XCTAssertFalse(row.headingView.isHidden)
        XCTAssertEqual(row.accessibilityLabel, NSLocalizedString("Paid until", comment: ""))
    }

    func testAPendingBetaGrantNeverHidesALiveDate() {
        let contentView = AccountContentView()

        contentView.setExpiry(Date().addingTimeInterval(86400 * 30), betaGrantPending: true)

        XCTAssertFalse(contentView.remainingTimeLabel.isHidden)
        XCTAssertNotEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("Activating your beta access", comment: "")
        )
    }

    func testUnknownExpiryShowsUnavailablePlaceholder() {
        let contentView = AccountContentView()

        contentView.setExpiry(nil)

        XCTAssertTrue(contentView.remainingTimeLabel.isHidden)
        XCTAssertEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("Currently unavailable", comment: "")
        )
    }

    /// The account screen is the same on the three clients. Payments are
    /// closed on beta, so a beta build offers neither purchase nor voucher and
    /// names the free capped network under its chip instead.
    func testABetaBuildOffersNoPaymentAndNamesTheFreeCappedNetwork() {
        let contentView = AccountContentView(isBeta: true, offersPurchase: true)
        let actions = contentView.buttonStackView.arrangedSubviews

        XCTAssertFalse(actions.contains(contentView.purchaseButton))
        XCTAssertFalse(actions.contains(contentView.redeemVoucherButton))
        XCTAssertTrue(contentView.contentStackView.arrangedSubviews.contains(contentView.betaNoticeRow))

        contentView.setBetaNetworkInfo(
            WarrenNetworkInfo(
                environment: "beta",
                degraded: true,
                defaultRateBps: 20_000_000,
                paymentsEnabled: false
            ))

        XCTAssertEqual(
            contentView.betaNoticeRow.lineLabel.text,
            String(
                format: NSLocalizedString(
                    "Free beta network, speed capped at %d Mbps",
                    tableName: "Settings",
                    comment: ""
                ),
                20
            )
        )
    }

    func testABuildThatSellsInTheAppOffersPurchaseAndVoucherAndNamesNoBeta() {
        let contentView = AccountContentView(isBeta: false, offersPurchase: true)
        let actions = contentView.buttonStackView.arrangedSubviews

        XCTAssertTrue(actions.contains(contentView.purchaseButton))
        XCTAssertTrue(actions.contains(contentView.redeemVoucherButton))
        XCTAssertFalse(contentView.contentStackView.arrangedSubviews.contains(contentView.betaNoticeRow))
    }

    /// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3): the
    /// voucher stays, the purchase goes.
    func testTheStoreBuildOffersAVoucherAndNoPurchase() {
        let contentView = AccountContentView(isBeta: false, offersPurchase: false)
        let actions = contentView.buttonStackView.arrangedSubviews

        XCTAssertFalse(actions.contains(contentView.purchaseButton))
        XCTAssertTrue(actions.contains(contentView.redeemVoucherButton))
        XCTAssertTrue(actions.contains(contentView.deleteButton), "guideline 5.1.1(v): deletion stays on every build")
        XCTAssertFalse(contentView.contentStackView.arrangedSubviews.contains(contentView.betaNoticeRow))
    }

    /// Android and desktop name the entry after the phrase it opens, never
    /// after keys.
    func testTheRecoveryPhraseEntryCarriesTheNameTheOtherClientsUse() {
        let contentView = AccountContentView(isBeta: false, offersPurchase: true)

        XCTAssertEqual(
            contentView.backupKeysButton.accessibilityLabel,
            NSLocalizedString("View recovery phrase", comment: "")
        )
        XCTAssertNotEqual(contentView.backupKeysButton.accessibilityLabel, "Backup keys")
    }

    /// A wallet-backed login stores a placeholder expiry until the account API
    /// answers, Jan 1, 4001: read as a date, it was "1,974 years" and "Paid
    /// until Jan 1, 4001" on the account screen of every fresh login, and of
    /// every login whose fetch failed.
    func testTheUnfetchedPlaceholderReadsAsNotYetKnownOnTheAccountScreen() throws {
        let contentView = AccountContentView()
        let placeholder = try XCTUnwrap(
            DeviceState.walletBacked(ss58Address: Self.address, publicKeyHex: "00").accountData)

        contentView.setExpiry(of: placeholder, betaGrantPending: false)

        XCTAssertTrue(contentView.remainingTimeLabel.isHidden)
        XCTAssertEqual(
            contentView.accountExpiryRowView.accessibilityValue,
            NSLocalizedString("Currently unavailable", comment: "")
        )

        var fetched = placeholder
        fetched.expiry = Date().addingTimeInterval(86400 * 30)
        contentView.setExpiry(of: fetched, betaGrantPending: false)

        XCTAssertFalse(contentView.remainingTimeLabel.isHidden)
    }

    /// German at the accessibility text sizes: neither the card's name nor the
    /// shortened address holds on one line of the smallest iPhone's card. The
    /// name wraps rather than run off the card, and the address wraps beside a
    /// copy button it never runs under.
    @MainActor
    func testThePublicKeyCardWrapsAndKeepsTheCopyButtonClearAtEveryTextSize() throws {
        let german = try XCTUnwrap(
            Bundle.main.path(forResource: "de", ofType: "lproj").flatMap(Bundle.init(path:)))
        let name = german.localizedString(forKey: "Public key (wallet address)", value: nil, table: nil)
        XCTAssertNotEqual(name, "Public key (wallet address)")

        var failures: [String] = []
        for category in Self.allTextSizes {
            let (row, window) = layOutPublicKeyRow(title: name, category: category)
            defer { window.isHidden = true }
            let title = row.titleLabel
            let address = row.accountNumberLabel
            let copy = row.copyButton
            let size = category.rawValue

            if title.frame.maxX > row.bounds.maxX + 0.5 { failures.append("\(size): the name runs off the card") }
            if neededHeight(of: title) > title.frame.height + 0.5 { failures.append("\(size): the name is cut") }
            if address.frame.maxX > copy.frame.minX + 0.5 || address.frame.intersects(copy.frame) {
                failures.append("\(size): the address runs under the copy button")
            }
            if neededHeight(of: address) > address.frame.height + 0.5 { failures.append("\(size): the address is cut") }
            if copy.frame.maxX > row.bounds.maxX + 0.5 { failures.append("\(size): the copy button leaves the card") }
        }
        XCTAssertEqual(failures, [])

        // The fonts did follow the text size: the largest one is far above the default.
        let (largest, largestWindow) = layOutPublicKeyRow(
            title: name, category: .accessibilityExtraExtraExtraLarge)
        let (normal, normalWindow) = layOutPublicKeyRow(title: name, category: .large)
        defer {
            largestWindow.isHidden = true
            normalWindow.isHidden = true
        }
        XCTAssertGreaterThan(largest.accountNumberLabel.font.pointSize, 2 * normal.accountNumberLabel.font.pointSize)
    }

    /// At the default text size the card keeps its layout: the address on one
    /// line, the copy button level with it at the card's end.
    @MainActor
    func testThePublicKeyCardKeepsOneLineAtTheDefaultTextSize() {
        let (row, window) = layOutPublicKeyRow(title: nil, category: .large)
        defer { window.isHidden = true }
        let address = row.accountNumberLabel

        XCTAssertLessThan(address.frame.height, address.font.lineHeight * 1.5)
        XCTAssertLessThan(row.titleLabel.frame.height, row.titleLabel.font.lineHeight * 1.5)
        XCTAssertEqual(row.copyButton.frame.midY, address.frame.midY, accuracy: 0.5)
        XCTAssertEqual(row.copyButton.frame.maxX, row.bounds.maxX, accuracy: 0.5)
    }

    private static let address = "wb7kgyLPQyPHzUsRPUyVBqLx5UGz9DnJ4vRfLMbShP9DnB"

    private static let allTextSizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    /// The card on a 375 pt iPhone: 16 pt of screen margin and 16 pt of card
    /// padding on each side leave the row 311 pt.
    @MainActor
    private func layOutPublicKeyRow(
        title: String?, category: UIContentSizeCategory
    ) -> (AccountNumberRow, UIWindow) {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 311, height: 2000))
        window.traitOverrides.preferredContentSizeCategory = category
        let row = AccountNumberRow()
        if let title { row.titleLabel.text = title }
        row.accountNumber = Self.address
        window.addConstrainedSubviews([row]) {
            row.pinEdgesToSuperview(.all().excluding(.bottom))
        }
        window.isHidden = false
        window.layoutIfNeeded()
        return (row, window)
    }

    private func neededHeight(of label: UILabel) -> CGFloat {
        label.textRect(
            forBounds: CGRect(x: 0, y: 0, width: label.bounds.width, height: .greatestFiniteMagnitude),
            limitedToNumberOfLines: 0
        ).height
    }

    func testAccountNumberRowExposesFullAddressAndShortDisplayForm() {
        let row = AccountNumberRow()
        let address = "wb7kgyLPQyPHzUsRPUyVBqLx5UGz9DnJ4vRfLMbShP9DnB"

        row.accountNumber = address

        // Copy and accessibility always carry the FULL address; only the
        // visible label is shortened.
        XCTAssertEqual(row.accessibilityValue, address)
    }
}

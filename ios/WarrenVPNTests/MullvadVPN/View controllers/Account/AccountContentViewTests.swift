//
//  AccountContentViewTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import WarrenRustRuntime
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
        let contentView = AccountContentView(isBeta: true)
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

    func testAProdBuildOffersPaymentAndNamesNoBeta() {
        let contentView = AccountContentView(isBeta: false)
        let actions = contentView.buttonStackView.arrangedSubviews

        XCTAssertTrue(actions.contains(contentView.purchaseButton))
        XCTAssertTrue(actions.contains(contentView.redeemVoucherButton))
        XCTAssertFalse(contentView.contentStackView.arrangedSubviews.contains(contentView.betaNoticeRow))
    }

    /// Android and desktop name the entry after the phrase it opens, never
    /// after keys.
    func testTheRecoveryPhraseEntryCarriesTheNameTheOtherClientsUse() {
        let contentView = AccountContentView(isBeta: false)

        XCTAssertEqual(
            contentView.backupKeysButton.accessibilityLabel,
            NSLocalizedString("View recovery phrase", comment: "")
        )
        XCTAssertNotEqual(contentView.backupKeysButton.accessibilityLabel, "Backup keys")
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

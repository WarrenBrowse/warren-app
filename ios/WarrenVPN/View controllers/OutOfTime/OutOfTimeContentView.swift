//
//  OutOfTimeContentView.swift
//  MullvadVPN
//
//  Created by Andreas Lif on 2022-07-26.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import UIKit

class OutOfTimeContentView: UIView {
    let statusActivityView: StatusActivityView = {
        let statusActivityView = StatusActivityView(state: .failure)
        statusActivityView.translatesAutoresizingMaskIntoConstraints = false
        return statusActivityView
    }()

    private lazy var titleLabel: UILabel = {
        let label = UILabel()
        label.text = NSLocalizedString("Out of time", comment: "")
        label.font = .warrenLarge
        label.adjustsFontForContentSizeCategory = true
        label.textColor = .white
        label.numberOfLines = 0
        return label
    }()

    private lazy var bodyLabel: UILabel = {
        let label = UILabel()
        label.textColor = .white
        label.numberOfLines = 0
        label.adjustsFontForContentSizeCategory = true
        return label
    }()

    lazy var disconnectButton: AppButton = {
        let button = AppButton(style: .danger)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.isHidden = true
        let localizedString = NSLocalizedString("Disconnect", comment: "")
        button.setTitle(localizedString, for: .normal)
        return button
    }()

    lazy var purchaseButton: InAppPurchaseButton = {
        let button = InAppPurchaseButton()
        button.translatesAutoresizingMaskIntoConstraints = false
        let localizedString = NSLocalizedString("Add time", comment: "")
        button.setTitle(localizedString, for: .normal)
        button.setAccessibilityIdentifier(AccessibilityIdentifier.purchaseButton)
        return button
    }()

    lazy var webCheckoutButton: AppButton = {
        let button = AppButton(style: .default)
        button.translatesAutoresizingMaskIntoConstraints = false
        let localizedString = NSLocalizedString("Pay by card on the web", comment: "")
        button.setTitle(localizedString, for: .normal)
        button.setAccessibilityIdentifier(AccessibilityIdentifier.webCheckoutButton)
        return button
    }()

    lazy var redeemVoucherButton: AppButton = {
        let button = AppButton(style: .default)
        button.translatesAutoresizingMaskIntoConstraints = false
        let localizedString = NSLocalizedString("Redeem voucher", comment: "")
        button.setTitle(localizedString, for: .normal)
        button.setAccessibilityIdentifier(AccessibilityIdentifier.redeemVoucherButton)
        return button
    }()

    lazy var recheckButton: AppButton = {
        let button = AppButton(style: .default)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.setTitle(NSLocalizedString("Check again", comment: ""), for: .normal)
        button.isHidden = true
        return button
    }()

    // The beta lines carry the desktop wording, shared with Android.
    lazy var betaMessageLabel: UILabel = {
        let label = UILabel()
        label.text = Self.betaMessage
        label.font = .warrenSmall
        label.adjustsFontForContentSizeCategory = true
        label.textColor = .white
        label.textAlignment = .center
        label.numberOfLines = 0
        label.isHidden = true
        return label
    }()

    lazy var betaRefreshButton: AppButton = {
        let button = AppButton(style: .success)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.setTitle(NSLocalizedString("Refresh beta access", comment: ""), for: .normal)
        button.setAccessibilityIdentifier(AccessibilityIdentifier.betaRefreshAccessButton)
        button.isHidden = true
        return button
    }()

    private let scrollView = UIScrollView()

    private lazy var topStackView: UIStackView = {
        let stackView = UIStackView(arrangedSubviews: [statusActivityView, titleLabel, bodyLabel])
        stackView.translatesAutoresizingMaskIntoConstraints = false
        stackView.axis = .vertical
        stackView.spacing = UIMetrics.TableView.sectionSpacing
        return stackView
    }()

    private lazy var bottomStackView: UIStackView = {
        let stackView = UIStackView(
            arrangedSubviews: [
                disconnectButton, betaMessageLabel, betaRefreshButton,
                purchaseButton, webCheckoutButton, redeemVoucherButton, recheckButton,
            ]
        )
        stackView.translatesAutoresizingMaskIntoConstraints = false
        stackView.axis = .vertical
        stackView.spacing = UIMetrics.interButtonSpacing
        stackView.backgroundColor = .secondaryColor
        return stackView
    }()

    override init(frame: CGRect) {
        super.init(frame: frame)
        setAccessibilityIdentifier(.outOfTimeView)
        translatesAutoresizingMaskIntoConstraints = false
        backgroundColor = .secondaryColor
        setUpSubviews()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func enableDisconnectButton(_ enabled: Bool, animated: Bool) {
        disconnectButton.isEnabled = enabled
        UIView.animate(withDuration: animated ? 0.25 : 0) {
            self.disconnectButton.isHidden = !enabled
        }
    }

    func enablePurchaseButtons(_ enabled: Bool) {
        purchaseButton.isEnabled = enabled
        webCheckoutButton.isEnabled = enabled
        // Redeeming a voucher reaches the API just like the buy paths, so it
        // is gated the same way: while the kill switch holds (secured) the
        // request cannot get out.
        redeemVoucherButton.isEnabled = enabled
        // The beta refresh and the re-check reach the API the same way.
        betaRefreshButton.isEnabled = enabled
        recheckButton.isEnabled = enabled
    }

    func showActions(_ actions: OutOfTimeActions) {
        betaMessageLabel.isHidden = !actions.refreshesBetaAccess
        betaRefreshButton.isHidden = !actions.refreshesBetaAccess
        purchaseButton.isHidden = !actions.buysCredit
        webCheckoutButton.isHidden = !actions.buysCredit
        redeemVoucherButton.isHidden = !actions.redeemsVoucher
        recheckButton.isHidden = !actions.rechecks
    }

    /// The beta line turns into the failure, and back on the next attempt.
    func setBetaRefreshFailed(_ failed: Bool) {
        betaMessageLabel.text =
            failed
            ? NSLocalizedString(
                "Could not refresh the beta access. Check your connection and try again.",
                comment: ""
            )
            : Self.betaMessage
    }

    private static var betaMessage: String {
        NSLocalizedString(
            "This app uses the free Warren beta: no payment needed. Refresh your beta access to continue.",
            comment: ""
        )
    }

    // MARK: - Private Functions

    func setUpSubviews() {
        addConstrainedSubviews([scrollView]) {
            scrollView.pinEdgesToSuperviewMargins(
                PinnableEdges([
                    .top(UIMetrics.contentLayoutMargins.top),
                    .leading(0),
                    .trailing(0),
                    .bottom(UIMetrics.contentLayoutMargins.bottom),
                ]))
        }

        // The buttons scroll with the body: at the largest text sizes the beta
        // line and its button, or the three purchase paths, outgrow the screen,
        // and a footer pinned outside the scroll view pushed them out of reach.
        // When everything fits, the content fills the visible height and the
        // buttons sit at its bottom as before.
        let contentGuide = scrollView.contentLayoutGuide
        let fitsTightly = bottomStackView.topAnchor.constraint(
            equalTo: topStackView.bottomAnchor,
            constant: UIMetrics.contentLayoutMargins.top
        )
        fitsTightly.priority = .defaultLow

        scrollView.addConstrainedSubviews([topStackView, bottomStackView]) {
            topStackView.pinEdgesToSuperviewMargins(
                PinnableEdges([
                    .leading(0),
                    .trailing(0),
                ]))

            topStackView.topAnchor.constraint(equalTo: contentGuide.topAnchor)

            bottomStackView.leadingAnchor.constraint(
                equalTo: layoutMarginsGuide.leadingAnchor,
                constant: UIMetrics.padding8
            )
            bottomStackView.trailingAnchor.constraint(
                equalTo: layoutMarginsGuide.trailingAnchor,
                constant: -UIMetrics.padding8
            )
            bottomStackView.bottomAnchor.constraint(equalTo: contentGuide.bottomAnchor)

            bottomStackView.topAnchor.constraint(
                greaterThanOrEqualTo: topStackView.bottomAnchor,
                constant: UIMetrics.contentLayoutMargins.top
            )
            fitsTightly

            contentGuide.heightAnchor.constraint(greaterThanOrEqualTo: scrollView.frameLayoutGuide.heightAnchor)
            contentGuide.widthAnchor.constraint(equalTo: scrollView.frameLayoutGuide.widthAnchor)
        }
    }

    func setBodyLabelText(_ text: String) {
        bodyLabel.attributedText = NSAttributedString(
            markdownString: text,
            options: MarkdownStylingOptions(font: .warrenSmall)
        )
    }
}

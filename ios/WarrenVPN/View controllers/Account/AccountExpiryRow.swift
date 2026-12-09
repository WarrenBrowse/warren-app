//
//  AccountExpiryRow.swift
//  MullvadVPN
//
//  Created by Mojgan on 2023-08-28.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import UIKit

class AccountExpiryRow: UIView {
    /// The beta grant of a wallet just created is on its way: the out-of-time
    /// gate holds an expired read back, and so does this row. Set before
    /// `value`, which renders.
    var betaGrantPending = false

    var value: Date? {
        didSet {
            let expiry = value
            // Nothing is paid for yet while the grant is on its way: the
            // activation line stands alone, with no "Paid until" heading.
            let heldByGrant = expiry.map { $0 <= Date() } == true && betaGrantPending
            headingView.isHidden = heldByGrant
            accessibilityLabel = heldByGrant ? nil : textLabel.text

            if heldByGrant {
                let localizedString = NSLocalizedString("Activating your beta access", comment: "")

                valueLabel.text = localizedString
                accessibilityValue = localizedString

                valueLabel.textColor = .white
            } else if let expiry, expiry <= Date() {
                let localizedString = NSLocalizedString("OUT OF TIME", comment: "")

                valueLabel.text = localizedString
                accessibilityValue = localizedString

                valueLabel.textColor = .dangerColor
            } else if let expiry {
                let formattedDate = DateFormatter.localizedString(
                    from: expiry,
                    dateStyle: .medium,
                    timeStyle: .short
                )

                valueLabel.text = formattedDate
                accessibilityValue = formattedDate

                valueLabel.textColor = .white
            } else {
                // No expiry data yet (fetch pending or failed): desktop
                // shows an explicit placeholder instead of an empty row.
                let localizedString = NSLocalizedString("Currently unavailable", comment: "")

                valueLabel.text = localizedString
                accessibilityValue = localizedString

                valueLabel.textColor = .white
            }
        }
    }

    private let textLabel: UILabel = {
        let textLabel = UILabel()
        textLabel.text = NSLocalizedString("Paid until", comment: "")
        textLabel.font = .warrenTiny
        textLabel.numberOfLines = 0
        textLabel.adjustsFontForContentSizeCategory = true
        textLabel.textColor = UIColor(white: 1.0, alpha: 0.6)
        textLabel.setContentCompressionResistancePriority(.required, for: .horizontal)
        textLabel.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        return textLabel
    }()

    private let valueLabel: UILabel = {
        let valueLabel = UILabel()
        valueLabel.translatesAutoresizingMaskIntoConstraints = false
        valueLabel.font = .warrenSmall
        valueLabel.adjustsFontForContentSizeCategory = true
        valueLabel.textColor = .white
        valueLabel.numberOfLines = 0
        valueLabel.setAccessibilityIdentifier(.accountPagePaidUntilLabel)
        return valueLabel
    }()

    let activityIndicator: SpinnerActivityIndicatorView = {
        let activityIndicator = SpinnerActivityIndicatorView(style: .small)
        activityIndicator.translatesAutoresizingMaskIntoConstraints = false
        activityIndicator.tintColor = .white
        activityIndicator.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        activityIndicator.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        activityIndicator.setContentHuggingPriority(.defaultLow, for: .horizontal)
        return activityIndicator
    }()

    /// The "Paid until" heading and its spinner. Internal (not private) so
    /// unit tests can observe when it is shown.
    lazy var headingView: UIStackView = {
        let stackView = UIStackView(arrangedSubviews: [textLabel, activityIndicator, UIView()])
        stackView.axis = .horizontal
        stackView.distribution = .fill
        stackView.spacing = UIMetrics.padding8
        return stackView
    }()

    override init(frame: CGRect) {
        super.init(frame: frame)
        // A vertical stack, so a hidden heading takes its spacing with it.
        let columnView = UIStackView(arrangedSubviews: [headingView, valueLabel])
        columnView.axis = .vertical
        columnView.spacing = UIMetrics.padding8

        addConstrainedSubviews([columnView]) {
            columnView.pinEdgesToSuperview()
        }
        isAccessibilityElement = true
        accessibilityLabel = textLabel.text
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

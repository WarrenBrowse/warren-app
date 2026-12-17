//
//  AccountContentView.swift
//  MullvadVPN
//
//  Created by pronebird on 08/07/2021.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import UIKit
import WarrenRustRuntime
import WarrenSettings

/// Account screen layout mirroring the desktop account view: a
/// subscription card (remaining time prominent when active + paid-until
/// date), an identity card (wallet public key with copy), the forum name
/// card once a forum sign-in has handed one back, then the actions in the
/// desktop order and styles: buy more credit (green CTA), redeem voucher,
/// the account's devices and the recovery phrase (outline navigation rows),
/// log out (red ghost link). A beta build drops the purchase and the voucher
/// and carries the beta row under the subscription card, as Android and
/// desktop do. Delete
/// account has no desktop equivalent but is required on iOS by App Store
/// review guideline 5.1.1(v).
class AccountContentView: UIView {
    let purchaseButton: InAppPurchaseButton = {
        let button = InAppPurchaseButton()
        button.setAccessibilityIdentifier(.purchaseButton)
        button.setTitle(NSLocalizedString("Buy more credit", comment: ""), for: .normal)
        return button
    }()

    let redeemVoucherButton: AppButton = {
        let button = AppButton(style: .default)
        button.setAccessibilityIdentifier(.redeemVoucherButton)
        button.setTitle(NSLocalizedString("Redeem voucher", comment: ""), for: .normal)
        return button
    }()

    /// Named after the phrase it opens, as on Android and desktop.
    let backupKeysButton: NavigationRowButton = {
        let button = NavigationRowButton(title: NSLocalizedString("View recovery phrase", comment: ""))
        button.setAccessibilityIdentifier(.backupKeysButton)
        return button
    }()

    let devicesRow = AccountDeviceRow()

    let logoutButton: GhostDangerButton = {
        let button = GhostDangerButton(title: NSLocalizedString("Log out", comment: ""))
        button.setAccessibilityIdentifier(.logoutButton)
        return button
    }()

    let deleteButton: AppButton = {
        let button = AppButton(style: .translucentDanger)
        button.setAccessibilityIdentifier(.deleteButton)
        button.setTitle(NSLocalizedString("Delete account", comment: ""), for: .normal)
        return button
    }()

    /// Remaining subscription time, shown big so the single most useful
    /// fact on this screen is readable at a glance. Hidden when the
    /// subscription is expired: the paid-until row alone carries the red
    /// OUT OF TIME state (desktop behavior), never both at once.
    /// Internal (not private) so unit tests can observe the hide logic.
    let remainingTimeLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenLarge
        label.adjustsFontForContentSizeCategory = true
        label.textColor = .successColor
        label.numberOfLines = 0
        return label
    }()

    let accountTokenRowView: AccountNumberRow = {
        AccountNumberRow()
    }()

    let accountExpiryRowView: AccountExpiryRow = {
        AccountExpiryRow()
    }()

    let forumHandleRowView: ForumHandleRow = {
        ForumHandleRow()
    }()

    private lazy var subscriptionCardView: UIView = {
        let stackView = UIStackView(arrangedSubviews: [remainingTimeLabel, accountExpiryRowView])
        stackView.axis = .vertical
        stackView.spacing = UIMetrics.padding16
        return Self.makeCard(content: stackView)
    }()

    private lazy var identityCardView: UIView = {
        Self.makeCard(content: accountTokenRowView)
    }()

    /// Hidden until a forum sign-in has handed an identity back (desktop
    /// shows the row on the same condition). Internal so unit tests can
    /// observe the hide logic.
    lazy var forumCardView: UIView = {
        let card = Self.makeCard(content: forumHandleRowView)
        card.isHidden = true
        return card
    }()

    lazy var contentStackView: UIStackView = {
        let stackView =
            UIStackView(
                arrangedSubviews: [subscriptionCardView]
                    + (isBeta ? [betaNoticeRow] : [])
                    + [identityCardView, forumCardView]
            )
        stackView.axis = .vertical
        stackView.spacing = UIMetrics.padding16
        return stackView
    }()

    lazy var buttonStackView: UIStackView = {
        let payment: [UIView] =
            if isBeta { [] } else if offersPurchase { [purchaseButton, redeemVoucherButton] } else { [redeemVoucherButton] }
        let arrangedSubviews: [UIView] = payment + [
            devicesRow,
            backupKeysButton,
            logoutButton,
            deleteButton,
        ]
        arrangedSubviews.forEach { $0.isExclusiveTouch = true }
        let stackView = UIStackView(arrangedSubviews: arrangedSubviews)
        stackView.axis = .vertical
        stackView.spacing = UIMetrics.padding16
        return stackView
    }()

    /// Whether this is a beta build. Payments are closed there: the purchase
    /// and the voucher are left out of the actions, and the free capped
    /// network is named under the BETA chip instead.
    let isBeta: Bool

    /// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3), so
    /// it keeps the voucher and leaves the purchase out.
    let offersPurchase: Bool

    let betaNoticeRow: BetaNoticeRow = {
        let row = BetaNoticeRow()
        row.setAccessibilityIdentifier(.accountBetaNotice)
        return row
    }()

    init(isBeta: Bool, offersPurchase: Bool) {
        self.isBeta = isBeta
        self.offersPurchase = offersPurchase
        super.init(frame: .zero)
        setAccessibilityIdentifier(.accountView)
        addScrollView()
    }

    convenience init() {
        let anchors = WarrenProductAnchors.current
        self.init(isBeta: anchors.name == "beta", offersPurchase: anchors.offersPurchase)
    }

    /// Names the cap under the BETA chip once the server has said what it is.
    func setBetaNetworkInfo(_ info: WarrenNetworkInfo?) {
        betaNoticeRow.setLine(WarrenBetaExplanation.summary(networkInfo: info))
    }

    /// Updates both the prominent remaining-time headline and the
    /// paid-until row from the same expiry so they can never disagree.
    /// While the beta grant of a wallet just created is pending, an expired
    /// read says the access is being activated rather than out of time.
    func setExpiry(_ expiry: Date?, betaGrantPending: Bool = false) {
        accountExpiryRowView.betaGrantPending = betaGrantPending
        accountExpiryRowView.value = expiry

        if let expiry, expiry > Date() {
            remainingTimeLabel.text = CustomDateComponentsFormatting.localizedString(
                from: Date(),
                to: expiry,
                unitsStyle: .full
            )
            remainingTimeLabel.isHidden = false
        } else {
            remainingTimeLabel.text = nil
            remainingTimeLabel.isHidden = true
        }
    }

    /// The account's expiry as the account screen reads it: not yet known
    /// while only the placeholder of a fresh login is stored.
    func setExpiry(of accountData: StoredAccountData, betaGrantPending: Bool) {
        setExpiry(accountData.fetchedExpiry, betaGrantPending: betaGrantPending)
    }

    /// Shows the forum name this wallet posts under, or no card at all when
    /// no sign-in has handed one back yet.
    func setForumIdentity(_ identity: WarrenForumIdentity?) {
        forumHandleRowView.handle = identity?.handle
        forumCardView.isHidden = identity == nil
    }

    /// Surface card lifting the account facts off the flat background,
    /// matching the desktop account view cards.
    private static func makeCard(content: UIView) -> UIView {
        let card = UIView()
        card.backgroundColor = .primaryColor
        card.layer.cornerRadius = UIMetrics.padding16
        card.addConstrainedSubviews([content]) {
            content.pinEdgesToSuperview(
                .all(
                    NSDirectionalEdgeInsets(
                        top: UIMetrics.padding16,
                        leading: UIMetrics.padding16,
                        bottom: UIMetrics.padding16,
                        trailing: UIMetrics.padding16
                    )))
        }
        return card
    }

    private func addScrollView() {
        let scrollView = UIScrollView()
        let contentView = UIView()

        addConstrainedSubviews([scrollView]) {
            scrollView.pinEdgesToSuperviewMargins()
        }

        scrollView.addConstrainedSubviews([contentView]) {
            contentView.pinEdgesToSuperview()
            contentView.widthAnchor.constraint(equalTo: scrollView.widthAnchor)
            contentView.heightAnchor.constraint(greaterThanOrEqualTo: scrollView.frameLayoutGuide.heightAnchor)
        }

        let spacer = UIView()

        contentView.addConstrainedSubviews([contentStackView, spacer, buttonStackView]) {
            contentStackView.pinEdgesToSuperviewMargins(.all().excluding(.bottom))
            spacer.pinEdgesToSuperviewMargins(.all().excluding(.top).excluding(.bottom))
            buttonStackView.pinEdgesToSuperviewMargins(.all().excluding(.top))

            spacer.bottomAnchor.constraint(equalTo: buttonStackView.topAnchor)
            spacer.topAnchor.constraint(
                equalTo: contentStackView.bottomAnchor,
                constant: UIMetrics.TableView.sectionSpacing
            )
        }
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

/// Outline navigation row matching the desktop recovery phrase row: a
/// transparent bordered row with a leading title and a trailing chevron.
/// Deliberately quieter than the colored action buttons: it navigates, it
/// does not act.
final class NavigationRowButton: UIControl {
    private let titleLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenSmallSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.textColor = .white
        return label
    }()

    private let chevronView: UIImageView = {
        let imageView = UIImageView(
            image: UIImage.CellDecoration.chevronRight.withRenderingMode(.alwaysTemplate))
        imageView.tintColor = UIColor(white: 1.0, alpha: 0.6)
        imageView.setContentHuggingPriority(.required, for: .horizontal)
        imageView.setContentCompressionResistancePriority(.required, for: .horizontal)
        return imageView
    }()

    init(title: String) {
        super.init(frame: .zero)

        // Wrapped and hyphenated: the recovery phrase entry is one long word in
        // German ("Wiederherstellungsphrase"), which the largest text sizes
        // truncated on one line.
        let paragraph = NSMutableParagraphStyle()
        paragraph.hyphenationFactor = 1
        titleLabel.numberOfLines = 0
        titleLabel.attributedText = NSAttributedString(string: title, attributes: [.paragraphStyle: paragraph])
        layer.cornerRadius = UIMetrics.controlCornerRadius
        layer.borderWidth = 1
        layer.borderColor = UIColor(white: 1.0, alpha: 0.2).cgColor

        addConstrainedSubviews([titleLabel, chevronView]) {
            titleLabel.pinEdgesToSuperview(
                .init([.top(12), .bottom(12), .leading(UIMetrics.padding16)]))
            chevronView.centerYAnchor.constraint(equalTo: centerYAnchor)
            chevronView.leadingAnchor.constraint(
                greaterThanOrEqualTo: titleLabel.trailingAnchor,
                constant: UIMetrics.padding8
            )
            chevronView.trailingAnchor.constraint(
                equalTo: trailingAnchor,
                constant: -UIMetrics.padding16
            )
        }

        isAccessibilityElement = true
        accessibilityLabel = title
        accessibilityTraits = .button
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var isHighlighted: Bool {
        didSet {
            backgroundColor = isHighlighted ? UIColor(white: 1.0, alpha: 0.2) : .clear
        }
    }

    override var isEnabled: Bool {
        didSet {
            alpha = isEnabled ? 1 : 0.5
        }
    }
}

/// The beta row of the account screen (Android and desktop `BetaBadge` row):
/// the BETA chip and the one line naming the free capped network, opening the
/// beta explanation. The line is held until the server has answered, so a
/// screen never shows one wording and swaps it for the other.
final class BetaNoticeRow: UIControl {
    private let chipLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenMiniSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.textColor = UIColor.Warren.navy
        label.text = NSLocalizedString("BETA", comment: "")
        return label
    }()

    private lazy var chipView: UIView = {
        let chip = UIView()
        chip.backgroundColor = UIColor.Warren.yellow
        chip.layer.cornerRadius = 8
        chip.setContentHuggingPriority(.required, for: .horizontal)
        chip.setContentCompressionResistancePriority(.required, for: .horizontal)
        chip.addConstrainedSubviews([chipLabel]) {
            chipLabel.pinEdgesToSuperview(.init([.top(2), .bottom(2), .leading(8), .trailing(8)]))
        }
        return chip
    }()

    let lineLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenMicroSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.textColor = UIColor(white: 1.0, alpha: 0.6)
        label.numberOfLines = 0
        label.isHidden = true
        return label
    }()

    init() {
        super.init(frame: .zero)

        backgroundColor = .primaryColor
        layer.cornerRadius = 12

        stackView.spacing = 10
        stackView.isUserInteractionEnabled = false
        addConstrainedSubviews([stackView]) {
            stackView.pinEdgesToSuperview(
                .all(NSDirectionalEdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 16)))
        }
        layOutForTextSize()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in
            self.layOutForTextSize()
        }

        isAccessibilityElement = true
        accessibilityLabel = chipLabel.text
        accessibilityTraits = .button
    }

    private lazy var stackView = UIStackView(arrangedSubviews: [chipView, lineLabel])

    /// At the accessibility text sizes the line goes under the chip: beside it,
    /// the German line broke inside its words.
    private func layOutForTextSize() {
        let large = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        stackView.axis = large ? .vertical : .horizontal
        stackView.alignment = large ? .leading : .center
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func setLine(_ line: String) {
        lineLabel.text = line
        lineLabel.isHidden = false
        accessibilityValue = line
    }

    override var isHighlighted: Bool {
        didSet {
            alpha = isHighlighted ? 0.7 : 1
        }
    }
}

/// Red ghost link matching the desktop "Log out" button: plain red text,
/// no background, sitting at the very bottom of the action stack.
final class GhostDangerButton: UIButton {
    init(title: String) {
        super.init(frame: .zero)

        var config = UIButton.Configuration.plain()
        config.attributedTitle = AttributedString(
            title,
            attributes: AttributeContainer([.font: UIFont.warrenSmallSemiBold])
        )
        config.baseForegroundColor = .dangerColor
        config.contentInsets = NSDirectionalEdgeInsets(top: 12, leading: 8, bottom: 12, trailing: 8)
        configuration = config
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

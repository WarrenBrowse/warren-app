//
//  HeaderBarView.swift
//  MullvadVPN
//
//  Created by pronebird on 19/06/2020.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import UIKit
import WarrenRustRuntime

/// A label that reserves room around its text, so the product chip reads as a
/// pill around the word rather than a fill tight on its glyphs.
private final class InsetLabel: UILabel {
    var insets = UIEdgeInsets(top: 2, left: 6, bottom: 2, right: 6)

    override func drawText(in rect: CGRect) {
        super.drawText(in: rect.inset(by: insets))
    }

    override var intrinsicContentSize: CGSize {
        let size = super.intrinsicContentSize
        return CGSize(
            width: size.width + insets.left + insets.right,
            height: size.height + insets.top + insets.bottom
        )
    }
}

class HeaderBarView: UIView {
    // One-piece "Warren" lockup (the desktop wordmark SVG): the W with the
    // ears IS the first letter of the word, so the mark and the name can
    // never drift apart. Never split it back into logo + text images.
    private let wordmarkImageView: UIImageView = {
        let imageView = UIImageView(image: UIImage(named: "WarrenWordmark"))
        imageView.contentMode = .scaleAspectFit
        return imageView
    }()

    /// A paper copy of the wordmark under it, whose shadow is the wide halo
    /// that separates the ink from whatever the sky holds. Home only.
    private let wordmarkGlowView: UIImageView = {
        let imageView = UIImageView(image: UIImage(named: "WarrenWordmark"))
        imageView.contentMode = .scaleAspectFit
        imageView.isHidden = true
        imageView.layer.shadowOffset = .zero
        imageView.layer.shadowRadius = 7
        imageView.layer.shadowOpacity = 0.85
        return imageView
    }()

    /// The rounded translucent pill the home toolbar's buttons sit on.
    private let toolbarBackground = HomeToolbarBackgroundView()

    /// The centred column the home's wordmark and toolbar align to: the screen up to
    /// `HomeMetrics.maxColumnWidth`, so on a tablet they head the panel rather than the corners.
    let homeColumnGuide = UILayoutGuide()

    /// The unread mark on the forum bell and the upgrade mark on the gear, on the home: the
    /// mockup's dot rather than a count.
    let forumDotView = ToolbarDotView()
    let settingsDotView = ToolbarDotView()

    /// Where the wordmark and the toolbar pill are laid out, in the header.
    var wordmarkFrame: CGRect { wordmarkImageView.frame }
    var toolbarFrame: CGRect { toolbarBackground.frame }

    private var classicConstraints: [NSLayoutConstraint] = []
    /// The column centred on the screen, or kept to the hero, the leading half, on a split home.
    private var centredColumn: [NSLayoutConstraint] = []
    private var splitColumn: [NSLayoutConstraint] = []
    private var homeConstraints: [NSLayoutConstraint] = []

    /// The home toolbar's bottom edge, which the notification banner hangs from.
    var homeToolbarBottomAnchor: NSLayoutYAxisAnchor {
        toolbarBackground.bottomAnchor
    }

    /// The theme of the home screen while the header floats over its art, nil
    /// on every other screen.
    var homeTheme: WarrenTheme? {
        didSet {
            guard homeTheme != oldValue else { return }
            applyLayout(home: homeTheme != nil, wasHome: oldValue != nil)
            applyTone()
        }
    }

    /// The non-prod marker, beside the wordmark. Once the app is open the home
    /// screen icon is out of sight and the status-bar VPN chip is the system's
    /// own, so this is the in-app answer to "which of the two installs am I
    /// looking at". Prod shows nothing: its header must not change.
    let productChipLabel: UILabel = {
        let label = InsetLabel()
        label.font = .warrenMiniSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.textAlignment = .center
        label.layer.cornerRadius = 4
        label.layer.borderWidth = 1
        label.layer.masksToBounds = true
        label.setContentHuggingPriority(.required, for: .horizontal)
        label.setContentCompressionResistancePriority(.required, for: .horizontal)
        return label
    }()

    /// The marker text, `nil` on prod. Read from the compiled product table at
    /// init; the tests set it to exercise a build they are not running as.
    var productBadge: String? = WarrenProductAnchors.current.environmentBadge {
        didSet { applyProductBadge() }
    }

    /// Where the chip's text is translated from; the tests hand it a language
    /// other than the one they run in.
    var localizationBundle: Bundle = .main {
        didSet { applyProductBadge() }
    }

    /// Set while the screen below carries the marker itself (the connect
    /// screen's banner), so the build is not named twice.
    var isProductChipSuppressed = false {
        didSet { applyProductBadge() }
    }

    private let deviceInfoHolder: UIStackView = {
        let stackView = UIStackView()
        stackView.axis = .horizontal
        stackView.distribution = .fill
        stackView.spacing = 8.0
        return stackView
    }()

    private(set) lazy var deviceNameLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenMiniSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.textColor = UIColor(white: 1.0, alpha: 0.8)
        label.setContentHuggingPriority(.defaultHigh, for: .horizontal)  // Resist growing
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setAccessibilityIdentifier(.headerDeviceNameLabel)
        return label
    }()

    private(set) lazy var timeLeftLabel: UILabel = {
        let label = UILabel()
        label.font = .warrenMiniSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.textColor = UIColor(white: 1.0, alpha: 0.8)
        label.setContentHuggingPriority(.defaultLow, for: .horizontal)  // Allow growing
        label.setContentCompressionResistancePriority(.required, for: .horizontal)
        return label
    }()

    private lazy var buttonContainer: UIStackView = {
        let stackView = UIStackView(arrangedSubviews: [forumButton, accountButton, settingsButton])
        stackView.spacing = 12
        return stackView
    }()

    private let borderLayer: CALayer = {
        let layer = CALayer()
        layer.backgroundColor = UIColor.HeaderBar.dividerColor.cgColor
        return layer
    }()

    private let breadcrumbImageView: UIImageView = {
        let imageView = UIImageView()
        imageView.widthAnchor.constraint(equalToConstant: 18).isActive = true
        imageView.heightAnchor.constraint(equalTo: imageView.widthAnchor).isActive = true
        return imageView
    }()

    let accountButton: UIButton = {
        let button = makeHeaderBarButton(with: UIImage.Buttons.account)
        button.setAccessibilityIdentifier(.accountButton)
        button.accessibilityLabel = NSLocalizedString("Account", comment: "")
        button.heightAnchor.constraint(equalToConstant: UIMetrics.Button.barButtonSize).isActive = true
        button.widthAnchor.constraint(equalTo: button.heightAnchor, multiplier: 1).isActive = true
        return button
    }()

    /// The header's forum slot: the activity bell for a wallet that has a
    /// forum account, the lifebuoy into the forum for one that has not, and
    /// nothing at all while the setting is off. The desktop header's third
    /// button and Android's, on the same rule
    /// (`fixtures/client-rules/forum_activity.json`).
    let forumButton: UIButton = {
        let button = IncreasedHitButton(type: .system)
        button.configureForAutoLayout()
        button.heightAnchor.constraint(equalToConstant: UIMetrics.Button.barButtonSize).isActive = true
        button.widthAnchor.constraint(equalTo: button.heightAnchor, multiplier: 1).isActive = true
        button.isHidden = true
        return button
    }()

    /// The unread count over the bell. Hidden at zero: an empty badge would
    /// invite a click into a panel with nothing in it.
    let forumBadgeLabel: UILabel = {
        let label = InsetLabel()
        label.insets = UIEdgeInsets(top: 1, left: 4, bottom: 1, right: 4)
        label.font = .warrenMiniSemiBold
        label.adjustsFontForContentSizeCategory = true
        label.textAlignment = .center
        label.backgroundColor = UIColor.Warren.yellow
        label.textColor = UIColor.Warren.navy
        label.layer.cornerRadius = 7
        label.layer.masksToBounds = true
        label.isHidden = true
        // The button already carries the count in its accessibility label, so
        // a second reading of the same number would only repeat it.
        label.isAccessibilityElement = false
        return label
    }()

    /// Which button the forum slot carries. Set from the same pair the other
    /// two clients read: whether this wallet has a forum account, and whether
    /// the forum notifications setting is on.
    var forumSlot: WarrenForumHeaderButton = .none {
        didSet { applyForumSlot() }
    }

    /// Unread forum notifications for this installation, as the monitor
    /// publishes them.
    var forumUnread: Int = 0 {
        didSet { applyForumSlot() }
    }

    let settingsButton: UIButton = {
        let button = makeHeaderBarButton(with: UIImage.Buttons.settings)
        button.setAccessibilityIdentifier(.settingsButton)
        button.accessibilityLabel = NSLocalizedString("Settings", comment: "")
        button.heightAnchor.constraint(equalToConstant: UIMetrics.Button.barButtonSize).isActive = true
        button.widthAnchor.constraint(equalTo: button.heightAnchor, multiplier: 1).isActive = true
        return button
    }()

    class func makeHeaderBarButton(with image: UIImage?) -> IncreasedHitButton {
        let buttonImage = image?.withTintColor(UIColor.HeaderBar.buttonColor, renderingMode: .alwaysOriginal)
        let barButton = IncreasedHitButton(type: .system)
        // setImage, not setBackgroundImage: the outline glyphs render at their
        // intrinsic size centered in the (larger) tappable button instead of
        // being stretched to fill it, which would fatten their strokes.
        barButton.setImage(buttonImage, for: .normal)
        barButton.configureForAutoLayout()

        return barButton
    }

    /// Light = white content over the colored/charcoal bars; dark = black
    /// content over the transparent bar riding the bright scenery sky
    /// (desktop main header tone).
    var tone: HeaderBarTone = .light {
        didSet {
            guard tone != oldValue else { return }
            applyTone()
        }
    }

    private var contentColor: UIColor {
        if let homeTheme {
            return ConnectSurfacePalette(theme: homeTheme).uiColor(.homeText)
        }
        return switch tone {
        case .light: UIColor.HeaderBar.buttonColor
        case .dark: UIColor.black
        }
    }

    /// The wordmark is inked like the art, so on the home it keeps its dark ink
    /// in both themes and rides its paper glow.
    private var wordmarkColor: UIColor {
        homeTheme != nil ? ConnectSurfacePalette(theme: .light).uiColor(.homeText) : contentColor
    }

    private var subduedContentColor: UIColor {
        switch tone {
        case .light: UIColor(white: 1.0, alpha: 0.8)
        case .dark: UIColor(white: 0.0, alpha: 0.8)
        }
    }

    private func applyTone() {
        wordmarkImageView.image = UIImage(named: "WarrenWordmark")?
            .withTintColor(wordmarkColor, renderingMode: .alwaysOriginal)
        let glow = ConnectSurfacePalette(theme: .light).uiColor(.homeLogoGlow).withAlphaComponent(1)
        wordmarkGlowView.image = UIImage(named: "WarrenWordmark")?
            .withTintColor(glow, renderingMode: .alwaysOriginal)
        wordmarkGlowView.layer.shadowColor = glow.cgColor
        wordmarkImageView.layer.shadowColor = glow.cgColor
        if let homeTheme {
            toolbarBackground.apply(theme: homeTheme)
            forumDotView.apply(theme: homeTheme)
            settingsDotView.apply(theme: homeTheme)
        }
        forumBadgeLabel.backgroundColor = UIColor.Warren.yellow
        forumBadgeLabel.textColor = UIColor.Warren.navy
        accountButton.setImage(glyph(UIImage.Buttons.account), for: .normal)
        applySettingsGlyph()
        // The 38 point square of a pressed or focused home button takes the text colour at 12%
        // (desktop `HomeHeader`).
        let pressedTint = homeTheme != nil ? contentColor.withAlphaComponent(0.12) : nil
        for button in [forumButton, accountButton, settingsButton] {
            (button as? IncreasedHitButton)?.pressedTint = pressedTint
        }
        deviceNameLabel.textColor = subduedContentColor
        timeLeftLabel.textColor = subduedContentColor
        // The forum glyph rides the same two backdrops as the rest, so it is
        // re-tinted here rather than fixed at init.
        applyForumSlot()
        // The chip has to be re-tinted here with everything else. It rides two
        // very different backdrops (the charcoal bar, and the bright scenery
        // sky on the connect screen), and an edge left in one tone's colour
        // dissolves into the other.
        productChipLabel.backgroundColor = UIColor.Warren.yellow
        productChipLabel.textColor = UIColor.Warren.navy
        productChipLabel.layer.borderColor = contentColor.withAlphaComponent(0.35).cgColor
    }

    /// Swaps the classic bar for the home's floating wordmark and toolbar.
    private func applyLayout(home: Bool, wasHome: Bool) {
        guard home != wasHome else { return }
        if home {
            NSLayoutConstraint.deactivate(classicConstraints)
            NSLayoutConstraint.activate(homeConstraints)
        } else {
            NSLayoutConstraint.deactivate(homeConstraints)
            NSLayoutConstraint.activate(classicConstraints)
        }
        let buttonSize = home ? HomeMetrics.Toolbar.button : UIMetrics.Button.barButtonSize
        for button in [forumButton, accountButton, settingsButton] {
            button.constraints
                .filter { $0.firstItem === button && $0.firstAttribute == .height && $0.secondItem == nil }
                .forEach { $0.constant = buttonSize }
            // On the home a press or focus tints the square (`applyTone`), which a ring around an
            // icon in the glass pill made heavy.
            button.focusEffect = nil
            button.layer.cornerRadius = home ? HomeMetrics.Toolbar.radius - HomeMetrics.Toolbar.paddingHorizontal : 0
            button.layer.cornerCurve = .continuous
        }
        buttonContainer.spacing = home ? 0 : 12
        toolbarBackground.isHidden = !home
        wordmarkGlowView.isHidden = !home
        wordmarkImageView.layer.shadowOpacity = home ? 0.95 : 0
        wordmarkImageView.layer.shadowRadius = home ? 1.5 : 0
        wordmarkImageView.layer.shadowOffset = .zero
        deviceInfoHolder.isHidden = home
        applyForumSlot()
        applySettingsGlyph()
    }

    /// A toolbar glyph in the content colour: on the home the mockup's outline drawn at the
    /// toolbar's icon size, rendered at the screen's density from the vector.
    private func glyph(_ image: UIImage) -> UIImage {
        let side = HomeMetrics.Toolbar.icon
        let sized = homeTheme != nil ? image.resized(to: CGSize(width: side, height: side)) : image
        return sized.withTintColor(contentColor, renderingMode: .alwaysOriginal)
    }

    /// The gear, cut for the breadcrumb on the classic bar; on the home the whole gear with the
    /// dot in its corner.
    private func applySettingsGlyph() {
        let home = homeTheme != nil
        let image = breadcrumb != nil && !home ? UIImage.Buttons.settingsPartial : UIImage.Buttons.settings
        settingsButton.setImage(glyph(image), for: .normal)
        breadcrumbImageView.isHidden = breadcrumb == nil || home
        settingsDotView.isHidden = breadcrumb == nil || !home
    }

    /// The glyph, the badge and the spoken label of the forum slot, all from
    /// the same two facts, so what is drawn and what is read out can never
    /// disagree.
    private func applyForumSlot() {
        forumButton.isHidden = forumSlot == .none
        let home = homeTheme != nil
        if home, forumSlot != .community, let bell = UIImage(named: "IconBellOutline") {
            forumButton.setImage(glyph(bell), for: .normal)
        } else {
            let symbol = forumSlot == .community ? "lifepreserver" : "bell"
            let configuration = home ? UIImage.SymbolConfiguration(pointSize: 19, weight: .light) : nil
            forumButton.setImage(
                UIImage(systemName: symbol, withConfiguration: configuration)?
                    .withTintColor(contentColor, renderingMode: .alwaysOriginal),
                for: .normal
            )
        }
        let showsCount = forumSlot == .activity && forumUnread > 0
        forumBadgeLabel.isHidden = !showsCount || home
        forumDotView.isHidden = !showsCount || !home
        forumBadgeLabel.text = showsCount ? WarrenForumActivity.label(unread: forumUnread) : nil
        forumButton.accessibilityLabel = forumSlotAccessibilityLabel(showsCount: showsCount)
    }

    private func forumSlotAccessibilityLabel(showsCount: Bool) -> String {
        guard forumSlot == .activity else {
            return NSLocalizedString(
                "Community forum",
                tableName: "Settings",
                comment: ""
            )
        }
        guard showsCount else {
            return NSLocalizedString(
                "Forum activity",
                tableName: "Settings",
                comment: ""
            )
        }
        return String(
            format: NSLocalizedString(
                "Forum activity, %@ waiting",
                tableName: "Settings",
                comment: ""
            ),
            WarrenForumActivity.label(unread: forumUnread)
        )
    }

    private func applyProductBadge() {
        // Translated like the home footer's beta mark and the Android and
        // desktop ones ("BÊTA" in French); the raw marker stays the key.
        let localizedBadge = productBadge.map {
            localizationBundle.localizedString(forKey: $0, value: nil, table: nil)
        }
        productChipLabel.text = localizedBadge
        let showsChip = productBadge != nil && !isProductChipSuppressed
        productChipLabel.isHidden = !showsChip
        // The chip is the only place in the app that names this build's
        // network, so on a marked build it is also the way in to what that
        // network costs the user in speed. Prod shows no chip and nothing to
        // open.
        productChipLabel.isUserInteractionEnabled = showsChip
        productChipLabel.isAccessibilityElement = showsChip
        productChipLabel.accessibilityTraits = .button
        productChipLabel.accessibilityLabel = localizedBadge.map { badge in
            String(
                format: NSLocalizedString(
                    "%@ build, about this network",
                    tableName: "Settings",
                    comment: ""
                ),
                badge
            )
        }
    }

    var showsDivider = false {
        didSet {
            if showsDivider {
                layer.addSublayer(borderLayer)
            } else {
                borderLayer.removeFromSuperlayer()
            }
        }
    }

    var isDeviceInfoHidden = false {
        didSet {
            deviceInfoHolder.arrangedSubviews.forEach { $0.isHidden = isDeviceInfoHidden }
        }
    }

    var breadcrumb: Breadcrumb? {
        didSet {
            breadcrumbImageView.image = breadcrumb?.icon
            applySettingsGlyph()
        }
    }

    private var isAccountButtonHidden = false {
        didSet {
            accountButton.isHidden = isAccountButtonHidden
        }
    }

    private var timeLeft: Date? {
        didSet {
            if let timeLeft {
                let formattedTimeLeft = NSLocalizedString("Time left: %@", comment: "")
                timeLeftLabel.text = String(
                    format: formattedTimeLeft,
                    CustomDateComponentsFormatting.localizedString(
                        from: Date(),
                        to: timeLeft,
                        unitsStyle: .full
                    ) ?? ""
                )
            } else {
                timeLeftLabel.text = ""
            }
        }
    }

    private var deviceName: String? {
        didSet {
            if let deviceName {
                let formattedDeviceName = NSLocalizedString("Device name: %@", comment: "")
                deviceNameLabel.text = String(format: formattedDeviceName, deviceName)
            } else {
                deviceNameLabel.text = ""
            }
        }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        directionalLayoutMargins = NSDirectionalEdgeInsets(
            top: 0,
            leading: 16,
            bottom: 0,
            trailing: 16
        )

        accessibilityContainerType = .semanticGroup
        setAccessibilityIdentifier(.headerBarView)

        let wordmarkSize = wordmarkImageView.image?.size ?? .zero
        let wordmarkAspectRatio = wordmarkSize.width / max(wordmarkSize.height, 1)

        var buttonContainerTrailingAdjustment: CGFloat = 0
        if let buttonImageWidth = settingsButton.currentImage?.size.width {
            buttonContainerTrailingAdjustment = max((UIMetrics.Button.barButtonSize - buttonImageWidth) / 2, 0)
        }

        settingsButton.addConstrainedSubviews([breadcrumbImageView]) {
            breadcrumbImageView.pinEdgesToSuperview(.init([.top(-3), .trailing(-3)]))
        }

        let dotOutset = HomeMetrics.Toolbar.badgeInset - HomeMetrics.Toolbar.badgeRing
        for (button, dot) in [(forumButton, forumDotView), (settingsButton, settingsDotView)] {
            dot.isHidden = true
            button.addConstrainedSubviews([dot]) {
                dot.topAnchor.constraint(equalTo: button.topAnchor, constant: dotOutset)
                dot.trailingAnchor.constraint(equalTo: button.trailingAnchor, constant: -dotOutset)
            }
        }

        forumButton.addConstrainedSubviews([forumBadgeLabel]) {
            forumBadgeLabel.topAnchor.constraint(equalTo: forumButton.topAnchor, constant: -2)
            forumBadgeLabel.leadingAnchor.constraint(
                equalTo: forumButton.centerXAnchor,
                constant: 2
            )
            forumBadgeLabel.heightAnchor.constraint(greaterThanOrEqualToConstant: 14)
            forumBadgeLabel.widthAnchor.constraint(
                greaterThanOrEqualTo: forumBadgeLabel.heightAnchor
            )
        }

        [deviceNameLabel, timeLeftLabel].forEach { deviceInfoHolder.addArrangedSubview($0) }
        applyDeviceInfoAxis()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (header: HeaderBarView, _) in
            header.applyDeviceInfoAxis()
        }

        [wordmarkGlowView, toolbarBackground].forEach { $0.configureForAutoLayout() }
        addLayoutGuide(homeColumnGuide)
        let columnFill = homeColumnGuide.widthAnchor.constraint(equalTo: safeAreaLayoutGuide.widthAnchor)
        columnFill.priority = .defaultHigh
        centredColumn = [homeColumnGuide.centerXAnchor.constraint(equalTo: safeAreaLayoutGuide.centerXAnchor)]
        splitColumn = [
            homeColumnGuide.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor),
            homeColumnGuide.widthAnchor.constraint(lessThanOrEqualTo: safeAreaLayoutGuide.widthAnchor, multiplier: 0.5),
        ]
        NSLayoutConstraint.activate(centredColumn)
        NSLayoutConstraint.activate([
            homeColumnGuide.widthAnchor.constraint(lessThanOrEqualTo: safeAreaLayoutGuide.widthAnchor),
            homeColumnGuide.widthAnchor.constraint(lessThanOrEqualToConstant: HomeMetrics.maxColumnWidth),
            columnFill,
            homeColumnGuide.topAnchor.constraint(equalTo: topAnchor),
            homeColumnGuide.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        addSubview(wordmarkGlowView)
        addSubview(toolbarBackground)
        addConstrainedSubviews([wordmarkImageView, productChipLabel, buttonContainer, deviceInfoHolder]) {
            wordmarkImageView.widthAnchor.constraint(
                equalTo: wordmarkImageView.heightAnchor,
                multiplier: wordmarkAspectRatio
            )

            // The chip rides the letter band of the lockup, the same optical
            // line the buttons take, so it reads as part of the wordmark
            // instead of floating over the ears.
            productChipLabel.leadingAnchor.constraint(
                equalTo: wordmarkImageView.trailingAnchor,
                constant: 8
            )
            productChipLabel.centerYAnchor.constraint(
                equalTo: wordmarkImageView.centerYAnchor,
                constant: 5
            )

            deviceInfoHolder.leadingAnchor.constraint(equalTo: layoutMarginsGuide.leadingAnchor)
            deviceInfoHolder.trailingAnchor.constraint(equalTo: layoutMarginsGuide.trailingAnchor)

            // The glow is the wordmark again, in paper, under it: its shadow
            // is the wide halo, the wordmark's own the tight one.
            wordmarkGlowView.leadingAnchor.constraint(equalTo: wordmarkImageView.leadingAnchor)
            wordmarkGlowView.trailingAnchor.constraint(equalTo: wordmarkImageView.trailingAnchor)
            wordmarkGlowView.topAnchor.constraint(equalTo: wordmarkImageView.topAnchor)
            wordmarkGlowView.bottomAnchor.constraint(equalTo: wordmarkImageView.bottomAnchor)

            toolbarBackground.leadingAnchor.constraint(
                equalTo: buttonContainer.leadingAnchor,
                constant: -HomeMetrics.Toolbar.paddingHorizontal
            )
            toolbarBackground.trailingAnchor.constraint(
                equalTo: buttonContainer.trailingAnchor,
                constant: HomeMetrics.Toolbar.paddingHorizontal
            )
            toolbarBackground.centerYAnchor.constraint(equalTo: buttonContainer.centerYAnchor)
            toolbarBackground.heightAnchor.constraint(equalToConstant: HomeMetrics.Toolbar.height)
        }

        classicConstraints = [
            wordmarkImageView.leadingAnchor.constraint(equalTo: layoutMarginsGuide.leadingAnchor),
            wordmarkImageView.topAnchor.constraint(
                equalTo: layoutMarginsGuide.topAnchor,
                constant: 8
            ),
            wordmarkImageView.heightAnchor.constraint(equalToConstant: UIMetrics.headerBarLockupHeight),

            // The lockup's letters sit in the bottom band of its box (the W's
            // ears tower above), so the buttons center on the letter band, the
            // optical alignment the eye expects, not on the box middle.
            buttonContainer.centerYAnchor.constraint(
                equalTo: wordmarkImageView.centerYAnchor,
                constant: 5
            ),
            buttonContainer.trailingAnchor.constraint(
                equalTo: layoutMarginsGuide.trailingAnchor,
                constant: buttonContainerTrailingAdjustment
            ),

            deviceInfoHolder.topAnchor.constraint(
                equalToSystemSpacingBelow: wordmarkImageView.bottomAnchor,
                multiplier: 1
            ),
            layoutMarginsGuide.bottomAnchor.constraint(
                equalToSystemSpacingBelow: deviceInfoHolder.bottomAnchor,
                multiplier: 1
            ),
        ]

        // The home floats the inked wordmark and a toolbar pill over the art
        // (desktop `HomeHeader`): both inset from the column's edges, the
        // toolbar under the status bar, the wordmark in the corner of the
        // toolbar's row, and the header ending just below it, where the
        // notification banners hang.
        let toolbar = HomeMetrics.Toolbar.self
        let inset = HomeMetrics.Hero.headerInset
        let logoInset = HomeMetrics.Hero.logoInset
        homeConstraints = [
            wordmarkImageView.leadingAnchor.constraint(
                equalTo: homeColumnGuide.leadingAnchor,
                constant: inset + logoInset
            ),
            wordmarkImageView.heightAnchor.constraint(equalToConstant: HomeMetrics.Hero.logoHeight),
            wordmarkImageView.topAnchor.constraint(equalTo: toolbarBackground.topAnchor, constant: logoInset),
            buttonContainer.topAnchor.constraint(
                equalTo: layoutMarginsGuide.topAnchor,
                constant: inset + (toolbar.height - toolbar.button) / 2
            ),
            buttonContainer.trailingAnchor.constraint(
                equalTo: homeColumnGuide.trailingAnchor,
                constant: -(inset + toolbar.paddingHorizontal)
            ),
            bottomAnchor.constraint(equalTo: toolbarBackground.bottomAnchor, constant: 8),
        ]
        NSLayoutConstraint.activate(classicConstraints)

        productChipLabel.addGestureRecognizer(
            UITapGestureRecognizer(target: self, action: #selector(handleProductChipTap))
        )

        applyProductBadge()
        applyTone()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    /// What a tap on the product chip opens. Set by the container, which owns
    /// the presentation.
    var onProductChipTap: (() -> Void)?

    @objc private func handleProductChipTap() {
        onProductChipTap?()
    }

    /// Side by side at the usual text sizes. At the accessibility sizes the
    /// time left kept its width and cut the device name to "Gerätename: Wa…",
    /// so there each takes a line of its own.
    private func applyDeviceInfoAxis() {
        let stacked = traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        deviceInfoHolder.axis = stacked ? .vertical : .horizontal
        deviceInfoHolder.alignment = stacked ? .leading : .fill
    }

    override func layoutSubviews() {
        // The window decides whether the home splits; the header follows it before laying out.
        let split =
            homeTheme != nil
            && superview.map { HomeLayout.isSplit(width: $0.bounds.width, height: $0.bounds.height) } == true
        if split != splitColumn.first?.isActive {
            NSLayoutConstraint.deactivate(split ? centredColumn : splitColumn)
            NSLayoutConstraint.activate(split ? splitColumn : centredColumn)
        }
        super.layoutSubviews()

        borderLayer.frame = CGRect(x: 0, y: frame.maxY - 1, width: frame.width, height: 1)
    }

    func update(configuration: RootConfiguration) {
        deviceName = configuration.deviceName
        timeLeft = configuration.expiry
        isAccountButtonHidden = !configuration.showsAccountButton
    }
}

/// The home toolbar's pill: a blurred glass of the page colour with a hairline
/// inset, a dark glass in the dark theme and a paper one in the light theme
/// (desktop `HomeHeader`'s `StyledToolbar`). The shadow lives on this view and
/// the clipped glass inside it, since a clipping layer cannot cast one.
final class HomeToolbarBackgroundView: UIView {
    /// The toolbar's glass, or the notice's: a denser fill under its own deeper drop
    /// (`0 8px 24px -10px homeNoticeShadow`).
    enum Surface {
        case toolbar
        case notice
    }

    private let blurView = UIVisualEffectView(effect: nil)
    private let tintView = UIView()
    private let radius: CGFloat
    private let surface: Surface

    init(radius: CGFloat = HomeMetrics.Toolbar.radius, surface: Surface = .toolbar) {
        self.radius = radius
        self.surface = surface
        super.init(frame: .zero)
        isHidden = true
        isUserInteractionEnabled = false
        blurView.layer.cornerRadius = radius
        blurView.layer.cornerCurve = .continuous
        blurView.clipsToBounds = true
        tintView.layer.cornerRadius = radius
        tintView.layer.cornerCurve = .continuous
        tintView.layer.borderWidth = 1
        layer.shadowOffset = CGSize(width: 0, height: surface == .notice ? 8 : 4)
        layer.shadowRadius = surface == .notice ? 12 : 5
        layer.shadowOpacity = 1
        [blurView, tintView].forEach { addSubview($0) }
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func apply(theme: WarrenTheme) {
        let palette = ConnectSurfacePalette(theme: theme)
        blurView.effect = UIBlurEffect(
            style: theme == .dark ? .systemUltraThinMaterialDark : .systemUltraThinMaterialLight
        )
        switch surface {
        case .toolbar:
            tintView.backgroundColor = palette.uiColor(.homeToolbar)
            tintView.layer.borderColor = palette.uiColor(.homeToolbarLine).cgColor
            layer.shadowColor = palette.uiColor(.homeToolbarShadow).cgColor
        case .notice:
            tintView.backgroundColor = palette.uiColor(.homeNotice)
            tintView.layer.borderColor = palette.uiColor(.homeNoticeLine).cgColor
            layer.shadowColor = palette.uiColor(.homeNoticeShadow).cgColor
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        blurView.frame = bounds
        tintView.frame = bounds
        // The CSS spread: the toolbar's drop is pulled in by 3, the notice's by 10.
        let spread: CGFloat = surface == .notice ? 10 : 3
        let shadowShape = UIBezierPath(roundedRect: bounds.insetBy(dx: spread, dy: spread), cornerRadius: radius)
        layer.shadowPath = shadowShape.cgPath
    }
}

/// The mockup's unread dot (desktop `ToolbarBadge`): an 8 point disc of the badge colour ringed in
/// the toolbar's glass, so it detaches from the glyph under it. The view is the ring's box.
final class ToolbarDotView: UIView {
    private let ring = HomeMetrics.Toolbar.badgeRing
    private let dot = UIView()

    /// The disc, in this view's bounds.
    var dotFrame: CGRect { dot.frame }
    var dotColor: UIColor? { dot.backgroundColor }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        let side = HomeMetrics.Toolbar.badge + 2 * ring
        layer.cornerRadius = side / 2
        dot.layer.cornerRadius = HomeMetrics.Toolbar.badge / 2
        addConstrainedSubviews([dot]) {
            widthAnchor.constraint(equalToConstant: side)
            heightAnchor.constraint(equalToConstant: side)
            dot.centerXAnchor.constraint(equalTo: centerXAnchor)
            dot.centerYAnchor.constraint(equalTo: centerYAnchor)
            dot.widthAnchor.constraint(equalToConstant: HomeMetrics.Toolbar.badge)
            dot.heightAnchor.constraint(equalToConstant: HomeMetrics.Toolbar.badge)
        }
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func apply(theme: WarrenTheme) {
        let palette = ConnectSurfacePalette(theme: theme)
        backgroundColor = palette.uiColor(.homeBadgeRing)
        dot.backgroundColor = palette.uiColor(.homeBadge)
    }
}

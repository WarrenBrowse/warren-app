//
//  HeaderBarViewTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import UIKit
import XCTest

@testable import WarrenRustRuntime
@testable import WarrenVPN

/// The header is the only place inside the app that can say which product this
/// install is: the home screen icon is out of sight once the app is open, and
/// the status-bar VPN chip is drawn by the system with no app-supplied content.
final class HeaderBarViewTests: XCTestCase {
    func testTheChipCarriesTheMarkerOfTheCompiledEnvironment() {
        let header = HeaderBarView(frame: .zero)

        XCTAssertEqual(header.productChipLabel.text, WarrenProductAnchors.current.environmentBadge)
        XCTAssertEqual(header.productChipLabel.isHidden, WarrenProductAnchors.current.isProd)
    }

    func testAMarkedBuildShowsTheChipAndProdShowsNothing() {
        let header = HeaderBarView(frame: .zero)

        header.productBadge = "BETA"
        XCTAssertEqual(header.productChipLabel.text, "BETA")
        XCTAssertFalse(header.productChipLabel.isHidden)

        header.productBadge = nil
        XCTAssertNil(header.productChipLabel.text)
        XCTAssertTrue(header.productChipLabel.isHidden)
    }

    /// The chip says what the home footer's beta mark says, in the user's
    /// language, as the Android and desktop beta marks do: "BÊTA" in French.
    func testTheChipIsTranslatedLikeTheFooterMark() throws {
        let french = try XCTUnwrap(
            Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        let header = HeaderBarView(frame: .zero)

        header.localizationBundle = french
        header.productBadge = "BETA"

        XCTAssertEqual(header.productChipLabel.text, "BÊTA")
        XCTAssertEqual(
            header.productChipLabel.text,
            french.localizedString(forKey: "BETA", value: nil, table: nil)
        )
    }

    /// `applyTone()` re-tints the whole header when it moves from the charcoal
    /// bar to the bright scenery sky. A chip left out of it keeps one tone's
    /// edge colour and dissolves into the other backdrop, which is exactly the
    /// connect screen.
    func testTheChipIsRetintedWithTheRestOfTheHeader() throws {
        let header = HeaderBarView(frame: .zero)
        header.productBadge = "BETA"

        header.tone = .light
        let overCharcoal = try XCTUnwrap(header.productChipLabel.layer.borderColor)
        header.tone = .dark
        let overScenery = try XCTUnwrap(header.productChipLabel.layer.borderColor)

        XCTAssertNotEqual(overCharcoal, overScenery)
        // The fill stays the brand amber in both tones: it is the same signal
        // the badged app icon carries.
        XCTAssertEqual(header.productChipLabel.backgroundColor, UIColor.Warren.yellow)
    }

    /// The connect screen names a marked build in its own banner, so the
    /// header there holds the chip back, and gives it back everywhere else.
    func testAScreenWithItsOwnBannerHoldsTheChipBack() {
        let header = HeaderBarView(frame: .zero)
        header.productBadge = "BETA"

        header.isProductChipSuppressed = true
        XCTAssertTrue(header.productChipLabel.isHidden)
        XCTAssertFalse(header.productChipLabel.isAccessibilityElement)
        XCTAssertFalse(header.productChipLabel.isUserInteractionEnabled)

        header.isProductChipSuppressed = false
        XCTAssertFalse(header.productChipLabel.isHidden)
        XCTAssertTrue(header.productChipLabel.isAccessibilityElement)
    }

    // MARK: - The forum slot

    /// The slot carries the bell, the lifebuoy or nothing, and the badge only
    /// ever rides the bell: a count over the lifebuoy would promise activity
    /// to a wallet that has no forum account to have any.
    func testTheForumSlotShowsOnlyWhatThePairAllows() {
        let header = HeaderBarView(frame: .zero)
        header.forumUnread = 3

        header.forumSlot = .none
        XCTAssertTrue(header.forumButton.isHidden)
        XCTAssertTrue(header.forumBadgeLabel.isHidden)

        header.forumSlot = .community
        XCTAssertFalse(header.forumButton.isHidden)
        XCTAssertTrue(header.forumBadgeLabel.isHidden)

        header.forumSlot = .activity
        XCTAssertFalse(header.forumButton.isHidden)
        XCTAssertFalse(header.forumBadgeLabel.isHidden)
        XCTAssertEqual(header.forumBadgeLabel.text, "3")
    }

    /// An empty badge would invite a click into a panel with nothing in it.
    func testAnEmptyCountShowsNoBadge() {
        let header = HeaderBarView(frame: .zero)
        header.forumSlot = .activity

        header.forumUnread = 0
        XCTAssertTrue(header.forumBadgeLabel.isHidden)

        header.forumUnread = 1
        XCTAssertFalse(header.forumBadgeLabel.isHidden)
    }

    /// The badge saturates rather than growing, on the rule
    /// `fixtures/client-rules/forum_activity.json` pins for all three clients.
    func testTheBadgeSaturatesRatherThanGrowing() {
        let header = HeaderBarView(frame: .zero)
        header.forumSlot = .activity

        header.forumUnread = warrenUnreadSaturated
        XCTAssertEqual(header.forumBadgeLabel.text, "15+")
    }

    /// What is drawn and what VoiceOver reads come from the same two facts,
    /// so a count on screen is always a count spoken.
    func testTheSpokenLabelFollowsTheSlotAndTheCount() throws {
        let header = HeaderBarView(frame: .zero)

        header.forumSlot = .community
        let lifebuoy = try XCTUnwrap(header.forumButton.accessibilityLabel)

        header.forumSlot = .activity
        header.forumUnread = 0
        let quiet = try XCTUnwrap(header.forumButton.accessibilityLabel)

        header.forumUnread = 4
        let waiting = try XCTUnwrap(header.forumButton.accessibilityLabel)

        XCTAssertNotEqual(lifebuoy, quiet)
        XCTAssertNotEqual(quiet, waiting)
        XCTAssertTrue(waiting.contains("4"), waiting)
    }

    /// The forum glyph rides the same two backdrops as the rest of the header,
    /// so it is re-tinted with them rather than fixed at init.
    func testTheForumGlyphIsRetintedWithTheRestOfTheHeader() throws {
        let header = HeaderBarView(frame: .zero)
        header.forumSlot = .activity

        header.tone = .light
        let overCharcoal = try XCTUnwrap(header.forumButton.image(for: .normal))
        header.tone = .dark
        let overScenery = try XCTUnwrap(header.forumButton.image(for: .normal))

        XCTAssertNotEqual(overCharcoal, overScenery)
    }

    /// On the home the header floats a toolbar pill of 38 point buttons over
    /// the art and ends just under it, and every other screen gets the classic
    /// bar back.
    func testTheHomeFloatsTheToolbarAndGivesTheBarBackElsewhere() {
        let header = HeaderBarView(frame: CGRect(x: 0, y: 0, width: 402, height: 200))
        let height = { (button: UIButton) in
            button.constraints.first { $0.firstAttribute == .height && $0.secondItem == nil }?.constant
        }

        header.homeTheme = .dark
        XCTAssertEqual(height(header.settingsButton), HomeMetrics.Toolbar.button)
        header.layoutIfNeeded()
        let homeHeight = header.systemLayoutSizeFitting(UIView.layoutFittingCompressedSize).height
        XCTAssertEqual(
            homeHeight, HomeMetrics.Hero.headerInset + HomeMetrics.Toolbar.height + 8, accuracy: 0.5)

        header.homeTheme = nil
        XCTAssertEqual(height(header.settingsButton), UIMetrics.Button.barButtonSize)
    }

    /// The toolbar's glyphs take the opposite tone of its glass in each theme.
    func testTheHomeGlyphsFollowTheTheme() throws {
        let header = HeaderBarView(frame: .zero)
        header.homeTheme = .dark
        let onDarkGlass = try XCTUnwrap(header.settingsButton.image(for: .normal))
        header.homeTheme = .light
        let onPaperGlass = try XCTUnwrap(header.settingsButton.image(for: .normal))
        XCTAssertNotEqual(onDarkGlass, onPaperGlass)
    }

    /// On the home a pressed or focused toolbar button tints its 38 point square with the text
    /// colour at 12% rather than ringing it (desktop `HomeHeader`).
    func testAHomeToolbarButtonTintsItsSquareRatherThanRingingIt() throws {
        let header = HeaderBarView(frame: .zero)
        header.homeTheme = .dark
        let button = header.accountButton

        XCTAssertNil(button.focusEffect)
        XCTAssertNil(button.backgroundColor)
        button.isHighlighted = true
        let tint = try XCTUnwrap(button.backgroundColor)
        XCTAssertEqual(
            tint, ConnectSurfacePalette(theme: .dark).uiColor(.homeText).withAlphaComponent(0.12))
        button.isHighlighted = false
        XCTAssertNil(button.backgroundColor)
    }

    // MARK: - The home toolbar after the 380x620 mockup

    /// On the home the unread count is the mockup's dot, not a number, and it goes with the count.
    func testOnTheHomeUnreadForumActivityIsADot() {
        let header = HeaderBarView(frame: .zero)
        header.homeTheme = .dark
        header.forumSlot = .activity

        header.forumUnread = 3
        XCTAssertFalse(header.forumDotView.isHidden)
        XCTAssertTrue(header.forumBadgeLabel.isHidden)

        header.forumUnread = 0
        XCTAssertTrue(header.forumDotView.isHidden)
    }

    /// The settings upgrade mark is the same dot on the home.
    func testOnTheHomeTheSettingsMarkIsTheSameDot() {
        let header = HeaderBarView(frame: .zero)
        header.homeTheme = .dark
        XCTAssertTrue(header.settingsDotView.isHidden)
        header.breadcrumb = .warning(.root)
        XCTAssertFalse(header.settingsDotView.isHidden)
        header.homeTheme = nil
        XCTAssertTrue(header.settingsDotView.isHidden)
    }

    /// The 8 point dot sits 7 points in from the button's top right corner, in the badge colour.
    func testTheDotSitsInTheButtonsCorner() throws {
        let header = HeaderBarView(frame: CGRect(x: 0, y: 0, width: 402, height: 200))
        header.homeTheme = .dark
        header.forumSlot = .activity
        header.forumUnread = 2
        header.layoutIfNeeded()
        let dot = header.forumDotView.convert(header.forumDotView.dotFrame, to: header.forumButton)
        XCTAssertEqual(dot.width, HomeMetrics.Toolbar.badge)
        XCTAssertEqual(dot.minY, HomeMetrics.Toolbar.badgeInset, accuracy: 0.01)
        XCTAssertEqual(header.forumButton.bounds.maxX - dot.maxX, HomeMetrics.Toolbar.badgeInset, accuracy: 0.01)
        XCTAssertEqual(
            header.forumDotView.dotColor, ConnectSurfacePalette(theme: .dark).uiColor(.homeBadge))
    }

    /// The wordmark is 37 high, 6 inside the toolbar row's corner: x 20, y 20 on the mockup frame.
    func testTheWordmarkSitsInTheToolbarRow() {
        // The home header is the toolbar row and the 8 points under it.
        let header = HeaderBarView(frame: CGRect(x: 0, y: 0, width: 380, height: 70))
        header.homeTheme = .dark
        header.layoutIfNeeded()
        let wordmark = header.wordmarkFrame
        XCTAssertEqual(wordmark.height, HomeMetrics.Hero.logoHeight, accuracy: 0.01)
        XCTAssertEqual(wordmark.minX, 20, accuracy: 0.01)
        XCTAssertEqual(wordmark.minY, 20, accuracy: 0.01)
    }

    /// On a wide screen the wordmark and the toolbar keep the centred 480 point column.
    func testOnAWideScreenTheHeaderKeepsTheColumn() {
        let header = HeaderBarView(frame: CGRect(x: 0, y: 0, width: 1024, height: 70))
        header.homeTheme = .dark
        header.layoutIfNeeded()
        let column = (1024 - HomeMetrics.maxColumnWidth) / 2
        XCTAssertEqual(header.wordmarkFrame.minX, column + 20, accuracy: 0.01)
        XCTAssertEqual(header.toolbarFrame.maxX, 1024 - column - HomeMetrics.Hero.headerInset, accuracy: 0.01)
    }

    /// Split, the header and the banners hang over the hero, the left half of the window.
    func testInASplitTheHeaderKeepsToTheHero() {
        let window = UIView(frame: CGRect(x: 0, y: 0, width: 844, height: 390))
        let header = HeaderBarView(frame: CGRect(x: 0, y: 0, width: 844, height: 70))
        window.addSubview(header)
        header.homeTheme = .dark
        header.setNeedsLayout()
        header.layoutIfNeeded()
        header.layoutIfNeeded()
        XCTAssertEqual(header.wordmarkFrame.minX, 20, accuracy: 0.01)
        XCTAssertEqual(header.toolbarFrame.maxX, 422 - HomeMetrics.Hero.headerInset, accuracy: 0.01)
    }

    /// At the accessibility text sizes the device name and the time left
    /// cannot share a line: the time left kept its width and cut the name to
    /// "Gerätename: Wa…". There each takes a line of its own and wraps rather
    /// than losing words.
    @MainActor
    func testAtTheLargestTextTheDeviceNameAndTimeLeftAreNeverCut() throws {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraExtraExtraLarge
        let header = HeaderBarView(frame: .zero)
        header.translatesAutoresizingMaskIntoConstraints = false
        window.addSubview(header)
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: window.topAnchor),
            header.leadingAnchor.constraint(equalTo: window.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: window.trailingAnchor),
        ])
        header.update(
            configuration: RootConfiguration(
                deviceName: "Agile Hare",
                expiry: Date().addingTimeInterval(23 * 86_400),
                showsAccountButton: true
            )
        )
        window.isHidden = false
        window.layoutIfNeeded()

        // The height the whole text needs at the label's width, wrapped at
        // words: more than the label has means the label cut it.
        for label in [header.deviceNameLabel, header.timeLeftLabel] {
            let text = try XCTUnwrap(label.text) as NSString
            let whole = text.boundingRect(
                with: CGSize(width: label.bounds.width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin],
                attributes: [.font: label.font as Any],
                context: nil
            )
            XCTAssertLessThanOrEqual(whole.height, label.bounds.height + 0.5, "cut: \(text)")
        }
        window.isHidden = true
    }
}

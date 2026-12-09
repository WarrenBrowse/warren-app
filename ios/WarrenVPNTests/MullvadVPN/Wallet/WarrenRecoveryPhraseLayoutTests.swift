//
//  WarrenRecoveryPhraseLayoutTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import SwiftUI
import UIKit
import XCTest

@testable import WarrenVPN

/// Phrases of words from the BIP39 English list, each of eight letters, the
/// longest the list has: the widest phrases a screen ever holds, and words
/// the import screen accepts one by one (no checksum is asked of them).
private enum TestPhrase {
    static let twentyFour =
        "abstract umbrella accident acoustic announce artefact attitude bachelor "
        + "broccoli business category champion cinnamon congress consider convince "
        + "cupboard daughter december decorate dinosaur discover envelope evidence"
    static let twelve = twentyFour.split(separator: " ").prefix(12).joined(separator: " ")
}

/// A recovery phrase has 12 or 24 words, the length its wallet was created
/// on, so the screens that show a phrase and the one that takes it are
/// measured at both lengths, on the width of the smallest iPhone the app runs
/// on.
@MainActor
final class WarrenRecoveryPhraseLayoutTests: XCTestCase {
    /// What a phrase gets of a 375 pt screen: the onboarding step keeps 24 pt
    /// margins, the creation and reveal screens 16 pt.
    private static let widths: [CGFloat] = [327, 343]

    private let allTextSizes = DynamicTypeSize.allCases

    func testNoWordOfTheGridWrapsAtAnyTextSize() {
        var wrapped: [String] = []
        for width in Self.widths {
            for textSize in allTextSizes {
                let rows = rowCount(of: TestPhrase.twentyFour, width: width, textSize: textSize)
                // Three, two or one column of 24 words. A word broken over two
                // lines makes its row taller, and the count stops being whole.
                if ![8, 12, 24].contains(where: { abs(rows - $0) < 0.15 }) {
                    wrapped.append("\(Int(width)) pt, \(textSize): \(rows) rows")
                }
            }
        }
        XCTAssertEqual(wrapped, [], "the longest words do not fit their cell")
    }

    /// Twice the words on the same screen: at the text size the system ships
    /// with, a 24-word phrase is eight rows of three, short enough to be read
    /// whole without scrolling.
    func testBothLengthsTakeRowsOfThreeOnTheSmallestIPhone() {
        for width in Self.widths {
            XCTAssertEqual(rowCount(of: TestPhrase.twelve, width: width, textSize: .large), 4, accuracy: 0.15)
            XCTAssertEqual(rowCount(of: TestPhrase.twentyFour, width: width, textSize: .large), 8, accuracy: 0.15)
        }
    }

    func testTheGridTakesAsManyColumnsAsHoldTheWidestWordAndThreeAtMost() {
        let spacing = WarrenMnemonicGridLayout.spacing
        XCTAssertEqual(WarrenMnemonicGridLayout.columns(availableWidth: 300 + 2 * spacing, chipWidth: 100), 3)
        XCTAssertEqual(WarrenMnemonicGridLayout.columns(availableWidth: 299 + 2 * spacing, chipWidth: 100), 2)
        XCTAssertEqual(WarrenMnemonicGridLayout.columns(availableWidth: 199 + spacing, chipWidth: 100), 1)
        // A chip wider than the screen still gets its column: the word wraps
        // there, it is not dropped.
        XCTAssertEqual(WarrenMnemonicGridLayout.columns(availableWidth: 80, chipWidth: 100), 1)
        XCTAssertEqual(WarrenMnemonicGridLayout.columns(availableWidth: 2000, chipWidth: 100), 3)
    }

    /// The field grows with the phrase, so the 24 words of a pasted phrase
    /// are all in view for a last look before they are sent.
    func testTheImportFieldShowsAWholeTwentyFourWordPhrase() {
        for textSize in [DynamicTypeSize.large, .xxxLarge] {
            let width: CGFloat = 343
            let category = UIContentSizeCategory(textSize)
            let font = UIFontMetrics(forTextStyle: .body).scaledFont(
                for: UIFont(name: WarrenFontFace.monoRegular.rawValue, size: 17) ?? .systemFont(ofSize: 17),
                compatibleWith: UITraitCollection(preferredContentSizeCategory: category))
            let text = (TestPhrase.twentyFour as NSString).boundingRect(
                with: CGSize(width: width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading],
                attributes: [.font: font],
                context: nil)

            let empty = idealHeight(
                of: WarrenMnemonicPhraseField(text: .constant("")), width: width, textSize: textSize)
            let full = idealHeight(
                of: WarrenMnemonicPhraseField(text: .constant(TestPhrase.twentyFour)), width: width,
                textSize: textSize)

            XCTAssertGreaterThanOrEqual(full, ceil(text.height), "\(textSize): the field is shorter than its phrase")
            XCTAssertLessThan(empty, full, "\(textSize): the field does not grow with the phrase")
        }
    }

    /// German writes "recovery phrase" as one word of 24 letters, wider than
    /// the smallest iPhone at the title size, and a text view cuts such a word
    /// where its line ends: three lines, the last one a single letter. Set
    /// smaller, the title holds on the two lines its two words take, wherever
    /// a size no smaller than the text under it holds that word.
    func testATitleIsSetSmallerRatherThanCutInsideAWord() {
        var cut: [String] = []
        var measured = 0
        for width in Self.widths {
            for textSize in allTextSizes {
                let floor = WarrenTitleFit.sizes(for: textSize).last ?? 0
                guard
                    WarrenTitleFit.widestWord(of: "Wiederherstellungsphrase", size: floor, textSize: textSize)
                        <= width
                else { continue }
                measured += 1
                let line = idealHeight(of: WarrenWholeWordTitle(text: "Ihre"), width: width, textSize: textSize)
                let title = idealHeight(
                    of: WarrenWholeWordTitle(text: "Ihre Wiederherstellungsphrase"), width: width, textSize: textSize)
                if title > 2 * line + 0.5 {
                    cut.append("\(Int(width)) pt, \(textSize): \(title / line) lines")
                }
            }
        }
        XCTAssertGreaterThan(measured, 10, "the title was measured at \(measured) sizes only")
        XCTAssertEqual(cut, [], "the title is cut inside a word")
    }

    /// A title is a heading: shrinking it below the text under it, as the
    /// largest text sizes once did to hold a German word, reads upside down.
    /// It shrinks down to the size of that text and no further; a word that
    /// still does not hold breaks at its hyphenation points.
    func testATitleIsNeverSetSmallerThanTheTextUnderIt() {
        var tooSmall: [String] = []
        for textSize in allTextSizes {
            let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(textSize))
            let body = UIFontMetrics(forTextStyle: .body).scaledValue(
                for: UIFont.defaultSize(of: .body), compatibleWith: traits)
            let sizes = WarrenTitleFit.sizes(for: textSize)
            XCTAssertEqual(
                sizes.first, WarrenTitleFit.sizes.first, "\(textSize): the title does not start at its own size")
            for size in sizes {
                let scaled = UIFontMetrics(forTextStyle: .title1).scaledValue(for: size, compatibleWith: traits)
                if scaled < body - 0.5 {
                    tooSmall.append("\(textSize): \(size) pt reads \(Int(scaled)) pt under \(Int(body)) pt text")
                }
            }
        }
        XCTAssertEqual(tooSmall, [], "a title is set smaller than the text under it")
    }

    /// A word wider than its line breaks where its language allows, and only
    /// there: "Wiederherstellungsphrase" between its syllables, never inside
    /// one, and the text reads the same once the break points are taken out.
    func testALongWordBreaksOnlyWhereItsLanguageAllows() {
        let title = "Ihre Wiederherstellungsphrase"
        let marked = WarrenHyphenation.softHyphenated(title, locale: Locale(identifier: "de"))

        XCTAssertEqual(marked.replacingOccurrences(of: WarrenHyphenation.softHyphen, with: ""), title)
        let pieces = marked.components(separatedBy: WarrenHyphenation.softHyphen)
        XCTAssertGreaterThan(pieces.count, 2, "\(title) has no break point")
        var allowed = Set<Int>()
        var offset = 0
        for syllable in ["Ihre Wie", "der", "her", "stel", "lungs", "phra", "se"] {
            offset += syllable.count
            allowed.insert(offset)
        }
        offset = 0
        for piece in pieces.dropLast() {
            offset += piece.count
            XCTAssertTrue(allowed.contains(offset), "a break inside a syllable after \(offset) letters: \(pieces)")
        }
    }

    /// A language the system has no hyphenation rules for is left as it is:
    /// its text breaks between words as before.
    func testALanguageWithoutHyphenationRulesIsLeftAlone() {
        let arabic = "عبارة الاسترداد الخاصة بك"
        XCTAssertEqual(WarrenHyphenation.softHyphenated(arabic, locale: Locale(identifier: "ar")), arabic)
    }

    /// The name is kept whole in every language: a compound written with it
    /// breaks at its own hyphen.
    func testTheNameWarrenIsNeverBroken() {
        for language in Self.languagesThatWriteLongWords {
            for text in ["Ihre Warren-Wallet", "Warren verwendet", "votre portefeuille Warren"] {
                let marked = WarrenHyphenation.softHyphenated(text, locale: Locale(identifier: language))
                XCTAssertTrue(marked.contains("Warren"), "\(language) breaks the name in \(marked.debugDescription)")
            }
        }
    }

    /// The screens are measured, and shot, with phrases the import screen
    /// takes: a word outside the list would show the message that names it.
    func testThePhrasesMeasuredAreMadeOfPhraseWords() {
        for word in TestPhrase.twentyFour.split(separator: " ") {
            XCTAssertTrue(WarrenMnemonicText.isPhraseWord(String(word)), "\(word) is not a BIP39 word")
        }
    }

    /// Turkish has no system dictionary; its words break between syllables.
    func testTurkishBreaksBetweenItsSyllables() {
        let expected = [
            "Kaydettiğinizden": "Kay-det-ti-ği-niz-den",
            "program": "prog-ram",
            "saat": "sa-at",
            "Ayarlar'dan": "Ayar-lar'dan",
            "okul": "okul",
            "İlişkilendirmesini": "İliş-ki-len-dir-me-si-ni",
        ]
        for (word, syllables) in expected {
            let marked = WarrenHyphenation.softHyphenated(word, locale: Locale(identifier: "tr"))
            XCTAssertEqual(marked.replacingOccurrences(of: WarrenHyphenation.softHyphen, with: "-"), syllables)
        }
    }

    /// No word of the phrase screens is cut where its line happens to end. At
    /// the largest text size, on the smallest iPhone, every word of every
    /// language that writes long words breaks at its hyphenation points into
    /// pieces that each hold on a line: in bold at the body size, the face of
    /// the actions and the size a title comes down to before it breaks a word,
    /// and in the large title face for the titles of the onboarding steps,
    /// which keep their size.
    func testEveryWordOfThePhraseScreensHoldsItsLineOnceHyphenated() throws {
        var cut: [String] = []
        var measuredWords = 0
        let body = Self.boldFont(scaledAs: .body, size: UIFont.defaultSize(of: .body))
        for table in ["Wallet", "Onboarding"] {
            for (key, localizations) in try WarrenStringCatalog.load(table: table) {
                measuredWords += pieces(of: key, localizations, wider: body, in: table, into: &cut)
            }
        }
        let largeTitle = Self.boldFont(scaledAs: .largeTitle, size: UIFont.defaultSize(of: .largeTitle))
        let onboarding = try WarrenStringCatalog.load(table: "Onboarding")
        for key in Self.onboardingStepTitles {
            let localizations = try XCTUnwrap(onboarding[key], "no step title \(key)")
            _ = pieces(of: key, localizations, wider: largeTitle, in: "Onboarding title", into: &cut)
        }
        XCTAssertGreaterThan(measuredWords, 1000, "only \(measuredWords) words reached this reader")
        XCTAssertEqual(cut, [], "\(cut.count) words are wider than the line and have no break point that holds")
    }

    private static let onboardingStepTitles = [
        "Welcome to Warren VPN", "Your Warren wallet", "Your subscription", "Your beta access", "Privacy preferences",
        "All set",
    ]

    private static func boldFont(scaledAs style: UIFont.TextStyle, size: CGFloat) -> UIFont {
        let face = UIFont(name: WarrenFontFace.bold.rawValue, size: size) ?? .boldSystemFont(ofSize: size)
        return UIFontMetrics(forTextStyle: style).scaledFont(
            for: face,
            compatibleWith: UITraitCollection(preferredContentSizeCategory: .accessibilityExtraExtraExtraLarge))
    }

    /// Counts the words of `key` in every language that writes long words, and
    /// adds to `cut` each piece between break points that `font` sets wider
    /// than the line of the smallest iPhone.
    private func pieces(
        of key: String, _ localizations: [String: String], wider font: UIFont, in place: String,
        into cut: inout [String]
    ) -> Int {
        let hyphen = ceil(("-" as NSString).size(withAttributes: [.font: font]).width)
        var words = 0
        for language in Self.languagesThatWriteLongWords {
            let text = language == "en" ? key : (localizations[language] ?? key)
            let marked = WarrenHyphenation.softHyphenated(text, locale: Locale(identifier: language))
            for word in marked.split(whereSeparator: \.isWhitespace) {
                words += 1
                // A line also breaks after a hyphen the word is written
                // with, as in "Warren-Konto".
                let pieces = word.components(separatedBy: WarrenHyphenation.softHyphen)
                    .flatMap { $0.split(separator: "-", omittingEmptySubsequences: true) }
                for piece in pieces {
                    let needed = ceil((piece as NSString).size(withAttributes: [.font: font]).width) + hyphen
                    if needed > Self.widths[0] {
                        cut.append("\(language) \(place): \(piece) needs \(Int(needed)) pt")
                    }
                }
            }
        }
        return words
    }

    /// The languages written with spaces between long words. The others break
    /// between any two characters (Chinese, Japanese, Thai, Burmese) or
    /// write words that hold on a line (Arabic, Persian, Korean).
    private static let languagesThatWriteLongWords = [
        "da", "de", "en", "es", "fi", "fr", "it", "nb", "nl", "pl", "pt", "ro", "ru", "sv", "tr", "uk",
    ]

    /// The chooser is the door to these screens. Its title and its two
    /// choices are taller than a small screen at the accessibility text
    /// sizes, and a screen that does not scroll cuts each of them short.
    func testTheChooserScrollsWhereItsChoicesAreTallerThanTheScreen() async throws {
        let shipped = try await chooserOverflow(textSize: .large)
        XCTAssertLessThanOrEqual(shipped, 1, "the chooser scrolls at the text size the system ships with")

        let largest = try await chooserOverflow(textSize: .accessibilityExtraExtraExtraLarge)
        XCTAssertGreaterThan(largest, 1, "the chooser holds its choices to the height of the screen")
    }

    // MARK: - Measuring

    /// How much taller than its screen the chooser's content is, on the
    /// smallest iPhone the app runs on.
    private func chooserOverflow(textSize: UIContentSizeCategory) async throws -> CGFloat {
        let coordinator = WarrenWalletLoginCoordinator()
        coordinator.start(animated: false)
        let scene = try XCTUnwrap(
            UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: 375, height: 667)
        window.traitOverrides.preferredContentSizeCategory = textSize
        window.rootViewController = coordinator.navigationController
        window.makeKeyAndVisible()
        defer { window.isHidden = true }

        try await Task.sleep(for: .milliseconds(600))
        let scrolling = try XCTUnwrap(
            window.firstDescendant(of: UIScrollView.self), "the chooser does not scroll")
        return scrolling.contentSize.height - scrolling.bounds.height
    }

    /// The rows the grid lays a phrase in, read off its height against a row
    /// that cannot wrap: a grid of one word of one letter. Each height is
    /// rounded to the pixel, hence the tolerance its callers leave.
    private func rowCount(of phrase: String, width: CGFloat, textSize: DynamicTypeSize) -> CGFloat {
        let spacing = WarrenMnemonicGridLayout.spacing
        let row = idealHeight(of: WarrenMnemonicGrid(mnemonic: "a"), width: width, textSize: textSize)
        let grid = idealHeight(of: WarrenMnemonicGrid(mnemonic: phrase), width: width, textSize: textSize)
        return (grid + spacing) / (row + spacing)
    }

    /// The height a view takes at `width` when nothing bounds it, as inside
    /// a scroll view.
    private func idealHeight(of view: some View, width: CGFloat, textSize: DynamicTypeSize) -> CGFloat {
        let host = UIHostingController(
            rootView:
                view
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.dynamicTypeSize, textSize))
        return host.sizeThatFits(in: CGSize(width: width, height: 10_000)).height
    }
}

/// Renders the screens that show or take a recovery phrase, at 12 and at 24
/// words, to be looked at by whoever changes their copy or their layout.
/// Opt-in: runs only with `TEST_RUNNER_WARREN_SCREENSHOTS_DIR=<dir>` given to
/// `xcodebuild test`. The text size is `TEST_RUNNER_WARREN_SCREENSHOTS_TEXT_SIZE`
/// (a `UIContentSizeCategory` raw value suffix such as `XXXL`, default `L`).
/// A file is named `<tag>-<screen>-<language>-<length>-<text size>-<device>.png`,
/// the tag and the device given by `TEST_RUNNER_WARREN_SCREENSHOTS_TAG` (say
/// `before` or `after`) and `TEST_RUNNER_WARREN_SCREENSHOTS_DEVICE`.
/// The language is the one the simulator is set to: the CI test plan pins
/// its own, so run this through another plan or a copy of the `.xctestrun`
/// file with no language in it. Run it on the smallest simulator the app
/// supports.
@MainActor
final class WarrenRecoveryPhraseScreenshotTests: XCTestCase {
    private var directory: URL!
    private var language = "en"
    private var sizeName = "L"
    private var tag = "shot"
    private var device = "device"
    private var textSize = UIContentSizeCategory.large
    private var notes: [String] = []

    override func setUpWithError() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let path = environment["WARREN_SCREENSHOTS_DIR"] else {
            throw XCTSkip("set TEST_RUNNER_WARREN_SCREENSHOTS_DIR to capture the recovery phrase screens")
        }
        directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        sizeName = environment["WARREN_SCREENSHOTS_TEXT_SIZE"] ?? "L"
        textSize = UIContentSizeCategory(rawValue: "UICTContentSizeCategory\(sizeName)")
        tag = environment["WARREN_SCREENSHOTS_TAG"] ?? tag
        device = environment["WARREN_SCREENSHOTS_DEVICE"] ?? device
        language = Bundle.main.preferredLocalizations.first ?? "en"

        // Seen on the simulator with the language given as a launch
        // argument: a host that lays its screens out in German and answers
        // one string table or the other in English. Such a run is refused,
        // never saved under the wrong name.
        for (table, probe) in [("Wallet", "Recovery phrase"), ("Onboarding", "Welcome to Warren")]
        where language != "en" && NSLocalizedString(probe, tableName: table, comment: "") == probe {
            throw HostAnswersInEnglish(language: language, table: table)
        }
    }

    private struct HostAnswersInEnglish: Error {
        let language: String
        let table: String
    }

    override func tearDownWithError() throws {
        guard directory != nil, !notes.isEmpty else { return }
        let log = directory.appendingPathComponent("\(tag)-notes-\(language)-\(sizeName)-\(device).txt")
        let earlier = (try? String(contentsOf: log, encoding: .utf8)) ?? ""
        try (earlier + notes.joined(separator: "\n") + "\n").write(to: log, atomically: true, encoding: .utf8)
    }

    func testCaptureTheChooser() async throws {
        let coordinator = WarrenWalletLoginCoordinator()
        coordinator.start(animated: false)
        try await capture(coordinator.navigationController, "chooser")
    }

    func testCaptureANewPhrase() async throws {
        for (length, phrase) in [(12, TestPhrase.twelve), (24, TestPhrase.twentyFour)] {
            let view = WarrenMnemonicDisplayView(mnemonic: phrase, requiresAcknowledgement: true, onConfirmed: {})
            try await capture(shell(view, cancel: true), "create", length: length)
        }
    }

    func testCaptureTheBackupCheck() async throws {
        let view = WarrenBackupCheckView(
            positions: [1, 11, 23],
            answers: .constant(["umbrella", "boundary", ""]),
            mismatch: .constant(false),
            onContinue: {},
            onBack: {}
        )
        try await capture(shell(view, cancel: true), "check", length: 24)
    }

    func testCaptureTheRevealedPhrase() async throws {
        for (length, phrase) in [(12, TestPhrase.twelve), (24, TestPhrase.twentyFour)] {
            let view = WarrenMnemonicDisplayView(mnemonic: phrase, onConfirmed: {})
            try await capture(shell(view, done: true), "reveal", length: length)
        }
    }

    func testCaptureTheOnboardingReminder() async throws {
        for (length, phrase) in [(12, TestPhrase.twelve), (24, TestPhrase.twentyFour)] {
            let model = OnboardingWizardModel()
            model.mnemonic = phrase
            let host = UIHostingController(
                rootView: OnboardingWalletStepView(model: model, onContinue: {}, onSkip: {}))
            host.view.backgroundColor = .Warren.navy
            host.navigationItem.title = ""
            // The wizard pushes this step, so it carries a back chevron.
            let navigation = UINavigationController(rootViewController: UIViewController())
            navigation.pushViewController(host, animated: false)
            try await capture(navigation, "onboarding", length: length)
        }
    }

    func testCaptureTheImport() async throws {
        for (length, phrase) in [(0, ""), (12, TestPhrase.twelve), (24, TestPhrase.twentyFour)] {
            let navigation = UINavigationController()
            let coordinator = WarrenWalletCoordinator(
                navigationController: navigation,
                interactor: WarrenWalletInteractor(),
                entryPoint: .importExisting)
            coordinator.start(animated: false)
            try await capture(navigation, "import", length: length) { window in
                guard !phrase.isEmpty else { return }
                let field = try XCTUnwrap(window.firstDescendant(of: UITextView.self))
                field.text = phrase
                field.delegate?.textViewDidChange?(field)
            }
        }
    }

    // MARK: - Rendering

    /// The chrome the wallet view controllers give the phrase view: the
    /// hosted view pinned to the safe area under a bar with the way back.
    private func shell(
        _ view: some View,
        title: String = "",
        cancel: Bool = false,
        done: Bool = false
    ) -> UINavigationController {
        let controller = UIViewController()
        controller.view.backgroundColor = .Warren.navy
        controller.title = title
        if cancel {
            controller.navigationItem.leftBarButtonItem = UIBarButtonItem(
                barButtonSystemItem: .cancel, target: nil, action: nil)
        }
        if done {
            controller.navigationItem.rightBarButtonItem = UIBarButtonItem(
                barButtonSystemItem: .done, target: nil, action: nil)
        }
        let hosting = UIHostingController(rootView: AnyView(view))
        hosting.view.backgroundColor = .Warren.navy
        controller.addChild(hosting)
        hosting.view.translatesAutoresizingMaskIntoConstraints = false
        controller.view.addSubview(hosting.view)
        NSLayoutConstraint.activate([
            hosting.view.topAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.topAnchor),
            hosting.view.bottomAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.bottomAnchor),
            hosting.view.leadingAnchor.constraint(equalTo: controller.view.leadingAnchor),
            hosting.view.trailingAnchor.constraint(equalTo: controller.view.trailingAnchor),
        ])
        hosting.didMove(toParent: controller)
        return UINavigationController(rootViewController: controller)
    }

    /// Saves the screen as it opens and, when it scrolls, as it ends, and
    /// notes how much taller than the screen its content is.
    private func capture(
        _ root: UIViewController,
        _ screen: String,
        length: Int? = nil,
        prepare: (UIWindow) throws -> Void = { _ in }
    ) async throws {
        let name = [screen, length.map(String.init)].compactMap { $0 }.joined(separator: "-")
        let scene = try XCTUnwrap(
            UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.frame = scene.screen.bounds
        window.overrideUserInterfaceStyle = .dark
        window.traitOverrides.preferredContentSizeCategory = textSize
        window.rootViewController = root
        window.makeKeyAndVisible()
        defer { window.isHidden = true }

        try await Task.sleep(for: .milliseconds(600))
        try prepare(window)
        try await Task.sleep(for: .milliseconds(600))
        try save(window, screen, length: length)

        let scrolling = window.descendants(of: UIScrollView.self).first {
            !($0 is UITextView) && $0.contentSize.height > $0.bounds.height + 1
        }
        guard let scrolling else {
            notes.append("\(name): fits the screen")
            return
        }
        let overflow = scrolling.contentSize.height - scrolling.bounds.height
        notes.append("\(name): scrolls, content \(Int(overflow)) pt taller than its \(Int(scrolling.bounds.height)) pt")
        scrolling.setContentOffset(
            CGPoint(x: 0, y: overflow + scrolling.adjustedContentInset.bottom), animated: false)
        try await Task.sleep(for: .milliseconds(400))
        try save(window, "\(screen)-end", length: length)
    }

    private func save(_ window: UIWindow, _ screen: String, length: Int?) throws {
        let renderer = UIGraphicsImageRenderer(bounds: window.bounds)
        let image = renderer.image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let name = [tag, screen, language, length.map(String.init), sizeName, device]
            .compactMap { $0 }
            .joined(separator: "-")
        try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name).png"))
    }
}

extension UIView {
    fileprivate func descendants<T: UIView>(of type: T.Type) -> [T] {
        subviews.flatMap { ([$0] as [UIView]).compactMap { $0 as? T } + $0.descendants(of: type) }
    }

    fileprivate func firstDescendant<T: UIView>(of type: T.Type) -> T? {
        descendants(of: type).first
    }
}

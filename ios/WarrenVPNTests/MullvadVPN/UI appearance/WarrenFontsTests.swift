//
//  WarrenFontsTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import CoreText
import SwiftUI
import UIKit
import XCTest

@testable import WarrenVPN

/// The bundled faces load from the app bundle under the names the code asks for, and the sizes
/// built from them keep following Dynamic Type.
final class WarrenFontsTests: XCTestCase {
    func testEveryBundledFaceIsRegistered() {
        for face in WarrenFontFace.allCases {
            XCTAssertNotNil(UIFont(name: face.rawValue, size: 12), "\(face.rawValue) is not in the bundle")
        }
    }

    func testTheNamedStylesAreSetInInstrumentSans() {
        XCTAssertEqual(UIFont.warrenSmall.familyName, "Instrument Sans")
        XCTAssertEqual(UIFont.warrenLarge.fontName, WarrenFontFace.bold.rawValue)
        XCTAssertEqual(UIFont.jetBrainsMono(size: 12).familyName, "JetBrains Mono")
    }

    func testEachWeightTakesTheNearestBundledFace() {
        XCTAssertEqual(WarrenFontFace.sans(.light), .regular)
        XCTAssertEqual(WarrenFontFace.sans(.regular), .regular)
        XCTAssertEqual(WarrenFontFace.sans(.medium), .medium)
        XCTAssertEqual(WarrenFontFace.sans(.semibold), .semibold)
        XCTAssertEqual(WarrenFontFace.sans(.bold), .bold)
        XCTAssertEqual(WarrenFontFace.sans(.black), .bold)
        XCTAssertEqual(WarrenFontFace.mono(.regular), .monoRegular)
        XCTAssertEqual(WarrenFontFace.mono(.semibold), .monoMedium)
    }

    /// A text style's face starts at that style's own size, so at the default content size the
    /// screen keeps the measurements it was designed at.
    func testATextStyleFaceStartsAtThatStylesSize() {
        let base = UITraitCollection(preferredContentSizeCategory: .large)
        XCTAssertEqual(UIFont.defaultSize(of: .footnote), 13)
        XCTAssertEqual(UIFont.defaultSize(of: .largeTitle), 34)
        let footnote = UIFont.instrumentSans(.footnote)
        XCTAssertEqual(footnote.fontName, WarrenFontFace.regular.rawValue)
        XCTAssertEqual(
            UIFontMetrics(forTextStyle: .footnote).scaledValue(for: 13, compatibleWith: base),
            13, accuracy: 0.01)
    }

    // MARK: - Tall scripts

    /// Burmese stacks its marks above and below the letters, and on the account chooser the
    /// marks of one line touched the next: a bundled face keeps its own line height whatever
    /// script the system draws in it. In every language the app ships, the marks its strings
    /// commonly rise and fall to fit between two baselines, in a label, in a SwiftUI text style
    /// and in a SwiftUI text at a size of its own.
    @MainActor
    func testEveryShippedLanguageKeepsItsMarksClearOfTheNextLine() throws {
        let localizations = Bundle.main.localizations.filter { $0 != "Base" }
        XCTAssertGreaterThan(localizations.count, 20)
        let large = UITraitCollection(preferredContentSizeCategory: .large)
        let size = UIFont.defaultSize(of: .body)
        for code in localizations {
            let language = Locale.Language(identifier: code)
            let face = WarrenTextFace.of(language)
            let font = UIFont.warrenText(face, size: size, relativeTo: .body, compatibleWith: large)
            let ink = Self.inkExtent(of: Self.strings(of: code), in: font)
            XCTAssertGreaterThan(ink.count, 100, "\(code): only \(ink.count) strings")
            // Marks may touch within a point: Romanian's circumflex capitals over its commas
            // below do by half a point. Burmese overlapped by four, Thai and Persian by three.
            let needed = ink.above + ink.below - 1
            let message = "\(code) in \(face): \(ink.tallest) rises \(ink.above), \(ink.deepest) falls \(ink.below)"
            XCTAssertGreaterThanOrEqual(Self.uiKitLinePitch(font, language), needed, "label, \(message)")
            XCTAssertGreaterThanOrEqual(
                Self.swiftUILinePitch(language) {
                    AnyView(Text(verbatim: $0).font(.instrumentSans(.body, face: face)))
                },
                needed,
                "text style, \(message)"
            )
            XCTAssertGreaterThanOrEqual(
                Self.swiftUILinePitch(language) {
                    AnyView(Text(verbatim: $0).warrenFont(.sans(size: size, relativeTo: .body, face: face)))
                },
                needed,
                "own size, \(message)"
            )
        }
    }

    /// The system face goes to the languages the system itself lays out taller than English, and
    /// to no other: the languages written in Latin keep the face the design sets.
    @MainActor
    func testTheSystemFaceGoesToTheLanguagesTheSystemSetsTaller() {
        let english = Self.uiKitLinePitch(.preferredFont(forTextStyle: .body), Locale.Language(identifier: "en"))
        for code in Bundle.main.localizations where code != "Base" {
            let language = Locale.Language(identifier: code)
            let pitch = Self.uiKitLinePitch(.preferredFont(forTextStyle: .body), language)
            XCTAssertEqual(
                WarrenTextFace.of(language),
                pitch > english + 0.5 ? .system : .instrumentSans,
                "\(code): the system sets body lines \(pitch) apart, English \(english)"
            )
        }
        for code in ["en", "fr", "de", "ro", "pl", "tr"] {
            XCTAssertEqual(WarrenTextFace.of(Locale.Language(identifier: code)), .instrumentSans, code)
        }
    }

    /// The languages set in the system face are the ones every client sets on taller lines
    /// (`fixtures/client-rules/tall_script_languages.json`, which Android replays too), matched on
    /// the primary subtag whatever region or script follows it.
    func testTheTallScriptLanguagesAreTheSharedOnes() throws {
        let fixture = try ClientRulesFixtures.load("tall_script_languages.json")
        guard let languages = fixture["languages"] as? [String] else {
            throw ClientRulesFixtures.Failure.missingKey("languages")
        }
        XCTAssertEqual(Set(languages), WarrenTextFace.tallScriptLanguages)
        for testCase in try ClientRulesFixtures.cases(fixture, "cases") {
            let tag = try ClientRulesFixtures.string(testCase, "tag")
            guard let tall = testCase["tall"] as? Bool else {
                throw ClientRulesFixtures.Failure.missingKey("tall")
            }
            XCTAssertEqual(
                WarrenTextFace.of(Locale.Language(identifier: tag)), tall ? .system : .instrumentSans, tag)
        }
    }

    /// In the system face a font keeps the size, the weight and the Dynamic Type scaling it asks
    /// for, in UIKit and in SwiftUI at a size of its own.
    @MainActor
    func testTheSystemFaceKeepsSizeWeightAndTextScaling() {
        let large = UITraitCollection(preferredContentSizeCategory: .large)
        let largest = UITraitCollection(preferredContentSizeCategory: .accessibilityExtraExtraExtraLarge)
        let regular = UIFont.warrenText(.system, size: 15, relativeTo: .subheadline, compatibleWith: large)
        let semibold = UIFont.warrenText(
            .system, size: 15, weight: .semibold, relativeTo: .subheadline, compatibleWith: large)
        let scaled = UIFont.warrenText(.system, size: 15, relativeTo: .subheadline, compatibleWith: largest)
        XCTAssertEqual(regular.pointSize, 15, accuracy: 0.01)
        XCTAssertNotEqual(regular.familyName, "Instrument Sans")
        XCTAssertEqual(
            (semibold.fontDescriptor.object(forKey: .traits) as? [UIFontDescriptor.TraitKey: Any])?[.weight]
                as? CGFloat,
            UIFont.Weight.semibold.rawValue
        )
        XCTAssertGreaterThan(scaled.pointSize, 15 * 1.5)

        func height(_ dynamicTypeSize: DynamicTypeSize) -> CGFloat {
            UIHostingController(
                rootView: Text(verbatim: "Warren")
                    .warrenFont(.sans(size: 15, relativeTo: .subheadline, face: .system))
                    .environment(\.dynamicTypeSize, dynamicTypeSize)
            ).sizeThatFits(in: CGSize(width: 10_000, height: 10_000)).height
        }
        XCTAssertGreaterThan(height(.accessibility3), height(.large) * 1.5)
    }

    // MARK: - Helpers

    /// The strings the app shows in `localization`, from its compiled tables.
    private static func strings(of localization: String) -> [String] {
        ["Localizable", "Onboarding", "Settings", "Wallet"].flatMap { table -> [String] in
            guard
                let url = Bundle.main.url(
                    forResource: table, withExtension: "strings", subdirectory: nil, localization: localization),
                let entries = NSDictionary(contentsOf: url) as? [String: String]
            else { return [] }
            return Array(entries.values)
        }
    }

    /// How far the ink of `strings` commonly rises above the baseline and falls below it: the
    /// extent nineteen strings in twenty stay within. A rare pair of extremes may still touch when
    /// stacked exactly, an accented capital over a comma below in Latin as in the system's own
    /// layout of Arabic; a script that stacks marks on every word reaches its extremes in most
    /// strings.
    private static func inkExtent(
        of strings: [String], in font: UIFont
    ) -> (above: CGFloat, below: CGFloat, tallest: String, deepest: String, count: Int) {
        var above: [(CGFloat, String)] = []
        var below: [(CGFloat, String)] = []
        for string in strings {
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: string, attributes: [.font: font]))
            let bounds = CTLineGetImageBounds(line, nil)
            guard !bounds.isNull, !bounds.isEmpty else { continue }
            above.append((bounds.maxY, string))
            below.append((-bounds.minY, string))
        }
        guard !above.isEmpty else { return (0, 0, "", "", 0) }
        above.sort { $0.0 < $1.0 }
        below.sort { $0.0 < $1.0 }
        let common = Int(Double(above.count - 1) * 0.95)
        return (above[common].0, below[common].0, above[common].1, below[common].1, above.count)
    }

    /// A window typesetting in `language`, as the system typesets an app shown in that language.
    @MainActor
    private static func window(typesetting language: Locale.Language) -> UIWindow {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.traitOverrides.typesettingLanguage = language
        window.isHidden = false
        return window
    }

    /// The distance between two baselines of a label set in `font`.
    @MainActor
    private static func uiKitLinePitch(_ font: UIFont, _ language: Locale.Language) -> CGFloat {
        let window = window(typesetting: language)
        defer { window.isHidden = true }
        let label = UILabel()
        label.numberOfLines = 0
        label.font = font
        window.addSubview(label)
        func height(_ text: String) -> CGFloat {
            label.text = text
            return label.sizeThatFits(CGSize(width: 10_000, height: 10_000)).height
        }
        return (height("a\nb\nc") - height("a")) / 2
    }

    /// The distance between two baselines of the SwiftUI text `text` makes.
    @MainActor
    private static func swiftUILinePitch(_ language: Locale.Language, _ text: (String) -> AnyView) -> CGFloat {
        let window = window(typesetting: language)
        defer { window.isHidden = true }
        func height(_ string: String) -> CGFloat {
            let host = UIHostingController(rootView: text(string))
            window.rootViewController = host
            host.view.layoutIfNeeded()
            return host.sizeThatFits(in: CGSize(width: 10_000, height: 10_000)).height
        }
        return (height("a\nb\nc") - height("a")) / 2
    }
}

//
//  WarrenFonts.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  The app's faces: Instrument Sans for text, JetBrains Mono for keys, hosts
//  and addresses, the pair desktop sets. Both are bundled (UIAppFonts) under
//  the SIL Open Font License; the files and their licences sit in
//  `Supporting Files/Fonts`. Neither covers Cyrillic, Arabic or the CJK and
//  Southeast Asian scripts: the system font cascade draws those glyphs.
//
//  A script whose marks stack above and below its letters (Burmese, Thai,
//  Arabic, the Indic scripts) needs taller lines than Latin. The system grows
//  the line for such a language in its own text-style fonts only: a bundled
//  face keeps its own line height whatever script the cascade draws in it, and
//  the marks of one line then touch the next. Text in those languages is set
//  in the system face (`WarrenTextFace`).
//
//  Every size scales with Dynamic Type through `UIFontMetrics`, against the
//  text style it stands in for.
//

import SwiftUI
import UIKit

enum WarrenFontFace: String, CaseIterable {
    case regular = "InstrumentSans-Regular"
    case medium = "InstrumentSans-Medium"
    case semibold = "InstrumentSans-SemiBold"
    case bold = "InstrumentSans-Bold"
    case monoRegular = "JetBrainsMonoRoman-Regular"
    case monoMedium = "JetBrainsMonoRoman-Medium"

    /// The bundled face nearest a weight. The family ships four weights, so
    /// anything lighter than regular reads as regular and anything heavier than
    /// bold as bold.
    static func sans(_ weight: UIFont.Weight) -> WarrenFontFace {
        switch weight.rawValue {
        case ..<UIFont.Weight.medium.rawValue: .regular
        case ..<UIFont.Weight.semibold.rawValue: .medium
        case ..<UIFont.Weight.bold.rawValue: .semibold
        default: .bold
        }
    }

    static func mono(_ weight: UIFont.Weight) -> WarrenFontFace {
        weight.rawValue < UIFont.Weight.medium.rawValue ? .monoRegular : .monoMedium
    }

    /// The weight of the face, which the system face takes in its place.
    var weight: UIFont.Weight {
        switch self {
        case .regular, .monoRegular: .regular
        case .medium, .monoMedium: .medium
        case .semibold: .semibold
        case .bold: .bold
        }
    }
}

/// The face the app's text is set in, for the language it is shown in.
enum WarrenTextFace: Equatable {
    /// Instrument Sans, with the system cascade for the scripts it lacks.
    case instrumentSans
    /// The system text-style face, which the system sets on taller lines in
    /// the languages that need them.
    case system

    /// The languages the system lays out taller than Latin. Measured on iOS
    /// 26.5, a line of body text is 29 points high in Burmese, Khmer, Tibetan,
    /// Dzongkha, Kannada, Telugu and Urdu, 26 in Thai, Lao and the North Indic
    /// languages, about 24 in Arabic, Persian, Uyghur, Tamil, Malayalam, Odia,
    /// Sinhala, Armenian and Vietnamese, and 22 in English.
    static let tallScriptLanguages: Set<String> = [
        "ar", "bn", "bo", "dz", "fa", "gu", "hi", "hy", "km", "kn", "lo", "ml",
        "mr", "my", "ne", "or", "pa", "si", "ta", "te", "th", "ug", "ur", "vi",
    ]

    static func of(_ language: Locale.Language) -> WarrenTextFace {
        guard let code = language.languageCode?.identifier else { return .instrumentSans }
        return tallScriptLanguages.contains(code) ? .system : .instrumentSans
    }

    /// The language the app is shown in: the localization it resolved, which
    /// the per-app language setting chooses.
    static let appLanguage = Locale.Language(identifier: Bundle.main.preferredLocalizations.first ?? "en")

    /// The face of the language the app is shown in. Changing the language
    /// relaunches the app.
    static let current = of(appLanguage)
}

extension UIFont {
    /// The size a text style has at the default content size, the base the
    /// face is scaled up or down from.
    static func defaultSize(of textStyle: UIFont.TextStyle) -> CGFloat {
        UIFontDescriptor.preferredFontDescriptor(
            withTextStyle: textStyle,
            compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)
        ).pointSize
    }

    /// Instrument Sans at `size`, scaled with Dynamic Type like `textStyle`,
    /// or the system face in the languages `WarrenTextFace` sets in it.
    static func instrumentSans(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: UIFont.TextStyle = .body
    ) -> UIFont {
        warrenText(size: size, weight: weight, relativeTo: textStyle)
    }

    /// Instrument Sans in place of a text style, at that style's size.
    static func instrumentSans(_ textStyle: UIFont.TextStyle, weight: UIFont.Weight = .regular) -> UIFont {
        instrumentSans(size: defaultSize(of: textStyle), weight: weight, relativeTo: textStyle)
    }

    /// The app's text in `face` at `size`, scaled like `textStyle` for
    /// `traits`, or for the app's text size when there are none.
    static func warrenText(
        _ face: WarrenTextFace = .current,
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: UIFont.TextStyle = .body,
        compatibleWith traits: UITraitCollection? = nil
    ) -> UIFont {
        let bundled = WarrenFontFace.sans(weight)
        let base: UIFont
        switch face {
        case .instrumentSans:
            base = named(bundled, size: size)
        case .system:
            // A text-style descriptor: the system grows the line for a tall
            // script in no other form of its face.
            let descriptor = UIFontDescriptor.preferredFontDescriptor(
                withTextStyle: textStyle,
                compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)
            ).addingAttributes([.traits: [UIFontDescriptor.TraitKey.weight: bundled.weight]])
            base = UIFont(descriptor: descriptor, size: size)
        }
        return UIFontMetrics(forTextStyle: textStyle).scaledFont(for: base, compatibleWith: traits)
    }

    /// JetBrains Mono at `size`, scaled with Dynamic Type like `textStyle`.
    static func jetBrainsMono(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: UIFont.TextStyle = .body
    ) -> UIFont {
        UIFontMetrics(forTextStyle: textStyle).scaledFont(for: named(.mono(weight), size: size))
    }

    private static func named(_ face: WarrenFontFace, size: CGFloat) -> UIFont {
        // Missing only if the bundle lost the file; the system face at the same
        // size keeps the screen readable rather than crashing it.
        UIFont(name: face.rawValue, size: size) ?? .systemFont(ofSize: size, weight: face.weight)
    }
}

extension Font {
    /// Instrument Sans in place of a text style, at that style's size, or that
    /// style in the system face in the languages `WarrenTextFace` sets in it.
    static func instrumentSans(
        _ textStyle: Font.TextStyle,
        weight: UIFont.Weight = .regular,
        face: WarrenTextFace = .current
    ) -> Font {
        let bundled = WarrenFontFace.sans(weight)
        switch face {
        case .instrumentSans:
            return .custom(bundled.rawValue, size: UIFont.defaultSize(of: textStyle.uiTextStyle), relativeTo: textStyle)
        case .system:
            return .system(textStyle, weight: Font.Weight(bundled.weight))
        }
    }

    /// JetBrains Mono at `size`, scaled with Dynamic Type like `textStyle`.
    static func jetBrainsMono(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: Font.TextStyle = .body
    ) -> Font {
        .custom(WarrenFontFace.mono(weight).rawValue, size: size, relativeTo: textStyle)
    }
    /// JetBrains Mono in place of a text style, at that style's size.
    static func jetBrainsMono(_ textStyle: Font.TextStyle, weight: UIFont.Weight = .regular) -> Font {
        jetBrainsMono(size: UIFont.defaultSize(of: textStyle.uiTextStyle), weight: weight, relativeTo: textStyle)
    }
}

extension Font.Weight {
    init(_ weight: UIFont.Weight) {
        switch weight {
        case .medium: self = .medium
        case .semibold: self = .semibold
        case .bold: self = .bold
        default: self = .regular
        }
    }
}

/// A SwiftUI font at a size of its own rather than a text style's. In the
/// system face such a size exists only as a `UIFont`, which SwiftUI does not
/// scale, so the font is resolved against the view's text size by
/// `warrenFont(_:)` rather than built as a `Font`.
struct WarrenFont: Equatable {
    fileprivate enum Family: Equatable {
        case text(WarrenTextFace)
        case mono
    }

    fileprivate let family: Family
    let size: CGFloat
    let weight: UIFont.Weight
    let textStyle: Font.TextStyle

    /// The app's text at `size`, scaled with Dynamic Type like `textStyle`.
    static func sans(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: Font.TextStyle = .body,
        face: WarrenTextFace = .current
    ) -> WarrenFont {
        WarrenFont(family: .text(face), size: size, weight: weight, textStyle: textStyle)
    }

    /// JetBrains Mono at `size`, scaled with Dynamic Type like `textStyle`.
    static func mono(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        relativeTo textStyle: Font.TextStyle = .body
    ) -> WarrenFont {
        WarrenFont(family: .mono, size: size, weight: weight, textStyle: textStyle)
    }

    func font(for dynamicTypeSize: DynamicTypeSize) -> Font {
        switch family {
        case .text(.instrumentSans):
            .custom(WarrenFontFace.sans(weight).rawValue, size: size, relativeTo: textStyle)
        case .text(.system):
            Font(
                UIFont.warrenText(
                    .system,
                    size: size,
                    weight: weight,
                    relativeTo: textStyle.uiTextStyle,
                    compatibleWith: UITraitCollection(
                        preferredContentSizeCategory: UIContentSizeCategory(dynamicTypeSize))
                )
            )
        case .mono:
            .jetBrainsMono(size: size, weight: weight, relativeTo: textStyle)
        }
    }
}

extension View {
    /// Sets the text of the view in `font`, at the view's text size.
    func warrenFont(_ font: WarrenFont) -> some View {
        modifier(WarrenFontModifier(font: font))
    }
}

private struct WarrenFontModifier: ViewModifier {
    let font: WarrenFont
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    func body(content: Content) -> some View {
        content.font(font.font(for: dynamicTypeSize))
    }
}

extension Font.TextStyle {
    var uiTextStyle: UIFont.TextStyle {
        switch self {
        case .largeTitle: .largeTitle
        case .title: .title1
        case .title2: .title2
        case .title3: .title3
        case .headline: .headline
        case .subheadline: .subheadline
        case .callout: .callout
        case .footnote: .footnote
        case .caption: .caption1
        case .caption2: .caption2
        default: .body
        }
    }
}

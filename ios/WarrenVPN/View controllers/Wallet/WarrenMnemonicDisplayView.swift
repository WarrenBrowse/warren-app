//
//  WarrenMnemonicDisplayView.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  SwiftUI BIP39 mnemonic display, 12 or 24 words, used during onboarding
//  (generate new wallet, backup gate) and in Settings backup (Face ID
//  gated). The grid / copy / acknowledge sub-views are shared with the
//  onboarding wizard's backup reminder step.
//

import SwiftUI
import UIKit

/// BIP39 mnemonic backup view. A phrase has 12 or 24 words, the length its
/// wallet was created on, and this view serves both. The phrase is shown
/// directly with a copy button (aligned with the desktop app). Copying clears
/// the clipboard after 60 seconds, but only if it still holds this phrase.
///
/// With `requiresAcknowledgement` (the wallet-creation backup gate) the
/// confirm button stays disabled until the user explicitly checks the
/// "I have written it down" row, and then asks for three words of the phrase
/// before `onConfirmed` runs, matching the desktop login backup step.
///
/// Accessibility: VoiceOver reads each word as `index. word` (e.g. "1. wisdom").
public struct WarrenMnemonicDisplayView: View {
    /// The mnemonic to display (space-separated).
    public let mnemonic: String

    /// Gate the confirm button behind the explicit acknowledgement row.
    public let requiresAcknowledgement: Bool

    /// Callback when the user confirms they have written the words down.
    public var onConfirmed: () -> Void

    @State private var acknowledged = false

    // The wallet-creation gate ends with the user typing back a few words of
    // the phrase: `checkPositions` is set while that check is on screen.
    @State private var checkPositions: [Int]?
    @State private var checkAnswers: [String] = []
    @State private var checkMismatch = false

    public init(mnemonic: String, requiresAcknowledgement: Bool = false, onConfirmed: @escaping () -> Void) {
        self.mnemonic = mnemonic
        self.requiresAcknowledgement = requiresAcknowledgement
        self.onConfirmed = onConfirmed
    }

    public var body: some View {
        if let positions = checkPositions {
            WarrenBackupCheckView(
                positions: positions,
                answers: $checkAnswers,
                mismatch: $checkMismatch,
                onContinue: { confirmBackupCheck(positions: positions) },
                onBack: { checkPositions = nil }
            )
        } else {
            // No container identifier: it would propagate to and clobber the
            // copy/confirm button ids below. UI tests detect this screen via
            // the confirm button.
            WarrenPhraseScreen {
                phraseContent
            } footer: {
                confirmButton
            }
        }
    }

    private var phraseContent: some View {
        VStack(alignment: .leading, spacing: 20) {
            WarrenWholeWordTitle(text: String(localized: "Your recovery phrase", table: "Wallet"))
            WarrenMnemonicWarningCallout()
            WarrenMnemonicGrid(mnemonic: mnemonic)
            WarrenMnemonicCopyButton(mnemonic: mnemonic)
            if requiresAcknowledgement {
                WarrenAcknowledgeRow(
                    isOn: $acknowledged,
                    label: String(
                        localized: "I have written down my recovery phrase in a safe place.",
                        table: "Wallet"
                    ),
                    identifier: .walletBackupAcknowledgeToggle
                )
            }
        }
    }

    private var isConfirmEnabled: Bool {
        !requiresAcknowledgement || acknowledged
    }

    private func confirm() {
        guard requiresAcknowledgement else {
            onConfirmed()
            return
        }
        let positions = WarrenMnemonicText.backupCheckPositions(
            wordCount: WarrenMnemonicText.wordCount(mnemonic)
        )
        checkAnswers = Array(repeating: "", count: positions.count)
        checkMismatch = false
        checkPositions = positions
    }

    private func confirmBackupCheck(positions: [Int]) {
        if WarrenMnemonicText.backupCheckPasses(mnemonic: mnemonic, positions: positions, answers: checkAnswers) {
            onConfirmed()
        } else {
            checkMismatch = true
        }
    }

    private var confirmButton: some View {
        Button(action: confirm) {
            WarrenPhraseActionLabel(
                title: requiresAcknowledgement
                    ? String(localized: "Continue", table: "Wallet")
                    : String(localized: "I have written them down", table: "Wallet"),
                isEnabled: isConfirmEnabled
            )
        }
        .disabled(!isConfirmEnabled)
        .accessibilityIdentifier(AccessibilityIdentifier.walletMnemonicConfirmButton.asString)
    }
}

/// The frame of a phrase screen: its content scrolls, and its primary action
/// sits in a bar pinned under it, so the action is in reach without
/// scrolling whatever the length of the phrase, the text size or the screen,
/// and rides on the keyboard while a phrase is typed. Secondary actions, such
/// as copying the phrase, stay in the content.
struct WarrenPhraseScreen<Content: View, Footer: View>: View {
    @ViewBuilder var content: () -> Content
    @ViewBuilder var footer: () -> Footer

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                content()
                    .padding()
            }
            .scrollDismissesKeyboard(.interactively)
            footer()
                .padding(.horizontal)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity)
                .background(Color.Warren.navy)
                .overlay(alignment: .top) {
                    Rectangle()
                        .fill(Color.white.opacity(0.12))
                        .frame(height: 1)
                }
        }
        .background(Color.Warren.navy)
    }
}

/// The label of a phrase screen's primary action. It wraps, and breaks a word
/// too long for its line at a hyphenation point, rather than being cut.
struct WarrenPhraseActionLabel: View {
    let title: String
    let background: Color
    let foreground: Color

    /// The green of a confirmation, dimmed while it is not available.
    init(title: String, isEnabled: Bool) {
        self.title = title
        self.background = Color.Warren.success.opacity(isEnabled ? 1 : 0.4)
        self.foreground = Color.white.opacity(isEnabled ? 1 : 0.6)
    }

    init(title: String, background: Color, foreground: Color) {
        self.title = title
        self.background = background
        self.foreground = foreground
    }

    var body: some View {
        Text(hyphenating: title)
            .font(.warrenSmallSemiBold)
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 14)
            .padding(.horizontal, 8)
            .background(background)
            .foregroundColor(foreground)
            .cornerRadius(10)
    }
}

/// The last step of the wallet-creation backup: a few words of the phrase,
/// typed back, before the account is used. Ticking "I have written it down"
/// proves nothing; these words only someone holding the phrase can give. Same
/// rule as the desktop `BackupCheckStep` and the Android backup screen.
struct WarrenBackupCheckView: View {
    /// Zero-based positions of the asked words, in phrase order.
    let positions: [Int]
    @Binding var answers: [String]
    @Binding var mismatch: Bool
    let onContinue: () -> Void
    let onBack: () -> Void

    /// Return moves to the next word and closes the keyboard from the last
    /// one: on a small iPhone the fields under the first sit behind the
    /// keyboard and the action bar, where they cannot be tapped.
    @FocusState private var focusedField: Int?

    private var isComplete: Bool {
        answers.allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    var body: some View {
        WarrenPhraseScreen {
            VStack(alignment: .leading, spacing: 20) {
                WarrenWholeWordTitle(text: String(localized: "Check your recovery phrase", table: "Wallet"))
                Text(hyphenating: String(
                    localized: "To make sure you saved it, type these words from your recovery phrase.",
                    table: "Wallet"
                ))
                .font(.warrenSmall)
                .foregroundColor(.white.opacity(0.8))
                .fixedSize(horizontal: false, vertical: true)

                ForEach(Array(positions.enumerated()), id: \.element) { index, position in
                    wordField(index: index, position: position)
                }

                if mismatch {
                    Text(hyphenating: String(
                        localized: "These words do not match your recovery phrase. Check what you wrote down.",
                        table: "Wallet"
                    ))
                    .font(.warrenSmall)
                    .foregroundColor(.Warren.error)
                    .fixedSize(horizontal: false, vertical: true)
                }

                Button(action: onBack) {
                    Text(hyphenating: String(localized: "Back", table: "Wallet"))
                        .font(.warrenSmall)
                        .foregroundColor(.Warren.yellow)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: .infinity)
                }
            }
        } footer: {
            Button(action: onContinue) {
                WarrenPhraseActionLabel(title: String(localized: "Continue", table: "Wallet"), isEnabled: isComplete)
            }
            .disabled(!isComplete)
            .accessibilityIdentifier(AccessibilityIdentifier.walletBackupCheckContinueButton.asString)
        }
    }

    private func wordField(index: Int, position: Int) -> some View {
        let label = String(format: String(localized: "Word %d", table: "Wallet"), position + 1)
        return VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.instrumentSans(.caption2))
                .foregroundColor(.white.opacity(0.6))
            TextField(
                text: Binding(
                    get: { answers[index] },
                    set: { value in
                        mismatch = false
                        answers[index] = value
                    }
                ),
                // The caption above names the field; a placeholder would
                // repeat it, in the phrase's face.
                prompt: Text(verbatim: ""),
                label: { Text(verbatim: label) }
            )
            .font(.jetBrainsMono(.body))
            .foregroundColor(.white)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .keyboardType(.asciiCapable)
            .privacySensitive()
            .focused($focusedField, equals: index)
            .submitLabel(index + 1 < positions.count ? .next : .done)
            .onSubmit { focusedField = index + 1 < positions.count ? index + 1 : nil }
            .padding(.vertical, 8)
            .padding(.horizontal, 6)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .stroke(mismatch ? Color.Warren.error : Color.Warren.yellow.opacity(0.4), lineWidth: 1)
            )
            .accessibilityLabel(label)
            .accessibilityIdentifier(AccessibilityIdentifier.walletBackupCheckWordField.asString)
        }
    }
}

/// A screen title that keeps its words whole. German writes "recovery phrase"
/// as one word of 24 letters, wider than a small iPhone at the title size, and
/// a text view cuts such a word wherever its line ends. The title is set at
/// the first size whose widest word holds on one line, down to the size of the
/// text under it; a word that holds at none of them breaks at its hyphenation
/// points.
struct WarrenWholeWordTitle: View {
    let text: String

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        let sizes = WarrenTitleFit.sizes(for: dynamicTypeSize)
        ViewThatFits(in: .horizontal) {
            ForEach(sizes, id: \.self) { size in
                title(Text(text), size: size)
                    // What has to fit is the widest word, not the title on one
                    // line: the title wraps between its words at any size.
                    .frame(
                        idealWidth: WarrenTitleFit.widestWord(of: text, size: size, textSize: dynamicTypeSize),
                        maxWidth: .infinity,
                        alignment: .leading
                    )
            }
            title(Text(hyphenating: text), size: sizes.last ?? WarrenTitleFit.sizes[0])
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityAddTraits(.isHeader)
    }

    private func title(_ text: Text, size: CGFloat) -> some View {
        text
            .font(.instrumentSans(size: size, weight: .bold, relativeTo: .title))
            .foregroundColor(.white)
            .fixedSize(horizontal: false, vertical: true)
    }
}

enum WarrenTitleFit {
    /// The title size, then the sizes it falls back to, in points at the
    /// default text size. The last one holds the widest title word of the
    /// catalogs on the smallest iPhone at the largest text size.
    static let sizes: [CGFloat] = [28, 26, 24, 22, 20, 18, 16, 14, 12]

    /// The sizes a title is tried at under `textSize`, largest first: those
    /// that keep it at least as large as the body text under it, which the
    /// largest text sizes outgrow first. A heading set smaller than its text
    /// reads upside down.
    static func sizes(for textSize: DynamicTypeSize) -> [CGFloat] {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(textSize))
        let body = UIFontMetrics(forTextStyle: .body).scaledValue(
            for: UIFont.defaultSize(of: .body), compatibleWith: traits)
        let title = UIFontMetrics(forTextStyle: .title1)
        let admitted = sizes.filter { title.scaledValue(for: $0, compatibleWith: traits) >= body }
        return admitted.isEmpty ? [sizes[0]] : admitted
    }

    /// The width of the widest word of `title`, set in the title face at
    /// `size` and scaled as a title is at `textSize`.
    static func widestWord(of title: String, size: CGFloat, textSize: DynamicTypeSize) -> CGFloat {
        let face = UIFont(name: WarrenFontFace.bold.rawValue, size: size) ?? .boldSystemFont(ofSize: size)
        let font = UIFontMetrics(forTextStyle: .title1).scaledFont(
            for: face,
            compatibleWith: UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(textSize)))
        var widest: CGFloat = 0
        // By words as the language cuts them: a script written without
        // spaces still breaks between its words.
        title.enumerateSubstrings(in: title.startIndex..., options: .byWords) { word, _, _, _ in
            guard let word else { return }
            widest = max(widest, ceil((word as NSString).size(withAttributes: [.font: font]).width))
        }
        return widest
    }
}

/// Where the words of a text may break across lines. German writes "recovery
/// phrase" as one word of 24 letters, wider than a small iPhone at the larger
/// text sizes, and a text view cuts such a word wherever its line ends, with
/// no hyphen. SwiftUI has no hyphenation setting, but it breaks a word at a
/// soft hyphen and draws the hyphen there, so the text is given one at each
/// point the language's own rules allow.
enum WarrenHyphenation {
    static let softHyphen = "\u{00AD}"

    /// Names kept whole: "Warren-Wallet" breaks after "Warren-", never as
    /// "War-ren".
    static let unbreakable: Set<String> = ["Warren"]

    /// The language the app's strings are shown in.
    static var displayLocale: Locale {
        Locale(identifier: Bundle.main.preferredLocalizations.first ?? "en")
    }

    /// `text` with a soft hyphen at every point where `locale` may break its
    /// words. Unchanged in a language with neither a system dictionary nor a
    /// rule below.
    static func softHyphenated(_ text: String, locale: Locale = displayLocale) -> String {
        let language = locale as CFLocale
        let string = text as NSString
        let breaksOfWord: (NSRange) -> [Int]
        if CFStringIsHyphenationAvailableForLocale(language) {
            breaksOfWord = { word in
                let limit = CFRange(location: word.location, length: word.length)
                var breaks: [Int] = []
                var before = word.location + word.length
                while true {
                    let point = CFStringGetHyphenationLocationBeforeIndex(string, before, limit, 0, language, nil)
                    guard point != kCFNotFound, point > word.location, point < before else { break }
                    breaks.append(point)
                    before = point
                }
                return breaks
            }
        } else if locale.language.languageCode?.identifier == "tr" {
            breaksOfWord = { word in turkishSyllableBreaks(in: string, word: word) }
        } else {
            return text
        }
        var breaks: [Int] = []
        string.enumerateSubstrings(
            in: NSRange(location: 0, length: string.length), options: .byWords
        ) { substring, word, _, _ in
            guard let substring, !unbreakable.contains(substring) else { return }
            breaks += breaksOfWord(word)
        }
        let marked = NSMutableString(string: string)
        for point in breaks.sorted(by: >) {
            marked.insert(softHyphen, at: point)
        }
        return marked as String
    }

    /// Turkish has no system hyphenation dictionary, and needs none: its
    /// spelling is phonetic and a syllable opens on the consonant before each
    /// vowel, or on a vowel that follows another ("Kay-det-ti-ği-niz-den",
    /// "prog-ram", "sa-at"). Each side of a break keeps two letters at least,
    /// and an apostrophe holds its suffix to the word ("Ayar-lar'dan").
    static func turkishSyllableBreaks(in string: NSString, word: NSRange) -> [Int] {
        let letters = Array((string.substring(with: word) as String).lowercased(with: Locale(identifier: "tr")).utf16)
        guard letters.count == word.length, letters.count >= 4 else { return [] }
        let vowels = Set("aeıioöuüâîû".utf16)
        let isLetter = { (unit: UInt16) in Character(Unicode.Scalar(unit) ?? " ").isLetter }
        var breaks: [Int] = []
        var seenVowel = false
        for index in 1..<letters.count {
            seenVowel = seenVowel || vowels.contains(letters[index - 1])
            guard index >= 2, letters.count - index >= 2, seenVowel else { continue }
            guard isLetter(letters[index - 1]), isLetter(letters[index]) else { continue }
            let opensOnConsonant =
                !vowels.contains(letters[index]) && index + 1 < letters.count && vowels.contains(letters[index + 1])
            let opensOnVowel = vowels.contains(letters[index]) && vowels.contains(letters[index - 1])
            if opensOnConsonant || opensOnVowel {
                breaks.append(word.location + index)
            }
        }
        return breaks
    }
}

extension Text {
    /// `text`, breaking a word too long for its line at a hyphenation point of
    /// the language it is shown in. VoiceOver reads it as written.
    init(hyphenating text: String) {
        self = Text(verbatim: WarrenHyphenation.softHyphenated(text)).accessibilityLabel(Text(verbatim: text))
    }
}

/// Red-tinted warning box above the phrase, matching the desktop
/// `DangerCallout` on the login backup step.
public struct WarrenMnemonicWarningCallout: View {
    public init() {}

    public var body: some View {
        Text(hyphenating: String(
            localized: "Write them down on paper and store them somewhere safe. Anyone with access to these words can recover your Warren wallet.",
            table: "Wallet"
        ))
        .font(.warrenMini)
        .foregroundColor(.white)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 8)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 8)
                .fill(Color.Warren.error.opacity(0.25))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .stroke(Color.Warren.error.opacity(0.5), lineWidth: 1)
        )
    }
}

/// The words of a phrase in numbered chips, in rows of equal columns.
public struct WarrenMnemonicGrid: View {
    public let mnemonic: String

    // Holds "24." at the default text size, so the words of a column start on
    // one line whatever their number.
    @ScaledMetric(relativeTo: .caption2) private var numberWidth: CGFloat = 16

    public init(mnemonic: String) {
        self.mnemonic = mnemonic
    }

    private var words: [String] {
        mnemonic.split(separator: " ").map(String.init)
    }

    public var body: some View {
        WarrenMnemonicGridLayout {
            ForEach(Array(words.enumerated()), id: \.offset) { idx, word in
                chip(index: idx, word: word)
            }
        }
        .modifier(WarrenHiddenWhileCaptured())
    }

    private func chip(index: Int, word: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            // Western digits, set left to right, in every language: the backup
            // check asks for "Word 7" in those digits, and a right-to-left
            // paragraph would put the full stop before its number.
            Text(verbatim: "\(index + 1).")
                .font(.instrumentSans(.caption2))
                .foregroundColor(.white.opacity(0.6))
                .environment(\.layoutDirection, .leftToRight)
                .frame(minWidth: numberWidth, alignment: .trailing)
                .accessibilityHidden(true)
            Text(verbatim: word)
                .font(.jetBrainsMono(.subheadline))
                .foregroundColor(.white)
                .accessibilityLabel(Text(verbatim: "\(index + 1). \(word)"))
        }
        .padding(.vertical, 7)
        .padding(.horizontal, 5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 6)
                .stroke(Color.Warren.yellow.opacity(0.4), lineWidth: 1)
        )
    }
}

/// Lays the chips of a phrase in rows of equal columns: as many columns as
/// hold the widest chip whole, three at most. The count comes from the chips
/// as they measure, so no text size, screen or face cuts a word: the grid
/// gives up a column instead.
struct WarrenMnemonicGridLayout: Layout {
    static let maxColumns = 3
    static let spacing: CGFloat = 6

    static func columns(availableWidth: CGFloat, chipWidth: CGFloat) -> Int {
        guard chipWidth > 0 else { return maxColumns }
        let fitting = Int((availableWidth + spacing) / (chipWidth + spacing))
        return min(maxColumns, max(1, fitting))
    }

    private struct Arrangement {
        let columns: Int
        let columnWidth: CGFloat
        let rowHeights: [CGFloat]

        var size: CGSize {
            CGSize(
                width: CGFloat(columns) * columnWidth + CGFloat(columns - 1) * spacing,
                height: rowHeights.reduce(0, +) + CGFloat(max(0, rowHeights.count - 1)) * spacing
            )
        }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrangement(width: proposal.width, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let grid = arrangement(width: bounds.width, subviews: subviews)
        var top = bounds.minY
        for (row, height) in grid.rowHeights.enumerated() {
            for column in 0..<grid.columns {
                let index = row * grid.columns + column
                guard index < subviews.count else { break }
                subviews[index].place(
                    at: CGPoint(x: bounds.minX + CGFloat(column) * (grid.columnWidth + Self.spacing), y: top),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: grid.columnWidth, height: height)
                )
            }
            top += height + Self.spacing
        }
    }

    private func arrangement(width: CGFloat?, subviews: Subviews) -> Arrangement {
        let chipWidth = subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
        let columns: Int
        let columnWidth: CGFloat
        if let width, width.isFinite {
            columns = Self.columns(availableWidth: width, chipWidth: chipWidth)
            columnWidth = (width - CGFloat(columns - 1) * Self.spacing) / CGFloat(columns)
        } else {
            columns = min(Self.maxColumns, max(1, subviews.count))
            columnWidth = chipWidth
        }
        let rowHeights = stride(from: 0, to: subviews.count, by: columns).map { first in
            subviews[first..<min(first + columns, subviews.count)]
                .map { $0.sizeThatFits(ProposedViewSize(width: columnWidth, height: nil)).height }
                .max() ?? 0
        }
        return Arrangement(columns: columns, columnWidth: columnWidth, rowHeights: rowHeights)
    }
}

/// Hides the recovery phrase while the screen is recorded, mirrored or
/// shared, so it never ends up in a recording. A screenshot cannot be
/// prevented on iOS; a capture in progress can.
struct WarrenHiddenWhileCaptured: ViewModifier {
    @State private var isCaptured = UIScreen.main.isCaptured

    func body(content: Content) -> some View {
        content
            .opacity(isCaptured ? 0 : 1)
            .overlay {
                if isCaptured {
                    Text(hyphenating: String(
                        localized: "Hidden while the screen is recorded or shared",
                        table: "Wallet"
                    ))
                    .font(.warrenSmall)
                    .foregroundColor(.white)
                    .multilineTextAlignment(.center)
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: UIScreen.capturedDidChangeNotification)) { _ in
                isCaptured = UIScreen.main.isCaptured
            }
    }
}

/// Copy button with the transient "Copied" confirmation. Copying clears
/// the clipboard after 60 seconds, but only if it still holds the phrase,
/// so it never wipes something the user copied afterwards.
public struct WarrenMnemonicCopyButton: View {
    public let mnemonic: String

    @State private var didCopy = false

    public init(mnemonic: String) {
        self.mnemonic = mnemonic
    }

    public var body: some View {
        Button(action: copyMnemonic) {
            Label(
                didCopy
                    ? String(localized: "Copied", table: "Wallet")
                    : String(localized: "Copy", table: "Wallet"),
                systemImage: didCopy ? "checkmark" : "doc.on.doc"
            )
            .font(.warrenSmall)
            .foregroundColor(.Warren.yellow)
        }
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier(AccessibilityIdentifier.walletMnemonicCopyButton.asString)
    }

    private func copyMnemonic() {
        let phrase = mnemonic
        WarrenSecureClipboard.copy(phrase)
        didCopy = true
        DispatchQueue.main.asyncAfter(deadline: .now() + WarrenSecureClipboard.lifetime) {
            WarrenSecureClipboard.clearIfStillHolding(phrase)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
            didCopy = false
        }
    }
}

/// Checkbox-style acknowledgement row used by the backup gates.
public struct WarrenAcknowledgeRow: View {
    @Binding public var isOn: Bool
    public let label: String
    public let identifier: AccessibilityIdentifier

    public init(isOn: Binding<Bool>, label: String, identifier: AccessibilityIdentifier) {
        self._isOn = isOn
        self.label = label
        self.identifier = identifier
    }

    public var body: some View {
        Button(action: { isOn.toggle() }) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: isOn ? "checkmark.square.fill" : "square")
                    .font(.title3)
                    .foregroundColor(isOn ? .Warren.success : .white.opacity(0.6))
                Text(hyphenating: label)
                    .font(.warrenTiny)
                    .foregroundColor(.white)
                    .fixedSize(horizontal: false, vertical: true)
                    .multilineTextAlignment(.leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityAddTraits(.isButton)
        .accessibilityValue(Text(verbatim: isOn ? "1" : "0"))
        .accessibilityIdentifier(identifier.asString)
    }
}

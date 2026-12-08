//
//  WarrenMnemonicText.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Counting and canonicalizing a typed BIP39 phrase. Held apart from the view
//  so both can be exercised without SwiftUI; the Android twins are
//  `countMnemonicWords` and `normalizeMnemonic` in `MnemonicInput.kt`, and the
//  desktop's are in `MnemonicTextarea.tsx`.
//

import Foundation
import WarrenRustRuntime

enum WarrenMnemonicText {
    /// The two lengths BIP39 defines, and the only two the daemon accepts.
    static let validWordCounts = [12, 24]

    /// Whitespace-separated words in `input`.
    static func wordCount(_ input: String) -> Int {
        input.split(whereSeparator: \.isWhitespace).count
    }

    static func isValidWordCount(_ input: String) -> Bool {
        validWordCounts.contains(wordCount(input))
    }

    /// The length the counter counts up to: 12 until the user goes past it,
    /// then 24. Nothing else would let one field serve both phrases.
    static func target(for input: String) -> Int {
        wordCount(input) > 12 ? 24 : 12
    }

    /// The counter under the phrase field. Worded as "Words: 3 / 12" so no
    /// language has to inflect the noun for the count.
    static func counter(for input: String, bundle: Bundle = .main) -> String {
        let format = NSLocalizedString(
            "Words: %lld / %lld",
            tableName: "Wallet",
            bundle: bundle,
            comment: "Words typed so far, out of the phrase length."
        )
        return String(format: format, wordCount(input), target(for: input))
    }

    /// Canonicalizes a pasted phrase before it goes to the daemon: trims,
    /// lowercases, and collapses runs of whitespace to single spaces.
    ///
    /// Never call this on the way IN to the field. Trimming while the user
    /// types swallows the space they just pressed between two words, which is
    /// the bug the Android twin carries the same warning about.
    static func normalize(_ input: String) -> String {
        input.split(whereSeparator: \.isWhitespace)
            .map { $0.lowercased() }
            .joined(separator: " ")
    }

    /// The one-based position of the first complete word of `input` that is
    /// no recovery phrase word, or nil. A word is complete once whitespace
    /// follows it, and every word is once the field has lost focus; the word
    /// still being typed is never judged. A word is judged lowercased and
    /// NFKD-normalized, as the phrase is read.
    static func firstUnknownWord(
        in input: String,
        isFocused: Bool,
        isPhraseWord: (String) -> Bool
    ) -> Int? {
        var words = input.split(whereSeparator: \.isWhitespace)
        if isFocused, let last = input.last, !last.isWhitespace {
            words.removeLast()
        }
        let unknown = words.firstIndex {
            !isPhraseWord($0.lowercased().decomposedStringWithCompatibilityMapping)
        }
        return unknown.map { $0 + 1 }
    }

    /// The engine's rule: a word of any of the ten BIP-39 wordlists after
    /// NFKD, the lists the phrase is read against.
    static func isPhraseWord(_ word: String) -> Bool {
        WarrenWallet.isPhraseWord(word)
    }

    /// Whether the Restore button is offered: a phrase of a valid length whose
    /// words are all recovery phrase words. The checksum is checked at submit.
    static func canRestore(_ input: String, isPhraseWord: (String) -> Bool) -> Bool {
        isValidWordCount(input) && firstUnknownWord(in: input, isFocused: false, isPhraseWord: isPhraseWord) == nil
    }

    /// The message under the field naming the first word that is no recovery
    /// phrase word, by its position: the word itself is never shown back.
    static func unknownWordMessage(position: Int, bundle: Bundle = .main) -> String {
        let format = NSLocalizedString(
            "Word %lld is not a recovery phrase word. Check its spelling.",
            tableName: "Wallet",
            bundle: bundle,
            comment: "Under the phrase field: the first typed word that belongs to no BIP-39 wordlist, by its position."
        )
        return String(format: format, position)
    }

    /// How many words of a freshly shown recovery phrase the user types back
    /// before the account is used, whatever its length. Three is what a person
    /// who wrote the phrase down answers in seconds and someone who only ticked
    /// a box cannot. The desktop and Android twins are `backup-check.ts` and
    /// `BackupCheck.kt`.
    static let backupCheckWordCount = 3

    /// Draws the zero-based positions of the words to ask for, distinct and in
    /// phrase order.
    static func backupCheckPositions(
        wordCount: Int,
        random: () -> Double = { Double.random(in: 0 ..< 1) }
    ) -> [Int] {
        let wanted = min(backupCheckWordCount, wordCount)
        var positions = Set<Int>()
        while positions.count < wanted {
            positions.insert(min(wordCount - 1, Int(random() * Double(wordCount))))
        }
        return positions.sorted()
    }

    static func backupCheckPasses(mnemonic: String, positions: [Int], answers: [String]) -> Bool {
        let words = normalize(mnemonic).split(separator: " ").map(String.init)
        guard !positions.isEmpty, positions.count == answers.count else { return false }
        return zip(positions, answers).allSatisfy { position, answer in
            let given = answer.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return !given.isEmpty && words.indices.contains(position) && given == words[position]
        }
    }
}

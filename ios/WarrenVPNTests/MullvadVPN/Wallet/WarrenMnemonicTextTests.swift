//
//  WarrenMnemonicTextTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

/// A 24-word recovery phrase could not be imported on iOS at all: the restore
/// screen was a hard-coded grid of 12 cells that truncated a pasted 24-word
/// phrase to its first 12 and then asked the daemon to accept it. Anyone whose
/// wallet was created with 24 words was locked out of this client.
final class WarrenMnemonicTextTests: XCTestCase {
    private let twelve = "abandon abandon abandon abandon abandon abandon "
        + "abandon abandon abandon abandon abandon about"
    private var twentyFour: String { twelve + " " + twelve }

    func testBothBip39LengthsCount() {
        XCTAssertEqual(WarrenMnemonicText.wordCount(twelve), 12)
        XCTAssertEqual(WarrenMnemonicText.wordCount(twentyFour), 24)
    }

    func testBothBip39LengthsAreAccepted() {
        XCTAssertTrue(WarrenMnemonicText.isValidWordCount(twelve))
        XCTAssertTrue(WarrenMnemonicText.isValidWordCount(twentyFour))
    }

    func testAnyOtherLengthIsRefused() {
        XCTAssertFalse(WarrenMnemonicText.isValidWordCount(""))
        XCTAssertFalse(WarrenMnemonicText.isValidWordCount("abandon about"))
        XCTAssertFalse(WarrenMnemonicText.isValidWordCount(twelve + " extra"))
        XCTAssertFalse(WarrenMnemonicText.isValidWordCount(twentyFour + " extra"))
    }

    /// A phrase pasted from a password manager arrives with newlines, tabs,
    /// double spaces and capitals, and every one of those is still the phrase.
    func testAPastedPhraseIsCountedWhateverTheWhitespaceAroundIt() {
        let messy = "  Abandon\tabandon\nabandon   abandon abandon abandon "
            + "abandon abandon abandon abandon abandon ABOUT \n"
        XCTAssertEqual(WarrenMnemonicText.wordCount(messy), 12)
        XCTAssertEqual(WarrenMnemonicText.normalize(messy), twelve)
    }

    func testNormalizingLowercasesAndCollapsesToSingleSpaces() {
        XCTAssertEqual(WarrenMnemonicText.normalize("  ONE   two\tTHREE\n"), "one two three")
        XCTAssertEqual(WarrenMnemonicText.normalize(""), "")
    }

    /// The counter has to change its target the moment the phrase passes 12,
    /// or a 24-word phrase reads "24 / 12 words" and looks wrong while correct.
    func testTheCounterTargetFollowsThePhrasePastTwelve() {
        XCTAssertEqual(WarrenMnemonicText.target(for: ""), 12)
        XCTAssertEqual(WarrenMnemonicText.target(for: twelve), 12)
        XCTAssertEqual(WarrenMnemonicText.target(for: twelve + " thirteen"), 24)
        XCTAssertEqual(WarrenMnemonicText.target(for: twentyFour), 24)
    }

    /// The counter under the phrase field was an English literal, so every
    /// language read "3 / 12 words".
    func testTheWordCounterIsLocalized() throws {
        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))

        XCTAssertEqual(WarrenMnemonicText.counter(for: "legal winner thank", bundle: french), "Mots : 3 / 12")
        XCTAssertEqual(WarrenMnemonicText.counter(for: "legal winner thank"), "Words: 3 / 12")
    }
}

/// A misspelled word used to show nothing until Restore refused the whole
/// phrase. Each complete word is now held to the BIP-39 wordlists as it is
/// typed, and the first word that belongs to none is named by its position.
/// Same rule as the desktop and Android apps.
final class WarrenPhraseWordCheckTests: XCTestCase {
    private let words: Set<String> = ["abandon", "about", "mine\u{301}ral"]
    private var isWord: (String) -> Bool { { self.words.contains($0) } }

    private func firstUnknownWord(in phrase: String, isFocused: Bool) -> Int? {
        WarrenMnemonicText.firstUnknownWord(in: phrase, isFocused: isFocused, isPhraseWord: isWord)
    }

    func testAWordIsJudgedOnceWhitespaceFollowsIt() {
        XCTAssertEqual(firstUnknownWord(in: "abandon abandn ", isFocused: true), 2)
        XCTAssertEqual(firstUnknownWord(in: "abandon abandn\n", isFocused: true), 2)
    }

    func testTheWordBeingTypedIsNeverJudged() {
        XCTAssertNil(firstUnknownWord(in: "abandon aban", isFocused: true))
        XCTAssertNil(firstUnknownWord(in: "", isFocused: true))
    }

    func testTheLastWordIsJudgedOnceTheFieldLosesFocus() {
        XCTAssertEqual(firstUnknownWord(in: "abandon aban", isFocused: false), 2)
        XCTAssertNil(firstUnknownWord(in: "abandon about", isFocused: false))
    }

    func testTheFirstUnknownWordIsTheOneNamed() {
        XCTAssertEqual(firstUnknownWord(in: "abandon zzz abandon yyy ", isFocused: true), 2)
    }

    /// Typed with capitals, or with an accent composed, a word is still the
    /// word the list holds.
    func testAWordIsLowercasedAndDecomposedBeforeItIsJudged() {
        XCTAssertNil(firstUnknownWord(in: "ABANDON Min\u{c9}ral ", isFocused: true))
    }

    func testAPhraseWithAnUnknownWordCannotBeRestored() {
        let twelve = Array(repeating: "abandon", count: 11).joined(separator: " ")
        XCTAssertTrue(WarrenMnemonicText.canRestore(twelve + " about", isPhraseWord: isWord))
        XCTAssertFalse(WarrenMnemonicText.canRestore(twelve + " abuot", isPhraseWord: isWord))
        XCTAssertFalse(WarrenMnemonicText.canRestore(twelve, isPhraseWord: isWord))
    }

    /// Through the engine, the rule the phrase is read with: ten wordlists.
    func testTheEngineRuleIsTheOneTheScreenUses() {
        XCTAssertEqual(
            WarrenMnemonicText.firstUnknownWord(
                in: "abandon abandn ", isFocused: true, isPhraseWord: WarrenMnemonicText.isPhraseWord), 2)
        XCTAssertNil(
            WarrenMnemonicText.firstUnknownWord(
                in: "abandon min\u{e9}ral ", isFocused: true, isPhraseWord: WarrenMnemonicText.isPhraseWord))
    }

    func testTheMessageNamesThePositionAndNeverTheWord() throws {
        XCTAssertEqual(
            WarrenMnemonicText.unknownWordMessage(position: 3),
            "Word 3 is not a recovery phrase word. Check its spelling.")
        let german = try XCTUnwrap(Bundle.main.path(forResource: "de", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(
            WarrenMnemonicText.unknownWordMessage(position: 3, bundle: german),
            "Wort 3 ist kein Wort einer Wiederherstellungsphrase. Prüfen Sie die Schreibweise.")
    }
}

/// Ticking "I have written it down" proves nothing: before a new account is
/// used, the backup check asks for words only someone holding the phrase can
/// give. Same rule and same cases as the desktop and Android apps.
final class WarrenBackupCheckTests: XCTestCase {
    private let phrase = "legal winner thank year wave sausage worth useful legal winner thank yellow"

    private func sequence(_ values: Double...) -> () -> Double {
        var index = 0
        return {
            defer { index += 1 }
            return values[index % values.count]
        }
    }

    func testAsksForThreeDistinctPositionsOfThePhraseInOrder() {
        // 0.99 twice draws the last position twice: the duplicate is redrawn.
        XCTAssertEqual(
            WarrenMnemonicText.backupCheckPositions(wordCount: 12, random: sequence(0.99, 0.99, 0.0, 0.5)),
            [0, 6, 11]
        )
    }

    func testPassesWhenEveryAskedWordIsGivenWhateverTheCaseAndSpacing() {
        XCTAssertTrue(WarrenMnemonicText.backupCheckPasses(
            mnemonic: phrase, positions: [0, 6, 11], answers: ["Legal ", " worth", "YELLOW"]
        ))
    }

    func testFailsWhenAWordIsWrong() {
        XCTAssertFalse(WarrenMnemonicText.backupCheckPasses(
            mnemonic: phrase, positions: [0, 6, 11], answers: ["legal", "worth", "year"]
        ))
    }

    func testFailsWhenAWordIsMissing() {
        XCTAssertFalse(WarrenMnemonicText.backupCheckPasses(
            mnemonic: phrase, positions: [0, 6, 11], answers: ["legal", "", "yellow"]
        ))
    }
}

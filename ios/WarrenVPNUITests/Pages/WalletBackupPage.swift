//
//  WalletBackupPage.swift
//  WarrenVPNUITests
//
//  Created by Warren on 2026-06-14.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Page objects for the two BIP39 wallet screens:
//    - `WalletMnemonicDisplayPage` (generated phrase + "I have written
//      them down" confirm), shown after "Generate new wallet".
//    - `WalletMnemonicInputPage` (phrase field + "Restore wallet"),
//      shown after "I already have a recovery phrase".
//  Both are fully client-side (Keychain only), so no partner API is
//  needed to drive them.
//

import Foundation
import UIKit
import XCTest

/// The freshly generated recovery phrase display + backup gate.
class WalletMnemonicDisplayPage: Page {
    @discardableResult override init(_ app: XCUIApplication) {
        super.init(app)

        self.pageElement = app.buttons[.walletMnemonicConfirmButton]
        waitForPageToBeShown()
    }

    @discardableResult func tapCopyButton() -> Self {
        app.buttons[AccessibilityIdentifier.walletMnemonicCopyButton].tap()
        return self
    }

    /// Ticks the "I have written down my recovery phrase" acknowledgement
    /// that gates the confirm button on the creation backup screen.
    @discardableResult func tapAcknowledgeToggle() -> Self {
        app.buttons[AccessibilityIdentifier.walletBackupAcknowledgeToggle].tap()
        return self
    }

    @discardableResult func tapConfirmWrittenDownButton() -> Self {
        // The creation flow gates the confirm button behind the explicit
        // acknowledgement row, then asks for three words of the phrase; both
        // are answered here so callers do not have to care about the gate.
        let words = displayedWords()
        let toggle = app.buttons[AccessibilityIdentifier.walletBackupAcknowledgeToggle]
        let gated = toggle.exists
        if gated, toggle.value as? String == "0" {
            toggle.tap()
        }
        app.buttons[AccessibilityIdentifier.walletMnemonicConfirmButton].tap()
        if gated {
            answerBackupCheck(words: words)
        }
        return self
    }

    /// How many words the grid shows.
    func displayedWordCount() -> Int {
        displayedWords().count
    }

    /// The phrase as the grid shows it, by one-based position: each word cell
    /// reads "<position>. <word>" to VoiceOver.
    private func displayedWords() -> [Int: String] {
        var words: [Int: String] = [:]
        let cells = app.staticTexts.matching(NSPredicate(format: "label MATCHES %@", "^[0-9]+\\. [a-z]+$"))
        for cell in cells.allElementsBoundByIndex {
            let parts = cell.label.split(separator: " ")
            if let position = Int(parts[0].dropLast()) {
                words[position] = String(parts[1])
            }
        }
        return words
    }

    /// Gives back the words the check asks for, each field labelled with its
    /// one-based position, and continues. The words are pasted: typed, they
    /// would land in the activity log, and the wallet they belong to is live
    /// on the backend the build talks to. Return moves to the next field, as
    /// on a small iPhone where the keyboard covers the fields under the first,
    /// and closes the keyboard from the last.
    private func answerBackupCheck(words: [Int: String]) {
        let fields = app.textFields.matching(identifier: AccessibilityIdentifier.walletBackupCheckWordField.asString)
        XCTAssertTrue(fields.firstMatch.waitForExistence(timeout: 5))
        for field in fields.allElementsBoundByIndex {
            let digits = field.label.filter(\.isNumber)
            guard let position = Int(digits), let word = words[position] else {
                XCTFail("backup check field without a known position: \(field.label)")
                return
            }
            // Return scrolls the next field above the action bar. Tapped
            // before the scroll ends, the field was still under the bar and
            // its edit menu never opened (Burmese, on an iPhone 17).
            let action = app.buttons[AccessibilityIdentifier.walletBackupCheckContinueButton]
            let settled = Date().addingTimeInterval(3)
            while field.frame.maxY > action.frame.minY, Date() < settled {
                RunLoop.current.run(until: Date().addingTimeInterval(0.2))
            }
            XCTAssertLessThanOrEqual(
                field.frame.maxY, action.frame.minY, "word \(position) is hidden behind the action bar")
            field.paste(word, in: app)
            field.typeText("\n")
        }
        app.buttons[AccessibilityIdentifier.walletBackupCheckContinueButton].tap()
    }
}

extension XCUIElement {
    /// Enters text into an empty field through the pasteboard and the field's
    /// edit menu, for text that must stay out of the logs: typed text is
    /// written to the test's activity log, a paste is logged as a tap. The
    /// pasteboard is emptied again once the field holds the text.
    func paste(_ text: String, in app: XCUIApplication) {
        UIPasteboard.general.string = text
        defer { UIPasteboard.general.items = [] }
        // The edit menu of an empty field opens on Paste. Its label changes
        // with the language the app runs in, and iOS 26 dropped its glyph;
        // a paste shortcut types nothing under a keyboard layout without a V.
        let paste = app.menuItems.firstMatch
        // The first tap focuses the field, the second on a focused field
        // opens its edit menu; a long press is the way in where neither did.
        tap()
        if !paste.waitForExistence(timeout: 1.5) {
            tap()
        }
        if !paste.waitForExistence(timeout: 1.5) {
            press(forDuration: 1.2)
        }
        XCTAssertTrue(paste.waitForExistence(timeout: 5), "the field offers no edit menu")
        paste.tap()
        XCTAssertNotEqual((value as? String) ?? "", "", "the field did not take the pasted text")
    }
}

/// The recovery phrase input (12 or 24 words) + restore submit.
class WalletMnemonicInputPage: Page {
    @discardableResult override init(_ app: XCUIApplication) {
        super.init(app)

        self.pageElement = app.textViews[AccessibilityIdentifier.walletMnemonicPhraseField]
        waitForPageToBeShown()
    }

    /// Types the whole space-separated phrase into the one field the screen
    /// has. There used to be twelve, which is why a 24-word phrase could not
    /// be entered at all.
    @discardableResult func enterFullPhrase(_ mnemonic: String) -> Self {
        let field = app.textViews[AccessibilityIdentifier.walletMnemonicPhraseField]
        field.tap()
        field.typeText(mnemonic)
        return self
    }

    /// Puts a phrase that must stay out of the logs in the field.
    @discardableResult func pasteFullPhrase(_ mnemonic: String) -> Self {
        app.textViews[AccessibilityIdentifier.walletMnemonicPhraseField].paste(mnemonic, in: app)
        return self
    }

    /// Whether the Restore button is offered for what is currently typed.
    var isRestoreEnabled: Bool {
        app.buttons[AccessibilityIdentifier.walletMnemonicRestoreSubmitButton].isEnabled
    }

    @discardableResult func tapRestoreWalletButton() -> Self {
        app.buttons[AccessibilityIdentifier.walletMnemonicRestoreSubmitButton].tap()
        return self
    }
}

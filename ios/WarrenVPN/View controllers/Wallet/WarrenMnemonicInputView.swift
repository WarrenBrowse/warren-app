//
//  WarrenMnemonicInputView.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  BIP39 recovery-phrase entry, used during wallet restore and onboarding.
//

import SwiftUI

/// One paste-friendly field for the whole phrase, 12 or 24 words, with a live
/// word counter. One field takes a pasted phrase of either length, where a
/// grid of cells has to know the length first. The Android and desktop
/// clients use a single field for the same reason, and this is their twin
/// (`MnemonicInput.kt`, `MnemonicTextarea.tsx`).
///
/// The screen scrolls: with the keyboard up, the smallest iPhone leaves the
/// field of a 24-word phrase and the button under it less than a screen.
///
/// The field is controlled: `phrase` is the single source of truth and is
/// handed back verbatim, so what the CTA is enabled on is always what is on
/// screen. The phrase is canonicalized on the way OUT, never on the way in;
/// trimming while the user types swallows the space between two words.
///
/// The daemon does the real wordlist and checksum validation; the counter is
/// feedback only.
public struct WarrenMnemonicInputView: View {
    /// Fired with the canonicalized phrase once it is a valid length.
    public var onComplete: (String) -> Void

    @State private var phrase: String = ""

    public init(onComplete: @escaping (String) -> Void) {
        self.onComplete = onComplete
    }

    private var isValidLength: Bool { WarrenMnemonicText.isValidWordCount(phrase) }

    public var body: some View {
        ScrollView {
            content
                .padding()
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Color.Warren.navy)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 16) {
            WarrenWholeWordTitle(text: String(localized: "Restore your account", table: "Wallet"))

            Text(
                String(
                    localized: "Enter your recovery phrase, 12 or 24 words separated by spaces.",
                    table: "Wallet"
                )
            )
            .font(.warrenSmall)
            .foregroundColor(.white.opacity(0.8))
            .fixedSize(horizontal: false, vertical: true)

            WarrenMnemonicPhraseField(text: $phrase)
                .background(
                    RoundedRectangle(cornerRadius: 6)
                        .stroke(borderColor, lineWidth: 1)
                )

            Text(WarrenMnemonicText.counter(for: phrase))
                .font(.warrenTinySemiBold)
                .foregroundColor(.white.opacity(0.6))
                .accessibilityIdentifier("walletMnemonicWordCount")

            // Restoring and opening an account are one gesture here: whoever
            // pastes a phrase that was never used learns it before sending it.
            Text(String(localized: "A phrase that has no Warren account yet opens a new one.", table: "Wallet"))
                .font(.warrenSmall)
                .foregroundColor(.white.opacity(0.8))
                .fixedSize(horizontal: false, vertical: true)

            // Always on screen, disabled until the phrase is a valid length: a
            // button that appears out of nowhere gives the user nothing to aim
            // at while they type.
            Button(action: submit) {
                Text(String(localized: "Restore account", table: "Wallet"))
                    .font(.warrenSmallSemiBold)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .background(isValidLength ? Color.Warren.yellow : Color.gray)
                    .foregroundColor(.black)
                    .cornerRadius(10)
            }
            .disabled(!isValidLength)
            .accessibilityIdentifier(
                AccessibilityIdentifier.walletMnemonicRestoreSubmitButton.asString)
        }
    }

    private var borderColor: Color {
        if phrase.isEmpty { return .gray.opacity(0.5) }
        return isValidLength ? Color.Warren.yellow.opacity(0.6) : .gray.opacity(0.5)
    }

    private func submit() {
        guard isValidLength else { return }
        onComplete(WarrenMnemonicText.normalize(phrase))
    }
}

/// The field a phrase is typed or pasted in. It grows with the phrase, so a
/// pasted 24-word phrase is in view whole for a last look before it is sent.
struct WarrenMnemonicPhraseField: View {
    @Binding var text: String

    // The insets a text view keeps around its text.
    private static let editorInsets = EdgeInsets(top: 8, leading: 5, bottom: 8, trailing: 5)

    var body: some View {
        // A text editor takes the height it is given and reports none of its
        // own. This hidden copy of the phrase, set in the same face with the
        // same insets, gives the field its height, with a spare line for the
        // word being typed.
        Text(verbatim: text + "\n ")
            .font(.jetBrainsMono(.body))
            .padding(Self.editorInsets)
            .frame(maxWidth: .infinity, minHeight: 96, alignment: .topLeading)
            .hidden()
            .overlay(editor)
            .padding(8)
            // BIP39 words are Latin: the phrase starts at the left in every
            // language, as it does on the paper it was written on.
            .environment(\.layoutDirection, .leftToRight)
    }

    private var editor: some View {
        TextEditor(text: $text)
            .font(.jetBrainsMono(.body))
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled(true)
            .scrollContentBackground(.hidden)
            .foregroundColor(.white)
            .accessibilityIdentifier(
                AccessibilityIdentifier.walletMnemonicPhraseField.asString)
            .accessibilityLabel(Text(String(localized: "Recovery phrase", table: "Wallet")))
            // Redacted where the system redacts private content (widgets,
            // the lock screen); a recording or a shared screen is handled
            // by the capture mask below.
            .privacySensitive()
            .modifier(WarrenHiddenWhileCaptured())
    }
}

// Warren brand colors live in `UIColor+Warren.swift` for cross-target
// (UIKit + SwiftUI) consumption.

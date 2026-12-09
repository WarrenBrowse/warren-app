//
//  WarrenWalletTests.swift
//  WarrenVPNTests
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Tests the Swift wrapper around `warren_wallet_ffi` (warren-ios
//  Rust crate -> warren-identity). These exercise real cryptography
//  via the Rust FFI ; they must run on iOS Simulator (the warren-ios
//  staticlib is iOS-target only).
//

@testable import WarrenRustRuntime
import XCTest
@testable import WarrenVPN

final class WarrenWalletTests: XCTestCase {
    /// Generating a fresh wallet yields a valid BIP39 phrase of a length
    /// the import screens open + a 32-byte pubkey + a 32-byte seed.
    func test_generate_producesValidWallet() throws {
        let wallet = try WarrenWallet.generate()

        let words = wallet.revealMnemonic().split(separator: " ")
        XCTAssertTrue([12, 24].contains(words.count), "the import screens open at 12 and 24 words only")
        for word in words {
            XCTAssertGreaterThan(word.count, 0)
        }
        XCTAssertEqual(wallet.seed.count, 32)
        XCTAssertEqual(wallet.publicKey.count, 32)
    }

    /// Two `generate` calls produce different mnemonics (entropy works).
    func test_generate_isNonDeterministic() throws {
        let a = try WarrenWallet.generate()
        let b = try WarrenWallet.generate()
        XCTAssertNotEqual(a.revealMnemonic(), b.revealMnemonic())
        XCTAssertNotEqual(a.publicKey, b.publicKey)
    }

    /// Loading the same mnemonic twice yields the same seed + pubkey
    /// (warren-identity HKDF determinism, foundational invariant).
    func test_fromMnemonic_isDeterministic() throws {
        let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        let a = try WarrenWallet.fromMnemonic(mnemonic)
        let b = try WarrenWallet.fromMnemonic(mnemonic)
        XCTAssertEqual(a.seed, b.seed)
        XCTAssertEqual(a.publicKey, b.publicKey)
    }

    /// A word of any BIP-39 list is a phrase word through the bridge, accented
    /// as typed or decomposed, and a misspelling or a word without its accents
    /// is not: the engine's reader rule, not a list the app carries.
    func test_isPhraseWord_followsTheEngineReaderRule() {
        XCTAssertTrue(WarrenWallet.isPhraseWord("abandon"))
        XCTAssertTrue(WarrenWallet.isPhraseWord("min\u{e9}ral"))
        XCTAssertTrue(WarrenWallet.isPhraseWord("mine\u{301}ral"))
        XCTAssertTrue(WarrenWallet.isPhraseWord("\u{901A}"))
        XCTAssertFalse(WarrenWallet.isPhraseWord("mineral"))
        XCTAssertFalse(WarrenWallet.isPhraseWord("abandn"))
        XCTAssertFalse(WarrenWallet.isPhraseWord(""))
        XCTAssertFalse(WarrenWallet.isPhraseWord("abandon about"))
    }

    /// Different mnemonics produce different keys.
    func test_fromMnemonic_differentMnemonics_produceDifferentKeys() throws {
        let m1 = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        let m2 = "legal winner thank year wave sausage worth useful legal winner thank yellow"
        let a = try WarrenWallet.fromMnemonic(m1)
        let b = try WarrenWallet.fromMnemonic(m2)
        XCTAssertNotEqual(a.seed, b.seed)
        XCTAssertNotEqual(a.publicKey, b.publicKey)
    }

    /// Malformed mnemonics throw `.invalidMnemonic`.
    func test_fromMnemonic_rejectsInvalidPhrases() {
        let invalid = [
            "",                                                                              // empty
            "too short phrase",                                                              // not 12 words
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon zoooo",   // bad word
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon", // bad checksum
        ]
        for phrase in invalid {
            XCTAssertThrowsError(try WarrenWallet.fromMnemonic(phrase), "Expected '\(phrase)' to be rejected") { error in
                XCTAssertTrue(error is WarrenWalletError)
            }
        }
    }

    /// Whitespace + casing tolerance during mnemonic loading.
    func test_fromMnemonic_trimsWhitespace() throws {
        let canonical = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        let padded = "  \(canonical)  \n"
        let a = try WarrenWallet.fromMnemonic(canonical)
        let b = try WarrenWallet.fromMnemonic(padded)
        XCTAssertEqual(a.seed, b.seed)
    }

    /// `forgetSecret` clears the in-memory mnemonic. (Heap can't be
    /// reliably wiped in Swift, but the reference drop is testable.)
    func test_forgetSecret_clearsMnemonic() throws {
        let wallet = try WarrenWallet.generate()
        XCTAssertFalse(wallet.revealMnemonic().isEmpty)
        wallet.forgetSecret()
        XCTAssertEqual(wallet.revealMnemonic(), "")
    }

    /// `publicKeyHex` is exactly 64 lower-case hex chars (32 bytes ×
    /// 2 nibbles). Matches Ed25519 wire format consumed by Warren
    /// exit allowlists + support tooling.
    func test_publicKeyHex_isCanonical64CharLowerHex() throws {
        let wallet = try WarrenWallet.generate()
        let hex = wallet.publicKeyHex
        XCTAssertEqual(hex.count, 64, "Expected exactly 64 hex characters for 32-byte Ed25519 pubkey")
        // All chars must be 0-9 or a-f (lower-case only).
        let allowed = CharacterSet(charactersIn: "0123456789abcdef")
        XCTAssertTrue(
            hex.unicodeScalars.allSatisfy { allowed.contains($0) },
            "publicKeyHex must be lower-case hex only, got: \(hex)"
        )
    }

    /// `publicKeyHex` matches the raw `publicKey` byte-by-byte when
    /// re-decoded. Round-trip sanity check.
    func test_publicKeyHex_roundTripMatchesRawBytes() throws {
        let wallet = try WarrenWallet.generate()
        let hex = wallet.publicKeyHex
        // Re-decode the hex back to bytes.
        var decoded = [UInt8]()
        var index = hex.startIndex
        while index < hex.endIndex {
            let next = hex.index(index, offsetBy: 2)
            guard let byte = UInt8(hex[index..<next], radix: 16) else {
                XCTFail("Invalid hex byte at \(hex[index..<next])")
                return
            }
            decoded.append(byte)
            index = next
        }
        XCTAssertEqual(Data(decoded), wallet.publicKey)
    }

    /// `publicKeyAddress` is a Warren SS58 address: `wb`-prefixed,
    /// 47-49 chars, base58 charset. Computed by the Rust SS58 codec
    /// (`warren_wallet_pubkey_ss58`).
    func test_publicKeyAddress_isWarrenSS58Address() throws {
        let wallet = try WarrenWallet.generate()
        let address = wallet.publicKeyAddress
        XCTAssertTrue(address.hasPrefix("wb"), "address must start with `wb`, got \(address)")
        XCTAssertTrue(
            (47...49).contains(address.count),
            "Warren SS58 address must be 47-49 chars, got \(address.count) (\(address))"
        )
        XCTAssertTrue(address.isWarrenAddress, "address must pass isWarrenAddress: \(address)")
    }

    /// `publicKeyAddress` is deterministic for a given mnemonic
    /// (warren-identity HKDF + SS58 codec determinism).
    func test_publicKeyAddress_isDeterministic() throws {
        let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        let a = try WarrenWallet.fromMnemonic(mnemonic)
        let b = try WarrenWallet.fromMnemonic(mnemonic)
        XCTAssertEqual(a.publicKeyAddress, b.publicKeyAddress)
        XCTAssertFalse(a.publicKeyAddress.isEmpty)
    }

    /// Different mnemonics produce different SS58 addresses.
    func test_publicKeyAddress_differsAcrossWallets() throws {
        let a = try WarrenWallet.fromMnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        )
        let b = try WarrenWallet.fromMnemonic(
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        )
        XCTAssertNotEqual(a.publicKeyAddress, b.publicKeyAddress)
    }
}

/// The API's `account_closed` answer: the account moved to another recovery
/// phrase. The app logs the wallet out of the device and the login screen says
/// why, under the key every platform shares.
final class WarrenAccountClosedTests: XCTestCase {
    private static let closedAddress = "wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB"
    private static let otherAddress = "wb5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQ"
    private static let english =
        "This account moved to another recovery phrase. Sign in with the new phrase to keep using Warren."
    private static let french =
        "Ce compte a été déplacé vers une autre phrase de récupération. "
        + "Connectez-vous avec la nouvelle phrase pour continuer à utiliser Warren."

    private func closed() -> WarrenAccountClosed {
        WarrenAccountClosed(isClosed: { $0 == WarrenAccountClosedTests.closedAddress })
    }

    @MainActor
    func testAnAccountClosedRefusalLogsTheWalletOutAndTheLoginScreenSaysItMoved() async {
        let closed = closed()
        var loggedOut = false

        let acted = await closed.takeIn(address: Self.closedAddress) { loggedOut = true }

        XCTAssertTrue(acted)
        XCTAssertTrue(loggedOut, "the wallet leaves the device")
        XCTAssertEqual(closed.loginNotice, Self.english, "the login screen says account_closed")

        closed.didSignIn()
        XCTAssertNil(closed.loginNotice, "a sign-in with the new phrase clears it")
    }

    @MainActor
    func testAWalletTheApiDidNotCloseStays() async {
        let closed = closed()
        var loggedOut = false

        let acted = await closed.takeIn(address: Self.otherAddress) { loggedOut = true }
        let actedWithoutWallet = await closed.takeIn(address: nil) { loggedOut = true }

        XCTAssertFalse(acted)
        XCTAssertFalse(actedWithoutWallet)
        XCTAssertFalse(loggedOut)
        XCTAssertNil(closed.loginNotice)
    }

    func testTheRustRecordNamesNoWalletInAProcessTheApiNeverAnswered() {
        XCTAssertFalse(Self.closedAddress.withCString { warren_account_closed($0) })
        XCTAssertFalse("not an address".withCString { warren_account_closed($0) })
    }

    func testTheMessageIsInEveryShippedLanguageWithoutALongDash() throws {
        let data = try Data(contentsOf: Self.iosDir.appendingPathComponent("Assets/Localizable.xcstrings"))
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: Any])
        let entry = try XCTUnwrap(strings["account_closed"] as? [String: Any])
        let localizations = try XCTUnwrap(entry["localizations"] as? [String: Any])
        let values: [String: String] = localizations.reduce(into: [:]) { values, localization in
            let unit = (localization.value as? [String: Any])?["stringUnit"] as? [String: Any]
            values[localization.key] = unit?["value"] as? String
        }

        XCTAssertEqual(values["en"], Self.english)
        XCTAssertEqual(values["fr"], Self.french)
        // The update refusal ships in every language the app does.
        let reference = try XCTUnwrap(strings["account_update_required"] as? [String: Any])
        let languages = try XCTUnwrap(reference["localizations"] as? [String: Any]).keys
        for language in languages {
            XCTAssertFalse((values[language] ?? "").isEmpty, "\(language): untranslated")
        }
        let longDashes = ["\u{2013}", "\u{2014}"]
        for (language, value) in values where longDashes.contains(where: value.contains) {
            XCTFail("\(language): a long dash in the message")
        }

        let source = try String(
            contentsOf: Self.iosDir.appendingPathComponent("WarrenVPN/Classes/WarrenWalletLogout.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains("\"account_closed\""), "the login screen reads another key")
    }

    /// `ios/WarrenVPNTests/MullvadVPN/Wallet/WarrenWalletTests.swift`
    private static let iosDir = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
}

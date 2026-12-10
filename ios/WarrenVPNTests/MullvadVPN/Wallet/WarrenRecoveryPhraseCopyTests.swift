//
//  WarrenRecoveryPhraseCopyTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import XCTest

/// A recovery phrase has 12 or 24 words, the length its wallet was created
/// on, so no sentence is written for one length: it may state the two lengths
/// a phrase can have, never one.
///
/// Held on every string catalog in every language, and on the Swift sources
/// too: a key the sources emit and no catalog carries is shown in English
/// everywhere, and a walk of the catalogs alone never sees it.
final class WarrenRecoveryPhraseCopyTests: XCTestCase {
    private static let iosDir = WarrenStringCatalog.iosDir

    /// The sentences that say what a recovery phrase is, where it is entered
    /// and what losing it costs, by the catalog each one lives in.
    static let sentences: [(table: String, key: String)] = [
        ("Onboarding", "Warren uses a non-custodial wallet: your account is a recovery phrase that only you hold."),
        (
            "Onboarding",
            "Write down these words in order and keep them somewhere safe. "
                + "They are the only way to restore your subscription if you lose access to this device."
        ),
        ("Onboarding", "I already have a recovery phrase"),
        ("Wallet", "Your recovery phrase"),
        ("Wallet", "Enter your recovery phrase, 12 or 24 words separated by spaces."),
        ("Wallet", "A phrase that has no Warren account yet opens a new one."),
        (
            "Localizable",
            "Logging out erases this account from this device. There is no email "
                + "or password to log back in, your recovery phrase is the ONLY way to restore it."
        ),
        ("Localizable", "If you have not backed up your recovery phrase, your subscription will be lost permanently."),
        (
            "Settings",
            "Take a screenshot and attach it to your support request. This screen contains no secrets - "
                + "your recovery phrase and wallet seed are never displayed here."
        ),
        (
            "Settings",
            "Warren is a wallet-authenticated, censorship-resistant VPN. "
                + "Your account is a recovery phrase you alone control - "
                + "no email, no payment processor account, no centralised identity."
        ),
    ]

    func testNoCatalogSentenceAboutThePhraseNamesASingleLength() throws {
        let catalogs = try catalogPaths()
        XCTAssertGreaterThanOrEqual(catalogs.count, 4, "only \(catalogs.count) catalogs reached this reader")

        var offenders: [String] = []
        for path in catalogs {
            for (key, localizations) in try WarrenStringCatalog.load(at: path) where isAboutThePhrase(key) {
                if namesASingleLength(key) {
                    offenders.append("\(path.lastPathComponent) key: \(key.prefix(60))")
                }
                for (language, value) in localizations.sorted(by: { $0.key < $1.key }) where namesASingleLength(value) {
                    offenders.append("\(path.lastPathComponent) \(language): \(key.prefix(60))")
                }
            }
        }
        XCTAssertEqual(offenders, [], "\(offenders.count) catalog sentences name one length of the phrase")
    }

    func testNoSourceSentenceAboutThePhraseNamesASingleLength() throws {
        let emitted = try emittedKeys()
        XCTAssertGreaterThanOrEqual(emitted.count, 200, "only \(emitted.count) localized keys reached this reader")

        let offenders =
            emitted
            .filter { isAboutThePhrase($0.key) && namesASingleLength($0.key) }
            .map { "\($0.table): \($0.key.prefix(60))" }
            .sorted()
        XCTAssertEqual(offenders, [], "\(offenders.count) source sentences name one length of the phrase")
    }

    func testEverySentenceIsLocalizedInEveryLanguage() throws {
        var failures: [String] = []
        for (table, key) in Self.sentences {
            let catalog = try WarrenStringCatalog.load(table: table)
            guard let localizations = catalog[key] else {
                failures.append("absent from \(table): \(key.prefix(50))")
                continue
            }
            // English is the source language and the key is the English text,
            // so an entry may carry no "en" localization at all.
            if let english = localizations["en"], english != key {
                failures.append("en: \(key.prefix(50)) does not match its own key")
            }
            for language in Self.languages {
                let value = localizations[language] ?? ""
                if value.isEmpty {
                    failures.append("\(language): untranslated \(key.prefix(50))")
                } else if value.contains("\u{2014}") || value.contains("\u{2013}") {
                    failures.append("\(language): a dash in \(key.prefix(50))")
                }
            }
        }
        XCTAssertEqual(failures, [], "\(failures.count) unlocalized recovery phrase sentences")
    }

    /// A sentence the catalogs carry and no screen emits is a sentence no user
    /// reads: the import screen showed an English-only key for months while
    /// its translated title sat unused in the catalog.
    func testEverySentenceIsEmittedByAScreen() throws {
        let emitted = try emittedKeys()
        let missing = Self.sentences
            .filter { sentence in !emitted.contains { $0.table == sentence.table && $0.key == sentence.key } }
            .map { "\($0.table): \($0.key.prefix(50))" }
        XCTAssertEqual(missing, [], "\(missing.count) sentences are emitted by no screen")
    }

    // MARK: - The phrase screens, key by key

    /// The sources of the screens that show or take a recovery phrase, and of
    /// the chooser and the settings row that lead to them.
    static let phraseScreenSources = [
        "WarrenMnemonicDisplayView", "WarrenMnemonicInputView", "WarrenMnemonicText",
        "WarrenWalletGenerateViewController", "WarrenWalletBackupViewController",
        "WarrenWalletImportViewController", "WarrenWalletInteractor",
        "WarrenWalletLoginCoordinator", "WarrenWalletCoordinator", "OnboardingWizardView",
    ]

    /// A key a screen looks up and its catalog lacks, or carries in English
    /// only, is shown in English to everyone. The keys are taken where Xcode
    /// takes them: the compiler's own extraction for SwiftUI and
    /// `String(localized:)`, which sees a `Text("...")` literal a source
    /// reader misses, and the source for `NSLocalizedString`, which the
    /// compiler does not extract.
    func testEveryKeyOfThePhraseScreensIsTranslatedInEveryLanguage() throws {
        let keys = try phraseScreenKeys()
        XCTAssertGreaterThanOrEqual(keys.count, 60, "only \(keys.count) keys reached this reader")

        var failures: [String] = []
        var catalogs: [String: [String: [String: WarrenStringCatalog.Unit]]] = [:]
        for entry in keys.sorted(by: { ($0.table, $0.key) < ($1.table, $1.key) }) {
            let (table, key) = (entry.table, entry.key)
            if catalogs[table] == nil {
                catalogs[table] = try WarrenStringCatalog.units(table: table)
            }
            guard let localizations = catalogs[table]?[key] else {
                failures.append("absent from \(table): \(key.prefix(50))")
                continue
            }
            for language in Self.languages {
                guard let unit = localizations[language], !unit.value.isEmpty else {
                    failures.append("\(language): no \(table) entry for \(key.prefix(50))")
                    continue
                }
                if unit.state != "translated" {
                    failures.append("\(language): \(unit.state) \(key.prefix(50))")
                } else if unit.value == key, !(Self.sameInEnglish[key]?.contains(language) ?? false) {
                    failures.append("\(language): English left in \(key.prefix(50))")
                }
            }
        }
        XCTAssertEqual(failures, [], "\(failures.count) phrase screen strings are not translated")
    }

    /// The words the languages write as English does.
    private static let sameInEnglish: [String: Set<String>] = [
        "OK": ["da", "de", "es", "fi", "fr", "it", "ja", "my", "nb", "nl", "pl", "pt", "ro", "sv", "tr", "uk"]
    ]

    /// Traditional Chinese has three names for a recovery phrase in these
    /// catalogs; the app uses one, 復原短語, as Android and desktop do.
    func testTraditionalChineseNamesTheRecoveryPhraseOneWay() throws {
        var offenders: [String] = []
        for table in ["Wallet", "Onboarding", "Settings", "Localizable"] {
            for (key, localizations) in try WarrenStringCatalog.load(table: table) {
                guard let value = localizations["zh-Hant"] else { continue }
                if value.contains("片語") || value.contains("助記詞") {
                    offenders.append("\(table): \(key.prefix(50)) reads \(value.prefix(30))")
                }
            }
        }
        XCTAssertEqual(offenders.sorted(), [], "\(offenders.count) strings name the phrase otherwise than 復原短語")
    }

    /// Japanese names the recovery phrase リカバリーフレーズ, as the Android
    /// and desktop catalogs do: never 復元フレーズ, and never a bare フレーズ
    /// where the English names the phrase as the user's own.
    func testJapaneseNamesTheRecoveryPhraseOneWay() throws {
        var offenders: [String] = []
        for table in ["Wallet", "Onboarding", "Settings", "Localizable"] {
            for (key, localizations) in try WarrenStringCatalog.load(table: table) {
                guard let value = localizations["ja"] else { continue }
                let namesThePhrase =
                    key.range(of: #"recovery phrase|mnemonic|my phrase"#, options: [.regularExpression, .caseInsensitive])
                    != nil
                if value.contains("復元フレーズ") || (namesThePhrase && !value.contains("リカバリーフレーズ")) {
                    offenders.append("\(table): \(key.prefix(50)) reads \(value.prefix(30))")
                }
            }
        }
        XCTAssertEqual(offenders.sorted(), [], "\(offenders.count) strings name the phrase otherwise than リカバリーフレーズ")
    }

    // MARK: - One register per language

    // The app speaks to the user in one register per language, the one the
    // Android and desktop catalogs use too and the one the system around the
    // app speaks: German says Sie, Dutch je, Spanish tú, Romanian
    // dumneavoastră and Chinese 您, in every value of every catalog, plural
    // variations included. The strings taken over from upstream and the ones
    // Warren wrote held opposite registers, so a u on one screen sat beside a
    // je on the next and read as two apps, until 2026-12-10.

    func testEveryGermanStringAddressesTheReaderAsSie() throws {
        try assertOneRegister(in: "de", otherRegister: Self.words(Self.informalGerman))
    }

    func testEveryDutchStringAddressesTheReaderAsJe() throws {
        try assertOneRegister(in: "nl", otherRegister: Self.formalDutch)
    }

    func testEverySpanishStringAddressesTheReaderAsTu() throws {
        try assertOneRegister(in: "es", otherRegister: Self.words(Self.formalSpanish))
    }

    func testEveryRomanianStringAddressesTheReaderAsDumneavoastra() throws {
        try assertOneRegister(in: "ro", otherRegister: Self.words(Self.informalRomanian))
    }

    func testEveryChineseStringAddressesTheReaderAsNin() throws {
        try assertOneRegister(in: "zh-Hans", otherRegister: "你")
        try assertOneRegister(in: "zh-Hant", otherRegister: "你")
    }

    private func assertOneRegister(
        in language: String, otherRegister pattern: String, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let otherRegister = try NSRegularExpression(pattern: pattern, options: .caseInsensitive)
        var values: [(String, String)] = []
        for path in try catalogPaths() {
            values += try WarrenStringCatalog.values(of: language, at: path)
                .map { ("\(path.lastPathComponent): \($0.key.prefix(50))", $0.value) }
        }
        XCTAssertGreaterThanOrEqual(
            values.count, 900, "only \(values.count) \(language) strings reached this reader", file: file, line: line)

        let offenders = values.filter { _, value in
            otherRegister.firstMatch(in: value, range: NSRange(value.startIndex..<value.endIndex, in: value)) != nil
        }
        .map(\.0)
        XCTAssertEqual(
            offenders.sorted(), [], "\(offenders.count) \(language) strings take the other register",
            file: file, line: line)
    }

    /// Whole words, case aside: a form inside a longer word does not count,
    /// and a hyphen ends a word, so the "ți" of "Verifică-ți" does.
    private static func words(_ forms: [String]) -> String {
        #"(?<!\p{L})("# + forms.joined(separator: "|") + #")(?!\p{L})"#
    }

    /// The informal pronouns, the verb forms that go with du, and the
    /// informal imperatives the German catalogs of the three platforms have
    /// used, the same list as the Android and desktop tests. Each imperative
    /// is a form no string needs in another sense, which is why the noun
    /// Versuche is told apart by the "es" of "versuche es erneut".
    private static let informalGerman = [
        "du", "dich", "dir", "dein", "deine", "deinen", "deinem", "deiner", "deines",
        "euch", "euer", "eure", "euren", "eurem", "eurer", "eures",
        "hast", "bist", "kannst", "willst", "musst", "möchtest",
        "gib", "tippe", "speichere", "bestätige", "versuche es", "prüfe", "überprüfe", "schreibe",
        "schreib", "bewahre", "wähle", "verbinde", "leite", "richte", "kaufe", "starte", "aktiviere",
        "aktualisiere", "öffne", "melde", "warte", "wende", "lies", "kopiere", "entferne", "schalte",
        "trenne", "erreiche", "sende", "fordere", "setze", "lege", "lehne", "begrenze", "beginne",
        "erfahre", "werde", "nutze", "wechsle", "lass", "löse", "klicke", "drücke", "ändere", "füge",
        "probiere", "vergiss",
    ]

    /// The formal pronouns: every formal Dutch sentence says u or uw. A u
    /// after a number is an hour ("24 u"), which stays.
    private static let formalDutch = #"(?<!\p{L})(?<!\d )(u|uw|uzelf)(?!\p{L})"#

    /// Usted, and the formal imperatives the Spanish catalogs have used. A
    /// bare formal imperative is also a third person subjunctive ("cuando el
    /// dispositivo se desconecte", "permite que la aplicación elija"), so the
    /// list holds the forms with an attached pronoun, which only an imperative
    /// takes, and the few bare ones no string uses in the third person.
    private static let formalSpanish = [
        "usted", "ustedes", "haga clic", "intente", "introduzca", "pulse", "toque",
        "inténtelo", "infórmelo", "asegúrese", "conéctese", "desconéctese", "reconéctese", "póngase",
        "actívelo", "desactívelo", "habilítelo", "deshabilítela", "cámbielo", "quítelo", "déjelo",
        "configúrelo", "úselo", "corríjalo", "anótelas", "guárdelas", "ciérrela",
    ]

    /// The informal pronouns and possessives, the verb forms that go with tu,
    /// and the informal imperatives no string needs as a third person:
    /// "încearcă" alone is also what Warren does ("Warren încearcă în
    /// continuare").
    private static let informalRomanian = [
        "tu", "te", "ți", "îți", "ție", "tău", "ta", "tale", "tăi",
        "poți", "vrei", "ești", "fii", "introdu", "încearcă din nou", "verifică conexiunea",
    ]

    // MARK: - What counts

    private static let languages = [
        "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb",
        "nl", "pl", "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-Hans", "zh-Hant",
    ]

    // Twelve and twenty-four in the digits the catalogs write numbers in:
    // Western, Arabic-Indic, Persian and Burmese.
    private static let twelve = ["12", "١٢", "۱۲", "၁၂"]
    private static let twentyFour = ["24", "٢٤", "۲۴", "၂၄"]

    /// Judged on the English key: the translations follow their key.
    private func isAboutThePhrase(_ key: String) -> Bool {
        key.range(of: #"phrase|mnemonic|\bwords?\b|-word"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    private func namesASingleLength(_ text: String) -> Bool {
        Self.twelve.contains(where: text.contains) != Self.twentyFour.contains(where: text.contains)
    }

    // MARK: - Reading the catalogs and the sources

    private func files(withExtension pathExtension: String) throws -> [URL] {
        let enumerator = try XCTUnwrap(
            FileManager.default.enumerator(
                at: Self.iosDir,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            ))
        var found: [URL] = []
        for case let url as URL in enumerator {
            if url.lastPathComponent == "build" {
                enumerator.skipDescendants()
            } else if url.pathExtension == pathExtension {
                found.append(url)
            }
        }
        return found.sorted { $0.path < $1.path }
    }

    private func catalogPaths() throws -> [URL] {
        try files(withExtension: "xcstrings")
    }

    /// Every key the app sources hand to `String(localized:)` or
    /// `NSLocalizedString`, with the table it is looked up in. A key written
    /// as literals joined by `+` is read whole.
    private func emittedKeys() throws -> [TableKey] {
        try files(withExtension: "swift")
            .filter { !$0.path.contains("Tests/") }
            .flatMap { try localizedKeys(in: $0) }
    }

    private func phraseScreenKeys() throws -> Set<TableKey> {
        let sources = try files(withExtension: "swift").filter {
            !$0.path.contains("Tests/")
                && Self.phraseScreenSources.contains($0.deletingPathExtension().lastPathComponent)
        }
        XCTAssertEqual(sources.count, Self.phraseScreenSources.count, "a phrase screen source was not found")
        return Set(try sources.flatMap { try localizedKeys(in: $0) })
    }

    /// The keys one source looks up: `String(localized:)` and
    /// `NSLocalizedString` in their table, and the string literals SwiftUI
    /// takes as a key of the `Localizable` table (`Text("...")`, a button's
    /// title, an accessibility label or value).
    private func localizedKeys(in path: URL) throws -> [TableKey] {
        let literal = #""((?:[^"\\]|\\.)*)""#
        let pattern = try NSRegularExpression(
            pattern: #"(?:localized:|NSLocalizedString\()\s*("#
                + literal + #"(?:\s*\+\s*"# + literal + #")*)"#
                + #"(?:\s*,\s*(?:table|tableName):\s*"(\w+)")?"#)
        let swiftUIKey = try NSRegularExpression(
            pattern: #"(?:(?<![\w.])(?:Text|Label|Button|Toggle|TextField|SecureField|Link|Section|Menu|Picker)"#
                + #"|\.(?:navigationTitle|accessibilityLabel|accessibilityHint|accessibilityValue|help))"#
                + #"\(\s*(?![^()"]*verbatim:)(?:[^()"]*\?\s*)?"# + literal)
        let part = try NSRegularExpression(pattern: literal)

        let source = try String(contentsOf: path, encoding: .utf8)
        let whole = NSRange(source.startIndex..<source.endIndex, in: source)
        var keys: [TableKey] = []
        for match in pattern.matches(in: source, range: whole) {
            guard let joined = Range(match.range(at: 1), in: source) else { continue }
            let literals = String(source[joined])
            let key = part.matches(
                in: literals, range: NSRange(literals.startIndex..<literals.endIndex, in: literals)
            )
            .compactMap { Range($0.range(at: 1), in: literals).map { String(literals[$0]) } }
            .joined()
            .replacingOccurrences(of: #"\""#, with: "\"")
            let table = Range(match.range(at: 4), in: source).map { String(source[$0]) } ?? "Localizable"
            keys.append(TableKey(table: table, key: key))
        }
        for match in swiftUIKey.matches(in: source, range: whole) {
            guard let key = Range(match.range(at: 1), in: source) else { continue }
            keys.append(TableKey(table: "Localizable", key: String(source[key])))
        }
        return keys
    }

    /// The compiler extracts what SwiftUI looks up on its own, and the reader
    /// above stands in for it on every run: the two agree on the phrase
    /// screens whenever the build that runs this test has left its
    /// extraction (`<source>.stringsdata`) beside its objects.
    func testTheSourceReaderSeesEveryKeyTheCompilerExtracts() throws {
        let builtProducts = ProcessInfo.processInfo.environment["__XCODE_BUILT_PRODUCTS_DIR_PATHS"]
        guard let first = builtProducts?.split(separator: ":").first else {
            throw XCTSkip("run under xcodebuild, which names the build products")
        }
        let products = URL(fileURLWithPath: String(first), isDirectory: true)
        let objects = products.deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Intermediates.noindex/WarrenVPN.build")
            .appendingPathComponent(products.lastPathComponent)
            .appendingPathComponent("WarrenVPN.build/Objects-normal")
        let architectures = try FileManager.default.contentsOfDirectory(at: objects, includingPropertiesForKeys: nil)
        let read = try phraseScreenKeys()

        var unseen: [String] = []
        var extracted = 0
        for source in Self.phraseScreenSources {
            let file = try XCTUnwrap(
                architectures.map { $0.appendingPathComponent("\(source).stringsdata") }
                    .first { FileManager.default.fileExists(atPath: $0.path) },
                "no extraction of \(source) under \(objects.path)")
            let root = try XCTUnwrap(
                try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
            let tables = try XCTUnwrap(root["tables"] as? [String: [[String: Any]]])
            for (table, entries) in tables {
                for entry in entries {
                    guard let key = entry["key"] as? String else { continue }
                    extracted += 1
                    if !read.contains(TableKey(table: table, key: key)) {
                        unseen.append("\(source) \(table): \(key.prefix(50))")
                    }
                }
            }
        }
        XCTAssertGreaterThanOrEqual(extracted, 40, "the compiler extracted \(extracted) keys only")
        XCTAssertEqual(unseen.sorted(), [], "the source reader misses keys the compiler extracts")
    }
}

private struct TableKey: Hashable {
    let table: String
    let key: String
}

/// The string catalogs as the checkout holds them, read as key to (language
/// to value).
enum WarrenStringCatalog {
    /// `ios/WarrenVPNTests/MullvadVPN/Wallet/WarrenRecoveryPhraseCopyTests.swift`
    static let iosDir = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()

    static func load(table: String) throws -> [String: [String: String]] {
        try load(at: iosDir.appendingPathComponent("Assets/\(table).xcstrings"))
    }

    struct Unit {
        let state: String
        let value: String
    }

    /// Key to (language to its state and value), for the checks that care
    /// whether a value was translated or only copied.
    static func units(table: String) throws -> [String: [String: Unit]] {
        let path = iosDir.appendingPathComponent("Assets/\(table).xcstrings")
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: Any])
        return strings.reduce(into: [:]) { catalog, entry in
            let localizations = (entry.value as? [String: Any])?["localizations"] as? [String: Any] ?? [:]
            catalog[entry.key] = localizations.reduce(into: [:]) { units, localization in
                guard let unit = (localization.value as? [String: Any])?["stringUnit"] as? [String: Any],
                    let value = unit["value"] as? String
                else { return }
                units[localization.key] = Unit(state: unit["state"] as? String ?? "", value: value)
            }
        }
    }

    static func load(at path: URL) throws -> [String: [String: String]] {
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: Any])
        return strings.reduce(into: [:]) { catalog, entry in
            let localizations = (entry.value as? [String: Any])?["localizations"] as? [String: Any] ?? [:]
            catalog[entry.key] = localizations.reduce(into: [:]) { values, localization in
                guard let unit = (localization.value as? [String: Any])?["stringUnit"] as? [String: Any],
                    let value = unit["value"] as? String
                else { return }
                values[localization.key] = value
            }
        }
    }

    /// Every value one language holds in the catalog at `path`, by key, the
    /// plural and device variations included.
    static func values(of language: String, at path: URL) throws -> [(key: String, value: String)] {
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String: Any])
        let strings = try XCTUnwrap(root["strings"] as? [String: Any])
        return strings.flatMap { entry -> [(key: String, value: String)] in
            let localization = ((entry.value as? [String: Any])?["localizations"] as? [String: Any])?[language]
            return unitValues(in: localization).map { (key: entry.key, value: $0) }
        }
    }

    private static func unitValues(in node: Any?) -> [String] {
        if let list = node as? [Any] {
            return list.flatMap { unitValues(in: $0) }
        }
        guard let object = node as? [String: Any] else { return [] }
        let own = ((object["stringUnit"] as? [String: Any])?["value"] as? String).map { [$0] } ?? []
        return own + object.filter { $0.key != "stringUnit" }.values.flatMap { unitValues(in: $0) }
    }
}

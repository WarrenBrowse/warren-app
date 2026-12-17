//
//  WarrenWalletInteractorTests.swift
//  WarrenVPNTests
//
//  Created by Warren on 2026-05-22.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Tests for `WarrenWalletInteractor` helpers that don't require
//  biometric authentication. Covers `publicKeyHex()` sync path
//  (Keychain → mnemonic → pubkey hex round-trip).
//

import XCTest
@testable import WarrenVPN

@testable import WarrenRustRuntime

@MainActor
final class WarrenWalletInteractorTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        // Clean Keychain state so each test starts isolated.
        try? WarrenWalletKeychain.delete()
    }

    override func tearDown() async throws {
        try? WarrenWalletKeychain.delete()
        try await super.tearDown()
    }

    func test_publicKeyHex_returnsNil_whenNoWalletPersisted() {
        let interactor = WarrenWalletInteractor()
        XCTAssertNil(interactor.publicKeyHex(), "Expected nil when no wallet is in Keychain")
    }

    func test_publicKeyHex_returns64CharLowerHex_whenWalletExists() throws {
        // Persist a wallet first.
        let wallet = try WarrenWallet.generate()
        try WarrenWalletKeychain.save(mnemonic: wallet.revealMnemonic())
        let expected = wallet.publicKeyHex
        wallet.forgetSecret()

        let interactor = WarrenWalletInteractor()
        let hex = interactor.publicKeyHex()
        XCTAssertEqual(hex, expected, "publicKeyHex should match the wallet's pubkey")
        XCTAssertEqual(hex?.count, 64)
    }

    func test_publicKeyHex_isStableAcrossMultipleCalls() throws {
        let wallet = try WarrenWallet.generate()
        try WarrenWalletKeychain.save(mnemonic: wallet.revealMnemonic())
        wallet.forgetSecret()

        let interactor = WarrenWalletInteractor()
        let first = interactor.publicKeyHex()
        let second = interactor.publicKeyHex()
        let third = interactor.publicKeyHex()
        XCTAssertNotNil(first)
        XCTAssertEqual(first, second)
        XCTAssertEqual(second, third)
    }

    func test_publicKeyAddress_returnsNil_whenNoWalletPersisted() {
        let interactor = WarrenWalletInteractor()
        XCTAssertNil(interactor.publicKeyAddress(), "Expected nil when no wallet is in Keychain")
    }

    func test_publicKeyAddress_returnsWarrenSS58Address_whenWalletExists() throws {
        let wallet = try WarrenWallet.generate()
        try WarrenWalletKeychain.save(mnemonic: wallet.revealMnemonic())
        let expected = wallet.publicKeyAddress
        wallet.forgetSecret()

        let interactor = WarrenWalletInteractor()
        let address = interactor.publicKeyAddress()
        XCTAssertEqual(address, expected, "publicKeyAddress should match the wallet's SS58 address")
        XCTAssertEqual(address?.isWarrenAddress, true)
    }

    func test_publicKeyShort_returnsNil_whenNoWallet() {
        let interactor = WarrenWalletInteractor()
        XCTAssertNil(interactor.publicKeyShort())
    }

    func test_publicKeyShort_formatsAsFirst6EllipsisLast6_whenWalletExists() throws {
        let wallet = try WarrenWallet.generate()
        try WarrenWalletKeychain.save(mnemonic: wallet.revealMnemonic())
        let fullAddress = wallet.publicKeyAddress
        wallet.forgetSecret()

        let interactor = WarrenWalletInteractor()
        let short = interactor.publicKeyShort()
        XCTAssertNotNil(short)
        XCTAssertEqual(short, "\(fullAddress.prefix(6))\u{2026}\(fullAddress.suffix(6))")
        // Total length : 6 + 1 (ellipsis) + 6 = 13
        XCTAssertEqual(short?.count, 13)
    }
    // MARK: - Beta access granted at creation

    func test_aWalletCreatedInABetaBuildIsGrantedItsBetaAccessAndTheCallerIsTold() async throws {
        let recorder = VoucherRedemptionRecorder(answer: .success(Date(timeIntervalSinceNow: 86_400)))
        let events = GrantEvents(answer: expectation(description: "grant answered"))
        let interactor = WarrenWalletInteractor(
            isBetaBuild: true,
            voucherRedemption: { seed, code in recorder.redeem(seed: seed, code: code) },
            betaGrant: events.observer
        )
        let (mnemonic, seed) = try generatedWallet()

        let saved = await save(mnemonic, with: interactor, events: events)

        XCTAssertNil(saved.failure)
        await fulfillment(of: [try XCTUnwrap(events.answer)], timeout: 5)
        XCTAssertEqual(events.log, ["requested", "saved", "granted"])
        XCTAssertEqual(recorder.codes, [""], "the grant is the empty voucher, redeemed once")
        XCTAssertEqual(recorder.seeds, [seed], "the grant goes to the wallet just created")
    }

    func test_aWalletCreatedInAProdBuildIsNotGranted() async throws {
        let recorder = VoucherRedemptionRecorder(answer: .success(Date(timeIntervalSinceNow: 86_400)))
        let events = GrantEvents(answer: nil)
        let interactor = WarrenWalletInteractor(
            isBetaBuild: false,
            voucherRedemption: { seed, code in recorder.redeem(seed: seed, code: code) },
            betaGrant: events.observer
        )
        let (mnemonic, _) = try generatedWallet()

        let saved = await save(mnemonic, with: interactor, events: events)
        await drain(interactor)

        XCTAssertNil(saved.failure)
        XCTAssertEqual(recorder.codes, [])
        XCTAssertEqual(events.log, ["saved"], "no grant, so nothing is pending")
    }

    func test_aRestoredWalletIsNotGrantedItsBetaAccess() async throws {
        let recorder = VoucherRedemptionRecorder(answer: .success(Date(timeIntervalSinceNow: 86_400)))
        let events = GrantEvents(answer: nil)
        let interactor = WarrenWalletInteractor(
            isBetaBuild: true,
            voucherRedemption: { seed, code in recorder.redeem(seed: seed, code: code) },
            betaGrant: events.observer
        )
        let (mnemonic, _) = try generatedWallet()

        let imported = await withCheckedContinuation { continuation in
            interactor.importMnemonic(mnemonic) { continuation.resume(returning: $0) }
        }
        await drain(interactor)

        XCTAssertNil(imported.failure)
        XCTAssertEqual(recorder.codes, [])
        XCTAssertEqual(events.log, [], "no grant, so nothing is pending")
    }

    func test_aRefusedGrantLeavesTheCreatedWalletSavedAndTellsTheCaller() async throws {
        let recorder = VoucherRedemptionRecorder(
            answer: .failure(.server(status: 400, message: "server returned status 400"))
        )
        let events = GrantEvents(answer: expectation(description: "grant answered"))
        let interactor = WarrenWalletInteractor(
            isBetaBuild: true,
            voucherRedemption: { seed, code in recorder.redeem(seed: seed, code: code) },
            betaGrant: events.observer
        )
        let (mnemonic, _) = try generatedWallet()

        let saved = await save(mnemonic, with: interactor, events: events)

        XCTAssertNil(saved.failure)
        await fulfillment(of: [try XCTUnwrap(events.answer)], timeout: 5)
        XCTAssertTrue(WarrenWalletKeychain.exists())
        XCTAssertEqual(recorder.codes, [""], "the grant was attempted")
        XCTAssertEqual(events.log, ["requested", "saved", "refused"])
    }

    private func generatedWallet() throws -> (mnemonic: String, seed: Data) {
        let wallet = try WarrenWallet.generate()
        defer { wallet.forgetSecret() }
        return (wallet.revealMnemonic(), wallet.seed)
    }

    private func save(
        _ mnemonic: String,
        with interactor: WarrenWalletInteractor,
        events: GrantEvents
    ) async -> Result<Void, WarrenWalletInteractorError> {
        await withCheckedContinuation { continuation in
            interactor.saveMnemonic(mnemonic) { result in
                events.log.append("saved")
                continuation.resume(returning: result)
            }
        }
    }

    /// Waits until every call queued on the interactor before this one has
    /// run, the grant included: the interactor runs them in order on one queue.
    private func drain(_ interactor: WarrenWalletInteractor) async {
        await withCheckedContinuation { continuation in
            interactor.loadMnemonicForOnboardingBackup { _ in continuation.resume() }
        }
    }

    /// Shown when the device offers neither biometrics nor a passcode, which
    /// used to be an English literal in every language.
    func testTheAuthenticationUnavailableMessageIsLocalized() throws {
        let german = try XCTUnwrap(Bundle.main.path(forResource: "de", ofType: "lproj").flatMap(Bundle.init(path:)))

        XCTAssertEqual(
            WarrenWalletInteractor.authenticationUnavailableMessage(bundle: german),
            "Die Authentifizierung ist auf diesem Gerät nicht verfügbar."
        )
    }

    /// The system shows this text when the app first reaches the local
    /// network. It read the Mullvad sentence about testing "a new method".
    func testTheLocalNetworkPermissionSaysWhatTheAppUsesItFor() throws {
        let key = "NSLocalNetworkUsageDescription"
        let english = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: key) as? String)
        XCTAssertEqual(
            english,
            "Lets the app test and use a proxy you add under API access when that proxy is on your local network."
        )
        let languages = Bundle.main.localizations.filter { $0 != "en" && $0 != "Base" }
        XCTAssertEqual(languages.count, 23)
        for language in languages {
            let bundle = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj").flatMap(Bundle.init(path:)))
            let value = bundle.localizedString(forKey: key, value: nil, table: "InfoPlist")
            XCTAssertNotEqual(value, key, "\(language): missing")
            XCTAssertNotEqual(value, english, "\(language): untranslated")
            XCTAssertFalse(value.contains("\u{2014}") || value.contains("\u{2013}"), "\(language): dash")
        }
        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertTrue(french.localizedString(forKey: key, value: nil, table: "InfoPlist").contains("proxy"))
    }
}

/// Records, in order, what the caller of a creation hears: the grant
/// requested, the creation's own completion, and the grant's answer.
@MainActor
private final class GrantEvents {
    var log: [String] = []
    let answer: XCTestExpectation?

    init(answer: XCTestExpectation?) {
        self.answer = answer
    }

    var observer: WarrenBetaGrantObserver {
        WarrenBetaGrantObserver(
            requested: { [self] in log.append("requested") },
            answered: { [self] granted in
                log.append(granted ? "granted" : "refused")
                answer?.fulfill()
            }
        )
    }
}

/// Stands in for the warren-api voucher call and records what it was handed.
private final class VoucherRedemptionRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var recordedCodes: [String] = []
    private var recordedSeeds: [Data] = []
    private let answer: Result<Date, WarrenAccountError>

    init(answer: Result<Date, WarrenAccountError>) {
        self.answer = answer
    }

    var codes: [String] { lock.withLock { recordedCodes } }
    var seeds: [Data] { lock.withLock { recordedSeeds } }

    func redeem(seed: Data, code: String) -> Result<Date, WarrenAccountError> {
        lock.withLock {
            recordedCodes.append(code)
            recordedSeeds.append(seed)
        }
        return answer
    }
}

private extension Result {
    var failure: Failure? {
        if case let .failure(error) = self { return error }
        return nil
    }
}

/// Deleting the account asks for the end of the wallet address, which the
/// account "number" holds: an SS58 address in base58, letters included, and
/// not always a multiple of four characters long.
@MainActor
final class AccountDeletionViewModelTests: XCTestCase {
    /// Real addresses of both lengths the check used to trip on: one whose
    /// last four characters hold a letter, one whose length leaves a
    /// partial group of four at the end.
    private func realAddresses() throws -> [String] {
        try [
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong",
        ].map { phrase in
            let wallet = try WarrenWallet.fromMnemonic(phrase)
            defer { wallet.forgetSecret() }
            return wallet.publicKeyAddress
        }
    }

    func test_theLastFourCharactersOfTheAddressUnlockDeletion() throws {
        for address in try realAddresses() {
            let viewModel = AccountDeletionViewModel(
                backEnd: MockAccountDeletionBackEnd(accountNumber: address)
            )
            viewModel.enteredAccountNumberSuffix = String(address.suffix(4))

            XCTAssertTrue(viewModel.canDelete, "address of \(address.count) characters")
            XCTAssertEqual(try viewModel.validate(input: String(address.suffix(4))).get(), address)
        }
    }

    func test_otherCharactersDoNotUnlockDeletion() throws {
        let address = try XCTUnwrap(realAddresses().first)
        let viewModel = AccountDeletionViewModel(backEnd: MockAccountDeletionBackEnd(accountNumber: address))
        let wrong = String(address.suffix(5).prefix(4))
        viewModel.enteredAccountNumberSuffix = wrong

        XCTAssertFalse(viewModel.canDelete)
        XCTAssertThrowsError(try viewModel.validate(input: wrong).get())
    }
}

/// The account leaves the server first and this device after: a deletion the
/// server refuses leaves the wallet in place, so the user keeps what they paid
/// for, and the words of each stop are Android's.
final class WarrenAccountDeletionTests: XCTestCase {
    private final class Calls: @unchecked Sendable {
        var logOuts = 0
    }

    func test_aDeletionTheServerRefusesLogsNothingOutAndSaysNothingChanged() async {
        let calls = Calls()
        let deletion = WarrenAccountDeletion(
            deleteOnServer: { false },
            logOut: {
                calls.logOuts += 1
                return true
            }
        )

        await assertDeletion(deletion, stopsWith: .notDeleted)
        XCTAssertEqual(calls.logOuts, 0, "a refused deletion must leave the wallet on this device")
        XCTAssertEqual(
            AccountDeletionError.notDeleted.errorDescription,
            NSLocalizedString("Could not delete the account. Nothing was changed. Try again.", comment: "")
        )
    }

    func test_aDeletionTheServerTookLogsThisDeviceOut() async throws {
        let calls = Calls()
        let deletion = WarrenAccountDeletion(
            deleteOnServer: { true },
            logOut: {
                calls.logOuts += 1
                return true
            }
        )

        try await deletion.run()

        XCTAssertEqual(calls.logOuts, 1)
    }

    func test_aWalletThatStaysAfterTheServerDeletedTheAccountAsksToLogOut() async {
        let deletion = WarrenAccountDeletion(deleteOnServer: { true }, logOut: { false })

        await assertDeletion(deletion, stopsWith: .deletedWalletKept)
        XCTAssertEqual(
            AccountDeletionError.deletedWalletKept.errorDescription,
            NSLocalizedString(
                "The account was deleted from Warren's servers, but this device is still logged in. Log out to finish.",
                comment: ""
            )
        )
    }

    private func assertDeletion(
        _ deletion: WarrenAccountDeletion,
        stopsWith expected: AccountDeletionError,
        file: StaticString = #filePath,
        line: UInt = #line
    ) async {
        do {
            try await deletion.run()
            XCTFail("the deletion went through", file: file, line: line)
        } catch {
            XCTAssertEqual(error as? AccountDeletionError, expected, file: file, line: line)
        }
    }
}

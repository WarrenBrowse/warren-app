//
//  WarrenWalletInteractor.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Business logic for the Warren wallet flow. Bridges between the
//  Swift UI layer (via Coordinators + ViewControllers) and the
//  Rust-backed FFI (`WarrenWallet` in WarrenRustRuntime) + iOS Keychain
//  (`WarrenWalletKeychain`). Keeps view controllers thin.
//

import Foundation
import LocalAuthentication
import WarrenLogging
import WarrenRustRuntime

/// Errors emitted by `WarrenWalletInteractor`.
public enum WarrenWalletInteractorError: Error, Equatable {
    /// BIP39 phrase failed to parse / verify.
    case invalidMnemonic
    /// The phrase is neither 12 nor 24 words. Held apart from
    /// `invalidMnemonic` because the remedy is different: count the words
    /// again, rather than check their spelling and order.
    case wrongWordCount
    /// Generation failed (RNG / FFI).
    case generationFailed
    /// Keychain operation failed.
    case keychain(WarrenWalletKeychainError)
    /// Biometric/passcode authentication denied or unavailable.
    case authenticationFailed(String)
    /// No wallet has been provisioned yet.
    case noWallet
    /// A warren-api account call (subscription / voucher / delete)
    /// failed. Carries the underlying transport / server error.
    case account(WarrenAccountError)

    public static func == (lhs: WarrenWalletInteractorError, rhs: WarrenWalletInteractorError) -> Bool {
        switch (lhs, rhs) {
        case (.invalidMnemonic, .invalidMnemonic),
            (.wrongWordCount, .wrongWordCount),
            (.generationFailed, .generationFailed),
            (.noWallet, .noWallet):
            return true
        case (.keychain(let a), .keychain(let b)):
            return a == b
        case (.authenticationFailed(let a), .authenticationFailed(let b)):
            return a == b
        case (.account(let a), .account(let b)):
            return a == b
        default:
            return false
        }
    }
}

/// What a caller hears of the beta grant of a wallet the interactor created.
public struct WarrenBetaGrantObserver: Sendable {
    /// Runs on the main actor before the creation's completion, so whatever
    /// the completion triggers (the first subscription read) already knows a
    /// grant is on its way.
    let requested: @Sendable @MainActor () -> Void
    /// Runs on the main actor once the server answered: `true` when granted.
    let answered: @Sendable @MainActor (_ granted: Bool) -> Void

    public init(
        requested: @escaping @Sendable @MainActor () -> Void,
        answered: @escaping @Sendable @MainActor (_ granted: Bool) -> Void
    ) {
        self.requested = requested
        self.answered = answered
    }
}

/// Business-logic facade for the Warren wallet lifecycle. All async
/// methods are `Sendable`-safe and execute on a non-main queue to avoid
/// blocking the UI ; results are surfaced via `@MainActor`-isolated
/// completion handlers.
public final class WarrenWalletInteractor: @unchecked Sendable {
    /// The warren-api voucher call (`WarrenAccountClient.redeemVoucher`), held
    /// as a seam so tests observe the redemption without reaching the network.
    typealias VoucherRedemption = @Sendable (_ seed: Data, _ code: String) -> Result<Date, WarrenAccountError>

    private let logger = Logger(label: "WarrenWalletInteractor")
    private let queue = DispatchQueue(label: "WarrenWalletInteractor", qos: .userInitiated)
    private let isBetaBuild: Bool
    private let voucherRedemption: VoucherRedemption
    private let betaGrant: WarrenBetaGrantObserver?

    /// `betaGrant` hears the beta grant of a wallet this interactor creates.
    public convenience init(betaGrant: WarrenBetaGrantObserver? = nil) {
        self.init(
            isBetaBuild: WarrenProductAnchors.current.name == "beta",
            voucherRedemption: WarrenAccountClient.redeemVoucher,
            betaGrant: betaGrant
        )
    }

    init(
        isBetaBuild: Bool,
        voucherRedemption: @escaping VoucherRedemption,
        betaGrant: WarrenBetaGrantObserver? = nil
    ) {
        self.isBetaBuild = isBetaBuild
        self.voucherRedemption = voucherRedemption
        self.betaGrant = betaGrant
    }

    /// Synchronously loads the wallet's canonical **Warren SS58
    /// address** (`wb…`) from the Keychain. Returns `nil` if no wallet
    /// is present or the Keychain entry is unreadable. This is the
    /// user-facing identity (display, copy, support) ; for the raw hex
    /// form use `publicKeyHex()`.
    ///
    /// The public key is non-secret per Ed25519 cryptography ; no
    /// biometric prompt is required (in contrast to
    /// `loadMnemonicWithAuth(reason:completion:)` which gates on
    /// Face ID / Touch ID because the mnemonic IS secret). The seed
    /// material is zeroed via `forgetSecret()` immediately after
    /// derivation.
    public func publicKeyAddress() -> String? {
        guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
            let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
        else {
            return nil
        }
        let address = wallet.publicKeyAddress
        wallet.forgetSecret()
        return address.isEmpty ? nil : address
    }

    /// Synchronously loads the wallet pubkey as a lower-case hex string
    /// from the Keychain. Returns `nil` if no wallet is present or the
    /// Keychain entry is unreadable. Retained for low-level diagnostics ;
    /// prefer `publicKeyAddress()` for anything user-facing.
    public func publicKeyHex() -> String? {
        guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
            let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
        else {
            return nil
        }
        let hex = wallet.publicKeyHex
        wallet.forgetSecret()
        return hex
    }

    /// Convenience : `wb7kgy…hP9DnB` short form of the wallet SS58
    /// address (first 6 + `…` + last 6). Used in compact UI surfaces
    /// (Diagnostic info row, App Group status) where the full address
    /// would wrap. Returns `nil` when no wallet exists. The full
    /// address - not this short form - must be used for copy / share.
    public func publicKeyShort() -> String? {
        guard let address = publicKeyAddress() else { return nil }
        return address.shortWarrenAddress
    }

    /// Returns true if a wallet entry exists in the Keychain. Safe to
    /// call from the main actor (does not trigger a biometric prompt).
    public func walletExists() -> Bool {
        WarrenWalletKeychain.exists()
    }

    /// Generates a new BIP39 mnemonic via the Rust FFI, at the engine's
    /// new-wallet length.
    /// Does NOT persist ; caller decides whether to save after user
    /// confirms the backup step.
    public func generateMnemonic(
        completion: @escaping @Sendable @MainActor (Result<String, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            do {
                let wallet = try WarrenWallet.generate()
                let mnemonic = wallet.revealMnemonic()
                Task { @MainActor in
                    completion(.success(mnemonic))
                }
            } catch {
                self?.logger.error("generateMnemonic failed: \(error)")
                Task { @MainActor in
                    completion(.failure(.generationFailed))
                }
            }
        }
    }

    /// Validates an existing mnemonic + persists it to the Keychain.
    public func importMnemonic(
        _ mnemonic: String,
        completion: @escaping @Sendable @MainActor (Result<Void, WarrenWalletInteractorError>) -> Void
    ) {
        // Checked here rather than only in the view: the interactor is also the
        // entry point for the deep link and the UI tests, and a phrase of the
        // wrong length is worth naming as such before the daemon answers with
        // the generic "invalid".
        guard WarrenMnemonicText.isValidWordCount(mnemonic) else {
            Task { @MainActor in
                completion(.failure(.wrongWordCount))
            }
            return
        }
        queue.async { [weak self] in
            do {
                _ = try WarrenWallet.fromMnemonic(mnemonic)
                try WarrenWalletKeychain.save(mnemonic: mnemonic)
                Task { @MainActor in
                    completion(.success(()))
                }
            } catch let kcErr as WarrenWalletKeychainError {
                self?.logger.error("importMnemonic Keychain error: \(kcErr)")
                Task { @MainActor in
                    completion(.failure(.keychain(kcErr)))
                }
            } catch {
                self?.logger.error("importMnemonic invalid: \(error)")
                Task { @MainActor in
                    completion(.failure(.invalidMnemonic))
                }
            }
        }
    }

    /// Persists a freshly generated mnemonic to the Keychain, then, in a beta
    /// build, grants the new wallet its beta access without waiting for it.
    public func saveMnemonic(
        _ mnemonic: String,
        completion: @escaping @Sendable @MainActor (Result<Void, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            do {
                try WarrenWalletKeychain.save(mnemonic: mnemonic)
                let grantObserver = self?.isBetaBuild == true ? self?.betaGrant : nil
                Task { @MainActor in
                    grantObserver?.requested()
                    completion(.success(()))
                }
                self?.grantBetaAccessToCreatedWallet()
            } catch let kcErr as WarrenWalletKeychainError {
                self?.logger.error("saveMnemonic Keychain error: \(kcErr)")
                Task { @MainActor in
                    completion(.failure(.keychain(kcErr)))
                }
            } catch {
                Task { @MainActor in
                    completion(.failure(.keychain(.secStatus(-1))))
                }
            }
        }
    }

    /// Loads the wallet mnemonic from the Keychain WITHOUT an
    /// authentication prompt, for the first-run onboarding backup
    /// reminder only. Acceptable there because the phrase was already
    /// on screen seconds earlier in the same session (shown at creation
    /// or typed at restore), and the desktop wizard behaves the same.
    /// Every later reveal (Settings) must keep using
    /// `loadMnemonicWithAuth(reason:completion:)`.
    public func loadMnemonicForOnboardingBackup(
        completion: @escaping @Sendable @MainActor (Result<String, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async {
            do {
                let mnemonic = try WarrenWalletKeychain.load()
                Task { @MainActor in
                    completion(.success(mnemonic))
                }
            } catch WarrenWalletKeychainError.notFound {
                Task { @MainActor in
                    completion(.failure(.noWallet))
                }
            } catch let kcErr as WarrenWalletKeychainError {
                Task { @MainActor in
                    completion(.failure(.keychain(kcErr)))
                }
            } catch {
                Task { @MainActor in
                    completion(.failure(.keychain(.secStatus(-1))))
                }
            }
        }
    }

    /// Why the phrase cannot be revealed when the device offers neither
    /// biometrics nor a passcode and the system gives no reason.
    static func authenticationUnavailableMessage(bundle: Bundle = .main) -> String {
        NSLocalizedString(
            "Authentication is unavailable on this device.",
            tableName: "Wallet",
            bundle: bundle,
            comment: "The device offers neither biometrics nor a passcode."
        )
    }

    /// Loads the wallet mnemonic from the Keychain after biometric or
    /// passcode authentication.
    ///
    /// `reason` is shown in the Face ID / Touch ID system prompt and
    /// MUST be localized by the caller.
    public func loadMnemonicWithAuth(
        reason: String,
        completion: @escaping @Sendable @MainActor (Result<String, WarrenWalletInteractorError>) -> Void
    ) {
        let context = LAContext()
        var error: NSError?
        let policy: LAPolicy = .deviceOwnerAuthentication
        guard context.canEvaluatePolicy(policy, error: &error) else {
            let message = error?.localizedDescription ?? Self.authenticationUnavailableMessage()
            Task { @MainActor in
                completion(.failure(.authenticationFailed(message)))
            }
            return
        }
        context.evaluatePolicy(policy, localizedReason: reason) { [weak self] success, evalError in
            guard let self else { return }
            if success {
                self.queue.async {
                    do {
                        let mnemonic = try WarrenWalletKeychain.load()
                        Task { @MainActor in
                            completion(.success(mnemonic))
                        }
                    } catch WarrenWalletKeychainError.notFound {
                        Task { @MainActor in
                            completion(.failure(.noWallet))
                        }
                    } catch let kcErr as WarrenWalletKeychainError {
                        Task { @MainActor in
                            completion(.failure(.keychain(kcErr)))
                        }
                    } catch {
                        Task { @MainActor in
                            completion(.failure(.keychain(.secStatus(-1))))
                        }
                    }
                }
            } else {
                let message = evalError?.localizedDescription ?? "Authentication denied"
                Task { @MainActor in
                    completion(.failure(.authenticationFailed(message)))
                }
            }
        }
    }

    /// Fetches the wallet's subscription expiry from warren-api (signed
    /// `GET /v1/subscription`), the Warren-native replacement for the
    /// Mullvad account-expiry REST call. A wallet with no bound
    /// subscription (HTTP 404) resolves to the Unix epoch, which the
    /// account chrome renders as "out of time" (aligned with the desktop
    /// `account-data-cache` no-subscription treatment).
    ///
    /// Runs off the main thread and loads the seed silently: the wallet
    /// Keychain item is `WhenUnlockedThisDeviceOnly` (not biometric
    /// gated), matching the tunnel which signs with the same key
    /// continuously. The seed never leaves this queue.
    public func fetchSubscriptionExpiry(
        completion: @escaping @Sendable (Result<Date, WarrenWalletInteractorError>) -> Void
    ) {
        #if DEBUG
            // Sim UI tests drive connect flows with unfunded throwaway
            // wallets; this override keeps them past the out-of-time gate.
            if ProcessInfo.processInfo.environment["WARREN_QA_ASSUME_SUBSCRIBED"] == "1" {
                queue.async { completion(.success(.distantFuture)) }
                return
            }
        #endif
        queue.async { [weak self] in
            guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
                let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
            else {
                completion(.failure(.noWallet))
                return
            }
            defer { wallet.forgetSecret() }
            switch WarrenAccountClient.subscription(seed: wallet.seed) {
            case let .success(.active(expiry)):
                completion(.success(expiry))
            case .success(.none):
                completion(.success(Date(timeIntervalSince1970: 0)))
            case let .failure(error):
                self?.logger.error("subscription fetch failed: \(error)")
                completion(.failure(.account(error)))
            }
        }
    }

    /// Redeems a subscription voucher against warren-api (unsigned
    /// `POST /v1/register`), binding this wallet's pubkey to a new
    /// subscription. Returns the new expiry. The Warren-native
    /// replacement for the Mullvad voucher submission. The voucher code
    /// is never logged.
    public func redeemVoucher(
        code: String,
        completion: @escaping @Sendable (Result<Date, WarrenWalletInteractorError>) -> Void
    ) {
        let voucherRedemption = voucherRedemption
        queue.async { [weak self] in
            guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
                let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
            else {
                completion(.failure(.noWallet))
                return
            }
            defer { wallet.forgetSecret() }
            switch voucherRedemption(wallet.seed, code) {
            case let .success(expiry):
                completion(.success(expiry))
            case let .failure(error):
                self?.logger.error("voucher redemption failed: \(error)")
                completion(.failure(.account(error)))
            }
        }
    }

    /// A beta wallet is granted its access the moment it is created, as the
    /// desktop account layer does: a first run that never reaches a voucher
    /// entry would otherwise leave the wallet unknown to the API and every
    /// screen saying "out of time". The empty voucher asks the server for its
    /// beta auto-voucher; the call is idempotent, and a failure is left to the
    /// out-of-time and voucher screens, which retry. A restored wallet is
    /// never granted here: it already holds what it was given or bought.
    private func grantBetaAccessToCreatedWallet() {
        guard isBetaBuild else { return }
        let logger = logger
        let betaGrant = betaGrant
        redeemVoucher(code: "") { result in
            switch result {
            case .success:
                Task { @MainActor in betaGrant?.answered(true) }
            case let .failure(error):
                let reason = Self.grantFailureClass(error)
                logger.info("beta access not granted at creation (\(reason)), left to the out-of-time screen")
                Task { @MainActor in betaGrant?.answered(false) }
            }
        }
    }

    /// The class of a failed grant, for the log: never the server's text,
    /// which could echo what the request carried.
    private static func grantFailureClass(_ error: WarrenWalletInteractorError) -> String {
        switch error {
        case let .account(.server(status, _)): return "status \(status)"
        case .account(.transport): return "transport"
        case .account(.banned): return "banned"
        case .account(.invalidInput): return "input"
        case .noWallet: return "no wallet"
        default: return "other"
        }
    }

    /// Mints an Apple StoreKit payment session (signed
    /// `POST /v1/payments/apple/init`) bound to this wallet and returns
    /// the session UUID to use as the StoreKit `appAccountToken`. The
    /// backend resolves that token back to this wallet at check time, so
    /// Apple never sees the pubkey.
    public func storeKitInitPayment(
        completion: @escaping @Sendable (Result<String, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
                let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
            else {
                completion(.failure(.noWallet))
                return
            }
            defer { wallet.forgetSecret() }
            switch WarrenAccountClient.storeKitInit(seed: wallet.seed) {
            case let .success(token):
                completion(.success(token))
            case let .failure(error):
                self?.logger.error("storekit init failed: \(error)")
                completion(.failure(.account(error)))
            }
        }
    }

    /// Submits an Apple StoreKit 2 signed transaction JWS (signed
    /// `POST /v1/payments/apple/check`). The backend verifies the JWS
    /// against Apple's root CA and credits this wallet's subscription.
    /// Returns the new expiry. The JWS is never logged.
    public func submitStoreKitTransaction(
        jws: String,
        completion: @escaping @Sendable (Result<Date, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
                let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
            else {
                completion(.failure(.noWallet))
                return
            }
            defer { wallet.forgetSecret() }
            switch WarrenAccountClient.storeKitCheck(seed: wallet.seed, jws: jws) {
            case let .success(expiry):
                completion(.success(expiry))
            case let .failure(error):
                self?.logger.error("storekit check failed: \(error)")
                completion(.failure(.account(error)))
            }
        }
    }

    /// Deletes the wallet's subscription server-side (signed
    /// `DELETE /v1/account`). Does NOT touch the local Keychain wallet;
    /// callers wipe the wallet separately via `forgetWallet`.
    public func deleteServerAccount(
        completion: @escaping @Sendable (Result<Void, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            guard let mnemonic = try? WarrenWalletKeychain.loadSecure(),
                let wallet = try? WarrenWallet.fromMnemonic(mnemonic)
            else {
                completion(.failure(.noWallet))
                return
            }
            defer { wallet.forgetSecret() }
            // The forum link goes first, signed by the wallet, so it does not
            // outlive the account (GDPR erasure). Best effort: a failure here
            // never blocks the deletion.
            if !WarrenForumActivityClient.unlink(seed: wallet.seed) {
                self?.logger.info("forum unlink before account deletion did not succeed")
            }
            switch WarrenAccountClient.deleteAccount(seed: wallet.seed) {
            case .success:
                completion(.success(()))
            case let .failure(error):
                self?.logger.error("account deletion failed: \(error)")
                completion(.failure(.account(error)))
            }
        }
    }

    /// Removes the wallet from the Keychain. Use carefully : irreversible
    /// without the BIP39 backup phrase.
    public func forgetWallet(
        completion: @escaping @Sendable @MainActor (Result<Void, WarrenWalletInteractorError>) -> Void
    ) {
        queue.async { [weak self] in
            do {
                try WarrenWalletKeychain.delete()
                // The forgotten wallet's port-forward standing goes with it.
                WarrenAccountStandingFeed.current?.walletDidLeave()
                Task { @MainActor in
                    completion(.success(()))
                }
            } catch let kcErr as WarrenWalletKeychainError {
                self?.logger.error("forgetWallet Keychain error: \(kcErr)")
                Task { @MainActor in
                    completion(.failure(.keychain(kcErr)))
                }
            } catch {
                Task { @MainActor in
                    completion(.failure(.keychain(.secStatus(-1))))
                }
            }
        }
    }
}

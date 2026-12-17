//
//  AccountDeletionViewModel.swift
//  MullvadVPN
//
//  Created by Mojgan on 2023-07-13.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import SwiftUI
import WarrenRustRuntime

protocol AccountDeletionBackEnd: Sendable {
    var accountNumber: String? { get }

    func deleteAccount(accountNumber: String) async throws
}

/// Why an account deletion stopped short, in the words Android uses.
enum AccountDeletionError: LocalizedError, Equatable {
    /// The server kept the account: nothing changed, on the server or on this
    /// device.
    case notDeleted
    /// The server deleted the account but its wallet is still on this device.
    /// A logout finishes the job.
    case deletedWalletKept

    var errorDescription: String? {
        switch self {
        case .notDeleted:
            NSLocalizedString("Could not delete the account. Nothing was changed. Try again.", comment: "")
        case .deletedWalletKept:
            NSLocalizedString(
                "The account was deleted from Warren's servers, but this device is still logged in. Log out to finish.",
                comment: ""
            )
        }
    }
}

/// Deleting the account removes it from the server first (signed
/// `DELETE /v1/account`, whose answer the Rust FFI reads with the rule Android
/// shares, a 404 included), then logs this device out: a server that kept the
/// account leaves the wallet in place, so the user can still reach what they
/// paid for.
struct WarrenAccountDeletion: Sendable {
    /// Whether the server holds nothing of the account any more.
    var deleteOnServer: @Sendable () async -> Bool
    /// The normal device logout; whether the wallet left the Keychain.
    var logOut: @Sendable () async -> Bool

    func run() async throws {
        guard await deleteOnServer() else { throw AccountDeletionError.notDeleted }
        guard await logOut() else { throw AccountDeletionError.deletedWalletKept }
    }
}

struct TunnelManagerAccountDeletionBackEnd: AccountDeletionBackEnd {
    let tunnelManager: TunnelManager

    var accountNumber: String? {
        tunnelManager.deviceState.accountData?.number
    }

    func deleteAccount(accountNumber: String) async throws {
        let tunnelManager = tunnelManager
        try await WarrenAccountDeletion(
            deleteOnServer: {
                await withCheckedContinuation { continuation in
                    WarrenWalletInteractor().deleteServerAccount { result in
                        continuation.resume(returning: (try? result.get()) != nil)
                    }
                }
            },
            logOut: { await WarrenWalletLogout.perform(tunnelManager: tunnelManager) }
        ).run()
    }
}

struct MockAccountDeletionBackEnd: AccountDeletionBackEnd {
    let accountNumber: String?

    func deleteAccount(accountNumber: String) async throws {}
}

class AccountDeletionViewModel: ObservableObject {
    enum State {
        case initial
        case working
        case failure(Swift.Error)
    }

    enum Error: LocalizedError {
        case invalidInput

        var errorDescription: String? {
            switch self {
            case .invalidInput:
                return NSLocalizedString("The last 4 characters of the wallet address are incorrect", comment: "")
            }
        }
    }

    @Published var accountNumber: String
    @Published var enteredAccountNumberSuffix = ""
    @Published var state: State = .initial

    private let backEnd: AccountDeletionBackEnd

    var onConclusion: ((Bool) -> Void)?

    var tunnelManagerAccountNumber: String {
        backEnd.accountNumber ?? ""
    }

    var accountNumberSuffix: Substring {
        accountNumber.suffix(4)
    }

    convenience init(tunnelManager: TunnelManager, onConclusion: ((Bool) -> Void)? = nil) {
        self.init(
            backEnd: TunnelManagerAccountDeletionBackEnd(tunnelManager: tunnelManager),
            onConclusion: onConclusion
        )
    }

    /// The account "number" is the wallet's SS58 address: base58, letters
    /// included, 47 to 49 characters long. It is shown and matched as is,
    /// never split into the groups of four of a numeric account number.
    init(backEnd: AccountDeletionBackEnd, onConclusion: ((Bool) -> Void)? = nil) {
        self.backEnd = backEnd
        self.accountNumber = backEnd.accountNumber ?? ""
        self.onConclusion = onConclusion
    }

    // for SwiftUI previews
    convenience init(mockAccountNumber: String?) {
        self.init(backEnd: MockAccountDeletionBackEnd(accountNumber: mockAccountNumber))
    }

    var messageText: LocalizedStringKey {
        var attributedAccountNumber: AttributedString {
            return
                (try? AttributedString(
                    markdown: "**\(accountNumber)**",
                    options: AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
                )) ?? AttributedString(accountNumber)
        }
        return LocalizedStringKey("Are you sure you want to delete the account \(attributedAccountNumber)?")
    }

    var statusText: LocalizedStringKey? {
        switch state {
        case let .failure(error):
            LocalizedStringKey(error.localizedDescription)
        case .working:
            LocalizedStringKey("Deleting account...")
        default: nil
        }
    }

    var canDelete: Bool {
        !isWorking && enteredAccountNumberSuffix.count == 4 && accountNumberSuffix == enteredAccountNumberSuffix
    }

    var isWorking: Bool {
        switch state {
        case .working: true
        default: false
        }
    }

    func validate(input: String) -> Result<String, Error> {
        if let deviceAccountNumber = backEnd.accountNumber,
            deviceAccountNumber.count >= 4,
            deviceAccountNumber.suffix(4) == input
        {
            return .success(deviceAccountNumber)
        } else {
            return .failure(Error.invalidInput)
        }
    }

    @MainActor func deleteButtonTapped() {
        switch validate(input: enteredAccountNumberSuffix) {
        case let .success(accountNumber):
            doDelete(accountNumber: accountNumber)
        case let .failure(error):
            state = .failure(error)
        }
    }

    func cancelButtonTapped() {
        self.onConclusion?(false)
    }

    @MainActor func doDelete(accountNumber: String) {
        state = .working
        Task { [weak self] in
            guard let self else { return }
            do {
                try await backEnd.deleteAccount(accountNumber: accountNumber)
                self.state = State.initial
                self.onConclusion?(true)
            } catch {
                self.state = State.failure(error)
            }
        }
    }
}

//
//  WarrenWalletLogout.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import WarrenLogging
import WarrenRustRuntime

/// True sign-out for the wallet identity model: takes the tunnel down, then
/// wipes the wallet from the Keychain. The account screen and the Settings
/// "Log out" row both run it. It does NOT reset `hasCompletedWarrenOnboarding`,
/// so the app lands on the wallet login screen (Create / Restore) rather than
/// the full onboarding wizard, matching the desktop logout behavior.
enum WarrenWalletLogout {
    /// Returns whether the wallet left the Keychain; the rest of the sign-out
    /// runs either way.
    @discardableResult
    @MainActor static func perform(tunnelManager: TunnelManager) async -> Bool {
        let logger = Logger(label: "WarrenWalletLogout")
        await takeTunnelDown(tunnelManager: tunnelManager)
        var removed = true
        do {
            try WarrenWalletKeychain.delete()
        } catch {
            removed = false
            logger.error("Failed to delete wallet on logout: \(error)")
        }
        // The port-forward standing of the wallet that left goes with it, on
        // screen and on disk, rather than at the next poll.
        WarrenAccountStandingFeed.current?.walletDidLeave()
        // A revocation this process learned concerned the wallet that left.
        WarrenDeviceRegistryClient.forgetRevocation()
        // No browsing-history store exists yet; clear it here once one lands.
        return removed
    }

    /// A wallet leaving the device leaves no tunnel behind: every path that
    /// erases the wallet runs this first. Stopping clears On Demand, so the
    /// system cannot relaunch the extension for a wallet that is gone;
    /// unsetting the account then removes the VPN configuration and marks the
    /// device logged out.
    @MainActor static func takeTunnelDown(tunnelManager: TunnelManager) async {
        await withCheckedContinuation { continuation in
            tunnelManager.stopTunnel { _ in continuation.resume() }
        }
        await tunnelManager.unsetAccount(isRemovingProfile: true)
    }
}

/// The login screen's words after the API answered `account_closed`: the
/// account moved to another recovery phrase. The same key names them on
/// desktop and Android.
var warrenAccountClosedMessage: String {
    NSLocalizedString(
        "account_closed",
        value: "This account moved to another recovery phrase. Sign in with the new phrase to keep using Warren.",
        comment: "Login screen, after the app signed out because the server answered that this account moved to another recovery phrase."
    )
}

/// The API's `account_closed` answer: the account moved to another recovery
/// phrase, and no client of the old wallet is accepted again. Treated like a
/// revoked device with the account added: the wallet is logged out of the
/// device, and the login screen says why until the next sign-in.
///
/// Rust records the wallets the API answered that for (in the App Group
/// container, so the extension's answers count too); this reads that record
/// by the wallet's public address, which costs no secret and no request.
final class WarrenAccountClosed: @unchecked Sendable {
    static let shared = WarrenAccountClosed()

    private let isClosed: @Sendable (String) -> Bool
    private let lock = NSLock()
    private var loggedOut = false

    init(isClosed: @escaping @Sendable (String) -> Bool = { address in
        address.withCString { warren_account_closed($0) }
    }) {
        self.isClosed = isClosed
    }

    /// Logs the wallet at `address` out with `logOut` when the API closed its
    /// account, and answers whether it did. No wallet, or one the API did not
    /// close, stays.
    @MainActor
    func takeIn(address: String?, logOut: @MainActor () async -> Void) async -> Bool {
        guard let address, isClosed(address) else { return false }
        await logOut()
        lock.withLock { loggedOut = true }
        return true
    }

    /// A wallet signed in: the login screen no longer says the last one moved.
    func didSignIn() {
        lock.withLock { loggedOut = false }
    }

    /// What the login screen says, `nil` when the last wallet did not leave
    /// for this.
    var loginNotice: String? {
        lock.withLock { loggedOut } ? warrenAccountClosedMessage : nil
    }
}

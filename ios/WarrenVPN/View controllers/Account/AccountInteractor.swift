//
//  AccountInteractor.swift
//  MullvadVPN
//
//  Created by pronebird on 26/10/2022.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import WarrenREST
import WarrenSettings
import WarrenTypes
import Operations

final class AccountInteractor: Sendable {
    let tunnelManager: TunnelManager
    /// The account's devices, for the Devices row and
    /// the list it opens.
    let deviceManaging: any DeviceManaging
    /// Whether the beta grant of a wallet just created is still pending, read
    /// from the out-of-time gate that holds the same state for the routes.
    let betaGrantPending: @Sendable @MainActor () -> Bool

    nonisolated(unsafe) var didReceiveTunnelState: (() -> Void)?
    nonisolated(unsafe) var didReceiveDeviceState: (@Sendable (DeviceState) -> Void)?

    nonisolated(unsafe) private var tunnelObserver: TunnelObserver?

    init(
        tunnelManager: TunnelManager,
        deviceManaging: any DeviceManaging = DeviceManagementInteractor(),
        betaGrantPending: @escaping @Sendable @MainActor () -> Bool = { false }
    ) {
        self.tunnelManager = tunnelManager
        self.deviceManaging = deviceManaging
        self.betaGrantPending = betaGrantPending

        let tunnelObserver =
            TunnelBlockObserver(
                didUpdateTunnelStatus: { [weak self] _, _ in
                    self?.didReceiveTunnelState?()
                },
                didUpdateDeviceState: { [weak self] _, deviceState, _ in
                    self?.didReceiveDeviceState?(deviceState)
                }
            )

        tunnelManager.addObserver(tunnelObserver)

        self.tunnelObserver = tunnelObserver
    }

    var tunnelState: TunnelState {
        tunnelManager.tunnelStatus.state
    }

    var deviceState: DeviceState {
        tunnelManager.deviceState
    }

    /// The Warren wallet SS58 identity shown in place of the Mullvad account
    /// number, or nil when no wallet is provisioned.
    var walletAddress: String? {
        WarrenWalletInteractor().publicKeyAddress()
    }

    func logout() async {
        await WarrenWalletLogout.perform(tunnelManager: tunnelManager)
    }

    /// This device was revoked from another device of the account: the
    /// tunnel comes down and the device reads as revoked, which takes the app
    /// to its revoked screen. The wallet leaves on that screen's "Go to
    /// login", as it does for a revocation the extension learned.
    @MainActor func takeInRevocation() async {
        await withCheckedContinuation { continuation in
            tunnelManager.stopTunnel { _ in continuation.resume() }
        }
        tunnelManager.setDeviceState(.revoked, persist: true)
    }
}

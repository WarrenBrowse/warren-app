//
//  OutOfTimeInteractor.swift
//  MullvadVPN
//
//  Created by pronebird on 26/10/2022.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import WarrenLogging
import WarrenREST
import WarrenSettings
import WarrenTypes
import Operations

final class OutOfTimeInteractor: Sendable {
    private let tunnelManager: TunnelManager

    nonisolated(unsafe) private var tunnelObserver: TunnelObserver?

    nonisolated(unsafe) private let logger = Logger(label: "OutOfTimeInteractor")

    private let accountUpdateTimerInterval: Duration = .minutes(1)
    nonisolated(unsafe) private var accountUpdateTimer: DispatchSourceTimer?

    nonisolated(unsafe) var didReceiveTunnelStatus: (@Sendable (TunnelStatus) -> Void)?
    nonisolated(unsafe) var didAddMoreCredit: (@Sendable () -> Void)?

    init(tunnelManager: TunnelManager) {
        self.tunnelManager = tunnelManager

        let tunnelObserver = TunnelBlockObserver(
            didUpdateTunnelStatus: { [weak self] _, tunnelStatus in
                self?.didReceiveTunnelStatus?(tunnelStatus)
            },
            didUpdateDeviceState: { [weak self] _, deviceState, previousDeviceState in
                let isInactive = previousDeviceState.accountData?.isExpired == true
                let isActive = deviceState.accountData?.isExpired == false
                if isInactive && isActive {
                    self?.didAddMoreCredit?()
                }
            }
        )

        tunnelManager.addObserver(tunnelObserver)

        self.tunnelObserver = tunnelObserver
    }

    var tunnelStatus: TunnelStatus {
        tunnelManager.tunnelStatus
    }

    var deviceState: DeviceState {
        tunnelManager.deviceState
    }

    func stopTunnel() {
        tunnelManager.stopTunnel()
    }

    func updateAccountData() {
        tunnelManager.updateAccountData()
    }

    /// Redeems the empty voucher, the beta grant the wallet's creation and the
    /// onboarding step ask for too, then refreshes the account data so a
    /// granted expiry dismisses the gate. `completion` says whether it was
    /// granted.
    func refreshBetaAccess(completion: @escaping @Sendable (Bool) -> Void) {
        let tunnelManager = tunnelManager
        WarrenWalletInteractor().redeemVoucher(code: "") { result in
            let granted = (try? result.get()) != nil
            if granted {
                tunnelManager.updateAccountData()
            }
            completion(granted)
        }
    }

    func startAccountUpdateTimer() {
        logger.debug(
            "Start polling account updates every \(accountUpdateTimerInterval) second(s)."
        )
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.setEventHandler { [weak self] in
            self?.tunnelManager.updateAccountData()
        }

        accountUpdateTimer?.cancel()
        accountUpdateTimer = timer

        timer.schedule(
            wallDeadline: .now() + accountUpdateTimerInterval,
            repeating: accountUpdateTimerInterval.timeInterval
        )
        timer.activate()
    }

    func stopAccountUpdateTimer() {
        logger.debug(
            "Stop polling account updates."
        )

        accountUpdateTimer?.cancel()
        accountUpdateTimer = nil
    }
}

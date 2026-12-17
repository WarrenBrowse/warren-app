//
//  AccountExpirySystemNotificationProvider.swift
//  MullvadVPN
//
//  Created by pronebird on 03/06/2021.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import WarrenRustRuntime
import WarrenSettings
import WarrenTypes
import UserNotifications

final class AccountExpirySystemNotificationProvider: NotificationProvider, SystemNotificationProvider,
    @unchecked Sendable
{
    private var accountExpiry = AccountExpiry()
    private var tunnelObserver: TunnelBlockObserver?
    private var notificationSettingsObserver: NotificationSettingsObserver?
    private var accountHasExpired = false
    private var isNotificationEnabled: Bool = true
    private let offersPurchase: Bool

    init(
        isNotificationEnabled: Bool,
        notificationSettingsUpdater: NotificationSettingsUpdater,
        tunnelManager: TunnelManager,
        offersPurchase: Bool = WarrenProductAnchors.current.offersPurchase
    ) {
        self.offersPurchase = offersPurchase
        super.init()
        self.isNotificationEnabled = isNotificationEnabled

        let tunnelObserver = TunnelBlockObserver(
            didLoadConfiguration: { [weak self] tunnelManager in
                self?.invalidate(deviceState: tunnelManager.deviceState)
            },
            didUpdateTunnelStatus: { [weak self] tunnelManager, _ in
                self?.checkAccountExpiry(
                    tunnelStatus: tunnelManager.tunnelStatus,
                    deviceState: tunnelManager.deviceState
                )
            },
            didUpdateDeviceState: { [weak self] _, deviceState, _ in
                if self?.accountHasExpired == false {
                    self?.invalidate(deviceState: deviceState)
                }
            }
        )

        tunnelManager.addObserver(tunnelObserver)

        let notificationSettingsObserver = NotificationSettingsObserverBlock(didUpdateSettings: {
            [weak self] notificationSettings in
            guard let self else { return }
            self.isNotificationEnabled = notificationSettings.isAccountNotificationEnabled
        })
        notificationSettingsUpdater.addObserver(notificationSettingsObserver)

        self.tunnelObserver = tunnelObserver
        self.notificationSettingsObserver = notificationSettingsObserver
    }

    override var identifier: NotificationProviderIdentifier {
        .accountExpirySystemNotification
    }

    override var priority: NotificationPriority {
        .high
    }

    // MARK: - SystemNotificationProvider

    var notificationRequest: UNNotificationRequest? {
        let trigger = accountHasExpired ? triggerExpiry : triggerCloseToExpiry

        guard isNotificationEnabled, let trigger, let formattedRemainingDurationBody else {
            return nil
        }

        let content = UNMutableNotificationContent()
        content.title = formattedRemainingDurationTitle
        content.body = formattedRemainingDurationBody
        content.sound = .default

        return UNNotificationRequest(
            identifier: identifier.domainIdentifier,
            content: content,
            trigger: trigger
        )
    }

    var shouldRemovePendingRequests: Bool {
        // Remove pending notifications when account expiry is not set (user logged out)
        shouldRemovePendingOrDeliveredRequests
    }

    var shouldRemoveDeliveredRequests: Bool {
        // Remove delivered notifications when account expiry is not set (user logged out)
        shouldRemovePendingOrDeliveredRequests
    }

    // MARK: - Private

    private var triggerCloseToExpiry: UNNotificationTrigger? {
        guard let triggerDate = accountExpiry.nextTriggerDate(for: .system) else { return nil }

        let dateComponents = Calendar.current.dateComponents(
            [.second, .minute, .hour, .day, .month, .year],
            from: triggerDate
        )

        return UNCalendarNotificationTrigger(dateMatching: dateComponents, repeats: false)
    }

    private var triggerExpiry: UNNotificationTrigger {
        // When scheduling a user notification we need to make sure that the date has not passed
        // when it's actually added to the system. Giving it a few seconds leeway lets us be sure
        // that this is the case.
        let dateComponents = Calendar.current.dateComponents(
            [.second, .minute, .hour, .day, .month, .year],
            from: Date().addingTimeInterval(5)
        )

        return UNCalendarNotificationTrigger(dateMatching: dateComponents, repeats: false)
    }

    private var shouldRemovePendingOrDeliveredRequests: Bool {
        return accountExpiry.expiryDate == nil || !isNotificationEnabled
    }

    private func checkAccountExpiry(tunnelStatus: TunnelStatus, deviceState: DeviceState) {
        if !accountHasExpired {
            if case .accountExpired = tunnelStatus.observedState.blockedState?.reason {
                accountHasExpired = true
            }

            if accountHasExpired {
                invalidate(deviceState: deviceState)
            }
        }
    }

    private func invalidate(deviceState: DeviceState) {
        accountExpiry.expiryDate = deviceState.accountData?.expiry
        invalidate()
    }
}

extension AccountExpirySystemNotificationProvider {
    private var formattedRemainingDurationTitle: String {
        accountHasExpired
            ? NSLocalizedString("Account credit has expired", comment: "")
            : NSLocalizedString("Account credit expires soon", comment: "")
    }

    private var formattedRemainingDurationBody: String? {
        Self.body(
            expired: accountHasExpired,
            daysLeft: accountExpiry.daysRemaining(for: .system)?.day,
            timeLeft: timeLeft,
            offersPurchase: offersPurchase
        )
    }

    /// The notification's body: the time left when the account is close to
    /// expiry (`daysLeft` whole days, `timeLeft` as words), or that it ran out.
    /// The App Store build may not point at a purchase outside the app, so it
    /// states the fact alone, in the out-of-time screen's words once expired.
    static func body(expired: Bool, daysLeft: Int?, timeLeft: String?, offersPurchase: Bool) -> String? {
        if expired {
            guard offersPurchase else {
                return NSLocalizedString("You have no more VPN time left on this account. ", comment: "")
                    .trimmingCharacters(in: .whitespaces)
            }
            return NSLocalizedString(
                "Blocking internet: Your time on this account has expired. "
                    + "To continue using the internet, please add more time or disconnect the VPN.",
                comment: ""
            )
        }
        switch daysLeft {
        case .none:
            return nil
        case 1 where offersPurchase:
            return NSLocalizedString(
                "You have one day left on this account. Please add more time to continue using the VPN.",
                comment: ""
            )
        default:
            return timeLeft.map {
                String(format: NSLocalizedString("You have %@ left on this account.", comment: ""), $0.lowercased())
            }
        }
    }

    private var timeLeft: String? {
        guard
            let expiryDate = accountExpiry.expiryDate,
            let nextTriggerDate = accountExpiry.nextTriggerDate(for: .system)
        else { return nil }

        return CustomDateComponentsFormatting.localizedString(
            from: nextTriggerDate,
            to: expiryDate,
            unitsStyle: .full
        )
    }
}

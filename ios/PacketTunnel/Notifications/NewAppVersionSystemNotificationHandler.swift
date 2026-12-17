//
//  NewAppVersionSystemNotificationHandler.swift
//  MullvadVPN
//
//  Created by Jon Petersson on 2026-02-11.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import UserNotifications
import WarrenLogging
import WarrenREST
import WarrenSettings
import WarrenTypes

final class NewAppVersionSystemNotificationHandler {
    private let appVersionService: AppVersionService
    private let settingsUpdater: SettingsUpdater
    private var observer: SettingsObserverBlock!
    // The extension runs for days and "Force all apps" can be toggled meanwhile.
    // Settings arrive on the tunnel's queue, the version check reads from its task.
    private let lock = NSLock()
    private var forceAllApps: Bool

    init(
        appVersionService: AppVersionService,
        settingsUpdater: SettingsUpdater,
        tunnelSettings: LatestTunnelSettings,
        notify: @escaping () -> Void = NewAppVersionSystemNotificationHandler.sendSystemNotification
    ) {
        self.settingsUpdater = settingsUpdater
        self.appVersionService = appVersionService
        self.forceAllApps = tunnelSettings.includeAllNetworks.includeAllNetworksIsEnabled

        self.observer = SettingsObserverBlock(
            didUpdateSettings: { [weak self] latestTunnelSettings in
                guard let self else { return }
                lock.withLock {
                    forceAllApps = latestTunnelSettings.includeAllNetworks.includeAllNetworksIsEnabled
                }
            }
        )
        self.settingsUpdater.addObserver(observer)

        self.appVersionService.onNewAppVersion = { [weak self] in
            guard let self, lock.withLock({ forceAllApps }) else { return }
            notify()
        }

        appVersionService.scheduleTimer(deadline: .nextCheck)
    }

    static func sendSystemNotification() {
        let content = UNMutableNotificationContent()
        content.title = NSLocalizedString("Update available", comment: "")
        content.body = String(
            format: NSLocalizedString(
                "Disable “%@” or disconnect before updating in order not to lose network connectivity.",
                comment: ""
            ),
            NSLocalizedString("Force all apps", comment: "")
        )

        // When scheduling a user notification we need to make sure that the date has not passed
        // when it's actually added to the system. Giving it a few seconds leeway lets us be sure
        // that this is the case.
        let dateComponents = Calendar.current.dateComponents(
            [.second, .minute, .hour, .day, .month, .year],
            from: Date(timeIntervalSinceNow: 5)
        )
        let trigger = UNCalendarNotificationTrigger(dateMatching: dateComponents, repeats: false)

        let request = UNNotificationRequest(
            identifier: NotificationProviderIdentifier.newAppVersionSystemNotification.domainIdentifier,
            content: content,
            trigger: trigger
        )

        let identifier = request.identifier
        UNUserNotificationCenter.current().add(request) { error in
            if let error {
                Logger(label: "NewAppVersionSystemNoticationHandler").error(
                    "Failed to add notification request with identifier \(identifier). Error: \(error.description)"
                )
            }
        }
    }
}

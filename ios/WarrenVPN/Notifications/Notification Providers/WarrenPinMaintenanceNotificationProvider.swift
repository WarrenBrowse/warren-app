//
//  WarrenPinMaintenanceNotificationProvider.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import UIKit
import WarrenTypes

/// "SERVER MAINTENANCE": the session runs outside the location the user
/// pinned, because the signed exit list withdraws every usable exit there
/// (a rollout drained them, they died, or the operator evicted them).
///
/// The pin yields to that signed withdrawal for as long as it lasts, and the
/// tunnel returns to it on its own once it has served again for a while; the
/// location picker keeps showing the pinned location the whole time, so this
/// banner is what tells the user where the traffic actually leaves. The same
/// notice and words as the desktop app.
///
/// Informational: recovery is automatic, so there is no action button.
final class WarrenPinMaintenanceNotificationProvider: NotificationProvider,
    InAppNotificationProvider
{
    /// How often the level is re-read. It rides the extension's own 2 s
    /// stats tick into the App Group.
    static let pollInterval: TimeInterval = 2

    /// Whether the notice shows: the tunnel says it is connected, and the
    /// extension says the session runs outside the pinned location. In every
    /// other state the tunnel-status notice speaks.
    static func shows(outsidePinnedLocation: Bool, tunnelState: TunnelState) -> Bool {
        guard case .connected = tunnelState else { return false }
        return outsidePinnedLocation
    }

    static var title: String {
        NSLocalizedString("SERVER MAINTENANCE", tableName: "Settings", comment: "")
    }

    static var body: String {
        NSLocalizedString(
            "The servers of the location you chose are under maintenance. You are connected through another location until they are back.",
            tableName: "Settings",
            comment: ""
        )
    }

    private let suiteName: String?
    private let pollInterval: TimeInterval
    private var tunnelObserver: TunnelBlockObserver?
    private var timer: DispatchSourceTimer?
    private var tunnelState: TunnelState = .disconnected
    private var shown = false

    init(
        tunnelManager: TunnelManager,
        suiteName: String? = ApplicationConfiguration.securityGroupIdentifier,
        pollInterval: TimeInterval = WarrenPinMaintenanceNotificationProvider.pollInterval
    ) {
        self.suiteName = suiteName
        self.pollInterval = pollInterval
        super.init()

        let tunnelObserver = TunnelBlockObserver(
            didLoadConfiguration: { [weak self] tunnelManager in
                self?.handle(tunnelManager.tunnelStatus.state)
            },
            didUpdateTunnelStatus: { [weak self] _, tunnelStatus in
                self?.handle(tunnelStatus.state)
            }
        )
        self.tunnelObserver = tunnelObserver
        tunnelManager.addObserver(tunnelObserver)
    }

    deinit {
        timer?.cancel()
    }

    override var identifier: NotificationProviderIdentifier {
        .warrenPinMaintenanceNotificationProvider
    }

    /// Below the tunnel-status provider, which owns the blocked and
    /// no-network cases.
    override var priority: NotificationPriority {
        .high
    }

    var notificationDescriptor: InAppNotificationDescriptor? {
        guard shown else { return nil }
        return InAppNotificationDescriptor(
            identifier: identifier,
            style: .warning,
            title: Self.title,
            body: NSAttributedString(string: Self.body)
        )
    }

    private func handle(_ state: TunnelState) {
        tunnelState = state
        guard case .connected = state else {
            timer?.cancel()
            timer = nil
            publish(false)
            return
        }
        guard timer == nil else { return }

        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now(), repeating: pollInterval)
        timer.setEventHandler { [weak self] in
            self?.poll()
        }
        timer.resume()
        self.timer = timer
    }

    private func poll() {
        publish(Self.shows(outsidePinnedLocation: read(), tunnelState: tunnelState))
    }

    /// The level the extension last broadcast. Absent means on the pin.
    private func read() -> Bool {
        guard let suiteName, let defaults = UserDefaults(suiteName: suiteName) else {
            return false
        }
        return defaults.bool(forKey: WarrenAppGroupKey.outsidePinnedLocation.rawValue)
    }

    private func publish(_ show: Bool) {
        guard show != shown else { return }
        shown = show
        invalidate()
    }
}

//
//  AppRoutes.swift
//  MullvadVPN
//
//  Created by pronebird on 17/08/2023.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Routing
import UIKit

/// Pure routing decision for the wallet identity model. "Logged in" means a
/// wallet exists in the Keychain; the legacy Mullvad account-number login is
/// gone. Order: the forced-update gate (a version below the verified
/// manifest minimum blocks everything else), then terms of service, then a
/// revoked device, then wallet presence (no wallet routes to the Create /
/// Restore login screen), then the one-time onboarding wizard, otherwise
/// the main UI. The wizard runs AFTER login (desktop parity): its wallet
/// step is a backup reminder of the existing phrase, and its subscription
/// step needs the wallet to mint a payment session.
func nextWarrenRoutes(
    updateBlocked: Bool,
    agreedToTOS: Bool,
    onboardingComplete: Bool,
    isRevoked: Bool,
    walletExists: Bool,
    isExpired: Bool
) -> [AppRoute] {
    guard !updateBlocked else { return [.blockedUpdate] }
    guard agreedToTOS else { return [.tos] }
    if isRevoked { return [.revoked] }
    guard walletExists else { return [.login] }
    guard onboardingComplete else { return [.warrenOnboarding] }
    // The wizard branch wins over this one: fresh wallets always start
    // unfunded and the wizard's subscription step is their funding flow.
    if isExpired { return [.main, .outOfTime] }
    return [.main]
}

/// When the out-of-time screen may rise around the beta grant of a wallet
/// created outside the wizard. The first subscription read of that wallet can
/// answer before its grant does, and the 404 it finds (mapped to the epoch) is
/// the state the grant is about to replace: while the grant is pending, the
/// screen stays down. It rises once the grant is refused, or has gone
/// unanswered for `betaGrantTimeout`, if the account is still out of time.
///
/// The pending state lives in memory only: a relaunch starts with none, so a
/// real lapse is never hidden. Android holds the same rule
/// (`BetaAccessOnCreateWalletRepository.grantPending`).
@MainActor
final class WarrenOutOfTimeGate {
    /// A granted access is known after three requests in a row (the register,
    /// the subscription read that settles it, the account refresh), each
    /// bounded by the warren-api transport's 15 s total timeout. A grant still
    /// running past that is retrying a failing network, and the out-of-time
    /// screen is where that retry lives.
    static let betaGrantTimeout: TimeInterval = 45

    typealias Action = @Sendable @MainActor () -> Void
    typealias Schedule = @MainActor (_ delay: TimeInterval, _ action: @escaping Action) -> Void
    typealias RefreshAccount = @MainActor (_ done: @escaping Action) -> Void

    private let isOutOfTime: @MainActor () -> Bool
    private let present: @MainActor () -> Void
    private let refreshAccount: RefreshAccount
    private let schedule: Schedule

    init(
        isOutOfTime: @escaping @MainActor () -> Bool,
        present: @escaping @MainActor () -> Void,
        refreshAccount: @escaping RefreshAccount,
        schedule: @escaping Schedule
    ) {
        self.isOutOfTime = isOutOfTime
        self.present = present
        self.refreshAccount = refreshAccount
        self.schedule = schedule
    }

    /// Posted on the main thread, with the gate as its object, each time
    /// `betaGrantPending` changes, so the account screen can stop or start
    /// holding back its out-of-time reading while it is open.
    static let betaGrantPendingDidChange = Notification.Name("WarrenOutOfTimeGate.betaGrantPendingDidChange")

    private(set) var betaGrantPending = false {
        didSet {
            guard betaGrantPending != oldValue else { return }
            NotificationCenter.default.post(name: Self.betaGrantPendingDidChange, object: self)
        }
    }

    /// Advanced by every grant requested or ended, so the timeout of an
    /// earlier grant never ends a later one.
    private var grantGeneration = 0

    /// Whether an out-of-time verdict may put the screen up now.
    func mayRaise(isExpired: Bool) -> Bool {
        isExpired && !betaGrantPending
    }

    /// A subscription read just found the account out of time.
    func accountBecameExpired() {
        if mayRaise(isExpired: true) {
            present()
        }
    }

    func betaGrantRequested() {
        grantGeneration += 1
        let generation = grantGeneration
        betaGrantPending = true
        schedule(Self.betaGrantTimeout) { [weak self] in
            guard let self, betaGrantPending, grantGeneration == generation else { return }
            endBetaGrant()
        }
    }

    /// A granted access is read back before the gate opens, so the screen
    /// never rises over the expiry the grant has just replaced.
    func betaGrantAnswered(granted: Bool) {
        guard betaGrantPending else { return }
        let generation = grantGeneration
        guard granted else {
            endBetaGrant()
            return
        }
        refreshAccount { [weak self] in
            guard let self, betaGrantPending, grantGeneration == generation else { return }
            endBetaGrant()
        }
    }

    private func endBetaGrant() {
        grantGeneration += 1
        betaGrantPending = false
        if isOutOfTime() {
            present()
        }
    }
}

/**
 Enum type describing groups of routes.
 */
enum AppRouteGroup: AppRouteGroupProtocol {
    /**
     Primary horizontal navigation group.
     */
    case primary

    /**
     Select location group.
     */
    case selectLocation

    /**
     Account group.
     */
    case account

    /**
     Settings group.
     */
    case settings

    /**
     Changelog group.
     */
    case changelog

    /**
     Community-forum activity group.
     */
    case forumActivity

    /**
     Alert group. Alert id should match the id of the alert being contained.
     */
    case alert(_ alertId: String)

    var isModal: Bool {
        switch self {
        case .primary:
            return false

        case .selectLocation, .account, .settings, .changelog, .forumActivity, .alert:
            return true
        }
    }

    var modalLevel: Int {
        switch self {
        case .primary:
            return 0
        case .account, .selectLocation, .changelog, .forumActivity:
            return 1
        case .settings:
            return 2
        case .alert:
            // Alerts should always be topmost.
            return .max
        }
    }
}

/**
 Enum type describing primary application routes.
 */
enum AppRoute: AppRouteProtocol {
    /**
     Account route.
     */
    case account

    /**
     The account's devices, over the account: what the device-limit and
     no-session-token banners open.
     */
    case devices

    /**
     Settings route. Contains sub-route to display.
     */
    case settings(SettingsNavigationRoute?)

    /**
     Settings route. Contains sub-route to display.
     */
    case vpnSettings(VPNSettingsSection?)

    /**
     Multihop standalone route (not subsetting).
     */
    case multihop

    /**
     DNS settings standalone route (not subsetting).
     */
    case dnsSettings

    /**
     Ip overrides standalone route (not subsetting).
     */
    case ipOverrides

    /**
     DAITA standalone route (not subsetting).
     */
    case daita

    /**
     IAN standalone route (not subsetting).
     */
    case includeAllNetworks

    /**
     Select location route.
     */
    case selectLocation

    /**
     Changelog standalone route (not subsetting).
     */
    case changelog

    /**
     API access methods standalone route (not subsetting).
     */
    case apiAccess

    /**
     Community-forum activity panel, opened from the header's forum slot.
     */
    case forumActivity

    /**
     Alert route. Alert id must be a unique string in order to produce a unique route
     that distinguishes between different kinds of alerts.
     */
    case alert(_ alertId: String)

    /**
     Routes that are part of primary horizontal navigation group.
     */
    case tos, login, main, revoked, outOfTime

    /**
     Warren onboarding wizard. Presented full-screen after TOS, before
     the regular login / welcome / main flow, so the wallet exists
     before any tunnel attempt.
     */
    case warrenOnboarding

    /**
     Forced-update gate. Presented when the verified update manifest
     reports the running version is below the minimum supported version.
     Terminal: never dismissed, the only exit is updating the app.
     */
    case blockedUpdate

    var isExclusive: Bool {
        switch self {
        case .account, .devices, .settings, .alert:
            return true
        default:
            return false
        }
    }

    var supportsSubNavigation: Bool {
        if case .settings = self {
            return true
        } else {
            return false
        }
    }

    var routeGroup: AppRouteGroup {
        switch self {
        case .tos, .login, .main, .revoked, .outOfTime, .warrenOnboarding, .blockedUpdate:
            return .primary
        case .selectLocation:
            return .selectLocation
        case .account, .devices:
            return .account
        case .settings, .daita, .changelog, .vpnSettings, .multihop, .dnsSettings, .ipOverrides,
            .includeAllNetworks, .apiAccess:
            return .settings
        case .forumActivity:
            return .forumActivity
        case let .alert(id):
            return .alert(id)
        }
    }
}

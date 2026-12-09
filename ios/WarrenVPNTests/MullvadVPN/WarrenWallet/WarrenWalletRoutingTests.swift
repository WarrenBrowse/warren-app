//
//  WarrenWalletRoutingTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

final class WarrenWalletRoutingTests: XCTestCase {
    func test_termsOfServiceGatesEverything() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: false, onboardingComplete: true,
                isRevoked: false, walletExists: true, isExpired: false),
            [.tos]
        )
    }

    func test_noWalletRoutesToLoginBeforeOnboarding() {
        // Fresh install: the identity comes first, the wizard follows
        // (desktop parity: LoginView, then the onboarding routes).
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: false,
                isRevoked: false, walletExists: false, isExpired: false),
            [.login]
        )
    }

    func test_walletWithoutOnboardingRoutesToWizard() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: false,
                isRevoked: false, walletExists: true, isExpired: false),
            [.warrenOnboarding]
        )
    }

    func test_revokedDeviceWinsOverWalletPresence() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: true,
                isRevoked: true, walletExists: true, isExpired: false),
            [.revoked]
        )
    }

    func test_noWalletRoutesToLogin() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: true,
                isRevoked: false, walletExists: false, isExpired: false),
            [.login]
        )
    }

    func test_walletPresentRoutesToMain() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: true,
                isRevoked: false, walletExists: true, isExpired: false),
            [.main]
        )
    }

    func test_expiredSubscriptionGatesMainBehindOutOfTime() {
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: true,
                isRevoked: false, walletExists: true, isExpired: true),
            [.main, .outOfTime]
        )
    }

    func test_expiredDuringOnboardingStaysInWizard() {
        // A fresh wallet is always unfunded; the wizard's subscription
        // step is its funding flow, so the gate must not preempt it.
        XCTAssertEqual(
            nextWarrenRoutes(
                updateBlocked: false, agreedToTOS: true, onboardingComplete: false,
                isRevoked: false, walletExists: true, isExpired: true),
            [.warrenOnboarding]
        )
    }
}

/// The out-of-time screen around the beta grant of a wallet created outside
/// the wizard: the first subscription read (404, mapped to the epoch) can
/// answer before the grant does.
@MainActor
final class WarrenOutOfTimeGateTests: XCTestCase {
    private var expired = false
    private var presented = 0
    private var scheduled: [(delay: TimeInterval, action: WarrenOutOfTimeGate.Action)] = []
    private var refreshedExpiry: Bool?

    private func makeGate() -> WarrenOutOfTimeGate {
        WarrenOutOfTimeGate(
            isOutOfTime: { [unowned self] in expired },
            present: { [unowned self] in presented += 1 },
            refreshAccount: { [unowned self] done in
                if let refreshedExpiry { expired = refreshedExpiry }
                done()
            },
            schedule: { [unowned self] delay, action in scheduled.append((delay, action)) }
        )
    }

    private func routes(_ gate: WarrenOutOfTimeGate) -> [AppRoute] {
        nextWarrenRoutes(
            updateBlocked: false, agreedToTOS: true, onboardingComplete: true,
            isRevoked: false, walletExists: true, isExpired: gate.mayRaise(isExpired: expired)
        )
    }

    func test_aNotFoundReadWhileTheGrantIsPendingRaisesNothingUntilTheGrantIsRefused() {
        let gate = makeGate()

        gate.betaGrantRequested()
        expired = true
        gate.accountBecameExpired()

        XCTAssertEqual(presented, 0, "the 404 read answered first, the grant is still on its way")
        XCTAssertEqual(routes(gate), [.main])

        gate.betaGrantAnswered(granted: false)

        XCTAssertEqual(presented, 1)
        XCTAssertEqual(routes(gate), [.main, .outOfTime])
    }

    func test_aNotFoundReadWhileTheGrantIsPendingRaisesTheScreenWhenTheGrantTimesOut() {
        let gate = makeGate()

        gate.betaGrantRequested()
        expired = true
        gate.accountBecameExpired()
        XCTAssertEqual(presented, 0)

        XCTAssertEqual(scheduled.map(\.delay), [WarrenOutOfTimeGate.betaGrantTimeout])
        scheduled.first?.action()

        XCTAssertEqual(presented, 1)
        XCTAssertFalse(gate.betaGrantPending)
    }

    func test_aGrantedAccessRereadsTheExpiryAndNeverRaisesTheScreen() {
        let gate = makeGate()
        refreshedExpiry = false

        gate.betaGrantRequested()
        expired = true
        gate.accountBecameExpired()
        gate.betaGrantAnswered(granted: true)
        scheduled.first?.action()

        XCTAssertEqual(presented, 0)
        XCTAssertFalse(gate.betaGrantPending)
    }

    func test_withoutAPendingGrantAnExpiredAccountRaisesTheScreenAtOnce() {
        let gate = makeGate()

        expired = true
        gate.accountBecameExpired()

        XCTAssertEqual(presented, 1)
        XCTAssertEqual(routes(gate), [.main, .outOfTime])
    }

    /// The account screen reads the pending state when it opens and hears it
    /// change, so it never shows a 404 read as out of time while the grant
    /// is on its way.
    func test_thePendingStateIsAnnouncedWhenItRisesAndWhenItEnds() {
        let gate = makeGate()
        let heard = PendingAnnouncements()
        let observer = NotificationCenter.default.addObserver(
            forName: WarrenOutOfTimeGate.betaGrantPendingDidChange,
            object: gate,
            queue: nil
        ) { _ in heard.count += 1 }
        defer { NotificationCenter.default.removeObserver(observer) }

        gate.betaGrantRequested()
        XCTAssertEqual(heard.count, 1)
        XCTAssertTrue(gate.betaGrantPending)

        // A second creation while the first grant is pending changes nothing
        // the screen shows, so it is not announced.
        gate.betaGrantRequested()
        XCTAssertEqual(heard.count, 1)

        gate.betaGrantAnswered(granted: false)
        XCTAssertEqual(heard.count, 2)
        XCTAssertFalse(gate.betaGrantPending)
    }

    func test_theTimeoutOfAnEarlierGrantDoesNotEndALaterOne() {
        let gate = makeGate()

        gate.betaGrantRequested()
        gate.betaGrantAnswered(granted: false)
        gate.betaGrantRequested()
        expired = true
        scheduled.first?.action()

        XCTAssertTrue(gate.betaGrantPending)
        XCTAssertEqual(presented, 0)
    }
}

/// Counts the pending state announcements an observer heard.
private final class PendingAnnouncements: @unchecked Sendable {
    var count = 0
}

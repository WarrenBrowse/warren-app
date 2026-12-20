//
//  OnboardingBetaAccessTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest
@testable import WarrenVPN

/// The third step of the onboarding wizard: a build that sells VPN time keeps
/// its subscription step, the beta build grants its access instead.
@MainActor
final class OnboardingBetaAccessTests: XCTestCase {
    private let granted = Date(timeIntervalSince1970: 1_900_000_000)
    private let today = Date(timeIntervalSince1970: 1_800_000_000)

    func testAProdOrStagingBuildKeepsTheSubscriptionStep() {
        XCTAssertEqual(OnboardingAccessStep(productEnvironment: "prod"), .subscription)
        XCTAssertEqual(OnboardingAccessStep(productEnvironment: "staging"), .subscription)
    }

    func testABetaBuildShowsTheBetaAccessStepInstead() {
        XCTAssertEqual(OnboardingAccessStep(productEnvironment: "beta"), .betaAccess)
    }

    /// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3): its
    /// subscription step states the account's standing and stops there, in the
    /// Play build's words.
    func testTheStoreBuildSubscriptionStepNamesNoPurchase() {
        let offer = OnboardingFundingOffer(offersPurchase: false)

        XCTAssertFalse(offer.offersPurchase)
        XCTAssertEqual(offer.body, String(localized: "You don't have an active subscription yet.", table: "Onboarding"))
        XCTAssertEqual(offer.noneFound, String(localized: "No active subscription found.", table: "Onboarding"))
    }

    func testABuildThatSellsInTheAppExplainsBuyingTime() {
        let offer = OnboardingFundingOffer(offersPurchase: true)

        XCTAssertTrue(offer.offersPurchase)
        XCTAssertEqual(
            offer.noneFound,
            String(localized: "No active subscription found. Please purchase one first.", table: "Onboarding")
        )
    }

    func testAWalletThatAlreadyHoldsTimeIsShownItAndNotGrantedAgain() async {
        let account = FakeAccount(expiry: granted, grants: [])
        let model = OnboardingWizardModel()

        await activator(model, account).start().value

        XCTAssertEqual(model.betaAccessExpiry, granted)
        XCTAssertFalse(model.betaAccessActivating, "Continue stays held after the read")
        XCTAssertFalse(model.betaAccessFailed)
        XCTAssertEqual(account.redemptions, 0, "a wallet with time was granted again")
    }

    func testAWalletWithNoTimeIsGrantedTheBetaAccessAndTheAccountRereadsIt() async {
        let account = FakeAccount(expiry: nil, grants: [granted])
        let model = OnboardingWizardModel()
        var refreshes = 0

        await activator(model, account, accountDidChange: { refreshes += 1 }).start().value

        XCTAssertEqual(account.redemptions, 1)
        XCTAssertEqual(model.betaAccessExpiry, granted)
        XCTAssertFalse(model.betaAccessActivating)
        XCTAssertFalse(model.betaAccessFailed)
        XCTAssertEqual(refreshes, 1, "the account chrome still shows the time it had before the grant")
    }

    func testAnExpiredWalletIsGrantedAsAWalletWithNoTime() async {
        let account = FakeAccount(expiry: today.addingTimeInterval(-1), grants: [granted])
        let model = OnboardingWizardModel()

        await activator(model, account).start().value

        XCTAssertEqual(account.redemptions, 1)
        XCTAssertEqual(model.betaAccessExpiry, granted)
    }

    func testAFailedGrantIsRetriedWithDesktopsBackoffUntilItLands() async {
        let account = FakeAccount(expiry: nil, grants: [nil, nil, nil, granted])
        let model = OnboardingWizardModel()
        let waits = Waits()

        await activator(model, account, sleep: { await waits.record($0) }).start().value

        let delays = await waits.delays
        XCTAssertEqual(delays, [.seconds(5), .seconds(15), .seconds(30)])
        XCTAssertEqual(account.redemptions, 4)
        XCTAssertEqual(model.betaAccessExpiry, granted)
        XCTAssertFalse(model.betaAccessFailed, "the error stays up after the grant landed")
    }

    func testAFailedGrantSaysSoAndLetsTheUserContinue() async {
        let account = FakeAccount(expiry: nil, grants: [nil])
        let model = OnboardingWizardModel()

        await activator(model, account, sleep: { _ in throw CancellationError() }).start().value

        XCTAssertTrue(model.betaAccessFailed)
        XCTAssertFalse(model.betaAccessActivating, "Continue is held while the grant is retried")
        XCTAssertNil(model.betaAccessExpiry)
    }

    func testRetryNowAsksAgainWithoutWaitingForTheBackoff() async {
        let account = FakeAccount(expiry: nil, grants: [nil, granted])
        let model = OnboardingWizardModel()
        let subject = activator(model, account, sleep: { _ in throw CancellationError() })
        await subject.start().value

        await subject.retryNow().value

        XCTAssertEqual(account.redemptions, 2)
        XCTAssertEqual(model.betaAccessExpiry, granted)
        XCTAssertFalse(model.betaAccessFailed)
    }

    func testTheStepNamesTheNetworksCap() async {
        let account = FakeAccount(expiry: granted, grants: [], cap: 20)
        let model = OnboardingWizardModel()

        await activator(model, account).start().value

        XCTAssertEqual(model.betaCapMbps, 20)
    }

    // MARK: - Helpers

    private func activator(
        _ model: OnboardingWizardModel,
        _ account: FakeAccount,
        accountDidChange: @escaping @MainActor () -> Void = {},
        sleep: @escaping @Sendable (Duration) async throws -> Void = { _ in }
    ) -> OnboardingBetaAccessActivator {
        let today = today
        return OnboardingBetaAccessActivator(
            model: model,
            account: account.seam,
            accountDidChange: accountDidChange,
            sleep: sleep,
            now: { today }
        )
    }
}

/// The wallet's account on the server, as the step sees it.
private final class FakeAccount: @unchecked Sendable {
    private let lock = NSLock()
    private let expiry: Date?
    private var grants: [Date?]
    private let cap: Int?
    private var redeemed = 0

    init(expiry: Date?, grants: [Date?], cap: Int? = nil) {
        self.expiry = expiry
        self.grants = grants
        self.cap = cap
    }

    var redemptions: Int {
        lock.withLock { redeemed }
    }

    var seam: OnboardingBetaAccessActivator.Account {
        OnboardingBetaAccessActivator.Account(
            readExpiry: { [self] in expiry },
            redeemBetaVoucher: { [self] in
                lock.withLock {
                    redeemed += 1
                    return grants.isEmpty ? nil : grants.removeFirst()
                }
            },
            readBandwidthCap: { [self] in cap }
        )
    }
}

private actor Waits {
    private(set) var delays: [Duration] = []

    func record(_ delay: Duration) {
        delays.append(delay)
    }
}

/// The step after Welcome. A wallet the login flow just created has had its
/// phrase written down and typed back: showing it again there reads as a second
/// account being created, as it did on desktop after a first purchase.
final class OnboardingStepAfterWelcomeTests: XCTestCase {
    func testAWalletJustCreatedGoesFromWelcomeStraightToItsAccessStep() {
        XCTAssertEqual(OnboardingStepAfterWelcome(walletJustCreated: true), .access)
    }

    func testARestoredWalletOrAReplayKeepsTheBackupReminder() {
        XCTAssertEqual(OnboardingStepAfterWelcome(walletJustCreated: false), .wallet)
    }
}

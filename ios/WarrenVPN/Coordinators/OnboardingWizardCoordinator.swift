//
//  OnboardingWizardCoordinator.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Coordinator for the first-launch onboarding wizard, mirroring the
//  desktop flow (`views/onboarding/*`): the wallet already exists (the
//  login screen created or restored it), so the steps are Welcome ->
//  Wallet backup reminder (left out for a wallet just created) ->
//  Subscription -> Privacy preferences -> Done, pushed on this
//  coordinator's own UINavigationController for
//  native back navigation. Skipping (the "Skip wizard" link) marks the
//  onboarding complete, same as the desktop skip.
//

import Routing
import SwiftUI
import UIKit
import WarrenLogging
import WarrenRustRuntime
import WarrenSettings

/// The step that gives the wallet VPN time. A build that sells time asks for
/// a purchase, a voucher or a subscription already held; the beta build sells
/// nothing and grants its access instead, as desktop and Android do.
enum OnboardingAccessStep: Equatable {
    case subscription
    case betaAccess

    init(productEnvironment: String) {
        self = productEnvironment == "beta" ? .betaAccess : .subscription
    }
}

/// The step after Welcome. A wallet the login flow has just created had its
/// phrase written down and typed back a moment ago: the backup reminder would
/// show it again and read as a second account being created, so it goes
/// straight to its access step. A restored wallet and a replay keep it.
enum OnboardingStepAfterWelcome: Equatable {
    case wallet
    case access

    init(walletJustCreated: Bool) {
        self = walletJustCreated ? .access : .wallet
    }
}

/// The beta access step's work: show the time the wallet holds, and when it
/// holds none, ask the server for the beta grant (the empty voucher, which the
/// server answers idempotently) until it answers, backing off as desktop does.
@MainActor
final class OnboardingBetaAccessActivator {
    struct Account: Sendable {
        /// The wallet's expiry, nil when it could not be read.
        var readExpiry: @Sendable () async -> Date?
        /// Redeems the empty voucher: the expiry granted, nil on failure.
        var redeemBetaVoucher: @Sendable () async -> Date?
        /// The network's bandwidth cap, nil when it names none.
        var readBandwidthCap: @Sendable () async -> Int?
    }

    /// Desktop's cadence: a user offline at first launch is retried quietly,
    /// at most once a minute, for as long as the step is up.
    static let retryDelays: [Duration] = [.seconds(5), .seconds(15), .seconds(30), .seconds(60)]

    private let model: OnboardingWizardModel
    private let account: Account
    private let accountDidChange: @MainActor () -> Void
    private let sleep: @Sendable (Duration) async throws -> Void
    private let now: () -> Date

    init(
        model: OnboardingWizardModel,
        account: Account,
        accountDidChange: @escaping @MainActor () -> Void,
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
        now: @escaping () -> Date = Date.init
    ) {
        self.model = model
        self.account = account
        self.accountDidChange = accountDidChange
        self.sleep = sleep
        self.now = now
    }

    private var task: Task<Void, Never>?
    private var attempt = 0

    /// Reads the cap and the time the wallet holds, and asks for the grant
    /// when it holds none. Once per wizard: a second call returns the first
    /// run.
    @discardableResult func start() -> Task<Void, Never> {
        if let task {
            return task
        }
        let capRead = Task {
            model.betaCapMbps = await account.readBandwidthCap()
        }
        let task = Task {
            await showTimeOrGrant()
            await capRead.value
        }
        self.task = task
        return task
    }

    /// "Retry now": asks at once, without waiting out the backoff.
    @discardableResult func retryNow() -> Task<Void, Never> {
        task?.cancel()
        let task = Task { await self.grantUntilAnswered() }
        self.task = task
        return task
    }

    func stop() {
        task?.cancel()
    }

    private func showTimeOrGrant() async {
        model.betaAccessActivating = true
        if let expiry = await account.readExpiry(), expiry > now() {
            model.betaAccessExpiry = expiry
            model.betaAccessActivating = false
            return
        }
        await grantUntilAnswered()
    }

    private func grantUntilAnswered() async {
        while !Task.isCancelled {
            model.betaAccessActivating = true
            model.betaAccessFailed = false
            let granted = await account.redeemBetaVoucher()
            model.betaAccessActivating = false
            if let granted {
                model.betaAccessExpiry = granted
                accountDidChange()
                return
            }
            model.betaAccessFailed = true
            let delay = Self.retryDelays[min(attempt, Self.retryDelays.count - 1)]
            attempt += 1
            do {
                try await sleep(delay)
            } catch {
                return
            }
        }
    }
}

protocol OnboardingWizardCoordinatorDelegate: AnyObject {
    @MainActor func onboardingWizardDidFinish(_ coordinator: OnboardingWizardCoordinator)
}

final class OnboardingWizardCoordinator: Coordinator, Presentable, Presenting {
    private let logger = Logger(label: "OnboardingWizardCoordinator")
    let navigationController: UINavigationController
    private let tunnelManager: TunnelManager
    private let interactor: WarrenWalletInteractor
    private let purchaseEntry: WarrenPurchaseEntry?
    private let fundingOffer: OnboardingFundingOffer
    private let accessStep: OnboardingAccessStep
    private let stepAfterWelcome: OnboardingStepAfterWelcome
    private let model = OnboardingWizardModel()
    /// One per wizard, so going back and forth over the step does not ask
    /// for the grant again.
    private var betaAccessActivator: OnboardingBetaAccessActivator?

    weak var delegate: OnboardingWizardCoordinatorDelegate?

    var presentedViewController: UIViewController {
        navigationController
    }

    init(
        tunnelManager: TunnelManager,
        purchaseEntry: WarrenPurchaseEntry?,
        navigationController: UINavigationController = UINavigationController(),
        interactor: WarrenWalletInteractor = WarrenWalletInteractor(),
        productEnvironment: String = WarrenProductAnchors.current.name,
        walletJustCreated: Bool = false
    ) {
        self.tunnelManager = tunnelManager
        self.purchaseEntry = purchaseEntry
        self.fundingOffer = OnboardingFundingOffer(offersPurchase: purchaseEntry != nil)
        self.navigationController = navigationController
        self.interactor = interactor
        self.accessStep = OnboardingAccessStep(productEnvironment: productEnvironment)
        self.stepAfterWelcome = OnboardingStepAfterWelcome(walletJustCreated: walletJustCreated)
    }

    func start(animated: Bool) {
        configureNavigationBar()
        seedPreferences()

        let welcome = OnboardingWelcomeStepView(
            onContinue: { [weak self] in self?.pushStepAfterWelcome() },
            onSkip: { [weak self] in self?.finish() }
        )
        navigationController.setViewControllers([host(welcome)], animated: false)
    }

    // MARK: - Steps

    private func pushStepAfterWelcome() {
        switch stepAfterWelcome {
        case .wallet:
            pushWallet()
        case .access:
            pushAccessStep()
        }
    }

    private func pushWallet() {
        model.mnemonicError = nil
        if model.mnemonic == nil {
            interactor.loadMnemonicForOnboardingBackup { [weak self] result in
                guard let self else { return }
                switch result {
                case .success(let phrase):
                    self.model.mnemonic = phrase
                case .failure(let error):
                    self.logger.error("Onboarding backup reminder failed to load the phrase: \(error)")
                    self.model.mnemonicError = String(
                        localized: "Could not read your recovery phrase. Restart the app and try again.",
                        table: "Onboarding"
                    )
                }
            }
        }

        let step = OnboardingWalletStepView(
            model: model,
            onContinue: { [weak self] in self?.pushAccessStep() },
            onSkip: { [weak self] in self?.finish() }
        )
        navigationController.pushViewController(host(step), animated: true)
    }

    private func pushAccessStep() {
        switch accessStep {
        case .subscription:
            pushSubscription()
        case .betaAccess:
            pushBetaAccess()
        }
    }

    private func pushBetaAccess() {
        let activator = betaAccessActivator ?? makeBetaAccessActivator()
        betaAccessActivator = activator
        activator.start()
        let step = OnboardingBetaAccessStepView(
            model: model,
            onContinue: { [weak self] in self?.pushPreferences() },
            onRetry: { activator.retryNow() },
            onSkip: { [weak self] in self?.finish() }
        )
        navigationController.pushViewController(host(step), animated: true)
    }

    private func pushSubscription() {
        model.subscriptionError = nil
        let step = OnboardingSubscriptionStepView(
            model: model,
            offer: fundingOffer,
            onPurchase: { [weak self] in self?.presentInAppPurchase() },
            onOpenWeb: { [weak self] in self?.presentSubscriptionLink() },
            onRedeemVoucher: { [weak self] in self?.presentRedeemVoucher() },
            onVerify: { [weak self] in self?.verifySubscription(quiet: false) },
            onSkip: { [weak self] in self?.finish() }
        )
        navigationController.pushViewController(host(step), animated: true)
    }

    private func pushPreferences() {
        let step = OnboardingPreferencesStepView(
            model: model,
            onContinue: { [weak self] in self?.applyPreferencesAndContinue() },
            onSkip: { [weak self] in self?.finish() }
        )
        navigationController.pushViewController(host(step), animated: true)
    }

    private func pushDone() {
        let step = OnboardingDoneStepView(
            onFinish: { [weak self] in self?.finish() }
        )
        navigationController.pushViewController(host(step), animated: true)
    }

    // MARK: - Subscription

    /// Primary payment path: the native Apple StoreKit purchase. When the
    /// purchase sheet closes, quietly re-check the subscription so a
    /// successful purchase advances the wizard without another tap.
    private func presentInAppPurchase() {
        guard let coordinator = purchaseEntry?.makePurchaseCoordinator(paymentAction: .purchase) else {
            return
        }
        coordinator.didFinish = { [weak self] coordinator in
            coordinator.dismiss(animated: true)
            self?.verifySubscription(quiet: true)
        }
        coordinator.start()
        presentChild(coordinator, animated: true)
    }

    /// Secondary payment path: the Stripe checkout funnel of this build's
    /// channel on the web (buy a plan, receive a voucher, redeem it in-app).
    private func presentSubscriptionLink() {
        purchaseEntry?.presentWebCheckout(from: navigationController)
    }

    /// Voucher path: buy on the web, receive a voucher, redeem it in-app.
    /// Reuses the same redemption flow as the account screen. On success the
    /// wallet is credited, so re-check the subscription to advance the wizard
    /// (quiet: a cancelled voucher entry should not raise the inline error).
    private func presentRedeemVoucher() {
        let coordinator = ProfileVoucherCoordinator(
            navigationController: CustomNavigationController(),
            interactor: RedeemVoucherInteractor(tunnelManager: tunnelManager)
        )
        coordinator.didFinish = { [weak self] coordinator in
            coordinator.dismiss(animated: true)
            self?.verifySubscription(quiet: true)
        }
        coordinator.didCancel = { coordinator in
            coordinator.dismiss(animated: true)
        }
        coordinator.start()
        presentChild(
            coordinator,
            animated: true,
            configuration: ModalPresentationConfiguration(
                preferredContentSize: UIMetrics.SettingsRedeemVoucher.preferredContentSize,
                modalPresentationStyle: .custom,
                transitioningDelegate: FormSheetTransitioningDelegate(
                    options: FormSheetPresentationOptions(
                        useFullScreenPresentationInCompactWidth: false,
                        adjustViewWhenKeyboardAppears: true
                    ))
            )
        )
    }

    /// Checks the wallet's subscription against warren-api and advances
    /// to the preferences step when it is active. `quiet` suppresses the
    /// inline error for automatic checks (after the purchase sheet
    /// closes) where "no subscription" usually just means the user
    /// cancelled the sheet.
    private func verifySubscription(quiet: Bool) {
        guard !model.subscriptionChecking else { return }
        model.subscriptionChecking = true
        model.subscriptionError = nil
        interactor.fetchSubscriptionExpiry { [weak self] result in
            Task { @MainActor in
                guard let self else { return }
                self.model.subscriptionChecking = false
                switch result {
                case .success(let expiry) where expiry > Date():
                    // Refresh the account chrome (expiry label, footer)
                    // before entering the main UI.
                    self.tunnelManager.updateAccountData()
                    self.pushPreferences()
                case .success:
                    if !quiet {
                        self.model.subscriptionError = self.fundingOffer.noneFound
                    }
                case .failure(let error):
                    self.logger.error("Subscription check failed: \(error)")
                    if !quiet {
                        self.model.subscriptionError = String(
                            localized: "Could not check subscription status. Please try again.",
                            table: "Onboarding"
                        )
                    }
                }
            }
        }
    }

    // MARK: - Beta access

    /// The grant is the redemption of the empty voucher, the same call the
    /// wallet's creation makes; it is idempotent, so asking again for a wallet
    /// already granted costs nothing and answers its expiry.
    private func makeBetaAccessActivator() -> OnboardingBetaAccessActivator {
        let interactor = interactor
        let logger = logger
        let tunnelManager = tunnelManager
        let account = OnboardingBetaAccessActivator.Account(
            readExpiry: {
                await withCheckedContinuation { continuation in
                    interactor.fetchSubscriptionExpiry { continuation.resume(returning: try? $0.get()) }
                }
            },
            redeemBetaVoucher: {
                await withCheckedContinuation { continuation in
                    interactor.redeemVoucher(code: "") { result in
                        if case .failure = result {
                            logger.info("Beta access not granted yet, retrying")
                        }
                        continuation.resume(returning: try? result.get())
                    }
                }
            },
            readBandwidthCap: {
                await Task.detached(priority: .userInitiated) {
                    WarrenNetworkInfoClient.fetch()?.capMbps
                }.value
            }
        )
        return OnboardingBetaAccessActivator(
            model: model,
            account: account,
            accountDidChange: { tunnelManager.updateAccountData() }
        )
    }

    // MARK: - Preferences

    private func seedPreferences() {
        let settings = tunnelManager.settings
        model.multiHopAlways = settings.tunnelMultihopState == .always
        model.daitaEnabled = settings.daita.isEnabled
    }

    /// Persists the chosen defenses through the same settings pipeline
    /// as the Settings screens. Multi-hop OFF maps back to `.whenNeeded`
    /// (the adaptive default), never `.never`.
    private func applyPreferencesAndContinue() {
        var updates: [TunnelSettingsUpdate] = []
        let settings = tunnelManager.settings

        let multihop: MultihopState = model.multiHopAlways ? .always : .whenNeeded
        if settings.tunnelMultihopState != multihop {
            updates.append(.multihop(multihop))
        }

        var daita = settings.daita
        if daita.isEnabled != model.daitaEnabled {
            daita.isEnabled = model.daitaEnabled
            updates.append(.daita(daita))
        }

        if !updates.isEmpty {
            tunnelManager.updateSettings(updates)
        }
        pushDone()
    }

    // MARK: - Helpers

    private func host(_ view: some View) -> UIViewController {
        let host = UIHostingController(rootView: view)
        host.view.backgroundColor = .Warren.navy
        // The step content carries the large title (desktop parity); the
        // bar itself stays chrome-only for the back chevron.
        host.navigationItem.title = ""
        return host
    }

    private func configureNavigationBar() {
        let appearance = UINavigationBarAppearance()
        appearance.configureWithTransparentBackground()
        appearance.backgroundColor = .Warren.navy
        navigationController.navigationBar.standardAppearance = appearance
        navigationController.navigationBar.scrollEdgeAppearance = appearance
        navigationController.navigationBar.tintColor = .white
        navigationController.setNavigationBarHidden(false, animated: false)
    }

    private func finish() {
        betaAccessActivator?.stop()
        delegate?.onboardingWizardDidFinish(self)
    }
}

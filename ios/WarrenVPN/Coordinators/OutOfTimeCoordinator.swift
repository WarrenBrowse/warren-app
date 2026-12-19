//
//  OutOfTimeCoordinator.swift
//  MullvadVPN
//
//  Created by pronebird on 10/03/2023.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Routing
import UIKit
import WarrenRustRuntime

class OutOfTimeCoordinator: Coordinator, Presenting, @preconcurrency OutOfTimeViewControllerDelegate, Poppable {
    let navigationController: RootContainerViewController
    let tunnelManager: TunnelManager
    private let purchaseEntry: WarrenPurchaseEntry?

    nonisolated(unsafe) var didFinishPayment: (@Sendable (OutOfTimeCoordinator) -> Void)?

    var presentedViewController: UIViewController {
        navigationController
    }

    private(set) var isMakingPayment = false
    private var viewController: OutOfTimeViewController?

    init(
        navigationController: RootContainerViewController,
        tunnelManager: TunnelManager,
        purchaseEntry: WarrenPurchaseEntry?
    ) {
        self.navigationController = navigationController
        self.tunnelManager = tunnelManager
        self.purchaseEntry = purchaseEntry
    }

    func start(animated: Bool) {
        let interactor = OutOfTimeInteractor(
            tunnelManager: tunnelManager
        )

        interactor.didAddMoreCredit = { [weak self] in
            // TunnelManager notifies its observers on the main queue.
            MainActor.assumeIsolated {
                self?.accountDidGainTime()
            }
        }

        let controller = OutOfTimeViewController(
            interactor: interactor,
            isBeta: WarrenProductAnchors.current.name == "beta",
            offersPurchase: purchaseEntry != nil
        )

        controller.delegate = self

        viewController = controller

        navigationController.pushViewController(controller, animated: animated)
    }

    func popFromNavigationStack(animated: Bool, completion: (() -> Void)?) {
        guard let viewController else {
            completion?()
            return
        }

        let viewControllers = navigationController.viewControllers.filter { $0 != viewController }

        navigationController.setViewControllers(
            viewControllers,
            animated: animated,
            completion: completion
        )
    }

    /// A credit that lands while a payment or voucher sheet is open waits for
    /// the sheet to close: the sheet's coordinator is a child of this one, and
    /// leaving the out-of-time route under it would release it with the route.
    func accountDidGainTime() {
        guard !isMakingPayment else { return }
        didFinishPayment?(self)
    }

    private func presentPayment(
        _ child: some Presentable,
        configuration: ModalPresentationConfiguration = ModalPresentationConfiguration()
    ) {
        isMakingPayment = true
        presentChild(child, animated: true, configuration: configuration)
    }

    /// The route is handed back only once the sheet is gone, so a credit that
    /// arrived meanwhile closes the out-of-time screen after the sheet.
    private func finishPayment(_ child: some Presentable) {
        child.dismiss(animated: true) { [weak self] in
            guard let self else { return }
            isMakingPayment = false
            didFinishPayment?(self)
        }
    }

    // MARK: - OutOfTimeViewControllerDelegate

    /// Primary path: the native Apple StoreKit purchase, credited to the
    /// wallet through warren-api (the backend identifies the wallet from
    /// the signed payment session, no account number is passed).
    func didRequestShowInAppPurchase() {
        guard let coordinator = purchaseEntry?.makePurchaseCoordinator(paymentAction: .purchase) else {
            return
        }
        coordinator.didFinish = { [weak self] coordinator in
            self?.finishPayment(coordinator)
        }
        coordinator.start()
        presentPayment(coordinator)
    }

    /// Secondary path: the Stripe checkout funnel of this build's channel
    /// on the web. The user buys a plan there, receives a voucher, and
    /// redeems it in-app.
    func didRequestOpenWebCheckout() {
        purchaseEntry?.presentWebCheckout(from: navigationController)
    }

    /// Voucher path: the same in-app redemption flow reachable from the
    /// account screen (desktop parity: the expired view offers a Redeem
    /// voucher button). A successful redemption credits the wallet, and the
    /// out-of-time gate lifts once the sheet's confirmation is dismissed.
    func didRequestRedeemVoucher() {
        let coordinator = ProfileVoucherCoordinator(
            navigationController: CustomNavigationController(),
            interactor: RedeemVoucherInteractor(tunnelManager: tunnelManager)
        )
        coordinator.didFinish = { [weak self] coordinator in
            self?.finishPayment(coordinator)
        }
        coordinator.didCancel = { [weak self] coordinator in
            self?.finishPayment(coordinator)
        }

        coordinator.start()
        presentPayment(
            coordinator,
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
}

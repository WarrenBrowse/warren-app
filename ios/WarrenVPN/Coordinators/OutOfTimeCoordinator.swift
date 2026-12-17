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
            guard let self else { return }
            didFinishPayment?(self)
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

    // MARK: - OutOfTimeViewControllerDelegate

    /// Primary path: the native Apple StoreKit purchase, credited to the
    /// wallet through warren-api (the backend identifies the wallet from
    /// the signed payment session, no account number is passed).
    func didRequestShowInAppPurchase() {
        guard let coordinator = purchaseEntry?.makePurchaseCoordinator(paymentAction: .purchase) else {
            return
        }
        coordinator.didFinish = { coordinator in
            coordinator.dismiss(animated: true)
        }
        coordinator.start()
        presentChild(coordinator, animated: true)
    }

    /// Secondary path: the Stripe checkout funnel of this build's channel
    /// on the web. The user buys a plan there, receives a voucher, and
    /// redeems it in-app.
    func didRequestOpenWebCheckout() {
        purchaseEntry?.presentWebCheckout(from: navigationController)
    }

    /// Voucher path: the same in-app redemption flow reachable from the
    /// account screen (desktop parity: the expired view offers a Redeem
    /// voucher button). A successful redemption credits the wallet and the
    /// account-expiry refresh routes the user off the out-of-time gate.
    func didRequestRedeemVoucher() {
        let coordinator = ProfileVoucherCoordinator(
            navigationController: CustomNavigationController(),
            interactor: RedeemVoucherInteractor(tunnelManager: tunnelManager)
        )
        coordinator.didFinish = { coordinator in
            coordinator.dismiss(animated: true)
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
}

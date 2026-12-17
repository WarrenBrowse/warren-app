//
//  WarrenPurchaseEntry.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import SafariServices
import UIKit
import WarrenRustRuntime

/// The one way into a purchase: the StoreKit sheet and the web checkout of
/// this build's channel. The App Store build sells nothing in the app
/// (guidelines 3.1.1 and 3.1.3), so it never makes one: no StoreKit
/// transaction listener starts there, and a screen that forgot to hide a
/// purchase button has nothing to open. `WarrenPurchaseEntryTests` refuses a
/// purchase started anywhere else.
final class WarrenPurchaseEntry: Sendable {
    let storePaymentManager: StorePaymentManager
    let checkoutURL: URL

    init?(
        anchors: WarrenProductAnchors = .current,
        makeStorePaymentManager: () -> StorePaymentManager
    ) {
        guard anchors.offersPurchase, let checkoutURL = URL(string: anchors.checkoutURL + "/") else {
            return nil
        }
        self.checkoutURL = checkoutURL
        storePaymentManager = makeStorePaymentManager()
    }

    /// Warren has no Mullvad account number: the StoreKit credit goes
    /// through warren-api signed with the wallet key, which the interactor
    /// reaches through `WarrenWalletInteractor`.
    convenience init?(tunnelManager: TunnelManager) {
        self.init {
            StorePaymentManager(interactor: StorePaymentManagerInteractor(tunnelManager: tunnelManager))
        }
    }

    func start() async {
        await storePaymentManager.start()
    }

    @MainActor
    func makePurchaseCoordinator(paymentAction: PaymentAction) -> InAppPurchaseCoordinator {
        InAppPurchaseCoordinator(storePaymentManager: storePaymentManager, paymentAction: paymentAction)
    }

    /// The Stripe checkout funnel is stateless: the user buys a plan there,
    /// receives a voucher and redeems it in the app, so no wallet identifier
    /// travels in the URL.
    @MainActor
    func presentWebCheckout(from presenter: UIViewController) {
        let safari = SFSafariViewController(url: checkoutURL)
        safari.preferredBarTintColor = .Warren.navy
        safari.preferredControlTintColor = .Warren.yellow
        presenter.present(safari, animated: true)
    }
}

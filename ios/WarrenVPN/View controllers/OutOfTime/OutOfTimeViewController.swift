//
//  OutOfTimeViewController.swift
//  MullvadVPN
//
//  Created by Andreas Lif on 2022-07-25.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation
import WarrenREST
import Operations
import UIKit

protocol OutOfTimeViewControllerDelegate: AnyObject, Sendable {
    func didRequestShowInAppPurchase()
    func didRequestOpenWebCheckout()
    func didRequestRedeemVoucher()
}

/// The sentence the out-of-time body adds after "no more VPN time left"
/// (desktop `outOfTimeRecoveryHint`). A beta build sells nothing and offers its
/// refresh under the body, so naming a purchase or a voucher there would
/// contradict it. The App Store build sells nothing in the app either and may
/// not point at the website, so its buttons speak for themselves. While the
/// tunnel holds the traffic, every build needs the disconnect step first: the
/// refresh reaches the API like a purchase does.
enum OutOfTimeRecoveryHint: Equatable {
    case buyOrRedeem
    case disconnect
    case none

    init(isBeta: Bool, offersPurchase: Bool, isSecured: Bool) {
        if isSecured {
            self = .disconnect
        } else if isBeta || !offersPurchase {
            self = .none
        } else {
            self = .buyOrRedeem
        }
    }
}

/// The ways back the screen offers under its body (Android `OutOfTimeActions`).
/// A beta build only refreshes its free access. The others redeem a voucher;
/// only a build that sells in the app also buys credit, and the App Store build
/// re-checks the account instead, for time bought elsewhere.
struct OutOfTimeActions: Equatable {
    let buysCredit: Bool
    let rechecks: Bool
    let redeemsVoucher: Bool
    let refreshesBetaAccess: Bool

    init(isBeta: Bool, offersPurchase: Bool) {
        buysCredit = !isBeta && offersPurchase
        rechecks = !isBeta && !offersPurchase
        redeemsVoucher = !isBeta
        refreshesBetaAccess = isBeta
    }
}

@MainActor
class OutOfTimeViewController: UIViewController, RootContainment {
    weak var delegate: OutOfTimeViewControllerDelegate?

    private let interactor: OutOfTimeInteractor
    private let isBeta: Bool
    private let offersPurchase: Bool

    private lazy var contentView = OutOfTimeContentView()

    override var preferredStatusBarStyle: UIStatusBarStyle {
        .lightContent
    }

    nonisolated var preferredHeaderBarPresentation: HeaderBarPresentation {
        let tunnelState = interactor.tunnelStatus.state

        return HeaderBarPresentation(
            style: tunnelState.isSecured ? .secured : .unsecured,
            showsDivider: false
        )
    }

    var prefersHeaderBarHidden: Bool {
        false
    }

    init(interactor: OutOfTimeInteractor, isBeta: Bool, offersPurchase: Bool) {
        self.interactor = interactor
        self.isBeta = isBeta
        self.offersPurchase = offersPurchase

        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidLoad() {
        super.viewDidLoad()

        view.addSubview(contentView)

        NSLayoutConstraint.activate([
            contentView.topAnchor.constraint(equalTo: view.topAnchor),
            contentView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            contentView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            contentView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])

        contentView.disconnectButton.addTarget(
            self,
            action: #selector(handleDisconnect(_:)),
            for: .touchUpInside
        )
        contentView.purchaseButton.addTarget(
            self,
            action: #selector(requestStoreProducts),
            for: .touchUpInside
        )
        contentView.webCheckoutButton.addTarget(
            self,
            action: #selector(requestWebCheckout),
            for: .touchUpInside
        )
        contentView.redeemVoucherButton.addTarget(
            self,
            action: #selector(requestRedeemVoucher),
            for: .touchUpInside
        )
        contentView.betaRefreshButton.addTarget(
            self,
            action: #selector(refreshBetaAccess),
            for: .touchUpInside
        )
        contentView.recheckButton.addTarget(
            self,
            action: #selector(checkAgain),
            for: .touchUpInside
        )
        contentView.showActions(OutOfTimeActions(isBeta: isBeta, offersPurchase: offersPurchase))

        interactor.didReceiveTunnelStatus = { [weak self] _ in
            Task { @MainActor in
                self?.setNeedsHeaderBarStyleAppearanceUpdate()
                self?.applyViewState()
            }
        }
        applyViewState()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        interactor.startAccountUpdateTimer()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        interactor.stopAccountUpdateTimer()
    }

    // MARK: - Private

    private func applyViewState() {
        let tunnelState = interactor.tunnelStatus.state
        let baseMessage = NSLocalizedString("You have no more VPN time left on this account. ", comment: "")
        contentView.enableDisconnectButton(tunnelState.isSecured, animated: true)
        contentView.enablePurchaseButtons(!tunnelState.isSecured)

        switch OutOfTimeRecoveryHint(isBeta: isBeta, offersPurchase: offersPurchase, isSecured: tunnelState.isSecured) {
        case .disconnect:
            contentView.setBodyLabelText(
                [
                    baseMessage,
                    NSLocalizedString(
                        "To add more, you will need to "
                            + "disconnect and access the Internet with an unsecure connection.",
                        comment: ""
                    ),
                ].joined()
            )
        case .buyOrRedeem:
            contentView.setBodyLabelText(
                [
                    baseMessage,
                    NSLocalizedString(
                        "Tap **Add time** to buy more time directly, or pay by card "
                            + "on the web and redeem the voucher you receive.",
                        comment: ""
                    ),
                ].joined()
            )
        case .none:
            contentView.setBodyLabelText(baseMessage.trimmingCharacters(in: .whitespaces))
        }
    }

    // MARK: - Actions

    @objc private func requestStoreProducts() {
        delegate?.didRequestShowInAppPurchase()
    }

    @objc private func requestWebCheckout() {
        delegate?.didRequestOpenWebCheckout()
    }

    @objc private func requestRedeemVoucher() {
        delegate?.didRequestRedeemVoucher()
    }

    /// A refreshed expiry dismisses this screen, as a purchase does.
    @objc private func checkAgain() {
        interactor.updateAccountData()
    }

    /// The empty voucher asks the server for the beta grant, which it answers
    /// idempotently; the refreshed expiry then dismisses this screen.
    @objc private func refreshBetaAccess() {
        contentView.betaRefreshButton.isEnabled = false
        contentView.setBetaRefreshFailed(false)
        interactor.refreshBetaAccess { [weak self] granted in
            Task { @MainActor in
                guard let self else { return }
                self.contentView.betaRefreshButton.isEnabled = !self.interactor.tunnelStatus.state.isSecured
                self.contentView.setBetaRefreshFailed(!granted)
            }
        }
    }

    @objc private func handleDisconnect(_ sender: Any) {
        contentView.disconnectButton.isEnabled = false
        interactor.stopTunnel()
    }
}

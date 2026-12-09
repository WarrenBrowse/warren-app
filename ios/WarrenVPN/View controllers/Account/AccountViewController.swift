//
//  AccountViewController.swift
//  MullvadVPN
//
//  Created by pronebird on 20/03/2019.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import WarrenLogging
import WarrenRustRuntime
import WarrenSettings
import UIKit

enum AccountViewControllerAction: Sendable {
    case finish
    case logOut
    case navigateToVoucher
    case navigateToBackup
    case navigateToDevices
    case navigateToDeleteAccount
    case showPurchaseOptions
}

class AccountViewController: UIViewController, @unchecked Sendable {
    typealias ActionHandler = (AccountViewControllerAction) -> Void

    private let interactor: AccountInteractor

    private let contentView: AccountContentView = {
        let contentView = AccountContentView()
        return contentView
    }()

    private var paymentState: PaymentState = .none

    /// What the server said about its network, once it has answered; the beta
    /// row and its explanation name the cap from it.
    private var betaNetworkInfo: WarrenNetworkInfo?

    var actionHandler: ActionHandler?

    init(interactor: AccountInteractor) {
        self.interactor = interactor

        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    // MARK: - View lifecycle

    override var preferredStatusBarStyle: UIStatusBarStyle {
        .lightContent
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .secondaryColor

        navigationItem.title = NSLocalizedString("Account", comment: "")

        navigationItem.rightBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .done,
            target: self,
            action: #selector(handleDismiss)
        )

        contentView.accountTokenRowView.copyAccountNumber = { [weak self] in
            self?.copyAccountToken()
        }

        interactor.didReceiveTunnelState = { [weak self] in
            guard let self else { return }
            Task { @MainActor in
                applyViewState(animated: true)
            }
        }

        interactor.didReceiveDeviceState = { [weak self] deviceState in
            Task { @MainActor in
                self?.updateView(from: deviceState)
            }
        }

        // A forum sign-in approved while this screen is open hands the
        // identity back on a background queue; the store announces it.
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(forumIdentityDidChange),
            name: WarrenForumIdentityStore.didChangeNotification,
            object: nil
        )

        // The beta grant of a wallet just created answers, or runs out of
        // time, while this screen is open: the paid-until row reads again.
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(betaGrantPendingDidChange),
            name: WarrenOutOfTimeGate.betaGrantPendingDidChange,
            object: nil
        )

        configUI()
        addActions()
        updateView(from: interactor.deviceState)
        applyViewState(animated: false)
        loadBetaNetworkInfo()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        refreshDeviceCount()
    }

    // MARK: - Private

    /// The Devices row's count: one list call per visit, and a row without a
    /// count when it fails, since the list says why.
    private func refreshDeviceCount() {
        let deviceManaging = interactor.deviceManaging
        Task { [weak self] in
            let count = try? await deviceManaging.listDevices().get().devices.count
            self?.contentView.devicesRow.activeDeviceCount = count
        }
    }

    /// Fetched once per visit, off the main thread: the cap is an operator
    /// decision that can change between launches.
    private func loadBetaNetworkInfo() {
        guard contentView.isBeta else { return }
        Task { [weak self] in
            let info = await Task.detached(priority: .utility) {
                WarrenNetworkInfoClient.fetch()
            }.value
            self?.betaNetworkInfo = info
            self?.contentView.setBetaNetworkInfo(info)
        }
    }

    private func configUI() {
        view.addConstrainedSubviews([contentView]) {
            contentView.pinEdgesToSuperview()
        }
    }

    private func addActions() {
        contentView.purchaseButton.addTarget(self, action: #selector(requestStoreProducts), for: .touchUpInside)
        contentView.redeemVoucherButton.addTarget(self, action: #selector(redeemVoucher), for: .touchUpInside)
        contentView.devicesRow.addTarget(self, action: #selector(showDevices), for: .touchUpInside)
        contentView.backupKeysButton.addTarget(self, action: #selector(backupKeys), for: .touchUpInside)
        contentView.logoutButton.addTarget(self, action: #selector(logOut), for: .touchUpInside)
        contentView.deleteButton.addTarget(self, action: #selector(deleteAccount), for: .touchUpInside)
        contentView.betaNoticeRow.addTarget(self, action: #selector(explainBeta), for: .touchUpInside)
    }

    private func updateView(from deviceState: DeviceState) {
        guard case let .loggedIn(accountData, _) = deviceState else {
            return
        }

        // Show the Warren wallet SS58 identity in place of the Mullvad
        // account number; fall back to the stored number if unavailable.
        contentView.accountTokenRowView.accountNumber = interactor.walletAddress ?? accountData.number
        contentView.setExpiry(accountData.expiry, betaGrantPending: interactor.betaGrantPending())
        contentView.setForumIdentity(WarrenForumIdentityStore.load())
    }

    private func applyViewState(animated: Bool) {
        let isInteractionEnabled = paymentState.allowsViewInteraction

        contentView.purchaseButton.isEnabled =
            isInteractionEnabled
            && !interactor.tunnelState.isBlockingInternet
        contentView.accountTokenRowView.setButtons(enabled: isInteractionEnabled)
        contentView.redeemVoucherButton.isEnabled = isInteractionEnabled
        contentView.backupKeysButton.isEnabled = isInteractionEnabled
        contentView.devicesRow.isEnabled = isInteractionEnabled
        contentView.logoutButton.isEnabled = isInteractionEnabled
        contentView.deleteButton.isEnabled = isInteractionEnabled
        navigationItem.rightBarButtonItem?.isEnabled = isInteractionEnabled

        view.isUserInteractionEnabled = isInteractionEnabled
        isModalInPresentation = !isInteractionEnabled

        navigationItem.setHidesBackButton(!isInteractionEnabled, animated: animated)
    }

    private func copyAccountToken() {
        guard let address = interactor.walletAddress ?? interactor.deviceState.accountData?.number else {
            return
        }

        UIPasteboard.general.string = address
    }

    // MARK: - Actions

    @objc private func logOut() {
        actionHandler?(.logOut)
    }

    @objc private func forumIdentityDidChange() {
        contentView.setForumIdentity(WarrenForumIdentityStore.load())
    }

    @objc private func betaGrantPendingDidChange() {
        updateView(from: interactor.deviceState)
    }

    @objc private func handleDismiss() {
        actionHandler?(.finish)
    }

    @objc private func redeemVoucher() {
        actionHandler?(.navigateToVoucher)
    }

    @objc private func showDevices() {
        actionHandler?(.navigateToDevices)
    }

    @objc private func backupKeys() {
        actionHandler?(.navigateToBackup)
    }

    @objc private func deleteAccount() {
        actionHandler?(.navigateToDeleteAccount)
    }

    /// The beta row opens the same explanation as the header chip.
    @objc private func explainBeta() {
        let alert = UIAlertController(
            title: WarrenBetaExplanation.title(),
            message: WarrenBetaExplanation.paragraphs(networkInfo: betaNetworkInfo).joined(separator: "\n\n"),
            preferredStyle: .alert
        )
        alert.addAction(UIAlertAction(title: NSLocalizedString("Got it!", comment: ""), style: .default))
        present(alert, animated: true)
    }

    @objc private func requestStoreProducts() {
        actionHandler?(.showPurchaseOptions)
    }
}

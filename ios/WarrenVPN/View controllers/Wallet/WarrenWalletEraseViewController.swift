//
//  WarrenWalletEraseViewController.swift
//  WarrenVPN
//
//  Created by Warren on 2026-05-22 (C.6 follow-up).
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Settings → "Log out" destructive action. Runs the account screen's
//  logout (`WarrenWalletLogout.perform`): takes the tunnel down and wipes
//  the wallet from the iOS Keychain, then hands over to the coordinator,
//  which lands on the wallet login screen. Gated by a confirmation alert
//  because the operation is irreversible without the backup mnemonic.
//

import UIKit

final class WarrenWalletEraseViewController: UIViewController {
    /// The wallet left the device: the coordinator takes the app to the
    /// login screen, as after the account screen's logout.
    var didLogOut: (() -> Void)?

    private let tunnelManager: TunnelManager

    init(tunnelManager: TunnelManager) {
        self.tunnelManager = tunnelManager
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private let stackView: UIStackView = {
        let stack = UIStackView()
        stack.axis = .vertical
        stack.spacing = 16
        stack.alignment = .fill
        stack.translatesAutoresizingMaskIntoConstraints = false
        return stack
    }()

    private let titleLabel: UILabel = {
        let label = UILabel()
        // The account screen's logout words, which desktop and Android share.
        label.text = NSLocalizedString("Log out of this account?", comment: "")
        label.font = UIFont.instrumentSans(size: 22, weight: .semibold, relativeTo: .title2)
        label.textColor = .white
        label.numberOfLines = 0
        return label
    }()

    private let warningLabel: UILabel = {
        let label = UILabel()
        label.text = NSLocalizedString(
            "Logging out erases this account from this device. There is no email "
                + "or password to log back in, your recovery phrase is the ONLY way "
                + "to restore it.",
            comment: ""
        )
        label.font = UIFont.instrumentSans(size: 15, relativeTo: .subheadline)
        label.textColor = .white.withAlphaComponent(0.75)
        label.numberOfLines = 0
        return label
    }()

    private lazy var eraseButton: UIButton = {
        let button = UIButton(type: .system)
        button.setTitle(NSLocalizedString("Log out", comment: ""), for: .normal)
        button.setTitleColor(.white, for: .normal)
        button.backgroundColor = .Warren.error
        button.titleLabel?.font = UIFont.instrumentSans(size: 17, weight: .semibold)
        button.layer.cornerRadius = 8
        button.heightAnchor.constraint(equalToConstant: 48).isActive = true
        button.addTarget(self, action: #selector(handleEraseTapped), for: .touchUpInside)
        button.translatesAutoresizingMaskIntoConstraints = false
        return button
    }()

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .Warren.navy
        title = NSLocalizedString("Log out", comment: "")

        view.addSubview(stackView)
        stackView.addArrangedSubview(titleLabel)
        stackView.addArrangedSubview(warningLabel)
        stackView.addArrangedSubview(eraseButton)
        NSLayoutConstraint.activate([
            stackView.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 24),
            stackView.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stackView.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
    }

    @objc private func handleEraseTapped() {
        let alert = UIAlertController(
            title: NSLocalizedString("Log out", comment: ""),
            message: NSLocalizedString(
                "If you have not backed up your recovery phrase, your subscription will "
                    + "be lost permanently.",
                comment: ""
            ),
            preferredStyle: .alert
        )
        alert.addAction(
            UIAlertAction(
                title: NSLocalizedString("Cancel", tableName: "Wallet", comment: ""),
                style: .cancel
            )
        )
        alert.addAction(
            UIAlertAction(
                title: NSLocalizedString("Log out", comment: ""),
                style: .destructive,
                handler: { [weak self] _ in
                    guard let self else { return }
                    Task { @MainActor in
                        if await WarrenWalletLogout.perform(tunnelManager: self.tunnelManager) {
                            self.didLogOut?()
                        } else {
                            self.presentRemovalFailure()
                        }
                    }
                }
            )
        )
        present(alert, animated: true)
    }

    private func presentRemovalFailure() {
        let alert = UIAlertController(
            title: NSLocalizedString("Could not remove the wallet from this device. Try again.", comment: ""),
            message: nil,
            preferredStyle: .alert
        )
        alert.addAction(
            UIAlertAction(
                title: NSLocalizedString("Close", tableName: "Wallet", comment: ""),
                style: .default
            )
        )
        present(alert, animated: true)
    }
}

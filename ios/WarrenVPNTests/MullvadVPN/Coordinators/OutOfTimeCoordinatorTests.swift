//
//  OutOfTimeCoordinatorTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Routing
import UIKit
import XCTest

@testable import WarrenMockData
@testable import WarrenREST
@testable import WarrenSettings
@testable import WarrenVPN

/// The voucher sheet the out-of-time screen opens is a child of that screen's
/// coordinator, and the credit it brings lands while the sheet is still open.
/// Leaving the out-of-time route at that moment released the sheet's
/// coordinator with it: the sheet stayed on its form with no confirmation,
/// and Cancel answered nothing. This is the path the App Store reviewer takes
/// with the review voucher. The route has to outlive the sheet, and leave once
/// the sheet is closed.
@MainActor
final class OutOfTimeCoordinatorTests: XCTestCase {
    static let store = InMemorySettingsStore<SettingNotFound>()

    private var host: OutOfTimeRouteHost!
    private var window: UIWindow!

    override static func setUp() {
        SettingsManager.unitTestStore = store
    }

    override static func tearDown() {
        store.reset()
    }

    override func setUpWithError() throws {
        let scene = try XCTUnwrap(
            UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        host = OutOfTimeRouteHost(tunnelManager: Self.makeTunnelManager())
        window = UIWindow(windowScene: scene)
        window.rootViewController = host.navigationContainer
        window.makeKeyAndVisible()
        host.router.present(.outOfTime, animated: false)
    }

    override func tearDownWithError() throws {
        host.navigationContainer.presentedViewController?.dismiss(animated: false)
        window.isHidden = true
        window = nil
        host = nil
    }

    func testACreditKeepsTheOutOfTimeRouteUntilTheVoucherConfirmationIsDismissed() async throws {
        weak var outOfTime = host.outOfTime
        outOfTime?.didRequestRedeemVoucher()
        let form = try await openVoucherForm()

        creditLands(on: outOfTime)

        XCTAssertTrue(
            host.router.isPresenting(route: .outOfTime),
            "the credit took the out-of-time route from under the open voucher sheet")
        XCTAssertEqual(host.sheetOpenOnPaymentDone, [], "the payment was reported done with its sheet still open")
        let sheet = try XCTUnwrap(form.delegate, "the voucher sheet lost its coordinator")
        sheet.redeemVoucherDidSucceed(form, with: REST.SubmitVoucherResponse(timeAdded: 30 * 86_400, newExpiry: .now))
        let confirmation = try await waitFor("the voucher confirmation") {
            form.navigationController?.topViewController as? AddCreditSucceededViewController
        }
        XCTAssertTrue(host.router.isPresenting(route: .outOfTime), "the confirmation shows over a dismissed route")

        try tap(NSLocalizedString("Got it!", comment: ""), in: confirmation.view)

        _ = try await waitFor("the out-of-time route to leave") {
            self.host.router.isPresenting(route: .outOfTime) ? nil : true
        }
        XCTAssertEqual(
            host.sheetOpenOnPaymentDone, [false], "the route left before the sheet closed, or more than once")
    }

    func testCancelClosesTheVoucherSheetAfterACreditLandedUnderIt() async throws {
        weak var outOfTime = host.outOfTime
        outOfTime?.didRequestRedeemVoucher()
        let form = try await openVoucherForm()

        creditLands(on: outOfTime)
        try tap(NSLocalizedString("Cancel", comment: ""), in: form.view)

        _ = try await waitFor("Cancel to close the voucher sheet") {
            self.host.navigationContainer.presentedViewController == nil ? true : nil
        }
        _ = try await waitFor("the out-of-time route to leave once the sheet is closed") {
            self.host.router.isPresenting(route: .outOfTime) ? nil : true
        }
    }

    // MARK: - Helpers

    /// What the app does when a credit lands, in the order `TunnelManager`
    /// notifies: the application coordinator asks the router to leave the
    /// out-of-time route, then the screen's own interactor reports the credit.
    private func creditLands(on outOfTime: OutOfTimeCoordinator?) {
        host.router.dismiss(.outOfTime, animated: false)
        outOfTime?.accountDidGainTime()
    }

    private func openVoucherForm() async throws -> RedeemVoucherViewController {
        try await waitFor("the voucher sheet") {
            guard let sheet = self.host.navigationContainer.presentedViewController as? UINavigationController,
                !sheet.isBeingPresented
            else { return nil }
            return sheet.viewControllers.first as? RedeemVoucherViewController
        }
    }

    private func waitFor<T>(_ what: String, _ probe: () -> T?) async throws -> T {
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            if let value = probe() {
                return value
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw TimedOut(description: "timed out waiting for \(what)")
    }

    private func tap(_ title: String, in view: UIView) throws {
        let button = try XCTUnwrap(
            Self.buttons(in: view).first { ($0.title(for: .normal) ?? $0.configuration?.title) == title },
            "no \(title) button on screen")
        button.sendActions(for: .touchUpInside)
    }

    private static func buttons(in view: UIView) -> [UIButton] {
        view.subviews.flatMap { subview in
            (subview as? UIButton).map { [$0] } ?? buttons(in: subview)
        }
    }

    private static func makeTunnelManager() -> TunnelManager {
        TunnelManager(
            backgroundTaskProvider: UIApplicationStub(),
            tunnelStore: TunnelStore(application: UIApplicationStub()),
            relayCacheTracker: RelayCacheTrackerStub(),
            apiProxy: APIProxyStub(),
            relaySelector: RelaySelectorStub { _ in
                try RelaySelectorStub.nonFallible().selectRelays(
                    tunnelSettings: LatestTunnelSettings(),
                    connectionAttemptCount: 0
                )
            }
        )
    }
}

private struct TimedOut: Error, CustomStringConvertible {
    let description: String
}

/// Hosts the out-of-time route the way `ApplicationCoordinator` does: under the
/// real router and its real dismissal veto, with nothing else of the app.
@MainActor
private final class OutOfTimeRouteHost: Coordinator, @preconcurrency ApplicationRouterDelegate {
    typealias RouteType = AppRoute

    let navigationContainer = RootContainerViewController()
    private(set) var router: ApplicationRouter<AppRoute>!

    /// Whether the voucher sheet was still on screen, each time the out-of-time
    /// coordinator reported its payment done.
    private(set) var sheetOpenOnPaymentDone: [Bool] = []

    private let tunnelManager: TunnelManager

    var outOfTime: OutOfTimeCoordinator? {
        childCoordinators.lazy.compactMap { $0 as? OutOfTimeCoordinator }.first
    }

    init(tunnelManager: TunnelManager) {
        self.tunnelManager = tunnelManager
        super.init()
        router = ApplicationRouter(self)
    }

    func applicationRouter(
        _ router: ApplicationRouter<AppRoute>,
        presentWithContext context: RoutePresentationContext<AppRoute>,
        animated: Bool,
        completion: @escaping @Sendable (Coordinator) -> Void
    ) {
        let coordinator = OutOfTimeCoordinator(
            navigationController: navigationContainer,
            tunnelManager: tunnelManager,
            purchaseEntry: nil
        )
        coordinator.didFinishPayment = { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.sheetOpenOnPaymentDone.append(self.navigationContainer.presentedViewController != nil)
                self.router.dismiss(.outOfTime, animated: false)
            }
        }
        addChild(coordinator)
        coordinator.start(animated: false)
        completion(coordinator)
    }

    /// The out-of-time route is the only one of the primary group here, so its
    /// dismissal closes the group, which the app answers by releasing the
    /// route's coordinator.
    func applicationRouter(
        _ router: ApplicationRouter<AppRoute>,
        dismissWithContext context: RouteDismissalContext<AppRoute>,
        completion: @escaping @Sendable () -> Void
    ) {
        context.dismissedRoutes.forEach { $0.coordinator.removeFromParent() }
        completion()
    }

    func applicationRouter(_ router: ApplicationRouter<AppRoute>, shouldPresent route: AppRoute) -> Bool {
        true
    }

    func applicationRouter(
        _ router: ApplicationRouter<AppRoute>,
        shouldDismissWithContext context: RouteDismissalContext<AppRoute>
    ) -> Bool {
        ApplicationCoordinator.mayDismiss(context)
    }

    func applicationRouter(
        _ router: ApplicationRouter<AppRoute>,
        handleSubNavigationWithContext context: RouteSubnavigationContext<AppRoute>,
        completion: @escaping @Sendable @MainActor () -> Void
    ) {
        completion()
    }
}

//
//  WarrenPurchaseEntryTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenMockData
@testable import WarrenREST
@testable import WarrenRustRuntime
@testable import WarrenSettings
@testable import WarrenVPN

/// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3): no StoreKit
/// purchase and no link to the web checkout. Every purchase goes through
/// `WarrenPurchaseEntry`, which that build never makes, so nothing StoreKit
/// starts there and a button a screen forgot to hide has nothing to open.
final class WarrenPurchaseEntryTests: XCTestCase {
    static let store = InMemorySettingsStore<SettingNotFound>()

    override static func setUp() {
        SettingsManager.unitTestStore = store
    }

    override static func tearDown() {
        store.reset()
    }

    func testTheStoreBuildMakesNoPurchaseEntryAndNoStoreKitManager() throws {
        var made = 0

        let entry = WarrenPurchaseEntry(anchors: try Self.row("prod")) {
            made += 1
            return Self.makeStorePaymentManager()
        }

        XCTAssertNil(entry)
        XCTAssertEqual(made, 0, "the App Store build must not start a StoreKit transaction listener")
    }

    func testABuildThatSellsInTheAppOpensTheCheckoutOfItsOwnChannel() throws {
        let staging = try Self.row("staging")

        let entry = try XCTUnwrap(WarrenPurchaseEntry(anchors: staging) { Self.makeStorePaymentManager() })

        XCTAssertEqual(entry.checkoutURL.absoluteString, staging.checkoutURL + "/")
    }

    /// A screen that made its own StoreKit manager, its own purchase sheet or
    /// its own checkout link would sell past the entry's refusal, and an import
    /// of StoreKit anywhere else could start a transaction observer on the
    /// store build.
    func testOnlyThePurchaseEntryStartsAPurchase() throws {
        let appSources = Self.iosDir.appendingPathComponent("WarrenVPN")
        let entryFile = "Classes/WarrenPurchaseEntry.swift"
        let storeKitHomes = ["StorePaymentManager/", "View controllers/InAppPurchase/"]
        var violations: [String] = []

        for file in try Self.swiftFiles(under: appSources) {
            let relative = String(file.path.dropFirst(appSources.path.count + 1))
            let code = try String(contentsOf: file, encoding: .utf8)
                .components(separatedBy: .newlines)
                .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
                .joined(separator: "\n")
            for pattern in Self.purchaseStarts where code.contains(pattern) && relative != entryFile {
                violations.append("\(relative): \(pattern)")
            }
            if code.contains("import StoreKit"), !storeKitHomes.contains(where: relative.hasPrefix) {
                violations.append("\(relative): import StoreKit")
            }
        }

        XCTAssertEqual(violations, [])
    }

    private static let purchaseStarts = [
        "StorePaymentManager(",
        "InAppPurchaseCoordinator(",
        ".checkoutURL",
    ]

    private static let iosDir = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()

    private static func swiftFiles(under directory: URL) throws -> [URL] {
        let enumerator = try XCTUnwrap(FileManager.default.enumerator(at: directory, includingPropertiesForKeys: nil))
        return enumerator.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
    }

    private static func row(_ name: String) throws -> WarrenProductAnchors {
        let fixture = try ClientRulesFixtures.load("product_env.json")
        let environments = try ClientRulesFixtures.object(fixture, "environments")
        let row = try ClientRulesFixtures.object(environments, name)
        let data = try JSONSerialization.data(withJSONObject: row)
        return try XCTUnwrap(WarrenProductAnchors.decode(String(decoding: data, as: UTF8.self)))
    }

    private static func makeStorePaymentManager() -> StorePaymentManager {
        let tunnelManager = TunnelManager(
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
        return StorePaymentManager(interactor: StorePaymentManagerInteractor(tunnelManager: tunnelManager))
    }
}

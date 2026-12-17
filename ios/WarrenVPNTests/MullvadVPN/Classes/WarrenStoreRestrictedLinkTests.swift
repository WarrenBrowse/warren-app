//
//  WarrenStoreRestrictedLinkTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

/// The same destinations Android's `PlayRestrictedLinkTest` sorts, so the two
/// store builds refuse the same links.
final class WarrenStoreRestrictedLinkTests: XCTestCase {
    func testACheckoutASalesPageOrADownloadIsRestrictedOnTheStoreBuild() {
        let missed = Self.restricted.filter { !isStoreRestrictedLink($0) }

        XCTAssertEqual(missed, [])
    }

    func testAnyOtherDestinationStaysOpen() {
        let refused = Self.open.filter(isStoreRestrictedLink)

        XCTAssertEqual(refused, [])
    }

    private static let restricted = [
        "https://checkout.warrenbrowse.com/?wpid=abc",
        "https://checkout.beta.warrenbrowse.com/",
        "https://warren.ro/tarif",
        "https://warren.ro/en/pricing",
        "https://WARREN.ro/ro/preturi/",
        "https://warren.ro/#pricing",
        "https://warren.ro/en/terms-of-sale",
        "https://warren.ro/fr/remboursement/demande",
        "https://warren.ro/en/withdrawal",
        "https://warren.ro/telecharger",
        "https://beta.warren.ro/en/download",
        "https://example.org/files/warren.apk",
        "not a link at all",
    ]

    private static let open = [
        "https://warren.ro/blog/production-is-open",
        "https://warren.ro/en/privacy#section-8",
        "https://warren.ro/en/terms",
        "https://forum.warrenbrowse.com/t/launch/12",
        "https://warren.ro/en/pricing-history-of-the-beta",
    ]
}

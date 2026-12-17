//
//  WarrenWebsitePageTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenVPN

/// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3), so it links
/// no page that leads to a purchase: the home page carries the pricing section
/// and the FAQ's payment answer links it. The privacy policy and the terms stay
/// on every build, as on the Play build.
final class WarrenWebsitePageTests: XCTestCase {
    func testTheStoreBuildLinksOnlyThePrivacyPolicyAndTheTerms() {
        XCTAssertEqual(WarrenWebsitePage.linked(onStoreBuild: true), [.privacyPolicy, .termsOfUse])
    }

    func testABuildThatSellsInTheAppLinksEveryPage() {
        XCTAssertEqual(WarrenWebsitePage.linked(onStoreBuild: false), [.home, .faq, .privacyPolicy, .termsOfUse])
    }
}

//
//  WarrenWebsitePageTests.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import WarrenRustRuntime
@testable import WarrenVPN

/// The App Store build sells nothing (guidelines 3.1.1 and 3.1.3), so it links
/// no page that leads to a purchase: the home page carries the pricing section
/// and the FAQ's payment answer links it. The privacy policy and the terms stay
/// on every build, as on the Play build, and so do the help and reports pages.
final class WarrenWebsitePageTests: XCTestCase {
    func testTheStoreBuildLinksNoPageThatLeadsToAPurchase() {
        XCTAssertEqual(
            WarrenWebsitePage.linked(onStoreBuild: true),
            [.privacyPolicy, .termsOfUse, .help, .reports]
        )
    }

    func testABuildThatSellsInTheAppLinksEveryPage() {
        XCTAssertEqual(
            WarrenWebsitePage.linked(onStoreBuild: false),
            [.home, .faq, .privacyPolicy, .termsOfUse, .help, .reports]
        )
    }

    // MARK: - The site opened without its chrome

    /// `fixtures/client-rules/store_website_links.json`, the file the Android
    /// reader replays for the Play build.
    func testTheStoreBuildOpensEveryWebsiteLinkWithTheSiteNavigationHiddenAndNoOtherLink() throws {
        let cases = try ClientRulesFixtures.cases(try ClientRulesFixtures.load("store_website_links.json"), "cases")
        XCTAssertGreaterThanOrEqual(cases.count, 20)
        for testCase in cases {
            let url = try ClientRulesFixtures.string(testCase, "url")
            let name = try ClientRulesFixtures.string(testCase, "name")
            XCTAssertEqual(
                WarrenWebsitePage.link(url, onStoreBuild: true),
                try ClientRulesFixtures.string(testCase, "store_build"),
                name
            )
            XCTAssertEqual(WarrenWebsitePage.link(url, onStoreBuild: false), url, name)
        }
    }

    func testTheStoreBuildOpensItsPagesOnItsOwnSiteWithoutTheSiteNavigation() throws {
        let prod = try ClientRulesFixtures.productRow("prod")

        XCTAssertEqual(
            WarrenWebsitePage.allCases.map { $0.url(for: prod).absoluteString },
            [
                "https://warren.ro/?hide_nav",
                "https://warren.ro/faq?hide_nav",
                "https://warren.ro/confidentialite?hide_nav",
                "https://warren.ro/cgu?hide_nav",
                "https://warren.ro/aide?hide_nav",
                "https://warren.ro/signalements?hide_nav",
            ]
        )
    }

    func testABuildOutsideTheStoreOpensItsChannelsPagesAsWritten() throws {
        let beta = try ClientRulesFixtures.productRow("beta")

        XCTAssertEqual(
            WarrenWebsitePage.allCases.map { $0.url(for: beta).absoluteString },
            [
                "https://beta.warren.ro/",
                "https://beta.warren.ro/faq",
                "https://beta.warren.ro/confidentialite",
                "https://beta.warren.ro/cgu",
                "https://beta.warren.ro/aide",
                "https://beta.warren.ro/signalements",
            ]
        )
    }

    /// A page shown as text names its address without the marker, which only
    /// concerns the browser that opens it.
    func testAPageQuotedInTextKeepsItsPlainAddress() throws {
        let prod = try ClientRulesFixtures.productRow("prod")

        XCTAssertEqual(WarrenWebsitePage.reports.address(for: prod), "https://warren.ro/signalements")
    }

    /// Every screen reaches the website through `WarrenWebsitePage`, which is
    /// what applies the rule: a screen that built a website address itself
    /// would open the site with its chrome. The one link a screen gets from the
    /// server, an announcement's call to action, is passed through the rule.
    func testEveryWebsiteLinkGoesThroughThePageTable() throws {
        let iosDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()  // Classes
            .deletingLastPathComponent()  // MullvadVPN
            .deletingLastPathComponent()  // WarrenVPNTests
            .deletingLastPathComponent()  // ios
        let rule = "WarrenWebsitePage.swift"
        let spellings = ["websiteURL", "warren.ro/", "//warren.ro", ".warren.ro"]

        var offenders: [String] = []
        for directory in ["WarrenVPN", "Shared", "PacketTunnel", "PacketTunnelCore"] {
            let base = iosDir.appendingPathComponent(directory)
            guard let walker = FileManager.default.enumerator(at: base, includingPropertiesForKeys: nil) else {
                continue
            }
            for case let file as URL in walker where file.pathExtension == "swift" && file.lastPathComponent != rule {
                let text = try String(contentsOf: file, encoding: .utf8)
                let previewless = text.components(separatedBy: "#Preview").first ?? text
                for line in previewless.split(separator: "\n") {
                    let code = line.drop { $0 == " " }
                    if code.hasPrefix("//") || code.hasPrefix("*") { continue }
                    if spellings.contains(where: { line.contains($0) }) {
                        offenders.append("\(file.lastPathComponent): \(code)")
                    }
                }
            }
        }
        XCTAssertEqual(offenders, [], "open the page through WarrenWebsitePage instead")

        let announcement = try String(
            contentsOf: iosDir.appendingPathComponent(
                "WarrenVPN/View controllers/Announcement/WarrenAnnouncementView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            announcement.contains("WarrenWebsitePage.link("),
            "an announcement's call to action opens without the rule"
        )
    }
}

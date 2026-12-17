//
//  WarrenWebsitePage.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import WarrenRustRuntime

/// The website pages the app links, and whether the App Store build may link
/// them (Android `WebsitePage`). That build sells nothing (guidelines 3.1.1 and
/// 3.1.3), so a page that exists for buyers stays unlinked there: the home
/// page, which carries the pricing section, and the FAQ, whose payment answer
/// links it. The privacy policy and the terms stay linked on every build: App
/// Review requires the privacy policy inside the app, and the terms are the
/// contract the user is under.
///
/// Every screen opens the website through this table, on its own channel's
/// site, and the App Store build opens it without the site's chrome (`link`).
enum WarrenWebsitePage: CaseIterable {
    case home
    case faq
    case privacyPolicy
    case termsOfUse
    case help
    case reports

    private var leadsToPurchase: Bool {
        switch self {
        case .home, .faq: true
        case .privacyPolicy, .termsOfUse, .help, .reports: false
        }
    }

    private var path: String {
        switch self {
        case .home: "/"
        case .faq: "/faq"
        case .privacyPolicy: "/confidentialite"
        case .termsOfUse: "/cgu"
        case .help: "/aide"
        case .reports: "/signalements"
        }
    }

    static func linked(onStoreBuild isStoreBuild: Bool) -> [WarrenWebsitePage] {
        allCases.filter { !(isStoreBuild && $0.leadsToPurchase) }
    }

    var isLinked: Bool {
        Self.linked(onStoreBuild: WarrenProductAnchors.current.isStoreBuild).contains(self)
    }

    /// The page as a screen opens it.
    var url: URL { url(for: .current) }

    func url(for anchors: WarrenProductAnchors) -> URL {
        URL(string: Self.link(address(for: anchors), onStoreBuild: anchors.isStoreBuild))!
    }

    /// The page as text quotes it, without the marker meant for the browser.
    var address: String { address(for: .current) }

    func address(for anchors: WarrenProductAnchors) -> String {
        anchors.websiteURL + path
    }

    /// `url` as the App Store build opens it: a link to the website carries
    /// `hide_nav`, which makes the site paint no menu, install button,
    /// breadcrumb or footer. That chrome links the pricing page, and the build
    /// links no purchase outside the app. Any other link, and every link on
    /// another build, is returned as written. The rule is shared with the Play
    /// build in `fixtures/client-rules/store_website_links.json`.
    static func link(_ url: String, onStoreBuild isStoreBuild: Bool) -> String {
        guard isStoreBuild, isWebsite(url) else { return url }
        let base = url.prefix { $0 != "#" }
        let fragment = url[base.endIndex...]
        guard let mark = base.firstIndex(of: "?") else { return "\(base)?\(hideNav)\(fragment)" }
        let query = base[base.index(after: mark)...]
        let marked = query.split(separator: "&").contains { $0 == hideNav || $0.hasPrefix("\(hideNav)=") }
        guard !marked else { return url }
        return "\(base)\(query.isEmpty ? "" : "&")\(hideNav)\(fragment)"
    }

    static func link(_ url: URL, onStoreBuild isStoreBuild: Bool = WarrenProductAnchors.current.isStoreBuild) -> URL {
        URL(string: link(url.absoluteString, onStoreBuild: isStoreBuild)) ?? url
    }

    private static let hideNav = "hide_nav"
    private static let websiteDomain = "warren.ro"

    private static func isWebsite(_ url: String) -> Bool {
        guard let components = URLComponents(string: url),
            let scheme = components.scheme?.lowercased(), scheme == "https" || scheme == "http",
            let host = components.host?.lowercased()
        else { return false }
        return host == websiteDomain || host.hasSuffix(".\(websiteDomain)")
    }
}

//
//  WarrenWebsitePage.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import WarrenRustRuntime

/// The website pages the app links, and whether the App Store build may link
/// them (Android `WebsitePage`). That build sells nothing (guidelines 3.1.1 and
/// 3.1.3), so a page that exists for buyers stays unlinked there: the home
/// page, which carries the pricing section, and the FAQ, whose payment answer
/// links it. The privacy policy and the terms stay linked on every build: App
/// Review requires the privacy policy inside the app, and the terms are the
/// contract the user is under.
enum WarrenWebsitePage: CaseIterable {
    case home
    case faq
    case privacyPolicy
    case termsOfUse

    private var leadsToPurchase: Bool {
        switch self {
        case .home, .faq: true
        case .privacyPolicy, .termsOfUse: false
        }
    }

    static func linked(onStoreBuild isStoreBuild: Bool) -> [WarrenWebsitePage] {
        allCases.filter { !(isStoreBuild && $0.leadsToPurchase) }
    }

    var isLinked: Bool {
        Self.linked(onStoreBuild: WarrenProductAnchors.current.isStoreBuild).contains(self)
    }
}

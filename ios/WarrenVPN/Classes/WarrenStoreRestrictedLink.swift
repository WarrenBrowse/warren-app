//
//  WarrenStoreRestrictedLink.swift
//  WarrenVPN
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation

/// Whether the App Store build must not open `url`: a checkout, a page that
/// sells (pricing, terms of sale, refund, withdrawal), or a download outside
/// the store. That build sells nothing and links no purchase outside the app
/// (guidelines 3.1.1 and 3.1.3), and it updates from the App Store only
/// (guideline 2.5.2). Android's `isPlayRestrictedLink`, rule for rule.
///
/// It reads the website's route names in its three locales, on any host, with
/// or without the locale prefix. A link it cannot parse is restricted.
func isStoreRestrictedLink(_ url: String) -> Bool {
    guard let components = URLComponents(string: url.trimmingCharacters(in: .whitespaces)),
        let host = components.host?.lowercased()
    else {
        return true
    }
    let segments = components.path.lowercased().split(separator: "/").map(String.init)
    let route = segments.drop(while: storeLinkLocales.contains).first
    return host.hasPrefix("checkout.")
        || route.map(storeRestrictedRoutes.contains) == true
        || components.fragment == "pricing"
        || segments.last?.hasSuffix(".apk") == true
}

private let storeLinkLocales: Set<String> = ["fr", "en", "ro"]

private let storeRestrictedRoutes: Set<String> = [
    // Pricing.
    "tarif", "pricing", "preturi",
    // Terms of sale.
    "cgv", "terms-of-sale", "conditii-de-vanzare",
    // Refund policy and its request form.
    "remboursement", "refund", "rambursare",
    // Right of withdrawal.
    "retractation", "withdrawal", "retragere",
    // The download page, which offers the other platforms' installers.
    "telecharger", "download", "descarca",
]

//
//  WarrenHostRequest.swift
//  WarrenREST
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation

/// Every request the app and the packet tunnel send to a Warren host.
///
/// URLSession fills in what a request leaves unset: its default User-Agent
/// names the app, its build number and the CFNetwork and Darwin versions, its
/// Accept-Language the user's languages, and the cookie store and the cache
/// add cookies and validators that can tag one install. Each of those is set
/// here to a value every install shares, or kept out.
public enum WarrenHostRequest {
    /// The token every Warren client sends (`warren_contract::product::USER_AGENT`),
    /// so a server cannot tell a request Swift built from one Rust built.
    static let userAgent = "warren-app"

    public static func get(_ url: URL, timeout: TimeInterval) -> URLRequest {
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.httpShouldHandleCookies = false
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")
        request.setValue("*", forHTTPHeaderField: "Accept-Language")
        return request
    }
}

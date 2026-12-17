//
//  WarrenMultihopDirectoryRequestTests.swift
//  PacketTunnelCoreTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import XCTest

@testable import PacketTunnelCore
@testable import WarrenRustRuntime

/// The tunnel fetches the multi-hop directory from the API on every start and
/// every refresh, so what the request tells the server is sent by every
/// install, all day: no app, build or system version, no device language, no
/// cookie and no cache validator (`WarrenHostRequest`).
final class WarrenMultihopDirectoryRequestTests: XCTestCase {
    func testTheDirectoryRequestNamesNoVersionNoDeviceAndCarriesNoCookieOrValidator() async throws {
        let sent = SentDirectoryRequests()

        _ = await WarrenQuinnTunnelImplementation.fetchDirectory(atPath: "/v2/multihop/directory") { request in
            sent.append(request)
            throw URLError(.notConnectedToInternet)
        }

        let request = try XCTUnwrap(sent.only)
        XCTAssertEqual(
            request.url?.absoluteString,
            "\(WarrenProductAnchors.current.apiURL)/v2/multihop/directory"
        )
        XCTAssertEqual(request.httpMethod, "GET")
        XCTAssertEqual(request.allHTTPHeaderFields, ["User-Agent": "warren-app", "Accept-Language": "*"])
        XCTAssertFalse(request.httpShouldHandleCookies)
        XCTAssertEqual(request.cachePolicy, .reloadIgnoringLocalCacheData)
    }
}

private final class SentDirectoryRequests: @unchecked Sendable {
    private let lock = NSLock()
    private var requests: [URLRequest] = []

    func append(_ request: URLRequest) {
        lock.withLock { requests.append(request) }
    }

    var only: URLRequest? {
        lock.withLock { requests.count == 1 ? requests.first : nil }
    }
}

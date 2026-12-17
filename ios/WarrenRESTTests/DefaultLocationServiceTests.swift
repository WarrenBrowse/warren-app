//
//  DefaultLocationServiceTests.swift
//  MullvadVPN
//
//  Created by Jon Petersson on 2025-10-15.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import XCTest

@testable import WarrenMockData
@testable import WarrenREST

class DefaultLocationServiceTests: XCTestCase {
    private let encoder = JSONEncoder()

    func testFetchCurrentLocationIdentifier() async throws {
        let mockData = try encoder.encode(
            REST.ServerLocation(
                country: "USA",
                city: "Dallas, TX",
                latitude: 32.89748,
                longitude: -97.040443
            )
        )

        let locationService = DefaultLocationService(
            urlSession: URLSessionStub(
                response: (mockData, URLResponse())
            ),
            relayCache: try MockRelayCache().read()
        )

        let identifier = try await locationService.fetchCurrentLocationIdentifier()

        XCTAssertEqual(identifier?.country, "us")
        XCTAssertEqual(identifier?.city, "dal")
    }

    /// The location check asks a Warren host where the device egresses, so it
    /// names no app, build or system version and carries no cookie or cache
    /// validator, like every request to a Warren host (`WarrenHostRequest`).
    func testTheLocationRequestNamesNoVersionNoDeviceAndCarriesNoCookieOrValidator() async throws {
        let session = URLSessionStub(response: (Data(), URLResponse()))
        let locationService = DefaultLocationService(urlSession: session, relayCache: try MockRelayCache().read())

        _ = try await locationService.fetchCurrentLocationIdentifier()

        XCTAssertEqual(session.requests.count, 1)
        let request = try XCTUnwrap(session.requests.first)
        XCTAssertEqual(request.url?.absoluteString, REST.amIWarrenHostname)
        XCTAssertEqual(request.allHTTPHeaderFields, ["User-Agent": "warren-app", "Accept-Language": "*"])
        XCTAssertFalse(request.httpShouldHandleCookies)
        XCTAssertEqual(request.cachePolicy, .reloadIgnoringLocalCacheData)
    }
}

//
//  URLSessionStub.swift
//  MullvadVPNTests
//
//  Created by Mojgan on 2023-10-25.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import WarrenTypes

class URLSessionStub: URLSessionProtocol {
    var response: (Data, URLResponse)
    private(set) var requests: [URLRequest] = []

    init(response: (Data, URLResponse)) {
        self.response = response
    }

    func data(for request: URLRequest) async throws -> (Data, URLResponse) {
        requests.append(request)
        return response
    }
}

//
//  StoredAccountData.swift
//  MullvadVPN
//
//  Created by Marco Nikic on 2023-07-31.
//  Copyright © 2026 Mullvad VPN AB. All rights reserved.
//

import Foundation

public struct StoredAccountData: Codable, Equatable, Sendable {
    /// Account identifier.
    public var identifier: String

    /// Account number.
    public var number: String

    /// Account expiry.
    public var expiry: Date

    /// Returns `true` if account has expired.
    public var isExpired: Bool {
        expiry <= Date()
    }

    /// What a wallet-backed login stores as its expiry until the account API
    /// answers. It keeps the out-of-time gate closed, and it is no date to
    /// show: read `fetchedExpiry` for that.
    public static let unfetchedExpiry: Date = .distantFuture

    /// The expiry the account API answered, `nil` while only the placeholder
    /// is stored.
    public var fetchedExpiry: Date? {
        expiry == Self.unfetchedExpiry ? nil : expiry
    }

    public init(identifier: String, number: String, expiry: Date) {
        self.identifier = identifier
        self.number = number
        self.expiry = expiry
    }
}

extension StoredAccountData {
    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.identifier = try container.decode(String.self, forKey: .identifier)
        self.number = try container.decode(String.self, forKey: .number)
        self.expiry = try container.decode(Date.self, forKey: .expiry)
    }
}

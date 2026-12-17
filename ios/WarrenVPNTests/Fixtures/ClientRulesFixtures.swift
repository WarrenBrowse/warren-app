//
//  ClientRulesFixtures.swift
//  WarrenVPNTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation

@testable import WarrenRustRuntime

/// The cross-platform client-rule fixtures (`fixtures/client-rules/README.md`
/// at the repository root), read here the way the Rust crates, the JVM suite
/// and the desktop suite read them: one file, several readers, no copy.
/// Located from this source file's own path; the simulator process runs on
/// the host and reads the checkout directly, so the test bundle carries no
/// copy that could go stale.
enum ClientRulesFixtures {
    enum Failure: Error {
        case notAnObject(String)
        case missingKey(String)
    }

    static let directory: URL = {
        // ios/WarrenVPNTests/Fixtures/ClientRulesFixtures.swift
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("fixtures/client-rules", isDirectory: true)
    }()

    static func load(_ name: String) throws -> [String: Any] {
        let data = try Data(contentsOf: directory.appendingPathComponent(name))
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw Failure.notAnObject(name)
        }
        return object
    }

    /// Whether the iOS reader must leave `case` alone (a divergence a later lot closes).
    static func skippedOnIOS(_ testCase: [String: Any]) -> Bool {
        (testCase["skip"] as? [String])?.contains("ios") == true
    }

    static func cases(_ object: [String: Any], _ key: String) throws -> [[String: Any]] {
        guard let cases = object[key] as? [[String: Any]] else { throw Failure.missingKey(key) }
        return cases
    }

    static func string(_ object: [String: Any], _ key: String) throws -> String {
        guard let value = object[key] as? String else { throw Failure.missingKey(key) }
        return value
    }

    static func object(_ object: [String: Any], _ key: String) throws -> [String: Any] {
        guard let value = object[key] as? [String: Any] else { throw Failure.missingKey(key) }
        return value
    }

    static func int(_ object: [String: Any], _ key: String) throws -> Int {
        guard let value = object[key] as? NSNumber else { throw Failure.missingKey(key) }
        return value.intValue
    }

    static func ints(_ object: [String: Any], _ key: String) throws -> [Int] {
        guard let value = object[key] as? [NSNumber] else { throw Failure.missingKey(key) }
        return value.map(\.intValue)
    }

    static func bool(_ object: [String: Any], _ key: String) throws -> Bool {
        guard let value = object[key] as? Bool else { throw Failure.missingKey(key) }
        return value
    }

    /// A field the fixture may leave out, defaulting to `fallback`.
    static func bool(_ object: [String: Any], _ key: String, or fallback: Bool) -> Bool {
        object[key] as? Bool ?? fallback
    }

    /// One row of `product_env.json` (`prod`, `staging`, `beta`), decoded the
    /// way the compiled table is.
    static func productRow(_ name: String) throws -> WarrenProductAnchors {
        let environments = try object(try load("product_env.json"), "environments")
        let data = try JSONSerialization.data(withJSONObject: try object(environments, name))
        guard let row = WarrenProductAnchors.decode(String(decoding: data, as: UTF8.self)) else {
            throw Failure.notAnObject(name)
        }
        return row
    }
}

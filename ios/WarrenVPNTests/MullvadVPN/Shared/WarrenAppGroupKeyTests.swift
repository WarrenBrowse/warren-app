//
//  WarrenAppGroupKeyTests.swift
//  WarrenVPNTests
//
//  Created by Warren on 2026-05-22.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Coverage tests for `WarrenAppGroupKey` (Shared/). Ensures the
//  rawValue strings stay stable across refactors (silent rename
//  would break cross-process App Group reads since the PacketTunnel
//  extension and main app compile separately).
//

import XCTest
@testable import WarrenVPN


final class WarrenAppGroupKeyTests: XCTestCase {
    /// All declared keys are present in `allCases`. Adding a key
    /// without updating consumers (WarrenAppGroupEvents observer +
    /// WarrenQuinnTunnelImplementation.broadcastEvent) is a bug ; this
    /// test fails fast so the omission is caught at build time.
    func test_allCases_includesAllExpectedKeys() {
        let cases = WarrenAppGroupKey.allCases
        XCTAssertEqual(cases.count, 23, "Add the new key to consumers before expanding allCases")
        // Event surfaces (PacketTunnel extension to main app observer).
        XCTAssertTrue(cases.contains(.lastFailoverExit))
        XCTAssertTrue(cases.contains(.lastFailoverAt))
        XCTAssertTrue(cases.contains(.obfuscationActive))
        // NAT-PMP mapping surface (WarrenNatPmpSettingsView status rows).
        XCTAssertTrue(cases.contains(.natPmpExternalPort))
        XCTAssertTrue(cases.contains(.natPmpStatus))
        XCTAssertTrue(cases.contains(.natPmpMappedAt))
        XCTAssertTrue(cases.contains(.natPmpLifetimeSeconds))
        XCTAssertTrue(cases.contains(.natPmpFailureReason))
        XCTAssertTrue(cases.contains(.natPmpRetryAfterSeconds))
        XCTAssertTrue(cases.contains(.natPmpRateLimitedAt))
        // A mapping refused as not authorized, and asked for again.
        XCTAssertTrue(cases.contains(.natPmpRefusal))
        XCTAssertTrue(cases.contains(.natPmpRefusedAt))
        XCTAssertTrue(cases.contains(.natPmpClockOffsetSeconds))
        // The day a ban lapses, for the suspension message.
        XCTAssertTrue(cases.contains(.accountBanLapsesAt))
        // The goodput prober's verdict for the live session.
        XCTAssertTrue(cases.contains(.pathHealth))
        // Tunnel statistics snapshot (WarrenTunnelStatisticsView).
        XCTAssertTrue(cases.contains(.bytesIn))
        XCTAssertTrue(cases.contains(.bytesOut))
        XCTAssertTrue(cases.contains(.connectedDurationSeconds))
        XCTAssertTrue(cases.contains(.failoverCount))
        XCTAssertTrue(cases.contains(.tunnelState))
        XCTAssertTrue(cases.contains(.tunnelFailureReason))
        // Exit-pubkey TOFU mismatch surface (WarrenPubKeyWarning alert).
        XCTAssertTrue(cases.contains(.pinMismatch))
        XCTAssertTrue(cases.contains(.pinMismatchAt))
    }

    /// Raw values follow the `WarrenTunnel.<field>` convention so they
    /// cluster in the App Group inspector and don't collide with
    /// Mullvad-fork keys.
    func test_rawValues_followConvention() {
        for key in WarrenAppGroupKey.allCases {
            XCTAssertTrue(
                key.rawValue.hasPrefix("WarrenTunnel."),
                "Key \(key) raw value \(key.rawValue) must start with WarrenTunnel."
            )
        }
    }

    /// The exact raw value strings - pinning prevents silent renames.
    /// If a key needs to be renamed, update this test AND every
    /// producer/consumer in lock-step.
    func test_rawValues_exactStrings() {
        XCTAssertEqual(WarrenAppGroupKey.lastFailoverExit.rawValue, "WarrenTunnel.lastFailoverExit")
        XCTAssertEqual(WarrenAppGroupKey.lastFailoverAt.rawValue, "WarrenTunnel.lastFailoverAt")
        XCTAssertEqual(WarrenAppGroupKey.obfuscationActive.rawValue, "WarrenTunnel.obfuscationActive")
        XCTAssertEqual(WarrenAppGroupKey.natPmpExternalPort.rawValue, "WarrenTunnel.natPmpExternalPort")
        XCTAssertEqual(WarrenAppGroupKey.natPmpStatus.rawValue, "WarrenTunnel.natPmpStatus")
        XCTAssertEqual(WarrenAppGroupKey.natPmpMappedAt.rawValue, "WarrenTunnel.natPmpMappedAt")
        XCTAssertEqual(WarrenAppGroupKey.natPmpLifetimeSeconds.rawValue, "WarrenTunnel.natPmpLifetimeSeconds")
        XCTAssertEqual(WarrenAppGroupKey.natPmpFailureReason.rawValue, "WarrenTunnel.natPmpFailureReason")
        XCTAssertEqual(
            WarrenAppGroupKey.natPmpRetryAfterSeconds.rawValue, "WarrenTunnel.natPmpRetryAfterSeconds")
        XCTAssertEqual(WarrenAppGroupKey.natPmpRateLimitedAt.rawValue, "WarrenTunnel.natPmpRateLimitedAt")
        XCTAssertEqual(WarrenAppGroupKey.pathHealth.rawValue, "WarrenTunnel.pathHealth")
        XCTAssertEqual(WarrenAppGroupKey.bytesIn.rawValue, "WarrenTunnel.bytesIn")
        XCTAssertEqual(WarrenAppGroupKey.bytesOut.rawValue, "WarrenTunnel.bytesOut")
        XCTAssertEqual(WarrenAppGroupKey.connectedDurationSeconds.rawValue, "WarrenTunnel.connectedDurationSeconds")
        XCTAssertEqual(WarrenAppGroupKey.failoverCount.rawValue, "WarrenTunnel.failoverCount")
        XCTAssertEqual(WarrenAppGroupKey.tunnelState.rawValue, "WarrenTunnel.state")
        XCTAssertEqual(WarrenAppGroupKey.tunnelFailureReason.rawValue, "WarrenTunnel.failureReason")
    }

    /// The extension publishes these codes and the app words them, so the
    /// two sides agree on spelling, never on English words.
    func test_tunnelStateCodes_exactStrings() {
        XCTAssertEqual(
            WarrenTunnelStateCode.allCases.map(\.rawValue),
            ["disconnected", "connecting", "connected", "reconnecting", "failed"]
        )
    }

    /// No two keys share a raw value (would silently overwrite each
    /// other in UserDefaults).
    func test_rawValues_areUnique() {
        let rawValues = WarrenAppGroupKey.allCases.map(\.rawValue)
        let uniqueRawValues = Set(rawValues)
        XCTAssertEqual(rawValues.count, uniqueRawValues.count, "Duplicate raw values found in WarrenAppGroupKey")
    }
}

/// Neither process opts out of App Transport Security: every request either
/// makes goes over HTTPS through URLSession, or through the Rust clients,
/// which ATS does not govern. An opt-out would only remove the system's
/// refusal of a plain-HTTP URL introduced by mistake.
final class AppTransportSecurityTests: XCTestCase {
    func test_theAppKeepsAppTransportSecurity() throws {
        let info = try XCTUnwrap(Bundle.main.infoDictionary)

        XCTAssertNil(info["NSAppTransportSecurity"])
    }

    func test_thePacketTunnelKeepsAppTransportSecurity() throws {
        let plugIns = try XCTUnwrap(Bundle.main.builtInPlugInsURL)
        let tunnel = try XCTUnwrap(Bundle(url: plugIns.appendingPathComponent("PacketTunnel.appex")))
        let info = try XCTUnwrap(tunnel.infoDictionary)
        let extensionInfo = try XCTUnwrap(info["NSExtension"] as? [String: Any])

        XCTAssertNil(info["NSAppTransportSecurity"])
        XCTAssertNil(extensionInfo["NSAppTransportSecurity"])
    }
}

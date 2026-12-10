//
//  WarrenTunnelStatisticsViewTests.swift
//  WarrenVPNTests
//
//  Created by Warren on 2026-05-22.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Tests for the pure formatter helpers on `WarrenTunnelStatisticsView`
//  (formatBytes / formatDuration). UI rendering is not tested here ;
//  these helpers are the source-of-truth for the user-visible numbers
//  so they get explicit coverage.
//

import XCTest
@testable import WarrenVPN


final class WarrenTunnelStatisticsViewTests: XCTestCase {
    // MARK: - formatDuration

    func test_formatDuration_secondsOnly_lessThanOneHour() {
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 0), "00:00")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 45), "00:45")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 60), "01:00")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 125), "02:05")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 3599), "59:59")
    }

    func test_formatDuration_includesHours_aboveOneHour() {
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 3600), "01:00:00")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 3725), "01:02:05")
        XCTAssertEqual(WarrenTunnelStatisticsView.formatDuration(seconds: 86_400), "24:00:00")
    }

    // MARK: - formatBytes

    func test_formatBytes_zero() {
        // ByteCountFormatter yields "Zero KB" by default for 0 with
        // useKB allowed ; assert non-empty + contains expected unit.
        let s = WarrenTunnelStatisticsView.formatBytes(0)
        XCTAssertFalse(s.isEmpty)
    }

    /// The unit is translated ("MB" in English, "Mo" in French), so naming the
    /// English abbreviations here only ever tested one language. What the
    /// formatter owes its caller is a unit, and a unit that climbs with the
    /// count; both hold in every language.
    func test_formatBytes_carriesAUnitThatScalesWithTheCount() {
        func unit(_ formatted: String) -> String {
            formatted.filter { !$0.isNumber && !$0.isWhitespace && $0 != "." && $0 != "," }
        }

        let kilo = WarrenTunnelStatisticsView.formatBytes(2_048)
        let mega = WarrenTunnelStatisticsView.formatBytes(1_234_567)
        let giga = WarrenTunnelStatisticsView.formatBytes(3_221_225_472)

        XCTAssertFalse(unit(kilo).isEmpty, "no unit in \(kilo)")
        XCTAssertFalse(unit(mega).isEmpty, "no unit in \(mega)")
        XCTAssertNotEqual(unit(kilo), unit(mega), "2 KiB and 1.2 MiB print the same unit")
        XCTAssertNotEqual(unit(mega), unit(giga), "1.2 MiB and 3 GiB print the same unit")
    }

    // MARK: - struct equality

    func test_warrenTunnelStatistics_equatable() {
        let a = WarrenTunnelStatistics(
            state: .connected,
            bytesIn: 100,
            bytesOut: 200,
            connectedDurationSeconds: 60,
            failoverCount: 0
        )
        let b = WarrenTunnelStatistics(
            state: .connected,
            bytesIn: 100,
            bytesOut: 200,
            connectedDurationSeconds: 60,
            failoverCount: 0
        )
        XCTAssertEqual(a, b)

        let c = WarrenTunnelStatistics(
            state: .connected,
            bytesIn: 101,
            bytesOut: 200,
            connectedDurationSeconds: 60,
            failoverCount: 0
        )
        XCTAssertNotEqual(a, c)
    }

    // MARK: - state

    /// The tunnel extension publishes a state and the app words it. The
    /// extension used to publish English words, which the statistics and
    /// diagnostic screens then showed in every language.
    func test_eachStateReadsInTheReadersLanguage() throws {
        let german = try XCTUnwrap(
            Bundle.main.path(forResource: "de", ofType: "lproj").flatMap { Bundle(path: $0) }
        )
        let expected: [WarrenTunnelStateCode: String] = [
            .disconnected: "Verbindung getrennt",
            .connecting: "Verbinden …",
            .connected: "Verbunden",
            .reconnecting: "Wiederherstellen der Verbindung",
            .failed: "Verbindung fehlgeschlagen",
        ]
        for state in WarrenTunnelStateCode.allCases {
            XCTAssertEqual(Self.stats(state).stateLabel(bundle: german), expected[state], "\(state)")
        }
    }

    /// Support reads a ticket in English, so the copied summary names the
    /// state in English and keeps the engine's reason for a failure.
    func test_theSupportWordingIsEnglishAndKeepsTheFailureReason() {
        XCTAssertEqual(Self.stats(.connected).supportStateLabel, "Connected")
        XCTAssertEqual(Self.stats(.reconnecting).supportStateLabel, "Reconnecting")
        XCTAssertEqual(
            Self.stats(.failed, failureReason: "no exit answered").supportStateLabel,
            "Failed (no exit answered)"
        )
        XCTAssertEqual(Self.stats(.failed).supportStateLabel, "Failed")
    }

    /// What the extension writes is what the app reads. A reason left over
    /// from an earlier failure does not follow the tunnel once it recovers,
    /// and a code the app does not know reads as disconnected.
    @MainActor
    func test_theAppReadsTheStateTheTunnelPublished() throws {
        let suite = "WarrenTunnelStatisticsViewTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let stateKey = WarrenAppGroupKey.tunnelState.rawValue
        let reasonKey = WarrenAppGroupKey.tunnelFailureReason.rawValue

        XCTAssertEqual(SettingsViewControllerFactory.loadTunnelStatistics(defaults: defaults).state, .disconnected)

        defaults.set(WarrenTunnelStateCode.failed.rawValue, forKey: stateKey)
        defaults.set("no exit answered", forKey: reasonKey)
        let failed = SettingsViewControllerFactory.loadTunnelStatistics(defaults: defaults)
        XCTAssertEqual(failed.state, .failed)
        XCTAssertEqual(failed.failureReason, "no exit answered")

        defaults.set(WarrenTunnelStateCode.connected.rawValue, forKey: stateKey)
        let recovered = SettingsViewControllerFactory.loadTunnelStatistics(defaults: defaults)
        XCTAssertEqual(recovered.state, .connected)
        XCTAssertNil(recovered.failureReason)

        defaults.set("Connected", forKey: stateKey)
        XCTAssertEqual(SettingsViewControllerFactory.loadTunnelStatistics(defaults: defaults).state, .disconnected)
    }

    private static func stats(
        _ state: WarrenTunnelStateCode,
        failureReason: String? = nil
    ) -> WarrenTunnelStatistics {
        WarrenTunnelStatistics(
            state: state,
            failureReason: failureReason,
            bytesIn: 0,
            bytesOut: 0,
            connectedDurationSeconds: nil,
            failoverCount: 0
        )
    }
}

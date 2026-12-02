//
//  WarrenQuinnAdapterTests.swift
//  WarrenRustRuntimeTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
import NetworkExtension
import XCTest

@testable import WarrenRustRuntime

/// The pure seams of `WarrenQuinnAdapter`, the Swift side of the tunnel FFI.
///
/// The adapter is the whole datapath plumbing between the app and the Rust
/// engine, and it appeared in the test corpus only as a mock: every test that
/// named it substituted it. The parts below need no tunnel and no network, and
/// each one decides something a user sees or a security decision rests on.
final class WarrenQuinnAdapterTests: XCTestCase {
    // MARK: - Key length

    /// Both documented error paths of `WarrenQuinnAdapterError`. A key of the
    /// wrong length reaching the FFI is a buffer the Rust side reads 32 bytes
    /// out of regardless, so the refusal has to happen here.
    func testAKeyOfTheWrongLengthIsRefusedRatherThanPassedOn() {
        for count in [0, 31, 33, 64] {
            XCTAssertThrowsError(
                try WarrenQuinnAdapter.fixedKeyBytes(
                    Data(repeating: 0xab, count: count), count: 32, field: "exitPubkey"),
                "a \(count)-byte key was accepted"
            ) { error in
                guard case let WarrenQuinnAdapterError.invalidKeyLength(field, expected, actual) = error
                else {
                    return XCTFail("unexpected error \(error)")
                }
                XCTAssertEqual(field, "exitPubkey")
                XCTAssertEqual(expected, 32)
                XCTAssertEqual(actual, count)
            }
        }
    }

    func testAKeyOfTheRightLengthComesBackAsItsBytes() throws {
        let key = Data((0..<32).map { UInt8($0) })
        let bytes = try WarrenQuinnAdapter.fixedKeyBytes(key, count: 32, field: "exitPubkey")
        XCTAssertEqual(bytes, [UInt8](key))
    }

    // MARK: - Pin mismatch decoding

    /// The exact payload `warren_tunnel_ffi.rs` writes when an exit serves a
    /// key other than the pinned one. Its keys are snake_case and the Swift
    /// struct's are not, so the mapping is the contract: decode it wrong and
    /// the user is asked to judge an empty dialog.
    func testTheMismatchTheEngineWritesDecodesFieldForField() throws {
        let json = """
            {"exit_id":"0011223344556677","observed":"\(String(repeating: "b", count: 64))",\
            "pinned":"\(String(repeating: "a", count: 64))","country":"ch"}
            """
        let mismatch = try XCTUnwrap(WarrenQuinnAdapter.decodePinMismatch(json))
        XCTAssertEqual(mismatch.exitId, "0011223344556677")
        XCTAssertEqual(mismatch.observed, String(repeating: "b", count: 64))
        XCTAssertEqual(mismatch.pinned, String(repeating: "a", count: 64))
        XCTAssertEqual(mismatch.country, "ch")
    }

    /// An exit whose country the directory did not carry still has to produce
    /// a decodable mismatch: failing to decode would swallow the warning.
    func testAMismatchWithoutACountryStillDecodes() throws {
        let json = """
            {"exit_id":"00","observed":"bb","pinned":"aa","country":""}
            """
        let mismatch = try XCTUnwrap(WarrenQuinnAdapter.decodePinMismatch(json))
        XCTAssertEqual(mismatch.country, "")
    }

    func testAnythingThatIsNotAMismatchDecodesToNothing() {
        for json in ["", "null", "{}", "not json", #"{"exit_id":"00"}"#] {
            XCTAssertNil(
                WarrenQuinnAdapter.decodePinMismatch(json), "\(json.debugDescription) decoded")
        }
    }

    // MARK: - Address rendering

    /// The address the connection panel shows the user comes through here.
    func testAnAssignedAddressRendersDotted() {
        XCTAssertEqual(dottedIPv4((0, 0, 0, 0)), "0.0.0.0")
        XCTAssertEqual(dottedIPv4((255, 255, 255, 255)), "255.255.255.255")
        XCTAssertEqual(dottedIPv4((10, 64, 0, 7)), "10.64.0.7")
    }

    // MARK: - Fixed-width marshalling

    func testThirtyTwoBytesMarshalIntoTheTupleInOrder() {
        let bytes = (0..<32).map { UInt8($0) }
        let tuple = tupleFrom32(bytes)
        XCTAssertEqual(tuple.0, 0)
        XCTAssertEqual(tuple.1, 1)
        XCTAssertEqual(tuple.30, 30)
        XCTAssertEqual(tuple.31, 31)
    }

    /// A short array must not read past its end: the tuple is 32 bytes wide
    /// whatever it is given, and the tail is zero rather than whatever was
    /// next in memory.
    func testAShortArrayMarshalsWithAZeroTailRatherThanReadingPastIt() {
        let tuple = tupleFrom32([1, 2, 3])
        XCTAssertEqual(tuple.0, 1)
        XCTAssertEqual(tuple.1, 2)
        XCTAssertEqual(tuple.2, 3)
        XCTAssertEqual(tuple.3, 0)
        XCTAssertEqual(tuple.31, 0)
    }
}

/// The signed exit list is read when the engine's schedule asks, and the
/// session is selected again when the list changes what it may dial.
final class WarrenExitListReaderTests: XCTestCase {
    /// Records what one tick of the reader did.
    private final class Probe: @unchecked Sendable {
        private let lock = NSLock()
        private var offeredBodies: [String] = []
        private var failures = 0
        private var restarts = 0

        var offered: [String] { lock.withLock { offeredBodies } }
        var failedReads: Int { lock.withLock { failures } }
        var selections: Int { lock.withLock { restarts } }

        func reader(
            due: Bool,
            body: String?,
            verdict: WarrenExitListVerdict,
            isCurrent: @escaping @Sendable () -> Bool = { true }
        ) -> WarrenExitListReader {
            WarrenExitListReader(
                due: { due },
                fetch: { body },
                offer: { body in
                    self.lock.withLock { self.offeredBodies.append(body) }
                    return verdict
                },
                failed: {
                    self.lock.withLock { self.failures += 1 }
                    return verdict
                },
                selectAgain: { self.lock.withLock { self.restarts += 1 } },
                isCurrent: isCurrent
            )
        }
    }

    /// The engine's return codes: only its select-again restarts the session,
    /// and a failure code (a bad handle, a panic caught at the boundary)
    /// keeps it, since a read that went wrong is no reason to drop a tunnel.
    func test_verdict_restartsOnlyOnTheEnginesSelectAgain() {
        XCTAssertEqual(WarrenExitListVerdict(code: EXIT_LIST_SELECT_AGAIN), .selectAgain)
        XCTAssertEqual(WarrenExitListVerdict(code: EXIT_LIST_KEEP), .keep)
        XCTAssertEqual(WarrenExitListVerdict(code: -1), .keep)
        XCTAssertEqual(WarrenExitListVerdict(code: -2), .keep)
    }

    func test_tick_readsNothingWhileNoReadIsDue() async {
        let probe = Probe()

        await probe.reader(due: false, body: "list", verdict: .selectAgain).tick()

        XCTAssertEqual(probe.offered, [])
        XCTAssertEqual(probe.failedReads, 0)
        XCTAssertEqual(probe.selections, 0)
    }

    func test_tick_handsTheListReadToTheEngineAndSelectsAgainWhenItSaysSo() async {
        let probe = Probe()

        await probe.reader(due: true, body: "list", verdict: .selectAgain).tick()

        XCTAssertEqual(probe.offered, ["list"])
        XCTAssertEqual(probe.selections, 1)
    }

    func test_tick_keepsTheSessionWhenTheListLeavesItsCircuitAlone() async {
        let probe = Probe()

        await probe.reader(due: true, body: "list", verdict: .keep).tick()

        XCTAssertEqual(probe.offered, ["list"])
        XCTAssertEqual(probe.selections, 0)
    }

    /// The user stopped the tunnel while the read was on the network: its
    /// answer belongs to no session, and restarting one would start a tunnel
    /// the user just stopped.
    func test_aReadThatReturnsAfterTheSessionStoppedReachesNothing() async {
        let probe = Probe()

        await probe.reader(
            due: true, body: "list", verdict: .selectAgain, isCurrent: { false }
        ).tick()

        XCTAssertEqual(probe.offered, [])
        XCTAssertEqual(probe.failedReads, 0)
        XCTAssertEqual(probe.selections, 0)
    }

    /// A slot hands each session its own reader: one begun before a stop is
    /// no longer current after it, nor after the next start.
    func test_aReaderIsCurrentOnlyUntilItsSessionStops() {
        let slot = WarrenExitListReadSlot()
        let probe = Probe()
        var first: (@Sendable () -> Bool)?
        slot.begin { isCurrent in
            first = isCurrent
            return probe.reader(due: true, body: nil, verdict: .keep, isCurrent: isCurrent)
        }
        XCTAssertEqual(first?(), true)

        slot.end()
        slot.begin { probe.reader(due: true, body: nil, verdict: .keep, isCurrent: $0) }

        XCTAssertEqual(first?(), false)
        XCTAssertNotNil(slot.current())
    }

    func test_tick_reportsAFailedReadToTheEngine() async {
        let probe = Probe()

        await probe.reader(due: true, body: nil, verdict: .keep).tick()

        XCTAssertEqual(probe.offered, [])
        XCTAssertEqual(probe.failedReads, 1)
    }
}

/// A stop racing the calls that use the tunnel handle never frees it under
/// one of them, and a call that fires an event can run the event callback
/// that takes the handle itself.
final class TunnelHandleCellTests: XCTestCase {
    /// Stands in for the Rust handle: freeing it marks it, and a call that
    /// sees the mark has read freed memory.
    private final class FakeHandle: @unchecked Sendable {
        private let lock = NSLock()
        private var freedFlag = false
        var freed: Bool { lock.withLock { freedFlag } }
        func free() { lock.withLock { freedFlag = true } }
    }

    /// A call into Rust that takes a while: it must see a live handle from
    /// its first instruction to its last.
    private static func use(_ handle: FakeHandle?) -> Bool {
        guard let handle else { return true }
        let aliveAtEntry = !handle.freed
        usleep(200)
        return aliveAtEntry && !handle.freed
    }

    /// Set from any thread when a call saw its handle freed.
    private final class Witness: @unchecked Sendable {
        private let lock = NSLock()
        private var seen = false
        var sawFreed: Bool { lock.withLock { seen } }
        func record() { lock.withLock { seen = true } }
    }

    func testAStopNeverFreesTheHandleUnderACall() {
        let witness = Witness()
        for _ in 0..<20 {
            let cell = TunnelHandleCell<FakeHandle>()
            cell.set(FakeHandle())
            DispatchQueue.concurrentPerform(iterations: 6) { worker in
                if worker == 0 {
                    usleep(1_000)
                    cell.take { $0.free() }
                    return
                }
                for round in 0..<40 {
                    let alive =
                        round.isMultiple(of: 2)
                        ? cell.withHandle(Self.use) : cell.withHandleApart(Self.use)
                    if !alive { witness.record() }
                }
            }
        }

        XCTAssertFalse(witness.sawFreed, "a call ran on a freed handle")
    }

    /// `reconnect` fires the event callback synchronously, and on a disconnect
    /// the callback asks for the pin mismatch, which takes the handle again.
    func testAnEventFiredDuringACallMayTakeTheHandleAgain() {
        let cell = TunnelHandleCell<FakeHandle>()
        cell.set(FakeHandle())
        let done = expectation(description: "the nested call returns")

        DispatchQueue.global().async {
            cell.withHandleApart { _ in
                cell.withHandle { _ in }
            }
            done.fulfill()
        }

        wait(for: [done], timeout: 5)
    }
}

/// What the provider's stop says, and what the outside session refuses.
final class WarrenTunnelStopAndOutsideSessionTests: XCTestCase {
    /// Only a stop the user asked for ends the way back to a pin left for
    /// maintenance (another VPN turned on and the provider disabled count): a
    /// system stop with an on-demand restart to come keeps the hold.
    func testOnlyAStopTheUserAskedForEndsTheWayBackToThePin() {
        for reason: NEProviderStopReason in [
            .userInitiated, .configurationDisabled, .configurationRemoved, .superceded,
            .providerDisabled,
        ] {
            XCTAssertTrue(WarrenQuinnAdapter.stopEndsTheWayBack(reason), "\(reason.rawValue)")
        }
        for reason: NEProviderStopReason in [
            .none, .providerFailed, .noNetworkAvailable, .unrecoverableNetworkChange,
            .idleTimeout, .connectionFailed, .sleep, .appUpdate,
        ] {
            XCTAssertFalse(WarrenQuinnAdapter.stopEndsTheWayBack(reason), "\(reason.rawValue)")
        }
    }

    /// The outside session only reads: anything else is refused unsent.
    func testTheOutsideSessionRefusesAnythingButAGet() async {
        var request = URLRequest(url: URL(string: "https://api.example.test/v1/thing")!)
        request.httpMethod = "POST"

        do {
            _ = try await WarrenOutsideTunnelSession().data(for: request)
            XCTFail("a POST went out")
        } catch {}
    }

    /// Every call of the adapter into Rust with the tunnel handle goes
    /// through the cell, which is what keeps a stop from freeing the handle
    /// under it. Read from the adapter's source, so a method added later that
    /// reaches Rust with a copied handle fails here.
    func testEveryAdapterCallWithTheHandleGoesThroughTheCell() throws {
        let source = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("WarrenRustRuntime/WarrenQuinnAdapter.swift")
        let lines = try String(contentsOf: source, encoding: .utf8)
            .components(separatedBy: "\n")

        var outsideTheCell: [Int] = []
        var calls = 0
        for (index, line) in lines.enumerated() where line.contains("rawTunnelHandle") {
            let code = line.trimmingCharacters(in: .whitespaces)
            if code.hasPrefix("///") || code.hasPrefix("private func rawTunnelHandle") { continue }
            calls += 1
            if !Self.insideCellClosure(lines, at: index) { outsideTheCell.append(index + 1) }
        }

        XCTAssertGreaterThan(calls, 5, "the scan found the adapter's calls")
        XCTAssertEqual(outsideTheCell, [], "lines reaching Rust with a handle taken out of the cell")
    }

    /// Whether the closure opened at the last `handle.withHandle...` or
    /// `handle.take` within the eight lines up to `index` is still open where
    /// line `index` reaches the raw handle. A handle carried out of the cell
    /// (`let h = handle.withHandle { $0 }`) closes the closure first.
    private static func insideCellClosure(_ lines: [String], at index: Int) -> Bool {
        for start in stride(from: index, through: max(0, index - 8), by: -1) {
            let line = lines[start]
            let entries = ["handle.withHandle", "handle.take"].compactMap {
                line.range(of: $0, options: .backwards)
            }
            guard let entry = entries.max(by: { $0.lowerBound < $1.lowerBound }) else { continue }
            var text = String(line[entry.lowerBound...])
            if start < index {
                text += "\n" + lines[(start + 1)...index].joined(separator: "\n")
            }
            guard let call = text.range(of: "rawTunnelHandle", options: .backwards) else { continue }
            var depth = 0
            var opened = false
            for character in text[..<call.lowerBound] {
                if character == "{" {
                    depth += 1
                    opened = true
                } else if character == "}" {
                    depth -= 1
                    if opened, depth == 0 { return false }
                }
            }
            return opened && depth > 0
        }
        return false
    }
}

/// A TCP listener on loopback that takes connections and never answers: a
/// request to it stays on the network until its timeout.
private final class SilentListener {
    let port: UInt16
    private let socketFD: Int32

    init() throws {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        address.sin_port = 0
        let size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, size) }
        }
        guard fd >= 0, bound == 0, listen(fd, 8) == 0 else {
            if fd >= 0 { close(fd) }
            throw POSIXError(.EADDRNOTAVAIL)
        }
        var length = size
        _ = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                getsockname(fd, $0, &length)
            }
        }
        socketFD = fd
        port = UInt16(bigEndian: address.sin_port)
    }

    deinit { close(socketFD) }
}

/// The slot runs one read per session, cancels it on the network when the
/// session ends, and tells the engine the session ended.
final class WarrenExitListReadSlotTests: XCTestCase {
    private final class Seen: @unchecked Sendable {
        private let lock = NSLock()
        private var offers = 0
        private var fetches = 0
        private var fetchEnded = false
        private var returns = 0
        private var ends = 0
        private var releases: [CheckedContinuation<Void, Never>] = []
        var offered: Int { lock.withLock { offers } }
        var fetched: Int { lock.withLock { fetches } }
        var fetchReturned: Bool { lock.withLock { fetchEnded } }
        var sessionsEnded: Int { lock.withLock { ends } }
        var heldReturned: Int { lock.withLock { returns } }
        func offer() { lock.withLock { offers += 1 } }
        func fetch() { lock.withLock { fetches += 1 } }
        func endFetch() { lock.withLock { fetchEnded = true } }
        func endSession() { lock.withLock { ends += 1 } }
        /// A fetch that ignores cancellation and returns once released.
        func held() async {
            await withCheckedContinuation { continuation in
                lock.withLock { releases.append(continuation) }
            }
            lock.withLock { returns += 1 }
        }
        var heldCount: Int { lock.withLock { releases.count } }
        /// Releases the fetch held first.
        func releaseFirst() {
            let first: CheckedContinuation<Void, Never>? = lock.withLock {
                releases.isEmpty ? nil : releases.removeFirst()
            }
            first?.resume()
        }
        func releaseAll() {
            let waiting = lock.withLock {
                let waiting = releases
                releases = []
                return waiting
            }
            waiting.forEach { $0.resume() }
        }
    }

    /// The production fetch, the outside session's GET, on a request that
    /// stays on the network: the end of the session ends it at once rather
    /// than at its 15 s timeout.
    func testAReadStillOnTheNetworkWhenTheSessionEndsIsCancelled() async throws {
        let listener = try SilentListener()
        let url = try XCTUnwrap(URL(string: "https://127.0.0.1:\(listener.port)/v2/exits"))
        let seen = Seen()
        let slot = WarrenExitListReadSlot(sessionEnded: { seen.endSession() })
        slot.begin { isCurrent in
            WarrenExitListReader(
                due: { true },
                fetch: {
                    let answer = try? await WarrenOutsideTunnelSession().data(for: URLRequest(url: url))
                    seen.endFetch()
                    return answer.map { String(decoding: $0.0, as: UTF8.self) }
                },
                offer: { _ in
                    seen.offer()
                    return .keep
                },
                failed: { .keep },
                selectAgain: {},
                isCurrent: isCurrent
            )
        }
        slot.readIfDue()
        try await Task.sleep(nanoseconds: 500_000_000)
        XCTAssertFalse(seen.fetchReturned, "the request was not held on the network")

        slot.end()
        let deadline = Date().addingTimeInterval(2)
        while !seen.fetchReturned, Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }

        XCTAssertTrue(seen.fetchReturned, "the request was not cancelled")
        XCTAssertEqual(seen.offered, 0)
        XCTAssertEqual(seen.sessionsEnded, 1)
    }

    /// A read of an ended session that finishes after the next session's read
    /// started leaves that read tracked: the next tick starts no second one.
    func testALateReadOfAnEndedSessionLeavesTheNextSessionsReadTracked() async throws {
        let seen = Seen()
        let slot = WarrenExitListReadSlot()
        let reader: (@escaping @Sendable () -> Bool) -> WarrenExitListReader = { isCurrent in
            WarrenExitListReader(
                due: { true },
                fetch: {
                    seen.fetch()
                    await seen.held()
                    return nil
                },
                offer: { _ in .keep },
                failed: { .keep },
                selectAgain: {},
                isCurrent: isCurrent
            )
        }
        slot.begin(reader)
        slot.readIfDue()
        try await until { seen.heldCount == 1 }
        slot.end()
        slot.begin(reader)
        slot.readIfDue()
        try await until { seen.heldCount == 2 }

        // The old session's read finishes while the new one's is still out.
        seen.releaseFirst()
        try await until { seen.heldReturned == 1 }
        try await Task.sleep(nanoseconds: 200_000_000)
        slot.readIfDue()
        try await Task.sleep(nanoseconds: 300_000_000)

        XCTAssertEqual(seen.fetched, 2, "a second read ran beside the tracked one")
        seen.releaseAll()
    }

    /// Waits up to 2 s for `condition`.
    private func until(_ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(2)
        while !condition() {
            guard Date() < deadline else { return XCTFail("timed out") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }
}

/// The extension's requests that leave outside the tunnel, read from its
/// sources: each goes through the outside session, and the provider freezes
/// the addresses before it applies any tunnel settings.
final class WarrenExtensionOutsideRequestsTests: XCTestCase {
    private var iosDirectory: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
    }

    private func swiftSources(under relative: String) throws -> [(String, String)] {
        let root = iosDirectory.appendingPathComponent(relative)
        let walker = try XCTUnwrap(FileManager.default.enumerator(atPath: root.path))
        var sources: [(String, String)] = []
        for case let path as String in walker where path.hasSuffix(".swift") {
            let text = try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
            sources.append(("\(relative)/\(path)", text))
        }
        return sources
    }

    /// No source of the extension opens its own URLSession, nor calls the
    /// forum's client (the one Rust client not on the frozen addresses, which
    /// only the app uses).
    func testNoSourceOfTheExtensionSendsARequestOfItsOwn() throws {
        let sources =
            try swiftSources(under: "PacketTunnel") + swiftSources(under: "PacketTunnelCore")
        XCTAssertGreaterThan(sources.count, 10, "the scan found the extension's sources")

        var found: [String] = []
        for (name, text) in sources {
            for needle in ["URLSession.shared", "URLSession(", "NWConnection(", "warren_forum_", "WarrenForum"]
            where text.contains(needle) {
                found.append("\(name): \(needle)")
            }
        }

        XCTAssertEqual(found, [])
    }

    /// The provider's start pins the outside addresses before the first
    /// tunnel settings: its own body applies none, and the one call that
    /// does comes after the pin.
    func testTheProviderFreezesTheOutsideAddressesBeforeItAppliesAnySettings() throws {
        let text = try String(
            contentsOf: iosDirectory.appendingPathComponent(
                "PacketTunnel/PacketTunnelProvider/PacketTunnelProvider.swift"),
            encoding: .utf8)
        let start = try XCTUnwrap(text.range(of: "override func startTunnel("))
        let apply = try XCTUnwrap(text.range(of: "private func applyInitialSettingsAndStart("))
        let startBody = text[start.upperBound..<apply.lowerBound]

        let pin = try XCTUnwrap(startBody.range(of: "WarrenOutsideTunnelSession.pinBeforeTunnel("))
        let call = try XCTUnwrap(startBody.range(of: "self.applyInitialSettingsAndStart("))
        XCTAssertLessThan(pin.lowerBound, call.lowerBound)
        XCTAssertFalse(startBody.contains("setTunnelNetworkSettings("))
        XCTAssertEqual(
            text.components(separatedBy: "applyInitialSettingsAndStart(").count, 3,
            "one declaration and one call")
    }
}

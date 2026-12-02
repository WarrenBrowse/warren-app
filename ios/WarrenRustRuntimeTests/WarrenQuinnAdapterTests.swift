//
//  WarrenQuinnAdapterTests.swift
//  WarrenRustRuntimeTests
//
//  Copyright © 2026 Warren Browse. All rights reserved.
//

import Foundation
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
                        ? cell.withHandle(Self.use) : cell.withHandleFiringEvents(Self.use)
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
            cell.withHandleFiringEvents { _ in
                cell.withHandle { _ in }
            }
            done.fulfill()
        }

        wait(for: [done], timeout: 5)
    }
}

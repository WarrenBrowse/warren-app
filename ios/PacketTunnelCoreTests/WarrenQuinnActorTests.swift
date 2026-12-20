//
//  WarrenQuinnActorTests.swift
//  PacketTunnelCoreTests
//
//  Created by Warren on 2026-05-22.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Lifecycle tests : verify `applyEvent`
//  drives the observedState snapshot + observedStates AsyncStream,
//  that `waitUntilDisconnected` blocks until a `.disconnected` event
//  fires, and that NAT-PMP events leave the tunnel state unchanged.
//

import Network
import XCTest

@testable import PacketTunnelCore
@testable import WarrenMockData
@testable import WarrenREST
@testable import WarrenRustRuntime
@testable import WarrenSettings

/// No-op stand-in for the FFI-backed `WarrenQuinnAdapter` so the actor's
/// lifecycle can be unit-tested without standing up the Rust tunnel.
private final class MockWarrenQuinnAdapter: WarrenQuinnAdapting {
    private(set) var startCount = 0
    private(set) var stopCount = 0
    private(set) var reconnectCount = 0
    private(set) var lastStartConfig: WarrenTunnelConfig?
    var isPostQuantumSealed = false
    var isOverCarrier = false
    func start(config: WarrenTunnelConfig) throws {
        startCount += 1
        lastStartConfig = config
    }
    func stop() { stopCount += 1 }
    func reconnect() { reconnectCount += 1 }
    func pause() {}
    func resume() {}
}

/// Empty in-memory settings store so `SettingsManager.readSettings()` (called
/// inside `WarrenQuinnActor.start()`) returns a not-found error the actor
/// swallows into defaults, instead of hitting the real App Group store whose
/// container URL is nil under XCTest (a force-unwrap crash).
private final class InMemoryTestSettingsStore: SettingsStore, @unchecked Sendable {
    private var storage: [SettingsKey: Data] = [:]
    enum StoreError: Error { case notFound }
    func read(key: SettingsKey) throws -> Data {
        guard let data = storage[key] else { throw StoreError.notFound }
        return data
    }
    func write(_ data: Data, for key: SettingsKey) throws { storage[key] = data }
    func delete(key: SettingsKey) throws { storage[key] = nil }
}

final class WarrenQuinnActorTests: XCTestCase {
    override func setUp() {
        super.setUp()
        // Route SettingsManager at the in-memory store so start()'s settings
        // reads don't touch the App Group container (nil under XCTest).
        SettingsManager.unitTestStore = InMemoryTestSettingsStore()
    }

    override func tearDown() {
        SettingsManager.unitTestStore = nil
        super.tearDown()
    }

    // MARK: - applyEvent updates currentState

    func test_applyEvent_connected_surfacesConnectedWithSelectedRelay() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        let state = await actor.observedState
        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        // The connection state carries the relay we started with, so the UI
        // can render the real exit (not a blank "Connected").
        XCTAssertEqual(
            conn.selectedRelays.exit.hostname,
            RelaySelectorStub.selectedRelays.exit.hostname
        )
    }

    /// The chip used to be drawn from the setting, which only says whether a
    /// classical seal is refused; the session reports the seal it runs.
    func test_applyEvent_connected_reportsTheSealTheSessionRuns() async {
        let adapter = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: adapter)

        actor.applyEvent(.connected)
        let classical = await actor.observedState
        adapter.isPostQuantumSealed = true
        actor.applyEvent(.connected)
        let postQuantum = await actor.observedState

        XCTAssertEqual(classical.connectionState?.isPostQuantum, false)
        XCTAssertEqual(postQuantum.connectionState?.isPostQuantum, true)
    }

    /// An overlap move to an exit that seals differently publishes no engine
    /// event, so the app's poll is where the change has to show.
    func test_observedState_followsASealChangeUnderALiveSession() async {
        let adapter = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: adapter)
        actor.applyEvent(.connected)

        adapter.isPostQuantumSealed = true
        let state = await actor.observedState

        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        XCTAssertTrue(conn.isPostQuantum)
    }

    /// A network that drops UDP leaves the session up on the TLS-over-TCP
    /// carrier; the connection details named UDP while every byte went over
    /// TCP.
    func test_applyEvent_connected_namesTheTransportTheSessionRides() async {
        let adapter = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: adapter)

        actor.applyEvent(.connected)
        let udp = await actor.observedState
        adapter.isOverCarrier = true
        actor.applyEvent(.connected)
        let carrier = await actor.observedState

        XCTAssertEqual(udp.connectionState?.transportLayer, .udp)
        XCTAssertEqual(carrier.connectionState?.transportLayer, .tcp)
    }

    /// A redial that lands the session on the carrier, or back on UDP,
    /// publishes no engine event of its own: the app's poll is where it shows.
    func test_observedState_followsATransportChangeUnderALiveSession() async {
        let adapter = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: adapter)
        actor.applyEvent(.connected)

        adapter.isOverCarrier = true
        let state = await actor.observedState

        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        XCTAssertEqual(conn.transportLayer, .tcp)
    }

    func test_applyEvent_failover_surfacesReconnecting() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.failover(toExit: "Sweden"))
        let state = await actor.observedState
        guard case .reconnecting = state else {
            return XCTFail("Expected .reconnecting, got \(state)")
        }
    }

    func test_applyEvent_reconnecting_surfacesReconnecting() async {
        let actor = makeStartedActor()
        actor.applyEvent(.reconnecting)
        let state = await actor.observedState
        guard case .reconnecting = state else {
            return XCTFail("Expected .reconnecting, got \(state)")
        }
    }

    /// A policy refusal used to arrive as `.disconnected`, so the session
    /// ended with no reason at all: the out-of-time screen never opened and the
    /// expiry banner never rose, while the desktop daemon names the lapsed
    /// subscription and Android offers to renew. `.accountExpired` is the
    /// reason the app already routes, so nothing downstream needed changing.
    func test_applyEvent_unauthorized_surfacesTheExpiredAccountBlockedState() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.unauthorized)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .accountExpired)
    }

    /// The exit refused every session token as held by the wallet's other
    /// devices, or another wallet-signed session past the cap: the device
    /// limit, which the out-of-time screen would misname.
    func test_applyEvent_deviceLimit_surfacesTooManyDevices() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.deviceLimit)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .tooManyDevices)
    }

    /// The registry revoked this device from another device of the account:
    /// the revoked state, which takes the app to its revoked screen.
    func test_applyEvent_deviceRevoked_surfacesDeviceRevoked() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.deviceRevoked)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .deviceRevoked)
    }

    /// The API refused this device as revoked without the account wallet's
    /// signature: its own reason, never the revoked view that leads to
    /// forgetting the wallet.
    func test_applyEvent_deviceRevocationUnconfirmed_keepsTheRevokedViewAway() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.deviceRevocationUnconfirmed)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .deviceRevocationUnconfirmed)
        XCTAssertFalse(blocked.reason.recoverableError(), "a redial meets the same refusal")
    }

    /// Two different exits refused this device's time: its own reason, on
    /// which the app asks for automatic date and time.
    func test_applyEvent_clockSkew_surfacesClockSkew() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.clockSkew)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .clockSkew)
        XCTAssertFalse(blocked.reason.recoverableError(), "a redial meets the same refusal")
    }

    /// An exit below the seal floor that no other exit could replace: its own
    /// reason, which says the exit must be updated, and no automatic restart,
    /// since a redial meets the same refusal.
    func test_applyEvent_exitBelowFloor_surfacesExitBelowFloor() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.exitBelowFloor)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .exitBelowFloor)
        XCTAssertFalse(blocked.reason.recoverableError(), "a redial meets the same refusal")
        XCTAssertFalse(blocked.reason.shouldRestartAutomatically)
    }

    /// No token the exit admits, for another reason than the device limit:
    /// its own reason, on which the screens offer the account's devices.
    func test_applyEvent_noSessionToken_surfacesNoSessionToken() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.noSessionToken)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .noSessionToken)
    }

    /// An exit too old to say why refuses a token another device holds as it
    /// refuses an invalid one. When the stored subscription is active, every
    /// token refused without a reason is the device limit, never an expiry.
    func test_applyEvent_tokensRefused_withAnActiveSubscription_surfacesTooManyDevices() async {
        let actor = makeStartedActor(subscriptionIsActive: { true })
        actor.applyEvent(.connected)
        actor.applyEvent(.tokensRefused)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .tooManyDevices)
    }

    /// Without an active subscription it is what it always was: an expiry.
    func test_applyEvent_tokensRefused_withoutAnActiveSubscription_surfacesTheExpiredAccount() async {
        let actor = makeStartedActor(subscriptionIsActive: { false })
        actor.applyEvent(.connected)
        actor.applyEvent(.tokensRefused)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .accountExpired)
    }

    /// A refusal of the wallet-signed login is the exit's word on the
    /// account, whatever the stored expiry says.
    func test_applyEvent_unauthorized_withAnActiveSubscription_staysAnExpiry() async {
        let actor = makeStartedActor(subscriptionIsActive: { true })
        actor.applyEvent(.connected)
        actor.applyEvent(.unauthorized)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .accountExpired)
    }

    func test_hasActiveSubscription_onlyForAFetchedExpiryStillAhead() {
        let now = Date()
        func loggedIn(expiry: Date) -> DeviceState {
            guard case let .loggedIn(account, device) = DeviceState.walletBacked(
                ss58Address: "wb-test",
                publicKeyHex: String(repeating: "ab", count: 32)
            ) else {
                preconditionFailure("walletBacked is a logged-in state")
            }
            var stored = account
            stored.expiry = expiry
            return .loggedIn(stored, device)
        }

        XCTAssertTrue(
            WarrenQuinnActor.hasActiveSubscription(in: loggedIn(expiry: now.addingTimeInterval(3600)), at: now)
        )
        XCTAssertFalse(
            WarrenQuinnActor.hasActiveSubscription(in: loggedIn(expiry: now.addingTimeInterval(-1)), at: now),
            "an expiry in the past is an expired subscription"
        )
        XCTAssertFalse(
            WarrenQuinnActor.hasActiveSubscription(in: loggedIn(expiry: .distantFuture), at: now),
            "the wallet-backed placeholder says nothing about the subscription"
        )
        XCTAssertFalse(WarrenQuinnActor.hasActiveSubscription(in: .loggedOut, at: now))
        XCTAssertFalse(WarrenQuinnActor.hasActiveSubscription(in: nil, at: now))
    }

    /// The ordinary teardown must NOT be dressed up as an expiry.
    func test_applyEvent_disconnected_staysAPlainDisconnect() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.disconnected)
        let state = await actor.observedState
        guard case .disconnected = state else {
            return XCTFail("Expected .disconnected, got \(state)")
        }
    }

    // MARK: - reconnect(to:) relay change

    func test_reconnect_toPreSelected_restartsTheAdapterForTheNewExit() async {
        let mock = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: mock)
        XCTAssertEqual(mock.startCount, 1, "start() brings up the first session")

        actor.reconnect(to: .preSelected(RelaySelectorStub.selectedRelays), reconnectReason: .userInitiated)

        XCTAssertEqual(mock.stopCount, 1, "a relay change tears down the old session")
        XCTAssertEqual(mock.startCount, 2, "a relay change brings up a new session")
        XCTAssertEqual(mock.reconnectCount, 0, "a relay change is a restart, not a same-exit re-handshake")
    }

    func test_start_doesNotUseTheLegacyMultiHopRelayField() async {
        // Multi-hop rides the signed directory path (multihopDirectoryJSON +
        // MultiHopClient), not the legacy `multiHopRelay` (WarrenRelayConfig
        // built from a Mullvad-style entry relay), which the FFI no longer
        // consumes. Guard that the actor leaves it nil. With no directory
        // fetched (tests do not set multihopDirectoryJSON), the config is the
        // single-hop dev fallback.
        let mock = MockWarrenQuinnAdapter()
        _ = makeStartedActor(adapter: mock)
        XCTAssertEqual(mock.startCount, 1)
        XCTAssertNil(
            mock.lastStartConfig?.multiHopRelay,
            "the legacy multiHopRelay field must stay unused (multi-hop rides the directory)"
        )
        XCTAssertNil(
            mock.lastStartConfig?.multihopDirectoryJSON,
            "tests do not fetch a directory, so the config is the single-hop fallback"
        )
    }

    func test_start_withUnreadableSettings_stillRequiresThePostQuantumSeal() async {
        // setUp leaves the store empty, so the actor's settings read fails.
        let mock = MockWarrenQuinnAdapter()
        _ = makeStartedActor(adapter: mock)
        XCTAssertEqual(
            mock.lastStartConfig?.requirePostQuantum,
            true,
            "an unreadable settings store must not lower the session to the classical seal"
        )
    }

    func test_reconnect_toCurrent_reHandshakesSameExitWithoutRestart() async {
        let mock = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: mock)

        actor.reconnect(to: .current, reconnectReason: .userInitiated)

        XCTAssertEqual(mock.reconnectCount, 1, ".current re-handshakes via adapter.reconnect()")
        XCTAssertEqual(mock.stopCount, 0, ".current must not tear the session down")
        XCTAssertEqual(mock.startCount, 1, ".current must not start a second session")
    }

    // MARK: - endSessionOutOfTime

    /// The session tokens a tunnel holds outlast the account's time, so the
    /// exit keeps admitting it: the engine has to stop on the extension's
    /// word, and the app is told why as it is for an exit's refusal.
    func test_endSessionOutOfTime_stopsTheEngineAndNamesTheExpiredAccount() async {
        let mock = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: mock)
        actor.applyEvent(.connected)

        actor.endSessionOutOfTime()

        XCTAssertEqual(mock.stopCount, 1, "no packet may leave through the exit once the time is out")
        let state = await actor.observedState
        XCTAssertEqual(state, .error(ObservedBlockedState(reason: .accountExpired)))
    }

    /// Stopping the engine makes it report a plain disconnect, which would
    /// take the out-of-time screen away and leave a dead tunnel unexplained.
    func test_endSessionOutOfTime_keepsTheExpiredAccountThroughTheEnginesDisconnect() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.endSessionOutOfTime()

        actor.applyEvent(.disconnected)

        let state = await actor.observedState
        XCTAssertEqual(state, .error(ObservedBlockedState(reason: .accountExpired)))
    }

    /// Once the account has time again the app reconnects on the same relays,
    /// which re-handshakes a live session and does nothing to a stopped one.
    func test_reconnect_toCurrent_afterTheSessionEndedOutOfTime_startsTheEngineAgain() async {
        let mock = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: mock)
        actor.endSessionOutOfTime()

        actor.reconnect(to: .current, reconnectReason: .userInitiated)

        XCTAssertEqual(mock.startCount, 2, "the stopped session has to be started again")
        actor.applyEvent(.disconnected)
        await assertObservedState(actor, equals: .disconnected)
    }

    /// `stopTunnel` waits for the disconnect, so a stop must not be held in
    /// the out-of-time state.
    func test_stop_afterTheSessionEndedOutOfTime_disconnects() async {
        let actor = makeStartedActor()
        actor.endSessionOutOfTime()

        actor.stop()

        await assertObservedState(actor, equals: .disconnected)
    }

    func test_applyEvent_connected_withoutStart_staysInitial() async {
        // No start() means no captured connection context, so a stray
        // `.connected` event must not fabricate a relay.
        let actor = WarrenQuinnActor()
        actor.applyEvent(.connected)
        let state = await actor.observedState
        guard case .initial = state else {
            return XCTFail("Expected .initial without a start context, got \(state)")
        }
    }

    func test_applyEvent_disconnected_updatesObservedStateToDisconnected() async {
        let actor = WarrenQuinnActor()
        actor.applyEvent(.connected)
        actor.applyEvent(.disconnected)
        await assertObservedState(actor, equals: .disconnected)
    }

    // MARK: - setErrorState surfaces a blocked state

    func test_setErrorState_surfacesErrorObservedStateWithReason() async {
        let actor = WarrenQuinnActor()
        actor.setErrorState(reason: .deviceLoggedOut)
        let state = await actor.observedState
        guard case let .error(blocked) = state else {
            return XCTFail("Expected .error, got \(state)")
        }
        XCTAssertEqual(blocked.reason, .deviceLoggedOut)
    }

    func test_setErrorState_emitsErrorOnObservedStatesStream() async {
        let actor = WarrenQuinnActor()
        let stream = await actor.observedStates
        var iterator = stream.makeAsyncIterator()
        // Drain the initial snapshot (.disconnected) so the next value is
        // the transition we are asserting.
        _ = await iterator.next()
        actor.setErrorState(reason: .deviceRevoked)
        let next = await iterator.next()
        guard case let .error(blocked) = next else {
            return XCTFail("Expected .error emission, got \(String(describing: next))")
        }
        XCTAssertEqual(blocked.reason, .deviceRevoked)
    }

    // MARK: - NAT-PMP events are state-neutral

    func test_applyEvent_natPmpEvents_doNotChangeState() async {
        let actor = WarrenQuinnActor()
        // Use a real, currently-producible base state (.error) so the test
        // asserts NAT-PMP neutrality without depending on the pending
        // connected-state surfacing.
        actor.setErrorState(reason: .deviceRevoked)
        actor.applyEvent(.natPmpMapped(internalPort: 8080, externalPort: 51820, lifetime: 7200))
        actor.applyEvent(.natPmpRenewed(externalPort: 51820))
        actor.applyEvent(.natPmpFailed(reason: "test"))
        let state = await actor.observedState
        guard case let .error(blocked) = state, blocked.reason == .deviceRevoked else {
            return XCTFail("NAT-PMP events must be state-neutral, got \(state)")
        }
    }

    // MARK: - Network reachability truthfulness

    func test_updateNetworkReachability_unreachable_isStampedIntoConnectedState() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.updateNetworkReachability(networkPathStatus: .unsatisfied)
        let state = await actor.observedState
        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        XCTAssertFalse(
            conn.isNetworkReachable,
            "an unsatisfied path must surface as unreachable so the UI can show the offline treatment"
        )
    }

    func test_applyEvent_reconnecting_whileUnreachable_carriesUnreachable() async {
        let actor = makeStartedActor()
        actor.applyEvent(.connected)
        actor.updateNetworkReachability(networkPathStatus: .unsatisfied)
        actor.applyEvent(.reconnecting)
        let state = await actor.observedState
        guard case let .reconnecting(conn) = state else {
            return XCTFail("Expected .reconnecting, got \(state)")
        }
        XCTAssertFalse(
            conn.isNetworkReachable,
            "reconnecting-while-offline must not read as a plain reconnect"
        )
    }

    func test_updateNetworkReachability_backOnline_restampsReachableAndReconnects() async {
        let mock = MockWarrenQuinnAdapter()
        let actor = makeStartedActor(adapter: mock)
        actor.applyEvent(.connected)
        actor.updateNetworkReachability(networkPathStatus: .unsatisfied)
        actor.updateNetworkReachability(networkPathStatus: .satisfied)

        XCTAssertEqual(
            mock.reconnectCount, 1,
            "the offline -> online edge must trigger a fresh-socket redial"
        )
        let state = await actor.observedState
        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        XCTAssertTrue(conn.isNetworkReachable, "recovery must clear the unreachable stamp")
    }

    func test_warrenEffectiveStatus_gatesOnIPv4Support() {
        // Relays are dialed over IPv4: a satisfied-but-v4-less path cannot
        // carry the tunnel and must read as unsatisfied.
        XCTAssertEqual(NWPath.Status.satisfied.warrenEffectiveStatus(supportsIPv4: true), .satisfied)
        XCTAssertEqual(NWPath.Status.satisfied.warrenEffectiveStatus(supportsIPv4: false), .unsatisfied)
        XCTAssertEqual(NWPath.Status.unsatisfied.warrenEffectiveStatus(supportsIPv4: true), .unsatisfied)
        XCTAssertEqual(NWPath.Status.unsatisfied.warrenEffectiveStatus(supportsIPv4: false), .unsatisfied)
    }

    // MARK: - waitUntilDisconnected

    func test_waitUntilDisconnected_resolvesOnDisconnectedEvent() async {
        let actor = WarrenQuinnActor()
        actor.applyEvent(.connected)

        let waitExpectation = expectation(description: "waitUntilDisconnected resolves")
        Task {
            await actor.waitUntilDisconnected()
            waitExpectation.fulfill()
        }

        // Give the waiter a moment to install the continuation, then
        // fire the disconnected event.
        try? await Task.sleep(nanoseconds: 50_000_000)
        actor.applyEvent(.disconnected)

        await fulfillment(of: [waitExpectation], timeout: 2.0)
    }

    func test_waitUntilDisconnected_returnsImmediatelyIfAlreadyDisconnected() async {
        let actor = WarrenQuinnActor()
        // Default state is .disconnected ; should return immediately
        // without needing an event to fire.
        await actor.waitUntilDisconnected()
        // Reaching here means the function returned ; success.
        await assertObservedState(actor, equals: .disconnected)
    }

    // MARK: - observedStates stream

    func test_observedStates_emitsCurrentSnapshot_onFirstSubscription() async {
        let actor = WarrenQuinnActor()
        // Drive a real, currently-producible state (.error) so the snapshot
        // assertion does not depend on the pending connected-state surfacing.
        actor.setErrorState(reason: .deviceRevoked)
        let stream = await actor.observedStates
        var iterator = stream.makeAsyncIterator()
        let first = await iterator.next()
        guard case .error = first else {
            return XCTFail("Expected first emission to be .error, got \(String(describing: first))")
        }
    }

    // MARK: - bindWalletSigningSeed + start flow

    /// An actor wired with a no-op adapter + seed and started against the
    /// stub relays, so it has captured a connection context and `.connected`
    /// events surface a real `ObservedConnectionState`.
    private func makeStartedActor(
        adapter: WarrenQuinnAdapting = MockWarrenQuinnAdapter(),
        subscriptionIsActive: @escaping @Sendable () -> Bool = { false }
    ) -> WarrenQuinnActor {
        let actor = WarrenQuinnActor(subscriptionIsActive: subscriptionIsActive)
        actor.bindAdapter(adapter)
        actor.bindWalletSigningSeed(Data(repeating: 0xAB, count: 32))
        actor.start(options: StartOptions(
            launchSource: .app,
            selectedRelays: RelaySelectorStub.selectedRelays
        ))
        return actor
    }

    /// An on-demand rule or the Settings app starts the tunnel with no relays
    /// in the options. The engine must still start, on relays the extension
    /// selects itself; returning without it leaves the system tunnel up and
    /// every packet dropped.
    func test_start_onDemandWithoutRelays_selectsRelaysAndStartsTheEngine() async {
        let adapter = MockWarrenQuinnAdapter()
        let actor = WarrenQuinnActor(
            subscriptionIsActive: { false },
            selectRelays: { RelaySelectorStub.selectedRelays }
        )
        actor.bindAdapter(adapter)
        actor.bindWalletSigningSeed(Data(repeating: 0xAB, count: 32))

        actor.start(options: StartOptions(launchSource: .onDemand))

        XCTAssertEqual(adapter.startCount, 1)
        actor.applyEvent(.connected)
        let state = await actor.observedState
        guard case let .connected(conn) = state else {
            return XCTFail("Expected .connected, got \(state)")
        }
        XCTAssertEqual(conn.selectedRelays.exit.hostname, RelaySelectorStub.selectedRelays.exit.hostname)
    }

    /// The engine picks its circuit from the signed directory, so a relay
    /// list the extension cannot select from (a cold cache) is no reason to
    /// leave the tunnel without an engine.
    func test_start_withoutAnySelectableRelay_stillStartsTheEngine() {
        struct NoRelays: Error {}
        let adapter = MockWarrenQuinnAdapter()
        let actor = WarrenQuinnActor(
            subscriptionIsActive: { false },
            selectRelays: { throw NoRelays() }
        )
        actor.bindAdapter(adapter)
        actor.bindWalletSigningSeed(Data(repeating: 0xAB, count: 32))

        actor.start(options: StartOptions(launchSource: .system))

        XCTAssertEqual(adapter.startCount, 1)
        XCTAssertEqual(adapter.lastStartConfig?.exitPubkey.count, 32)
    }

    /// A newer directory restarts a session that began without relays too:
    /// keying the restart on app-selected relays left such a session on the
    /// old circuit until the next manual connect.
    func test_restartWithCurrentRelays_afterAStartWithoutRelays_restartsTheEngine() {
        let adapter = MockWarrenQuinnAdapter()
        let actor = WarrenQuinnActor(subscriptionIsActive: { false }, selectRelays: nil)
        actor.bindAdapter(adapter)
        actor.bindWalletSigningSeed(Data(repeating: 0xAB, count: 32))
        actor.start(options: StartOptions(launchSource: .onDemand))

        actor.multihopDirectoryJSON = "{}"
        actor.restartWithCurrentRelays()

        XCTAssertEqual(adapter.stopCount, 1)
        XCTAssertEqual(adapter.startCount, 2)
        XCTAssertEqual(adapter.lastStartConfig?.multihopDirectoryJSON, "{}")
    }

    func test_start_withoutSeedBound_doesNotCrash() async {
        let actor = WarrenQuinnActor()
        // No bindAdapter ; no bindWalletSigningSeed.
        // start(options:) should log + bail out cleanly.
        actor.start(options: StartOptions(launchSource: .app))
        await assertObservedState(actor, equals: .disconnected)
    }

    /// The bound seed is what the engine signs with, and stop wipes it: a
    /// start after stop has no seed until one is bound again.
    func test_boundSeedReachesTheEngine_andStopWipesIt() {
        let adapter = MockWarrenQuinnAdapter()
        let actor = WarrenQuinnActor()
        actor.bindAdapter(adapter)
        let seed = Data(repeating: 0xAB, count: 32)
        actor.bindWalletSigningSeed(seed)

        actor.start(options: StartOptions(launchSource: .app, selectedRelays: RelaySelectorStub.selectedRelays))
        XCTAssertEqual(adapter.lastStartConfig?.walletSigningKey, seed)

        actor.stop()
        actor.start(options: StartOptions(launchSource: .app, selectedRelays: RelaySelectorStub.selectedRelays))
        XCTAssertEqual(adapter.startCount, 1)

        actor.bindWalletSigningSeed(seed)
        actor.start(options: StartOptions(launchSource: .app, selectedRelays: RelaySelectorStub.selectedRelays))
        XCTAssertEqual(adapter.startCount, 2)
    }

    // MARK: - Helpers

    private func assertObservedState(
        _ actor: WarrenQuinnActor,
        equals expected: ObservedState,
        file: StaticString = #filePath,
        line: UInt = #line
    ) async {
        let state = await actor.observedState
        switch (state, expected) {
        case (.disconnected, .disconnected),
            (.connecting, .connecting),
            (.connected, .connected),
            (.reconnecting, .reconnecting):
            return
        default:
            XCTFail(
                "Expected ObservedState \(expected), got \(state)",
                file: file,
                line: line
            )
        }
    }
}

/// The directory a tunnel start cannot do without: a network that is not
/// ready yet at wake, or an API down for a few seconds, used to leave the
/// tunnel without an engine until the next half-hourly refresh.
final class MultihopDirectoryLoaderTests: XCTestCase {
    /// Answers each fetch from a script, `nil` meaning a failed fetch.
    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private var answers: [FetchedDirectory?]
        private var cachedValue: String?
        private var fetchCount = 0

        /// Each answer a legacy copy, still to verify.
        convenience init(_ answers: [String?], cached: String? = nil) {
            self.init(fetched: answers.map { $0.map(FetchedDirectory.legacy) }, cached: cached)
        }

        init(fetched answers: [FetchedDirectory?], cached: String? = nil) {
            self.answers = answers
            self.cachedValue = cached
        }

        var cached: String? { lock.withLock { cachedValue } }
        var fetches: Int { lock.withLock { fetchCount } }

        func next() -> FetchedDirectory? {
            lock.withLock {
                fetchCount += 1
                return answers.isEmpty ? nil : answers.removeFirst()
            }
        }

        func store(_ directory: String) {
            lock.withLock { cachedValue = directory }
        }

        func loader(
            retries: Int,
            verify: @escaping @Sendable (String) -> Bool = { _ in true }
        ) -> MultihopDirectoryLoader {
            MultihopDirectoryLoader(
                fetch: { self.next() },
                verify: verify,
                readCache: { self.cached },
                writeCache: { self.store($0) },
                retryDelays: Array(repeating: 1, count: retries),
                sleep: { _ in }
            )
        }
    }

    func test_load_retriesAFailedFetch() async {
        let script = Script([nil, "fresh"])

        let directory = await script.loader(retries: 3).load()

        XCTAssertEqual(directory, .legacy("fresh"))
        XCTAssertEqual(script.fetches, 2)
    }

    /// A `/v3` copy the Rust read took passed the dial's check inside that
    /// read, before its route was marked: a second check on a later clock
    /// could refuse a copy whose route is already marked.
    func test_load_usesAV3CopyTheReadTookWithNoSecondCheck() async {
        let script = Script(fetched: [.taken(body: "v3", generation: 9)], cached: "stale")

        let directory = await script.loader(retries: 0, verify: { _ in
            XCTFail("a /v3 copy the read took is checked a second time")
            return false
        }).load()

        XCTAssertEqual(directory, .taken(body: "v3", generation: 9))
        XCTAssertEqual(script.cached, "v3")
    }

    func test_load_keepsTheVerifiedDirectoryForNextTime() async {
        let script = Script(["fresh"])

        _ = await script.loader(retries: 0).load()

        XCTAssertEqual(script.cached, "fresh")
    }

    func test_load_fallsBackToTheCachedDirectoryWhenEveryFetchFails() async {
        let script = Script([nil, nil, nil], cached: "cached")

        let directory = await script.loader(retries: 2).load()

        XCTAssertEqual(directory, .legacy("cached"))
        XCTAssertEqual(script.fetches, 3)
    }

    /// A cached directory the engine would refuse (expired, rolled back) is
    /// no better than none, and one that fails verification is never cached.
    func test_load_neitherUsesNorCachesADirectoryThatDoesNotVerify() async {
        let script = Script(["forged"], cached: "stale")

        let directory = await script.loader(retries: 0, verify: { _ in false }).load()

        XCTAssertNil(directory)
        XCTAssertEqual(script.cached, "stale")
    }
}

/// A tunnel connected before the account ran out of time, or before a refund
/// ended it, carried traffic for as long as the session tokens it held lasted,
/// up to 48 hours: nothing asked the API again while it was up.
final class WarrenExpiryWatchTests: XCTestCase {
    /// Answers each reading from a script on a clock that only the watch's
    /// pauses move.
    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private var readings: [WarrenExpiryReading]
        private var clock: Date
        private var pausesTaken: [TimeInterval] = []

        init(_ readings: [WarrenExpiryReading], now: Date) {
            self.readings = readings
            self.clock = now
        }

        var pauses: [TimeInterval] { lock.withLock { pausesTaken } }

        func watch() -> WarrenExpiryWatch {
            WarrenExpiryWatch(
                read: { self.lock.withLock { self.readings.isEmpty ? .unknown : self.readings.removeFirst() } },
                now: { self.lock.withLock { self.clock } },
                sleep: { pause in
                    self.lock.withLock {
                        self.pausesTaken.append(pause)
                        self.clock = self.clock.addingTimeInterval(pause)
                    }
                }
            )
        }
    }

    private let now = Date(timeIntervalSince1970: 1_797_811_200)

    func test_nextCheck_comesJustAfterAnExpiryInsideTheInterval() {
        XCTAssertEqual(WarrenExpiryWatch.nextCheck(expiry: now.addingTimeInterval(30), now: now), 31)
    }

    func test_nextCheck_comesAfterOneIntervalForADistantExpiry() {
        XCTAssertEqual(
            WarrenExpiryWatch.nextCheck(expiry: now.addingTimeInterval(86_400), now: now),
            WarrenExpiryWatch.interval
        )
    }

    func test_nextCheck_comesAtOnceForAnExpiryAlreadyReached() {
        XCTAssertEqual(WarrenExpiryWatch.nextCheck(expiry: now.addingTimeInterval(-5), now: now), 1)
    }

    func test_run_endsTheSessionOfAnAccountAlreadyOutOfTime() async {
        let script = Script([.expiresAt(now.addingTimeInterval(-1))], now: now)

        let expired = await script.watch().run()

        XCTAssertTrue(expired)
        XCTAssertEqual(script.pauses, [])
    }

    func test_run_endsTheSessionOfAnAccountWithNoSubscription() async {
        let script = Script([.noSubscription], now: now)

        let expired = await script.watch().run()

        XCTAssertTrue(expired)
    }

    func test_run_asksAgainJustAfterTheExpiryAndEndsTheSessionThen() async {
        let expiry = now.addingTimeInterval(30)
        let script = Script([.expiresAt(expiry), .expiresAt(expiry)], now: now)

        let expired = await script.watch().run()

        XCTAssertTrue(expired)
        XCTAssertEqual(script.pauses, [31], "the second reading comes one second past the expiry")
    }

    /// A refund that ends the time while the expiry still reads tomorrow is
    /// seen at the next reading, one interval later at most.
    func test_run_keepsAskingWhileTheExpiryIsAhead() async {
        let script = Script([
            .expiresAt(now.addingTimeInterval(86_400)),
            .expiresAt(now.addingTimeInterval(-60)),
        ], now: now)

        let expired = await script.watch().run()

        XCTAssertTrue(expired)
        XCTAssertEqual(script.pauses, [WarrenExpiryWatch.interval])
    }

    /// An API that does not answer, or answers an error, never ends a session
    /// that may well be paid for: the watch asks again one interval later.
    func test_run_asksAgainOneIntervalAfterAnUnansweredReading() async {
        let script = Script([.unknown, .expiresAt(now.addingTimeInterval(-1))], now: now)

        let expired = await script.watch().run()

        XCTAssertTrue(expired)
        XCTAssertEqual(script.pauses, [WarrenExpiryWatch.interval])
    }

    func test_run_endsNoSessionOnceCancelled() async {
        let watch = WarrenExpiryWatch(
            read: { .expiresAt(Date().addingTimeInterval(86_400)) },
            now: { Date() },
            sleep: { _ in try? await Task.sleep(nanoseconds: 10_000_000_000) }
        )
        let task = Task { await watch.run() }

        task.cancel()

        let expired = await task.value
        XCTAssertFalse(expired)
    }

    func test_reading_ofAnActiveSubscription_isItsExpiry() {
        let expiry = now.addingTimeInterval(3_600)
        XCTAssertEqual(WarrenExpiryReading(.success(.active(expiry: expiry))), .expiresAt(expiry))
    }

    func test_reading_ofAnAccountTheAPIKnowsNoSubscriptionFor_isNoSubscription() {
        XCTAssertEqual(WarrenExpiryReading(.success(.none)), .noSubscription)
    }

    func test_reading_ofAFailedRequest_isUnknown() {
        XCTAssertEqual(WarrenExpiryReading(.failure(.transport("offline"))), .unknown)
        XCTAssertEqual(WarrenExpiryReading(.failure(.server(status: 503, message: ""))), .unknown)
    }
}

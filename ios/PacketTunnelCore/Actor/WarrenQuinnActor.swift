//
//  WarrenQuinnActor.swift
//  PacketTunnelCore
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  `PacketTunnelActorProtocol`-conforming actor for the Warren Quinn
//  tunnel path. Bridges Mullvad's actor-state model (used by
//  `PacketTunnelProvider` for orchestration : sleep/wake, network path
//  observation, key rotation, blocked-state error mapping) to the
//  warren-tunnel Quinn stack via `WarrenRustRuntime.WarrenQuinnAdapter`
//  (cf. `ios/WarrenRustRuntime/WarrenQuinnAdapter.swift`).
//
//  The Quinn handshake + pump run Rust-side via `warren_tunnel_ffi`;
//  the actor's observed-state stream is fed from the Rust-side event
//  callback (`warren_tunnel_set_event_callback`) so the parent
//  `PacketTunnelProvider` reacts to Connected / Disconnected / Failover
//  transitions.
//

import Foundation
import Network
import WarrenLogging
import WarrenREST
import WarrenRustRuntime
import WarrenSettings
import WarrenTypes

/// `PacketTunnelActorProtocol` for the Warren Quinn tunnel: `start(options:)`
/// drives `WarrenQuinnAdapter.start(config:)`, `observedStates` is an
/// AsyncStream backed by the Rust-side event callback, and
/// `setErrorState(reason:)` surfaces a blocked state to the parent
/// `PacketTunnelProvider`.
public final class WarrenQuinnActor: PacketTunnelActorProtocol, @unchecked Sendable {
    private let logger = Logger(label: "WarrenQuinnActor")

    /// Snapshot of the most recently observed state. Updated by
    /// [`applyEvent(_:)`] when the Rust-side event callback fires.
    private let stateLock = NSLock()
    private var currentState: ObservedState = .disconnected

    /// Continuation feeding the [`observedStates`] AsyncStream. Set
    /// when a consumer first awaits `observedStates`. Subsequent
    /// `applyEvent(_:)` calls push transitions onto it.
    private var observedStatesContinuation: AsyncStream<ObservedState>.Continuation?

    /// One-shot signal fired when the tunnel transitions to
    /// `.disconnected`. `waitUntilDisconnected()` awaits it.
    private var disconnectedSignal: CheckedContinuation<Void, Never>?

    /// Strong reference to the [`WarrenQuinnAdapter`] bound by the
    /// owning `WarrenQuinnTunnelImplementation` via [`bindAdapter(_:)`].
    /// `nil` until `bindAdapter` is called ; `start(options:)` is a
    /// no-op until then.
    private var adapter: WarrenQuinnAdapting?

    /// Signed multi-hop directory JSON, fetched by the owning
    /// `WarrenQuinnTunnelImplementation` (async, off the actor) before
    /// `start(options:)`. When non-nil the resolved config rides the
    /// multi-hop wire protocol (the FFI verifies it against the baked root
    /// pin). Nil when no directory could be had, fresh or cached: the FFI
    /// then refuses to start, and the owner's refresh loop restarts the
    /// session once one arrives. Kept out of the actor I/O path so the actor
    /// stays unit-testable.
    public var multihopDirectoryJSON: String?

    /// The directory of the config the running session started with, under
    /// `stateLock`.
    private var runningDirectoryJSON: String?

    /// Path to the App Group file persisting the multi-hop directory
    /// anti-rollback high-water mark (highest trusted `generation`). Set by
    /// the owning `WarrenQuinnTunnelImplementation` before `start`. Nil in
    /// tests; the FFI then keeps the gate per-connect only.
    public var multihopGenerationStatePath: String?

    /// Path to the App Group file persisting the exit-pubkey TOFU pin
    /// table. Set by the owning `WarrenQuinnTunnelImplementation` before
    /// `start`. When non-nil the FFI enforces the pin and fails closed on a
    /// mismatch. Nil in tests (pinning off).
    public var pinStorePath: String?

    /// 32-byte wallet seed (`WarrenWallet.seed`, the Rust tunnel derives
    /// the signing key from it), loaded via the cross-process Keychain bridge by the owning
    /// `WarrenQuinnTunnelImplementation` and pushed in via
    /// [`bindWalletSigningSeed(_:)`]. `nil` until the bridge fires ;
    /// `start(options:)` falls back to a logged no-op until then.
    /// Cleared by [`stop()`].
    private var walletSigningSeed: Data?

    /// How many times the tunnel was stopped, under `stateLock`: a restart
    /// begun before a stop must not start a session after it.
    private var stops: UInt64 = 0

    /// Connection details captured at [`start(options:)`] so the Rust-side
    /// `.connected`/`.reconnecting`/`.failover` events (which carry no payload)
    /// can be surfaced as a real `ObservedConnectionState` (relay + IP + port)
    /// the UI can render. `nil` before the first start ; events that arrive
    /// without it fall back to `.initial`. Cleared by [`stop()`].
    private struct ConnectionContext {
        let selectedRelays: SelectedRelays
        let relayConstraints: RelayConstraints
        let remotePort: UInt16
        let isDaitaEnabled: Bool
    }
    private var connectionContext: ConnectionContext?

    /// Live NWPath verdict, pushed by the provider's path observer via
    /// [`updateNetworkReachability(networkPathStatus:)`]. Stamped into every
    /// `ObservedConnectionState` so the app can tell
    /// reconnecting-with-network from reconnecting-offline. Guarded by
    /// `stateLock`. Defaults to `.reachable` (the tunnel only starts on a
    /// viable path).
    private var networkReachability: NetworkReachability = .reachable

    public var observedState: ObservedState {
        get async { snapshotState() }
    }

    /// Non-async lock-guarded snapshot used by the async accessor.
    /// Swift 6 strict concurrency forbids `NSLock.lock()` from inside
    /// an async context (it's not Sendable / async-safe), so we hop
    /// through a regular sync function that uses `withLock`.
    private func snapshotState() -> ObservedState {
        stateLock.withLock {
            // An overlap move to an exit that seals differently publishes no
            // engine event: the app's poll is where the seal change shows.
            if case let .connected(observed) = currentState, let ctx = connectionContext,
                observed.isPostQuantum != (adapter?.isPostQuantumSealed ?? false)
            {
                currentState = .connected(observedConnectionState(from: ctx))
            }
            return currentState
        }
    }

    public var observedStates: AsyncStream<ObservedState> {
        get async {
            AsyncStream { continuation in
                stateLock.lock()
                self.observedStatesContinuation = continuation
                let snapshot = self.currentState
                stateLock.unlock()
                continuation.yield(snapshot)
                continuation.onTermination = { @Sendable [weak self] _ in
                    self?.stateLock.lock()
                    self?.observedStatesContinuation = nil
                    self?.stateLock.unlock()
                }
            }
        }
    }

    /// Whether the subscription is known to be active right now, asked when
    /// the exit refuses the session. See [`applyEvent(_:)`].
    private let subscriptionIsActive: @Sendable () -> Bool

    /// Selects relays when a start carries none: an on-demand rule, the
    /// Settings app and a relaunch after the system ended the extension all
    /// start the tunnel without the app. `nil` selects nothing.
    private let selectRelays: (@Sendable () throws -> SelectedRelays)?

    public init(
        subscriptionIsActive: @escaping @Sendable () -> Bool = { WarrenQuinnActor.storedSubscriptionIsActive() },
        selectRelays: (@Sendable () throws -> SelectedRelays)? = nil
    ) {
        self.subscriptionIsActive = subscriptionIsActive
        self.selectRelays = selectRelays
        logger.info("WarrenQuinnActor initialized")
    }

    /// Whether the subscription expiry the app stored says the subscription
    /// is active now. `false` when it has run out, and when the app never
    /// fetched one: a wallet-backed login stores the open-ended placeholder
    /// `.distantFuture` until the account API answers.
    public static func storedSubscriptionIsActive() -> Bool {
        hasActiveSubscription(in: try? SettingsManager.readDeviceState(), at: Date())
    }

    /// See [`storedSubscriptionIsActive()`].
    static func hasActiveSubscription(in deviceState: DeviceState?, at now: Date) -> Bool {
        guard case let .loggedIn(account, _) = deviceState, account.expiry != .distantFuture else {
            return false
        }
        return account.expiry > now
    }

    // MARK: - Binding + event dispatch

    /// Bind a `WarrenQuinnAdapter` instance owned by the parent
    /// `WarrenQuinnTunnelImplementation`. Called once during the
    /// implementation's `setUp(provider:...)` ; subsequent calls are
    /// idempotent (replace).
    public func bindAdapter(_ adapter: WarrenQuinnAdapting) {
        stateLock.lock()
        self.adapter = adapter
        stateLock.unlock()
    }

    /// Push the wallet Ed25519 signing seed in from the main app
    /// (Keychain bridge crosses the WarrenVPN → PacketTunnelCore
    /// target boundary). Called by `WarrenQuinnTunnelImplementation`
    /// after `bindAdapter(_:)` once the wallet has been resolved.
    /// 32-byte seed is held by value ; the actor's `stop()` clears it
    /// to keep the memory window narrow.
    public func bindWalletSigningSeed(_ seed: Data) {
        stateLock.lock()
        // A fresh, uniquely-referenced copy: `Data` is copy-on-write, so
        // assigning the caller's value shares its buffer, and wiping it in
        // `stop()` would then forge a copy the caller still holds rather than
        // erase the one it meant to.
        self.walletSigningSeed = Data(seed)
        stateLock.unlock()
    }

    /// Apply a `WarrenTunnelEvent` produced by the Rust-side event
    /// callback. Maps the typed event into an `ObservedState` and
    /// pushes it onto the `observedStates` stream + the snapshot.
    /// Called from the Rust dispatcher thread ; thread-safe via
    /// `stateLock`.
    public func applyEvent(_ event: WarrenTunnelEvent) {
        // NAT-PMP events are state-neutral (surfaced via the App Group
        // broadcast layer), so they never touch the observed state.
        switch event {
        case .natPmpMapped, .natPmpRenewed, .natPmpFailed, .natPmpRateLimited, .natPmpRefused:
            return
        default:
            break
        }

        // Read before the lock: it reaches the settings store.
        var activeSubscription = false
        if case .tokensRefused = event {
            activeSubscription = subscriptionIsActive()
        }

        var disconnectContinuation: CheckedContinuation<Void, Never>? = nil
        stateLock.lock()
        // `connected`/`reconnecting`/`failover` carry no payload, so we rebuild
        // the connection state from the context captured at `start()`. Without
        // that context (an event before start), there is nothing to show, so
        // we stay `.initial` rather than fabricate a relay.
        let nextState: ObservedState
        switch event {
        case .connected:
            nextState = connectionContext
                .map { .connected(observedConnectionState(from: $0)) } ?? .initial
        case .reconnecting, .failover:
            nextState = connectionContext
                .map { .reconnecting(observedConnectionState(from: $0)) } ?? .initial
        case .disconnected:
            nextState = .disconnected
        case .everyExitWithdrawn:
            // The signed exit list withdraws every usable exit, in the pinned
            // location and outside it: no setting helps, and the tunnel
            // selects again once a read of the list serves an exit.
            nextState = .error(ObservedBlockedState(reason: .noServerAvailable))
        case .tokensRefused where activeSubscription:
            // The exit refused every session token without saying why,
            // although the subscription is active: an exit too old to name the
            // device limit refuses a token another device of the wallet holds
            // as it refuses one that does not verify. The out-of-time screen
            // would send a paying user to renew for nothing.
            nextState = .error(ObservedBlockedState(reason: .tooManyDevices))
        case .unauthorized, .tokensRefused:
            // The exit refused this account, which is the same thing the app
            // already knows how to present: `ApplicationCoordinator` routes an
            // `.accountExpired` blocked state to the out-of-time screen, and
            // the expiry notification provider raises its banner. Reported as
            // a plain disconnect, none of that ran and the user was told
            // nothing at all.
            nextState = .error(ObservedBlockedState(reason: .accountExpired))
        case .deviceLimit:
            nextState = .error(ObservedBlockedState(reason: .tooManyDevices))
        case .deviceRevoked:
            // The registry revoked this device from another device of the
            // account: `TunnelManager` takes the device state to revoked, and
            // `ApplicationCoordinator` shows the revoked screen.
            nextState = .error(ObservedBlockedState(reason: .deviceRevoked))
        case .noSessionToken:
            nextState = .error(ObservedBlockedState(reason: .noSessionToken))
        case .clockSkew:
            nextState = .error(ObservedBlockedState(reason: .clockSkew))
        case .deviceRevocationUnconfirmed:
            // Not the revoked view: nothing proves the account holder asked,
            // so the wallet stays and the banner says why the tunnel is down.
            nextState = .error(ObservedBlockedState(reason: .deviceRevocationUnconfirmed))
        case .banned(let reason, _):
            // A suspension, which neither the out-of-time screen nor a plain
            // disconnect describes. Its `[BANNED*]` token says whether it is
            // for port-forwarding abuse; the lapse reaches the app through
            // the App Group, written by the broadcast of the same event.
            let blocked: BlockedStateReason =
                WarrenBanReason.of(authFailedReason: reason) == .portForwarding
                ? .accountBannedPortForwarding : .accountBanned
            nextState = .error(ObservedBlockedState(reason: blocked))
        case .natPmpMapped, .natPmpRenewed, .natPmpFailed, .natPmpRateLimited, .natPmpRefused:
            stateLock.unlock()
            return
        }
        currentState = nextState
        let continuation = observedStatesContinuation
        if case .disconnected = nextState {
            disconnectContinuation = disconnectedSignal
            disconnectedSignal = nil
        }
        stateLock.unlock()

        continuation?.yield(nextState)
        disconnectContinuation?.resume()
    }

    /// Build the UI-facing connection state from the captured context.
    /// Pure (takes no lock) ; callers hold `stateLock`. Warren is QUIC/UDP,
    /// hence the fixed `transportLayer`; the seal is the one the engine reports
    /// for the live session.
    /// Reachability is the live NWPath verdict pushed in via
    /// [`updateNetworkReachability(networkPathStatus:)`], never a constant:
    /// the app maps reconnecting-while-unreachable to its offline treatment,
    /// so lying `.reachable` here would suppress the "no internet" banner.
    private func observedConnectionState(from ctx: ConnectionContext) -> ObservedConnectionState {
        ObservedConnectionState(
            selectedRelays: ctx.selectedRelays,
            relayConstraints: ctx.relayConstraints,
            networkReachability: networkReachability,
            connectionAttemptCount: 0,
            transportLayer: .udp,
            remotePort: ctx.remotePort,
            isPostQuantum: adapter?.isPostQuantumSealed ?? false,
            isDaitaEnabled: ctx.isDaitaEnabled
        )
    }

    public func start(options: StartOptions) {
        stateLock.lock()
        let adapter = self.adapter
        let seed = self.walletSigningSeed
        stateLock.unlock()

        guard let adapter else {
            logger.warning("start called before bindAdapter ; ignoring")
            return
        }
        guard let seed, seed.count == 32 else {
            logger.warning("start called before bindWalletSigningSeed ; cannot derive identity")
            return
        }
        // The engine picks the circuit from the signed directory, so a start
        // without relays still starts it; the relays only describe the
        // connection to the app.
        let selectedRelays = options.selectedRelays ?? selectRelaysForUnattendedStart()

        let (config, context) = makeConfigAndContext(selectedRelays: selectedRelays, seed: seed)
        stateLock.lock()
        connectionContext = context
        stateLock.unlock()

        do {
            try adapter.start(config: config)
            stateLock.withLock { runningDirectoryJSON = config.multihopDirectoryJSON }
            logger.info("Warren tunnel started via WarrenQuinnAdapter")
        } catch {
            logger.error("WarrenQuinnAdapter.start failed: \(error)")
            applyEvent(.disconnected)
        }
    }

    private func selectRelaysForUnattendedStart() -> SelectedRelays? {
        guard let selectRelays else { return nil }
        do {
            return try selectRelays()
        } catch {
            logger.warning("No relay selected for a start without the app; the engine picks the circuit alone")
            return nil
        }
    }

    /// Build the FFI tunnel config + the UI connection context from a relay
    /// selection. Shared by `start(options:)` and the relay-change
    /// `reconnect(to:)` path so both marshal identically. DAITA presence is
    /// settings-driven (the exit picks the Maybenot machine, so the spec
    /// content is a placeholder).
    ///
    /// The production fleet is multi-hop only: when a verified directory was
    /// fetched (`multihopDirectoryJSON` set before start), the config rides
    /// the multi-hop wire protocol. The multi-hop toggle picks 2-hop (entry
    /// != exit) vs a 1-hop circuit collapsed onto one node. The engine reads
    /// no `exit*` field; they stay in the C struct for its layout.
    private func makeConfigAndContext(
        selectedRelays: SelectedRelays?,
        seed: Data
    ) -> (WarrenTunnelConfig, ConnectionContext?) {
        // Settings reads are best-effort: a unit test or a not-yet-provisioned
        // store falls back to defaults.
        let settings = try? SettingsManager.readSettings()
        let daitaEnabled = settings?.daita.isEnabled ?? false
        let daitaSpec: WarrenDaitaSpec? =
            daitaEnabled ? WarrenDaitaSpec(machineSeedHex: "", padding: 0) : nil

        // Multi-hop toggle: 2-hop when the user enabled multi-hop (always /
        // when-needed), else a 1-hop circuit.
        let multihopState = settings?.tunnelMultihopState
        let twoHop = multihopState?.isAlways == true || multihopState?.isWhenNeeded == true

        let relayConstraints = settings?.relayConstraints ?? RelayConstraints()
        // Bridge the user's exit-location selection into the multi-hop
        // exit-country hint the Rust circuit selector reads (mirrors the
        // daemon's `effective_warren_multi_hop`). Entry is left "any": with a
        // small fleet the entry is implied by the exit (different-country
        // rule), and the user's entry default may not host a Warren node.
        let exitCountry = Self.warrenExitCountryHint(from: relayConstraints)

        // The engine reads neither exit field: the circuit comes from the
        // directory. Zeroes stand in when no relay was selected.
        let exit = selectedRelays?.exit
        let config = WarrenTunnelConfig(
            exitPubkey: exit?.endpoint.publicKey ?? Data(count: 32),
            exitEndpoint: exit.map { "\($0.endpoint.socketAddress)" } ?? "",
            walletSigningKey: seed,
            multiHopRelay: nil,
            daitaSpec: daitaSpec,
            // NAT-PMP is settings-driven: the toggle change reconnects the
            // tunnel (TunnelSettingsStrategy treats any diff as a relay
            // reconnect), so this re-read picks up the new value.
            natPmpEnabled: settings?.natPmp.isEnabled ?? false,
            natPmpExternalPort: settings?.natPmp.externalPort ?? 0,
            natPmpIsTcp: settings?.natPmp.networkProtocol.isTcp ?? false,
            natPmpLifetimeSeconds: settings?.natPmp.lifetimeSeconds ?? 0,
            bypassCidrs: [],
            multihopDirectoryJSON: multihopDirectoryJSON,
            multihopTwoHop: twoHop,
            // On by default; a store that cannot be read falls back to
            // preferring the seal rather than refusing every exit.
            requirePostQuantum: settings?.tunnelQuantumResistance.isEnabled ?? false,
            multihopEntryCountry: "",
            multihopExitCountry: exitCountry,
            multihopGenerationStatePath: multihopGenerationStatePath,
            pinStorePath: pinStorePath
        )
        let context = selectedRelays.map { relays in
            ConnectionContext(
                selectedRelays: relays,
                relayConstraints: relayConstraints,
                remotePort: relays.exit.endpoint.socketAddress.port,
                isDaitaEnabled: daitaEnabled
            )
        }
        return (config, context)
    }

    /// Maps the user's exit-location selection to the ISO 3166-1 alpha-2
    /// country code the multi-hop circuit selector matches against
    /// `node.country`. Returns "" (any) when the exit location is
    /// unconstrained or carries no country. Mirrors the daemon's
    /// `effective_warren_multi_hop` (the country code is the first
    /// associated value of every `RelayLocation` case).
    private static func warrenExitCountryHint(from constraints: RelayConstraints) -> String {
        guard case let .only(selected) = constraints.exitLocations,
              let first = selected.locations.first
        else {
            return ""
        }
        switch first {
        case let .country(code),
             let .city(code, _),
             let .hostname(code, _, _):
            return code
        }
    }

    public func stop() {
        stateLock.lock()
        stops &+= 1
        let adapter = self.adapter
        // Clear the wallet seed so its memory window is narrow.
        // bindWalletSigningSeed will re-push on next start. Dropping the
        // reference alone leaves the 32 bytes in the freed allocation, so they
        // are zeroed first, the way `WarrenWallet.deinit` does.
        self.walletSigningSeed?.withUnsafeMutableBytes { buffer in
            memset_s(buffer.baseAddress, buffer.count, 0, buffer.count)
        }
        self.walletSigningSeed = nil
        self.connectionContext = nil
        stateLock.unlock()
        adapter?.stop()
        // The adapter's `stop()` triggers a Disconnected event on the
        // Rust side ; `applyEvent(.disconnected)` will fire and resume
        // any waiter on `waitUntilDisconnected()`. As a fallback (in
        // case the Rust dispatcher never fires post-stop), we also
        // synthesize the transition here.
        applyEvent(.disconnected)
    }

    public func waitUntilDisconnected() async {
        // Swift 6 strict concurrency forbids NSLock.lock from async
        // context. Hop through sync helpers that take/release the
        // lock as a single atomic operation.
        if isAlreadyDisconnected() {
            return
        }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            installDisconnectedSignal(continuation)
        }
    }

    private func isAlreadyDisconnected() -> Bool {
        stateLock.withLock {
            if case .disconnected = currentState { return true }
            return false
        }
    }

    private func installDisconnectedSignal(_ continuation: CheckedContinuation<Void, Never>) {
        stateLock.withLock {
            disconnectedSignal = continuation
        }
    }

    public func onSleep() {
        // iOS background suspension : pause the inbound pump but keep
        // the Quinn connection alive so `onWake` can resume instantly
        // without paying the handshake cost. Falls back to `stop()` on
        // longer suspensions when the connection is torn down by the
        // peer's idle timeout.
        stateLock.lock()
        let adapter = self.adapter
        stateLock.unlock()
        adapter?.pause()
    }

    public func onWake() {
        // Resume the paused pump. If the Quinn connection was torn
        // down during suspension (peer idle timeout), the
        // adapter-internal reconnect logic will fire on the next
        // packet attempt.
        stateLock.lock()
        let adapter = self.adapter
        stateLock.unlock()
        adapter?.resume()
    }

    private var lastNetworkPathStatus: NWPath.Status = .satisfied
    public func updateNetworkReachability(networkPathStatus: NWPath.Status) {
        // Fire reconnect on the offline -> online edge (network return /
        // Wi-Fi <-> cellular handover): the engine's own backoff redial
        // would land within a couple of seconds anyway, but a fresh-socket
        // redial on the edge rebinds onto the new interface immediately.
        let shouldReconnect: Bool = {
            switch (lastNetworkPathStatus, networkPathStatus) {
            case (.unsatisfied, .satisfied):
                return true
            default:
                return false
            }
        }()
        lastNetworkPathStatus = networkPathStatus

        // Re-stamp the current state with the new reachability so the app's
        // observed-state poll sees the flip without waiting for the next
        // engine event: this is what drives the "no internet" treatment
        // while the engine keeps redialing.
        let reachability = networkPathStatus.networkReachability
        stateLock.lock()
        let adapter = self.adapter
        let reachabilityChanged = networkReachability != reachability
        networkReachability = reachability
        var restamped: ObservedState?
        if reachabilityChanged, let ctx = connectionContext {
            switch currentState {
            case .connected:
                restamped = .connected(observedConnectionState(from: ctx))
            case .reconnecting:
                restamped = .reconnecting(observedConnectionState(from: ctx))
            case .connecting:
                restamped = .connecting(observedConnectionState(from: ctx))
            case .initial, .disconnecting, .disconnected, .error, .negotiatingEphemeralPeer:
                restamped = nil
            }
        }
        if let restamped {
            currentState = restamped
        }
        let continuation = observedStatesContinuation
        stateLock.unlock()

        if let restamped {
            continuation?.yield(restamped)
        }
        guard shouldReconnect else { return }
        adapter?.reconnect()
    }

    public func reconnect(to nextRelays: NextRelays, reconnectReason: ActorReconnectReason) {
        switch nextRelays {
        case let .preSelected(selectedRelays):
            // A relay change the app selected: rebuild the config for the
            // new exit and restart the adapter.
            restartAdapter(with: selectedRelays)
        case .current, .random:
            // No new relays to marshal, so the best the actor can do is
            // re-handshake the current exit. True relay changes arrive as
            // `.preSelected` from the app.
            stateLock.lock()
            let adapter = self.adapter
            stateLock.unlock()
            adapter?.reconnect()
        }
    }

    /// Tear down the current Quinn session and bring up a new one against
    /// `selectedRelays` (relay-change path). Holds no lock across the adapter
    /// calls.
    /// Restarts the session on the relays it runs on, or on none when it
    /// started without any, so a fresh directory reaches the engine.
    public func restartWithCurrentRelays() {
        stateLock.lock()
        let relays = connectionContext?.selectedRelays
        stateLock.unlock()
        restartAdapter(with: relays)
    }

    private func restartAdapter(with selectedRelays: SelectedRelays?, reapplying: Bool = false) {
        stateLock.lock()
        let adapter = self.adapter
        let seed = self.walletSigningSeed
        let generation = stops
        stateLock.unlock()

        guard let adapter, let seed, seed.count == 32 else {
            logger.warning("reconnect(to:) before a started session ; ignoring")
            return
        }

        let (config, context) = makeConfigAndContext(selectedRelays: selectedRelays, seed: seed)
        stateLock.lock()
        connectionContext = context
        stateLock.unlock()

        adapter.stop()
        // A stop that ran since this restart began wins: starting now would
        // bring up a tunnel the user just stopped. Checked and started under
        // the lock `stop()` takes, so a stop either comes first and is seen,
        // or comes after and stops the session started here.
        // `adapter.start` runs under `stateLock`. It fires no event itself, and
        // a runtime thread delivering an event of the new session waits on
        // `stateLock` in `applyEvent` while holding Rust's event slot; start
        // never waits for that slot, except through `warren_tunnel_stop` on a
        // failed callback registration, which only fails for a null handle
        // and so never with an event in flight.
        stateLock.lock()
        let stillWanted = stops == generation
        var startError: Error?
        if stillWanted {
            do {
                try adapter.start(config: config)
                runningDirectoryJSON = config.multihopDirectoryJSON
            } catch {
                startError = error
            }
        }
        stateLock.unlock()
        guard stillWanted else {
            logger.info("Restart overtaken by a stop; nothing started")
            return
        }
        if case WarrenQuinnAdapterError.alreadyStarted? = startError as? WarrenQuinnAdapterError {
            // A start that ran between this restart's stop and its start (an
            // on-demand start right after a stop) already brought a session
            // up: saying disconnected would put that over a live tunnel. When
            // that session runs on an older directory than the one this
            // restart was for (a directory refresh), it restarts once more on
            // the current one.
            let stale = stateLock.withLock { runningDirectoryJSON != multihopDirectoryJSON }
            if stale, !reapplying {
                logger.info("Restart found a session on an older directory; restarting it")
                restartAdapter(with: selectedRelays, reapplying: true)
            } else {
                logger.info("Restart found a session already started; keeping it")
            }
        } else if let startError {
            logger.error("WarrenQuinnAdapter.start (relay change) failed: \(startError)")
            applyEvent(.disconnected)
        } else {
            logger.info("Warren tunnel reconnected to a new exit via WarrenQuinnAdapter")
        }
    }

    public func notifyKeyRotation(date: Date?) {
        // Warren uses a static Ed25519 identity derived from the wallet
        // seed (cf. `WarrenWallet`/`warren-identity`) ; rotation is a
        // future feature (wallet recovery flow). No-op for now.
        logger.info("notifyKeyRotation called (Warren uses static wallet identity)")
    }

    public func setErrorState(reason: BlockedStateReason) {
        // Surface the blocked-state reason as an `.error` observed state so
        // the parent `PacketTunnelProvider` chain (BlockedStateErrorMapper ->
        // IPC -> TunnelState.error -> UI) reflects the user-visible cause
        // (no signal, etc.). Without this the blocked reason would vanish
        // silently.
        logger.info("setErrorState: entering blocked state (reason=\(reason))")
        let nextState: ObservedState = .error(ObservedBlockedState(reason: reason))
        stateLock.lock()
        currentState = nextState
        let continuation = observedStatesContinuation
        stateLock.unlock()
        continuation?.yield(nextState)
    }

    public func notifyEphemeralPeerNegotiated() {
        // Warren does NOT use the Mullvad ephemeral-peer post-quantum
        // exchange ; the Warren transport security is anchored by the
        // wallet Ed25519 identity. This method is a structural
        // requirement of `PacketTunnelActorProtocol` only.
        logger.info("notifyEphemeralPeerNegotiated called (Warren PQ-free, no-op)")
    }

    public func changeEphemeralPeerNegotiationState(
        configuration: EphemeralPeerNegotiationState,
        reconfigurationSemaphore: OneshotChannel
    ) {
        // Same rationale as `notifyEphemeralPeerNegotiated` : no-op for
        // Warren's identity model.
        logger.info("changeEphemeralPeerNegotiationState called (Warren PQ-free, no-op)")
    }
}

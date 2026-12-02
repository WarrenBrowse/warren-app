//
//  WarrenQuinnTunnelImplementation.swift
//  PacketTunnelCore
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  `TunnelImplementation`-conforming class for the Warren Quinn tunnel
//  path. Slots into `PacketTunnelProvider` next to
//  `WireGuardGoTunnelImplementation` + `GotaTunTunnelImplementation` so
//  callers can pick the active backend via a debug flag without
//  modifying the parent lifecycle code. Mirrors the
//  `GotaTunTunnelImplementation` pattern : no external state observer ;
//  the `WarrenQuinnActor` handles state transitions internally,
//  ultimately driven by the Rust-side event callback registered through
//  `warren_tunnel_set_event_callback` (cf. `WarrenRustRuntime/WarrenQuinnAdapter.swift`).
//
//  `setUp/startTunnel/stopTunnel/sleep/wake` forward to the
//  `WarrenQuinnActor`, which owns the `WarrenQuinnAdapter` instance (the
//  adapter requires a `NEPacketTunnelFlow` reference + an event callback,
//  both threaded through `setUp`).
//

import Foundation
import WarrenLogging
import WarrenREST
import WarrenRustRuntime
import WarrenSettings
import WarrenTypes
@preconcurrency import NetworkExtension

/// Re-applies the tunnel network settings with an exit-allocated IPv4.
/// `PacketTunnelProvider` (the concrete `NEPacketTunnelProvider`) conforms
/// to it; the Warren Quinn implementation calls it when the multi-hop
/// circuit reports a fresh `IpAssign`, so the TUN source IP matches what
/// the exit expects (else return traffic is dropped).
/// Defined here so `PacketTunnelCore` can drive the reassign without
/// depending on the `PacketTunnel` target's concrete provider type.
public protocol WarrenTunnelIPReassigning: AnyObject, Sendable {
    /// Apply `address`/`prefixLength` as the tunnel's IPv4 interface
    /// address, keeping all other settings (DNS, MTU, IPv6 blackhole,
    /// default route) intact.
    func reapplyWarrenTunnelIPv4(address: String, prefixLength: Int) async
}

/// Quinn-based tunnel implementation. Replaces
/// `WireGuardGoTunnelImplementation` for the Warren path. State
/// transitions are handled internally by `WarrenQuinnActor` ; data
/// plane flows through `WarrenRustRuntime.WarrenQuinnAdapter` →
/// `MultiHopClient` → `NEPacketTunnelFlow`.
public final class WarrenQuinnTunnelImplementation: TunnelImplementation, @unchecked Sendable {
    private let logger = Logger(label: "WarrenQuinnTunnelImplementation")

    private let _actor: WarrenQuinnActor
    public var actor: any PacketTunnelActorProtocol { _actor }

    /// The Rust-backed Quinn adapter. Created lazily in
    /// [`setUp(provider:...)`] because it needs the live
    /// `NEPacketTunnelFlow` from the system-provided
    /// `NEPacketTunnelProvider`. Nil until `setUp` has been called.
    private var adapter: WarrenQuinnAdapter?

    /// App Group suite name (Sendable String, cf. Swift 6 strict
    /// concurrency). Used to re-resolve `UserDefaults` inside detached
    /// tasks (UserDefaults is not Sendable even though it's
    /// thread-safe at runtime).
    private let appGroupSuiteName: String?

    /// Cached `UserDefaults` for the synchronous broadcastEvent path.
    /// Re-resolved per-call in the async statsBroadcastTask to avoid
    /// the Sendable capture.
    private let appGroupDefaults: UserDefaults?

    /// Background Task that periodically snapshots the adapter status
    /// + writes counters into App Group `UserDefaults` so the
    /// main-app `WarrenTunnelStatisticsView` can render live numbers.
    /// Spawned in `setUp(provider:...)` ; cancelled in deinit.
    private var statsBroadcastTask: Task<Void, Never>?

    /// Background Task that periodically re-fetches the signed multi-hop
    /// directory and re-selects a fresh circuit when the fleet's
    /// `generation` advances (the desktop daemon refreshes on a timer;
    /// iOS otherwise fetches once per connect). Cancelled in `stopTunnel`
    /// and deinit.
    private var directoryRefreshTask: Task<Void, Never>?

    /// The exit list reader of the running session, asked on the stats tick
    /// whether the engine's schedule wants a read (a refusal, a connect, an
    /// outage, an aged list, the way back to a pin). A read that outlives its
    /// session reaches nothing.
    private let exitListReads = WarrenExitListReadSlot()

    /// The trusted directory `generation` the current session was started
    /// with. A periodic refresh that observes a strictly higher generation
    /// triggers a re-selection. `-1` until the first fetch.
    private var lastDirectoryGeneration: Int64 = -1

    /// The extension's own relay selector, for starts that carry no relays.
    private let relaySelector = ExtensionRelaySelector()

    public init() {
        let relaySelector = self.relaySelector
        self._actor = WarrenQuinnActor(selectRelays: { try relaySelector.select() })
        // Best-effort App Group defaults handle. When the bundle is
        // not yet configured (unit tests), this returns nil and the
        // event broadcast becomes a no-op.
        let suite = Bundle.main.object(forInfoDictionaryKey: "ApplicationSecurityGroupIdentifier") as? String
        self.appGroupSuiteName = suite
        self.appGroupDefaults = suite.flatMap { UserDefaults(suiteName: $0) }
    }

    public func setUp(
        provider: NEPacketTunnelProvider,
        internalQueue: DispatchQueue,
        ipOverrideWrapper: IPOverrideWrapper,
        settingsReader: sending TunnelSettingsManager,
        apiTransportProvider: APITransportProvider
    ) {
        logger.info("WarrenQuinnTunnelImplementation.setUp (instantiate adapter + wire event callback)")
        relaySelector.use(RelaySelectorWrapper(relayCache: ipOverrideWrapper))
        // Adapter owns the NEPacketTunnelFlow bridge to the Rust IosTun
        // PacketDevice. The event callback mirrors transitions + NAT-PMP
        // events into the App Group so the main app's
        // `WarrenAppGroupEvents` observer surfaces them in UI
        // (FailoverBanner + ObfuscationIndicator + NAT-PMP port row).
        // UserDefaults isn't Sendable in Swift 6 strict concurrency.
        // Capture the suite name (Sendable String) and re-resolve the
        // UserDefaults inside the @Sendable event callback.
        let suiteName = appGroupSuiteName
        let weakActor = _actor
        // The concrete provider re-applies the tunnel settings when the
        // exit allocates an IPv4. Single-hop dev providers that do not
        // conform simply skip the reassign (closure stays nil).
        let ipAssignCallback: (@Sendable (WarrenTunnelIpAssign) -> Void)?
        if let reassigner = provider as? WarrenTunnelIPReassigning {
            // The Rust reassign task fires sequentially and dedups by the last
            // forwarded address, and the exit's allocation is pubkey-sticky
            // (the IP does not change across reconnects), so the unstructured
            // `Task` hop here cannot reorder two *different* addresses in
            // practice. setTunnelNetworkSettings is itself serialized by the OS.
            ipAssignCallback = { [weak reassigner] assign in
                Task {
                    await reassigner?.reapplyWarrenTunnelIPv4(
                        address: assign.ipv4,
                        prefixLength: assign.prefixLength
                    )
                }
            }
        } else {
            ipAssignCallback = nil
        }
        let adapter = WarrenQuinnAdapter(
            packetFlow: provider.packetFlow,
            eventCallback: { [weak self] event in
                let defaults = suiteName.flatMap { UserDefaults(suiteName: $0) }
                Self.broadcastEvent(event, into: defaults)
                // A TOFU pin mismatch fails the connection closed, so it
                // arrives as a `.disconnected` event. Drain the recorded
                // mismatch (if any) and broadcast it so the main app can
                // present the Trust / Report / Reject alert.
                if case .disconnected = event,
                   let mismatch = self?.adapter?.takePinMismatch() {
                    Self.broadcastPinMismatch(mismatch, into: defaults)
                }
                weakActor.applyEvent(event)
            },
            ipAssignCallback: ipAssignCallback
        )
        self.adapter = adapter
        _actor.bindAdapter(adapter)

        startStatsBroadcastTask(adapter: adapter)
    }

    /// Hands the actor the wallet seed for the session about to start. Read
    /// at every start rather than once per process: `stop()` wipes the
    /// actor's copy, and the same extension process can be asked to start
    /// again. The extension reads the seed item the app shares with it (the
    /// phrase stays in the app's private access group), which is readable
    /// after the first unlock, so an on-demand start on a locked device gets
    /// it too.
    private func bindWalletSeed() {
        guard let group = appGroupSuiteName else {
            logger.warning("No App Group in this bundle; no wallet seed to bind")
            return
        }
        do {
            var seed = try WarrenTunnelSeedKeychain.load(accessGroup: group)
            _actor.bindWalletSigningSeed(seed)
            seed.withUnsafeMutableBytes { buffer in
                memset_s(buffer.baseAddress, buffer.count, 0, buffer.count)
            }
            logger.info("Wallet seed bound to WarrenQuinnActor")
        } catch WarrenWalletKeychainError.notFound {
            logger.warning("No wallet seed stored; the tunnel cannot start until the app saves a wallet")
        } catch {
            logger.warning("Wallet seed read failed; the tunnel cannot start")
        }
    }

    deinit {
        statsBroadcastTask?.cancel()
        directoryRefreshTask?.cancel()
    }

    /// Spawn the periodic stats snapshot task that drives
    /// `WarrenTunnelStatisticsView` in the main app. Pulls
    /// `adapter.status()` every 2 s and writes counters to App Group
    /// `UserDefaults` under the `WarrenAppGroupKey.*` keys. 2 s strikes
    /// a balance between freshness in the UI and minimal CPU spend in
    /// the extension's tight background time budget.
    private func startStatsBroadcastTask(adapter: WarrenQuinnAdapter) {
        statsBroadcastTask?.cancel()
        // UserDefaults isn't Sendable in Swift 6 strict concurrency,
        // even though it IS thread-safe at runtime. Capture the suite
        // name as a String (Sendable) and re-resolve UserDefaults
        // inside the detached task.
        let suiteName = appGroupSuiteName
        let exitListReads = exitListReads
        statsBroadcastTask = Task.detached(priority: .background) {
            let defaults = suiteName.flatMap { UserDefaults(suiteName: $0) }
            while !Task.isCancelled {
                let snapshot = adapter.status()
                Self.broadcastStats(snapshot, into: defaults)
                // The same tick asks the engine whether to read the exit list:
                // no second periodic wake-up. The read itself runs apart, and
                // the engine hands out one at a time.
                if let reader = exitListReads.current(), reader.readDue() {
                    Task.detached(priority: .utility) { await reader.read() }
                }
                try? await Task.sleep(nanoseconds: 2_000_000_000)
            }
        }
    }

    private static func broadcastStats(_ status: WarrenTunnelStatus, into defaults: UserDefaults?) {
        guard let defaults else { return }
        defaults.set(Int(status.bytesIn), forKey: WarrenAppGroupKey.bytesIn.rawValue)
        defaults.set(Int(status.bytesOut), forKey: WarrenAppGroupKey.bytesOut.rawValue)
        defaults.set(
            Int(status.connectedDurationSeconds ?? 0),
            forKey: WarrenAppGroupKey.connectedDurationSeconds.rawValue
        )
        defaults.set(Int(status.failoverCount), forKey: WarrenAppGroupKey.failoverCount.rawValue)
        defaults.set(Self.stateLabel(for: status.state), forKey: WarrenAppGroupKey.stateLabel.rawValue)
        // The FFI status struct carries no obfuscation field because the
        // HTTP/3 mimicry layer is unconditionally on (warren_tunnel_ffi.rs
        // hardcodes `use_warren_obfuscation: true`), so a connected tunnel
        // implies an obfuscated one. Mirror that into the App Group flag
        // driving the main app's obfuscation indicator.
        let obfuscationActive = if case .connected = status.state { true } else { false }
        defaults.set(obfuscationActive, forKey: WarrenAppGroupKey.obfuscationActive.rawValue)
        // The one verdict that can see an exit which answers keep-alives
        // while forwarding nothing. Rides this 2 s tick rather than an event:
        // it is a level, not an edge, and the app polls the same snapshot.
        defaults.set(
            Int(WarrenQuinnAdapter.pathHealth().rawValue),
            forKey: WarrenAppGroupKey.pathHealth.rawValue
        )
        // A level too: where the session runs while the signed exit list
        // withdraws the pinned location.
        defaults.set(
            WarrenQuinnAdapter.offPin(),
            forKey: WarrenAppGroupKey.outsidePinnedLocation.rawValue
        )
    }

    /// Localized label for the current state. Falls back to "Failed"
    /// with the underlying message for the `.failed(_)` variant.
    private static func stateLabel(for state: WarrenTunnelStatus.State) -> String {
        switch state {
        case .disconnected: return "Disconnected"
        case .connecting: return "Connecting"
        case .connected: return "Connected"
        case .reconnecting: return "Reconnecting"
        case .failed(let reason): return "Failed (\(reason))"
        }
    }

    public func startTunnel(options: StartOptions) async {
        // The production fleet is multi-hop only, so fetch the signed
        // multi-hop directory before starting: the actor's resolved config
        // carries it to the FFI, which verifies it against the baked root
        // pin and brings up a MultiHopClient circuit. Without one the FFI
        // refuses to start, so the loader retries and then falls back to the
        // last directory that verified. Done here (async, off the actor) so
        // the actor stays I/O-free and unit-testable.
        //
        // Persist the directory anti-rollback high-water mark in the App
        // Group container so it survives across connects (iOS has no
        // long-lived daemon to hold it in memory).
        let statePath = multihopGenerationStatePath()
        let directory = await directoryLoader(statePath: statePath).load()
        _actor.multihopDirectoryJSON = directory
        _actor.multihopGenerationStatePath = statePath
        // Activate exit-pubkey TOFU pinning: the FFI enforces the pin from
        // this App Group file and fails the connection closed on a
        // mismatch (surfaced to the user via the pin-mismatch App Group
        // event below).
        _actor.pinStorePath = pinStorePath()

        // Record the generation this session starts with + arm the periodic
        // refresh so a long-lived session picks up a fleet change (a higher
        // generation) instead of riding a stale circuit until the next manual
        // reconnect. Steady state (unchanged generation) is a no-op fetch.
        lastDirectoryGeneration =
            directory.flatMap {
                WarrenQuinnAdapter.checkMultihopGeneration(directoryJSON: $0, generationStatePath: statePath)
            } ?? -1
        startDirectoryRefreshTask(statePath: statePath)
        beginExitListReads()
        bindWalletSeed()

        // Forward to the actor ; the actor decides whether to call
        // `adapter.start(config:)` based on the resolved tunnel config
        // (built from `options` + tunnel settings). No external state
        // observer like WireGuardGo : the Rust-side event callback
        // drives state transitions through `applyEvent`.
        actor.start(options: options)
    }

    /// Resolves the App Group container path for the multi-hop directory
    /// anti-rollback high-water file. Returns nil when the App Group is
    /// unavailable (unit tests), in which case the FFI keeps the rollback
    /// gate per-connect only.
    private func multihopGenerationStatePath() -> String? {
        guard let suite = appGroupSuiteName,
              let container = FileManager.default.containerURL(
                  forSecurityApplicationGroupIdentifier: suite
              )
        else {
            return nil
        }
        return container.appendingPathComponent("warren-multihop-generation").path
    }

    /// Resolves the App Group container path for the exit-pubkey TOFU pin
    /// table (sibling of the multi-hop generation file). Returns nil when
    /// the App Group is unavailable (unit tests), in which case pinning is
    /// off.
    private func pinStorePath() -> String? {
        guard let suite = appGroupSuiteName,
              let container = FileManager.default.containerURL(
                  forSecurityApplicationGroupIdentifier: suite
              )
        else {
            return nil
        }
        return container.appendingPathComponent("warren-exit-pins.json").path
    }

    /// Interval between directory refreshes. Matches the desktop daemon's
    /// 30-minute updater cadence.
    private static let directoryRefreshInterval: UInt64 = 30 * 60 * 1_000_000_000

    /// Interval while the session has no directory at all, so no engine:
    /// the tunnel is up and carries nothing until one arrives.
    private static let directoryMissingRefreshInterval: UInt64 = 30 * 1_000_000_000

    /// Pauses between the fetches of a tunnel start, before falling back to
    /// the cached directory.
    private static let directoryStartRetryDelays: [UInt64] = [1, 2, 4, 8].map { $0 * 1_000_000_000 }

    /// The App Group file holding the last directory that verified.
    private func directoryCachePath() -> String? {
        multihopGenerationStatePath().map { ($0 as NSString).deletingLastPathComponent + "/warren-multihop-directory.json" }
    }

    private func directoryLoader(statePath: String?) -> MultihopDirectoryLoader {
        let cachePath = directoryCachePath()
        return MultihopDirectoryLoader(
            fetch: { await Self.fetchMultihopDirectory() },
            verify: { directory in
                WarrenQuinnAdapter.checkMultihopGeneration(
                    directoryJSON: directory,
                    generationStatePath: statePath
                ) != nil
            },
            readCache: {
                cachePath.flatMap { try? String(contentsOfFile: $0, encoding: .utf8) }
            },
            writeCache: { directory in
                guard let cachePath else { return }
                try? directory.write(toFile: cachePath, atomically: true, encoding: .utf8)
            },
            retryDelays: Self.directoryStartRetryDelays,
            sleep: { try? await Task.sleep(nanoseconds: $0) }
        )
    }

    /// Arm the periodic directory-refresh loop. Each tick re-fetches the
    /// signed directory and, only when its verified `generation` is strictly
    /// higher than the running session's, re-applies it and reconnects to a
    /// freshly selected circuit. A failed fetch / verify is a no-op (the live
    /// tunnel is never torn down on a transient network blip). A session that
    /// started without any directory is retried every 30 seconds instead.
    private func startDirectoryRefreshTask(statePath: String?) {
        directoryRefreshTask?.cancel()
        directoryRefreshTask = Task { [weak self] in
            while !Task.isCancelled {
                let interval =
                    self?.lastDirectoryGeneration ?? 0 < 0
                    ? Self.directoryMissingRefreshInterval : Self.directoryRefreshInterval
                try? await Task.sleep(nanoseconds: interval)
                guard !Task.isCancelled, let self else { return }
                await self.refreshDirectoryOnce(statePath: statePath)
            }
        }
    }

    private func beginExitListReads() {
        guard let adapter else { return }
        let actor = _actor
        exitListReads.begin { isCurrent in
            WarrenExitListReader(
                due: { adapter.exitListReadDue() },
                fetch: { await Self.fetchExitList() },
                // Verification and the App Group write, off the cooperative
                // pool.
                offer: { body in
                    await Self.offPool { adapter.offerExitList(body) }
                },
                failed: { await Self.offPool { adapter.exitListReadFailed() } },
                selectAgain: { actor.restartWithCurrentRelays() },
                isCurrent: isCurrent
            )
        }
    }

    private static func offPool<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(returning: work())
            }
        }
    }

    private func refreshDirectoryOnce(statePath: String?) async {
        // A fetch outlives a stop: its answer must not restart the session the
        // user just stopped.
        guard let fresh = await Self.fetchMultihopDirectory(), !Task.isCancelled,
              let freshGeneration = WarrenQuinnAdapter.checkMultihopGeneration(
                  directoryJSON: fresh,
                  generationStatePath: statePath
              )
        else {
            return
        }
        // Steady state: the fleet did not change, so keep the live circuit.
        guard freshGeneration > lastDirectoryGeneration else { return }
        logger.info(
            "Warren multi-hop directory generation advanced (\(lastDirectoryGeneration) -> \(freshGeneration)); re-selecting circuit"
        )
        lastDirectoryGeneration = freshGeneration
        if let cachePath = directoryCachePath() {
            try? fresh.write(toFile: cachePath, atomically: true, encoding: .utf8)
        }
        _actor.multihopDirectoryJSON = fresh
        _actor.restartWithCurrentRelays()
    }

    /// warren-api base URL, resolved from the product anchors rather than
    /// written out. The literal that stood here was the PRODUCTION host, so a
    /// beta build fetched its multi-hop directory from prod: the two names
    /// resolve to the same box today, which is exactly what makes a wrong
    /// binding invisible until production splits off. The release-channel rule
    /// is that a component never hardcodes an API host.
    private static var warrenApiBaseURL: String { WarrenProductAnchors.current.apiURL }

    /// Fetches the signed multi-hop directory JSON over URLSession
    /// (transport only; the trust-chain verification happens Rust-side in
    /// the FFI). Returns nil on any non-200 / transport failure; the start
    /// path retries it, the refresh loop tries again on its next tick.
    ///
    /// The DUAL-STACK route (`/v2`) is asked for first: it is the only copy
    /// carrying each relay's second address family, and a device on an
    /// IPv6-only network has nothing to dial without it. A backend that
    /// predates the route answers 404 and the frozen `/v1` copy is used. It is
    /// a route rather than a field because that envelope is verified against a
    /// re-serialization of the parsed nodes, so an unknown field breaks the
    /// signature outright.
    private static func fetchMultihopDirectory() async -> String? {
        if let body = await fetchDirectory(atPath: "/v2/multihop/directory") {
            return body
        }
        return await fetchDirectory(atPath: "/v1/multihop/directory")
    }

    /// Fetches the signed exit list (`/v2/exits`), whose marks say which of
    /// the directory's exits serve. Verified Rust-side, like the directory.
    ///
    /// Never from the local HTTP cache: the API answers `max-age=60`, and a
    /// read a refusal asked for must see the drain that caused it, not the
    /// list of a minute ago. URLSession rather than the app's REST client,
    /// whose relay call hands back the list already projected for the location
    /// picker, not the signed body the engine verifies.
    private static func fetchExitList() async -> String? {
        await fetchDirectory(atPath: "/v2/exits", cachePolicy: .reloadIgnoringLocalCacheData)
    }

    private static func fetchDirectory(
        atPath path: String,
        cachePolicy: URLRequest.CachePolicy = .useProtocolCachePolicy
    ) async -> String? {
        guard let url = URL(string: "\(warrenApiBaseURL)\(path)") else {
            return nil
        }
        var request = URLRequest(url: url, cachePolicy: cachePolicy, timeoutInterval: 15)
        request.httpMethod = "GET"
        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
                return nil
            }
            return String(data: data, encoding: .utf8)
        } catch {
            return nil
        }
    }

    public func stopTunnel() async {
        directoryRefreshTask?.cancel()
        directoryRefreshTask = nil
        exitListReads.end()
        actor.stop()
        await actor.waitUntilDisconnected()
        // The user's stop, said apart from a restart (which leaves the engine
        // with no session for a moment too): the schedule drops what it had
        // pending, and a pin left for maintenance is the pin again.
        WarrenQuinnAdapter.exitListUserStopped()
        // Clear the flag synchronously instead of relying on the next
        // 2 s stats tick: iOS may kill the extension right after stop,
        // which would strand a stale `true` in the App Group container
        // and leave the main app's obfuscation indicator lit forever.
        if let suiteName = appGroupSuiteName, let defaults = UserDefaults(suiteName: suiteName) {
            defaults.set(false, forKey: WarrenAppGroupKey.obfuscationActive.rawValue)
            // Same stale-flag rationale for the NAT-PMP surface: the exit
            // frees the lease when the session closes, so a lingering
            // "open"+port would lie to the settings view on next launch.
            Self.clearNatPmpKeys(in: defaults)
            // Same rationale: a verdict describes the session that just
            // ended, and leaving it set would report the next tunnel as
            // already degraded before it has carried a packet.
            defaults.removeObject(forKey: WarrenAppGroupKey.pathHealth.rawValue)
            defaults.removeObject(forKey: WarrenAppGroupKey.outsidePinnedLocation.rawValue)
        }
    }

    public func sleep() async {
        actor.onSleep()
    }

    public func wake() {
        actor.onWake()
    }

    // MARK: - App Group event broadcasting

    /// Mirror a `WarrenTunnelEvent` into the App Group `UserDefaults`
    /// keys consumed by `WarrenAppGroupEvents` in the main-app process.
    /// Keys mirror those declared in
    /// `ios/WarrenVPN/View controllers/Tunnel/WarrenAppGroupEvents.swift`.
    private static func broadcastEvent(_ event: WarrenTunnelEvent, into defaults: UserDefaults?) {
        guard let defaults else { return }
        switch event {
        case .failover(let exit):
            defaults.set(exit, forKey: WarrenAppGroupKey.lastFailoverExit.rawValue)
            defaults.set(Date(), forKey: WarrenAppGroupKey.lastFailoverAt.rawValue)
        case .natPmpMapped(_, let externalPort, let lifetime):
            defaults.set(Int(externalPort), forKey: WarrenAppGroupKey.natPmpExternalPort.rawValue)
            defaults.set("open", forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
            // A grant answers whatever the last refusal said.
            defaults.removeObject(forKey: WarrenAppGroupKey.natPmpFailureReason.rawValue)
            defaults.removeObject(forKey: WarrenAppGroupKey.natPmpRateLimitedAt.rawValue)
            defaults.set(Date(), forKey: WarrenAppGroupKey.natPmpMappedAt.rawValue)
            defaults.set(Int(lifetime), forKey: WarrenAppGroupKey.natPmpLifetimeSeconds.rawValue)
        case .natPmpRenewed(let externalPort):
            // A renewal carries no lifetime on the Swift event surface;
            // keep the previously granted lifetime and just refresh the
            // grant timestamp so the countdown restarts.
            defaults.set(Int(externalPort), forKey: WarrenAppGroupKey.natPmpExternalPort.rawValue)
            defaults.set("open", forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
            defaults.set(Date(), forKey: WarrenAppGroupKey.natPmpMappedAt.rawValue)
        case .natPmpFailed(let reason):
            // The CATEGORY only, which is what tells a port conflict apart
            // from any other refusal and lets the screen offer a way out of
            // it. Never a raw error string and never identity material.
            defaults.set("failed", forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
            defaults.set(reason, forKey: WarrenAppGroupKey.natPmpFailureReason.rawValue)
            defaults.removeObject(forKey: WarrenAppGroupKey.natPmpExternalPort.rawValue)
        case .natPmpRateLimited(let retryAfter):
            // A window, not a failure: the request works again by itself, so
            // the screen counts down rather than reporting a breakage.
            defaults.set("rate-limited", forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
            defaults.set(Int(retryAfter), forKey: WarrenAppGroupKey.natPmpRetryAfterSeconds.rawValue)
            defaults.set(Date(), forKey: WarrenAppGroupKey.natPmpRateLimitedAt.rawValue)
        case .natPmpRefused(let refusal, let retryIn, let clockOffset):
            // Not a failure: the tunnel asks again on its own, and the screen
            // says what was refused and counts down to the next try.
            defaults.set("refused", forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
            defaults.set(refusal, forKey: WarrenAppGroupKey.natPmpRefusal.rawValue)
            if let clockOffset {
                defaults.set(Int(clockOffset), forKey: WarrenAppGroupKey.natPmpClockOffsetSeconds.rawValue)
            } else {
                defaults.removeObject(forKey: WarrenAppGroupKey.natPmpClockOffsetSeconds.rawValue)
            }
            defaults.set(Int(retryIn), forKey: WarrenAppGroupKey.natPmpRetryAfterSeconds.rawValue)
            defaults.set(Date(), forKey: WarrenAppGroupKey.natPmpRefusedAt.rawValue)
            defaults.removeObject(forKey: WarrenAppGroupKey.natPmpExternalPort.rawValue)
        case .banned(_, let lapsesAt):
            // The day the suspension ends, for the message the app shows.
            // Removed when unknown, so a previous ban's date is never shown
            // for this one.
            if let lapsesAt {
                defaults.set(lapsesAt, forKey: WarrenAppGroupKey.accountBanLapsesAt.rawValue)
            } else {
                defaults.removeObject(forKey: WarrenAppGroupKey.accountBanLapsesAt.rawValue)
            }
            Self.clearNatPmpKeys(in: defaults)
        case .disconnected, .unauthorized, .deviceLimit, .tokensRefused, .deviceRevoked, .noSessionToken,
            .clockSkew, .deviceRevocationUnconfirmed, .everyExitWithdrawn:
            // The mapping dies with the session (the exit frees the lease
            // and the refresh loop is torn down), so a stale "open" must
            // not survive into the next session or app launch. A refusal ends
            // the session just as surely as a teardown does.
            Self.clearNatPmpKeys(in: defaults)
        case .connected, .reconnecting:
            // Transient transitions surface via the actor's
            // observedStates AsyncStream, not via App Group keys.
            break
        }
    }

    /// Remove every NAT-PMP surface key. Called on disconnect and on
    /// tunnel stop so the main app never renders a mapping that no
    /// longer exists on the exit.
    private static func clearNatPmpKeys(in defaults: UserDefaults) {
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpExternalPort.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpStatus.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpMappedAt.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpLifetimeSeconds.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpFailureReason.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpRetryAfterSeconds.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpRateLimitedAt.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpRefusal.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpRefusedAt.rawValue)
        defaults.removeObject(forKey: WarrenAppGroupKey.natPmpClockOffsetSeconds.rawValue)
    }

    /// Mirror an exit-pubkey TOFU mismatch into the App Group `UserDefaults`
    /// keys consumed by `WarrenPubKeyWarningPresenter` in the main-app
    /// process. Writes the JSON payload + a timestamp for the freshness
    /// window. A nil `defaults` (unit tests) is a no-op.
    private static func broadcastPinMismatch(
        _ mismatch: WarrenPinMismatch,
        into defaults: UserDefaults?
    ) {
        guard let defaults else { return }
        guard let data = try? JSONEncoder().encode(mismatch),
              let json = String(data: data, encoding: .utf8)
        else {
            return
        }
        defaults.set(json, forKey: WarrenAppGroupKey.pinMismatch.rawValue)
        defaults.set(Date(), forKey: WarrenAppGroupKey.pinMismatchAt.rawValue)
    }
}

/// The relay selector of the extension, the same one the app runs, over the
/// relay cache the two share. Known only once `setUp` hands the cache over,
/// while the actor that calls it is built before.
private final class ExtensionRelaySelector: @unchecked Sendable {
    private struct NotReady: Error {}

    private let lock = NSLock()
    private var selector: RelaySelectorWrapper?

    func use(_ selector: RelaySelectorWrapper) {
        lock.withLock { self.selector = selector }
    }

    func select() throws -> SelectedRelays {
        guard let selector = lock.withLock({ self.selector }) else { throw NotReady() }
        let settings = (try? SettingsManager.readSettings()) ?? LatestTunnelSettings()
        return try selector.selectRelays(tunnelSettings: settings, connectionAttemptCount: 0)
    }
}

/// Gets the signed multi-hop directory a tunnel start needs: the engine
/// refuses to start without one.
struct MultihopDirectoryLoader: Sendable {
    var fetch: @Sendable () async -> String?
    /// Whether a directory verifies against the root pin and the rollback
    /// floor.
    var verify: @Sendable (String) -> Bool
    var readCache: @Sendable () -> String?
    var writeCache: @Sendable (String) -> Void
    /// Pauses between attempts, in nanoseconds.
    var retryDelays: [UInt64]
    var sleep: @Sendable (UInt64) async -> Void

    /// A fresh directory, retried over `retryDelays`; then the last one that
    /// verified, which the engine checks again (signature, expiry, rollback
    /// floor) before it uses it.
    func load() async -> String? {
        var pauses = retryDelays.makeIterator()
        while true {
            if let fresh = await fetch(), verify(fresh) {
                writeCache(fresh)
                return fresh
            }
            guard !Task.isCancelled, let pause = pauses.next() else { break }
            await sleep(pause)
        }
        return readCache().flatMap { verify($0) ? $0 : nil }
    }
}

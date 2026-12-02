//
//  WarrenQuinnAdapter.swift
//  WarrenRustRuntime
//
//  Created by Warren on 2026-05-21.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Swift facade over the `warren_tunnel_ffi` Rust exports
//  (`warren-ios/src/warren_tunnel_ffi.rs`).
//
//  Bridges `NEPacketTunnelFlow` to the Rust-managed `IosTun` via two
//  channels:
//    - **inbound** : a Swift `Task` loops on `readPackets` and calls
//      `warren_tunnel_inject_inbound_packet` per packet.
//    - **outbound** : a C function pointer registered with
//      `warren_tunnel_set_outbound_callback`. Rust calls it from its
//      dispatcher task ; Swift forwards each packet to
//      `packetFlow.writePackets`.
//
//  The Quinn handshake / pump itself runs Rust-side ; this file is
//  the Swift transport plumbing required for that step.
//

import Foundation
@preconcurrency import NetworkExtension
import WarrenRustRuntimeProxy

/// Configuration passed to `WarrenQuinnAdapter.start(config:)`.
/// Mirrors `warren-tunnel::WarrenTunnelParameters` Rust struct.
public struct WarrenTunnelConfig: Sendable {
    /// 32-byte Ed25519 public key of the exit relay.
    public let exitPubkey: Data
    /// "IP:port" of the exit relay.
    public let exitEndpoint: String
    /// The 32-byte wallet seed (`WarrenWallet.seed`). The tunnel derives
    /// from it the node key it signs with and the blinding key of the
    /// wallet's anonymous session tokens.
    public let walletSigningKey: Data
    /// Optional multi-hop entry relay configuration. When nil, the tunnel
    /// is single-hop directly to `exitEndpoint`.
    public let multiHopRelay: WarrenRelayConfig?
    /// Optional DAITA defensive shaping spec. When nil, DAITA is off
    /// (the default).
    public let daitaSpec: WarrenDaitaSpec?
    /// Enables NAT-PMP port mapping request through the tunnel after
    /// the Quinn connection is established.
    public let natPmpEnabled: Bool
    /// The mapping the session asks the exit for: 0 lets it pick (and
    /// carries the last granted port over across an exit change), a pin is
    /// honour-or-error there.
    public let natPmpExternalPort: UInt16
    public let natPmpIsTcp: Bool
    /// 0 asks for the engine's default hour.
    public let natPmpLifetimeSeconds: UInt32
    /// CIDRs to bypass the tunnel routing (`--bypass-cidr`).
    public let bypassCidrs: [String]
    /// Signed multi-hop directory JSON (fetched from
    /// `GET {api}/v1/multihop/directory`). When non-nil the tunnel rides
    /// the multi-hop wire protocol (the production fleet is multi-hop
    /// only); the FFI verifies it against the baked root pin and selects a
    /// circuit. When nil the FFI falls back to the legacy single-hop path
    /// (dev / loopback only).
    public let multihopDirectoryJSON: String?
    /// `true` selects a 2-hop circuit (entry != exit, country diverse);
    /// `false` a 1-hop circuit collapsed onto one node. Ignored when
    /// `multihopDirectoryJSON` is nil.
    public let multihopTwoHop: Bool
    /// Require the post-quantum seal (the quantum-resistant tunnel setting):
    /// an exit offering no signed ML-KEM key fails the connect instead of
    /// sealing classically.
    public let requirePostQuantum: Bool
    /// Optional ISO 3166-1 alpha-2 entry-country hint (empty = any).
    public let multihopEntryCountry: String
    /// Optional ISO 3166-1 alpha-2 exit-country hint (empty = any).
    public let multihopExitCountry: String
    /// Path to the App Group file persisting the multi-hop directory
    /// anti-rollback high-water mark. When nil the FFI keeps the rollback
    /// gate per-connect only (no cross-connect persistence).
    public let multihopGenerationStatePath: String?
    /// Path to the App Group file persisting the exit-pubkey TOFU pin
    /// table. When non-nil the FFI enforces the pin and fails the
    /// connection closed on a mismatch (the mismatch is then queryable via
    /// [`WarrenQuinnAdapter.takePinMismatch`]). When nil pinning is off.
    public let pinStorePath: String?

    public init(
        exitPubkey: Data,
        exitEndpoint: String,
        walletSigningKey: Data,
        multiHopRelay: WarrenRelayConfig? = nil,
        daitaSpec: WarrenDaitaSpec? = nil,
        natPmpEnabled: Bool = false,
        natPmpExternalPort: UInt16 = 0,
        natPmpIsTcp: Bool = false,
        natPmpLifetimeSeconds: UInt32 = 0,
        bypassCidrs: [String] = [],
        multihopDirectoryJSON: String? = nil,
        multihopTwoHop: Bool = false,
        requirePostQuantum: Bool = false,
        multihopEntryCountry: String = "",
        multihopExitCountry: String = "",
        multihopGenerationStatePath: String? = nil,
        pinStorePath: String? = nil
    ) {
        self.exitPubkey = exitPubkey
        self.exitEndpoint = exitEndpoint
        self.walletSigningKey = walletSigningKey
        self.multiHopRelay = multiHopRelay
        self.daitaSpec = daitaSpec
        self.natPmpEnabled = natPmpEnabled
        self.natPmpExternalPort = natPmpExternalPort
        self.natPmpIsTcp = natPmpIsTcp
        self.natPmpLifetimeSeconds = natPmpLifetimeSeconds
        self.bypassCidrs = bypassCidrs
        self.multihopDirectoryJSON = multihopDirectoryJSON
        self.multihopTwoHop = multihopTwoHop
        self.requirePostQuantum = requirePostQuantum
        self.multihopEntryCountry = multihopEntryCountry
        self.multihopExitCountry = multihopExitCountry
        self.multihopGenerationStatePath = multihopGenerationStatePath
        self.pinStorePath = pinStorePath
    }
}

/// Details of the last exit-pubkey TOFU mismatch recorded by the tunnel.
/// Decoded from the JSON returned by `warren_tunnel_take_pin_mismatch`.
/// Mirrors the desktop `WarrenPubkeyMismatch` daemon-rpc type. All hex
/// fields are lowercase 64-char Ed25519 representations.
public struct WarrenPinMismatch: Codable, Equatable, Sendable {
    /// Hex exit identifier the mismatch was observed for.
    public let exitId: String
    /// Hex of the pubkey the exit served on this connect (the new key).
    public let observed: String
    /// Hex of the pubkey previously pinned for `exitId`.
    public let pinned: String
    /// ISO 3166-1 alpha-2 country code of the exit, or "" when unknown.
    public let country: String

    // The Rust FFI emits snake_case keys (`exit_id`); the other three
    // already match. Encoding round-trips through the same keys so the
    // App Group payload the extension writes decodes in the main app.
    private enum CodingKeys: String, CodingKey {
        case exitId = "exit_id"
        case observed
        case pinned
        case country
    }

    public init(exitId: String, observed: String, pinned: String, country: String) {
        self.exitId = exitId
        self.observed = observed
        self.pinned = pinned
        self.country = country
    }
}

/// Multi-hop entry relay config. Used when the user wants traffic
/// routed through an entry relay before reaching the exit
/// (HPKE handshake initiated by `warren-multihop::MultiHopClient`).
public struct WarrenRelayConfig: Sendable {
    public let pubkey: Data  // 32 bytes Ed25519
    public let endpoint: String  // "IP:port"
    public let countryCode: String  // ISO 3166-1 alpha-2, e.g. "SE"

    public init(pubkey: Data, endpoint: String, countryCode: String) {
        self.pubkey = pubkey
        self.endpoint = endpoint
        self.countryCode = countryCode
    }
}

/// DAITA defensive shaping spec carried in `SetupAck.daita_spec`.
public struct WarrenDaitaSpec: Sendable {
    public let machineSeedHex: String  // 32-byte hex Maybenot machine seed
    public let padding: UInt32  // padding budget in packets/sec

    public init(machineSeedHex: String, padding: UInt32) {
        self.machineSeedHex = machineSeedHex
        self.padding = padding
    }
}

/// Status reported by `WarrenQuinnAdapter.status()`.
public struct WarrenTunnelStatus: Sendable {
    public enum State: Sendable {
        case disconnected
        case connecting
        case connected
        case reconnecting
        case failed(String)
    }
    public let state: State
    public let bytesIn: UInt64
    public let bytesOut: UInt64
    /// Seconds since the current connection was established. `nil` when
    /// `state != .connected`.
    public let connectedDurationSeconds: UInt64?
    /// Cumulative failover count this session.
    public let failoverCount: UInt32
}

/// Events broadcast by the adapter through the user-supplied callback.
/// Consumers should mirror these into App Group `UserDefaults` so the
/// main app can react (e.g. failover banner, NAT-PMP port display).
public enum WarrenTunnelEvent: Sendable {
    case connected
    case disconnected
    /// The exit refused the session on policy grounds. Distinct from
    /// `disconnected`, which is what a refusal used to arrive as, leaving the
    /// app to report a tunnel that simply went down with no reason.
    case unauthorized
    /// The wallet is banned: the auth-failed `reason`,
    /// opening on its `[BANNED*]` token, and when the ban lapses, `nil` when
    /// the source did not say. Terminal like `unauthorized`.
    case banned(reason: String, lapsesAt: Date?)
    /// The account already uses its maximum number of simultaneous devices:
    /// every session token of the wallet is held by its other devices, or the
    /// exit refused another wallet-signed session past the cap. Terminal like
    /// `unauthorized`, until one of them disconnects.
    case deviceLimit
    /// The exit refused every session token without saying why. Terminal like
    /// `unauthorized`: the device limit when the subscription is known to be
    /// active, an expiry otherwise.
    case tokensRefused
    /// This device was revoked from another device of the account:
    /// its token refresh stopped and its device
    /// identity is forgotten. Terminal; the app shows its revoked screen.
    case deviceRevoked
    /// No session token the exit admits, for another reason than the device
    /// limit: the screens offer the account's devices on it.
    case noSessionToken
    /// Two different exits refused this device's time on the dated session
    /// setup. Terminal; the app asks for automatic date and time.
    case clockSkew
    /// The API refused this device as revoked without the account wallet's
    /// signature over that. Terminal; the app keeps the wallet and says so.
    case deviceRevocationUnconfirmed
    /// The signed exit list withdraws every usable exit, in the pinned
    /// location and outside it: the tunnel dials nothing. Not terminal: a
    /// later read of the list that serves an exit selects the session again.
    case everyExitWithdrawn
    case reconnecting
    case failover(toExit: String)
    case natPmpMapped(internalPort: UInt16, externalPort: UInt16, lifetime: UInt32)
    case natPmpRenewed(externalPort: UInt16)
    case natPmpFailed(reason: String)
    /// The exit is refusing new allocations for `retryAfter` seconds. A
    /// class of its own, not a failure: the request will work again on its
    /// own, and the screen can say when.
    case natPmpRateLimited(retryAfter: UInt32)
    /// The exit refused the mapping as not authorized and the tunnel asks
    /// again on its own in `retryIn` seconds. `refusal` is `no_entitlement`,
    /// `entitlement_refused` or `clock_skew`; with `clock_skew`,
    /// `clockOffset` is the servers' clock minus the device's in seconds,
    /// when the refusal said.
    case natPmpRefused(refusal: String, retryIn: UInt32, clockOffset: Int64?)
}

/// What an auth-failed reason says about a ban, read off
/// its leading `[TOKEN]`, the form `warren_standing::Ban::auth_failed_reason`
/// writes and the desktop and Android read.
public enum WarrenBanReason: Equatable, Sendable {
    /// Banned for port-forwarding abuse.
    case portForwarding
    /// Banned for any other reason.
    case other

    /// The ban `reason` names, `nil` when it names none.
    public static func of(authFailedReason reason: String) -> WarrenBanReason? {
        if reason.hasPrefix("[BANNED_PORT_FORWARDING]") { return .portForwarding }
        if reason.hasPrefix("[BANNED]") { return .other }
        return nil
    }
}

/// What a read of the signed exit list means for the running session.
public enum WarrenExitListVerdict: Sendable, Equatable {
    /// The session carries on.
    case keep
    /// The list withdraws a node of the circuit in use, or serves the pin of
    /// a session that was waiting for one: restart the session so the engine
    /// selects again.
    case selectAgain

    /// The verdict a `warren_tunnel_offer_exit_list` or
    /// `warren_tunnel_exit_list_read_failed` return code carries. A failure
    /// code keeps the session: a read that went wrong is no reason to drop it.
    public init(code: Int32) {
        self = code == EXIT_LIST_SELECT_AGAIN ? .selectAgain : .keep
    }
}

/// Reads the signed exit list when the engine's schedule asks for it, and
/// restarts the session when the list changes what it may dial. The engine
/// decides both; this only carries the read, over URLSession like the
/// directory's.
public struct WarrenExitListReader: Sendable {
    /// Whether the engine's schedule asks for a read now.
    var due: @Sendable () -> Bool
    /// The signed body, `nil` when the read failed.
    var fetch: @Sendable () async -> String?
    var offer: @Sendable (String) async -> WarrenExitListVerdict
    var failed: @Sendable () async -> WarrenExitListVerdict
    /// Restarts the session so the engine selects again.
    var selectAgain: @Sendable () -> Void
    /// Whether the session this reader serves is still the one the user
    /// wants: false once the tunnel stopped, even if it started again.
    var isCurrent: @Sendable () -> Bool

    public init(
        due: @escaping @Sendable () -> Bool,
        fetch: @escaping @Sendable () async -> String?,
        offer: @escaping @Sendable (String) async -> WarrenExitListVerdict,
        failed: @escaping @Sendable () async -> WarrenExitListVerdict,
        selectAgain: @escaping @Sendable () -> Void,
        isCurrent: @escaping @Sendable () -> Bool
    ) {
        self.due = due
        self.fetch = fetch
        self.offer = offer
        self.failed = failed
        self.selectAgain = selectAgain
        self.isCurrent = isCurrent
    }

    /// Whether the engine's schedule asks for a read now.
    public func readDue() -> Bool {
        due()
    }

    /// One tick of the schedule: a read when one is due.
    public func tick() async {
        guard readDue() else { return }
        await read()
    }

    /// One read: its body handed to the engine (or its failure reported),
    /// and a restart when the engine says the session must be selected again.
    public func read() async {
        let body = await fetch()
        // The answer of a read that outlived its session belongs to none: it
        // is not credited to the next session's read, and restarts nothing.
        guard !Task.isCancelled, isCurrent() else { return }
        let verdict = if let body { await offer(body) } else { await failed() }
        if verdict == .selectAgain, isCurrent() {
            selectAgain()
        }
    }
}

/// The extension's HTTP session for requests that leave outside the tunnel:
/// every one connects to an address resolved before the tunnel's network
/// settings applied (`warren_outside_tunnel` in warren-ios), never to one the
/// tunnel's resolver could have answered, with the host's own TLS identity.
public struct WarrenOutsideTunnelSession: Sendable {
    public init() {}

    /// Looks the API host and `extraHosts` up in both address families and
    /// freezes the answers, beside `bakedAPIEndpoints` (the build's API
    /// endpoints, `address:port`) and the addresses a handshake proved in
    /// earlier sessions. Call it right before applying the tunnel's network
    /// settings, off the main thread: it may block on the system resolver,
    /// for 3 seconds at most.
    public static func pinBeforeTunnel(
        stateDirectory: String?, extraHosts: [String], bakedAPIEndpoints: [String]
    ) {
        let extra = extraHosts.joined(separator: "\n")
        let baked = bakedAPIEndpoints.joined(separator: "\n")
        withOptionalCString(stateDirectory) { dir in
            extra.withCString { hosts in
                baked.withCString { endpoints in
                    warren_outside_pin_before_tunnel(dir, hosts, endpoints)
                }
            }
        }
    }

    /// GETs `request`'s URL; any other method is refused unsent. Cancelling
    /// the calling task ends the request on the network at once.
    public func data(for request: URLRequest) async throws -> (Data, URLResponse) {
        guard let url = request.url, (request.httpMethod ?? "GET") == "GET" else {
            throw URLError(.unsupportedURL)
        }
        let token = WarrenOutsideCancelToken()
        let (status, body) = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                DispatchQueue.global(qos: .utility).async {
                    var status: Int32 = 0
                    let raw = url.absoluteString.withCString {
                        warren_outside_get($0, token.pointer, &status)
                    }
                    let body = raw.map { String(cString: $0) }
                    warren_outside_get_free(raw)
                    token.free()
                    continuation.resume(returning: (status, body))
                }
            }
        } onCancel: {
            token.cancel()
        }
        try Task.checkCancellation()
        guard status != 0, let body,
            let response = HTTPURLResponse(
                url: url, statusCode: Int(status), httpVersion: nil, headerFields: nil)
        else {
            throw URLError(.cannotConnectToHost)
        }
        return (Data(body.utf8), response)
    }

    private static func withOptionalCString<R>(
        _ string: String?, _ body: (UnsafePointer<CChar>?) -> R
    ) -> R {
        guard let string else { return body(nil) }
        return string.withCString { body($0) }
    }
}

/// The Rust token that cancels one outside GET. Cancel and free take the
/// same lock, so a cancel never reaches a freed token.
private final class WarrenOutsideCancelToken: @unchecked Sendable {
    private let lock = NSLock()
    private var raw: OpaquePointer? = warren_outside_cancel_new()

    /// The token, for the GET it is made for.
    var pointer: OpaquePointer? { lock.withLock { raw } }

    func cancel() {
        lock.withLock {
            if let raw { warren_outside_cancel(raw) }
        }
    }

    /// Once the GET returned.
    func free() {
        lock.withLock {
            if let raw { warren_outside_cancel_free(raw) }
            raw = nil
        }
    }

    deinit { free() }
}

/// Hands each tunnel session its own exit list reader, so a read that
/// outlives its session (the user stopped the tunnel while it was on the
/// network) is told so and reaches nothing.
public final class WarrenExitListReadSlot: @unchecked Sendable {
    private let lock = NSLock()
    private var generation: UInt64 = 0
    private var reader: WarrenExitListReader?
    private var running: Task<Void, Never>?
    private let sessionEnded: @Sendable () -> Void

    /// `sessionEnded` runs at each `end()`, after the running read is
    /// cancelled.
    public init(sessionEnded: @escaping @Sendable () -> Void = {}) {
        self.sessionEnded = sessionEnded
    }

    /// Starts a read when the engine's schedule asks for one and none of this
    /// session is running. The read is cancelled when the session ends.
    public func readIfDue() {
        guard let reader = current(), reader.readDue() else { return }
        lock.withLock {
            guard running == nil, self.reader != nil else { return }
            let session = generation
            running = Task.detached(priority: .utility) { [weak self] in
                await reader.read()
                guard let self else { return }
                // A read of an ended session finishing late must not untrack
                // the read of the session after it.
                self.lock.withLock {
                    if self.generation == session { self.running = nil }
                }
            }
        }
    }

    /// A new session: `make` builds its reader from the test of its
    /// currency.
    public func begin(
        _ make: (_ isCurrent: @escaping @Sendable () -> Bool) -> WarrenExitListReader
    ) {
        let session = lock.withLock {
            generation &+= 1
            return generation
        }
        let made = make { [weak self] in
            guard let self else { return false }
            return self.lock.withLock { self.generation == session && self.reader != nil }
        }
        lock.withLock {
            if generation == session { reader = made }
        }
    }

    /// The session ended.
    public func end() {
        let stopped = lock.withLock {
            generation &+= 1
            reader = nil
            let stopped = running
            running = nil
            return stopped
        }
        stopped?.cancel()
        sessionEnded()
    }

    /// The reader of the current session, if any.
    public func current() -> WarrenExitListReader? {
        lock.withLock { reader }
    }
}

/// What the goodput prober makes of the live datapath.
///
/// The supervisor's dead-path watches see QUIC keep-alives, so none of them
/// can see the class where the transport stays up while nothing crosses the
/// datapath. This is the one signal that can, and until it was read the app
/// said "You are protected" over a tunnel carrying nothing.
public enum WarrenPathHealth: Int32, Sendable, Equatable {
    /// Paired probes deliver at both size classes.
    case healthy = 0
    /// Large probes are lost while small ones survive: a size-selective
    /// blackhole. Bulk transfers are dead even though the tunnel is up.
    case degradedLarge = 1
    /// Both sizes are lost while the session stays up: the exit is not
    /// forwarding.
    case degradedBoth = 2
}

/// Exit-allocated IPv4 surfaced by the multi-hop circuit after its
/// setup-stream returns an `IpAssign`. The consumer re-applies the tunnel
/// network settings so the TUN source IP matches what the exit expects
/// (the iOS analog of the daemon's `RealTun::reassign_ipv4`).
public struct WarrenTunnelIpAssign: Sendable {
    /// Dotted-decimal exit-allocated IPv4 (e.g. "10.66.0.2").
    public let ipv4: String
    /// Subnet prefix length for the allocated address.
    public let prefixLength: Int
    /// Dotted-decimal exit-side gateway IPv4.
    public let gatewayIPv4: String
}

/// Errors emitted by `WarrenQuinnAdapter`.
public enum WarrenQuinnAdapterError: Error {
    /// The adapter was never started (`start(config:)` not called).
    case notStarted
    /// `start(config:)` was called twice without intervening `stop()`.
    case alreadyStarted
    /// FFI `warren_tunnel_start` returned a null handle (runtime alloc
    /// failure, invalid parameters, or `tunnel` feature disabled at
    /// build time).
    case ffiStartFailed
    /// FFI returned a non-zero return code from one of the entry
    /// points. Wraps the raw `c_int` for diagnostics.
    case ffi(Int32)
    /// A fixed-size key field had the wrong length. Marshalling refuses to
    /// silently truncate or zero-pad crypto key material, which would
    /// produce a wrong identity with no error.
    case invalidKeyLength(field: String, expected: Int, actual: Int)
}

/// High-level Swift facade over the warren-tunnel / warren-ios FFI.
///
/// Replaces the upstream Mullvad `WgAdapter` (WireGuardKit wrapper)
/// with a Quinn-based implementation backed by `warren-tunnel`.
///
/// The adapter is a `final class` (not an `actor`) because the Rust
/// outbound callback fires from a non-Swift thread and would otherwise
/// require an `await` hop per packet ; the synchronous class lets us
/// forward outbound packets to `packetFlow.writePackets` immediately,
/// from any thread (`NEPacketTunnelFlow.writePackets` is thread-safe).
/// Internal mutable state is guarded by an `NSLock`.
/// The slice of `WarrenQuinnAdapter` that `WarrenQuinnActor` drives.
/// Extracted as a protocol so the actor can be unit-tested against a mock
/// without standing up the real Rust FFI tunnel.
public protocol WarrenQuinnAdapting: AnyObject {
    func start(config: WarrenTunnelConfig) throws
    func stop()
    func reconnect()
    func pause()
    func resume()
    /// Whether the live session is sealed with the hybrid post-quantum KEM.
    /// False while no session is up.
    var isPostQuantumSealed: Bool { get }
}

/// Owns the tunnel's FFI handle so that a stop never frees it under a call
/// still using it: `warren_tunnel_stop` drops the Rust handle, and a call
/// that copied the pointer before the stop and entered Rust after it read
/// freed memory, which ends the extension and the VPN with it.
///
/// A short call that fires no event synchronously runs with the handle under
/// `lock`, which the data path (the inbound pump) takes once per batch. A
/// call that may fire the event callback synchronously (`reconnect`,
/// `resume`) cannot hold `lock` across it: the callback takes `lock` itself
/// (`takePinMismatch` on a disconnect) while Rust holds the callback slot the
/// call waits for. Neither should a long call (judging an exit list), which
/// would stall the data path. Those run apart, under `apartLock`, and so does
/// the free, which therefore still waits for them.
final class TunnelHandleCell<Handle>: @unchecked Sendable {
    private let lock = NSLock()
    private let apartLock = NSLock()
    private var handle: Handle?

    /// Whether no handle is held.
    var isEmpty: Bool { lock.withLock { handle == nil } }

    func set(_ newHandle: Handle) {
        lock.withLock { handle = newHandle }
    }

    /// Runs `body` with the live handle (`nil` when none). For a call that
    /// fires no event synchronously.
    func withHandle<Result>(_ body: (Handle?) -> Result) -> Result {
        lock.withLock { body(handle) }
    }

    /// Runs `body` with the live handle (`nil` when none), apart from the
    /// data path: for a call that may fire the event callback synchronously,
    /// or that takes long.
    func withHandleApart<Result>(_ body: (Handle?) -> Result) -> Result {
        apartLock.withLock { body(lock.withLock { handle }) }
    }

    /// Takes the handle out and frees it with `free` once no call holds it.
    /// The free runs outside `lock`: it waits for an event callback in flight,
    /// which may take `lock`.
    func take(free: (Handle) -> Void) {
        apartLock.withLock {
            let old = lock.withLock {
                let old = handle
                handle = nil
                return old
            }
            if let old { free(old) }
        }
    }
}

public final class WarrenQuinnAdapter: @unchecked Sendable, WarrenQuinnAdapting {
    // `fileprivate` (not `private`) so the file-level @convention(c)
    // callbacks below can access these via the Unmanaged self-ref
    // recovered from the FFI context pointer.
    fileprivate let packetFlow: NEPacketTunnelFlow
    fileprivate let eventCallback: @Sendable (WarrenTunnelEvent) -> Void
    /// Fired when the multi-hop circuit reports a fresh exit-allocated
    /// IPv4. Nil on the single-hop dev path (and in unit tests), where no
    /// reassign ever happens.
    fileprivate let ipAssignCallback: (@Sendable (WarrenTunnelIpAssign) -> Void)?

    private let lock = NSLock()
    /// The FFI handle; every call into Rust goes through it.
    private let handle = TunnelHandleCell<OpaquePointer>()
    private var inboundTask: Task<Void, Never>?
    /// Retained `Unmanaged` reference used as the FFI callback context.
    /// Released on `stop()` so the adapter can be deinit-ed.
    private var ffiContextRetain: Unmanaged<WarrenQuinnAdapter>?

    /// Reports a network path change to the Rust migration watchdog, which
    /// rebinds the live QUIC endpoint onto the new interface and revalidates
    /// the path in about one RTT, instead of paying a full handshake. When the
    /// path cannot be revalidated the watchdog escalates to the reconnect the
    /// state machine already drives, so this front-runs that path rather than
    /// replacing it.
    ///
    /// Static and handle-free because the caller is the extension-wide
    /// `NWPathMonitor` observer, which holds no tunnel: a packet-tunnel
    /// extension runs exactly one tunnel at a time. A no-op when none is
    /// running, and cheap enough to call on every path update (the watchdog
    /// coalesces a handover's burst into one verification).
    public static func notifyPathChange() {
        warren_tunnel_notify_path_change()
    }

    public init(
        packetFlow: NEPacketTunnelFlow,
        eventCallback: @escaping @Sendable (WarrenTunnelEvent) -> Void,
        ipAssignCallback: (@Sendable (WarrenTunnelIpAssign) -> Void)? = nil
    ) {
        self.packetFlow = packetFlow
        self.eventCallback = eventCallback
        self.ipAssignCallback = ipAssignCallback
    }

    deinit {
        // Defensive: if `stop()` was never called, release the FFI
        // handle here. The retained `Unmanaged` self-reference is
        // released by `stop()` ; if we hit this path it means a leak
        // already happened upstream, so just clean what we can.
        handle.take { warren_tunnel_stop(rawTunnelHandle($0)) }
    }

    /// Starts the Warren Quinn tunnel with the given configuration.
    /// Marshals `config` to the FFI struct, registers the outbound
    /// callback (Rust → `packetFlow.writePackets`) and starts the
    /// inbound `readPackets` loop.
    ///
    /// - Throws: `WarrenQuinnAdapterError.alreadyStarted` if a previous
    ///   `start(config:)` is still active (call `stop()` first), or
    ///   `WarrenQuinnAdapterError.ffiStartFailed` if `warren_tunnel_start`
    ///   returns null (runtime alloc failure or `tunnel` feature off).
    public func start(config: WarrenTunnelConfig) throws {
        lock.lock()
        defer { lock.unlock() }
        guard handle.isEmpty else { throw WarrenQuinnAdapterError.alreadyStarted }

        let newHandle = try Self.callTunnelStart(config: config)
        let retainedSelf = Unmanaged.passRetained(self)

        let outboundStatus = warren_tunnel_set_outbound_callback(
            tunnelHandle(newHandle),
            outboundCallback,
            retainedSelf.toOpaque()
        )
        guard outboundStatus == 0 else {
            warren_tunnel_stop(tunnelHandle(newHandle))
            retainedSelf.release()
            throw WarrenQuinnAdapterError.ffi(outboundStatus)
        }

        // Same retained self-pointer is used as the event-callback
        // context. The two callbacks share lifecycle ; both are
        // dropped together when the Rust-side Box is released by
        // `warren_tunnel_stop`.
        let eventStatus = warren_tunnel_set_event_callback(
            tunnelHandle(newHandle),
            eventCallbackBridge,
            retainedSelf.toOpaque()
        )
        guard eventStatus == 0 else {
            warren_tunnel_stop(tunnelHandle(newHandle))
            retainedSelf.release()
            throw WarrenQuinnAdapterError.ffi(eventStatus)
        }

        // Exit-allocated IP callback. Registered only when a consumer
        // wants reassign notifications (the multi-hop path). The bridge
        // recovers the same retained self-ref; a missing closure is a
        // no-op inside the bridge, so an FFI failure here is non-fatal.
        if ipAssignCallback != nil {
            let ipAssignStatus = warren_tunnel_set_ip_assign_callback(
                tunnelHandle(newHandle),
                ipAssignCallbackBridge,
                retainedSelf.toOpaque()
            )
            guard ipAssignStatus == 0 else {
                warren_tunnel_stop(tunnelHandle(newHandle))
                retainedSelf.release()
                throw WarrenQuinnAdapterError.ffi(ipAssignStatus)
            }
        }

        handle.set(newHandle)
        ffiContextRetain = retainedSelf
        inboundTask = Task { [weak self] in
            await self?.inboundPumpLoop()
        }
    }

    /// Stops the tunnel and releases all resources. Idempotent.
    public func stop() {
        lock.lock()
        let oldTask = inboundTask
        let oldRetain = ffiContextRetain
        inboundTask = nil
        ffiContextRetain = nil
        lock.unlock()

        oldTask?.cancel()
        // `warren_tunnel_stop` drops the Rust-side handle which includes the
        // outbound dispatcher task; no late call into the C callback can fire
        // after this point because the dispatcher's mpsc receiver gets
        // dropped. The cell runs it once no call holds the handle.
        handle.take { warren_tunnel_stop(rawTunnelHandle($0)) }
        oldRetain?.release()
    }

    /// Triggers a tunnel reconnect (e.g. on Wi-Fi <-> cellular handover).
    /// Returns silently when the tunnel is currently disconnected
    /// (reconnect makes no sense in that state).
    public func reconnect() {
        handle.withHandleApart { h in
            guard let h else { return }
            _ = warren_tunnel_reconnect(rawTunnelHandle(h))
        }
    }

    /// Pauses the inbound pump without tearing down the Quinn
    /// connection. Use on iOS `sleep()` to comply with NetworkExtension
    /// background time budgets. Resume via [`resume()`]. Idempotent.
    public func pause() {
        handle.withHandle { h in
            guard let h else { return }
            _ = warren_tunnel_pause(rawTunnelHandle(h))
        }
    }

    /// Resumes the inbound pump after [`pause()`]. Idempotent.
    public func resume() {
        handle.withHandleApart { h in
            guard let h else { return }
            _ = warren_tunnel_resume(rawTunnelHandle(h))
        }
    }

    /// Whether to read the signed exit list now: a refusal, a connect, an
    /// outage, an aged list or the way back to a pin asked for it. A `true`
    /// is answered with [`offerExitList(_:)`] or [`exitListReadFailed()`].
    public func exitListReadDue() -> Bool {
        handle.withHandle { h in warren_tunnel_exit_list_read_due(h.map(rawTunnelHandle)) }
    }

    /// Whether a provider stop with `reason` ends the way back to a pin left
    /// for maintenance: only a stop the user asked for, which includes turning
    /// on another VPN (`superceded`) and disabling the provider. A stop the
    /// system made (sleep, a network change, an on-demand restart to come)
    /// keeps it, so the next start still waits for the hold.
    public static func stopEndsTheWayBack(_ reason: NEProviderStopReason) -> Bool {
        switch reason {
        case .userInitiated, .configurationDisabled, .configurationRemoved, .superceded,
            .providerDisabled:
            true
        default:
            false
        }
    }

    /// The provider stopped with `reason`: when the user asked for it, the
    /// engine's schedule of exit list reads drops what it had pending, and a
    /// pin left for maintenance is the pin again at the next connect.
    public static func exitListStopped(reason: NEProviderStopReason) {
        if stopEndsTheWayBack(reason) {
            warren_tunnel_exit_list_user_stopped()
        }
    }

    /// The tunnel session ended, for any reason: the engine drops the exit
    /// list read it had out, so the next session's first read is not held
    /// back waiting for an answer that will not come.
    public static func exitListSessionEnded() {
        warren_exit_list_session_ended()
    }

    /// Hands the engine the signed exit list body just read. The list is
    /// verified and held without the handle (no session is needed for that,
    /// and the data path is not held while it runs); only the verdict on the
    /// session runs with it, apart from the data path.
    public func offerExitList(_ body: String) -> WarrenExitListVerdict {
        body.withCString { _ = warren_exit_list_answered($0) }
        return verdictOnExitList()
    }

    /// Reports that the read of the signed exit list failed.
    public func exitListReadFailed() -> WarrenExitListVerdict {
        _ = warren_exit_list_answered(nil)
        return verdictOnExitList()
    }

    private func verdictOnExitList() -> WarrenExitListVerdict {
        let code = handle.withHandleApart { h in
            warren_tunnel_exit_list_verdict(h.map(rawTunnelHandle))
        }
        return WarrenExitListVerdict(code: code)
    }

    /// Whether the session runs outside the location the user pinned, because
    /// the signed exit list withdraws every usable exit there. One relaxed
    /// atomic load on the Rust side.
    public static func offPin() -> Bool {
        warren_tunnel_off_pin()
    }

    /// Whether the exit granted a DAITA machine for the live session.
    ///
    /// The setting says what was asked for; this says what is running. False
    /// while no session is up, so a build with no tunnel can never claim the
    /// defense. One relaxed atomic load on the Rust side.
    public static func daitaActive() -> Bool {
        warren_tunnel_daita_active()
    }

    /// The seal of the live session, followed by the engine through every
    /// move between exits: the setting only says whether a classical seal is
    /// refused. One relaxed atomic load on the Rust side.
    public var isPostQuantumSealed: Bool {
        warren_tunnel_post_quantum_sealed()
    }

    /// What the goodput prober makes of the live datapath. Healthy while no
    /// session is running and reset when one ends, so a stale verdict can
    /// never describe a tunnel that no longer exists. One relaxed atomic load
    /// on the Rust side; safe to call from any thread.
    public static func pathHealth() -> WarrenPathHealth {
        WarrenPathHealth(rawValue: warren_tunnel_path_health()) ?? .healthy
    }

    /// Returns the current tunnel status. Reads from atomic counters
    /// on the Rust side ; safe to call from any thread.
    public func status() -> WarrenTunnelStatus {
        var statusC = WarrenTunnelStatusC(
            state: Disconnected,
            bytes_in: 0,
            bytes_out: 0,
            connected_duration_seconds: 0,
            failover_count: 0
        )
        handle.withHandle { h in
            if let h {
                _ = warren_tunnel_status(rawTunnelHandle(h), &statusC)
            }
        }
        let mappedState: WarrenTunnelStatus.State
        switch statusC.state {
        case Connecting: mappedState = .connecting
        case Connected: mappedState = .connected
        case Reconnecting: mappedState = .reconnecting
        case Failed: mappedState = .failed("ffi-reported failure")
        // Named rather than swallowed by the default arm below, which is what
        // turned a policy refusal into a plain disconnect.
        case Unauthorized: mappedState = .failed("subscription expired")
        case Banned: mappedState = .failed("account banned")
        case DeviceLimit: mappedState = .failed("device limit")
        case TokensRefused: mappedState = .failed("session tokens refused")
        case DeviceRevoked: mappedState = .failed("device revoked")
        case NoSessionToken: mappedState = .failed("no session token")
        case ClockSkew: mappedState = .failed("device clock refused")
        case DeviceRevocationUnconfirmed: mappedState = .failed("device revocation unconfirmed")
        default: mappedState = .disconnected
        }
        let connectedDuration: UInt64? =
            statusC.state == Connected && statusC.connected_duration_seconds > 0
            ? statusC.connected_duration_seconds : nil
        return WarrenTunnelStatus(
            state: mappedState,
            bytesIn: statusC.bytes_in,
            bytesOut: statusC.bytes_out,
            connectedDurationSeconds: connectedDuration,
            failoverCount: statusC.failover_count
        )
    }

    /// Take (and clear) the details of the last exit-pubkey TOFU mismatch
    /// recorded on the live handle, or nil when none is pending. A TOFU
    /// mismatch surfaces as a connection failure (the Rust side fails
    /// closed), so the consumer calls this on a failed connect to decide
    /// whether to present the Trust / Report / Reject alert.
    ///
    /// Returns nil when the tunnel was never started, when there is no
    /// pending mismatch, or when the JSON cannot be decoded.
    public func takePinMismatch() -> WarrenPinMismatch? {
        let taken = handle.withHandle { h in
            h.flatMap { warren_tunnel_take_pin_mismatch(rawTunnelHandle($0)) }
        }
        guard let raw = taken else { return nil }
        // The returned heap string is freed via the type-agnostic free
        // routine the account/wallet FFIs use for their C strings.
        defer { warren_wallet_free_mnemonic(raw) }
        return Self.decodePinMismatch(String(cString: raw))
    }

    /// The decode half of `takePinMismatch`, held apart so the mapping between
    /// the Rust pin store's snake_case keys and this struct can be exercised
    /// without a live tunnel. Returns nil for anything that is not a mismatch.
    static func decodePinMismatch(_ json: String) -> WarrenPinMismatch? {
        guard let data = json.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(WarrenPinMismatch.self, from: data)
    }

    // MARK: - Internal: inbound pump

    /// Read packets from `NEPacketTunnelFlow` in a loop and push each
    /// one into the Rust-side `IosTun` inbound queue.
    ///
    /// `NEPacketTunnelFlow.readPackets` returns a batch ; we forward
    /// each packet one by one. The loop exits when `inboundTask` is
    /// cancelled (handle reset on `stop()`).
    private func inboundPumpLoop() async {
        while !Task.isCancelled {
            let packets: [Data] = await withCheckedContinuation { cont in
                packetFlow.readPackets { packets, _protocols in
                    cont.resume(returning: packets)
                }
            }
            if packets.isEmpty {
                // `readPackets` returns synchronously on flow shutdown
                // with an empty batch ; bail out to avoid a tight loop.
                break
            }
            // Under the cell, as every call: a stop between two batches must
            // not free the handle under an injection.
            let live = handle.withHandle { h -> Bool in
                guard let h else { return false }
                for packet in packets {
                    _ = packet.withUnsafeBytes { bytes -> Int32 in
                        guard let base = bytes.baseAddress else { return 0 }
                        return warren_tunnel_inject_inbound_packet(
                            rawTunnelHandle(h),
                            base.assumingMemoryBound(to: UInt8.self),
                            UInt(packet.count)
                        )
                    }
                }
                return true
            }
            if !live { break }
        }
    }

    // MARK: - Internal: marshalling

    /// Returns `data` as a `count`-byte array, throwing
    /// `invalidKeyLength` if the length differs. Crypto key material must
    /// not be silently truncated or zero-padded: a wrong-length key would
    /// otherwise yield a silently wrong identity instead of a clear error.
    // `internal`, not `private`: `private` is file-scoped even under
    // `@testable`, and `WarrenQuinnAdapterTests` exercises both error paths.
    static func fixedKeyBytes(_ data: Data, count: Int, field: String) throws -> [UInt8] {
        guard data.count == count else {
            throw WarrenQuinnAdapterError.invalidKeyLength(
                field: field, expected: count, actual: data.count
            )
        }
        return [UInt8](data)
    }

    /// Marshal a Swift `WarrenTunnelConfig` to its C representation
    /// and call `warren_tunnel_start`. All pointers in the C struct
    /// are valid only for the duration of the call ; the FFI must
    /// copy any field it needs to retain.
    ///
    /// Marshalling layers, outermost first :
    /// 1. exit endpoint + bypass CIDRs (always pinned).
    /// 2. optional multi-hop relay endpoint + country code (pinned
    ///    inside an extra `withCString` pair when `config.multiHopRelay`
    ///    is non-nil).
    /// 3. optional DAITA machine seed (decoded from hex, by value, no
    ///    pinning required - tuple-by-value in the C struct).
    /// 4. `withUnsafePointer(to:)` to expose `&relayCfg` / `&daitaCfg`
    ///    as stable C pointers inside the innermost FFI call.
    ///
    /// 5. multi-hop directory JSON (optional) + entry/exit country hints
    ///    (innermost pin). When the directory is present the Rust side
    ///    verifies it and rides the multi-hop wire protocol; the legacy
    ///    `multiHopRelay` field is unused on that path.
    fileprivate static func callTunnelStart(config: WarrenTunnelConfig) throws -> OpaquePointer
    {
        let exitPubkeyBytes = try Self.fixedKeyBytes(
            config.exitPubkey, count: 32, field: "exitPubkey"
        )
        var signingSeedBytes = try Self.fixedKeyBytes(
            config.walletSigningKey, count: 32, field: "walletSigningKey"
        )
        var signingSeedTuple = tupleFrom32(signingSeedBytes)
        defer {
            // Wipe sensitive material before returning. The FFI has
            // copied anything it needs (the Rust struct holds the seed
            // by value, not by pointer).
            //
            // `memset_s` rather than a loop: writing bytes nobody reads again
            // is exactly what a compiler may delete. And the TUPLE is wiped
            // too, not only the array it came from: `tupleFrom32` makes a
            // second copy of the seed that outlived the first one's wipe.
            signingSeedBytes.withUnsafeMutableBufferPointer { buffer in
                memset_s(buffer.baseAddress, buffer.count, 0, buffer.count)
            }
            signingSeedTuple = tupleFrom32([UInt8](repeating: 0, count: 32))
        }

        let bypass = config.bypassCidrs
        let natPmpFlag: UInt8 = config.natPmpEnabled ? 1 : 0
        let exitPubkeyTuple = tupleFrom32(exitPubkeyBytes)

        // Pre-compute the DAITA bytes-tuple if present. The C struct
        // takes it by value so no pinning is needed below.
        let daitaTuple: (UInt32, (UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8))? = config.daitaSpec.map
        { spec in
            var seed = [UInt8](repeating: 0, count: 32)
            if let raw = Data(hexString: spec.machineSeedHex) {
                raw.copyBytes(to: &seed, count: min(32, raw.count))
            }
            return (spec.padding, tupleFrom32(seed))
        }

        // Multi-hop pubkey tuple is pre-computed too ; only the strings
        // need a `withCString` pin.
        let relayPubkeyTuple: (UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8)? = try config.multiHopRelay
            .map { relay in
                let bytes = try Self.fixedKeyBytes(
                    relay.pubkey, count: 32, field: "multiHopRelay.pubkey"
                )
                return tupleFrom32(bytes)
            }

        // The install's device lives beside the pin
        // table, in the App Group container the app reads it from too, so the
        // session tokens and port entitlements register and ask as it.
        if let pinStorePath = config.pinStorePath {
            Self.configureDevice(stateDirectory: Self.deviceStateDirectory(pinStorePath: pinStorePath))
        }

        // Outer-most pin : exit endpoint + bypass CIDRs.
        let handlePtr: UnsafeMutablePointer<WarrenTunnelHandle>? =
            config.exitEndpoint.withCString { exitEndpointC in
                withCStrings(bypass) { bypassArray in
                    let bypassCount = UInt32(bypass.count)
                    let bypassBase = bypassArray.baseAddress
                    // Inner pin : multi-hop relay strings (when present),
                    // then DAITA-by-value, then build parameters + FFI.
                    return Self.withMultiHopRelayPinned(config.multiHopRelay, pubkeyTuple: relayPubkeyTuple) {
                        relayPtr in
                        Self.withDaitaPinned(daitaTuple) { daitaPtr in
                            let twoHopFlag: UInt8 = config.multihopTwoHop ? 1 : 0
                            // Innermost pin: the multi-hop directory JSON
                            // (optional) + entry/exit country hints.
                            return config.multihopEntryCountry.withCString { entryC in
                                config.multihopExitCountry.withCString { exitC in
                                    Self.withOptionalCString(config.multihopDirectoryJSON) { dirPtr in
                                        Self.withOptionalCString(config.multihopGenerationStatePath) { genPtr in
                                            Self.withOptionalCString(config.pinStorePath) { pinPtr in
                                                var parameters = WarrenTunnelParametersC(
                                                    exit_pubkey: exitPubkeyTuple,
                                                    exit_endpoint: exitEndpointC,
                                                    wallet_signing_seed: signingSeedTuple,
                                                    multi_hop_relay: relayPtr,
                                                    daita_spec: daitaPtr,
                                                    nat_pmp_enabled: natPmpFlag,
                                                    nat_pmp_external_port: config.natPmpExternalPort,
                                                    nat_pmp_is_tcp: config.natPmpIsTcp ? 1 : 0,
                                                    nat_pmp_lifetime_secs: config.natPmpLifetimeSeconds,
                                                    bypass_cidrs: bypassBase,
                                                    bypass_cidrs_count: bypassCount,
                                                    multihop_directory_json: dirPtr,
                                                    multihop_two_hop: twoHopFlag,
                                                    multihop_entry_country: entryC,
                                                    multihop_exit_country: exitC,
                                                    multihop_generation_state_path: genPtr,
                                                    pin_store_path: pinPtr,
                                                    require_post_quantum: config.requirePostQuantum ? 1 : 0
                                                )
                                                return warren_tunnel_start(&parameters, -1)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

        guard let raw = handlePtr else { throw WarrenQuinnAdapterError.ffiStartFailed }
        return OpaquePointer(raw)
    }

    /// Verify a freshly fetched multi-hop directory and return its trusted
    /// `generation`, or nil on any verification / expiry / rollback failure.
    /// Handle-free: the periodic refresh uses it to detect a fleet change (a
    /// higher generation than the running session's) without disturbing the
    /// live tunnel. Does not raise the persisted high-water mark.
    public static func checkMultihopGeneration(
        directoryJSON: String,
        generationStatePath: String?
    ) -> Int64? {
        let result = directoryJSON.withCString { jsonC in
            withOptionalCString(generationStatePath) { pathC in
                warren_multihop_check_generation(jsonC, pathC)
            }
        }
        return result >= 0 ? result : nil
    }

    /// The directory the install's device identity lives in, beside the pin
    /// table at `pinStorePath`. The app configures its own process on the
    /// same directory, so both processes ask as one device.
    public static func deviceStateDirectory(pinStorePath: String) -> String {
        (pinStorePath as NSString).deletingLastPathComponent
    }

    /// Configures this process's device in the account's registry: its
    /// identity kept in `stateDirectory` (the App Group container), registering
    /// as `ios` with the bundle's version. The first call of a process wins.
    public static func configureDevice(stateDirectory: String) {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
        stateDirectory.withCString { dirC in
            version.withCString { versionC in
                warren_device_configure(dirC, versionC)
            }
        }
    }

    /// Trust a (possibly new) exit pubkey for `exitIdHex`, overwriting any
    /// existing pin in the App Group store at `pinStorePath`. Called when
    /// the user accepts a TOFU mismatch ("Trust new key"). Handle-free: it
    /// mutates the on-disk store, not the live session. Returns true on
    /// success, false on invalid input.
    public static func pinTrust(
        pinStorePath: String,
        exitIdHex: String,
        pubkeyHex: String,
        country: String
    ) -> Bool {
        let result = pinStorePath.withCString { pathC in
            exitIdHex.withCString { exitC in
                pubkeyHex.withCString { pubkeyC in
                    country.withCString { countryC in
                        warren_pin_trust(pathC, exitC, pubkeyC, countryC)
                    }
                }
            }
        }
        return result == 0
    }

    /// Clear all exit-pubkey pins in the App Group store at
    /// `pinStorePath`. Backs the Settings "Reset pinned exit keys" action.
    /// Returns the number of pins dropped (>= 0), or -1 on invalid input.
    public static func pinReset(pinStorePath: String) -> Int {
        let result = pinStorePath.withCString { pathC in
            warren_pin_reset(pathC)
        }
        return Int(result)
    }

    /// Pin an optional Swift string as a C string for the duration of
    /// `body`, passing a null pointer when the string is nil.
    private static func withOptionalCString<Result>(
        _ string: String?,
        _ body: (UnsafePointer<CChar>?) -> Result
    ) -> Result {
        if let string {
            return string.withCString { body($0) }
        }
        return body(nil)
    }

    /// Pin a `WarrenRelayConfigC` C struct on the stack for the
    /// duration of `body`. When `relay` is nil, calls `body(nil)`
    /// without allocating anything.
    ///
    /// The endpoint + country code strings are pinned via nested
    /// `withCString` blocks ; the resulting pointers are written into
    /// the local `WarrenRelayConfigC` immediately before exposing the
    /// pointer via `withUnsafePointer(to:)`.
    private static func withMultiHopRelayPinned<Result>(
        _ relay: WarrenRelayConfig?,
        pubkeyTuple: (
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
            UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8
        )?,
        _ body: (UnsafePointer<WarrenRelayConfigC>?) -> Result
    ) -> Result {
        guard let relay, let pubkeyTuple else {
            return body(nil)
        }
        return relay.endpoint.withCString { endpointC in
            relay.countryCode.withCString { countryC in
                var relayCfg = WarrenRelayConfigC(
                    pubkey: pubkeyTuple,
                    endpoint: endpointC,
                    country_code: countryC
                )
                return withUnsafePointer(to: &relayCfg) { ptr in
                    body(ptr)
                }
            }
        }
    }

    /// Pin a `WarrenDaitaSpecC` C struct on the stack for the duration
    /// of `body`. When `daita` is nil, calls `body(nil)`.
    ///
    /// `daita` is the pre-computed `(padding_pps, machine_seed_tuple)`
    /// pair produced by [`callTunnelStart`]. No string pinning is
    /// needed - the seed is a fixed-size byte tuple.
    private static func withDaitaPinned<Result>(
        _ daita: (
            UInt32,
            (UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
                UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
                UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
                UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8)
        )?,
        _ body: (UnsafePointer<WarrenDaitaSpecC>?) -> Result
    ) -> Result {
        guard let daita else { return body(nil) }
        var daitaCfg = WarrenDaitaSpecC(machine_seed: daita.1, padding_pps: daita.0)
        return withUnsafePointer(to: &daitaCfg) { ptr in
            body(ptr)
        }
    }
}

// MARK: - C function pointers + FFI bridging helpers

/// Rust → Swift outbound packet callback. Invoked from a Tokio task on
/// the warren-tunnel runtime ; forwards each packet to
/// `NEPacketTunnelFlow.writePackets`.
///
/// The function is `@convention(c)` so it can be passed as a raw C
/// function pointer to `warren_tunnel_set_outbound_callback`. The
/// `context` pointer is the `Unmanaged` self-reference set at
/// registration time.
private let outboundCallback:
    @convention(c) (UnsafePointer<UInt8>?, UInt, UnsafeMutableRawPointer?) -> Void = {
        dataPtr, len, contextPtr in
        guard let dataPtr, let contextPtr, len > 0 else { return }
        let adapter = Unmanaged<WarrenQuinnAdapter>.fromOpaque(contextPtr).takeUnretainedValue()
        let buf = UnsafeBufferPointer(start: dataPtr, count: Int(len))
        let packet = Data(buf)
        // Default IPv4 protocol number ; iOS auto-detects on writePackets
        // if the packet is IPv6 but we still need to pass *something*.
        // Inspect the first nibble of the header to disambiguate.
        let proto: NSNumber = (packet.first.map { ($0 >> 4) == 6 } ?? false)
            ? NSNumber(value: AF_INET6) : NSNumber(value: AF_INET)
        adapter.packetFlow.writePackets([packet], withProtocols: [proto])
    }

/// Rust → Swift event callback. Invoked from the warren-tunnel
/// dispatcher whenever the connection state changes or a NAT-PMP
/// event fires. Marshals the C tagged-union into the Swift
/// [`WarrenTunnelEvent`] enum and forwards to the user-supplied
/// closure.
///
/// `event` is owned by Rust for the duration of the call ; we copy
/// every UTF-8 string we keep (country code, failure reason). The
/// adapter's `eventCallback` closure is `@Sendable` so callers can
/// post to any actor / queue.
private let eventCallbackBridge:
    @convention(c) (UnsafePointer<WarrenTunnelEventC>?, UnsafeMutableRawPointer?) -> Void = {
        eventPtr, contextPtr in
        guard let eventPtr, let contextPtr else { return }
        let adapter = Unmanaged<WarrenQuinnAdapter>.fromOpaque(contextPtr).takeUnretainedValue()
        let event = eventPtr.pointee
        let mapped: WarrenTunnelEvent
        switch event.tag {
        case EventConnected: mapped = .connected
        case EventDisconnected: mapped = .disconnected
        case EventUnauthorized: mapped = .unauthorized
        case EventDeviceLimit: mapped = .deviceLimit
        case EventTokensRefused: mapped = .tokensRefused
        case EventDeviceRevoked: mapped = .deviceRevoked
        case EventNoSessionToken: mapped = .noSessionToken
        case EventClockSkew: mapped = .clockSkew
        case EventDeviceRevocationUnconfirmed: mapped = .deviceRevocationUnconfirmed
        case EventEveryExitWithdrawn: mapped = .everyExitWithdrawn
        case EventBanned:
            let reason = event.data_ban_reason.flatMap { String(cString: $0) } ?? ""
            let lapses = event.data_ban_lapses_at_unix_secs
            mapped = .banned(
                reason: reason,
                lapsesAt: lapses == 0 ? nil : Date(timeIntervalSince1970: TimeInterval(lapses))
            )
        case EventReconnecting: mapped = .reconnecting
        case EventFailover:
            let country = event.data_failover_country_code.flatMap { String(cString: $0) } ?? ""
            mapped = .failover(toExit: country)
        case EventNatPmpMapped:
            mapped = .natPmpMapped(
                internalPort: event.data_nat_pmp_internal_port,
                externalPort: event.data_nat_pmp_external_port,
                lifetime: event.data_nat_pmp_lifetime_seconds
            )
        case EventNatPmpRenewed:
            mapped = .natPmpRenewed(externalPort: event.data_nat_pmp_external_port)
        case EventNatPmpFailed:
            let reason = event.data_nat_pmp_failure_reason.flatMap { String(cString: $0) } ?? ""
            mapped = .natPmpFailed(reason: reason)
        case EventNatPmpRateLimited:
            mapped = .natPmpRateLimited(retryAfter: event.data_nat_pmp_retry_after_seconds)
        case EventNatPmpRefused:
            let refusal = event.data_nat_pmp_failure_reason.flatMap { String(cString: $0) } ?? ""
            mapped = .natPmpRefused(
                refusal: refusal,
                retryIn: event.data_nat_pmp_retry_after_seconds,
                clockOffset: event.data_nat_pmp_clock_offset_known
                    ? event.data_nat_pmp_clock_offset_seconds : nil
            )
        default:
            return
        }
        adapter.eventCallback(mapped)
    }

/// Rust → Swift exit-allocated IP callback. Invoked from the multi-hop
/// reassign task when the circuit reports a fresh `IpAssign`. Marshals
/// the C struct into [`WarrenTunnelIpAssign`] and forwards to the
/// user-supplied closure (which re-applies the tunnel network settings).
///
/// `assign` is owned by Rust for the duration of the call; the octet
/// tuples are copied by value into dotted-decimal strings.
private let ipAssignCallbackBridge:
    @convention(c) (UnsafePointer<WarrenTunnelIpAssignC>?, UnsafeMutableRawPointer?) -> Void = {
        assignPtr, contextPtr in
        guard let assignPtr, let contextPtr else { return }
        let adapter = Unmanaged<WarrenQuinnAdapter>.fromOpaque(contextPtr).takeUnretainedValue()
        guard let callback = adapter.ipAssignCallback else { return }
        let assign = assignPtr.pointee
        let mapped = WarrenTunnelIpAssign(
            ipv4: dottedIPv4(assign.ipv4),
            prefixLength: Int(assign.prefix_len),
            gatewayIPv4: dottedIPv4(assign.gateway_ipv4)
        )
        callback(mapped)
    }

/// Format a cbindgen `[u8; 4]` tuple as a dotted-decimal IPv4 string.
func dottedIPv4(_ octets: (UInt8, UInt8, UInt8, UInt8)) -> String {
    "\(octets.0).\(octets.1).\(octets.2).\(octets.3)"
}

/// Cast our typed `OpaquePointer` handle back to the C-bindgen pointer
/// type. Inverses [`rawTunnelHandle`].
private func tunnelHandle(_ ptr: OpaquePointer) -> UnsafeMutablePointer<WarrenTunnelHandle> {
    UnsafeMutablePointer<WarrenTunnelHandle>(ptr)
}

/// Same as [`tunnelHandle`] but accepts a non-mutable `OpaquePointer`
/// (the `stop` / `status` / `reconnect` paths). The Rust side does
/// not distinguish mutability so both casts produce identical raw
/// pointers ; the second helper just keeps the call sites readable.
private func rawTunnelHandle(_ ptr: OpaquePointer) -> UnsafeMutablePointer<WarrenTunnelHandle> {
    UnsafeMutablePointer<WarrenTunnelHandle>(ptr)
}

/// Convert a `[UInt8]` of length 32 to the fixed-size tuple cbindgen
/// emits for `[u8; 32]` C-array fields. cbindgen does not provide an
/// idiomatic Swift helper, so we expand the array manually.
func tupleFrom32(_ array: [UInt8]) -> (
    UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
    UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
    UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8,
    UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8, UInt8
) {
    var a = array
    while a.count < 32 { a.append(0) }
    return (
        a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7],
        a[8], a[9], a[10], a[11], a[12], a[13], a[14], a[15],
        a[16], a[17], a[18], a[19], a[20], a[21], a[22], a[23],
        a[24], a[25], a[26], a[27], a[28], a[29], a[30], a[31]
    )
}

/// Pin an array of Swift strings as a contiguous `[const char *]`
/// array for the duration of `body`. The C-string buffers are owned
/// by the inner `withCString` calls ; the outer pointer array is
/// stack-allocated.
private func withCStrings<Result>(
    _ strings: [String],
    _ body: (UnsafeBufferPointer<UnsafePointer<CChar>?>) -> Result
) -> Result {
    if strings.isEmpty {
        let empty: UnsafeBufferPointer<UnsafePointer<CChar>?> = UnsafeBufferPointer(
            start: nil,
            count: 0
        )
        return body(empty)
    }
    // Nested withCString accumulator pattern (depth = strings.count).
    func recurse(
        _ index: Int,
        _ accumulated: [UnsafePointer<CChar>?]
    ) -> Result {
        if index >= strings.count {
            return accumulated.withUnsafeBufferPointer { body($0) }
        }
        return strings[index].withCString { cstr in
            var next = accumulated
            next.append(cstr)
            return recurse(index + 1, next)
        }
    }
    return recurse(0, [])
}

// MARK: - Helpers

extension Data {
    /// Decode a hex string into bytes. Returns nil on invalid input.
    fileprivate init?(hexString: String) {
        let cleaned = hexString.replacingOccurrences(of: " ", with: "")
        guard cleaned.count.isMultiple(of: 2) else { return nil }
        var bytes = [UInt8]()
        bytes.reserveCapacity(cleaned.count / 2)
        var index = cleaned.startIndex
        while index < cleaned.endIndex {
            let next = cleaned.index(index, offsetBy: 2)
            guard let byte = UInt8(cleaned[index..<next], radix: 16) else { return nil }
            bytes.append(byte)
            index = next
        }
        self.init(bytes)
    }
}


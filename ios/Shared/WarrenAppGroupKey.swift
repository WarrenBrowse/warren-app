//
//  WarrenAppGroupKey.swift
//  Shared
//
//  Created by Warren on 2026-05-22.
//  Copyright © 2026 Warren Browse. All rights reserved.
//
//  Single source of truth for the App Group `UserDefaults` keys used
//  by the PacketTunnel extension to broadcast tunnel events to the
//  main app. Previously duplicated as raw string literals in both
//  `PacketTunnelCore/Actor/WarrenQuinnTunnelImplementation.swift` (writer)
//  and `WarrenVPN/View controllers/Tunnel/WarrenAppGroupEvents.swift`
//  (reader) ; centralising prevents silent drift when a key is renamed
//  on one side only.
//

import Foundation

/// App Group `UserDefaults` keys consumed cross-process by the main
/// app's `WarrenAppGroupEvents` observer. Producer side lives in
/// `WarrenQuinnTunnelImplementation.broadcastEvent(_:into:)`.
///
/// Key naming convention : `WarrenTunnel.<eventField>` so they all
/// cluster together in the Settings-app App Group inspector and don't
/// collide with Mullvad-fork keys.
public enum WarrenAppGroupKey: String, CaseIterable {
    /// Country name of the exit reached after a multi-exit failover.
    /// Cf. `WarrenTunnelEvent.failover(toExit:)`.
    case lastFailoverExit = "WarrenTunnel.lastFailoverExit"

    /// `Date` the failover transition fired. Combined with
    /// [`lastFailoverExit`] to drive the 30 s freshness window in
    /// `WarrenFailoverEvent.isFresh`.
    case lastFailoverAt = "WarrenTunnel.lastFailoverAt"

    /// `Bool`. `true` when the HTTP/3 mimicry obfuscation layer
    /// is active on the current tunnel. Written by the packet tunnel and
    /// republished by `WarrenAppGroupEvents.obfuscationActive` (always-on,
    /// but reserve the flag for future toggle).
    case obfuscationActive = "WarrenTunnel.obfuscationActive"

    /// `Int`. External port mapped through NAT-PMP after a successful
    /// `MAP` request. Cf. `WarrenTunnelEvent.natPmpMapped/.natPmpRenewed`.
    case natPmpExternalPort = "WarrenTunnel.natPmpExternalPort"

    /// `String`. Live NAT-PMP mapping status: "open" after a grant,
    /// "failed" after a refused/failed request. Absent while no request
    /// has resolved (the main app renders that as "requesting" when the
    /// setting is on and the tunnel is up). Cleared on disconnect.
    case natPmpStatus = "WarrenTunnel.natPmpStatus"

    /// `Date`. Time the last NAT-PMP grant (Mapped/Renewed) was
    /// recorded. Combined with [`natPmpLifetimeSeconds`] to render the
    /// renew countdown (the tunnel renews at half-lifetime).
    case natPmpMappedAt = "WarrenTunnel.natPmpMappedAt"

    /// `Int`. Lifetime in seconds the exit granted on the last NAT-PMP
    /// Mapped/Renewed event.
    case natPmpLifetimeSeconds = "WarrenTunnel.natPmpLifetimeSeconds"

    /// `String`. The stable failure CATEGORY of the last refused NAT-PMP
    /// request (the engine's own enum name, e.g. `SuggestedPortInUse`),
    /// never a raw error string and never identity material. It is what
    /// lets the screen offer a way out of a port conflict instead of a bare
    /// "failed".
    case natPmpFailureReason = "WarrenTunnel.natPmpFailureReason"

    /// `Int`. Seconds the exit said it would keep refusing allocations, and
    /// `Date` when that was said. Together they are the countdown the screen
    /// shows instead of leaving the controls inert with no reason.
    case natPmpRetryAfterSeconds = "WarrenTunnel.natPmpRetryAfterSeconds"

    case natPmpRateLimitedAt = "WarrenTunnel.natPmpRateLimitedAt"

    /// `String`. What the exit refused the last mapping for, as not
    /// authorized: `no_entitlement`,
    /// `entitlement_refused` or `clock_skew`. The tunnel asks again on its own after
    /// `natPmpRetryAfterSeconds`, counted from `natPmpRefusedAt` (`Date`).
    case natPmpRefusal = "WarrenTunnel.natPmpRefusal"

    case natPmpRefusedAt = "WarrenTunnel.natPmpRefusedAt"

    /// `Int`. With a `clock_skew` refusal, the servers' clock minus the
    /// device's, in seconds (negative when the device runs ahead). Absent when
    /// the refusal did not say, or for any other refusal.
    case natPmpClockOffsetSeconds = "WarrenTunnel.natPmpClockOffsetSeconds"

    /// `Date`. When the ban the tunnel was last blocked for lapses,
    /// for the suspension message. Absent when the
    /// source did not say.
    case accountBanLapsesAt = "WarrenTunnel.accountBanLapsesAt"

    /// `Int`. The goodput prober's verdict for the live session, as
    /// `WarrenPathHealth`. The supervisor's dead-path watches see QUIC
    /// keep-alives, so this is the only signal that can see an exit that
    /// stays up while forwarding nothing.
    case pathHealth = "WarrenTunnel.pathHealth"

    /// `Int`. Cumulative bytes received over the tunnel since the
    /// PacketTunnel extension started. Surfaced by
    /// `WarrenTunnelStatisticsView`.
    case bytesIn = "WarrenTunnel.bytesIn"

    /// `Int`. Cumulative bytes sent over the tunnel since the
    /// PacketTunnel extension started.
    case bytesOut = "WarrenTunnel.bytesOut"

    /// `Int`. Seconds since the active connection was established.
    /// 0 when the tunnel is not currently connected.
    case connectedDurationSeconds = "WarrenTunnel.connectedDurationSeconds"

    /// `Int`. Number of multi-exit failover transitions this session.
    case failoverCount = "WarrenTunnel.failoverCount"

    /// `String`. The current tunnel state, a `WarrenTunnelStateCode` raw
    /// value. Written by `WarrenQuinnTunnelImplementation` on every stats
    /// tick; the app words it in the reader's language.
    case tunnelState = "WarrenTunnel.state"

    /// `String`. The engine's reason for a failed tunnel, in English, for
    /// the support summary. Removed when the tunnel is not failed.
    case tunnelFailureReason = "WarrenTunnel.failureReason"

    /// `String`. JSON payload of the last exit-pubkey TOFU mismatch
    /// (`{"exitId","observed","pinned","country"}`) the tunnel extension
    /// recorded on a fail-closed connect. Drives the main app's
    /// `WarrenPubKeyWarningPresenter` alert. Cf.
    /// `WarrenQuinnAdapter.takePinMismatch`.
    case pinMismatch = "WarrenTunnel.pinMismatch"

    /// `Date`. Time the [`pinMismatch`] payload was recorded. Combined
    /// with the payload to drive a freshness window so a stale mismatch
    /// from a previous session does not re-trigger the alert on launch.
    case pinMismatchAt = "WarrenTunnel.pinMismatchAt"
}

/// The tunnel state the PacketTunnel extension publishes under
/// `WarrenAppGroupKey.tunnelState`. A code, never a word: the extension
/// cannot know the reader's language, the app can.
public enum WarrenTunnelStateCode: String, CaseIterable, Sendable {
    case disconnected
    case connecting
    case connected
    case reconnecting
    case failed
}

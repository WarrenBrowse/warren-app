//! Warren adapter for the talpid tunnel state machine.
//!
//! This crate exposes [`WarrenTunnelMonitor`], the QUIC tunnel backend
//! consumed by
//! `talpid_core::tunnel_state_machine::tunnel_monitor::TunnelMonitor`.
//! It exposes a `start` / `wait` API so `connecting_state.rs` can drive
//! the tunnel lifecycle.
//!
//! Underneath, [`WarrenTunnelMonitor::start`] drives the multi-hop QUIC
//! handshake through `warrenguard_transport::supervisor::MultiHopSupervisor`,
//! opens a TUN via the talpid `TunProvider`, emits
//! `TunnelEvent::InterfaceUp` / `Up` and spawns the bidirectional pump
//! (TUN <-> QUIC datagrams). `wait()` blocks on the close-signal, drops
//! the routing-table override and aborts the pump.

use std::{net::IpAddr, path::Path, time::Instant};

use ed25519_dalek::SigningKey;
#[cfg(target_os = "macos")]
use ipnetwork::IpNetwork;
#[cfg(target_os = "macos")]
use talpid_routing::Node;
use talpid_routing::RequiredRoute;
use talpid_tunnel::{
    TunnelArgs, TunnelEvent, TunnelMetadata,
    tun_provider::{Tun, TunConfig},
};
use talpid_types::net::AllowedTunnelTraffic;
use warrenguard_multihop::RejectionReason;
use warrenguard_transport::multihop::{MultiHopError, NoSessionTokenCause};
use warrenguard_transport::route_anchor::RouteAnchorHandle;
pub use warrenguard_transport::supervisor::SetupClock;
// Re-exported below so downstream crates (talpid-core, mullvad-daemon)
// can construct `MultiHopConfig` without depending on warrenguard-multihop
// directly. Same pattern as `warren-relay-selector::warren_types`.
pub use warrenguard_multihop::{
    ExitDescriptorSigned as MultiHopExitDescriptor, ExitId,
    RelayDescriptorSigned as MultiHopRelayDescriptor,
};
// NAT-PMP forward scope re-exported so daemon code constructs
// `NatPmpConfig { protocol: NatPmpProto::Udp, .. }` without depending
// directly on the warrenguard-natpmp-client crate. A rule maps UDP,
// TCP, or `Both` at once on the same external port (an atomic pair
// driven by one dual-proto refresh loop engine-side).
pub use warrenguard_natpmp_client::ForwardProtos as NatPmpProto;
// The firewall must permit DNS to the in-tunnel resolver this crate's egress
// probe queries, otherwise a user with DNS content blocking has the probe
// denied by our own leak protection. Re-exported so talpid-core reads the
// address from the crate that owns the probe instead of restating it.
pub use warrenguard_config::TUNNEL_GATEWAY_IP;
// ADR 36 (Option A): the daemon stores a per-tunnel migrate handle and builds
// migration targets from the directory's selected circuit, so re-export both
// types from this crate (it owns `MultiHopConfig`).
pub use warrenguard_transport::drain_policy;
pub use warrenguard_transport::supervisor::{CircuitTarget, MigrateHandle};
// The daemon builds the pre-swap NAT-PMP reservation
// closure, whose subject is the candidate bundle, and hands the
// supervisor a `PreSwapCheck` / `OverlapSwapObserver`. Re-exported so
// mullvad-daemon needs no direct warrenguard-transport dependency.
pub use warrenguard_transport::bundle::MultiHopBundle;
pub use warrenguard_transport::supervisor::{OverlapSwapObserver, PreSwapCheck};

/// Project a [`MultiHopConfig`] (a circuit the directory selected) into the
/// [`CircuitTarget`] the supervisor migrates onto: the relay + exit identity,
/// nothing else (the operational key + client identity are circuit-invariant).
#[must_use]
pub fn migration_target(cfg: &MultiHopConfig) -> CircuitTarget {
    CircuitTarget {
        relay: std::sync::Arc::new(cfg.relay.clone()),
        exit_id: cfg.exit.exit_id,
        exit_x25519_multihop_pubkey: cfg.exit.exit_x25519_multihop_pubkey,
        // Retarget the exit's ML-KEM key with the exit so a cross-exit
        // migration keeps the PQ seal; `None` when the operational signature
        // does not cover a key.
        exit_mlkem768_pubkey: cfg.signed_mlkem768_pubkey(),
    }
}
/// What the daemon's drain pass did about a draining exit, which is what the
/// drain reactor has left to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarrenDrainPass {
    /// A make-before-break migration onto another exit was dispatched: the
    /// tunnel stays up.
    Migrating,
    /// Another circuit was chosen that only a rebuild of the tunnel reaches.
    Rebuild,
    /// No other circuit can serve (the pinned location has no other exit, or
    /// every candidate is drained), or no pass could run. The session stays
    /// on the draining exit until its deadline close: a rebuild would only
    /// redial the exit that refuses it, and drop a tunnel that still carries
    /// traffic.
    Stay,
}

/// ADR 36 gap-free drain path: daemon-side migration hook consumed by the
/// drain reactor and the egress probe. Input: the 16-byte id of the DRAINING
/// exit. Output: what the pass did about it.
pub type WarrenDrainMigrate = std::sync::Arc<
    dyn Fn([u8; 16]) -> std::pin::Pin<Box<dyn std::future::Future<Output = WarrenDrainPass> + Send>>
        + Send
        + Sync,
>;

/// The entry relay, by its directory `relay_id`, that deliberately refused
/// a dial attempt: the node the connection terminates at, which on a one-hop
/// circuit is the exit. A refusal is never charged to the exit behind a
/// relay: during the handshake and the setup only the relay speaks, so a
/// refusal naming the exit would let a hostile relay choose which exits the
/// client avoids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarrenRefusedEntry(pub [u8; 16]);

/// ADR 36 dial-refusal path: async daemon hook invoked (rate limited by
/// [`WARREN_DIAL_REFUSAL_COOLDOWN`]) when the supervisor's dial is
/// deliberately refused by a drained node. The refusal is not
/// authenticated, so the daemon only ever retargets the live supervisor
/// onto another entry for the same exit, and leaves a one-hop circuit on
/// the supervisor's backoff. Output: whether a retarget was dispatched.
pub type WarrenDialRefused = std::sync::Arc<
    dyn Fn(WarrenRefusedEntry) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>>
        + Send
        + Sync,
>;

/// Minimum interval between two dial-refusal reactions. The supervisor
/// redials a refusing circuit every 0.3-2 s (its backoff ceiling), so an
/// unthrottled hook would flood the directory updater with re-selection
/// passes while the first retarget is still being dispatched.
const WARREN_DIAL_REFUSAL_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(20);

/// Unix seconds of the last dial-refusal reaction, process-wide (`0` =
/// never). Process-global on purpose, like the drain reactor's cooldown:
/// a rebuilt tunnel must not reset the throttle while the fleet is mid
/// rollout.
static LAST_DIAL_REFUSAL_UNIX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Wall-clock unix seconds (`0` on a pre-epoch clock, which only makes
/// the refusal cooldown more conservative).
fn warren_now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `true` when a dial-refusal reaction is due: none ever fired, or the
/// cooldown elapsed. Robust to clock skew: a `last` in the future reads
/// as not-elapsed (suppress), erring on the quiet side.
fn dial_refusal_reaction_due(now_unix: u64, last_unix: u64) -> bool {
    if last_unix == 0 {
        return true;
    }
    last_unix <= now_unix
        && now_unix.saturating_sub(last_unix) >= WARREN_DIAL_REFUSAL_COOLDOWN.as_secs()
}

/// Whether a carrier the guard measured dead in BOTH escape configurations
/// should cost this circuit its place.
///
/// The guard's evidence is per-DESTINATION: "we sent ack-eliciting frames
/// toward this relay and nothing came back". Two things fit it and no counter
/// separates them, this host egresses nothing, or this relay is unreachable
/// from this network. The app has only ever answered the first (swap the bind
/// for the `/32` escape, then swap back), so a host where both are dead
/// oscillates between two configurations that cannot help for as long as the
/// user leaves it connected: on the machine of forum topic 138, every ~30 s.
///
/// The route probe is what makes the second answer actionable. When it reports
/// the carrier sourced OFF the tunnel, the packets leave this host and the
/// remaining suspect is the destination, so the circuit is worth changing.
/// When it reports the carrier nested in the tunnel, the fault is here and
/// changing the circuit cannot fix it, so this returns `false` rather than
/// churning the directory.
// macOS-only like the guard whose verdict it reads: `carrier_egress_guard` is
// gated the same way (the bind is an `IP_BOUND_IF` concern), so an ungated
// signature here would name types that do not exist on the other targets.
#[cfg(target_os = "macos")]
#[must_use]
fn dead_carrier_blames_the_circuit(
    outcome: carrier_egress_guard::GuardOutcome,
    routes: Option<carrier_egress_guard::CarrierRoutes>,
) -> bool {
    use carrier_egress_guard::{CarrierRoute, GuardOutcome};
    // Only once BOTH escapes have been measured dead. `BindBlackholed` still
    // has a remedy of its own (the next connect pre-installs the escape), and
    // spending the circuit before trying it would waste the leak-free bind.
    if outcome != GuardOutcome::EscapeAlsoDead {
        return false;
    }
    routes.is_some_and(|r| r.bound == CarrierRoute::OffTunnel || r.plain == CarrierRoute::OffTunnel)
}

/// Act on [`dead_carrier_blames_the_circuit`]: ask the daemon to move off this
/// entry relay, through the same hook and the same process-wide cooldown a
/// drained node's refusal uses (the two dispatch the same re-selection, and
/// neither wants a second pass while the first is in flight). The verdict is
/// no more authenticated than a refusal (anyone on the path can drop the
/// replies), so it gets the same answer: another entry for the same exit, and
/// on a one-hop circuit, where the entry is the exit, no move.
#[cfg(target_os = "macos")]
async fn warren_react_to_dead_carrier(
    outcome: carrier_egress_guard::GuardOutcome,
    routes: Option<carrier_egress_guard::CarrierRoutes>,
    relay_id: [u8; 16],
    dial_refused: Option<WarrenDialRefused>,
) {
    if !dead_carrier_blames_the_circuit(outcome, routes) {
        return;
    }
    let Some(hook) = dial_refused else {
        return;
    };
    let now = warren_now_unix_secs();
    let last = LAST_DIAL_REFUSAL_UNIX.load(std::sync::atomic::Ordering::Relaxed);
    if !dial_refusal_reaction_due(now, last) {
        return;
    }
    LAST_DIAL_REFUSAL_UNIX.store(now, std::sync::atomic::Ordering::Relaxed);
    let retargeted = hook(WarrenRefusedEntry(relay_id)).await;
    log::warn!(
        "Warren carrier egress guard: both escapes are dead while the route probe puts the \
         carrier off-tunnel, so the packets leave this host and the circuit is the remaining \
         suspect: retarget {}",
        if retargeted {
            "dispatched (the next attempt avoids this entry relay)"
        } else {
            "unavailable (one-hop circuit, or no other entry for this exit); staying on this one"
        }
    );
}

/// Re-export of the stable exit identifier from
/// warrenguard-wire. Pubkey pinning keys its TOFU lookup
/// on this 16-byte value so a legitimate Ed25519 rotation stays
/// distinguishable from an exit-substitution attack.
pub use warrenguard_wire::ExitId as RelayExitId;
use warrenguard_wire::WarrenExitAddr;
/// Re-export of the `Setup`-frame feature bitmask constants
/// (`features::IPV6`, `PORT_FORWARD`, ...) so daemon-side callers that
/// only depend on `talpid-warren-tunnel` (e.g.
/// `mullvad_daemon::warren_tunnel_params`) can OR them into
/// [`WarrenTunnelParameters::features`] without taking a direct
/// `warrenguard-wire` dependency.
pub use warrenguard_wire::features;

pub use warrenguard_transport::supervisor::SessionTokenProvider;
/// The length of one serialized session token, for daemon code that hands
/// token bytes to [`make_session_token_provider`].
pub use warrenguard_wire::SESSION_TOKEN_LEN;

/// Opens the token provider of ONE session (shared with the Android engine).
pub use warren_app_routes::{SessionTokenSource, make_session_token_provider};

/// Hands a port-forwarding rule the entitlement it presents, by SLOT.
///
/// A slot is a rule's stable place in the subscriber's per-epoch batch: one
/// entitlement buys one forwarded port, so two live rules
/// must never draw the same one. `None` for a slot means the subscriber has no
/// entitlement left: the Map request then goes out without an envelope, the
/// exit refuses it, and the controller reports the rule
/// as having no entitlement and asks again later. A refused entitlement is
/// reported to the batch, which moves the slot to another one: the wallet's
/// other devices hold the same batch.
pub type PortEntitlementProvider = warren_standing::entitlements::SlotSource;

mod adapter;
/// Per-app exits: route sessions next to the main one, and the router
/// between the TUN device and the sessions, shared with the Android engine.
pub use warren_app_routes as app_routes;
use warren_app_routes::multi_hop_bind_addr;
mod rate_limiter;
// macOS-only: the carrier bind (`IP_BOUND_IF`) and its self-healing egress
// guard are a macOS-specific policy (Linux escapes by fwmark, Windows by
// `IP_UNICAST_IF`), so the whole module compiles and its tests run on macOS.
#[cfg(target_os = "macos")]
mod carrier_egress_guard;
// Persisted per-network verdicts for the guard above, so a known-black-holing
// network skips the bind (and its probe window) on later connects.
#[cfg(target_os = "macos")]
mod carrier_verdict_cache;
// Takes the bind back after a confirmed migration, so the network the session
// moved onto earns a MEASURED verdict instead of the one the rebind forced.
#[cfg(target_os = "macos")]
mod carrier_bind_reclaim;
mod drain_reactor;
/// Connect-time observation of a host that reaches its default gateway's
/// subnet through more than one interface, the shape behind a silent partial
/// downlink loss. An indicator: it logs and takes no action.
pub mod dual_homing;
mod egress_probe;
mod exit_in_use;
/// Classification of a bonded leg whose downlink went silent while its uplink
/// kept sending. An indicator sampled post-connect, never a guard.
mod leg_stall;
mod migration_watchdog;
mod peer_fence;
pub use exit_in_use::SessionCircuit;
pub use peer_fence::{TestSessions, WarrenMigrateHandle};
mod consent_session;
pub mod direct_p2p;
mod private_file;
/// The single-shot channel every in-tunnel guard ends a session through.
mod reconnect_signal;
mod session_liveness;
mod session_placement;
mod teardown_sessions;
#[cfg(test)]
mod test_gateway;
use adapter::MullvadTunPacketDevice;

/// Daemon-side NAT-PMP lifecycle wrapper that owns the refresh loop +
/// event forwarder and drops them on tunnel teardown. Activated only
/// when `WarrenTunnelParameters::nat_pmp` carries `Some(cfg)` with
/// `cfg.enabled == true`.
pub mod nat_pmp_manager;
pub use nat_pmp_manager::{NatPmpEvent, NatPmpEventObserver, NatPmpFailureReason, NatPmpManager};

/// Pre-flight NAT-PMP reservation over a not-yet-published session:
/// reserve a pinned port on a candidate exit BEFORE
/// committing a make-before-break migration, so a pinned rule never
/// silently loses its port to a maintenance switch.
pub mod natpmp_preflight;

/// Split-default policy routing helper that routes Internet traffic via
/// the tunnel without overriding the kernel main routing table.
pub mod default_route_split;
pub mod lan_routes;
pub use default_route_split::force_route_cleanup;

// Trace prefix used by the start-sequence and pump-metrics debug logs.
// Format: `[warren-trace] T{N}={ms}ms <event>`. `N` increments at each
// step of `start()`, `ms` is the elapsed since `start_t`. Logs are at
// `debug` level so they stay out of release output; enable with
// `RUST_LOG=talpid_warren_tunnel=debug` when diagnosing a start/wait
// sequencing issue.
const TRACE_PREFIX: &str = "[warren-trace]";

/// INFO-level one-line connect summary. The per-phase T0-T8 traces stay
/// at debug; this single line is what production logs carry so connect
/// latency is attributable in the field without a debug rebuild.
fn connect_summary_line(
    mode: &str,
    prep_ms: u128,
    handshake_ms: u128,
    tun_ms: u128,
    routes_up_ms: u128,
    total_ms: u128,
) -> String {
    format!(
        "Warren connected in {total_ms}ms (mode={mode} prep={prep_ms}ms \
         handshake={handshake_ms}ms tun={tun_ms}ms routes+up={routes_up_ms}ms)"
    )
}

/// INFO-level one-line disconnect summary; total is the sum of the
/// phases (the teardown has no single wall-clock anchor).
fn disconnect_summary_line(
    down_event_ms: u128,
    natpmp_ms: u128,
    routes_ms: u128,
    tasks_ms: u128,
) -> String {
    let total = down_event_ms + natpmp_ms + routes_ms + tasks_ms;
    format!(
        "Warren disconnected in {total}ms (down_event={down_event_ms}ms \
         natpmp={natpmp_ms}ms routes={routes_ms}ms tasks={tasks_ms}ms)"
    )
}

/// Wall-clock ceiling on a tunnel handshake / first-dial wait.
///
/// A handshake that never completes (e.g. an exit that silently drops a
/// protocol-incompatible `Setup` instead of resetting the connection)
/// must never wedge the blocking tunnel thread forever: past this bound
/// the dial surfaces a recoverable [`Error::Handshake`] and the state
/// machine recovers on its own (retry, then a cancelable blocked state
/// once the flap detector settles). Bounds the multi-hop first-dial wait.
const HANDSHAKE_WAIT_BOUND: std::time::Duration = std::time::Duration::from_secs(150);

/// Parameters required to start a Warren tunnel.
///
/// Exit selection (`exit_addr`) is
/// provided upstream by the Warren-fork relay selector; the
/// `signing_key` is derived from the user's BIP39 mnemonic via
/// `warren_identity::derive_node_key` (auth wallet).
///
/// Note: `exit_addr.id` carries the exit's Ed25519 pubkey post-Quinn
/// migration, so the legacy separate `exit_id` parameter has been
/// folded into `exit_addr`.
///
/// Intentionally not `Clone`: the `signing_key` field carries secret
/// Ed25519 material and must be *moved* into the tunnel builder rather
/// than silently duplicated. Callers that need to store a copy of the
/// configuration alongside the live tunnel (e.g. for reconnect) must
/// clone only the fields they actually need, keeping secret-material
/// lifetime as narrow as possible.
pub struct WarrenTunnelParameters {
    /// Candidate addresses of the exit (UDP IPv4/IPv6) plus the exit's
    /// Ed25519 pubkey in `exit_addr.id`. Built by the relay selector
    /// from `exit-info.json` published by the exits.
    pub exit_addr: WarrenExitAddr,

    /// Stable 16-byte exit identifier (pubkey-pinning anchor). Sourced
    /// from `WarrenRelay::exit_id()` at selection time. The daemon's
    /// pubkey-pinning verify hook keys its lookup on this field so a
    /// legitimate Ed25519 rotation under the same `exit_id` triggers
    /// the mismatch warning while a wholesale new exit (new
    /// `exit_id`) starts a fresh TOFU pin.
    pub exit_id: RelayExitId,

    /// Forensic snapshot of the exit's location at
    /// selection time. Propagated to the TOFU pin row so
    /// the modal + `/v1/incidents/pubkey-mismatch` report carry the
    /// user-readable location. Empty string when Warren-mode is off
    /// or the relay list lacked geo information.
    pub country_code: String,
    /// Free-form city label associated with the
    /// selected exit. Empty string when no geo information is
    /// available.
    pub city: String,

    /// Client Ed25519 signing key (derived from the user's BIP39
    /// mnemonic). `talpid-warren-tunnel` never generates an ephemeral
    /// identity: the identity must be stable so reconnects re-attach
    /// to the same tunnel IP on the exit side.
    pub signing_key: SigningKey,

    /// Number of parallel QUIC connections to use. `1` = mono-conn
    /// (classic), `N > 1` = multi-flow bonding aggregated by identity
    /// on the exit side.
    pub n_connections: u8,

    /// The clock a dated setup is stamped with. `None` reads the device clock;
    /// the daemon passes the API's corrected clock, so an exit never refuses
    /// a time the API accepts.
    pub setup_clock: Option<SetupClock>,

    /// Client feature bitmask advertised in the `Setup` frame
    /// (cf. `warrenguard_wire::features`). `0` = IPv4 baseline.
    /// Combinable via OR: `IPV6`, `PORT_FORWARD`, ...
    pub features: u32,

    /// ALPN protocols (as bytes) offered in the QUIC/TLS handshake, in
    /// preference order. The multi-hop path negotiates ALPN from its own
    /// signed relay descriptor, so this is currently vestigial.
    pub alpn_protocols: Vec<Vec<u8>>,

    /// Multi-hop circuit. Always `Some` on a real connect: the daemon's
    /// circuit selection populates it with a 1-hop or 2-hop
    /// [`MultiHopConfig`] dialed via
    /// `warrenguard_transport::supervisor::MultiHopSupervisor` against the
    /// supplied first-hop relay. `None` fails closed ([`Error::NoCircuit`]):
    /// the fleet is multi-hop only, there is no direct datapath.
    ///
    /// Selecting multi-hop changes the firewall surface (the daemon
    /// only opens the relay endpoint, not the exit candidates) and the
    /// GUI tunnel endpoint (the exit is shown via `entry_endpoint`).
    /// Both wiring details live in
    /// `talpid_core::tunnel_state_machine::backend_params`.
    pub multi_hop: Option<MultiHopConfig>,

    /// Optional observer fired once per successful reconnect by the
    /// multi-hop supervisor (NOT on the initial connect). `None`
    /// disables the live `reconnect_count` surface; the daemon-side
    /// `ParametersGenerator` wires this to a closure that bumps its
    /// `WarrenStatusCache` so the Electron UI counter advances.
    pub on_reconnect: Option<warrenguard_transport::supervisor::ReconnectObserver>,

    /// Observer of the measured client->entry QUIC path RTT
    /// ([`warrenguard_transport::supervisor::PathRttObserver`]), fired by
    /// the multi-hop supervisor at session publish and close with the
    /// dialed relay's Ed25519 pubkey. The daemon's `ParametersGenerator`
    /// wires this to its client RTT store, the client-measured half of
    /// the shared path-aware selection. `None` disables the feed.
    /// Multi-hop only.
    pub on_path_rtt: Option<warrenguard_transport::supervisor::PathRttObserver>,

    /// ADR 36: invoked with the current multi-hop exit id when the exit
    /// signals an in-band maintenance drain, so the daemon can add it to a
    /// local avoid-set and the next (drain-triggered) reconnect migrates to a
    /// different exit. `None` disables exit-exclusion (the drain then falls
    /// back to a proactive reconnect + the ambient relay-list refresh).
    /// Wired by the daemon's `ParametersGenerator` to a closure that calls
    /// `record_warren_drained_exit`. Multi-hop only.
    pub on_exit_draining: Option<std::sync::Arc<dyn Fn([u8; 16]) + Send + Sync>>,

    /// ADR 36 (Option A): invoked once at tunnel start with this tunnel's
    /// [`WarrenMigrateHandle`], so the daemon can store it and later trigger
    /// a GAP-FREE cross-exit migration (`migrate_to`) off a draining exit
    /// instead of a break-before-make reconnect. The handle holds NO watch
    /// receiver, so storing it does not pin the supervisor alive across
    /// teardown. `None` disables gap-free migration (the drain then falls
    /// back to the proactive reconnect). Multi-hop only.
    pub warren_register_migrate_handle:
        Option<std::sync::Arc<dyn Fn(WarrenMigrateHandle) + Send + Sync>>,

    /// ADR 36 gap-free drain path: async daemon hook the drain reactor
    /// invokes with the DRAINING exit id after the anti-stampede jitter.
    /// The daemon records the exit in the avoid-set, re-selects a circuit
    /// that excludes it and, when a live migrate handle is registered,
    /// swaps the supervisor onto it via `MigrateHandle::migrate_to`
    /// (make-before-break). `true` = migration dispatched, the reactor
    /// skips the tunnel rebuild. `None` disables the gap-free path (the
    /// reactor always escalates the rebuild). Multi-hop only.
    pub warren_drain_migrate: Option<WarrenDrainMigrate>,

    /// Invoked by the in-tunnel egress liveness probe on
    /// verdict edges. `true` = the exit stopped forwarding (N consecutive
    /// in-tunnel probes dead while the QUIC session stays alive), `false`
    /// = egress recovered. The daemon wires this to
    /// `WarrenStatusCache::set_exit_egress_dead` so the UI can render the
    /// "interrupted" phase with an exit-not-forwarding cause. `None`
    /// keeps the probe running for its drain interaction but drops the
    /// status surface.
    pub on_egress_verdict: Option<std::sync::Arc<dyn Fn(bool) + Send + Sync>>,

    /// ADR 36 dial-refusal path: async daemon hook invoked when the node a
    /// dial terminates at deliberately refuses it (`CONNECTION_REFUSED` or a
    /// drain close), so the daemon moves a two-hop circuit to another entry
    /// for the same exit instead of redialing the refusing entry until the
    /// drain lifts. A one-hop circuit, whose refusing node is the exit, stays
    /// on the backoff. Rate limited process-wide by
    /// [`WARREN_DIAL_REFUSAL_COOLDOWN`]. `None` disables the reaction
    /// (refusals then retry on backoff until the ambient relay-list
    /// refresh removes the node). Multi-hop only.
    pub warren_dial_refused: Option<WarrenDialRefused>,

    /// Pre-swap gate run against a candidate exit before a
    /// make-before-break migration commits, so a pinned port is reserved
    /// on the candidate first (else the migration is aborted). `None`
    /// commits every overlap swap unconditionally. Wired by the daemon
    /// from its live port-forward config.
    pub warren_pre_swap_check: Option<warrenguard_transport::supervisor::PreSwapCheck>,

    /// Observer fired after a committed overlap migration,
    /// used to re-map NAT-PMP on the new exit immediately. `None` = not
    /// observed. Wired by the daemon.
    pub warren_on_overlap_swapped: Option<warrenguard_transport::supervisor::OverlapSwapObserver>,

    /// NAT-PMP port-forwarding configuration. `None` (default) disables
    /// the feature entirely; `Some` instructs the daemon-side
    /// `NatPmpManager` to spawn a `refresh_loop` against the exit's
    /// NAT-PMP server (RFC 6886, UDP/5351 of the tunnel gateway) once
    /// the tunnel is `Up`, and to tear it down on disconnect.
    ///
    /// Port-forwarding is Warren's headline differentiator since
    /// Mullvad and IVPN dropped the feature in 2023. The wire format
    /// and the exit-side service are out of scope here: this struct
    /// only carries the user's preference (toggle + lifetime +
    /// protocol) from the Settings UI down to the daemon-side manager.
    ///
    /// Not consumed inside `talpid-warren-tunnel` itself: the dispatcher
    /// only relays the field to the daemon-side `NatPmpManager` via
    /// the tunnel state machine. The structural mirror is intentional
    /// (parameters live in one struct).
    pub nat_pmp: Option<NatPmpConfig>,

    /// Observer invoked for every NAT-PMP event, tagged with the
    /// [`NatPmpRuleId`] of the rule that produced it (Mapped, Renewed,
    /// Failed, RateLimited, Cancelled). `None` short-circuits the manager
    /// spawn entirely (no observer = nowhere to forward events). The
    /// daemon wires this to a closure that records the per-rule event in
    /// the `WarrenStatusCache`, which drives the `NatPmpStatusUpdates`
    /// gRPC stream the Electron UI subscribes to. (A `Cancelled` event
    /// signals the daemon to drop that rule's mapping from the status.)
    pub nat_pmp_observer: Option<NatPmpMappingObserver>,

    /// Live-reconfig watch channel: every time the user toggles or
    /// edits a NAT-PMP setting in the Electron UI, the daemon pushes
    /// the new `Option<NatPmpConfig>` onto this watch. The tunnel
    /// monitor task listens on the receiver and applies the change
    /// without requiring the tunnel to reconnect:
    ///
    /// - `Some(cfg)` when previously `None` → spawn a fresh `NatPmpManager`.
    /// - `Some(cfg)` when previously `Some(other)` → call [`NatPmpManager::reconfigure`] to
    ///   release the old mapping and allocate a new one with `cfg`.
    /// - `None` when previously `Some(_)` → release the mapping and drop the manager.
    ///
    /// `None` here = the daemon did not wire live reconfig (typical
    /// in tests or in builds that pre-date the feature); the monitor
    /// task falls back to the original "params at tunnel start"
    /// behaviour. New code SHOULD always wire this channel - otherwise
    /// the user has to reconnect the tunnel to apply changes, which
    /// is the bug we're fixing.
    pub nat_pmp_control_rx: Option<tokio::sync::watch::Receiver<Option<NatPmpConfig>>>,

    /// Live client-side bandwidth ceiling in bits per second (`None`
    /// value = unlimited), driven by `Settings::warren_max_rate_bps`.
    /// The tunnel reads the current value at start via `borrow()` and
    /// follows later pushes without a reconnect (same discipline as
    /// `nat_pmp_control_rx`). `None` at the field level = the daemon
    /// did not wire the channel (tests): the tunnel runs uncapped.
    pub max_rate_control_rx: Option<tokio::sync::watch::Receiver<Option<u64>>>,

    /// The networks "Local network sharing" keeps outside the tunnel, as the
    /// tunnel state machine enforces them in the firewall, followed live.
    /// Routed to the main table ahead of the split-default on Linux (see
    /// [`lan_routes`]); `None` (tests, other platforms) adds no exception.
    pub lan_networks: Option<lan_routes::LanNetworks>,

    /// "VPN only for these apps": the routes carry only the included apps'
    /// traffic into the tunnel and leave the host's default route alone. Set
    /// by the tunnel state machine from the split mode it enforces, so the
    /// routes and the firewall always follow the same mode.
    pub include_only: bool,

    /// The uid of the wallet's owner, read when the direct peer-to-peer
    /// decision reads the host: only that account's applications may have
    /// a consenting mapping. `None` here, or answering `None`, allows none.
    pub direct_p2p_owner: Option<direct_p2p::OwnerUid>,

    /// The tunnel resolvers the system uses. An include-only tunnel on
    /// Windows routes them into the tunnel: the system resolver binds no
    /// address, so the physical default route would otherwise carry its
    /// queries. Set by the tunnel state machine alongside `include_only`.
    pub tunnel_resolvers: Vec<IpAddr>,

    /// DAITA v2 opt-in. When `true`, the client requests DAITA in its
    /// multi-hop setup (`IpRequest` `wants_daita`). The exit may then
    /// respond with an `IpAssign.daita_spec` describing the negotiated
    /// `maybenot` machine. Driven by the Mullvad upstream `wireguard.daita`
    /// toggle (single UI surface for both backends); the
    /// daemon-state-machine reads that boolean and forwards it
    /// verbatim through this field.
    pub enable_daita: bool,

    /// Require the post-quantum seal on every session of this tunnel: an
    /// exit whose signed descriptor offers no ML-KEM key fails the dial
    /// instead of sealing classically. Driven by the quantum-resistant tunnel
    /// setting.
    pub require_pq: bool,

    /// Anonymous v7 session tokens (Privacy Pass): the
    /// main session and every route session each open their own provider from
    /// it. When a provider yields a non-empty stack, the session presents
    /// `IpRequestV7` and the exit admits on a token, never learning the
    /// account pubkey. `None` (or an empty stack when no token is held this
    /// epoch) keeps the main session from coming up (it is tokens-only, see
    /// `MAIN_SESSION_ADMISSION`), and leaves every route session unavailable. The daemon sources this from its
    /// long-lived `warren_api::TokenManager`, which mints on a timer; a
    /// provider never mints and never consumes.
    pub session_tokens: Option<SessionTokenSource>,

    /// Per-rule port entitlements. When set, every
    /// NAT-PMP request carries the credential its rule's slot holds, and the
    /// exit bounds the subscriber's forwarded ports across the whole fleet
    /// instead of per session. `None`, or an exhausted batch, sends the request
    /// without an entitlement envelope, which the exit refuses (warren-core doc
    /// 105).
    pub port_entitlement_provider: Option<PortEntitlementProvider>,

    /// Per-app exits (`docs/app-routing.md`): the route sessions the daemon
    /// asks for, followed live, without a reconnect of the main session.
    /// `None` leaves every packet on the main session (tests, platforms
    /// without per-app exits).
    pub app_routes_rx: Option<tokio::sync::watch::Receiver<app_routes::AppRoutesPlan>>,

    /// Told the state of every route session whenever one of them changes.
    pub on_app_routes: Option<app_routes::AppRouteObserver>,

    /// Route admission by anchor as the token directory announces it.
    /// With per-app routes wired and a key on offer,
    /// the main session anchors and routes to the exits it lists are
    /// admitted against that anchor instead of a token each. `None` runs
    /// every route on tokens.
    pub route_admission: Option<std::sync::Arc<dyn app_routes::RouteAdmissionSource>>,

    /// The daemon's credentials refreshes. A main session that started
    /// before the route admission key or the tokens were at hand takes them
    /// up from here (see [`app_routes::main_anchor`]), and a route waiting for
    /// a token dials again at once. `None` leaves both to the next tunnel.
    pub credentials: Option<tokio::sync::watch::Receiver<app_routes::Credentials>>,

    /// Daemon cache directory, for the state a tunnel wants to survive a
    /// daemon restart without belonging in settings: the macOS carrier
    /// egress guard's per-network verdicts (`carrier_verdict_cache`) and the
    /// session placement the next tunnel asks for (`session_placement`).
    /// `None` (tests, other platforms) keeps both in memory only.
    pub cache_dir: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for WarrenTunnelParameters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No-log Warren: never log the full signing_key (secret material)
        // nor the full exit pubkey (session-PII). exit_id is operator
        // metadata (already public via signed relay list), safe to log.
        f.debug_struct("WarrenTunnelParameters")
            .field("exit_addr", &"<redacted>")
            .field("exit_id", &self.exit_id)
            .field("signing_key", &"<redacted>")
            .field("n_connections", &self.n_connections)
            .field("features", &format_args!("{:#010x}", self.features))
            .field("multi_hop", &self.multi_hop.as_ref().map(|_| "<redacted>"))
            .field(
                "on_reconnect",
                &self.on_reconnect.as_ref().map(|_| "<observer>"),
            )
            .field(
                "on_path_rtt",
                &self.on_path_rtt.as_ref().map(|_| "<observer>"),
            )
            .field("nat_pmp", &self.nat_pmp)
            .field(
                "nat_pmp_observer",
                &self.nat_pmp_observer.as_ref().map(|_| "<observer>"),
            )
            .field(
                "nat_pmp_control_rx",
                &self.nat_pmp_control_rx.as_ref().map(|_| "<watch-rx>"),
            )
            .field(
                "lan_networks",
                &self.lan_networks.as_ref().map(|_| "<watch-rx>"),
            )
            .field("include_only", &self.include_only)
            .field("tunnel_resolvers", &self.tunnel_resolvers.len())
            .field("enable_daita", &self.enable_daita)
            .field("require_pq", &self.require_pq)
            .field(
                "app_routes_rx",
                &self.app_routes_rx.as_ref().map(|_| "<watch-rx>"),
            )
            .field("route_admission", &self.route_admission.is_some())
            .field(
                "credentials",
                &self.credentials.as_ref().map(|_| "<watch-rx>"),
            )
            .finish()
    }
}

/// The anchor of this tunnel's main session: one whenever the tunnel can run
/// per-app routes (the daemon wires a plan into every desktop tunnel, with a
/// country set or not) and reads a token directory, so a country chosen
/// while connected gets its route without a reconnect of the main session.
/// Before the directory offered a key (a fresh daemon's first tunnel) the
/// anchor waits for it, and [`app_routes::main_anchor`] hands it over. A
/// tunnel that cannot run per-app routes (no plan wired) does not anchor.
fn route_anchor_for(params: &WarrenTunnelParameters) -> Option<RouteAnchorHandle> {
    params.app_routes_rx.as_ref()?;
    Some(app_routes::main_anchor::anchor_for(
        params.route_admission.as_ref()?.as_ref(),
    ))
}

/// Stable identity of a NAT-PMP port-forward rule, matching how the
/// exit allocator keys an allocation: `(internal_port, protocol)`. Two
/// rules sharing this pair would target the same exit-side mapping, so
/// the controller dedups on it (one [`NatPmpManager`]/refresh loop per
/// id). The suggested external port is a *property* of the rule, not
/// part of its identity (changing it reconfigures the same mapping).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NatPmpRuleId {
    /// Internal port the application binds locally (0 = unset).
    pub internal_port: u16,
    /// Transport protocol.
    pub protocol: NatPmpProto,
}

/// One port-forward rule the user wants active. The client may hold up
/// to the exit-enforced quota (`warrenguard_config::NATPMP_QUOTA_PER_CLIENT_IP`)
/// of these at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NatPmpRule {
    /// Transport protocol to map (UDP or TCP).
    pub protocol: NatPmpProto,
    /// Suggested external port. `0` lets the exit pick from its pool.
    pub suggested_external_port: u16,
    /// Internal port the application binds locally (0 = unset).
    pub internal_port: u16,
    /// True when `suggested_external_port` was injected from the sticky
    /// map ([`NatPmpConfig::with_sticky_ports`]) rather than pinned by
    /// the user. A sticky suggestion is best-effort: on the exit's
    /// strict port-conflict rejection the refresh loop downgrades to a
    /// server pick instead of failing the rule.
    pub sticky_suggestion: bool,
    /// The rule's requests leave from its internal port inside the tunnel
    /// (stable source port, for direct peer-to-peer). Meaningless for a
    /// TCP-only rule, which never consents.
    pub stable_source: bool,
}

impl NatPmpRule {
    /// Whether this rule's loop runs on the consent path: a stable source
    /// port asked for on a rule that maps UDP.
    #[must_use]
    pub fn consents(&self) -> bool {
        self.stable_source && self.protocol != NatPmpProto::Tcp
    }

    /// The dedup identity of this rule (see [`NatPmpRuleId`]).
    #[must_use]
    pub fn id(&self) -> NatPmpRuleId {
        NatPmpRuleId {
            internal_port: self.internal_port,
            protocol: self.protocol,
        }
    }
}

/// Daemon-side observer invoked for every NAT-PMP event, tagged with the
/// [`NatPmpRuleId`] of the rule that produced it, so the daemon can keep
/// a per-rule status entry (multi-port). The controller wraps this into a
/// per-rule [`NatPmpEventObserver`] for each [`NatPmpManager`] it spawns.
pub type NatPmpMappingObserver =
    std::sync::Arc<dyn Fn(NatPmpRuleId, NatPmpRuleEvent) + Send + Sync>;

/// What the daemon learns about one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NatPmpRuleEvent {
    /// An event of the rule's refresh loop, as the engine emitted it.
    Engine(NatPmpEvent),
    /// A mapping of an application on the direct peer-to-peer list, on the
    /// UDP port the application bound. Not a rule: it feeds no port the
    /// daemon carries to another exit, and it is not logged.
    Application(ApplicationMapping),
    /// The exit refused the rule's Map request as not authorized, and the
    /// controller asks again on its own after `retry_in_secs`.
    Refused {
        /// What the rule presented, which is what the refusal means.
        refusal: NatPmpRefusal,
        /// Seconds until the controller asks again.
        retry_in_secs: u32,
    },
}

/// What became of an application's mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationMapping {
    /// The exit forwards `external_port` to the application's port.
    Mapped { external_port: u16 },
    /// The lease ended: the socket closed, the application left the list, or
    /// the tunnel went down.
    Ended,
}

/// Why the exit refused a rule as not authorized, and when the controller
/// asks again: the policy every client shares.
pub use warren_standing::PortRefusal as NatPmpRefusal;

/// NAT-PMP port-forwarding configuration carried by
/// [`WarrenTunnelParameters::nat_pmp`].
///
/// Wired by the Electron UI through the gRPC `SetNatPmpSettings` rpc.
/// Default-disabled (the field is `None` upstream when `enabled =
/// false`) so existing user installs see no change in behaviour after
/// the upgrade.
///
/// Multi-port: [`Self::rules`] is the source of truth for which forwards
/// the controller maintains (one refresh loop per rule). The legacy
/// single-port fields (`protocol`/`suggested_external_port`/
/// `internal_port`) are retained so each per-rule [`NatPmpManager`] can
/// be driven by a single-rule `NatPmpConfig` built via
/// [`Self::for_rule`], and for backward compatibility with single-port
/// callers/tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NatPmpConfig {
    /// User-facing toggle. `false` is the default; when `false` the
    /// daemon-side controller maintains NO refresh loops.
    pub enabled: bool,
    /// Lifetime requested from the exit in seconds. The server clamps
    /// to its own `[60..3600]` range, so values outside that range will
    /// be silently capped server-side; UI offers `3600` (1h), `21600`
    /// (6h, ends up clamped), `86400` (24h, ends up clamped). The
    /// refresh loop renews at `granted / 2`.
    pub lifetime_secs: u32,
    /// The set of port-forward rules to maintain. The controller keeps
    /// one [`NatPmpManager`] per distinct [`NatPmpRuleId`].
    pub rules: Vec<NatPmpRule>,
    /// Legacy single-port protocol (drives a per-rule single config; see
    /// the struct docs).
    pub protocol: NatPmpProto,
    /// Legacy single-port suggested external port.
    pub suggested_external_port: u16,
    /// Legacy single-port internal port.
    pub internal_port: u16,
    /// Legacy single-port mirror of [`NatPmpRule::sticky_suggestion`]
    /// (set by [`Self::for_rule`] so the per-manager config carries the
    /// rule's suggestion origin).
    pub sticky_suggestion: bool,
    /// Monotonic re-map generation. Bumping it makes the per-rule config
    /// differ from the last applied one, forcing the controller to
    /// reconfigure (release + immediate re-request) past its debounce,
    /// without changing any mapping property. Used after a drain-driven
    /// exit migration so the mapping is re-created on the new exit NOW
    /// instead of at the next `lifetime/2` renewal. Client-internal,
    /// never on the wire.
    pub remap_epoch: u64,
    /// Applications whose UDP sockets get a stable source port, for direct
    /// peer-to-peer ([`crate::direct_p2p`]). Empty where the platform is not
    /// supported.
    pub direct_p2p_apps: Vec<String>,
}

impl NatPmpConfig {
    /// Default lifetime: 1 hour. Matches the exit-side allocator's
    /// maximum clamp ([60..3600] seconds), so the user gets the longest
    /// possible interval between renewals (renewal every 30 min).
    pub const DEFAULT_LIFETIME_SECS: u32 = 3600;

    /// Lifetime a rule with a stable source port asks for, renewed at half
    /// of it. A consenting mapping the exit never heard deleted (a lost
    /// delete, a daemon killed) then ends by itself within five minutes
    /// instead of an hour. Not shorter: past the first minute every renewal
    /// re-presents the rule's entitlement to the API (warren-exit
    /// `RESPEND_AFTER_SECS`), so this costs one API call per rule every
    /// 150 s, where a plain rule costs one every 30 min.
    pub const CONSENTING_LIFETIME_SECS: u32 = 300;

    /// Default disabled configuration; the daemon treats this as
    /// equivalent to `None` (no refresh loop spawned). Provided so
    /// callers can produce a `Some(NatPmpConfig::default_disabled())`
    /// for places that need to thread the config but not enable it.
    #[must_use]
    pub fn default_disabled() -> Self {
        Self {
            enabled: false,
            lifetime_secs: Self::DEFAULT_LIFETIME_SECS,
            rules: Vec::new(),
            protocol: NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 0,
            sticky_suggestion: false,
            remap_epoch: 0,
            direct_p2p_apps: Vec::new(),
        }
    }

    /// The set of rules the controller should maintain. Uses [`Self::rules`]
    /// when non-empty; otherwise synthesizes a single rule from the legacy
    /// flat fields (so single-port callers/tests that never populate `rules`
    /// keep working). Returns empty when nothing is configured.
    #[must_use]
    pub fn effective_rules(&self) -> Vec<NatPmpRule> {
        if !self.rules.is_empty() {
            return self.rules.clone();
        }
        // Legacy single-port fallback: only synthesize a rule when a port
        // was actually configured. A pristine config (0/0) yields no rules
        // so the controller spawns no managers (matches the settings-layer
        // `effective_rules`).
        if self.internal_port != 0 || self.suggested_external_port != 0 {
            return vec![NatPmpRule {
                protocol: self.protocol,
                suggested_external_port: self.suggested_external_port,
                internal_port: self.internal_port,
                sticky_suggestion: self.sticky_suggestion,
                stable_source: false,
            }];
        }
        Vec::new()
    }

    /// Build a single-rule config to drive one [`NatPmpManager`]: shares
    /// `enabled`/`lifetime_secs`, takes the protocol/ports from `rule`,
    /// and carries no nested `rules` (a manager only ever maps one port).
    #[must_use]
    pub fn for_rule(&self, rule: &NatPmpRule) -> Self {
        let lifetime_secs = if rule.consents() {
            self.lifetime_secs.min(Self::CONSENTING_LIFETIME_SECS)
        } else {
            self.lifetime_secs
        };
        Self {
            enabled: self.enabled,
            lifetime_secs,
            rules: Vec::new(),
            protocol: rule.protocol,
            suggested_external_port: rule.suggested_external_port,
            internal_port: rule.internal_port,
            sticky_suggestion: rule.sticky_suggestion,
            remap_epoch: self.remap_epoch,
            direct_p2p_apps: self.direct_p2p_apps.clone(),
        }
    }

    /// Returns a copy of this config with each auto rule's
    /// `suggested_external_port` overridden by the last-granted port from
    /// `sticky` (keyed by [`NatPmpRuleId`]), so an auto-mode forward keeps
    /// the same public port when the client moves to a new exit (the port
    /// "follows" the client). An explicit user pin
    /// (`suggested_external_port != 0`) is always preserved, and a sticky
    /// entry of `0` is ignored (the exit never grants port 0).
    ///
    /// A rule with a stable source port is left at `0`.
    ///
    /// The result expresses every forward through [`Self::rules`] (the
    /// legacy flat fields are reset to disabled defaults) so the
    /// controller drives it uniformly via [`Self::effective_rules`].
    #[must_use]
    pub fn with_sticky_ports(&self, sticky: &std::collections::HashMap<NatPmpRuleId, u16>) -> Self {
        let rules = self
            .effective_rules()
            .into_iter()
            .map(|mut rule| {
                // A rule with a stable source port never carries its port to
                // another exit, where the same public port would link the two.
                // On the same exit nothing is lost: a refresh suggesting no
                // port gets the one the rule last held there.
                if rule.suggested_external_port == 0
                    && !rule.consents()
                    && let Some(&port) = sticky.get(&rule.id())
                    && port != 0
                {
                    rule.suggested_external_port = port;
                    rule.sticky_suggestion = true;
                }
                rule
            })
            .collect();
        Self {
            enabled: self.enabled,
            lifetime_secs: self.lifetime_secs,
            rules,
            protocol: NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 0,
            sticky_suggestion: false,
            remap_epoch: self.remap_epoch,
            direct_p2p_apps: self.direct_p2p_apps.clone(),
        }
    }

    /// Default enabled configuration for first-time users: UDP, 1 hour
    /// lifetime, server picks the external port. Internal port is 0
    /// (UI must set the bind port before any application can actually
    /// receive traffic; the mapping itself is created regardless).
    #[must_use]
    pub fn default_enabled() -> Self {
        Self {
            enabled: true,
            lifetime_secs: Self::DEFAULT_LIFETIME_SECS,
            rules: Vec::new(),
            protocol: NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 0,
            sticky_suggestion: false,
            remap_epoch: 0,
            direct_p2p_apps: Vec::new(),
        }
    }
}

pub use warren_app_routes::MultiHopConfig;

mod error;
pub use error::{
    Error, FatalCause, HandshakeFailure, Refusal, RouteSetupFailure, TransientCause,
    TunSetupFailure,
};

/// Map an exit's definitive session rejection to a tunnel error.
///
/// Most rejections are classified recoverable on purpose: a `not-allowlisted`
/// rejection clears on its own once the exit's allowlist refresh picks up a
/// freshly-redeemed subscription. The state machine retries it with a growing
/// interval, and it asks the account API which of the two refusals this is: a
/// subscription the exit has not synced yet is waited out, and a wallet with
/// nothing to sync surfaces the carried `[EXPIRED_ACCOUNT]` token at once, as
/// a stable, cancelable blocked state (`talpid-core`'s
/// `tunnel_state_machine::exit_refusal`). The firewall kill-switch stays up
/// throughout, so a rejected session never leaks and never blackholes the user
/// into an uncancelable wedge.
///
/// [`RejectionReason::IpExhausted`] is deliberately left an ordinary
/// [`Error::BackendTransient`]: an exhausted address pool is a capacity
/// condition with nothing for the user to act on, so it must never be
/// surfaced as an account verdict. The growing retry interval alone keeps it
/// from hammering the exit.
///
/// A [`RejectionReason::Banned`] is the exception: the account is on the
/// signed, fleet-wide CRL, so retrying never self-heals (unlike a lapsed
/// subscription) and would only spin "Reconnecting" forever. It is routed to
/// the fatal [`Error::BackendFatal`] path with a `[BANNED*]` auth-failed
/// token, so the state machine surfaces a clear suspension the app localizes,
/// instead of an endless reconnect. Fatal still keeps the kill-switch up (it
/// enters a blocked error state, it does not open the tunnel). The ban carries
/// the exit's opaque product reason code, which selects a specific token
/// ([`BAN_REASON_PORT_FORWARDING`] -> `[BANNED_PORT_FORWARDING]`) so the app can
/// show a forwarded-port-specific message; any other/unknown code falls back to
/// the generic `[BANNED]` suspension.
///
/// A [`RejectionReason::DeviceLimit`] is fatal for the same reason: the
/// account already holds its maximum of simultaneous sessions (wallet-signed,
/// or every session token of the wallet in use elsewhere), so a redial meets
/// the same count until another device disconnects. It carries
/// `[TOO_MANY_CONNECTIONS]`, which the app renders as "too many simultaneous
/// connections" instead of an expired subscription. The match stays
/// exhaustive so a new engine reason is a compile error here, never a silent
/// expiry.
///
/// A [`RejectionReason::TokensRefusedWithoutReason`] is the engine's verdict on
/// a token walk no refusal of which said why, which is what an exit that
/// predates the typed token refusal answers for a token another device holds
/// as for one that does not verify. It stays the self-healing refusal, and
/// carries the device limit as what to surface once the account API reports
/// the subscription active.
fn reject_error(reason: RejectionReason) -> Error {
    match reason {
        RejectionReason::Banned(BAN_REASON_PORT_FORWARDING) => {
            Error::BackendFatal(FatalCause::BannedForPortForwarding(reason))
        }
        RejectionReason::Banned(_) => Error::BackendFatal(FatalCause::Banned(reason)),
        RejectionReason::IpExhausted => {
            Error::BackendTransient(TransientCause::AddressPoolExhausted(reason))
        }
        // A setup seen before at this exit: the path replayed it, a redial
        // sends a fresh one.
        RejectionReason::SetupReplayed => {
            Error::BackendTransient(TransientCause::SetupReplayed(reason))
        }
        // One exit refusing the clock may be that exit's own: retry, and let
        // `refusal_error` blame the device once a second exit says the same.
        RejectionReason::ClockSkew => {
            Error::BackendTransient(TransientCause::ClockRefusedOnce(reason))
        }
        // The engine ends a walk with `DeviceLimit` once every token was
        // refused as in use; a lone `SerialInUse` never reaches here, and
        // means the same thing if it does.
        RejectionReason::DeviceLimit | RejectionReason::SerialInUse => {
            Error::BackendFatal(FatalCause::DeviceLimit(reason))
        }
        RejectionReason::NotAllowlisted | RejectionReason::PolicyRefused => {
            Error::SessionRejected(Refusal {
                reason: expired_reason(reason),
                if_active: None,
                retry_while_unverified: false,
            })
        }
        RejectionReason::TokensRefusedWithoutReason => Error::SessionRejected(Refusal {
            retry_while_unverified: false,
            reason: expired_reason(reason),
            if_active: Some(format!(
                "[TOO_MANY_CONNECTIONS] exit refused every session token without a reason \
                 ({reason}) while the subscription is active"
            )),
        }),
    }
}

/// The split-default guard `install` puts in place for a tunnel whose relay
/// is `relay`, or the error that keeps the tunnel from reporting itself up
/// without a default route.
fn require_default_route<G>(
    relay: IpAddr,
    install: impl FnOnce(std::net::Ipv4Addr) -> anyhow::Result<G>,
) -> Result<G, Error> {
    let IpAddr::V4(relay_v4) = relay else {
        // The macOS split keys its cleanup on the relay's IPv4 host address,
        // so a placeholder there could delete an unrelated host route.
        return Err(Error::RouteSetup(RouteSetupFailure::RelayOverIpv6));
    };
    install(relay_v4).map_err(|e| Error::RouteSetup(RouteSetupFailure::DefaultRouteSplit(e)))
}

/// Token the app reads to tell the user the device clock is wrong, never an
/// account message.
const CLOCK_SKEW_REASON: &str = "[CLOCK_SKEW]";

/// The clock refusals of every tunnel this process starts: one exit refusing
/// the time may be that exit's clock, two different exits mean the device's.
static CLOCK_SKEW_TALLY: std::sync::LazyLock<
    parking_lot::Mutex<warrenguard_multihop::ClockSkewTally>,
> = std::sync::LazyLock::new(Default::default);

/// [`reject_error`] for a refusal by `exit`, with the clock rule applied
/// across tunnel restarts through `tally`.
fn refusal_error(
    tally: &mut warrenguard_multihop::ClockSkewTally,
    reason: RejectionReason,
    exit: warrenguard_wire::ExitId,
) -> Error {
    if reason == RejectionReason::ClockSkew
        && let warrenguard_wire::Retryability::Fatal(_) = tally.record(exit)
    {
        return Error::BackendFatal(FatalCause::ClockSkew(reason));
    }
    reject_error(reason)
}

fn expired_reason(reason: RejectionReason) -> String {
    format!(
        "[EXPIRED_ACCOUNT] exit rejected the session ({reason}); no active subscription, or \
         the exit has not yet synced a freshly-redeemed one"
    )
}

/// The exit's opaque ban-reason code (sealed on `RejectedBanned`) that means
/// "port-forwarding abuse". This mirrors the control-plane contract defined in
/// warren-core (`warren-exit-policy` `ban_reason_code::PORT_FORWARDING_ABUSE`);
/// keep the two in sync. Any other code maps to the generic suspension, so a
/// newer code the app does not recognize degrades safely.
const BAN_REASON_PORT_FORWARDING: u8 = 1;

/// Active Warren tunnel monitor.
///
/// API:
/// - [`Self::start`]: blocking factory (QUIC handshake + TUN setup + pump spawn).
/// - [`Self::wait`]: blocks until the daemon close-signal fires.
///
/// `start` performs the QUIC handshake via warren-tunnel, opens the
/// TUN through `args.tun_provider`, emits `InterfaceUp` then `Up`,
/// installs the routing override and spawns the bidirectional pump.
/// `wait` blocks on `tunnel_close_rx`, emits `Down`, uninstalls the
/// routing override and drains the pump.
pub struct WarrenTunnelMonitor {
    runtime: tokio::runtime::Handle,
    /// Backend-specific task handles: the multi-hop fanout (supervisor +
    /// uplink + downlink + guards). `wait()` aborts all of them on
    /// teardown and surfaces abnormal terminations through the same
    /// `Backend` error path.
    backend: MonitorBackend,
    /// Event sink towards the daemon state machine.
    event_hook: talpid_tunnel::EventHook,
    /// Oneshot from the daemon: fires to request tunnel shutdown.
    close_rx: futures::channel::oneshot::Receiver<()>,
    /// Guard for the split-default policy routing override. Installed
    /// after the Up events to force Internet traffic through the
    /// tunnel without breaking the daemon -> exit QUIC socket. Cleanup
    /// happens in `wait()` before the pump is aborted (mirrors the
    /// install order). `None` if no IPv4 next-hop IP was available.
    default_route_guard: Option<default_route_split::DefaultRouteSplitGuard>,
    /// Guard for the IPv6 split-default routing (`::/1` + `8000::/1` in
    /// the dedicated table). Installed when the exit allocated a tunnel v6
    /// (`metadata.ipv6_gateway.is_some()`). `None` when no v6 was assigned
    /// or on non-Linux. Torn down in `wait()` alongside the v4 guard; the
    /// firewall blocks native v6 regardless so a failed install never
    /// leaks.
    v6_route_guard: Option<default_route_split::DefaultRouteSplitV6Guard>,
    /// The shared local networks' routes outside the tunnel, removed in
    /// `wait()` after the split-default. `None` when the state machine
    /// wired no list.
    #[cfg(target_os = "linux")]
    lan_routes: Option<lan_routes::LanRoutes>,
    /// Mutually exclusive with [`Self::v6_route_guard`]: held while the tunnel
    /// carries no IPv6, to make global v6 unroutable rather than merely
    /// blocked. `None` when the exit allocated a tunnel v6, or when the
    /// install failed (v6 then stays firewall-blocked, so still no leak).
    v6_unreachable_guard: Option<default_route_split::Ipv6UnreachableGuard>,
    /// Lifecycle owner of the NAT-PMP refresh loop + event forwarder
    /// spawned after the tunnel is up. `None` when port-forwarding is
    /// disabled in the user settings (`params.nat_pmp.is_none()` OR
    /// `params.nat_pmp_observer.is_none()`) AND no live-reconfig
    /// control channel was provided. Dropping the field cancels the
    /// loop and aborts the forwarder.
    ///
    /// Mutually exclusive with [`nat_pmp_controller`]: the legacy path
    /// owns the managers directly here (one per port-forward rule); the
    /// live-reconfig path moves ownership into a controller task.
    nat_pmp_managers: Vec<NatPmpManager>,

    /// Live-reconfig controller task. Owns its own `NatPmpManager`
    /// internally and reacts to settings changes pushed via the
    /// daemon-side watch channel by calling
    /// [`NatPmpManager::reconfigure`] (live-swap, no tunnel
    /// reconnect). `Some` iff [`WarrenTunnelParameters::nat_pmp_control_rx`]
    /// was wired at tunnel start.
    ///
    /// Cancelling the task aborts the watch loop; the controller
    /// drops its owned manager on exit, which calls `cancel()` via
    /// the manager's `Drop` impl.
    nat_pmp_controller: Option<(
        tokio::task::JoinHandle<()>,
        std::sync::Arc<tokio::sync::Notify>,
    )>,

    /// The route sessions of per-app exits. `Some` iff
    /// [`WarrenTunnelParameters::app_routes_rx`] was wired.
    app_routes: Option<AppRoutesTask>,
    /// The consent path; dropped last, once the tunnel is torn down, which
    /// ends its session.
    consent: consent_session::ConsentSession,
}

/// The task keeping the route sessions in line with the daemon's plan.
struct AppRoutesTask {
    stop_tx: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    /// Hands the main session's anchor what later credentials bring.
    _credentials: Option<AbortOnDrop>,
}

/// A task that lives exactly as long as its owner.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How long the route sessions get to release the TUN device at teardown.
const APP_ROUTES_SHUTDOWN_BOUND: std::time::Duration = std::time::Duration::from_secs(2);

impl AppRoutesTask {
    /// Stops every route session and waits until they released the TUN
    /// device, which the next tunnel may reopen under the same name.
    async fn shutdown(self) {
        let _ = self.stop_tx.send(());
        let mut task = self.task;
        let abort = task.abort_handle();
        if tokio::time::timeout(APP_ROUTES_SHUTDOWN_BOUND, &mut task)
            .await
            .is_err()
        {
            abort.abort();
            let _ = tokio::time::timeout(APP_ROUTES_SHUTDOWN_BOUND, task).await;
        }
    }
}

/// Backend-specific task ownership.
///
/// [`MonitorBackend::MultiHop`] owns a 3-task fanout: the `MultiHopSupervisor` future (drives
/// connect+reconnect), the uplink pump (TUN -> multi-hop) and the downlink pump (multi-hop ->
/// TUN), wired together through a watch channel.
enum MonitorBackend {
    MultiHop {
        supervisor_handle: tokio::task::JoinHandle<()>,
        uplink_handle: tokio::task::JoinHandle<anyhow::Result<()>>,
        downlink_handle: tokio::task::JoinHandle<anyhow::Result<()>>,
        /// ADR-0006 idle-cover emitter (replaces the keep-alive PING with
        /// jittered dummies). `Some` only when idle cover is active; it holds a
        /// supervisor watch receiver, so it is aborted with the other
        /// receiver-holders before the pumps at teardown.
        cover_handle: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
        /// Migration watchdog task (route-change verification + the
        /// forced-reconnect/escalation fallbacks). Aborted FIRST during
        /// teardown: it holds a supervisor watch receiver and a control
        /// handle, which must not outlive the tunnel.
        watchdog_handle: tokio::task::JoinHandle<()>,
        /// IpAssign drift guard: escalates when a reconnect republishes
        /// a different exit-allocated IPv4 than the one the TUN holds.
        assign_guard_handle: tokio::task::JoinHandle<()>,
        /// ADR 36 drain reactor: proactively migrates off a draining exit
        /// before its maintenance hard-close deadline.
        drain_reactor_handle: tokio::task::JoinHandle<()>,
        /// Session-loss backstop: escalates when the supervisor stays
        /// without a published session (silent redial not landing), so
        /// the UI never shows Connected on a dead tunnel.
        liveness_handle: tokio::task::JoinHandle<()>,
        /// In-tunnel egress liveness probe. Catches the
        /// case RX-silence cannot: an exit that ACKs QUIC keep-alives
        /// but forwards nothing (drained / half-swapped rollout).
        egress_probe_handle: tokio::task::JoinHandle<()>,
        /// Channel through which the pump task reports the first fatal
        /// error (uplink/downlink/supervisor death). `wait()` consumes
        /// it to surface an abnormal pump termination. A retriable
        /// disconnect from the underlying
        /// QUIC connection does NOT push an error here: the supervisor
        /// absorbs it transparently and the pump tasks park on the
        /// watch channel until the supervisor re-publishes.
        pump_error_rx: tokio::sync::oneshot::Receiver<String>,
        /// Keeps the daemon's migrate handle usable for this tunnel's
        /// lifetime; `wait()` drops it as soon as the tunnel starts closing.
        migration_gate: peer_fence::MigrationGateGuard,
        /// Terminal-rejection signal from the supervisor. `wait()` races
        /// it so a mid-session policy rejection (the exit revokes the
        /// pubkey) surfaces as a clean, cancelable error state rather
        /// than an endless silent reconnect.
        supervisor_fatal_rx: tokio::sync::watch::Receiver<Option<RejectionReason>>,
        /// Dead-datapath escalation from the supervisor: consecutive
        /// watchdog-forced redials whose sessions carried zero downlink.
        /// `wait()` races it so the UI stops reporting Connected over a
        /// tunnel that carries nothing. The per-session egress probe
        /// cannot catch this (each forced redial resets it below its
        /// threshold); only the supervisor sees the cross-redial pattern
        /// (the carrier-blackhole failure mode).
        supervisor_datapath_dead_rx: tokio::sync::watch::Receiver<bool>,
        /// The supervisor's published session, kept so teardown can close
        /// the last one itself (see [`teardown_sessions`]). Holding it keeps
        /// the supervisor's no-receivers shutdown from firing, which teardown
        /// does not rely on: it aborts the supervisor.
        session_rx: tokio::sync::watch::Receiver<Option<std::sync::Arc<MultiHopBundle>>>,
    },
}

impl WarrenTunnelMonitor {
    /// Starts a Warren tunnel from `params` through the multi-hop path
    /// (`warrenguard_transport::supervisor::MultiHopSupervisor`). The Warren
    /// fleet is multi-hop only, so `params.multi_hop` is always `Some` on a
    /// real connect; a `None` fails closed with [`Error::NoCircuit`] rather
    /// than opening an unprotected direct datapath.
    ///
    /// Blocks the current thread until the underlying QUIC session is
    /// established and the TUN is up.
    ///
    /// # Errors
    ///
    /// [`Error::NoCircuit`] if no circuit was supplied; otherwise see
    /// [`Self::start_multi_hop`].
    pub fn start(
        params: &WarrenTunnelParameters,
        args: TunnelArgs<'_>,
        log_path: Option<&Path>,
    ) -> Result<Self, Error> {
        // Clone only the `multi_hop` field (which itself derives Clone)
        // rather than cloning the entire `WarrenTunnelParameters` struct
        // (which is intentionally not Clone to prevent signing_key copies).
        match params.multi_hop.as_ref().cloned() {
            Some(cfg) => Self::start_multi_hop(params, cfg, args, log_path),
            None => Err(Error::NoCircuit),
        }
    }

    /// Multi-hop path: spawn a `MultiHopSupervisor` that dials the
    /// first-hop relay with auto-reconnect, open a TUN with a
    /// deterministic IP derived from the client signing key, then wire
    /// the supervisor's [`ClientWatch`] into the uplink + downlink
    /// pumps.
    ///
    /// The supervisor + pumps live inside the returned monitor and
    /// terminate together when `wait()` aborts them. Reconnects across
    /// QUIC disconnects (idle timeout, peer reset, transient blip
    /// beyond the 180 s `max_idle_timeout`) are absorbed silently by
    /// the supervisor; the pump tasks park on the watch channel until
    /// the supervisor re-publishes a live session.
    ///
    /// # Errors
    ///
    /// - [`Error::Handshake`] if the supervisor cannot establish an initial session within the
    ///   bounded wait window.
    /// - [`Error::TunSetup`] if opening the TUN fails (privileges, interface name collision, kernel
    ///   module missing).
    /// - [`Error::BackendFatal`] for non-retriable supervisor errors (PKI, TLS provider setup),
    ///   bubbled up before any pump is spawned.
    fn start_multi_hop(
        params: &WarrenTunnelParameters,
        cfg: MultiHopConfig,
        args: TunnelArgs<'_>,
        _log_path: Option<&Path>,
    ) -> Result<Self, Error> {
        use std::sync::Arc;
        use warrenguard_backoff::Backoff;
        use warrenguard_transport::{
            supervised_pump::{
                ExitDrainingChannel, IpAssignChannel, run_downlink, run_downlink_with_daita,
                run_idle_cover, run_uplink, run_uplink_with_daita,
            },
            supervisor::{MultiHopSupervisor, SupervisorConfig},
        };

        let start_t = Instant::now();
        log::debug!(
            "{TRACE_PREFIX} T0=0ms phase=start_begin mode=multi_hop \
             enable_gso={} use_warren_obfuscation={}",
            cfg.enable_gso,
            cfg.use_warren_obfuscation
        );

        let runtime = args.runtime.clone();
        let mut event_hook = args.event_hook;
        // Take the daemon close receiver out of `args` up front so the
        // initial-dial wait below can race it: a Cancel / Disconnect issued
        // before the first session comes up must unwind this blocking thread
        // at once (otherwise the disconnect wedges until the daemon is
        // killed). It is handed to the running monitor for the steady-state
        // close once the dial succeeds.
        let mut close_rx = args.tunnel_close_rx;

        let relay_endpoint = cfg.relay.endpoint;
        // Clear any leaked split before dialing so the relay dial is not
        // routed into a dead TUN. See `force_route_cleanup`.
        default_route_split::force_route_cleanup();
        let bind_local_ip = multi_hop_bind_addr(relay_endpoint);

        // Spawn the supervisor and wait for the first successful dial
        // so the rest of the bootstrap (TUN, routing) has a live
        // session to anchor to.
        // The dual-role exit allocates this client's tunnel IPv4 and
        // routes downlink to that address, replying with an `IpAssign`
        // over the supervisor's reliable setup stream. The supervisor
        // publishes it on this channel BEFORE handing out the first
        // session, so by the time `initial_client` resolves below the
        // assigned IP is already available and the TUN can be opened
        // with it directly (no dynamic reassign needed; allocation is
        // pubkey-sticky so the IP survives reconnects).
        // Multi-hop `/v2` dual-stack: request a v6 alongside the v4 when
        // the user enabled IPv6 (the `IPV6` feature bit, set by
        // `warren_tunnel_params::features_for`). The exit MAY answer
        // v4-only; the firewall keeps native v6 blocked either way.
        let wants_ipv6 = (params.features & features::IPV6) != 0;
        let ip_assign_channel = IpAssignChannel::new();
        // ADR 36: the downlink pump publishes a mid-session `ExitDraining`
        // advisory here when the exit is drained for maintenance; the drain
        // reactor (spawned below) consumes it and proactively migrates off
        // the draining exit before its hard-close deadline.
        let exit_draining_channel = ExitDrainingChannel::new();
        // Carrier-socket bypass (Port Fail / TunnelCrack ServerIP fix). The
        // socket the supervisor applies this to is the one dialing the RELAY
        // (the only UDP peer the client speaks to directly), not the exit.
        // macOS: PREFER the `IP_BOUND_IF` bind (the leak-free escape, unlike the
        // `/32` route it does not let other apps reach the relay off-tunnel), but
        // do NOT trust it blindly. On a multi-interface host the bind can lose
        // ALL egress once the physical default becomes ifscoped (the
        // carrier-blackhole failure mode: sends succeed, zero packets on the wire).
        // The bind is resolved here and then VERIFIED post-route-swap by the
        // bootstrap egress guard below, which self-heals to the relay/32
        // `DefaultNode` route if nothing comes back. If the interface cannot be
        // resolved, `None` falls back to that same /32 escape (never
        // fail-closed; fail-closed here would take egress down).
        #[cfg(target_os = "linux")]
        let socket_bypass = Some(warren_carrier_socket_bypass(0));
        // macOS: the bind decision additionally consults the per-network
        // verdict cache: a network where the guard already proved the bind
        // black-holes skips it outright, going straight to the pre-v1.7.0
        // `/32` escape; any other network (proven bind or never seen) keeps
        // the bind and defers the guard to the background, so the connect
        // never waits on a probe window.
        #[cfg(target_os = "macos")]
        let (socket_bypass, carrier_probe_plan, carrier_interface, carrier_ifindex): (
            Option<warrenguard_tun_core::SocketBypass>,
            carrier_verdict_cache::CarrierProbePlan,
            String,
            Option<u32>,
        ) = {
            use carrier_verdict_cache::CarrierProbePlan;
            match runtime.block_on(discover_warren_carrier_network_macos(&args.route_manager)) {
                Some(net) => {
                    let ifindex = net.ifindex;
                    let plan = carrier_verdict_cache::plan_carrier_probe(
                        net.fingerprint,
                        params.cache_dir.as_deref(),
                    );
                    let bypass = match &plan {
                        CarrierProbePlan::SkipRouteOnly(_) => {
                            log::info!(
                                "Warren carrier egress guard: cached RouteOnly verdict for this \
                                 network; skipping the IP_BOUND_IF bind, using the /32 escape"
                            );
                            None
                        }
                        _ => Some(warren_carrier_socket_bypass(ifindex)),
                    };
                    (bypass, plan, net.interface, Some(ifindex))
                }
                None => (
                    None,
                    CarrierProbePlan::NoBind,
                    String::from("unresolved"),
                    None,
                ),
            }
        };
        #[cfg(target_os = "windows")]
        let socket_bypass = Some(warren_carrier_socket_bypass(
            runtime.block_on(discover_warren_phys_ifindex())?,
        ));
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let socket_bypass: Option<warrenguard_tun_core::SocketBypass> = None;
        // ADR-0006 idle cover on the multi-hop path, resolved from the
        // knob + DAITA coupling (DAITA already emits its own cover, so
        // idle cover yields to it).
        let mh_idle_cover = idle_cover_effective(
            warrenguard_config::knobs::idle_cover_enabled(),
            params.enable_daita,
        );
        // Every migration of this tunnel names its target relay to the
        // firewall before dialling it, and the relay it lands on alone once
        // swapped (see `peer_fence`).
        let fence = {
            let hook = event_hook.clone();
            Arc::new(peer_fence::PeerFence::new(
                &cfg.relay,
                Arc::new(move |peers| {
                    let mut hook = hook.clone();
                    Box::pin(async move { hook.on_event(TunnelEvent::PeerEndpoints(peers)).await })
                }),
            ))
        };
        // The first tunnel of a daemon run holds its main session until the
        // wallet's first refresh, so the session is admitted on a token and
        // anchors (see `FIRST_REFRESH_WAIT`). The firewall already lets the
        // daemon reach the API while connecting.
        if let Some(credentials) = params.credentials.clone()
            && params.session_tokens.is_some()
        {
            let waited = runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = &mut close_rx => false,
                    () = app_routes::main_anchor::first_refresh(
                        credentials,
                        app_routes::main_anchor::FIRST_REFRESH_WAIT,
                    ) => true,
                }
            });
            if !waited {
                return Err(Error::Handshake(HandshakeFailure::ClosedBeforeStart));
            }
        }
        let dialled_exit = cfg.exit.exit_id;
        // The consent path on the default circuit: stable-source rules send
        // their mapping requests through it, from their own port.
        let mut consent = consent_session::ConsentSession::new();
        let supervisor_config = SupervisorConfig {
            relay: Arc::new(cfg.relay.clone()),
            exit_id: cfg.exit.exit_id,
            exit_x25519_multihop_pubkey: cfg.exit.exit_x25519_multihop_pubkey,
            // The PQ X-Wing seal when the operational signature covers the
            // exit's ML-KEM key; `None` keeps the classical seal.
            exit_mlkem768_pubkey: cfg.signed_mlkem768_pubkey(),
            operational_pubkey: cfg.operational_pubkey,
            // Copy the signing key field-by-field rather than cloning the
            // parent WarrenTunnelParameters struct (which is not Clone).
            client_signing: SigningKey::from_bytes(&params.signing_key.to_bytes()),
            bind_addr: bind_local_ip,
            enable_gso: cfg.enable_gso,
            use_warren_obfuscation: cfg.use_warren_obfuscation,
            // Low ceiling on purpose. The default HANDSHAKE profile caps at
            // 15 s, which overshoots a network-change recovery: when the
            // physical link comes back the re-dial can be parked in a 15 s
            // backoff and miss the window, stretching a handover to ~20 s.
            // A 2 s ceiling re-dials within ~2 s of the link returning, so a
            // Wi-Fi <-> ethernet switch reconnects promptly. Cold start is
            // unaffected (the relay is normally reachable on the first try).
            backoff: Backoff::CLIENT_REDIAL,
            on_reconnect: params.on_reconnect.clone(),
            on_path_rtt: params.on_path_rtt.clone(),
            ip_assign_channel: Some(ip_assign_channel.clone()),
            wants_ipv6,
            // Advertise the DAITA opt-in on the v3 setup so the exit can grant
            // a maybenot machine for this session. Without this the client
            // never negotiates the defense and would pad nothing while the UI
            // claims protection.
            enable_daita: params.enable_daita,
            // ADR-0006: when idle cover is active the supervisor dials with the
            // fixed keep-alive PING disabled and the multi-hop cover emitter
            // (spawned below) refreshes the NAT mapping instead, removing the
            // 5s beacon. `mh_idle_cover` (resolved once, DAITA-coupled) drives
            // BOTH this dial config and the emitter, so they cannot disagree.
            idle_cover: mh_idle_cover,
            // Bonded connections: one QUIC connection is capped at the
            // per-flow bandwidth share of the client↔relay path (e.g.
            // ~400 Mbps on a 1 Gbps line whose 8-flow aggregate reaches
            // ~900). The supervisor bonds n_connections sessions under
            // one identity (sticky inner IP) and pins flows by 5-tuple
            // hash.
            n_connections: usize::from(params.n_connections).max(1),
            setup_clock: params.setup_clock.clone(),
            require_pq: params.require_pq,
            // The pre-swap NAT-PMP reservation and the
            // post-swap re-map observer are wired by the daemon from its
            // live port-forward config (next step); the transport carries
            // the hooks, `None` keeps the pre-hook behavior.
            // Wrapped so the consent path hears of an allowed swap before
            // the new session is published, never after.
            pre_swap_check: Some(consent.pre_swap_check(
                params.warren_pre_swap_check.clone(),
                |bundle: &Arc<MultiHopBundle>| *bundle.exit_id().as_bytes(),
            )),
            on_overlap_swapped: Some(peer_fence::swap_observer(
                Arc::clone(&fence),
                runtime.clone(),
                params.warren_on_overlap_swapped.clone(),
            )),
            socket_bypass,
            // ADR 36 dial-refusal path: a drained node answers every dial
            // with a deliberate refusal; without this hook the supervisor
            // backoff (0.3-2 s ceiling) hammers it until the drain lifts
            // (observed: 5160 refusals in 19 minutes during a fleet
            // rollout) and the user's connect stalls behind the retry
            // loop. The daemon hook moves a two-hop circuit off a refusing
            // entry, for the same exit; the cooldown keeps one reaction per
            // rollout wave instead of one per redial.
            //
            // `relay_id` is the entry of the target the supervisor holds when
            // it reports, which is not always the one it dialed: a refusal
            // from a dial still in flight when a retarget lands is charged to
            // the entry just moved to. That entry is then avoided for the
            // drain window and replaced once more, in front of the same exit;
            // the cooldown drops such a report when the retarget came from a
            // refusal less than a cooldown earlier.
            on_dial_refused: params.warren_dial_refused.clone().map(|hook| {
                Arc::new(
                    move |_hop: warrenguard_transport::multihop::DialRefusedHop,
                          relay_id: [u8; 16],
                          _exit_id: [u8; 16]| {
                        let now = warren_now_unix_secs();
                        let last =
                            LAST_DIAL_REFUSAL_UNIX.load(std::sync::atomic::Ordering::Relaxed);
                        if !dial_refusal_reaction_due(now, last) {
                            return;
                        }
                        LAST_DIAL_REFUSAL_UNIX.store(now, std::sync::atomic::Ordering::Relaxed);
                        let refused = WarrenRefusedEntry(relay_id);
                        let hook = hook.clone();
                        tokio::spawn(async move {
                            let retargeted = hook(refused).await;
                            log::info!(
                                "Warren dial refused by a drained node: retarget {}",
                                if retargeted {
                                    "dispatched (supervisor migrates on its next attempt)"
                                } else {
                                    "unavailable (one-hop circuit, or no other entry for \
                                     this exit); staying on backoff"
                                }
                            );
                        });
                    },
                ) as warrenguard_transport::supervisor::DialRefusedObserver
            }),
            // Anonymous v7 admission: the exit admits on a Privacy Pass token
            // and never learns the wallet. The main session is tokens-only
            // (`MAIN_SESSION_ADMISSION`): with no usable token it does not
            // come up, and the state machine retries once the refresh refills
            // the store.
            session_token_provider: params.session_tokens.as_ref().map(|open| open()),
        };
        let route_anchor = route_anchor_for(params);
        let (supervisor, mut client_rx) = MultiHopSupervisor::new(supervisor_config);
        consent.follow(&runtime, client_rx.clone());
        let supervisor = supervisor.with_session_admission(MAIN_SESSION_ADMISSION);
        let supervisor = match &route_anchor {
            Some(anchor) => supervisor.with_route_anchor(anchor.clone()),
            None => supervisor,
        };
        // A rebuilt tunnel continues the session the previous one held rather
        // than starting an independent one, so the exit keeps it on the same
        // inner address and everything keyed on that address (forwarded ports
        // above all) stays this client's. See `session_placement`.
        if let Some(cache_dir) = params.cache_dir.as_deref() {
            session_placement::SESSION_PLACEMENT.load_from(cache_dir);
        }
        if let Some((assigning_exit, assigned)) = session_placement::SESSION_PLACEMENT.recall() {
            log::debug!("{TRACE_PREFIX} resuming the session placement of the previous tunnel");
            supervisor.resume_session_placement(assigning_exit, assigned);
        }
        // The supervisor's own record of the placement names the exit that
        // assigned each address, which after a migration is not `cfg.exit`.
        let placement_rx = supervisor.placement_rx();
        // Subscribe to the supervisor's terminal-rejection signal BEFORE
        // `run()` consumes it. The exit publishes a rejection here (e.g.
        // pubkey not allowlisted) instead of letting the session masquerade
        // as a live "Connected" that silently carries no traffic.
        let mut supervisor_fatal_rx = supervisor.fatal_rx();
        let supervisor_datapath_dead_rx = supervisor.datapath_dead_rx();
        // The per-leg probe reading the leg counts are built on, which has to
        // be taken before `run()` consumes the supervisor.
        let leg_health_rx = supervisor.leg_health_rx();
        // Control handle for the migration watchdog's forced-reconnect
        // fallback; must be taken before `run()` consumes the supervisor.
        let supervisor_control = supervisor.handle();
        // Receiver-free, so the credentials follower never keeps the
        // supervisor alive past teardown.
        let main_resetup = supervisor.migrate_handle();
        let main_token_admission = supervisor.token_admission_rx();
        // ADR 36 (Option A): hand the daemon a migrate-only handle so a
        // drain-driven directory re-selection can swap this supervisor onto a
        // non-drained exit gap-free. Taken before `run()` consumes the
        // supervisor; the handle holds no watch receiver, so it never pins
        // this supervisor alive after teardown.
        // Opened once the state machine took `Up`, closed when this tunnel
        // goes away (the guard is held by the monitor, or dropped with a
        // failed start).
        let migration_gate = peer_fence::MigrationGate::default();
        let migration_gate_guard = migration_gate.closed_on_drop();
        if let Some(register) = params.warren_register_migrate_handle.as_ref() {
            let engine = supervisor.migrate_handle();
            register(WarrenMigrateHandle::new(
                &fence,
                migration_gate.clone(),
                // The circuit the daemon judges a move by is the one of the
                // published session, the same the drain reactor reads.
                exit_in_use::circuit_following(client_rx.clone()),
                Arc::new(move |target| engine.migrate_to(target)),
                runtime.clone(),
            ));
        }
        // Why the supervisor stopped (no routable entry, no usable token, or
        // anything else): sent right after the session watch it held has
        // closed.
        let (verdict_tx, mut verdict_rx) = tokio::sync::oneshot::channel::<SupervisorVerdict>();
        let supervisor_handle = runtime.spawn(async move {
            let verdict = match supervisor.run().await {
                Ok(()) => SupervisorVerdict::Other,
                Err(e) => {
                    log::warn!(
                        "{TRACE_PREFIX} multi-hop supervisor terminated with non-retriable error: {e:#}"
                    );
                    SupervisorVerdict::of(&e)
                }
            };
            let _ = verdict_tx.send(verdict);
        });

        let handshake_t = Instant::now();
        log::debug!(
            "{TRACE_PREFIX} T1={}ms phase=handshake_start (block_on supervisor first dial)",
            start_t.elapsed().as_millis()
        );
        // Bound the initial-dial wait (5 * Backoff::HANDSHAKE.max, ~150 s)
        // so a permanently-unreachable relay surfaces as a clean
        // Error::Handshake instead of hanging the state machine.
        let initial_wait_bound = HANDSHAKE_WAIT_BOUND;
        let initial_client: Arc<warrenguard_transport::bundle::MultiHopBundle> =
            runtime.block_on(async {
                let deadline = tokio::time::Instant::now() + initial_wait_bound;
                loop {
                    if let Some(c) = client_rx.borrow().clone() {
                        return Ok(c);
                    }
                    // A definitive rejection short-circuits the wait: the
                    // session will never come up under the current identity,
                    // so surface a clean (recoverable) error instead of
                    // blocking the full timeout.
                    if let Some(reason) = *supervisor_fatal_rx.borrow() {
                        return Err(refusal_error(&mut CLOCK_SKEW_TALLY.lock(), reason, dialled_exit));
                    }
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        return Err(Error::Handshake(HandshakeFailure::NoInitialSessionWithin(
                            initial_wait_bound,
                        )));
                    }
                    // Wake on whichever fires first: a Cancel, a live session,
                    // a rejection, or the timeout. The close signal is polled
                    // first (`biased`) so a Disconnect aborts the dial without
                    // waiting on the other branches.
                    tokio::select! {
                        biased;
                        _ = &mut close_rx => {
                            return Err(Error::Handshake(HandshakeFailure::ClosedDuringFirstDial));
                        }
                        changed = tokio::time::timeout(remaining, client_rx.changed()) => {
                            if changed.is_err() {
                                return Err(Error::Handshake(
                                    HandshakeFailure::NoInitialSessionWithin(initial_wait_bound),
                                ));
                            }
                            if matches!(changed, Ok(Err(_))) {
                                let verdict = match tokio::time::timeout(
                                    SUPERVISOR_VERDICT_WAIT,
                                    &mut verdict_rx,
                                )
                                .await
                                {
                                    Ok(Ok(verdict)) => verdict,
                                    _ => SupervisorVerdict::Other,
                                };
                                return Err(initial_session_closed(verdict));
                            }
                        }
                        _ = supervisor_fatal_rx.changed() => {
                            if let Some(reason) = *supervisor_fatal_rx.borrow() {
                                return Err(refusal_error(&mut CLOCK_SKEW_TALLY.lock(), reason, dialled_exit));
                            }
                        }
                    }
                }
            })?;
        // An admitted setup proves the clock good enough somewhere.
        CLOCK_SKEW_TALLY.lock().admitted();
        log::debug!(
            "{TRACE_PREFIX} T2={}ms phase=handshake_done elapsed_handshake={}ms session_kind=MultiHop",
            start_t.elapsed().as_millis(),
            handshake_t.elapsed().as_millis()
        );
        // DAITA capability echo, read off the primary session's setup response
        // before the strong reference is dropped. `Some` selects the
        // DAITA-aware pumps below; `None` runs the plain pumps AND records
        // the defense as inactive (`daita_active` on the metadata), so the
        // Connected state never claims a protection that is not running.
        let daita_shared =
            multi_hop_daita_shared(params.enable_daita, initial_client.primary().daita_spec())?;
        let daita_active = daita_shared.is_some();
        // Drop the strong reference; the watch channel still holds one.
        // Lets `MultiHopClient::close` on the watch path release cleanly
        // when the supervisor swaps in a fresh session.
        drop(initial_client);

        // Build a TUN config with a deterministic IP derived from the
        // client pubkey. Multi-hop /v1 has no server-side IP allocator
        // (the relay never holds the HPKE key, the exit talks ciphertext
        // only), so the client picks its own slot inside
        // `warrenguard_config::TUNNEL_POOL_CIDR` (`10.66.0.0/16`).
        //
        // Derivation: octet C, D = pubkey[0], pubkey[1].max(2). Skips
        // `10.66.X.0` (network), `10.66.X.1` (gateway) and the content-blocking
        // resolvers. Collision odds across two clients on the same exit are
        // ~1/65 000.
        // A future revision will replace this with a coordinated allocator
        // (subscription-bound, persisted exit-side).
        let pubkey_bytes = params.signing_key.verifying_key().to_bytes();
        // Prefer the exit-allocated IPv4 (published on the setup-stream
        // IpAssign during the first dial). Fall back to the pubkey-derived
        // self-slot only if the exit ran without an allocator or the setup
        // round-trip fell back to its bootstrap path.
        // `/v2` dual-stack: the same setup-stream `IpAssign(V2)` carries
        // the exit-allocated v6 when one was negotiated. `None` keeps the
        // TUN v4-only (firewall blocks native v6 - no leak).
        let (tun_ip, tun_ipv6) = match *ip_assign_channel.subscribe().borrow_and_update() {
            Some(spec) => {
                // Capability echo: if we asked for v6 but the exit did not
                // grant one (`assigned_v6` is None), surface it LOUDLY
                // instead of silently going v4-only. The presence of
                // `assigned_v6` is the exit's authoritative answer.
                if wants_ipv6 && spec.assigned_v6.is_none() {
                    log::warn!(
                        "{TRACE_PREFIX} IPv6 was requested but this exit did NOT grant it; \
                         staying IPv4-only. IPv6 is UNAVAILABLE on this exit - surfaced, \
                         not a silent fallback."
                    );
                }
                // no-log: the line names no address, see tun_address_line
                log::info!("{}", tun_address_line(&spec));
                if let Some((assigning_exit, assigned)) = *placement_rx.borrow() {
                    session_placement::SESSION_PLACEMENT.remember(assigning_exit, assigned);
                }
                (
                    spec.assigned,
                    if wants_ipv6 { spec.assigned_v6 } else { None },
                )
            }
            None => {
                log::info!(
                    "{TRACE_PREFIX} multi-hop TUN using pubkey-derived IPv4 (no exit IpAssign yet)"
                );
                (derive_multi_hop_tun_ip(&pubkey_bytes), None)
            }
        };
        let tun_config = build_multi_hop_tun_config(tun_ip, tun_ipv6);

        let tun_t = Instant::now();
        let tun = {
            let mut provider = args
                .tun_provider
                .lock()
                .map_err(|_| Error::TunSetup(TunSetupFailure::ProviderPoisoned))?;
            *provider.config_mut() = tun_config.clone();
            provider
                .open_tun()
                .map_err(|e| Error::TunSetup(TunSetupFailure::Open(e)))?
        };
        // No inner address: the exit keys the session on it (see
        // `tun_address_line`).
        log::debug!(
            "{TRACE_PREFIX} T3={}ms phase=tun_opened elapsed_tun={}ms iface={}",
            start_t.elapsed().as_millis(),
            tun_t.elapsed().as_millis(),
            tun.interface_name()
                .unwrap_or_else(|_| "<unknown>".to_owned()),
        );

        let metadata = build_tunnel_metadata(&tun, &tun_config, daita_active);
        #[cfg(not(target_os = "windows"))]
        let async_device = tun.into_inner().into_async_device();
        // On Windows, WindowsTun::into_inner() already yields a tun08::AsyncDevice
        // (cf. talpid-tunnel/src/tun_provider/windows.rs); no into_async_device() hop.
        #[cfg(target_os = "windows")]
        let async_device = tun.into_inner();
        // Client-side bandwidth ceiling (`Settings::warren_max_rate_bps`):
        // both pump directions pass the limiter's gate through the
        // wrapped device. The wrapper is installed unconditionally (one
        // relaxed atomic load per packet when uncapped) so a later
        // watch push can engage the cap without a reconnect.
        let rate_limiter = rate_limiter::TunnelRateLimiter::new();
        if let Some(rate_rx) = params.max_rate_control_rx.clone() {
            rate_limiter.set_rate_bps(*rate_rx.borrow());
            let limiter = rate_limiter.clone();
            let mut rate_rx = rate_rx;
            runtime.spawn(async move {
                while rate_rx.changed().await.is_ok() {
                    let bps = *rate_rx.borrow();
                    log::info!(
                        "Warren max-rate cap updated: {}",
                        bps.map_or("unlimited".to_owned(), |b| format!("{b} bps"))
                    );
                    limiter.set_rate_bps(bps);
                }
            });
        }
        let packet_device = rate_limiter.wrap(MullvadTunPacketDevice::new(async_device));
        // Per-app exits: the router sits between the TUN device and every
        // session. It stays inactive, one atomic load per packet, until the
        // daemon routes an app, and the route sessions write their downlink
        // through the same rate-limited device as the main session.
        let routing_table = app_routes::RoutingTable::new(app_routes::HostResolver::new());
        // The consent path sits above the router: the default circuit's
        // packets only, never a routed or an excluded application's. The
        // guard above it tells the path of a move to another exit before the
        // uplink hands a packet to the new session.
        let main_exit: consent_session::ExitSource = {
            let sessions = client_rx.clone();
            Arc::new(move || {
                sessions
                    .borrow()
                    .as_ref()
                    .map(|bundle| *bundle.exit_id().as_bytes())
            })
        };
        let main_device = consent.guard(
            consent.wrap(app_routes::RoutedTun::new(
                packet_device.clone(),
                Arc::clone(&routing_table),
            )),
            Arc::clone(&main_exit),
        );
        consent.up(tun_ip);

        // Startup event sequence - order is load-bearing:
        //
        // 1. InterfaceUp  - installs the Connecting-state firewall; emitted BEFORE routing so the
        //    firewall fence is in place before any route change could let traffic escape via the
        //    physical NIC.
        // 2. add_routes   - relay bypass + split-default installed.
        // 3. DefaultRouteSplitGuard::install - policy route table 100.
        // 4. TunnelEvent::Up - signals "Connected" to the UI only after the default route already
        //    points at the TUN.
        log::debug!(
            "{TRACE_PREFIX} T4={}ms phase=interfaceup_emit (multi-hop, firewall fence up, routes pending)",
            start_t.elapsed().as_millis()
        );
        let events_t = Instant::now();
        runtime.block_on(async {
            event_hook
                .on_event(TunnelEvent::InterfaceUp(
                    metadata.clone(),
                    AllowedTunnelTraffic::All,
                ))
                .await;
        });
        log::debug!(
            "{TRACE_PREFIX} T4b={}ms phase=interfaceup_consumed elapsed_interfaceup={}ms (multi-hop)",
            start_t.elapsed().as_millis(),
            events_t.elapsed().as_millis()
        );

        // Routing install: bypass the relay endpoint IP (the only UDP
        // peer the daemon reaches on the data plane), then split-default
        // on the TUN.
        // Linux: the marked carrier socket reaches
        // the relay via the main table's default route (fwmark ip-rule), so no
        // `<relay_ip>/32` bypass route is posted. The split lives in table 100.
        #[cfg(target_os = "linux")]
        let routes: Vec<RequiredRoute> = Vec::new();
        // macOS: with the `IP_BOUND_IF` bind active the carrier escapes by
        // SOCKET, so the leaky relay/32 DefaultNode exception is NOT pre-installed
        // (that is the Port Fail / TunnelCrack shape we are removing); the
        // bootstrap egress guard adds it later ONLY if the bind is proven to
        // black-hole. When the bind could not be resolved (`socket_bypass` is
        // `None`) fall back to the pre-v1.7.0 escape: the relay/32 DefaultNode
        // route must be live BEFORE the 0/0 redirect lands, because the
        // wildcard-bound QUIC socket has no interface pin and talpid-routing
        // applies the tunnel default first within one add_routes call. Two
        // ordered calls make that window zero.
        #[cfg(target_os = "macos")]
        let (macos_bypass_routes, routes) = {
            let (bypass, defaults) = build_warren_tunnel_routes_macos_ordered(
                &metadata.interface,
                &[cfg.relay.endpoint.ip()],
            );
            if socket_bypass.is_some() {
                (Vec::new(), defaults)
            } else {
                (bypass, defaults)
            }
        };
        // Windows: routing fully owned by the warrenguard-winroute native
        // Win32 IP Helper API via `DefaultRouteSplitGuard::install` below;
        // talpid-routing gets an empty set to avoid double-install.
        #[cfg(target_os = "windows")]
        let routes: Vec<RequiredRoute> = Vec::new();
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let routes: Vec<RequiredRoute> = {
            log::warn!("Warren multi-hop tunnel routing not yet implemented for this platform.");
            Vec::new()
        };

        let route_manager = args.route_manager.clone();
        let routes_t = Instant::now();
        log::debug!(
            "{TRACE_PREFIX} T5={}ms phase=routes_add_start (multi-hop)",
            start_t.elapsed().as_millis()
        );
        let metadata_iface_for_log = metadata.interface.clone();
        let routes_installed = runtime.block_on(async move {
            #[cfg(target_os = "macos")]
            route_manager
                .add_routes(macos_bypass_routes.into_iter().collect())
                .await
                .map_err(RouteSetupFailure::RelayBypass)?;
            route_manager
                .add_routes(routes.into_iter().collect())
                .await
                .map_err(RouteSetupFailure::TunnelRoutes)?;
            log::info!("Warren multi-hop tunnel routes installed (tun={metadata_iface_for_log})");
            Ok::<(), RouteSetupFailure>(())
        });
        if let Err(reason) = routes_installed {
            supervisor_handle.abort();
            return Err(Error::RouteSetup(reason));
        }
        log::debug!(
            "{TRACE_PREFIX} T6={}ms phase=routes_added elapsed_routes={}ms (multi-hop)",
            start_t.elapsed().as_millis(),
            routes_t.elapsed().as_millis()
        );

        // Multi-hop split-default install via the `default_route_split` facade.
        // On Linux/Windows the carrier's escape is keyed on the socket (see
        // `socket_bypass` above), not the destination, so it is agnostic to
        // which peer the supervisor currently dials; on multi-hop that peer
        // is the *relay* (first hop), not the exit, since it is the only UDP
        // peer the client speaks to directly.
        // The shared local networks go outside the tunnel before the split
        // takes the default route, so none of them is ever routed into it.
        #[cfg(target_os = "linux")]
        let lan_routes = params
            .lan_networks
            .clone()
            .map(|lan| runtime.block_on(lan_routes::LanRoutes::start(lan)));
        let include_only = params.include_only;
        let tunnel_resolvers = params.tunnel_resolvers.clone();
        let tunnel_resolvers_v6 = params.tunnel_resolvers.clone();
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let default_route_guard = {
            let tun_name_for_split = metadata.interface.clone();
            match require_default_route(relay_endpoint.ip(), |v4| {
                runtime.block_on(default_route_split::install_v4(
                    v4,
                    &tun_name_for_split,
                    include_only,
                    &tunnel_resolvers,
                ))
            }) {
                Ok(guard) => Some(guard),
                Err(e) => {
                    supervisor_handle.abort();
                    return Err(e);
                }
            }
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let default_route_guard: Option<default_route_split::DefaultRouteSplitGuard> = None;

        // Multi-hop `/v2` dual-stack: route `::/1` + `8000::/1` into the
        // TUN's dedicated table so the exit-allocated tunnel v6 carries
        // user traffic. Installed only when the exit allocated a v6
        // (`ipv6_gateway` set in `build_multi_hop_tun_config`). The relay
        // transport is IPv4, so there is no v6 endpoint to except. A
        // failed install is non-fatal: the firewall keeps native IPv6
        // blocked, so v6 is non-functional but never leaks.
        let v6_route_guard = if metadata.ipv6_gateway.is_some() {
            let tun_name_for_v6 = metadata.interface.clone();
            runtime
                .block_on(async move {
                    default_route_split::install_v6(
                        None,
                        &tun_name_for_v6,
                        include_only,
                        &tunnel_resolvers_v6,
                    )
                    .await
                })
                .map(Some)
                .unwrap_or_else(|e| {
                    log::warn!(
                        "Warren multi-hop: failed to install IPv6 split-default: {e}. \
                         Native IPv6 stays firewall-blocked (no leak), v6 non-functional."
                    );
                    None
                })
        } else {
            None
        };

        // The other half of the same decision: with no tunnel v6, declare
        // global IPv6 unreachable so the host stops choosing it. The firewall
        // already blocks it, but blocking is not the same as being unroutable:
        // the in-tunnel resolver answers AAAA for every dual-stack host, and on
        // macOS a blocked v6 connect can report success and fail on the first
        // send, which strands the request instead of falling back to IPv4.
        // Non-fatal, exactly like the guard above: without it v6 is merely
        // slow, never leaked.
        let v6_unreachable_guard = if metadata.ipv6_gateway.is_none() {
            runtime
                .block_on(default_route_split::Ipv6UnreachableGuard::install())
                .map(Some)
                .unwrap_or_else(|e| {
                    log::warn!(
                        "Warren: failed to make native IPv6 unreachable: {e}. \
                         It stays firewall-blocked (no leak), but dual-stack \
                         destinations may be slow to fall back to IPv4."
                    );
                    None
                })
        } else {
            None
        };

        // The monitor's single-shot reconnect channel, created here because the
        // carrier egress guard below is the first task that may need it; the
        // pumps and the other guards take clones of it further down.
        let (pump_error_tx, pump_error_rx) = tokio::sync::oneshot::channel::<String>();
        let pump_error_tx: reconnect_signal::PumpErrorTx =
            std::sync::Arc::new(std::sync::Mutex::new(Some(pump_error_tx)));

        // macOS carrier egress guard (the carrier-blackhole failure mode):
        // now that the default route points at the TUN, VERIFY that the
        // carrier actually egresses, in WHICHEVER configuration is live. The
        // guard always runs AFTER `Up`, in the background, so the connect
        // never waits on it: on a black-holing bind it records `RouteOnly`
        // and ends the session through the channel above (about 2 s after
        // `Up`, once per network per verdict TTL), so the reconnect skips the
        // bind and pre-installs the `/32` escape before the tunnel default.
        //
        // A cached-RouteOnly network skipped the bind above, and it is
        // verified all the same: a verdict that stops being measured stops
        // being true. Skipping the guard there is what let a host whose `/32`
        // escape was ALSO dead sit "Connected" over a carrier that reached
        // nothing, across eleven reconnects and three exits, with no line in
        // the log naming it (forum topic 125, 2026-08-12). The dead-path
        // escalation is the backstop, never the diagnosis: it redials, which
        // cannot fix an escape that does not egress.
        #[cfg(target_os = "macos")]
        {
            use carrier_verdict_cache::CarrierProbePlan;
            let spawn_guard =
                |verify_only: bool, recorder: carrier_verdict_cache::VerdictRecorder| {
                    let mut guard_io = carrier_egress_guard::RealEgressGuardIo {
                        client_rx: client_rx.clone(),
                    };
                    let carrier_interface = carrier_interface.clone();
                    let relay_endpoint = cfg.relay.endpoint;
                    let relay_id = cfg.relay.relay_id;
                    let tun_ip = std::net::IpAddr::V4(tun_ip);
                    let dial_refused = params.warren_dial_refused.clone();
                    let pump_error_tx = pump_error_tx.clone();
                    runtime.spawn(async move {
                        let report = if verify_only {
                            carrier_egress_guard::run_escape_verify_guard(&mut guard_io).await
                        } else {
                            carrier_egress_guard::run_bootstrap_guard(&mut guard_io).await
                        };
                        let outcome = report.outcome;
                        log::info!(
                            "{TRACE_PREFIX} phase=carrier_egress_guard_background \
                         outcome={outcome:?} (verified after Up)"
                        );
                        // Only worth its two syscalls on a verdict that needs
                        // explaining; a confirmed carrier has already answered
                        // the question the probe asks. And never without a real
                        // interface index: index 0 is the UNSPECIFIED one, so
                        // probing with it would silently measure an unbound
                        // socket and report it as the bound configuration.
                        // Unreachable in practice (an unresolved index yields
                        // `NoBind`, which spawns no guard at all), stated here
                        // because the failure it would cause is a wrong
                        // diagnosis rather than an error.
                        let routes = carrier_ifindex
                            .filter(|_| {
                                matches!(
                                    outcome,
                                    carrier_egress_guard::GuardOutcome::BindBlackholed
                                        | carrier_egress_guard::GuardOutcome::EscapeAlsoDead
                                )
                            })
                            .map(|ifindex| {
                                carrier_egress_guard::probe_carrier_routes(
                                    relay_endpoint,
                                    ifindex,
                                    tun_ip,
                                )
                            });
                        carrier_egress_guard::log_guard_outcome(report, &carrier_interface, routes);
                        // Record BEFORE ending the session: the reconnect reads
                        // the verdict cache from disk to choose its plan, and a
                        // cold read there would re-arm the bind that just died.
                        recorder.record(outcome);
                        if let Some(reason) =
                            carrier_egress_guard::dead_carrier_ends_the_session(outcome)
                        {
                            log::warn!(
                                "Warren carrier egress guard: escalating to the state machine: \
                                 {reason}"
                            );
                            reconnect_signal::escalate(
                                &pump_error_tx,
                                format!("carrier bind black-holed: {reason}"),
                            );
                        }
                        warren_react_to_dead_carrier(outcome, routes, relay_id, dial_refused).await;
                    });
                };
            match carrier_probe_plan {
                CarrierProbePlan::Background(recorder) => {
                    spawn_guard(false, recorder);
                    log::info!(
                        "{TRACE_PREFIX} T6b={}ms phase=carrier_egress_guard \
                         outcome=DeferredToBackground",
                        start_t.elapsed().as_millis()
                    );
                }
                CarrierProbePlan::SkipRouteOnly(recorder) => {
                    spawn_guard(true, recorder);
                    log::info!(
                        "{TRACE_PREFIX} T6b={}ms phase=carrier_egress_guard \
                         outcome=CachedRouteOnly (bind skipped, /32 escape pre-installed, \
                         escape verified after Up)",
                        start_t.elapsed().as_millis()
                    );
                }
                CarrierProbePlan::NoBind => {}
            }
        }

        // Emit TunnelEvent::Up now that routes AND the split-default guard
        // are fully installed. The UI transitions to "Connected" only after
        // the default route already points at the TUN.
        // Do NOT emit Up before routing: it reopens the physical-NIC leak window.
        log::debug!(
            "{TRACE_PREFIX} T7={}ms phase=up_emit (routes+split-default installed, emit Up, multi-hop)",
            start_t.elapsed().as_millis()
        );
        runtime.block_on(peer_fence::announce_up(
            &mut event_hook,
            metadata.clone(),
            &migration_gate,
        ));
        log::debug!(
            "{TRACE_PREFIX} T7b={}ms phase=up_consumed (Connected state signaled to UI, multi-hop)",
            start_t.elapsed().as_millis()
        );

        // Post-connect health sampler. DPLPMTUD needs a few RTTs to settle, so
        // sampling at Up would flag every network as reduced; the verdict
        // is measured 4 s post-Up and republished as a metadata refresh
        // only when it changes (quantized to 16-byte steps against
        // boundary flap). The pumps clamp MSS and reflect PMTUD on
        // reduced paths regardless; this only surfaces the state to the
        // UI as the ReducedMtu feature indicator.
        //
        // The same tick carries the count of legs that do not deliver: a leg
        // whose frames stop getting through leaves the tunnel Connected and
        // merely slower, so nothing else names it. `leg_stall` says what
        // counts as delivering. Both are indicators; neither takes any action
        // on the datapath.
        {
            let mut sampler_hook = event_hook.clone();
            let mut sampler_rx = client_rx.clone();
            let sampler_meta = metadata.clone();
            let tun_mtu = usize::from(tun_config.mtu);
            runtime.spawn(async move {
                let mut last: Option<u16> = None;
                let mut legs_published = leg_stall::DebouncedLegCounts::default();
                let mut previous_legs: Vec<leg_stall::LegDatagrams> = Vec::new();
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                loop {
                    let bundle = sampler_rx.borrow().clone();
                    if let Some(bundle) = bundle {
                        let inner = bundle.max_inner_payload();
                        let verdict = (inner < tun_mtu)
                            .then(|| u16::try_from(inner & !15).unwrap_or(u16::MAX));
                        let current_legs: Vec<leg_stall::LegDatagrams> = bundle
                            .clone_connections()
                            .iter()
                            .map(|conn| {
                                let stats = conn.stats();
                                leg_stall::LegDatagrams {
                                    tx: stats.udp_tx.datagrams,
                                    rx: stats.udp_rx.datagrams,
                                }
                            })
                            .collect();
                        let legs = leg_stall::leg_counts(
                            &leg_health_rx.borrow(),
                            &previous_legs,
                            &current_legs,
                        );
                        previous_legs = current_legs;
                        let legs_changed = legs_published.observe(legs).is_some();
                        if verdict != last || legs_changed {
                            last = verdict;
                            let (bonded, not_delivering) = legs_published.published();
                            let mut refreshed = sampler_meta.clone();
                            refreshed.effective_mtu = verdict;
                            refreshed.legs_bonded = bonded;
                            refreshed.legs_not_delivering = not_delivering;
                            sampler_hook.on_event(TunnelEvent::Up(refreshed)).await;
                        }
                    }
                    tokio::select! {
                        () = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
                        res = sampler_rx.changed() => {
                            if res.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }

        // Per-app exits: the controller installs the plan's policy before the
        // main pumps carry their first packet, so no packet of a routed or
        // blocked app goes through the main session while its route starts.
        let app_routes_controller = params.app_routes_rx.clone().map(|plan_rx| {
            let mut config = app_routes::RouteSessionConfig::new(params.session_tokens.clone());
            config.anchor = route_anchor.clone();
            config.route_admission = params.route_admission.clone();
            config.wants_ipv6 = wants_ipv6;
            config.enable_daita = params.enable_daita;
            config.idle_cover = mh_idle_cover;
            config.socket_bypass = socket_bypass;
            config.on_exit_draining = params.on_exit_draining.clone();
            config.credentials = params.credentials.clone();
            config.setup_clock = params.setup_clock.clone();
            config.require_pq = params.require_pq;
            #[cfg(target_os = "macos")]
            {
                config.relay_escape = Some(macos_relay_escape(
                    args.route_manager.clone(),
                    metadata.interface.clone(),
                ));
            }
            let name_relays: app_routes::RelaySink = {
                let fence = Arc::clone(&fence);
                Arc::new(move |relays| {
                    let fence = Arc::clone(&fence);
                    Box::pin(async move { fence.name_routes(&relays).await })
                })
            };
            let mut controller = app_routes::RouteController::new(
                Arc::clone(&routing_table),
                packet_device.clone(),
                app_routes::SupervisorRouteSessions::new(runtime.clone(), config),
                talpid_app_routing::router::SessionAddresses {
                    v4: Some(tun_ip),
                    v6: tun_ipv6,
                },
                name_relays,
                params.on_app_routes.clone(),
            );
            let main_exit = client_rx
                .borrow()
                .as_ref()
                .map(|bundle| *bundle.exit_id().as_bytes());
            controller.seed(&plan_rx.borrow(), main_exit);
            let anchor_rx = route_anchor.as_ref().map(RouteAnchorHandle::state);
            (controller, plan_rx, client_rx.clone(), anchor_rx)
        });

        // Spawn the uplink + downlink pumps. Each consumes a clone of
        // the watch receiver so they can independently park on the
        // supervisor's reconnect signal. When the exit granted DAITA the
        // `_with_daita` variants drive the shared machine state (uplink
        // emits the padding actions, downlink filters the dummies); the
        // Notify is the cross-pump wake-up for downlink-scheduled timers.
        let pump_error_tx_uplink = pump_error_tx.clone();
        let pump_error_tx_downlink = pump_error_tx.clone();
        let daita_state_changed = std::sync::Arc::new(tokio::sync::Notify::new());

        let uplink_rx = client_rx.clone();
        let uplink_device = main_device.clone();
        let uplink_daita = daita_shared.clone();
        let uplink_notify = daita_state_changed.clone();
        let uplink_handle = runtime.spawn(async move {
            log::info!(
                "{TRACE_PREFIX} multi-hop uplink=running variant={}",
                if uplink_daita.is_some() {
                    "daita"
                } else {
                    "plain"
                }
            );
            let res = match uplink_daita {
                Some(daita) => {
                    run_uplink_with_daita(uplink_rx, uplink_device, daita, uplink_notify).await
                }
                None => run_uplink(uplink_rx, uplink_device).await,
            };
            if let Err(ref e) = res {
                let msg = format!("multi-hop uplink: {e:#}");
                log::warn!("{TRACE_PREFIX} {msg}");
                if let Some(tx) = pump_error_tx_uplink
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                {
                    let _ = tx.send(msg);
                }
            }
            res
        });

        let downlink_rx = client_rx.clone();
        let downlink_device = main_device.clone();
        let downlink_drain_channel = exit_draining_channel.clone();
        let downlink_daita = daita_shared.clone();
        let downlink_notify = daita_state_changed.clone();
        let downlink_ip_assign = ip_assign_channel.clone();
        let downlink_handle = runtime.spawn(async move {
            log::info!(
                "{TRACE_PREFIX} multi-hop downlink=running variant={}",
                if downlink_daita.is_some() {
                    "daita"
                } else {
                    "plain"
                }
            );
            let res = match downlink_daita {
                Some(daita) => {
                    run_downlink_with_daita(
                        downlink_rx,
                        downlink_device,
                        daita,
                        downlink_notify,
                        Some(downlink_ip_assign),
                        Some(downlink_drain_channel),
                    )
                    .await
                }
                None => {
                    run_downlink(downlink_rx, downlink_device, Some(downlink_drain_channel)).await
                }
            };
            if let Err(ref e) = res {
                let msg = format!("multi-hop downlink: {e:#}");
                log::warn!("{TRACE_PREFIX} {msg}");
                if let Some(tx) = pump_error_tx_downlink
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                {
                    let _ = tx.send(msg);
                }
            }
            res
        });

        // Idle-cover emitter (ADR-0006): follows the supervisor's live bundle
        // and replaces the fixed keep-alive PING (disabled on the dial when
        // `mh_idle_cover` is set) with jittered, size-varied dummies. Spawned
        // only when cover is active; the dial keeps the PING otherwise, so this
        // is a no-op for the default DAITA/plain path. Holds a supervisor watch
        // receiver, aborted with the other receiver-holders at teardown.
        let cover_handle = mh_idle_cover.then(|| {
            let cover_rx = client_rx.clone();
            runtime.spawn(async move {
                let res = run_idle_cover(cover_rx).await;
                if let Err(ref e) = res {
                    log::warn!("{TRACE_PREFIX} multi-hop idle cover: {e:#}");
                }
                res
            })
        });

        // Migration watchdog: verifies the QUIC path after every
        // default-route change and layers the fallbacks (bypass nudge,
        // forced supervisor reconnect, state-machine escalation). See
        // `migration_watchdog` module docs.
        let watchdog_handle = {
            let client_rx = client_rx.clone();
            let supervisor = supervisor_control;
            let pump_error_tx = pump_error_tx.clone();
            let route_manager = args.route_manager.clone();
            let carrier_ips = vec![relay_endpoint.ip()];
            let tun_iface = metadata.interface.clone();
            let verdict_dir = params.cache_dir.clone();
            runtime.spawn(async move {
                match migration_watchdog::subscribe_route_events(&route_manager).await {
                    Ok((route_events, guard)) => {
                        let mut io = migration_watchdog::RealWatchdogIo {
                            route_events,
                            _subscription_guard: guard,
                            route_manager,
                            client_rx,
                            supervisor,
                            pump_error_tx,
                            socket_bypass,
                            carrier_ips,
                            tun_iface,
                            verdict_dir,
                        };
                        migration_watchdog::run_watchdog(&mut io).await;
                        log::debug!("{TRACE_PREFIX} migration watchdog terminated");
                    }
                    Err(e) => log::warn!(
                        "Warren migration watchdog disabled (route-event subscription failed): {e}"
                    ),
                }
            })
        };

        // IpAssign drift guard: the TUN was opened with the FIRST
        // exit-allocated IPv4 and is never live-reconfigured. The exit
        // keeps the address sticky across reconnects (same-pubkey
        // takeover allocator-side), so a republished IpAssign with a
        // DIFFERENT address should never happen; if it does, a tunnel
        // whose TUN address no longer matches the exit's routing table
        // is silently dead behind a "Connected" UI. Escalate through
        // the pump-error channel so the state machine rebuilds the
        // tunnel with the new address instead.
        let assign_guard_handle = {
            let mut assign_rx = ip_assign_channel.subscribe();
            let pump_error_tx = pump_error_tx.clone();
            let tun_ip_v4 = tun_ip;
            let placement_rx = placement_rx.clone();
            runtime.spawn(async move {
                // Mark the initial publication as seen; only react to
                // republications (reconnects).
                let _ = assign_rx.borrow_and_update();
                loop {
                    if assign_rx.changed().await.is_err() {
                        return;
                    }
                    let republished = *assign_rx.borrow_and_update();
                    if let Some(spec) = republished
                        && let Some(msg) = reassignment_escalation(tun_ip_v4, &spec)
                    {
                        // The rebuild this escalates must ask to be placed
                        // back here, not start yet another session that the
                        // exit would put somewhere else again.
                        if let Some((assigning_exit, assigned)) = *placement_rx.borrow() {
                            session_placement::SESSION_PLACEMENT.remember(assigning_exit, assigned);
                        }
                        log::warn!("{TRACE_PREFIX} {msg}");
                        if let Some(tx) = pump_error_tx
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .take()
                        {
                            let _ = tx.send(msg);
                        }
                        return;
                    }
                }
            })
        };

        // ADR 36 drain reactor: when the exit signals it is draining for
        // maintenance, report the current exit to the daemon avoid-set (so the
        // reconnect re-selects a circuit that excludes it) and proactively
        // migrate off it before the hard-close deadline, spread across an
        // anti-stampede jitter window. See `drain_reactor`.
        let drain_reactor_handle = {
            let mut drain_sub = exit_draining_channel.subscribe();
            // Mark the initial `None` seen so `changed()` only fires on a
            // real advisory publish.
            let _ = drain_sub.borrow_and_update();
            let pump_error_tx = pump_error_tx.clone();
            let exit_in_use = exit_in_use::following(client_rx.clone());
            let on_exit_draining = params.on_exit_draining.clone();
            let drain_migrate = params.warren_drain_migrate.clone();
            runtime.spawn(async move {
                let mut io = drain_reactor::RealDrainReactorIo {
                    drain_sub,
                    pump_error_tx,
                    exit_in_use,
                    on_exit_draining,
                    drain_migrate,
                };
                drain_reactor::run_drain_reactor(&mut io).await;
                log::debug!("{TRACE_PREFIX} drain reactor terminated");
            })
        };

        // Session-loss backstop: the supervisor's transparent redial has
        // no exit condition, so a network that dies without a route
        // event (dead-but-routed) would keep the UI on "Connected"
        // forever. See `session_liveness` module docs.
        let liveness_handle = {
            let mut io = session_liveness::RealLivenessIo {
                client_rx: client_rx.clone(),
                pump_error_tx: pump_error_tx.clone(),
            };
            runtime.spawn(async move {
                session_liveness::run_session_liveness(&mut io).await;
                log::debug!("{TRACE_PREFIX} session liveness guard terminated");
            })
        };

        // In-tunnel egress liveness probe. RX-silence
        // never trips on a drained/half-swapped exit that keeps ACKing
        // QUIC keep-alives while forwarding nothing; this probe proves
        // real egress and surfaces the exit_egress_dead verdict (plus
        // the gap-free migration when a drain advisory is active).
        let egress_probe_handle = {
            let probe_cfg = egress_probe::EgressProbeConfig::from_env();
            let mut io = egress_probe::RealEgressProbeIo {
                interval: probe_cfg.interval,
                startup_interval: probe_cfg.startup_interval,
                client_rx: Some(client_rx.clone()),
                verdict: params.on_egress_verdict.clone(),
                drain_rx: Some(exit_draining_channel.subscribe()),
                drain_migrate: params.warren_drain_migrate.clone(),
                // Same shared reconnect channel every other guard uses: an
                // egress-dead verdict with no gap-free migration leaves
                // Connected and redials onto a fresh circuit.
                pump_error_tx: Some(pump_error_tx.clone()),
                exit_in_use: exit_in_use::following(client_rx.clone()),
                draining_exit: None,
                // Production reads both counters off `client_rx` above.
                acks: None,
                acks_at_streak_start: None,
                real_rx: None,
                real_rx_at_streak_start: None,
            };
            runtime.spawn(async move {
                if !probe_cfg.enabled {
                    return;
                }
                egress_probe::run_egress_probe(&mut io, probe_cfg.failure_threshold).await;
                log::debug!("{TRACE_PREFIX} egress probe terminated");
            })
        };

        // The local watch receiver goes to the monitor, whose teardown
        // closes the last published session through it. Teardown aborts the
        // supervisor rather than waiting for it to see `tx.closed()`.

        let pump_spawn_t = Instant::now();
        log::debug!(
            "{TRACE_PREFIX} T8={}ms phase=pump_spawned mode=multi_hop (uplink + downlink + supervisor live)",
            start_t.elapsed().as_millis()
        );
        log::info!(
            "{}",
            connect_summary_line(
                "multi_hop",
                handshake_t.duration_since(start_t).as_millis(),
                tun_t.duration_since(handshake_t).as_millis(),
                events_t.duration_since(tun_t).as_millis(),
                pump_spawn_t.duration_since(events_t).as_millis(),
                pump_spawn_t.duration_since(start_t).as_millis(),
            )
        );

        // Spawn the NAT-PMP runtime once the data plane is up. The
        // exit-side NAT-PMP server is reachable via the tunnel
        // gateway (10.66.0.1:5351); the routing identity of the gateway
        // is the exit's TUN IP.
        let NatPmpRuntimeArtifacts {
            managers: nat_pmp_managers,
            controller: nat_pmp_controller,
        } = {
            // The batch's slots: the rules and the applications' leases draw
            // from one set, so together they never pass the budget.
            let slots = warren_standing::entitlements::RuleSlots::new();
            // An application's mapping is made on the main session's exit,
            // for the wallet's owner: its traffic must leave by that session.
            let scope = direct_p2p::Scope {
                owner: params
                    .direct_p2p_owner
                    .clone()
                    .unwrap_or_else(|| Arc::new(|| None)),
                split: direct_p2p::SplitTunnel::of_this_host(params.include_only),
                routed_off: {
                    let routing = Arc::clone(&routing_table);
                    Arc::new(
                        move |facts: &talpid_app_routing::udp_sockets::ProcessFacts| {
                            routing.routes_program(facts.exe_path.as_os_str())
                        },
                    )
                },
            };
            let direct = consent.start_direct_p2p(
                &runtime,
                tun_ip,
                params.port_entitlement_provider.clone(),
                slots.clone(),
                params.nat_pmp_observer.clone(),
                scope,
            );
            spawn_nat_pmp_runtime(&runtime, params, Some(consent.transport()), slots, direct)
        };

        // Route sessions start once the tunnel is Up: the connected state
        // is the one that names their relays to the firewall. The controller
        // follows the exit the main session is on, for the apps the plan
        // leaves on it.
        let credentials_follower = match (
            params.credentials.clone(),
            route_anchor.clone(),
            params.route_admission.clone(),
        ) {
            (Some(credentials), Some(anchor), Some(admission)) => Some(AbortOnDrop(runtime.spawn(
                app_routes::main_anchor::follow_credentials(
                    credentials,
                    main_token_admission,
                    anchor,
                    admission,
                    move || main_resetup.overlap_reconnect(),
                ),
            ))),
            _ => None,
        };
        let app_routes =
            app_routes_controller.map(|(controller, plan_rx, mut sessions, anchor_rx)| {
                let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
                let task = runtime.spawn(async move {
                    let exit_of = |sessions: &warrenguard_transport::supervisor::ClientWatch| {
                        sessions
                            .borrow()
                            .as_ref()
                            .map(|bundle| *bundle.exit_id().as_bytes())
                    };
                    let (exit_tx, exit_rx) = tokio::sync::watch::channel(exit_of(&sessions));
                    // While the main session redials it carries nothing, so the
                    // last exit it was on stands until it lands again.
                    let follow = async move {
                        while sessions.changed().await.is_ok() {
                            if let Some(exit) = exit_of(&sessions) {
                                exit_tx.send_if_modified(|current| {
                                    let moved = *current != Some(exit);
                                    *current = Some(exit);
                                    moved
                                });
                            }
                        }
                        std::future::pending::<()>().await;
                    };
                    tokio::select! {
                        () = controller.run(plan_rx, exit_rx, anchor_rx, async move {
                            let _ = stop_rx.await;
                        }) => {}
                        () = follow => {}
                    }
                });
                AppRoutesTask {
                    stop_tx,
                    task,
                    _credentials: credentials_follower,
                }
            });

        Ok(Self {
            runtime,
            backend: MonitorBackend::MultiHop {
                supervisor_handle,
                uplink_handle,
                downlink_handle,
                cover_handle,
                watchdog_handle,
                assign_guard_handle,
                drain_reactor_handle,
                liveness_handle,
                egress_probe_handle,
                pump_error_rx,
                migration_gate: migration_gate_guard,
                supervisor_fatal_rx,
                supervisor_datapath_dead_rx,
                session_rx: client_rx,
            },
            event_hook,
            // Handed off from the initial-dial race above (not re-taken from
            // `args`, whose `tunnel_close_rx` was already moved out).
            close_rx,
            default_route_guard,
            // Multi-hop `/v2` dual-stack: holds the `::/1`+`8000::/1` split
            // route when the exit allocated a v6; `None` keeps it v4-only.
            v6_route_guard,
            #[cfg(target_os = "linux")]
            lan_routes,
            v6_unreachable_guard,
            nat_pmp_managers,
            nat_pmp_controller,
            app_routes,
            consent,
        })
    }

    /// Blocks the current thread until (a) the external close-signal
    /// from the daemon fires, or (b) the pump terminates abnormally
    /// (TUN I/O error, QUIC session closed). Emits [`TunnelEvent::Down`]
    /// in both cases, then aborts and drains the pump task to release
    /// the TUN fd before the `tun_provider` can be reused.
    ///
    /// # Errors
    ///
    /// [`Error::BackendTransient`] if the pump terminated abnormally
    /// before the close-signal arrived. This is classified as
    /// recoverable so the state machine reconnects instead of entering
    /// the `ErrorState::StartTunnelError` kill-switch. Fatal conditions
    /// (auth failure, explicit exit rejection) surface as
    /// [`Error::Handshake`] during `start()`, before the pump is
    /// spawned, so they never arrive here.
    pub fn wait(self) -> Result<(), Error> {
        let WarrenTunnelMonitor {
            runtime,
            backend,
            mut event_hook,
            close_rx,
            default_route_guard,
            v6_route_guard,
            #[cfg(target_os = "linux")]
            lan_routes,
            v6_unreachable_guard,
            nat_pmp_managers,
            nat_pmp_controller,
            app_routes,
            mut consent,
        } = self;

        // IMPORTANT: do NOT tear down the NAT-PMP runtime here. `wait()`
        // is called immediately after `start()` and BLOCKS for the
        // ENTIRE tunnel lifetime on the `block_on` below; this prologue
        // runs at the START of the tunnel's life, not the end.
        //
        // An earlier version dropped `nat_pmp_manager` + aborted
        // `nat_pmp_controller` right here, which killed the refresh
        // loop / controller microseconds after they were spawned -
        // the controller's body never even got polled (the
        // "Status: requesting forever" bug; the legacy manager had the
        // same latent issue, surviving only the transient window
        // between `start()` and `wait()`, which is why the exit
        // sometimes showed a short-lived orphan allocation).
        //
        // We instead keep both bound in this stack frame and tear
        // them down AFTER the `block_on` returns (tunnel actually
        // closing) - see the teardown block further down.

        // Split the backend into its oneshot receiver (raced against
        // `close_rx` below) and its owned task handles (aborted after
        // the race finishes). Both backends surface abnormal pump
        // terminations through the same `pump_error_rx` channel.
        enum BackendHandles {
            MultiHop {
                supervisor: tokio::task::JoinHandle<()>,
                uplink: tokio::task::JoinHandle<anyhow::Result<()>>,
                downlink: tokio::task::JoinHandle<anyhow::Result<()>>,
                cover: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
                watchdog: tokio::task::JoinHandle<()>,
                assign_guard: tokio::task::JoinHandle<()>,
                drain_reactor: tokio::task::JoinHandle<()>,
                liveness: tokio::task::JoinHandle<()>,
                egress_probe: tokio::task::JoinHandle<()>,
                session_rx: tokio::sync::watch::Receiver<Option<std::sync::Arc<MultiHopBundle>>>,
            },
        }
        let (
            pump_error_rx,
            handles,
            mut supervisor_fatal_rx,
            mut supervisor_datapath_dead_rx,
            migration_gate,
        ) = match backend {
            MonitorBackend::MultiHop {
                supervisor_handle,
                uplink_handle,
                downlink_handle,
                cover_handle,
                watchdog_handle,
                assign_guard_handle,
                drain_reactor_handle,
                liveness_handle,
                egress_probe_handle,
                pump_error_rx,
                migration_gate,
                supervisor_fatal_rx: fatal_rx,
                supervisor_datapath_dead_rx: datapath_dead_rx,
                session_rx,
            } => (
                pump_error_rx,
                BackendHandles::MultiHop {
                    supervisor: supervisor_handle,
                    uplink: uplink_handle,
                    downlink: downlink_handle,
                    cover: cover_handle,
                    watchdog: watchdog_handle,
                    assign_guard: assign_guard_handle,
                    drain_reactor: drain_reactor_handle,
                    liveness: liveness_handle,
                    egress_probe: egress_probe_handle,
                    session_rx,
                },
                Some(fatal_rx),
                Some(datapath_dead_rx),
                migration_gate,
            ),
        };

        // A future that resolves with the rejection reason if the
        // supervisor publishes one mid-session. The `Option` is always
        // `Some` here (the supervisor owns the channel); the `None` arm
        // stays a defensive inert branch.
        let fatal_fut = async move {
            match supervisor_fatal_rx.as_mut() {
                Some(rx) => loop {
                    if let Some(reason) = *rx.borrow_and_update() {
                        return reason;
                    }
                    if rx.changed().await.is_err() {
                        // Supervisor dropped without a rejection: park
                        // forever so the other select arms decide.
                        std::future::pending::<()>().await;
                    }
                },
                None => std::future::pending().await,
            }
        };
        // Resolves when the supervisor escalates a dead datapath
        // (consecutive zero-downlink watchdog redials); inert while the
        // tunnel carries traffic.
        let datapath_dead_fut = async move {
            match supervisor_datapath_dead_rx.as_mut() {
                Some(rx) => loop {
                    if *rx.borrow_and_update() {
                        return;
                    }
                    if rx.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                },
                None => std::future::pending().await,
            }
        };

        let result = runtime.block_on(async move {
            tokio::pin!(fatal_fut);
            tokio::pin!(datapath_dead_fut);
            // `tokio::select!` races the signals. The first to arrive
            // "wins" and the losing branches are dropped (= the internal
            // futures are cleanly cancelled, no leak).
            let outcome: Result<(), Error> = tokio::select! {
                reason = &mut fatal_fut => {
                    // Mid-session policy rejection (the exit revoked the
                    // pubkey). Recoverable so the state machine retries
                    // and the flap detector settles into a stable
                    // cancelable blocked state; the kill-switch stays up.
                    Err(reject_error(reason))
                }
                () = &mut datapath_dead_fut => {
                    // The tunnel keeps establishing but carries zero return
                    // traffic across consecutive watchdog redials. Recoverable
                    // (a retry may land on a healed network) but VISIBLE: the
                    // state machine leaves Connected instead of masquerading
                    // over a dead datapath.
                    Err(Error::BackendTransient(TransientCause::DatapathDead))
                }
                close_res = close_rx => {
                    // External close: daemon requests shutdown. Err =
                    // Sender dropped without signaling (rare: daemon
                    // crashed). We treat it as an implicit close
                    // (no error - the state machine will continue
                    // its normal cycle).
                    let _ = close_res;
                    Ok(())
                }
                pump_res = pump_error_rx => {
                    // Pump terminated before the external close.
                    // `Ok(msg)`: the pump explicitly sent an error.
                    //   Classify as BackendTransient: pump errors are
                    //   TUN I/O failures or peer-initiated session
                    //   closes - the configuration is still valid and
                    //   a reconnect should succeed. Fatal conditions
                    //   (auth failure, explicit rejection) surface
                    //   through Error::Handshake before the pump even
                    //   starts, so they never reach this branch.
                    // `Err(_)`: sender dropped without sending = clean
                    //   exit (QUIC session closed gracefully by the
                    //   exit, e.g. idle_timeout). No error to report.
                    match pump_res {
                        Ok(msg) => Err(Error::BackendTransient(TransientCause::SessionEnded(msg))),
                        Err(_) => Ok(()),
                    }
                }
            };
            let down_t = Instant::now();
            peer_fence::announce_down(&mut event_hook, migration_gate).await;
            (outcome, down_t.elapsed().as_millis())
        });
        let (result, down_event_ms) = result;

        // NAT-PMP teardown (the tunnel is now closing).
        // Now that the `block_on` returned (external close or pump
        // exit), tear down the NAT-PMP runtime before the routes so
        // its refresh loop stops emitting while the rest of teardown
        // proceeds.
        //
        // - Legacy (`nat_pmp_managers`): drop → each manager's `Drop` impl cancels its refresh loop
        //   + aborts its forwarder.
        // - Live-reconfig (`nat_pmp_controller`): abort the controller task; it drops its owned
        //   managers on the way out (manager `Drop` fires). The daemon's watch sender will then see
        //   its receiver gone on the next push, which `on_set_nat_pmp_settings` treats as a no-op
        //   (tunnel dying - nothing to apply).
        let natpmp_t = Instant::now();
        drop(nat_pmp_managers);
        delete_mappings_for_teardown(&runtime, &mut consent, nat_pmp_controller);
        let natpmp_ms = natpmp_t.elapsed().as_millis();

        // The route sessions hold the TUN device too: they are gone before
        // the pumps release it below.
        if let Some(app_routes) = app_routes {
            runtime.block_on(app_routes.shutdown());
        }

        // Uninstall the split-default policy routing before aborting
        // the pump, mirroring the install order. Best-effort: log a
        // warning but do not fail teardown. The v4 and v6 guards touch
        // disjoint route entries and disjoint registries (and the
        // firewall keeps native v6 blocked throughout), so they tear
        // down concurrently. Each runs on its own spawned task, NOT a
        // same-task join!: the macOS v4 uninstall is synchronous
        // subprocess work with no await points, which would run to
        // completion before a joined v6 arm was ever polled.
        let routes_t = Instant::now();
        runtime.block_on(async {
            let v4 = tokio::spawn(async move {
                if let Some(guard) = default_route_guard
                    && let Err(e) = guard.uninstall().await
                {
                    log::warn!("Warren default-route split cleanup failed: {e}");
                }
            });
            let v6 = tokio::spawn(async move {
                if let Some(guard) = v6_route_guard
                    && let Err(e) = guard.uninstall().await
                {
                    log::warn!("Warren IPv6 split-default cleanup failed: {e}");
                }
                // Mutually exclusive with the split above, so the two share one
                // teardown arm: at most one of them ever holds routes.
                if let Some(guard) = v6_unreachable_guard
                    && let Err(e) = guard.uninstall().await
                {
                    log::warn!("Warren IPv6 unreachable-guard cleanup failed: {e}");
                }
            });
            let _ = tokio::join!(v4, v6);
        });
        // Only once the split is gone, so no shared network falls back into
        // the tunnel meanwhile.
        #[cfg(target_os = "linux")]
        if let Some(lan_routes) = lan_routes {
            runtime.block_on(lan_routes.stop());
        }
        let routes_ms = routes_t.elapsed().as_millis();

        // Abort backend tasks to release the TUN device and the QUIC
        // session(s) they hold. `JoinHandle::abort` triggers a clean
        // cancel (task terminates at the next `await` cancellation
        // point). Wait afterwards so the TUN fd is actually closed
        // kernel-side before returning, otherwise an immediate retry
        // could race with `open_tun()` on the same interface name.
        //
        // Multi-hop aborts in a deterministic order: the receiver
        // holders, then uplink/downlink, then the supervisor, and last
        // closes the session it published (see `teardown_sessions`).
        let tasks_t = Instant::now();
        runtime.block_on(async {
            match handles {
                BackendHandles::MultiHop {
                    supervisor,
                    uplink,
                    downlink,
                    cover,
                    watchdog,
                    assign_guard,
                    drain_reactor,
                    liveness,
                    egress_probe,
                    session_rx,
                } => {
                    // Watchdog first: it holds a supervisor watch
                    // receiver + control handle.
                    watchdog.abort();
                    let _ = watchdog.await;
                    // The liveness guard also holds a supervisor watch
                    // receiver; drop it before the pumps for the same
                    // reason.
                    liveness.abort();
                    let _ = liveness.await;
                    // The idle-cover emitter (when active) also holds a
                    // supervisor watch receiver; abort it in the same wave.
                    if let Some(cover) = cover {
                        cover.abort();
                        let _ = cover.await;
                    }
                    // The egress probe holds a supervisor watch receiver
                    // too; same ordering rule.
                    egress_probe.abort();
                    let _ = egress_probe.await;
                    assign_guard.abort();
                    let _ = assign_guard.await;
                    // The drain reactor holds a supervisor watch receiver
                    // too, to follow the exit in use; same ordering rule.
                    drain_reactor.abort();
                    let _ = drain_reactor.await;
                    uplink.abort();
                    downlink.abort();
                    let _ = tokio::join!(uplink, downlink);
                    supervisor.abort();
                    let _ = supervisor.await;
                    // Before Disconnected is reported: nothing of this tunnel
                    // may still talk to the exit once the state says it is
                    // down.
                    let last = session_rx.borrow().clone();
                    let closed = teardown_sessions::close_leftover_sessions(last.as_ref());
                    if closed > 0 {
                        log::debug!("Warren teardown closed {closed} transport sessions");
                    }
                }
            }
        });
        log::info!(
            "{}",
            disconnect_summary_line(
                down_event_ms,
                natpmp_ms,
                routes_ms,
                tasks_t.elapsed().as_millis()
            )
        );

        result
    }
}

/// Result type for [`spawn_nat_pmp_runtime`]: either the legacy
/// owned-manager path (when no live-reconfig control channel was
/// wired) or the controller-task path (when the daemon plugged in a
/// watch channel for live reconfig). The two are mutually exclusive
/// and the monitor stores them in distinct fields so the wait/drop
/// teardown can disambiguate.
struct NatPmpRuntimeArtifacts {
    /// Legacy path (no live-reconfig channel): the monitor owns the
    /// managers directly, one per initial rule. Empty on the controller
    /// path.
    managers: Vec<NatPmpManager>,
    /// The controller task, and what tells it to delete its mappings and end.
    controller: Option<(
        tokio::task::JoinHandle<()>,
        std::sync::Arc<tokio::sync::Notify>,
    )>,
}

/// Dispatcher between the legacy "manager owned by monitor" path and
/// the live-reconfig "manager owned by controller task" path. Picks
/// the right one based on whether [`WarrenTunnelParameters::nat_pmp_control_rx`]
/// was wired:
///
/// - `nat_pmp_control_rx == None` → spawn the manager directly, return it owned by the monitor.
///   Settings changes will NOT propagate until the tunnel reconnects (legacy behaviour).
/// - `nat_pmp_control_rx == Some(rx)` → spawn a controller task that owns the manager and listens
///   on `rx`. Each push on `rx` triggers a live `reconfigure` (or `cancel` + drop on `None`, or a
///   fresh spawn on `Some(_)` when starting from a disabled state).
fn spawn_nat_pmp_runtime(
    runtime: &tokio::runtime::Handle,
    params: &WarrenTunnelParameters,
    consent: Option<std::sync::Arc<dyn warrenguard_natpmp_client::GatewayTransport>>,
    slots: warren_standing::entitlements::RuleSlots,
    direct: Option<DirectP2pControl>,
) -> NatPmpRuntimeArtifacts {
    // Diagnostic: trace which of the three NAT-PMP inputs is
    // present at tunnel start so a "nothing happens on toggle" report
    // can be triaged from the logs alone.
    log::info!(
        "Warren NAT-PMP: spawn_nat_pmp_runtime observer={} control_rx={} nat_pmp_enabled={}",
        params.nat_pmp_observer.is_some(),
        params.nat_pmp_control_rx.is_some(),
        params.nat_pmp.as_ref().is_some_and(|c| c.enabled),
    );
    // The observer must be present in both paths - the daemon-side
    // wiring guarantees this whenever NAT-PMP is opted-in. Without an
    // observer the manager would emit events into a void, which is
    // never useful.
    let mapping_observer = match params.nat_pmp_observer.clone() {
        Some(o) => o,
        None => {
            // Mirror the original short-circuit log so the operator
            // can correlate config issues without grepping for two
            // distinct messages.
            if params.nat_pmp.as_ref().is_some_and(|c| c.enabled) {
                log::warn!(
                    "Warren NAT-PMP: config enabled but no observer wired; manager spawn suppressed"
                );
            }
            return NatPmpRuntimeArtifacts {
                managers: Vec::new(),
                controller: None,
            };
        }
    };
    let server = warrenguard_natpmp_client::default_server_addr();
    let bind_addr = None;

    // Legacy path: no live-reconfig control channel. Spawn one manager
    // per effective rule directly and let the monitor own them.
    let Some(control_rx) = params.nat_pmp_control_rx.clone() else {
        let mut managers = Vec::new();
        if let Some(cfg) = params.nat_pmp.as_ref().filter(|c| c.enabled) {
            for rule in cfg.effective_rules() {
                log::info!(
                    "Warren NAT-PMP: starting refresh loop against {server} for rule {:?}",
                    rule.id()
                );
                let per_rule = cfg.for_rule(&rule);
                let observer = per_rule_observer(mapping_observer.clone(), rule.id());
                let rule_consent = if rule.consents() {
                    consent.clone()
                } else {
                    None
                };
                managers.push(NatPmpManager::start_with_consent(
                    runtime,
                    server,
                    &per_rule,
                    observer,
                    bind_addr,
                    None,
                    rule_consent,
                ));
            }
        }
        return NatPmpRuntimeArtifacts {
            managers,
            controller: None,
        };
    };

    // Live-reconfig path: spawn a controller task that owns the
    // managers. The controller reads the initial config from the
    // watch channel's current value, then loops on `changed()` to
    // reconcile the rule set (spawn/release/reconfigure per rule).
    let initial = params.nat_pmp.clone();
    let entitlements = params.port_entitlement_provider.clone();
    let runtime_clone = runtime.clone();
    let shutdown = std::sync::Arc::new(tokio::sync::Notify::new());
    let shutdown_for_task = std::sync::Arc::clone(&shutdown);
    log::info!("Warren NAT-PMP: spawning controller task (live-reconfig path)");
    let controller = runtime.spawn(async move {
        log::info!("Warren NAT-PMP: controller task body entered");
        run_nat_pmp_controller_with_consent(
            runtime_clone,
            server,
            bind_addr,
            mapping_observer,
            initial,
            control_rx,
            entitlements,
            shutdown_for_task,
            consent,
            Some(slots),
            direct,
        )
        .await;
        log::info!("Warren NAT-PMP: controller task body exited");
    });
    log::info!("Warren NAT-PMP: controller spawn returned a handle");
    NatPmpRuntimeArtifacts {
        managers: Vec::new(),
        controller: Some((controller, shutdown)),
    }
}

/// What the NAT-PMP controller can tell the applications' side.
pub(crate) trait AppSide: Send + Sync {
    /// The listed applications and the ports the rules hold, replaced.
    fn publish(&self, choices: direct_p2p::Choices);
    /// More ports the applications must leave to the rules.
    fn refuse_ports(&self, ports: &std::collections::HashSet<u16>);
    /// The applications' lease cap; `false` when the command was not taken.
    fn set_max_leases(&self, max: usize) -> bool;
    /// Ends the application lease on `port`.
    fn release(&self, port: warrenguard_natpmp_consent::LocalPort);
}

/// The applications' side as the tunnel runs it: the choices their decision
/// reads, and the handle on their mapper, which the teardown takes back.
pub(crate) struct MapperSide {
    pub(crate) choices: tokio::sync::watch::Sender<direct_p2p::Choices>,
    pub(crate) handle: consent_session::SharedHandle,
}

impl AppSide for MapperSide {
    fn publish(&self, choices: direct_p2p::Choices) {
        self.choices.send_replace(choices);
    }

    fn refuse_ports(&self, ports: &std::collections::HashSet<u16>) {
        self.choices.send_modify(|choices| {
            choices.rule_ports.extend(ports.iter().copied());
        });
    }

    fn set_max_leases(&self, max: usize) -> bool {
        self.handle
            .lock()
            .as_ref()
            .is_some_and(|handle| handle.set_max_leases(max).is_ok())
    }

    fn release(&self, port: warrenguard_natpmp_consent::LocalPort) {
        if let Some(handle) = self.handle.lock().as_ref() {
            let _ = handle.release(port);
        }
    }
}

/// What the NAT-PMP controller tells the applications' leases: the listed
/// applications with the ports the rules hold, and how many leases the rules
/// leave them.
#[derive(Clone)]
pub(crate) struct DirectP2pControl {
    side: std::sync::Arc<dyn AppSide>,
    leases: tokio::sync::watch::Receiver<warrenguard_natpmp_consent::LeaseTable>,
}

/// How long the rules wait for the applications to hand back a port or a
/// slot the rules now need: one delete, answered or not, with room.
const APP_HANDOVER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

impl DirectP2pControl {
    pub(crate) fn new(
        side: std::sync::Arc<dyn AppSide>,
        leases: tokio::sync::watch::Receiver<warrenguard_natpmp_consent::LeaseTable>,
    ) -> Self {
        Self { side, leases }
    }

    /// Before the rules change: the applications stop taking the ports the
    /// rules hold or are about to hold, their lease cap drops to what the
    /// new rules leave, and every application lease on a port a rule now
    /// takes is released, again each time the table changes, since an
    /// examination already under way may grant one after the first look.
    /// Returns once those leases are gone and their slots are back, or after
    /// [`APP_HANDOVER_WAIT`].
    async fn make_room(
        &self,
        rule_ports: &std::collections::HashSet<u16>,
        new_rule_ports: &std::collections::HashSet<u16>,
        rules: usize,
    ) {
        self.side.refuse_ports(rule_ports);
        let cap = direct_p2p::app_lease_cap(rules);
        let deadline = tokio::time::Instant::now() + APP_HANDOVER_WAIT;
        // The command queue is small and the mapper drains it: a full queue
        // is waited out, never dropped, or the cap would stay too high.
        while !self.side.set_max_leases(cap) {
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let mut leases = self.leases.clone();
        let _ = tokio::time::timeout_at(deadline, async {
            loop {
                let (room, taken) = {
                    let table = leases.borrow_and_update();
                    let taken: Vec<warrenguard_natpmp_consent::LocalPort> = table
                        .leases
                        .keys()
                        .filter(|port| new_rule_ports.contains(&port.get()))
                        .copied()
                        .collect();
                    (room_for_rules(&table, cap, new_rule_ports), taken)
                };
                for port in taken {
                    self.side.release(port);
                }
                if room || leases.changed().await.is_err() {
                    return;
                }
            }
        })
        .await;
    }

    /// After the rules took their slots: the list the user chose and the
    /// ports the rules now hold. A removed rule's port is free again for an
    /// application only now, after its release.
    fn publish(&self, cfg: Option<&NatPmpConfig>, rules: &[NatPmpRule]) {
        self.side.publish(direct_p2p::Choices {
            apps: cfg
                .map(|c| {
                    c.direct_p2p_apps
                        .iter()
                        .map(std::ffi::OsString::from)
                        .collect()
                })
                .unwrap_or_default(),
            rule_ports: rules.iter().map(|r| r.internal_port).collect(),
        });
    }
}

/// Whether the applications' leases, those still on their way out included,
/// leave the rules their slots and their new ports.
fn room_for_rules(
    table: &warrenguard_natpmp_consent::LeaseTable,
    cap: usize,
    new_rule_ports: &std::collections::HashSet<u16>,
) -> bool {
    table.leases.len() + table.releasing.len() <= cap
        && !table
            .leases
            .keys()
            .chain(table.releasing.iter())
            .any(|port| new_rule_ports.contains(&port.get()))
}

/// Wrap a daemon-side [`NatPmpMappingObserver`] (which is tagged with a
/// [`NatPmpRuleId`]) into a plain [`NatPmpEventObserver`] bound to one
/// rule, suitable for handing to a single [`NatPmpManager`].
fn per_rule_observer(
    mapping_observer: NatPmpMappingObserver,
    id: NatPmpRuleId,
) -> NatPmpEventObserver {
    std::sync::Arc::new(move |evt| mapping_observer(id, NatPmpRuleEvent::Engine(evt)))
}

/// What a rule's refresh loop tells its controller besides the daemon, with
/// the generation of the loop that said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleSignal {
    /// The exit refused the rule as not authorized; the loop has stopped.
    Refused(NatPmpRuleId, u64),
    /// The exit granted or renewed the rule.
    Granted(NatPmpRuleId, u64),
}

/// [`per_rule_observer`] for the live-reconfig controller: a not-authorized
/// refusal goes to the controller instead of the daemon, which hears it from
/// the controller with what it means and when it is asked again.
///
/// `generation` is read when a signal is sent: the controller bumps it before
/// it replaces the loop, so a signal the old loop queued is told apart from
/// the new loop's and dropped.
fn controller_rule_observer(
    mapping_observer: NatPmpMappingObserver,
    id: NatPmpRuleId,
    signals: tokio::sync::mpsc::UnboundedSender<RuleSignal>,
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> NatPmpEventObserver {
    std::sync::Arc::new(move |evt| {
        let current = generation.load(std::sync::atomic::Ordering::Acquire);
        match evt {
            NatPmpEvent::Failed {
                reason: NatPmpFailureReason::NotAuthorized,
                ..
            } => {
                let _ = signals.send(RuleSignal::Refused(id, current));
            }
            evt => {
                if matches!(
                    evt,
                    NatPmpEvent::Mapped { .. } | NatPmpEvent::Renewed { .. }
                ) {
                    let _ = signals.send(RuleSignal::Granted(id, current));
                }
                mapping_observer(id, NatPmpRuleEvent::Engine(evt));
            }
        }
    })
}

/// Controller task body: owns the [`NatPmpManager`] across its
/// lifetime and applies live-reconfig commands streaming in on the
/// watch channel.
///
/// The watch channel semantics matter here. tokio's `watch::Receiver`
/// has a "current value" that's always present; `changed().await`
/// fires on the FIRST mutation after subscription. The daemon writes
/// the initial config to the watch BEFORE spawning the tunnel, so
/// when we land here we synthesize the initial state from
/// `initial_config` (= `params.nat_pmp.clone()` at spawn time) - we
/// don't re-read the watch's current value to avoid a TOCTOU with
/// the daemon's pre-tunnel push.
///
/// On loop exit (watch sender dropped) we drop the manager: its
/// `Drop` impl handles the refresh-loop cancel + forwarder abort.
#[cfg(test)]
async fn run_nat_pmp_controller(
    runtime: tokio::runtime::Handle,
    server: std::net::SocketAddr,
    bind_addr: Option<std::net::IpAddr>,
    mapping_observer: NatPmpMappingObserver,
    initial_config: Option<NatPmpConfig>,
    control_rx: tokio::sync::watch::Receiver<Option<NatPmpConfig>>,
    entitlements: Option<PortEntitlementProvider>,
) {
    run_nat_pmp_controller_until(
        runtime,
        server,
        bind_addr,
        mapping_observer,
        initial_config,
        control_rx,
        entitlements,
        std::sync::Arc::new(tokio::sync::Notify::new()),
    )
    .await;
}

/// [`run_nat_pmp_controller`] that, once `shutdown` is notified, deletes every
/// mapping it holds at the exit (lifetime 0, all rules at once), reports each
/// rule `Cancelled` and returns. That is how a tunnel leaving an exit hands
/// its ports back: the exit then returns the entitlements' leases to the API,
/// and the next exit accepts the same entitlements at the first request.
#[cfg(test)]
#[expect(
    clippy::too_many_arguments,
    reason = "the controller's wiring, plus the shutdown signal the teardown holds"
)]
async fn run_nat_pmp_controller_until(
    runtime: tokio::runtime::Handle,
    server: std::net::SocketAddr,
    bind_addr: Option<std::net::IpAddr>,
    mapping_observer: NatPmpMappingObserver,
    initial_config: Option<NatPmpConfig>,
    control_rx: tokio::sync::watch::Receiver<Option<NatPmpConfig>>,
    entitlements: Option<PortEntitlementProvider>,
    shutdown: std::sync::Arc<tokio::sync::Notify>,
) {
    run_nat_pmp_controller_with_consent(
        runtime,
        server,
        bind_addr,
        mapping_observer,
        initial_config,
        control_rx,
        entitlements,
        shutdown,
        None,
        None,
        None,
    )
    .await;
}

/// [`run_nat_pmp_controller_until`] whose rules with a stable source port
/// run on `consent`, the tunnel's consent path.
#[expect(
    clippy::too_many_arguments,
    reason = "the controller's wiring, the shutdown signal and the consent path"
)]
async fn run_nat_pmp_controller_with_consent(
    runtime: tokio::runtime::Handle,
    server: std::net::SocketAddr,
    bind_addr: Option<std::net::IpAddr>,
    mapping_observer: NatPmpMappingObserver,
    initial_config: Option<NatPmpConfig>,
    mut control_rx: tokio::sync::watch::Receiver<Option<NatPmpConfig>>,
    entitlements: Option<PortEntitlementProvider>,
    shutdown: std::sync::Arc<tokio::sync::Notify>,
    consent: Option<std::sync::Arc<dyn warrenguard_natpmp_client::GatewayTransport>>,
    slots: Option<warren_standing::entitlements::RuleSlots>,
    direct: Option<DirectP2pControl>,
) {
    use std::collections::{HashMap, HashSet};

    // A duplicate push (same rule properties) within this window is
    // swallowed: the renderer can emit the same settings twice in quick
    // succession (e.g. an input's change + blur), and each redundant
    // reconfigure is a wasted release(old)+request(new) round-trip that
    // also spends a per-client rate-limit slot on the exit. Beyond the
    // window an identical push IS honoured - that is a deliberate user
    // action (e.g. re-applying the same port to RETRY after a failure);
    // skipping it indefinitely would strand the user in `Failed` with no
    // recovery path.
    const RECONFIGURE_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(2);

    /// Per-rule manager state keyed by [`NatPmpRuleId`]. `applied_cfg` is
    /// the single-rule config last handed to the manager (via
    /// [`NatPmpConfig::for_rule`]); it carries the shared `lifetime_secs`
    /// too, so a config-wide lifetime change is detected as a diff even
    /// though the rule identity is unchanged.
    struct ManagerState {
        manager: NatPmpManager,
        applied_cfg: NatPmpConfig,
        applied_at: std::time::Instant,
        /// This rule's place in the subscriber's entitlement batch, shared
        /// with the applications' leases. Held for as long as the rule lives
        /// and freed with it, so two live holders never draw the same
        /// entitlement and a rule that outlives an epoch picks up the next
        /// batch at the same slot.
        slot_lease: warren_standing::entitlements::SlotLease,
        /// The rule's entitlement, `None` when the controller hands out none.
        /// It tells a refused entitlement from a missing one, reports the
        /// refusal, and frees the slot's entitlement when the rule goes.
        credential: Option<warren_standing::entitlements::RuleCredential>,
        /// Refusals in a row since the last grant.
        refusals: u32,
        /// When the controller asks again after a refusal.
        retry_at: Option<tokio::time::Instant>,
        /// Bumped each time the rule's loop is replaced, so the signals of a
        /// loop that is gone are not taken for the current one's.
        generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
        /// Whether the rule's loop runs on the consent path.
        consents: bool,
    }

    impl ManagerState {
        /// Replaces the rule's loop with one on `cfg`, on the consent path
        /// when `consent` is given.
        async fn restart(
            &mut self,
            cfg: &NatPmpConfig,
            consent: Option<std::sync::Arc<dyn warrenguard_natpmp_client::GatewayTransport>>,
        ) {
            self.generation
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.consents = consent.is_some();
            self.manager.reconfigure_with(cfg, consent).await;
        }

        /// Replaces the rule's loop with one on `cfg`, on the same path.
        async fn retry(&mut self, cfg: &NatPmpConfig) {
            self.generation
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.manager.reconfigure(cfg).await;
        }

        fn current_generation(&self) -> u64 {
            self.generation.load(std::sync::atomic::Ordering::Acquire)
        }
    }

    /// Everything a spawned rule needs that does not change between
    /// reconciles. Grouped so the reconcile signature stays readable as the
    /// per-rule wiring grows.
    struct SpawnContext {
        runtime: tokio::runtime::Handle,
        server: std::net::SocketAddr,
        bind_addr: Option<std::net::IpAddr>,
        mapping_observer: NatPmpMappingObserver,
        entitlements: Option<PortEntitlementProvider>,
        signals: tokio::sync::mpsc::UnboundedSender<RuleSignal>,
        /// The consent path's transport, for rules with a stable source port.
        consent: Option<std::sync::Arc<dyn warrenguard_natpmp_client::GatewayTransport>>,
        /// The batch's slots, shared with the applications' leases.
        slots: warren_standing::entitlements::RuleSlots,
        /// Where the applications' choices go: the list, and the ports the
        /// rules hold.
        direct: Option<DirectP2pControl>,
    }

    /// Reconcile the running per-rule managers against a desired config:
    /// release rules that disappeared (emitting `Cancelled`), spawn new
    /// rules, and live-reconfigure changed ones (debounced).
    async fn reconcile(
        managers: &mut HashMap<NatPmpRuleId, ManagerState>,
        retiring: &mut Vec<(NatPmpRuleId, ManagerState)>,
        desired: Option<&NatPmpConfig>,
        ctx: &SpawnContext,
        debounce: std::time::Duration,
    ) {
        let SpawnContext {
            runtime,
            server,
            bind_addr,
            mapping_observer,
            entitlements,
            signals,
            consent,
            slots,
            direct,
        } = ctx;
        let (server, bind_addr) = (*server, *bind_addr);
        let cfg = desired.filter(|c| c.enabled);
        let wanted: Vec<NatPmpRule> = cfg.map(NatPmpConfig::effective_rules).unwrap_or_default();
        let wanted_ids: HashSet<NatPmpRuleId> = wanted.iter().map(NatPmpRule::id).collect();
        // The applications give way first: they stop taking the rules' ports,
        // old and new, and hand back a port or a slot a new rule needs.
        if let Some(direct) = direct {
            let held: HashSet<u16> = managers.keys().map(|id| id.internal_port).collect();
            let new_ports: HashSet<u16> = wanted
                .iter()
                .map(|r| r.internal_port)
                .filter(|port| !held.contains(port))
                .collect();
            let all_ports: HashSet<u16> = held
                .iter()
                .copied()
                .chain(wanted.iter().map(|r| r.internal_port))
                .collect();
            direct.make_room(&all_ports, &new_ports, wanted.len()).await;
        }

        // 1) Release+remove managers whose rule disappeared. Emit `Cancelled` so the daemon drops
        //    that mapping from status.
        let gone: Vec<NatPmpRuleId> = managers
            .keys()
            .copied()
            .filter(|id| !wanted_ids.contains(id))
            .collect();
        // A removed rule waits in `retiring` until its deletes are through,
        // so a teardown that preempts this wait still finishes them. It keeps
        // its slot and entitlement meanwhile: neither may back another
        // mapping while its own may still stand at the exit.
        for id in gone {
            if let Some(st) = managers.remove(&id) {
                log::info!("Warren NAT-PMP controller: releasing removed rule {id:?}");
                retiring.push((id, st));
            }
        }
        // While the tunnel stays up a lost delete is sent again: the removed
        // rules' deletes go together, and a rule added on one of their ports
        // starts only once they are through, as before.
        futures::future::join_all(
            retiring
                .iter_mut()
                .map(|(_, st)| st.manager.release_confirmed()),
        )
        .await;
        for (id, _) in retiring.drain(..) {
            mapping_observer(id, NatPmpRuleEvent::Engine(NatPmpEvent::Cancelled));
        }

        let Some(cfg) = cfg else {
            if let Some(direct) = direct {
                direct.publish(None, &[]);
            }
            return;
        };

        // 2) Spawn new rules + reconfigure changed ones.
        for rule in &wanted {
            let id = rule.id();
            let per_rule_cfg = cfg.for_rule(rule);
            let rule_consent = if rule.consents() {
                consent.clone()
            } else {
                None
            };
            match managers.get_mut(&id) {
                Some(st) => {
                    // Skip only a byte-identical per-rule config re-pushed
                    // inside the debounce window; honour everything else (a
                    // real change or an intentional retry past the window).
                    let recent_duplicate = st.applied_cfg == per_rule_cfg
                        && st.consents == rule_consent.is_some()
                        && st.applied_at.elapsed() < debounce;
                    if recent_duplicate {
                        log::debug!(
                            "Warren NAT-PMP controller: duplicate rule {id:?} within debounce - skipping"
                        );
                    } else {
                        log::info!("Warren NAT-PMP controller: live reconfigure rule {id:?}");
                        st.restart(&per_rule_cfg, rule_consent.clone()).await;
                        st.applied_cfg = per_rule_cfg;
                        st.applied_at = std::time::Instant::now();
                        st.refusals = 0;
                        st.retry_at = None;
                    }
                }
                None => {
                    log::info!("Warren NAT-PMP controller: spawning refresh loop for rule {id:?}");
                    let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
                    let observer = controller_rule_observer(
                        mapping_observer.clone(),
                        id,
                        signals.clone(),
                        generation.clone(),
                    );
                    // The applications made room above: the lowest free slot
                    // is one of the batch's.
                    let slot_lease = slots.acquire();
                    let slot = slot_lease.slot();
                    let rule_credential = entitlements.as_ref().map(|provider| {
                        warren_standing::entitlements::RuleCredential::new(provider.clone(), slot)
                    });
                    let credential = rule_credential
                        .as_ref()
                        .map(warren_standing::entitlements::RuleCredential::provider);
                    let manager = NatPmpManager::start_with_consent(
                        runtime,
                        server,
                        &per_rule_cfg,
                        observer,
                        bind_addr,
                        credential,
                        rule_consent.clone(),
                    );
                    managers.insert(
                        id,
                        ManagerState {
                            manager,
                            applied_cfg: per_rule_cfg,
                            applied_at: std::time::Instant::now(),
                            slot_lease,
                            credential: rule_credential,
                            refusals: 0,
                            retry_at: None,
                            generation,
                            consents: rule_consent.is_some(),
                        },
                    );
                }
            }
        }

        // 3) The rules hold their slots: the applications may take what is
        //    left.
        if let Some(direct) = direct {
            direct.publish(Some(cfg), &wanted);
        }
    }

    log::info!(
        "Warren NAT-PMP controller: task started (initial_enabled={})",
        initial_config.as_ref().is_some_and(|c| c.enabled)
    );

    /// Records a rule signal and, on a refusal, tells the daemon what it
    /// means and when the rule is asked for again.
    fn on_signal(
        managers: &mut HashMap<NatPmpRuleId, ManagerState>,
        signal: RuleSignal,
        mapping_observer: &NatPmpMappingObserver,
    ) {
        match signal {
            RuleSignal::Granted(id, generation) => {
                if let Some(st) = managers.get_mut(&id)
                    && st.current_generation() == generation
                {
                    st.refusals = 0;
                    st.retry_at = None;
                }
            }
            RuleSignal::Refused(id, generation) => {
                // A rule removed since its loop answered has nothing to retry,
                // and a loop replaced since then refused nothing the current
                // one asked.
                let Some(st) = managers
                    .get_mut(&id)
                    .filter(|st| st.current_generation() == generation)
                else {
                    return;
                };
                st.refusals = st.refusals.saturating_add(1);
                let refusal = st.credential.as_ref().map_or(
                    NatPmpRefusal::NoEntitlement,
                    warren_standing::entitlements::RuleCredential::on_refused,
                );
                let retry_in_secs = refusal.retry_after_secs(st.refusals);
                st.retry_at = Some(
                    tokio::time::Instant::now()
                        + std::time::Duration::from_secs(u64::from(retry_in_secs)),
                );
                log::info!(
                    "Warren NAT-PMP controller: rule {id:?} refused ({refusal:?}), asking again in {retry_in_secs}s"
                );
                mapping_observer(
                    id,
                    NatPmpRuleEvent::Refused {
                        refusal,
                        retry_in_secs,
                    },
                );
            }
        }
    }

    /// Asks again for every refused rule whose wait is over.
    async fn retry_due(managers: &mut HashMap<NatPmpRuleId, ManagerState>, ctx: &SpawnContext) {
        let now = tokio::time::Instant::now();
        for (id, st) in managers.iter_mut() {
            if st.retry_at.is_some_and(|at| at <= now) {
                st.retry_at = None;
                log::info!("Warren NAT-PMP controller: asking again for refused rule {id:?}");
                // A rule that got a slot past the budget while the
                // applications held the others takes one of theirs back.
                if let Some(lower) = direct_p2p::lower_slot(&ctx.slots, &st.slot_lease) {
                    let credential = ctx.entitlements.as_ref().map(|provider| {
                        warren_standing::entitlements::RuleCredential::new(
                            provider.clone(),
                            lower.slot(),
                        )
                    });
                    st.manager.set_credential(
                        credential
                            .as_ref()
                            .map(warren_standing::entitlements::RuleCredential::provider),
                    );
                    st.credential = credential;
                    st.slot_lease = lower;
                }
                let cfg = st.applied_cfg.clone();
                st.retry(&cfg).await;
            }
        }
    }

    /// Runs `work` unless the teardown asks first: `true` when it did. The
    /// teardown has a bounded wait for the deletes, and a reconfigure or a
    /// retry can each wait on the exit for longer than that.
    async fn preempted(
        shutdown: &tokio::sync::Notify,
        work: impl std::future::Future<Output = ()>,
    ) -> bool {
        tokio::select! {
            biased;
            () = shutdown.notified() => true,
            () = work => false,
        }
    }

    /// Deletes every mapping at the exit, the removed rules still on their
    /// way out included, all at once, and reports each rule `Cancelled`.
    async fn delete_all(
        managers: &mut HashMap<NatPmpRuleId, ManagerState>,
        retiring: &mut Vec<(NatPmpRuleId, ManagerState)>,
        mapping_observer: &NatPmpMappingObserver,
    ) {
        let releases = managers
            .drain()
            .chain(retiring.drain(..))
            .map(|(id, mut st)| async move {
                st.manager.release().await;
                id
            });
        for id in futures::future::join_all(releases).await {
            mapping_observer(id, NatPmpRuleEvent::Engine(NatPmpEvent::Cancelled));
        }
        log::info!("Warren NAT-PMP controller: mappings deleted at the exit for teardown");
    }

    async fn sleep_until_retry(at: Option<tokio::time::Instant>) {
        match at {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }

    let mut managers: HashMap<NatPmpRuleId, ManagerState> = HashMap::new();
    let mut retiring: Vec<(NatPmpRuleId, ManagerState)> = Vec::new();
    let (signals, mut signals_rx) = tokio::sync::mpsc::unbounded_channel::<RuleSignal>();
    let ctx = SpawnContext {
        runtime,
        server,
        bind_addr,
        mapping_observer: mapping_observer.clone(),
        entitlements,
        signals,
        consent,
        slots: slots.unwrap_or_default(),
        direct,
    };
    let mut stop = preempted(
        &shutdown,
        reconcile(
            &mut managers,
            &mut retiring,
            initial_config.as_ref(),
            &ctx,
            RECONFIGURE_DEBOUNCE,
        ),
    )
    .await;

    while !stop {
        let next_retry = managers.values().filter_map(|st| st.retry_at).min();
        stop = tokio::select! {
            biased;
            () = shutdown.notified() => true,
            changed = control_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                // Borrow then clone immediately so we hold the watch's
                // internal read lock for the minimal possible duration.
                let new_cfg_opt: Option<NatPmpConfig> = control_rx.borrow().clone();
                log::info!(
                    "Warren NAT-PMP controller: change observed (wanted_enabled={})",
                    new_cfg_opt.as_ref().is_some_and(|c| c.enabled)
                );
                preempted(
                    &shutdown,
                    reconcile(
                        &mut managers,
                        &mut retiring,
                        new_cfg_opt.as_ref(),
                        &ctx,
                        RECONFIGURE_DEBOUNCE,
                    ),
                )
                .await
            }
            Some(signal) = signals_rx.recv() => {
                on_signal(&mut managers, signal, &mapping_observer);
                false
            }
            () = sleep_until_retry(next_retry) => {
                preempted(&shutdown, retry_due(&mut managers, &ctx)).await
            }
        };
    }
    if stop {
        delete_all(&mut managers, &mut retiring, &mapping_observer).await;
        return;
    }

    // Watch sender dropped → daemon teardown. The managers drop here,
    // firing their `Drop` impls. Drop cancels each refresh loop but does
    // NOT send a lifetime=0 release - that's fine because the exit GCs
    // the mappings at their lease expiry (~1 h) and the tunnel is dying.
    if !managers.is_empty() {
        log::info!(
            "Warren NAT-PMP controller: shutdown - dropping {} manager(s)",
            managers.len()
        );
    }
    drop(managers);
}

/// Aborts the live-reconfig NAT-PMP controller and does not return until the
/// abort has taken effect, so the rest of the teardown is ordered against
/// everything the task owns.
///
/// `abort()` on its own only marks the task: its future, the managers inside it
/// and the `Cancelled` each of them reports are dropped by a worker thread at
/// an unspecified later instant. A `Cancelled` that lands after the NEXT
/// tunnel's first `Mapped` deletes a live rule from the daemon's status, and
/// nothing puts it back until the following renewal.
///
/// Bounded, because this runs on the teardown path that restores the routes and
/// the firewall: the ordering is worth a wait, never a hang.
fn await_controller_shutdown(
    runtime: &tokio::runtime::Handle,
    handle: tokio::task::JoinHandle<()>,
) {
    handle.abort();
    runtime.block_on(async {
        let _ = tokio::time::timeout(CONTROLLER_SHUTDOWN_BOUND, handle).await;
    });
}

/// Deletes the rules' mappings and the applications' leases at the exit. The
/// applications' deletes start with the rules' and travel on the same
/// session, so both share one [`TEARDOWN_RELEASE_BOUND`]. The caller drops
/// `consent`, which ends that session, only after this returns.
fn delete_mappings_for_teardown(
    runtime: &tokio::runtime::Handle,
    consent: &mut consent_session::ConsentSession,
    controller: Option<(
        tokio::task::JoinHandle<()>,
        std::sync::Arc<tokio::sync::Notify>,
    )>,
) {
    let deadline = Instant::now() + TEARDOWN_RELEASE_BOUND;
    consent.begin_direct_p2p_shutdown();
    if let Some((handle, shutdown)) = controller {
        release_and_shutdown_controller(runtime, handle, &shutdown, deadline);
    }
    consent.finish_direct_p2p(runtime, deadline);
}

/// Asks the NAT-PMP controller to delete its mappings at the exit and waits
/// for it, up to `deadline`; past that (a tunnel already dead
/// answers nothing) it is aborted like before. The exits reap a mapping the
/// client never deleted, so the bound costs a slower handover, never a leak.
fn release_and_shutdown_controller(
    runtime: &tokio::runtime::Handle,
    mut handle: tokio::task::JoinHandle<()>,
    shutdown: &tokio::sync::Notify,
    deadline: Instant,
) {
    shutdown.notify_one();
    let bound = deadline.saturating_duration_since(Instant::now());
    let finished =
        runtime.block_on(async { tokio::time::timeout(bound, &mut handle).await.is_ok() });
    if !finished {
        await_controller_shutdown(runtime, handle);
    }
}

/// How long a teardown gives the exit to acknowledge the deletes: one round
/// trip to the farthest exit plus the exit's own call to the API.
const TEARDOWN_RELEASE_BOUND: std::time::Duration = std::time::Duration::from_millis(800);
// A TCP+UDP rule's release sends its two deletes one after the other, each
// one attempt that waits `INITIAL_TIMEOUT_MS` for its answer: both must fit
// the bound, or a teardown on a dead tunnel waits it out and aborts. Left
// out: the loop's `stop()` before the deletes, and on the consent path the
// open wait of up to 400 ms per leg, which applies only while another
// exchange still holds the port.
const _: () = assert!(
    2 * warrenguard_natpmp_client::INITIAL_TIMEOUT_MS < TEARDOWN_RELEASE_BOUND.as_millis() as u64
);

/// How long the teardown waits for the aborted NAT-PMP controller to release
/// what it owns before giving up on the ordering.
const CONTROLLER_SHUTDOWN_BOUND: std::time::Duration = std::time::Duration::from_secs(1);

/// Decides whether ADR-0006 B2-lite idle cover is armed for this session.
///
/// `knob` is `WARREN_IDLE_COVER` (read once via
/// `warrenguard_config::knobs::idle_cover_enabled`). `daita_requested` is the
/// client's DAITA opt-in. Idle cover and DAITA are mutually exclusive
/// cover mechanisms (DAITA carries its own padding), so idle cover is
/// armed only when the knob is on AND DAITA is not requested.
///
/// The returned bool is the SINGLE source of truth that gates both the
/// transport keep-alive (idle cover disables the keep-alive PING) and the
/// pump choice (the idle-cover pump variant emits jittered dummies). They
/// MUST flip together: a keep-alive-disabled config with a plain pump has
/// no liveness mechanism beyond the idle timeout.
#[must_use]
fn idle_cover_effective(knob: bool, daita_requested: bool) -> bool {
    knob && !daita_requested
}

/// The log line recording where the TUN address came from. It names no
/// address: the exit keys the session on the inner IPv4 it assigned, so a
/// log carrying it ties whoever holds the log to that session.
#[must_use]
fn tun_address_line(spec: &warrenguard_transport::IpAssignSpec) -> String {
    format!(
        "{TRACE_PREFIX} multi-hop TUN using the exit-allocated IPv4 (dual_stack={})",
        spec.assigned_v6.is_some()
    )
}

/// The escalation that rebuilds the tunnel when a reconnect republished a
/// different inner IPv4 than the TUN holds, or `None` when it did not move.
/// Like [`tun_address_line`] it names neither address: it is logged here
/// and travels on as the tunnel's close error.
#[must_use]
fn reassignment_escalation(
    tun_ip: std::net::Ipv4Addr,
    republished: &warrenguard_transport::IpAssignSpec,
) -> Option<String> {
    (republished.assigned != tun_ip).then(|| {
        "exit reassigned the tunnel IPv4 on reconnect; rebuilding the tunnel to adopt it".to_owned()
    })
}

/// Derives a deterministic IPv4 in `warrenguard_config::TUNNEL_POOL_CIDR`
/// (`10.66.0.0/16`) from the client Ed25519 pubkey bytes.
///
/// Multi-hop /v1 has no server-side IP allocator (the relay is
/// HPKE-blind, the exit talks ciphertext only); the client picks its
/// own slot. Using the pubkey makes the slot stable across reconnects
/// for the same identity and lets two different identities very
/// likely land on different IPs (~1/65 000 collision odds).
///
/// Skips the network address `10.66.X.0` and the gateway `10.66.X.1`
/// to avoid reserved values, and the exit's content-blocking resolvers,
/// which a tunnel address would shadow with a local one.
#[must_use]
fn derive_multi_hop_tun_ip(pubkey_bytes: &[u8; 32]) -> std::net::Ipv4Addr {
    let octet_c = pubkey_bytes[0];
    let octet_d = pubkey_bytes[1].max(2);
    let derived = std::net::Ipv4Addr::new(10, 66, octet_c, octet_d);
    if talpid_types::net::CONTENT_BLOCKING_RESOLVERS.contains(derived) {
        // The block is the /26 at `.0`, so the next 64 addresses are free.
        return std::net::Ipv4Addr::new(10, 66, octet_c, octet_d + 64);
    }
    derived
}

/// Builds a `TunConfig` for the multi-hop path with the given IPv4 and
/// an optional exit-allocated IPv6 (multi-hop `/v2` dual-stack).
/// MTU pinned to 1280 (Warren `TUNNEL_INITIAL_MTU`), v4
/// gateway pinned to `10.66.0.1`. When `ipv6` is `Some`, the v6 address
/// is added and the gateway is pinned to `fdcc:f:1::1`
/// (`TUNNEL_GATEWAY_IPV6`); `None` keeps the TUN v4-only and the
/// firewall blocks native v6 (no leak).
fn build_multi_hop_tun_config(
    ipv4: std::net::Ipv4Addr,
    ipv6: Option<std::net::Ipv6Addr>,
) -> TunConfig {
    let mut addresses: Vec<IpAddr> = vec![IpAddr::V4(ipv4)];
    if let Some(v6) = ipv6 {
        addresses.push(IpAddr::V6(v6));
    }
    TunConfig {
        #[cfg(target_os = "linux")]
        name: None,
        #[cfg(target_os = "linux")]
        packet_information: false,
        addresses,
        // 1280 matches the multi-hop CLI binary default and the
        // baseline `TUNNEL_INITIAL_MTU` floor agreed in /v1 obfuscation
        // doctrine. DPLPMTUD on the QUIC transport may negotiate higher
        // path-MTU; the TUN itself stays at the safe floor.
        mtu: 1280,
        ipv4_gateway: std::net::Ipv4Addr::new(10, 66, 0, 1),
        ipv6_gateway: ipv6.map(|_| std::net::Ipv6Addr::new(0xfdcc, 0x000f, 0x0001, 0, 0, 0, 0, 1)),
        routes: vec![],
        allow_lan: false,
        dns_servers: None,
        excluded_packages: vec![],
        #[cfg(target_os = "windows")]
        resource_dir: std::path::PathBuf::new(),
    }
}

/// Builds the `TunnelMetadata` payload emitted with `Up` / `Down`
/// events. `daita_active` is the negotiated per-session truth (the exit
/// granted a machine), never the requested setting.
fn build_tunnel_metadata(tun: &Tun, config: &TunConfig, daita_active: bool) -> TunnelMetadata {
    // Interface name: pulled from the device when possible (Linux
    // may have auto-assigned it); fallback to "warren0" otherwise.
    let interface = tun
        .interface_name()
        .unwrap_or_else(|_| "warren0".to_owned());
    TunnelMetadata {
        interface,
        ips: config.addresses.clone(),
        ipv4_gateway: config.ipv4_gateway,
        ipv6_gateway: config.ipv6_gateway,
        daita_active,
        effective_mtu: None,
        legs_bonded: 0,
        legs_not_delivering: 0,
    }
}

/// Maps the multi-hop setup's DAITA capability echo onto the pump-shared
/// state driving the defense.
///
/// The contract mirrors the `wants_ipv6`/`ipv6` echo: the presence of a spec
/// in the setup response is the exit's authoritative answer for THIS session.
///
/// - Granted (a semantically non-empty spec): the DAITA pumps must drive that
///   machine, so build the shared state; an unbuildable server-supplied spec
///   is a handshake-level error (reconnect) because running the plain pumps
///   instead would leave the user undefended behind an "on" toggle.
/// - Not granted: `Ok(None)`, run the plain pumps and surface the inactivity
///   (the caller records `daita_active = false`); loud when it was requested.
fn multi_hop_daita_shared(
    requested: bool,
    negotiated: Option<warrenguard_wire::DaitaConfig>,
) -> Result<Option<warrenguard_transport::supervised_pump::DaitaShared>, Error> {
    match negotiated {
        Some(spec) if spec.is_enabled() => {
            let state = warrenguard_daita::DaitaState::from_config(&spec, Instant::now())
                .map_err(|e| Error::Handshake(HandshakeFailure::DaitaSpec(e)))?;
            log::info!(
                "{TRACE_PREFIX} multi-hop DAITA negotiated machines={}",
                state.machines_count()
            );
            Ok(Some(std::sync::Arc::new(parking_lot::Mutex::new(state))))
        }
        Some(_) | None => {
            if requested {
                log::warn!(
                    "{TRACE_PREFIX} DAITA was requested but this exit did NOT grant it; \
                     running undefended pumps. DAITA is UNAVAILABLE on this session - \
                     surfaced, not a silent fallback."
                );
            }
            Ok(None)
        }
    }
}

/// How long a closed first session waits for the supervisor's own verdict:
/// the supervisor drops its session watch as it returns, so its error follows
/// the closure by a scheduling round, never by a dial.
const SUPERVISOR_VERDICT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The admission of the tunnel's main session, shared with Android
/// (Lexter compliance report § 3.1).
pub use warren_app_routes::main_anchor::MAIN_SESSION_ADMISSION;

/// Why the main supervisor stopped, as far as the first-session error needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupervisorVerdict {
    /// The engine found no entry this network routes (forum topic 210).
    Unroutable,
    /// The tokens-only main session had no token the exit would admit.
    NoToken(NoSessionTokenCause),
    /// The post-quantum seal is required and the exit offers none.
    PostQuantumUnavailable,
    /// Anything else.
    Other,
}

impl SupervisorVerdict {
    fn of(error: &MultiHopError) -> Self {
        match error {
            MultiHopError::NoReachableEntry => Self::Unroutable,
            MultiHopError::NoSessionToken(cause) => Self::NoToken(*cause),
            MultiHopError::PostQuantumUnavailable => Self::PostQuantumUnavailable,
            _ => Self::Other,
        }
    }
}

/// The auth-failed token of a tokens-only main session that found no token
/// the exit admits while the subscription is active: the wallet's other
/// devices, or an older client of it, hold this epoch's tokens. The apps offer
/// the account's device list on it.
pub const NO_SESSION_TOKEN_REASON: &str = "[NO_SESSION_TOKEN]";

/// The error a first session that closed before it came up ends in, naming
/// the cause the log needs instead of a generic failure. Every case stays
/// recoverable: a network change brings an entry back, and the token refresh
/// refills an empty store.
///
/// A missing token is an exit refusal for the state machine
/// (`talpid-core`'s `exit_refusal`), so a session that never comes up is
/// surfaced instead of dialed in silence: as the device limit when the exit
/// said every token is in use elsewhere, and otherwise as an expired account
/// when the account API says there is no subscription (no subscription, no
/// token) or as [`NO_SESSION_TOKEN_REASON`] once an active one has waited the
/// refusal patience out.
fn initial_session_closed(verdict: SupervisorVerdict) -> Error {
    match verdict {
        SupervisorVerdict::Unroutable => Error::Handshake(HandshakeFailure::Unroutable),
        SupervisorVerdict::NoToken(NoSessionTokenCause::AllInUse) => {
            let reason = format!(
                "[TOO_MANY_CONNECTIONS] the exit refused every session token \
                 ({}); other devices of the account hold them",
                NoSessionTokenCause::AllInUse
            );
            Error::SessionRejected(Refusal {
                reason: reason.clone(),
                if_active: Some(reason),
                retry_while_unverified: false,
            })
        }
        SupervisorVerdict::NoToken(cause) => Error::SessionRejected(Refusal {
            retry_while_unverified: true,
            reason: format!(
                "[EXPIRED_ACCOUNT] no anonymous session token the exit admits ({cause}), and \
                 no active subscription to mint one"
            ),
            if_active: Some(format!(
                "{NO_SESSION_TOKEN_REASON} no anonymous session token the exit admits \
                 ({cause}) although the subscription is active"
            )),
        }),
        SupervisorVerdict::PostQuantumUnavailable => {
            Error::Handshake(HandshakeFailure::PostQuantumUnavailable)
        }
        SupervisorVerdict::Other => Error::Handshake(HandshakeFailure::SupervisorStopped),
    }
}

/// The relay ids among `relays` this host holds no route to on any family
/// they publish, from the engine's kernel probe
/// ([`warrenguard_transport::reachable_entries`]). The probe carries the
/// escape a route lookup needs to see the physical network while a Warren
/// tunnel is up: on Linux the carrier's fwmark, which the tunnel's policy rule
/// sends to the main table. macOS and Windows resolve their escape per dial
/// from the physical interface; unescaped there, a route lookup can only see
/// the tunnel's added routes on top of the physical ones, so it may keep an
/// entry the dial then finds unroutable, never drop a routable one.
#[must_use]
pub fn warren_unroutable_relays(
    relays: &[&warrenguard_multihop::RelayDescriptorSigned],
) -> Vec<[u8; 16]> {
    #[cfg(target_os = "linux")]
    let bypass = Some(warren_carrier_socket_bypass(0));
    #[cfg(not(target_os = "linux"))]
    let bypass: Option<warrenguard_tun_core::SocketBypass> = None;
    let routed = warrenguard_transport::reachable_entries(
        relays.iter().copied(),
        std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0)),
        bypass,
    )
    .unwrap_or_default();
    relay_ids_left_out(relays, &routed)
}

/// The relay ids of `relays` whose index is not in `kept`.
fn relay_ids_left_out(
    relays: &[&warrenguard_multihop::RelayDescriptorSigned],
    kept: &[usize],
) -> Vec<[u8; 16]> {
    relays
        .iter()
        .enumerate()
        .filter(|(i, _)| !kept.contains(i))
        .map(|(_, r)| r.relay_id)
        .collect()
}

/// The [`SocketBypass`](warrenguard_tun_core::SocketBypass) the Warren carrier
/// (QUIC dial) socket must carry so `default_route_split`'s `/1` split-default
/// captures every OTHER destination, exit IP included, without capturing the
/// tunnel's own packets (Port Fail / TunnelCrack ServerIP fix; see
/// `warrenguard_route_split::socket_bypass`). `phys_ifindex` is the physical
/// egress interface index; Linux ignores it (`SO_MARK` needs no interface).
///
/// Windows resolves the index via [`discover_warren_phys_ifindex`] first and
/// propagates its error with `?`: there is no destination-route fallback
/// there, so a carrier that cannot be marked must never dial at all.
///
/// macOS (multi-hop only) binds with `IP_BOUND_IF`, but PREFERRED not
/// mandatory: the bind can lose all egress once the physical default becomes
/// ifscoped on a multi-interface host. So the bind is applied and then VERIFIED
/// by [`carrier_egress_guard`], which reverts to the `<carrier_ip>/32 DefaultNode`
/// route (the proven-safe escape) if no bytes come back. A bind that cannot be
/// resolved simply falls back to that same `/32` route (never fail-closed:
/// fail-closed here would take egress down).
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[must_use]
fn warren_carrier_socket_bypass(phys_ifindex: u32) -> warrenguard_tun_core::SocketBypass {
    warrenguard_route_split::socket_bypass::tunnel_socket_bypass(phys_ifindex)
}

/// Resolves the physical egress interface index for the macOS carrier bind
/// (`IP_BOUND_IF`) from the current IPv4 default route, before the tunnel
/// default is installed. Returns `None` (never an error) when it cannot be
/// resolved: on macOS a bind is PREFERRED, not mandatory, so the caller falls
/// back to the `<carrier_ip>/32 DefaultNode` route escape rather than failing
/// the connect. This is the opposite of the Windows contract on purpose (a
/// macOS fail-closed bind would blackhole all egress).
#[cfg(target_os = "macos")]
struct CarrierNetwork {
    /// Index the `IP_BOUND_IF` bind is applied with.
    ifindex: u32,
    /// Interface NAME, carried so a dead-egress diagnosis can name it. A name
    /// is not identity material; the gateway that completes the fingerprint
    /// stays out of every log line.
    interface: String,
    /// Per-network key of the verdict cache.
    fingerprint: String,
}

/// What the carrier egress guard remembers about the bind on the network the
/// host currently sits on.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarrierBindVerdict {
    /// The bound carrier socket egressed on this network.
    BindOk,
    /// The bind black-holed here, so the connect path pre-installs the
    /// `<carrier_ip>/32` escape instead.
    RouteOnly,
}

/// Read-only observations about the carrier path, for a diagnostics command.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarrierDiagnostics {
    /// Cached bind verdict for the network the default route points at, with
    /// how many seconds ago it was measured. `None` when the network is unknown
    /// to the cache, its entry has expired, or there is no default route.
    pub verdict: Option<(CarrierBindVerdict, u64)>,
    /// Lifetime after which a cached verdict stops being replayed.
    pub verdict_ttl_seconds: u64,
    /// Names of the active non-tunnel interfaces sharing the default gateway's
    /// subnet, when there are two or more. Names only: an address here would be
    /// identity material.
    pub dual_homed_interfaces: Vec<String>,
}

/// Collect the carrier observations without changing anything.
///
/// Nothing here probes the network, rewrites the verdict cache or touches the
/// live tunnel: a diagnostics command that perturbs the state it reports on is
/// worse than no command.
#[cfg(target_os = "macos")]
pub async fn warren_carrier_diagnostics(
    route_manager: &talpid_routing::RouteManagerHandle,
    cache_dir: Option<&std::path::Path>,
) -> CarrierDiagnostics {
    let ttl = carrier_verdict_cache::VERDICT_TTL.as_secs();
    let Ok((Some(v4), _v6)) = route_manager.get_default_routes().await else {
        return CarrierDiagnostics {
            verdict: None,
            verdict_ttl_seconds: ttl,
            dual_homed_interfaces: Vec::new(),
        };
    };
    let fingerprint = carrier_verdict_cache::network_fingerprint(&v4.interface, v4.router_ip);
    let verdict =
        carrier_verdict_cache::peek_verdict(&fingerprint, cache_dir).map(|(verdict, age)| {
            let kind = match verdict {
                carrier_verdict_cache::CachedVerdict::BindOk => CarrierBindVerdict::BindOk,
                carrier_verdict_cache::CachedVerdict::RouteOnly => CarrierBindVerdict::RouteOnly,
            };
            (kind, age)
        });
    CarrierDiagnostics {
        verdict,
        verdict_ttl_seconds: ttl,
        dual_homed_interfaces: dual_homing::observe_dual_homing(v4.router_ip),
    }
}

#[cfg(target_os = "macos")]
async fn discover_warren_carrier_network_macos(
    route_manager: &talpid_routing::RouteManagerHandle,
) -> Option<CarrierNetwork> {
    match route_manager.get_default_routes().await {
        Ok((Some(v4), _v6)) => {
            let idx = u32::from(v4.interface_index);
            if idx == 0 {
                log::warn!(
                    "Warren: macOS IPv4 default route reports interface index 0; \
                     skipping the carrier bind, using the /32 route escape"
                );
                None
            } else {
                // The default route names ONE interface, so a host that reaches
                // the same LAN through a second one is invisible from here. The
                // observation is emitted once per connect, next to the datum it
                // qualifies.
                crate::dual_homing::warn_if_dual_homed(v4.router_ip);
                let fingerprint =
                    carrier_verdict_cache::network_fingerprint(&v4.interface, v4.router_ip);
                Some(CarrierNetwork {
                    ifindex: idx,
                    interface: v4.interface,
                    fingerprint,
                })
            }
        }
        Ok((None, _v6)) => {
            log::warn!(
                "Warren: no IPv4 default route to bind the macOS carrier to; \
                 using the /32 route escape (no socket bind)"
            );
            None
        }
        Err(e) => {
            log::warn!(
                "Warren: failed to resolve the macOS physical interface for the \
                 carrier bind ({e}); using the /32 route escape"
            );
            None
        }
    }
}

/// Resolves the physical egress interface for the Windows carrier-socket
/// bypass (`IP_UNICAST_IF`). Mandatory: the dial needs the same default
/// route the bypass pins to, so a resolution failure fails the connect
/// closed (Port Fail / TunnelCrack ServerIP fix) instead of dialing the
/// carrier unmarked and self-poisoning once the split-default route lands.
///
/// # Errors
///
/// The physical interface could not be discovered (offline host, or only
/// tunnel interfaces present).
#[cfg(target_os = "windows")]
async fn discover_warren_phys_ifindex() -> Result<u32, Error> {
    warrenguard_route_split::default_route_split_windows::discover_physical_ifindex()
        .await
        .map_err(|e| {
            log::warn!(
                "Warren: failed to discover the physical interface for the mandatory \
                 carrier-socket bypass: {e}"
            );
            Error::Handshake(HandshakeFailure::NoPhysicalInterface(e))
        })
}

/// Build the `RequiredRoute`s to redirect user traffic through the TUN on
/// macOS. Adapted from the upstream Mullvad routing pattern to Warren's
/// needs (single exit, Quinn QUIC transport).
///
/// macOS strategy - do NOT reproduce the Linux `/1 + /1` recipe:
///
/// **`0.0.0.0/0 dev <tun>`** - default redirect, unconditional. Prefix 0 triggers the
/// `tunnel_default_routes` special case in talpid-routing macOS (`mod.rs:344-354`) which:
/// - Transforms the previous default `0.0.0.0/0 via gw dev <physical>` into an **ifscope** route
///   (= visible only to sockets bound to the physical iface).
/// - Posts the new default `0.0.0.0/0 dev <tun>` un-scoped (= visible to everything else, i.e.
///   user traffic).
///
/// The carrier escapes the ifscope capture via the destination-keyed
/// `<carrier_ip>/32 NetNode::DefaultNode` exception (talpid-routing resolves
/// the best physical default at apply time). This is the Port Fail /
/// TunnelCrack ServerIP shape (ANY app dialing the carrier IP escapes the
/// tunnel, not just the daemon's own socket) and it is a DELIBERATE,
/// documented trade-off: the socket-level `IP_BOUND_IF` bypass that replaced
/// it in v1.7.0 loses ALL egress after the default-route swap on
/// multi-interface hosts (Ethernet + Wi-Fi + VM bridges: sendto succeeds,
/// zero packets on the wire, tunnel silently dead: the carrier-blackhole
/// failure mode). Do not remove this exception again without validating
/// datagram egress against a REAL exit on a multi-interface macOS host,
/// post-route-swap.
///
/// Cleanup is automatic via `cleanup_routes` + `try_restore_default_routes`
/// (with exponential backoff retry, `mod.rs:613-671`) when the tunnel
/// tears down.
///
/// macOS has no policy routing (= one routing table); the ifscope
/// mechanism is the native Darwin equivalent of Linux's table 100.
///
/// Returned split into `(bypass, tunnel_default)` so the caller installs them
/// in two ORDERED `add_routes` calls. Within a single call talpid-routing
/// macOS applies the tunnel default BEFORE the `DefaultNode` bypass, which
/// opens a millisecond window where the wildcard-bound QUIC socket has its
/// carrier packets captured by `0/0 dev tun` (self-nesting; no plaintext leak,
/// but garbage). Installing the bypass in its own call first makes the window
/// zero.
#[cfg(target_os = "macos")]
#[must_use]
fn build_warren_tunnel_routes_macos_ordered(
    tun_iface: &str,
    carrier_ips: &[IpAddr],
) -> (Vec<RequiredRoute>, Vec<RequiredRoute>) {
    use talpid_routing::NetNode;

    let bypass: Vec<RequiredRoute> = carrier_ips
        .iter()
        .map(|ip| RequiredRoute::new(IpNetwork::from(*ip), NetNode::DefaultNode))
        .collect();
    let tun_node = Node::device(tun_iface.to_owned());
    let default_v4 = ipnetwork::Ipv4Network::new(std::net::Ipv4Addr::new(0, 0, 0, 0), 0)
        .expect("0.0.0.0/0 is a valid prefix");
    let defaults = vec![RequiredRoute::new(IpNetwork::V4(default_v4), tun_node)];
    (bypass, defaults)
}

/// The escape a route session's carrier needs on a macOS network where the
/// main session's could not be bound to the physical interface: the relay's
/// `/32` route outside the tunnel, the same one the main carrier uses there.
#[cfg(target_os = "macos")]
fn macos_relay_escape(
    route_manager: talpid_routing::RouteManagerHandle,
    tun_iface: String,
) -> app_routes::session::RelayEscape {
    std::sync::Arc::new(move |relay: std::net::SocketAddr| {
        let route_manager = route_manager.clone();
        let (escape, _) = build_warren_tunnel_routes_macos_ordered(&tun_iface, &[relay.ip()]);
        Box::pin(async move {
            if let Err(e) = route_manager.add_routes(escape.into_iter().collect()).await {
                log::warn!("App routing: the route relay escape could not be installed: {e}");
            }
        })
    })
}

/// Detects the name of the interface carrying the IPv4 default
/// route. Used when posting bypass routes for the exit IPs.
///
/// Reads `/proc/net/route`: text format with a header line, then
/// `Iface\tDestination\tGateway\t...` lines. The default route has
/// `Destination == 00000000`. Returns the first match.
///
/// # Errors
///
/// I/O on `/proc/net/route` (non-Linux system, `/proc` not mounted)
/// or no IPv4 default route (isolated machine).
#[cfg(target_os = "linux")]
fn detect_default_iface() -> std::io::Result<String> {
    let routes = std::fs::read_to_string("/proc/net/route")?;
    for line in routes.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 2 && fields[1] == "00000000" {
            return Ok(fields[0].to_owned());
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no IPv4 default route in /proc/net/route",
    ))
}

#[cfg(test)]
mod tun_address_log_tests {
    use std::net::Ipv4Addr;

    use warrenguard_transport::IpAssignSpec;

    use super::{reassignment_escalation, tun_address_line};

    fn assigned(address: Ipv4Addr) -> IpAssignSpec {
        IpAssignSpec {
            assigned: address,
            prefix_len: 16,
            gateway: Ipv4Addr::new(10, 66, 0, 1),
            assigned_v6: None,
            prefix_len_v6: 0,
            gateway_v6: None,
        }
    }

    #[test]
    fn the_tun_address_line_names_no_inner_address() {
        // The exit keys the session on the inner IPv4 it assigned, so a log
        // line carrying it ties the user's log to that session.
        let line = tun_address_line(&assigned(Ipv4Addr::new(10, 66, 7, 201)));

        assert!(!line.contains("10.66."), "{line}");
        assert!(line.contains("dual_stack=false"), "{line}");
    }

    #[test]
    fn a_moved_inner_address_escalates_without_naming_either_address() {
        // The escalation is logged here and travels on as the tunnel's close
        // error, so it carries neither the old nor the new address.
        let msg = reassignment_escalation(
            Ipv4Addr::new(10, 66, 7, 201),
            &assigned(Ipv4Addr::new(10, 66, 3, 17)),
        )
        .expect("a moved address must rebuild the tunnel");

        assert!(!msg.contains("10.66."), "{msg}");
    }

    #[test]
    fn a_republished_inner_address_that_did_not_move_escalates_nothing() {
        let address = Ipv4Addr::new(10, 66, 7, 201);

        assert_eq!(reassignment_escalation(address, &assigned(address)), None);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod route_anchor_tests {
    use std::sync::Arc;

    use warrenguard_multihop::{RouteKemPublicKey, RouteKemSecretKey};
    use warrenguard_wire::WarrenPubkey;

    use super::*;

    struct Directory(Option<RouteKemPublicKey>);

    impl app_routes::RouteAdmissionSource for Directory {
        fn kem(&self) -> Option<RouteKemPublicKey> {
            self.0.clone()
        }

        fn offers_routes(&self, _exit_id: &[u8; 16]) -> bool {
            true
        }
    }

    fn offering() -> Directory {
        Directory(Some(
            RouteKemSecretKey::derive(&[0x71; 32], 1)
                .unwrap()
                .public_key()
                .clone(),
        ))
    }

    fn params(routes: bool, directory: Option<Directory>) -> WarrenTunnelParameters {
        WarrenTunnelParameters {
            exit_id: RelayExitId::ZERO,
            country_code: String::new(),
            city: String::new(),
            exit_addr: WarrenExitAddr::new(WarrenPubkey::from_bytes([1u8; 32])),
            signing_key: SigningKey::from_bytes(&[0u8; 32]),
            n_connections: 1,
            setup_clock: None,
            features: 0,
            multi_hop: None,
            alpn_protocols: Vec::new(),
            on_reconnect: None,
            on_path_rtt: None,
            on_exit_draining: None,
            on_egress_verdict: None,
            warren_register_migrate_handle: None,
            warren_drain_migrate: None,
            warren_dial_refused: None,
            warren_pre_swap_check: None,
            warren_on_overlap_swapped: None,
            nat_pmp: None,
            nat_pmp_observer: None,
            nat_pmp_control_rx: None,
            max_rate_control_rx: None,
            lan_networks: None,
            include_only: false,
            direct_p2p_owner: None,
            tunnel_resolvers: Vec::new(),
            enable_daita: false,
            require_pq: false,
            session_tokens: None,
            port_entitlement_provider: None,
            app_routes_rx: routes
                .then(|| tokio::sync::watch::channel(app_routes::AppRoutesPlan::default()).1),
            on_app_routes: None,
            route_admission: directory
                .map(|d| Arc::new(d) as Arc<dyn app_routes::RouteAdmissionSource>),
            credentials: None,
            cache_dir: None,
        }
    }

    #[test]
    fn a_tunnel_with_per_app_routes_anchors_when_route_admission_is_offered() {
        assert!(route_anchor_for(&params(true, Some(offering()))).is_some());
    }

    #[test]
    fn a_tunnel_that_cannot_run_per_app_routes_never_anchors() {
        assert!(route_anchor_for(&params(false, Some(offering()))).is_none());
    }

    #[test]
    fn a_tunnel_with_no_route_admission_source_does_not_anchor() {
        assert!(route_anchor_for(&params(true, None)).is_none());
    }

    #[test]
    fn a_tunnel_started_before_the_directory_offered_a_key_anchors_once_it_does() {
        let anchor = route_anchor_for(&params(true, Some(Directory(None))))
            .expect("an anchor waiting for its key");

        assert!(!anchor.has_key());
        assert_eq!(
            anchor.current_state(),
            warrenguard_transport::route_anchor::AnchorState::Unavailable
        );
    }
}

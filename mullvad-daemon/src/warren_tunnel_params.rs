//! Builds a complete [`talpid_warren_tunnel::WarrenTunnelParameters`]
//! from the separate building blocks (relay selector + BIP39 signing
//! key + config constants).
//!
//! Dedicated module for two reasons: it can be tested in isolation,
//! and it is the single place where parameters not picked by the
//! selector (`n_connections`, `features`) are decided.
//!
//! Caller: [`crate::tunnel::ParametersGenerator::produce_warren_tunnel_params`],
//! invoked from the tunnel state machine when Warren mode is active.

use std::net::SocketAddr;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use mullvad_types::settings::{CustomExitFormat, WarrenCustomExitSettings};
use talpid_warren_tunnel::{ExitOperator, MultiHopConfig, NatPmpConfig, WarrenTunnelParameters};
use warren_discovery_core::warren_types::{ExitId, WarrenExitAddr, WarrenPubkey};
use warren_discovery_core::{SelectorError, WarrenRelayQuery};
use warrenguard_multihop::exit_string::{ExitString, ExitStringError};
use warrenguard_multihop::{
    ExitDescriptorSigned, KemSuite, RelayDescriptorSigned, SigAlg,
    exit_descriptor_signing_payload_pq, negotiate_seal_suite, relay_descriptor_signing_payload,
};

use crate::warren_relay_selector::DaemonWarrenRelaySelector;

/// Errors raised while assembling Warren tunnel parameters.
#[derive(Debug, thiserror::Error)]
pub enum AssembleError {
    /// No Warren relay matched the query (or the list was empty).
    #[error("warren relay selection failed: {0}")]
    Selector(#[from] SelectorError),

    /// The persisted/advanced custom-exit override is malformed (bad
    /// endpoint or pubkey). Surfaced instead of silently falling back to
    /// the roster so the user learns their override is wrong rather than
    /// connecting somewhere they did not intend.
    #[error("invalid custom exit: {0}")]
    CustomExit(String),

    /// The stored exit string does not read: the engine's reader names
    /// the check that refused it.
    #[error("the custom exit string is refused")]
    CustomExitString(#[source] ExitStringError),

    /// The exit string reads, but names no identity key or no seal key of
    /// a suite this build dials with: the app needs an update.
    #[error("this custom exit names no key this version of the app can use: update the app")]
    CustomExitUnsupportedKeys,

    /// The custom exit offers no seal at or above the floor this tunnel
    /// dials under. Its server predates the exit string, or runs with a
    /// separate classical key: the owner updates it and pastes the exit
    /// string it prints.
    #[error(
        "this custom exit offers no quantum-resistant seal, which the quantum-resistant \
         setting requires: update its server and paste the exit string it prints"
    )]
    CustomExitBelowSealFloor,
}

/// An exit whose datapath this client PROVED alive, with the unix second
/// of the proof.
///
/// The roster is authoritative about policy (drained, decommissioned,
/// revoked). About reachability it speaks only as the contract's judge of it
/// says: an exit leaves `GET /v1/exits` by missing heartbeats, which withdraws
/// it while most of the fleet is listed fresh and says nothing in the stall
/// shape, as on 2026-08-29, when a stalled API host expired the whole
/// fleet's heartbeats while every node was serving traffic normally. A
/// client holding a live tunnel to one of those exits has strictly better
/// evidence than the list it just fetched, and throwing that evidence away
/// is what turned a backend hiccup into a host-wide kill-switch block.
#[derive(Debug, Clone)]
pub struct LastGoodExit {
    /// Dial address plus the exit's Ed25519 identity.
    pub exit_addr: WarrenExitAddr,
    /// Stable 16-byte exit id (the TOFU pin key, and the drain-set key).
    pub exit_id: ExitId,
    /// ISO 3166-1 alpha-2 of the exit, for the UI and the query echo.
    pub country_code: String,
    /// City of the exit.
    pub city: String,
    /// ALPN tokens this exit was dialed with.
    pub alpn_protocols: Vec<Vec<u8>>,
    /// Unix second at which the datapath last proved itself alive.
    pub proven_at_unix: u64,
}

/// How long a liveness proof stays usable as a fallback.
///
/// Sized against what it is for, not against comfort: the 2026-08-29
/// selection failure landed 34 seconds after the tunnel last carried
/// traffic. Ten minutes absorbs that class with room to spare while still
/// expiring on its own, so a genuinely decommissioned exit cannot be
/// redialed forever by a client that never restarts.
pub const LAST_GOOD_MAX_AGE_SECS: u64 = 600;

/// Whether a proven-alive exit may be redialed after selection found
/// nothing.
///
/// Two independent reasons to refuse, and both matter:
///
/// - **The proof went stale.** Liveness is a perishable observation. Past
///   [`LAST_GOOD_MAX_AGE_SECS`] we no longer know anything the roster does
///   not, so we defer to the roster.
/// - **A policy signal says stop.** A drained exit announces itself in
///   band (ADR 36) and the daemon records it in its avoid-set. Policy
///   ALWAYS outranks ground truth: "I can still reach it" is not a reason
///   to keep using a node the operator is draining.
///
/// Revocation needs no clause here: a revoked exit fails the TOFU pin or
/// the handshake, so the redial fails on its own and the normal retry
/// path takes over.
#[must_use]
pub fn last_good_is_usable(
    proven_at_unix: u64,
    exit_id: &ExitId,
    now_unix: u64,
    drained_exit_ids: &[[u8; 16]],
) -> bool {
    let age = now_unix.saturating_sub(proven_at_unix);
    if age > LAST_GOOD_MAX_AGE_SECS {
        return false;
    }
    !drained_exit_ids.contains(exit_id.as_bytes())
}

impl LastGoodExit {
    /// [`last_good_is_usable`] against this record's own fields.
    #[must_use]
    pub fn is_usable(&self, now_unix: u64, drained_exit_ids: &[[u8; 16]]) -> bool {
        last_good_is_usable(
            self.proven_at_unix,
            &self.exit_id,
            now_unix,
            drained_exit_ids,
        )
    }
}

/// Rebuilds tunnel parameters from a [`LastGoodExit`], for the case where
/// the roster yielded no candidate at all but this client can see that the
/// exit it was just using works.
///
/// Deliberately symmetric with the failover fallback in
/// [`assemble_failover_for_attempt`], which already retries the same exit
/// rather than stranding the user in a blocking error state when no
/// alternative exists. The reasoning is identical one level up: a roster
/// that lost an exit must not wall a user who can see that exit working.
#[must_use]
pub fn assemble_from_last_good(
    last_good: &LastGoodExit,
    signing_key: SigningKey,
    multi_hop: Option<MultiHopConfig>,
    nat_pmp: Option<NatPmpConfig>,
) -> WarrenTunnelParameters {
    WarrenTunnelParameters {
        exit_addr: last_good.exit_addr.clone(),
        exit_id: last_good.exit_id,
        exit_operator: ExitOperator::Warren,
        country_code: last_good.country_code.clone(),
        city: last_good.city.clone(),
        signing_key,
        n_connections: DEFAULT_N_CONNECTIONS,
        setup_clock: Some(crate::warren_api_clock::shared().setup_clock()),
        features: DEFAULT_FEATURES,
        alpn_protocols: last_good.alpn_protocols.clone(),
        multi_hop,
        // Set by `produce_warren_tunnel_params` post-assembly.
        node_identities: Default::default(),
        on_reconnect: None,
        on_path_rtt: None,
        on_exit_draining: None,
        on_egress_verdict: None,
        warren_register_migrate_handle: None,
        warren_drain_migrate: None,
        warren_dial_refused: None,
        warren_pre_swap_check: None,
        warren_on_overlap_swapped: None,
        nat_pmp,
        nat_pmp_observer: None,
        nat_pmp_control_rx: None,
        max_rate_control_rx: None,
        lan_networks: None,
        include_only: false,
        tunnel_resolvers: Vec::new(),
        enable_daita: false,
        require_pq: false,
        session_tokens: None,
        port_entitlement_provider: None,
        app_routes_rx: None,
        on_app_routes: None,
        route_admission: None,
        credentials: None,
        // Set by the generator from the daemon's configuration.
        cache_dir: None,
    }
}

/// Number of parallel QUIC connections. `8` captures ~95% of the
/// multi-conn benefit (the throughput curve plateaus around N=8, cf.
/// warren-core `bench/scripts/m3e-multi-conn-sweep.sh` and the
/// standalone warren-client default). Mono-conn (`1`) caps the whole
/// tunnel on a single exit-side pump task (~350 Mbps measured against
/// a cpx32 exit).
const DEFAULT_N_CONNECTIONS: u8 = 8;

/// Valid range for the parallel-connection count. Above 16 the m3e
/// sweep shows no measurable gain (N=32 adds ~5% over N=8) while the
/// exit pays one pump task per connection.
pub const N_CONNECTIONS_RANGE: std::ops::RangeInclusive<u8> = 1..=16;

/// Env var overriding the persisted `Settings::warren_n_connections`
/// (ops/debug surface, mirrors `WARREN_API_URL` precedence).
pub const N_CONNECTIONS_ENV: &str = "WARREN_N_CONNECTIONS";

/// Resolves the effective parallel-connection count:
/// env var > persisted setting > compiled default.
///
/// Invalid or out-of-range values are ignored with a warning rather
/// than clamped, so a typo cannot silently change the wire profile.
pub fn resolve_n_connections(setting: Option<u8>) -> u8 {
    resolve_n_connections_from(std::env::var(N_CONNECTIONS_ENV).ok().as_deref(), setting)
}

fn resolve_n_connections_from(env: Option<&str>, setting: Option<u8>) -> u8 {
    if let Some(raw) = env {
        match raw.trim().parse::<u8>() {
            Ok(n) if N_CONNECTIONS_RANGE.contains(&n) => {
                log::warn!("{N_CONNECTIONS_ENV}={n} overrides the persisted n_connections setting");
                return n;
            }
            _ => log::warn!(
                "ignoring invalid {N_CONNECTIONS_ENV}={raw:?} (expected integer in {:?})",
                N_CONNECTIONS_RANGE
            ),
        }
    }
    match setting {
        Some(n) if N_CONNECTIONS_RANGE.contains(&n) => n,
        Some(n) => {
            log::warn!(
                "ignoring out-of-range persisted n_connections={n}, \
                 using default {DEFAULT_N_CONNECTIONS}"
            );
            DEFAULT_N_CONNECTIONS
        }
        None => DEFAULT_N_CONNECTIONS,
    }
}

/// Assemble-time `features` baseline (`0` = IPv4-only). The real
/// user-driven bitmask is computed post-assemble by the caller via
/// [`features_for`] (mirrors how `on_reconnect` / `enable_daita` are
/// wired after assembly), so the assembler stays oblivious to live
/// settings.
const DEFAULT_FEATURES: u32 = 0;

/// Computes the `features` bitmask to advertise in the `Setup` frame
/// from the live user settings.
///
/// Today the only user-driven feature is IPv6 dual-stack: the `IPV6`
/// bit is set iff the user enabled IPv6. Both single-hop and multi-hop
/// now carry v6 - multi-hop negotiates it over the control `/v2`
/// (`IpRequestV2`/`IpAssignV2`). When the exit cannot serve
/// v6 it answers v4-only and the firewall keeps native IPv6 blocked
/// (no leak).
#[must_use]
pub fn features_for(enable_ipv6: bool) -> u32 {
    let mut features = 0;
    if enable_ipv6 {
        features |= talpid_warren_tunnel::features::IPV6;
    }
    features
}

/// Whether to negotiate in-tunnel IPv6 for this tunnel: only when the
/// user enabled IPv6 AND the selected exit attests working IPv6
/// egress.
///
/// Negotiating v6 against an exit that cannot egress it blackholes
/// every client v6 packet - the client routes `::/0` into the tunnel
/// and nothing returns (a v4-only exit has no v6 upstream). When
/// the exit lacks egress we connect v4-only and the firewall keeps
/// native IPv6 blocked (no leak, no blackhole). The egress capability
/// is derived per-node from the signed list (`WarrenRelay::egress_v6`,
/// from the exit's probed per-endpoint egress flags).
#[must_use]
pub fn negotiate_in_tunnel_ipv6(enable_ipv6: bool, exit_attests_ipv6_egress: bool) -> bool {
    enable_ipv6 && exit_attests_ipv6_egress
}

/// Assembles a full [`WarrenTunnelParameters`] for the given
/// `retry_attempt`.
///
/// `multi_hop` is the optional output of
/// [`crate::warren_multi_hop::load_from_settings_dir`]: when `Some` the
/// dispatcher in `talpid-warren-tunnel` spins up a multi-hop session;
/// when `None` no multi-hop session is assembled. The exit
/// selection still runs in both cases so the firewall and routing
/// layers have a consistent `exit_addr` shape, even though the
/// multi-hop dispatcher derives the actual exit identity from
/// [`MultiHopConfig::exit`].
///
/// # Errors
///
/// Returns [`AssembleError::Selector`] if no relay matches the query.
pub fn assemble_for_attempt(
    selector: &DaemonWarrenRelaySelector,
    signing_key: SigningKey,
    query: &WarrenRelayQuery,
    retry_attempt: u32,
    multi_hop: Option<MultiHopConfig>,
    nat_pmp: Option<NatPmpConfig>,
) -> Result<WarrenTunnelParameters, AssembleError> {
    let selection = selector.select_for_attempt(query, retry_attempt)?;
    let alpn_protocols = selection
        .alpns
        .iter()
        .map(|a| a.clone().into_bytes())
        .collect();
    Ok(WarrenTunnelParameters {
        exit_addr: selection.endpoint_addr,
        exit_id: selection.exit_id,
        exit_operator: ExitOperator::Warren,
        country_code: selection.country_code,
        city: selection.city,
        signing_key,
        n_connections: DEFAULT_N_CONNECTIONS,
        setup_clock: Some(crate::warren_api_clock::shared().setup_clock()),
        features: DEFAULT_FEATURES,
        alpn_protocols,
        multi_hop,
        // Set by `produce_warren_tunnel_params` post-assembly.
        node_identities: Default::default(),
        // The reconnect observer is wired by the caller
        // (`ParametersGenerator::produce_warren_tunnel_params`) after
        // assembly so the relay-selection logic stays decoupled from
        // the daemon-side status cache.
        on_reconnect: None,
        on_path_rtt: None,
        // ADR 36: set by `produce_warren_tunnel_params` post-assembly (it owns
        // the generator handle the callback needs); `None` here is overwritten.
        on_exit_draining: None,
        on_egress_verdict: None,
        // ADR 36 (Option A): set by `produce_warren_tunnel_params` for
        // multi-hop (it owns the generator the register callback stores into).
        warren_register_migrate_handle: None,
        // ADR 36 gap-free drain path: set by `produce_warren_tunnel_params`
        // (it owns the generator handle the hook needs).
        warren_drain_migrate: None,
        warren_dial_refused: None,
        // Pre-swap NAT-PMP reservation + post-swap re-map,
        // wired later from the live port-forward config; None keeps the
        // unconditional-swap behaviour.
        warren_pre_swap_check: None,
        warren_on_overlap_swapped: None,
        // NAT-PMP config originates from user settings (UI). The
        // caller threads it as-is; `None` keeps the legacy behaviour
        // (no refresh loop spawned).
        nat_pmp,
        // The NAT-PMP observer is wired by the caller
        // (`ParametersGenerator::produce_warren_tunnel_params`) after
        // assembly so the relay-selection logic stays decoupled from
        // the daemon-side status cache.
        nat_pmp_observer: None,
        // Live-reconfig channel: same logic - wired by the caller
        // after assembly so the assembler stays oblivious to runtime
        // signalling concerns. `None` here keeps the legacy
        // "params at start" behaviour for callers that don't opt
        // into live reconfig (tests, future non-daemon embedders).
        nat_pmp_control_rx: None,
        max_rate_control_rx: None,
        lan_networks: None,
        include_only: false,
        tunnel_resolvers: Vec::new(),
        // DAITA v2 opt-in. assemble() always starts at `false`;
        // the caller (`ParametersGenerator::produce_warren_tunnel_params`)
        // mutates this field post-assemble based on the live
        // `wireguard.daita.enabled` Mullvad setting. Mirrors the
        // post-assemble wiring of `on_reconnect` and the NAT-PMP
        // observer.
        enable_daita: false,
        require_pq: false,
        session_tokens: None,
        port_entitlement_provider: None,
        app_routes_rx: None,
        on_app_routes: None,
        route_admission: None,
        credentials: None,
        // Set by the generator from the daemon's configuration.
        cache_dir: None,
    })
}

/// What a failed selection falls back on, in order.
///
/// Only an empty candidate set is recoverable: a malformed custom exit is the
/// user's own misconfiguration and must keep surfacing. An exit this client
/// proved alive comes first, because it is evidence the roster lacks
/// (2026-08-29). Without one, `widen` (selection outside the location pin,
/// offered by the caller only when that is safe) keeps the host off the
/// blocking error state (2026-12-01). A widening that finds nothing either
/// reports the original selection failure, which is the one that names the
/// user's constraint.
///
/// # Errors
///
/// Returns `error` when it is not an empty candidate set, or when neither
/// fallback yields parameters.
pub fn recover_from_no_candidate<R, W>(
    error: AssembleError,
    last_good: Option<LastGoodExit>,
    redial: R,
    widen: Option<W>,
) -> Result<WarrenTunnelParameters, AssembleError>
where
    R: FnOnce(&LastGoodExit) -> WarrenTunnelParameters,
    W: FnOnce() -> Result<WarrenTunnelParameters, AssembleError>,
{
    if !matches!(error, AssembleError::Selector(SelectorError::NoRelayMatch)) {
        return Err(error);
    }
    if let Some(last_good) = last_good {
        return Ok(redial(&last_good));
    }
    match widen {
        Some(widen) => widen().map_err(|_| error),
        None => Err(error),
    }
}

/// [`assemble_for_attempt`] with the location pin of `query` widened to
/// every location, its address-family constraints kept.
///
/// For when the pinned location has no candidate at all (every exit there
/// drained or withdrawn from the signed roster). Failing would put the kill
/// switch in its blocking state host-wide for as long as the maintenance
/// lasts; the multi-hop directory updater returns the circuit to the pin as
/// soon as an exit there is back.
///
/// # Errors
///
/// Returns [`AssembleError::Selector`] when no exit anywhere matches the
/// remaining constraints.
pub fn assemble_outside_pinned_location(
    selector: &DaemonWarrenRelaySelector,
    signing_key: SigningKey,
    query: &WarrenRelayQuery,
    retry_attempt: u32,
    multi_hop: Option<MultiHopConfig>,
    nat_pmp: Option<NatPmpConfig>,
) -> Result<WarrenTunnelParameters, AssembleError> {
    let anywhere = query
        .clone()
        .with_location(warren_discovery_core::LocationConstraint::Any);
    assemble_for_attempt(
        selector,
        signing_key,
        &anywhere,
        retry_attempt,
        multi_hop,
        nat_pmp,
    )
}

/// Auto-failover variant: when the previous tunnel attempt is
/// known to have used `excluded_pubkey` and failed, pick an
/// alternative relay via
/// [`warren_discovery_core::WarrenRelaySelector::select_failover_alternative`]
/// (same-country preference, global fallback). The rest of the
/// returned [`WarrenTunnelParameters`] is identical to
/// [`assemble_for_attempt`] - the failover only affects relay
/// selection, never the signing key, features, multi-hop config or
/// the other fields.
///
/// `retry_attempt` seeds the internal RNG so successive failures of
/// the same exit explore the alternative pool deterministically (a
/// reconnect storm on a dead pop will land on a different fallback
/// every time without re-trying the broken one).
///
/// **Failover may only ever NARROW the choice.** When the narrowing
/// leaves nothing (the failed exit is the only one matching a pinned
/// country, or the roster refreshed and no longer knows it), this
/// degrades to [`assemble_for_attempt`] and retries the same exit
/// rather than failing. Failing there turned a transient, self-healing
/// exit refusal into `NoMatchingRelay`, which the state machine treats
/// as a terminal blocking error: measured 2026-08-03 on the beta fleet,
/// a just-subscribed wallet left the whole host with no network until
/// the user disconnected by hand.
///
/// # Errors
///
/// Returns [`AssembleError::Selector`] only when the ordinary
/// selection has nothing to offer either (empty roster, or a query no
/// relay satisfies).
pub fn assemble_failover_for_attempt(
    selector: &DaemonWarrenRelaySelector,
    signing_key: SigningKey,
    query: &WarrenRelayQuery,
    retry_attempt: u32,
    excluded_pubkey: WarrenPubkey,
    multi_hop: Option<MultiHopConfig>,
    nat_pmp: Option<NatPmpConfig>,
) -> Result<WarrenTunnelParameters, AssembleError> {
    let alternative = selector
        .relay_by_pubkey(&excluded_pubkey)
        .and_then(|excluded| {
            selector
                .inner()
                .select_failover_alternative_for_attempt(query, excluded, retry_attempt)
                .ok()
        });
    let Some(alternative) = alternative else {
        log::info!(
            "Warren: no failover alternative under the current constraints; \
             retrying the same exit (a refusal that clears on its own must not \
             strand the user in a blocking error state)"
        );
        return assemble_for_attempt(
            selector,
            signing_key,
            query,
            retry_attempt,
            multi_hop,
            nat_pmp,
        );
    };
    let alpn_protocols = alternative
        .dial_alpns()
        .into_iter()
        .map(String::into_bytes)
        .collect();
    Ok(WarrenTunnelParameters {
        exit_addr: alternative.endpoint_addr().clone(),
        exit_id: alternative.exit_id(),
        exit_operator: ExitOperator::Warren,
        country_code: alternative.location().country_code().to_owned(),
        city: alternative.location().city().to_owned(),
        signing_key,
        n_connections: DEFAULT_N_CONNECTIONS,
        setup_clock: Some(crate::warren_api_clock::shared().setup_clock()),
        features: DEFAULT_FEATURES,
        alpn_protocols,
        multi_hop,
        // Set by `produce_warren_tunnel_params` post-assembly.
        node_identities: Default::default(),
        on_reconnect: None,
        on_path_rtt: None,
        // ADR 36: set by `produce_warren_tunnel_params` post-assembly.
        on_exit_draining: None,
        on_egress_verdict: None,
        // ADR 36 (Option A): set by `produce_warren_tunnel_params` for
        // multi-hop (it owns the generator the register callback stores into).
        warren_register_migrate_handle: None,
        // ADR 36 gap-free drain path: set by `produce_warren_tunnel_params`
        // (it owns the generator handle the hook needs).
        warren_drain_migrate: None,
        warren_dial_refused: None,
        // Pre-swap NAT-PMP reservation + post-swap re-map,
        // wired later from the live port-forward config; None keeps the
        // unconditional-swap behaviour.
        warren_pre_swap_check: None,
        warren_on_overlap_swapped: None,
        nat_pmp,
        nat_pmp_observer: None,
        nat_pmp_control_rx: None,
        max_rate_control_rx: None,
        lan_networks: None,
        include_only: false,
        tunnel_resolvers: Vec::new(),
        enable_daita: false,
        require_pq: false,
        session_tokens: None,
        port_entitlement_provider: None,
        app_routes_rx: None,
        on_app_routes: None,
        route_admission: None,
        credentials: None,
        // Set by the generator from the daemon's configuration.
        cache_dir: None,
    })
}

/// Assembles [`WarrenTunnelParameters`] for the advanced "custom exit"
/// override, bypassing the relay selector entirely.
///
/// The owner hands the exit over out of band (a self-hosted `warrenguard
/// serve --multihop` node): its endpoint, an optional cover domain, and its
/// keys in one of two stored formats ([`CustomExitFormat`]), each read
/// through an entry point of its own. We dial it as a **1-hop multi-hop
/// circuit** whose entry relay and exit are the same node (`single_node =
/// true`, `relay_id == exit_id`), because the fleet speaks only the
/// multi-hop wire protocol now. No roster lookup, no location query, no
/// failover pool. The TOFU pin is skipped by the caller because pasting the
/// keys *is* the pin.
///
/// The client transport re-verifies the RELAY descriptor's operational
/// signature at dial time (`multihop::dial_relay` ->
/// `verify_relay_descriptor`), and reads the exit's post-quantum seal key
/// only from under that same signature ([`MultiHopConfig::signed_mlkem768_pubkey`]).
/// A hand-entered node has no operational signer, so we sign both
/// descriptors with an EPHEMERAL key generated here and carry it as
/// [`MultiHopConfig::operational_pubkey`]. This changes no trust: the
/// anchors remain the pasted identity key (relay TLS RPK / relay-auth
/// proof) and the pasted seal keys. An exit with no post-quantum key keeps
/// its exit signature at zero, which no client verifies.
///
/// The seal suite is picked here, by the engine's negotiation function at
/// `floor`, so an exit below the floor is refused before any dial, with a
/// reason naming the owner's remedy.
///
/// The exit is [`ExitOperator::SelfHosted`]: the tunnel shows it no Warren
/// token, route anchor or port entitlement, and admits the main session with
/// the signed request, which `serve` accepts from every peer. That request is
/// signed by a client key generated here, never the wallet's, which would
/// tell whoever runs the exit which Warren account connects.
///
/// `country_code` is empty and `city` carries the user's cosmetic label.
/// The root `exit_addr`/`exit_id` are populated for firewall/routing
/// shape but ignored on the multi-hop path (the dispatcher derives the
/// exit identity from [`MultiHopConfig::exit`]).
///
/// # Errors
///
/// - [`AssembleError::CustomExit`] if the endpoint is not a valid
///   `host:port`, if neither format is filled in, or if a field of the
///   frozen format does not parse.
/// - [`AssembleError::CustomExitString`] if the exit string does not read.
/// - [`AssembleError::CustomExitUnsupportedKeys`] if the exit string names
///   no identity key or no seal key this build dials with.
/// - [`AssembleError::CustomExitBelowSealFloor`] if the exit offers no seal
///   at or above `floor`.
pub fn assemble_custom(
    custom: &WarrenCustomExitSettings,
    nat_pmp: Option<NatPmpConfig>,
    floor: KemSuite,
) -> Result<WarrenTunnelParameters, AssembleError> {
    let endpoint: SocketAddr = custom.endpoint.trim().parse().map_err(|_| {
        AssembleError::CustomExit(
            "the endpoint is not a valid host:port (bracket IPv6, e.g. [2001:db8::1]:443)"
                .to_owned(),
        )
    })?;
    let cover_domain = custom
        .cover_domain
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);

    let mut exit = match custom.format() {
        Some(CustomExitFormat::ExitString) => {
            exit_from_exit_string(&custom.exit_string, endpoint, cover_domain.clone())?
        }
        Some(CustomExitFormat::FrozenSeparateKeys) => {
            exit_from_frozen_separate_keys(custom, endpoint, cover_domain.clone())?
        }
        None => {
            return Err(AssembleError::CustomExit(
                "neither an exit string nor the separate keys are set".to_owned(),
            ));
        }
    };
    let pubkey = WarrenPubkey::from_bytes(exit.exit_ed25519_pubkey);
    let exit_id = exit.exit_id;

    // Ephemeral self-sign of both descriptors (see fn doc). Seed from
    // `rand::random()` rather than `SigningKey::generate` to avoid coupling
    // to a specific rand_core version; the key is trust-free and discarded
    // after signing.
    let ephemeral = SigningKey::from_bytes(&rand::random());
    let relay_signature = ephemeral
        .sign(&relay_descriptor_signing_payload(
            exit_id.as_bytes(),
            &exit.exit_ed25519_pubkey,
        ))
        .to_bytes();
    if let Some(key) = exit.exit_mlkem768_pubkey.as_deref() {
        exit.signature = ephemeral
            .sign(&exit_descriptor_signing_payload_pq(
                exit.exit_id,
                &exit.exit_x25519_multihop_pubkey,
                exit.dns_disabled,
                key,
            ))
            .to_bytes();
    }
    let operational_pubkey = ephemeral.verifying_key();
    negotiate_seal_suite(&operational_pubkey, &exit, floor)
        .map_err(|_| AssembleError::CustomExitBelowSealFloor)?;

    let mut exit_addr = WarrenExitAddr::from_ip_addrs(pubkey, [endpoint]);
    if let Some(domain) = &cover_domain {
        // A hand-entered exit carries no signed roster, so it cannot advertise
        // the per-exit carrier bit the roster path threads. Arm the anti-
        // censorship TLS-over-TCP carrier for any custom exit that sets a cover
        // domain: the carrier needs exactly that cover-domain SNI (X.509), and a
        // user who opts a custom exit into X.509 is reaching for the escape hatch
        // that keeps working on a UDP-hostile network. The carrier stays dormant
        // unless the UDP handshake fails, and a custom exit whose server does not
        // run the terminator merely fails one RTT slower on a blocked network, so
        // arming it is the correct default rather than leaving the escape hatch
        // UDP-only.
        exit_addr = exit_addr
            .with_cover_domain(domain.clone())
            .with_tcp_fallback();
    }

    let multi_hop = MultiHopConfig {
        relay: RelayDescriptorSigned {
            relay_id: *exit_id.as_bytes(),
            relay_ed25519_pubkey: exit.exit_ed25519_pubkey,
            endpoint,
            // A hand-entered node is one address: nothing published a second
            // family for it.
            endpoint_v6: None,
            cover_domain: cover_domain.clone(),
            tcp_fallback: cover_domain.is_some(),
            signature: relay_signature,
        },
        exit,
        operational_pubkey,
        // Empty geo: a hand-entered node is not in the signed directory, so
        // the caller falls back to the single-hop relay-list lookup for the
        // location label. `city` reuses the cosmetic label below.
        exit_country: String::new(),
        exit_city: custom.label.clone(),
        enable_gso: true,
        use_warren_obfuscation: true,
        // Entry relay and exit are the same node: a 1-hop circuit.
        single_node: true,
    };

    Ok(WarrenTunnelParameters {
        exit_addr,
        exit_id,
        exit_operator: ExitOperator::SelfHosted,
        country_code: String::new(),
        city: custom.label.clone(),
        // The client key of this tunnel alone (see fn doc).
        signing_key: SigningKey::from_bytes(&rand::random()),
        n_connections: DEFAULT_N_CONNECTIONS,
        setup_clock: Some(crate::warren_api_clock::shared().setup_clock()),
        features: DEFAULT_FEATURES,
        // Empty -> client offers the `ALPN_H3` default inside the
        // multi-hop client, which is exactly what a plain `warrenguard
        // serve` exit speaks. The roster-driven path threads exit-attested
        // ALPNs here; a hand-entered exit advertises none.
        alpn_protocols: Vec::new(),
        multi_hop: Some(multi_hop),
        // Set by `produce_warren_tunnel_params` post-assembly.
        node_identities: Default::default(),
        on_reconnect: None,
        on_path_rtt: None,
        on_exit_draining: None,
        on_egress_verdict: None,
        warren_register_migrate_handle: None,
        // ADR 36 gap-free drain path: set by `produce_warren_tunnel_params`
        // (it owns the generator handle the hook needs).
        warren_drain_migrate: None,
        warren_dial_refused: None,
        // Pre-swap NAT-PMP reservation + post-swap re-map,
        // wired later from the live port-forward config; None keeps the
        // unconditional-swap behaviour.
        warren_pre_swap_check: None,
        warren_on_overlap_swapped: None,
        nat_pmp,
        nat_pmp_observer: None,
        nat_pmp_control_rx: None,
        max_rate_control_rx: None,
        lan_networks: None,
        include_only: false,
        tunnel_resolvers: Vec::new(),
        enable_daita: false,
        require_pq: false,
        session_tokens: None,
        port_entitlement_provider: None,
        app_routes_rx: None,
        on_app_routes: None,
        route_admission: None,
        credentials: None,
        // Set by the generator from the daemon's configuration.
        cache_dir: None,
    })
}

/// The exit descriptor of a custom exit stored as an exit string, read
/// through the engine's reader, which refuses an unknown registry number
/// and runs every key through the decoder of its suite.
fn exit_from_exit_string(
    text: &str,
    endpoint: SocketAddr,
    cover_domain: Option<String>,
) -> Result<ExitDescriptorSigned, AssembleError> {
    let read = ExitString::read(text).map_err(AssembleError::CustomExitString)?;
    // The dial pins the exit's identity in its TLS handshake, which takes the
    // key of the frozen signature suite; the seal needs the classical key,
    // which a hybrid key carries in it.
    let exit_ed25519_pubkey = read
        .identity_key(SigAlg::FROZEN_FORMATS)
        .and_then(|key| key.try_into().ok())
        .ok_or(AssembleError::CustomExitUnsupportedKeys)?;
    let exit_x25519_multihop_pubkey = read
        .classical_seal_key()
        .ok_or(AssembleError::CustomExitUnsupportedKeys)?;
    Ok(ExitDescriptorSigned {
        exit_id: read.exit_id(),
        exit_ed25519_pubkey,
        exit_x25519_multihop_pubkey,
        endpoint: Some(endpoint),
        cover_domain,
        // Signed by the caller when a post-quantum key rides it.
        signature: [0u8; 64],
        dns_disabled: false,
        exit_mlkem768_pubkey: read.hybrid_encapsulation_key().map(<[u8]>::to_vec),
    })
}

/// The exit descriptor of a custom exit stored in the frozen format of
/// separate fields. The format names no suite, so it reads as the classical
/// exit it always described, and only through this entry point.
fn exit_from_frozen_separate_keys(
    custom: &WarrenCustomExitSettings,
    endpoint: SocketAddr,
    cover_domain: Option<String>,
) -> Result<ExitDescriptorSigned, AssembleError> {
    let pubkey = WarrenPubkey::from_hex(custom.pubkey_hex.trim())
        .map_err(|e| AssembleError::CustomExit(format!("pubkey: {e}")))?;
    let pubkey_bytes = *pubkey.as_bytes();
    // The Ed25519 key is pinned in-band (RPK / relay-auth proof) but never
    // re-signed client-side, so reject a non-curve-point now: a typo must
    // fail at assembly, not deep in the QUIC handshake.
    VerifyingKey::from_bytes(&pubkey_bytes).map_err(|e| {
        AssembleError::CustomExit(format!("pubkey is not a valid Ed25519 point: {e}"))
    })?;

    let exit_id = ExitId::from_hex(custom.exit_id_hex.trim())
        .map_err(|e| AssembleError::CustomExit(format!("exit_id: {e}")))?;

    let x25519_bytes: [u8; 32] = {
        let raw = hex::decode(custom.x25519_multihop_pubkey_hex.trim())
            .map_err(|e| AssembleError::CustomExit(format!("x25519 multihop pubkey: {e}")))?;
        raw.try_into().map_err(|v: Vec<u8>| {
            AssembleError::CustomExit(format!(
                "x25519 multihop pubkey: expected 32 bytes, got {}",
                v.len()
            ))
        })?
    };

    Ok(ExitDescriptorSigned {
        exit_id,
        exit_ed25519_pubkey: pubkey_bytes,
        exit_x25519_multihop_pubkey: x25519_bytes,
        endpoint: Some(endpoint),
        cover_domain,
        // Left unsigned: with no post-quantum key the client never verifies
        // the exit descriptor signature (only the relay one).
        signature: [0u8; 64],
        dns_disabled: false,
        exit_mlkem768_pubkey: None,
    })
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;
    use warren_discovery_core::warren_types::WarrenPubkey;
    use warren_discovery_core::{
        Addr, Ingress, Listener, Location, LocationConstraint, WarrenRelay, WarrenRelayList,
    };

    use super::*;

    fn fixture_signing_key() -> SigningKey {
        // Deterministic seed for the tests.
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn fixture_relay(seed: u8, country: &str) -> WarrenRelay {
        WarrenRelay::from_public(
            WarrenPubkey::from_bytes([seed; 32]),
            warren_discovery_core::warren_types::ExitId::from_bytes([seed; 16]),
            Location::new(country, "_"),
            100,
            true,
            vec![Ingress::new(
                Addr::new("198.51.100.1".parse().unwrap(), None),
                vec![Listener::new(51820, "quic", "h3")],
            )],
            true,
            false,
        )
    }

    #[test]
    fn resolve_n_connections_defaults_when_unset() {
        // No env, no setting -> compiled default. The baseline path
        // every fresh install takes.
        assert_eq!(resolve_n_connections_from(None, None), 8);
    }

    #[test]
    fn resolve_n_connections_uses_persisted_setting() {
        assert_eq!(resolve_n_connections_from(None, Some(4)), 4);
        assert_eq!(resolve_n_connections_from(None, Some(1)), 1);
        assert_eq!(resolve_n_connections_from(None, Some(16)), 16);
    }

    #[test]
    fn resolve_n_connections_rejects_out_of_range_setting() {
        // Out-of-range persisted values (hand-edited settings.json)
        // must fall back to the default, never clamp: clamping would
        // silently bind the user to a value they never chose.
        assert_eq!(resolve_n_connections_from(None, Some(0)), 8);
        assert_eq!(resolve_n_connections_from(None, Some(17)), 8);
        assert_eq!(resolve_n_connections_from(None, Some(255)), 8);
    }

    #[test]
    fn resolve_n_connections_env_overrides_setting() {
        assert_eq!(resolve_n_connections_from(Some("2"), Some(8)), 2);
        assert_eq!(resolve_n_connections_from(Some(" 12 "), None), 12);
    }

    #[test]
    fn resolve_n_connections_invalid_env_falls_back_to_setting() {
        // A broken env value must not take the default over a valid
        // persisted setting: the user's choice outranks a typo.
        assert_eq!(resolve_n_connections_from(Some("abc"), Some(4)), 4);
        assert_eq!(resolve_n_connections_from(Some("0"), Some(4)), 4);
        assert_eq!(resolve_n_connections_from(Some("64"), Some(4)), 4);
        assert_eq!(resolve_n_connections_from(Some(""), None), 8);
    }

    #[test]
    fn in_tunnel_ipv6_negotiated_only_when_exit_attests_egress() {
        // Blackhole guard: a v4-only exit
        // that gets the IPV6 feature allocates an in-tunnel v6 the
        // client routes ::/0 into, but the exit cannot egress it, so
        // every v6 packet is dropped with no error. The client must
        // negotiate v6 ONLY when the selected exit attests egress.
        assert!(
            negotiate_in_tunnel_ipv6(true, true),
            "user wants v6 + exit egresses v6 => negotiate"
        );
        assert!(
            !negotiate_in_tunnel_ipv6(true, false),
            "user wants v6 but exit cannot egress => v4-only (no blackhole)"
        );
        assert!(
            !negotiate_in_tunnel_ipv6(false, true),
            "user disabled v6 => never negotiate, even if the exit could"
        );
    }

    #[test]
    fn features_sets_ipv6_bit_when_enabled() {
        // enable_ipv6 ON => advertise IPV6 so the exit allocates a tunnel
        // v6 and the client goes dual-stack. Now true for both single-hop
        // and multi-hop (the latter negotiates v6 over the control /v2).
        assert_eq!(
            features_for(true),
            talpid_warren_tunnel::features::IPV6,
            "IPv6 enabled must advertise the IPV6 feature"
        );
    }

    #[test]
    fn features_omits_ipv6_when_disabled() {
        // enable_ipv6 OFF => baseline 0 => exit allocates no v6 => the
        // firewall blocks native IPv6 (no leak, no v6 connectivity).
        assert_eq!(
            features_for(false),
            0,
            "IPv6 disabled must advertise no feature"
        );
    }

    #[test]
    fn assemble_combines_selection_signing_key_and_constants() {
        // The function must produce a `WarrenTunnelParameters` whose
        // `exit_addr` comes from the selector, whose `signing_key` is
        // passed through verbatim, and where the two constants
        // `n_connections == 8` + `features == 0` are set.
        let list = WarrenRelayList::new(vec![fixture_relay(1, "se")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let key = fixture_signing_key();
        let expected_pubkey = key.verifying_key().to_bytes();

        let params = assemble_for_attempt(&selector, key, &WarrenRelayQuery::any(), 0, None, None)
            .expect("must assemble valid params");

        let expected_id = WarrenPubkey::from_bytes([1u8; 32]);
        assert_eq!(params.exit_addr.id, expected_id);
        assert!(
            params
                .exit_addr
                .ip_addrs()
                .any(|s| s.to_string() == "198.51.100.1:51820"),
            "exit_addr must contain the source IP"
        );
        assert_eq!(
            params.signing_key.verifying_key().to_bytes(),
            expected_pubkey,
            "signing_key must be passed through verbatim"
        );
        assert_eq!(params.n_connections, 8);
        assert_eq!(params.features, 0);
        assert!(
            params.multi_hop.is_none(),
            "assemble with multi_hop=None must yield single-hop params"
        );
        assert!(
            params.on_reconnect.is_none(),
            "assemble must leave on_reconnect at None so the caller \
             (ParametersGenerator::produce_warren_tunnel_params) is the \
             single place that wires the WarrenStatusCache observer"
        );
        assert!(
            params.nat_pmp.is_none(),
            "assemble with nat_pmp=None must yield params with no NAT-PMP \
             refresh loop wired (legacy behaviour preserved)"
        );
    }

    #[test]
    fn assemble_propagates_selector_error_when_no_match() {
        // If the query matches no relay, the upstream selector error
        // must propagate via `AssembleError::Selector` (no remap that
        // would mask the cause).
        let list = WarrenRelayList::new(vec![fixture_relay(1, "se")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let query = WarrenRelayQuery::any().with_location(LocationConstraint::Country("zz".into()));

        let err = assemble_for_attempt(&selector, fixture_signing_key(), &query, 0, None, None)
            .expect_err("must fail");
        assert!(matches!(
            err,
            AssembleError::Selector(SelectorError::NoRelayMatch)
        ));
    }

    fn drained_relay(seed: u8, country: &str) -> WarrenRelay {
        WarrenRelay::from_public(
            WarrenPubkey::from_bytes([seed; 32]),
            warren_discovery_core::warren_types::ExitId::from_bytes([seed; 16]),
            Location::new(country, "_"),
            100,
            false,
            vec![Ingress::new(
                Addr::new("198.51.100.1".parse().unwrap(), None),
                vec![Listener::new(51820, "quic", "h3")],
            )],
            true,
            false,
        )
    }

    #[test]
    fn a_pin_whose_every_exit_is_drained_selects_outside_it() {
        // 2026-12-01: the only NL exit was drained by a rollout while the
        // user pinned NL, and the failed selection walled the whole host.
        let list = WarrenRelayList::new(vec![drained_relay(1, "nl"), fixture_relay(2, "de")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let query = WarrenRelayQuery::any().with_location(LocationConstraint::Country("nl".into()));

        let params = assemble_outside_pinned_location(
            &selector,
            fixture_signing_key(),
            &query,
            0,
            None,
            None,
        )
        .expect("a drained pin must not fail closed while another exit is live");

        assert_eq!(params.exit_id, fixture_relay(2, "de").exit_id());
    }

    #[test]
    fn widening_the_pin_keeps_the_address_family_constraints() {
        // Only the location is widened: an exit without IPv6 egress would
        // blackhole the in-tunnel IPv6 the user asked for.
        let list = WarrenRelayList::new(vec![drained_relay(1, "nl"), fixture_relay(2, "de")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let query = WarrenRelayQuery::any()
            .with_location(LocationConstraint::Country("nl".into()))
            .with_require_ipv6_egress(true);

        let err = assemble_outside_pinned_location(
            &selector,
            fixture_signing_key(),
            &query,
            0,
            None,
            None,
        )
        .expect_err("no live exit attests IPv6 egress");

        assert!(matches!(
            err,
            AssembleError::Selector(SelectorError::NoRelayMatch)
        ));
    }

    fn params_on(seed: u8, country: &str) -> WarrenTunnelParameters {
        let selector = DaemonWarrenRelaySelector::new(WarrenRelayList::new(vec![fixture_relay(
            seed, country,
        )]));
        assemble_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            0,
            None,
            None,
        )
        .expect("fixture")
    }

    fn last_good_on(seed: u8, country: &str) -> LastGoodExit {
        let params = params_on(seed, country);
        LastGoodExit {
            exit_addr: params.exit_addr,
            exit_id: params.exit_id,
            country_code: params.country_code,
            city: params.city,
            alpn_protocols: params.alpn_protocols,
            proven_at_unix: 0,
        }
    }

    fn no_candidate() -> AssembleError {
        AssembleError::Selector(SelectorError::NoRelayMatch)
    }

    #[test]
    fn a_proven_exit_is_redialed_before_the_pin_widens() {
        let recovered = recover_from_no_candidate(
            no_candidate(),
            Some(last_good_on(1, "nl")),
            |lg| params_on(lg.exit_id.as_bytes()[0], &lg.country_code),
            Some(|| -> Result<WarrenTunnelParameters, AssembleError> {
                panic!("widening must wait for the proven exit")
            }),
        )
        .expect("the proven exit is redialed");

        assert_eq!(recovered.exit_id, fixture_relay(1, "nl").exit_id());
    }

    #[test]
    fn without_a_proven_exit_the_pin_widens() {
        let recovered = recover_from_no_candidate(
            no_candidate(),
            None,
            |_| unreachable!("no proven exit"),
            Some(|| Ok(params_on(2, "de"))),
        )
        .expect("the widened selection connects");

        assert_eq!(recovered.exit_id, fixture_relay(2, "de").exit_id());
    }

    #[test]
    fn a_failed_widening_surfaces_the_original_selection_error() {
        let err = recover_from_no_candidate(
            no_candidate(),
            None,
            |_| unreachable!("no proven exit"),
            Some(|| Err(AssembleError::CustomExit("unrelated".into()))),
        )
        .expect_err("nothing anywhere");

        assert!(matches!(
            err,
            AssembleError::Selector(SelectorError::NoRelayMatch)
        ));
    }

    #[test]
    fn no_widening_offered_keeps_the_selection_error() {
        let err = recover_from_no_candidate(
            no_candidate(),
            None,
            |_| unreachable!("no proven exit"),
            None::<fn() -> Result<WarrenTunnelParameters, AssembleError>>,
        )
        .expect_err("nothing to fall back on");

        assert!(matches!(
            err,
            AssembleError::Selector(SelectorError::NoRelayMatch)
        ));
    }

    #[test]
    fn a_malformed_custom_exit_is_never_papered_over() {
        let err = recover_from_no_candidate(
            AssembleError::CustomExit("bad pubkey".into()),
            Some(last_good_on(1, "nl")),
            |_| unreachable!("a custom exit error is the user's to fix"),
            Some(|| -> Result<WarrenTunnelParameters, AssembleError> {
                unreachable!("a custom exit error is the user's to fix")
            }),
        )
        .expect_err("surfaced");

        assert!(matches!(err, AssembleError::CustomExit(_)));
    }

    #[test]
    fn failover_retries_the_same_exit_when_it_is_the_only_candidate() {
        // Measured 2026-08-03 against the beta fleet: an exit refuses a
        // just-subscribed wallet with `not-allowlisted` (transient, it
        // clears at the exit's next allowlist poll). The retry excludes
        // that exit, and with a pinned country holding a single exit the
        // candidate set empties, so the connect died on NoMatchingRelay
        // and the daemon parked in its blocking error state with no
        // retry: the whole host stayed dark until the user disconnected
        // by hand. Failover may only ever NARROW the choice; when
        // narrowing leaves nothing, retrying the same exit is the only
        // outcome that cannot strand the user.
        let list = WarrenRelayList::new(vec![fixture_relay(1, "de"), fixture_relay(2, "fr")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let query = WarrenRelayQuery::any().with_location(LocationConstraint::Country("de".into()));

        let params = assemble_failover_for_attempt(
            &selector,
            fixture_signing_key(),
            &query,
            1,
            WarrenPubkey::from_bytes([1u8; 32]),
            None,
            None,
        )
        .expect("a sole candidate must be retried, never turned into a blocking error");

        assert_eq!(
            params.exit_id,
            fixture_relay(1, "de").exit_id(),
            "the only exit matching the pinned country must be re-selected",
        );
    }

    #[test]
    fn failover_retries_the_same_exit_when_the_roster_forgot_it() {
        // Same lockout by another route: the roster refreshed between
        // the failed attempt and the retry, so the remembered pubkey no
        // longer resolves. Failing here would block the connect on a
        // bookkeeping detail the user cannot see or act on.
        let list = WarrenRelayList::new(vec![fixture_relay(3, "se")]);
        let selector = DaemonWarrenRelaySelector::new(list);

        let params = assemble_failover_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            1,
            WarrenPubkey::from_bytes([9u8; 32]),
            None,
            None,
        )
        .expect("an unknown excluded pubkey must degrade to ordinary selection");

        assert_eq!(
            params.exit_id,
            fixture_relay(3, "se").exit_id(),
            "the live roster entry must be selected",
        );
    }

    #[test]
    fn failover_still_prefers_an_alternative_when_one_exists() {
        // The narrowing itself must survive the fix: with two exits in
        // the pinned country, the failed one is still avoided.
        let list = WarrenRelayList::new(vec![fixture_relay(1, "de"), fixture_relay(2, "de")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let query = WarrenRelayQuery::any().with_location(LocationConstraint::Country("de".into()));

        let params = assemble_failover_for_attempt(
            &selector,
            fixture_signing_key(),
            &query,
            1,
            WarrenPubkey::from_bytes([1u8; 32]),
            None,
            None,
        )
        .expect("must assemble a failover");

        assert_eq!(
            params.exit_id,
            fixture_relay(2, "de").exit_id(),
            "an available alternative must still be preferred over the failed exit",
        );
    }

    #[test]
    fn failover_propagates_the_error_when_the_roster_is_empty() {
        // The degradation must not mask a genuinely unusable roster:
        // with nothing to select, the selector error still surfaces.
        let selector = DaemonWarrenRelaySelector::new(WarrenRelayList::new(Vec::new()));

        let err = assemble_failover_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            1,
            WarrenPubkey::from_bytes([1u8; 32]),
            None,
            None,
        )
        .expect_err("an empty roster has nothing to retry");

        assert!(matches!(
            err,
            AssembleError::Selector(SelectorError::NoRelayMatch)
        ));
    }

    #[test]
    fn assemble_is_idempotent_for_same_attempt() {
        // Same retry_attempt + same selector + same signing_key ->
        // same assembled parameters. Critical for state-machine
        // idempotence (post-crash resume).
        let list = WarrenRelayList::new(vec![
            fixture_relay(1, "se"),
            fixture_relay(2, "fr"),
            fixture_relay(3, "de"),
        ]);
        let selector = DaemonWarrenRelaySelector::new(list);

        let params_a = assemble_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            42,
            None,
            None,
        )
        .unwrap();
        let params_b = assemble_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            42,
            None,
            None,
        )
        .unwrap();

        assert_eq!(params_a.exit_addr.id, params_b.exit_addr.id);
        assert_eq!(
            params_a.signing_key.verifying_key().to_bytes(),
            params_b.signing_key.verifying_key().to_bytes()
        );
    }

    #[test]
    fn assemble_with_multi_hop_some_wires_into_params() {
        // When the daemon passes a `Some(MultiHopConfig)`, it must be
        // forwarded verbatim onto `params.multi_hop`. The dispatcher
        // downstream (talpid-warren-tunnel::start) reads that field to
        // decide single-hop vs multi-hop. A regression that dropped
        // the field would silently downgrade every multi-hop user to
        // single-hop without any error surfacing.
        use talpid_warren_tunnel::{
            ExitId, MultiHopConfig, MultiHopExitDescriptor, MultiHopRelayDescriptor,
        };

        let list = WarrenRelayList::new(vec![fixture_relay(1, "se")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let mh = MultiHopConfig {
            relay: MultiHopRelayDescriptor {
                relay_id: [0xa1; 16],
                relay_ed25519_pubkey: [0xa2; 32],
                endpoint: "198.51.100.10:443".parse().unwrap(),
                endpoint_v6: None,
                signature: [0xa3; 64],
                cover_domain: None,
                tcp_fallback: false,
            },
            exit: MultiHopExitDescriptor {
                exit_id: ExitId::from_bytes([0xb1; 16]),
                exit_ed25519_pubkey: [0xb2; 32],
                exit_x25519_multihop_pubkey: [0xb3; 32],
                exit_mlkem768_pubkey: None,
                endpoint: Some("198.51.100.20:443".parse().unwrap()),
                signature: [0xb4; 64],
                dns_disabled: false,
                cover_domain: None,
            },
            operational_pubkey: SigningKey::from_bytes(&[0xc1; 32]).verifying_key(),
            exit_country: "fr".to_owned(),
            exit_city: "Paris".to_owned(),
            enable_gso: false,
            use_warren_obfuscation: true,
            single_node: false,
        };

        let params = assemble_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            0,
            Some(mh.clone()),
            None,
        )
        .expect("must assemble multi-hop params");

        let wired = params
            .multi_hop
            .expect("multi_hop must be forwarded onto params");
        assert_eq!(
            wired.relay.endpoint, mh.relay.endpoint,
            "relay endpoint must round-trip"
        );
        assert_eq!(
            wired.exit.endpoint, mh.exit.endpoint,
            "exit endpoint must round-trip"
        );
        assert_eq!(
            wired.operational_pubkey.to_bytes(),
            mh.operational_pubkey.to_bytes(),
            "operational pubkey must round-trip"
        );
        assert_eq!(wired.enable_gso, mh.enable_gso);
        assert_eq!(wired.use_warren_obfuscation, mh.use_warren_obfuscation);
    }

    #[test]
    fn assemble_with_nat_pmp_some_wires_into_params() {
        // When the daemon passes a `Some(NatPmpConfig)`, it must be
        // forwarded verbatim onto `params.nat_pmp`. The daemon-side
        // `NatPmpManager` reads that field to decide whether to spawn
        // a refresh loop once the tunnel is up. A regression dropping
        // the field would silently disable port-forwarding for every
        // user without any error surfacing (= product differentiator
        // missed).
        use talpid_warren_tunnel::{NatPmpConfig, NatPmpProto};

        let list = WarrenRelayList::new(vec![fixture_relay(1, "se")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let cfg = NatPmpConfig {
            enabled: true,
            lifetime_secs: 3600,
            rules: Vec::new(),
            protocol: NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port: 22,
            sticky_suggestion: false,
            remap_epoch: 0,
        };

        let params = assemble_for_attempt(
            &selector,
            fixture_signing_key(),
            &WarrenRelayQuery::any(),
            0,
            None,
            Some(cfg.clone()),
        )
        .expect("must assemble nat-pmp params");

        let wired = params
            .nat_pmp
            .expect("nat_pmp must be forwarded onto params");
        assert_eq!(wired, cfg, "NatPmpConfig must round-trip verbatim");
    }

    #[test]
    fn nat_pmp_config_default_disabled_matches_off_invariant() {
        // `NatPmpConfig::default_disabled()` must produce a config that
        // the daemon treats equivalently to `None`. The daemon checks
        // `enabled == false` to short-circuit, so the field must be
        // false; the other fields' values don't matter but are stable
        // for diffing purposes.
        use talpid_warren_tunnel::{NatPmpConfig, NatPmpProto};

        let cfg = NatPmpConfig::default_disabled();
        assert!(!cfg.enabled, "default_disabled() must yield enabled=false");
        assert_eq!(cfg.lifetime_secs, NatPmpConfig::DEFAULT_LIFETIME_SECS);
        assert_eq!(cfg.protocol, NatPmpProto::Udp);
        assert_eq!(cfg.suggested_external_port, 0);
        assert_eq!(cfg.internal_port, 0);
    }

    #[test]
    fn nat_pmp_config_default_enabled_uses_one_hour_lifetime() {
        // The UI's first-time toggle creates `default_enabled()`. The
        // lifetime must default to the longest interval the exit-side
        // allocator grants (1h = 3600s) so renewals happen at most
        // every 30 min - keeping the no-log control plane quiet.
        use talpid_warren_tunnel::NatPmpConfig;

        let cfg = NatPmpConfig::default_enabled();
        assert!(cfg.enabled);
        assert_eq!(cfg.lifetime_secs, 3600);
    }

    /// A genuine Ed25519 verifying key in hex. `assemble_custom` validates
    /// the pubkey as a curve point, so fixtures cannot use arbitrary bytes.
    fn fixture_pubkey_hex() -> String {
        hex::encode(
            SigningKey::from_bytes(&[9u8; 32])
                .verifying_key()
                .to_bytes(),
        )
    }

    fn fixture_custom(endpoint: &str, pubkey_hex: &str) -> WarrenCustomExitSettings {
        WarrenCustomExitSettings {
            enabled: true,
            endpoint: endpoint.to_owned(),
            pubkey_hex: pubkey_hex.to_owned(),
            x25519_multihop_pubkey_hex: "cc".repeat(32),
            exit_id_hex: "dd".repeat(16),
            cover_domain: None,
            label: String::new(),
            exit_string: String::new(),
        }
    }

    /// The floor a tunnel dials under with the quantum-resistant setting off.
    fn classical_floor() -> KemSuite {
        talpid_warren_tunnel::app_routes::seal_floor(false)
    }

    /// The floor a tunnel dials under with the quantum-resistant setting as
    /// a fresh install has it.
    fn default_floor() -> KemSuite {
        talpid_warren_tunnel::app_routes::seal_floor(
            mullvad_types::wireguard::QuantumResistantState::default().enabled(),
        )
    }

    fn exit_string_vector() -> serde_json::Value {
        let path = format!(
            "{}/../vectors/custom_exit_string_v1.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{path}: {e} (git submodule update --init vectors)"));
        serde_json::from_str(&text).expect("the vector is JSON")
    }

    /// The exit string of the vector's accepted case `name`.
    fn accepted_exit_string(name: &str) -> String {
        exit_string_vector()["valid"]
            .as_array()
            .expect("valid cases")
            .iter()
            .find(|case| case["name"] == name)
            .and_then(|case| case["exit_string"].as_str())
            .unwrap_or_else(|| panic!("no accepted case {name}"))
            .to_owned()
    }

    fn pasted_custom(endpoint: &str, exit_string: &str) -> WarrenCustomExitSettings {
        WarrenCustomExitSettings {
            enabled: true,
            endpoint: endpoint.to_owned(),
            exit_string: exit_string.to_owned(),
            ..WarrenCustomExitSettings::default()
        }
    }

    /// A custom exit is somebody's own server: it is shown no Warren
    /// credential, and the request that admits the session is signed by a
    /// key of that tunnel alone, so the exit cannot tell which account
    /// connects nor link two tunnels of one.
    #[test]
    fn a_custom_exit_is_self_hosted_and_dialled_under_a_key_of_its_tunnel_alone() {
        let custom = pasted_custom(
            "198.51.100.7:443",
            &accepted_exit_string("hybrid_then_classical"),
        );

        let first = assemble_custom(&custom, None, default_floor()).expect("assembles");
        let second = assemble_custom(&custom, None, default_floor()).expect("assembles");

        assert_eq!(first.exit_operator, ExitOperator::SelfHosted);
        assert_ne!(
            first.signing_key.verifying_key(),
            second.signing_key.verifying_key()
        );
    }

    #[test]
    fn an_exit_the_roster_names_is_run_by_warren() {
        assert_eq!(params_on(1, "se").exit_operator, ExitOperator::Warren);
    }

    #[test]
    fn an_exit_string_yields_a_custom_exit_sealed_post_quantum() {
        let pasted = accepted_exit_string("hybrid_then_classical");
        let custom = pasted_custom("198.51.100.7:443", &pasted);
        let floor = default_floor();

        let params = assemble_custom(&custom, None, floor).expect("assembles");

        let read = warrenguard_multihop::exit_string::ExitString::read(&pasted).expect("reads");
        let mh = params
            .multi_hop
            .as_ref()
            .expect("a 1-hop multi-hop circuit");
        assert_eq!(mh.exit.exit_id, read.exit_id());
        assert_eq!(mh.relay.relay_id, *read.exit_id().as_bytes());
        assert_eq!(
            Some(&mh.exit.exit_ed25519_pubkey[..]),
            read.identity_key(warrenguard_multihop::SigAlg::FROZEN_FORMATS)
        );
        assert_eq!(
            mh.relay.relay_ed25519_pubkey, mh.exit.exit_ed25519_pubkey,
            "one node: the relay is the exit"
        );
        assert_eq!(
            Some(mh.exit.exit_x25519_multihop_pubkey),
            read.classical_seal_key()
        );
        assert_eq!(
            mh.signed_mlkem768_pubkey().as_deref(),
            read.hybrid_encapsulation_key(),
            "the post-quantum key is signed, so the dial seals to it"
        );
        assert!(matches!(
            warrenguard_multihop::negotiate_seal_suite(&mh.operational_pubkey, &mh.exit, floor),
            Ok(suite) if suite == KemSuite::FROZEN_HYBRID
        ));
        warrenguard_multihop::verify_relay_descriptor(&mh.operational_pubkey, &mh.relay)
            .expect("the dial re-verifies the relay descriptor");
    }

    #[test]
    fn the_four_legacy_fields_still_assemble_a_classical_custom_exit() {
        let custom = fixture_custom("198.51.100.7:443", &fixture_pubkey_hex());
        let floor = classical_floor();

        let params = assemble_custom(&custom, None, floor).expect("assembles");

        let mh = params
            .multi_hop
            .as_ref()
            .expect("a 1-hop multi-hop circuit");
        assert_eq!(mh.exit.exit_x25519_multihop_pubkey, [0xcc; 32]);
        assert_eq!(*mh.exit.exit_id.as_bytes(), [0xdd; 16]);
        assert!(mh.signed_mlkem768_pubkey().is_none());
        assert!(matches!(
            warrenguard_multihop::negotiate_seal_suite(&mh.operational_pubkey, &mh.exit, floor),
            Ok(suite) if suite == KemSuite::FROZEN_CLASSICAL
        ));
    }

    #[test]
    fn a_classical_custom_exit_is_refused_under_the_default_setting_with_a_reason_naming_the_remedy()
     {
        let legacy = fixture_custom("198.51.100.7:443", &fixture_pubkey_hex());
        let classical_string =
            pasted_custom("198.51.100.7:443", &accepted_exit_string("classical_only"));

        for custom in [legacy, classical_string] {
            let err = assemble_custom(&custom, None, default_floor())
                .expect_err("a classical exit under the post-quantum floor");

            assert!(
                matches!(err, AssembleError::CustomExitBelowSealFloor),
                "got {err:?}"
            );
            let reason = err.to_string();
            assert!(
                reason.contains("update its server") && reason.contains("exit string"),
                "the reason names the remedy: {reason}"
            );
        }
    }

    /// Every string the engine's reader refuses is refused here with the
    /// reason the shared vector names, an unknown registry number included.
    #[test]
    fn every_exit_string_the_engine_refuses_is_refused_with_its_named_reason() {
        let vector = exit_string_vector();
        let refused = vector["invalid"].as_array().expect("refused cases");
        assert!(!refused.is_empty());
        for case in refused {
            let custom = pasted_custom(
                "198.51.100.7:443",
                case["exit_string"].as_str().expect("exit_string"),
            );

            let err = assemble_custom(&custom, None, classical_floor()).expect_err("refused");

            match err {
                AssembleError::CustomExitString(reason) => assert_eq!(
                    reason.reason(),
                    case["reason"].as_str().expect("reason"),
                    "case {}",
                    case["name"]
                ),
                other => panic!("case {}: got {other:?}", case["name"]),
            }
        }
    }

    /// The format is the field that holds the keys: a stored exit string
    /// that does not read is never read again as the separate fields.
    #[test]
    fn an_exit_string_that_does_not_read_never_falls_back_to_the_separate_keys() {
        let custom = WarrenCustomExitSettings {
            exit_string: "wgexit1:00".to_owned(),
            ..fixture_custom("198.51.100.7:443", &fixture_pubkey_hex())
        };

        let err =
            assemble_custom(&custom, None, classical_floor()).expect_err("the string decides");

        assert!(
            matches!(err, AssembleError::CustomExitString(_)),
            "got {err:?}"
        );
    }

    /// The custom exit path against a real `warrenguard serve --multihop`,
    /// with no TUN and nothing on the host's routes or firewall: the pasted
    /// exit string goes through `assemble_custom` under the default
    /// setting's floor, and the tunnel's supervisor dials the circuit it
    /// returns, with that floor, until the exit answers the session setup.
    /// Under the post-quantum floor the dial seals to the signed ML-KEM key
    /// and refuses a classical reply, so an established session is a
    /// session sealed post-quantum.
    ///
    /// The session is admitted the way the tunnel admits it: the daemon
    /// attaches the wallet's tokens to every tunnel, and the tunnel's own
    /// choice of tokens and admission for the exit's operator decides what
    /// the exit is shown. A logged-in wallet stands here as a source that
    /// always has a token, which a `serve` refuses.
    ///
    /// ```text
    /// WARREN_CUSTOM_EXIT_STRING="$(the line serve printed)" \
    /// WARREN_CUSTOM_EXIT_ENDPOINT=<ip>:<port> \
    ///   cargo test -p mullvad-daemon --lib a_pasted_exit_string_reaches_a_real_serve -- --ignored --nocapture
    /// ```
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "dials a warrenguard serve; needs WARREN_CUSTOM_EXIT_STRING and WARREN_CUSTOM_EXIT_ENDPOINT"]
    async fn a_pasted_exit_string_reaches_a_real_serve_sealed_post_quantum() {
        use std::sync::Arc;
        use talpid_warren_tunnel::{
            SESSION_TOKEN_LEN, SessionTokenSource, make_session_token_provider,
        };
        use warrenguard_transport::supervisor::{MultiHopSupervisor, SupervisorConfig};

        let (Ok(pasted), Ok(endpoint)) = (
            std::env::var("WARREN_CUSTOM_EXIT_STRING"),
            std::env::var("WARREN_CUSTOM_EXIT_ENDPOINT"),
        ) else {
            eprintln!("WARREN_CUSTOM_EXIT_STRING or WARREN_CUSTOM_EXIT_ENDPOINT unset: skipped");
            return;
        };
        let floor = default_floor();
        let mut params = assemble_custom(&pasted_custom(&endpoint, &pasted), None, floor)
            .expect("the pasted exit string assembles under the default floor");
        let wallet_tokens: SessionTokenSource =
            Arc::new(|| make_session_token_provider(Arc::new(|| vec![[7; SESSION_TOKEN_LEN]])));
        params.session_tokens = Some(wallet_tokens);
        let circuit = params.multi_hop.clone().expect("a 1-hop multi-hop circuit");
        let suite = warrenguard_multihop::negotiate_seal_suite(
            &circuit.operational_pubkey,
            &circuit.exit,
            floor,
        )
        .expect("a suite at the floor");
        eprintln!("floor {floor:?}, negotiated seal suite {suite:?}");
        assert!(circuit.signed_mlkem768_pubkey().is_some());

        let (supervisor, mut sessions) = MultiHopSupervisor::new(SupervisorConfig {
            relay: Arc::new(circuit.relay.clone()),
            exit_id: circuit.exit.exit_id,
            exit_x25519_multihop_pubkey: circuit.exit.exit_x25519_multihop_pubkey,
            exit_mlkem768_pubkey: circuit.signed_mlkem768_pubkey(),
            operational_pubkey: circuit.operational_pubkey,
            client_signing: SigningKey::from_bytes(&params.signing_key.to_bytes()),
            bind_addr: talpid_warren_tunnel::app_routes::multi_hop_bind_addr(
                circuit.relay.endpoint,
            ),
            enable_gso: false,
            use_warren_obfuscation: circuit.use_warren_obfuscation,
            socket_bypass: None,
            enable_daita: false,
            idle_cover: false,
            backoff: warrenguard_backoff::Backoff::CLIENT_REDIAL,
            on_reconnect: None,
            ip_assign_channel: None,
            wants_ipv6: false,
            n_connections: 1,
            pre_swap_check: None,
            on_overlap_swapped: None,
            on_dial_refused: None,
            on_path_rtt: None,
            session_token_provider: talpid_warren_tunnel::main_session_tokens(&params),
            setup_clock: None,
            min_suite: floor,
            min_tls_kx: warrenguard_transport::KxFloor::Classical,
            signed_floors: None,
        });
        let supervisor = supervisor.with_session_admission(
            talpid_warren_tunnel::main_session_admission(params.exit_operator),
        );
        let dial = tokio::spawn(supervisor.run());

        let established = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if sessions.borrow_and_update().is_some() {
                    return true;
                }
                if sessions.changed().await.is_err() {
                    return false;
                }
            }
        })
        .await;
        // A closed channel means the supervisor ended: its outcome is the
        // reason the session never came up.
        let outcome = match established {
            Ok(false) => format!("{:?}", dial.await),
            _ => {
                dial.abort();
                String::from("no session within 30 s")
            }
        };

        assert_eq!(
            established,
            Ok(true),
            "the exit answered the session setup sealed at {suite:?}: {outcome}"
        );
        eprintln!("session established with the custom exit, sealed at {suite:?}");
    }

    #[test]
    fn assemble_custom_dials_the_user_supplied_exit_as_one_hop_multihop() {
        // A valid custom exit must produce a 1-hop multi-hop circuit
        // (single_node, relay_id == exit_id) pointed at exactly the entered
        // endpoint + keys, with no ALPN override (so the client speaks the
        // ALPN_H3 default a plain `warrenguard serve` exit understands).
        let pubkey_hex = fixture_pubkey_hex();
        let custom = fixture_custom("198.51.100.7:443", &pubkey_hex);
        let params = assemble_custom(&custom, None, classical_floor()).expect("valid");

        assert_eq!(
            params.exit_addr.id,
            WarrenPubkey::from_hex(&pubkey_hex).unwrap()
        );
        assert_eq!(
            params.exit_addr.ip_addrs().collect::<Vec<_>>(),
            vec!["198.51.100.7:443".parse().unwrap()]
        );
        assert!(
            params.alpn_protocols.is_empty(),
            "no exit-attested ALPN override"
        );
        assert!(
            params.exit_addr.cover_domain.is_none(),
            "RPK mode when no cover domain"
        );
        assert!(
            !params.exit_addr.tcp_fallback,
            "an RPK custom exit (no cover domain) cannot run the carrier, so it stays UDP-only"
        );

        let mh = params
            .multi_hop
            .as_ref()
            .expect("custom exit is a 1-hop multi-hop circuit");
        assert!(
            mh.single_node,
            "custom exit collapses entry relay and exit onto one node"
        );
        // relay_id == exit_id: the node routes the datagram to its own local
        // termination.
        assert_eq!(mh.relay.relay_id, [0xdd; 16]);
        assert_eq!(*mh.exit.exit_id.as_bytes(), [0xdd; 16]);
        let entered_pubkey = WarrenPubkey::from_hex(&pubkey_hex).unwrap();
        assert_eq!(mh.relay.relay_ed25519_pubkey, *entered_pubkey.as_bytes());
        assert_eq!(mh.exit.exit_ed25519_pubkey, *entered_pubkey.as_bytes());
        assert_eq!(mh.exit.exit_x25519_multihop_pubkey, [0xcc; 32]);
        assert_eq!(mh.relay.endpoint, "198.51.100.7:443".parse().unwrap());
        assert_eq!(mh.exit.endpoint, "198.51.100.7:443".parse().ok());

        // THE key design decision: the ephemeral self-sign must satisfy the
        // exact re-verification the client transport runs at dial time
        // (`dial_relay` -> `verify_relay_descriptor`).
        warrenguard_multihop::verify_relay_descriptor(&mh.operational_pubkey, &mh.relay)
            .expect("ephemeral self-sign must pass the client relay-descriptor re-verification");
        // The exit descriptor is deliberately left unsigned (never verified
        // client-side).
        assert_eq!(mh.exit.signature, [0u8; 64]);
    }

    #[test]
    fn assemble_custom_applies_cover_domain_for_x509_mode() {
        // A non-empty cover domain selects v6 X.509 mode: it must land on
        // the exit_addr so `resolve_cover_domain` downstream dials it as
        // SNI instead of pinning the raw pubkey.
        let custom = WarrenCustomExitSettings {
            cover_domain: Some("cdn.example.com".to_owned()),
            ..fixture_custom("198.51.100.7:443", &fixture_pubkey_hex())
        };
        let params = assemble_custom(&custom, None, classical_floor()).expect("valid");
        assert_eq!(
            params.exit_addr.cover_domain.as_deref(),
            Some("cdn.example.com")
        );
        // The cover domain also rides both multi-hop descriptors so the
        // client dials the SNI on the relay and the C2 leg targets it too.
        let mh = params.multi_hop.expect("1-hop multi-hop circuit");
        assert_eq!(mh.relay.cover_domain.as_deref(), Some("cdn.example.com"));
        assert_eq!(mh.exit.cover_domain.as_deref(), Some("cdn.example.com"));
    }

    #[test]
    fn assemble_custom_arms_the_carrier_for_a_cover_domain_exit() {
        // A hand-entered exit has no roster carrier bit, so setting a cover
        // domain is the only signal a user can give that this exit is an
        // anti-censorship escape hatch. assemble_custom must arm the carrier
        // for it, otherwise the escape hatch is UDP-only and useless on the
        // exact UDP-hostile network it exists to serve.
        let custom = WarrenCustomExitSettings {
            cover_domain: Some("cdn.example.com".to_owned()),
            ..fixture_custom("198.51.100.7:443", &fixture_pubkey_hex())
        };
        let params = assemble_custom(&custom, None, classical_floor()).expect("valid");
        assert!(
            params.exit_addr.tcp_fallback,
            "a cover-domain custom exit must arm the TLS-over-TCP carrier"
        );
        assert!(
            params
                .multi_hop
                .expect("1-hop multi-hop circuit")
                .relay
                .tcp_fallback,
            "the relay descriptor must also advertise the carrier so a UDP-blocked \
             client retries the same node over TCP"
        );
    }

    #[test]
    fn assemble_custom_rejects_unparseable_endpoint() {
        // A bad endpoint must error loudly, never silently fall back to
        // the roster (which would connect the user somewhere they did not
        // choose).
        let custom = fixture_custom("not-a-socket-addr", &"ab".repeat(32));
        let err = assemble_custom(&custom, None, classical_floor()).unwrap_err();
        assert!(matches!(err, AssembleError::CustomExit(_)), "got {err:?}");
    }

    #[test]
    fn assemble_custom_rejects_malformed_pubkey() {
        // Wrong-length / non-hex pubkey is a hard error.
        let custom = fixture_custom("198.51.100.7:443", "deadbeef");
        let err = assemble_custom(&custom, None, classical_floor()).unwrap_err();
        assert!(matches!(err, AssembleError::CustomExit(_)), "got {err:?}");
    }

    #[test]
    fn assemble_custom_rejects_malformed_x25519_multihop_pubkey() {
        // The X25519 HPKE key must be exactly 64 hex chars (32 bytes): a
        // short/garbage value is a hard error, not a silent single-hop
        // fallback (the multi-hop payload cannot be sealed without it).
        let custom = WarrenCustomExitSettings {
            x25519_multihop_pubkey_hex: "beef".to_owned(),
            ..fixture_custom("198.51.100.7:443", &fixture_pubkey_hex())
        };
        let err = assemble_custom(&custom, None, classical_floor()).unwrap_err();
        assert!(matches!(err, AssembleError::CustomExit(_)), "got {err:?}");
    }

    #[test]
    fn assemble_custom_rejects_malformed_exit_id() {
        // The exit id must be exactly 32 hex chars (16 bytes): a wrong-length
        // value is a hard error.
        let custom = WarrenCustomExitSettings {
            exit_id_hex: "abcd".to_owned(),
            ..fixture_custom("198.51.100.7:443", &fixture_pubkey_hex())
        };
        let err = assemble_custom(&custom, None, classical_floor()).unwrap_err();
        assert!(matches!(err, AssembleError::CustomExit(_)), "got {err:?}");
    }

    // ---- last-known-good fallback (2026-08-29: a stalled API expired the
    // whole fleet's heartbeats while every exit was serving traffic, and the
    // client threw away its own proof of life in favour of the empty roster).

    const E: ExitId = ExitId::from_bytes([0x5a; 16]);
    const OTHER: [u8; 16] = [0x11; 16];

    #[test]
    fn a_fresh_liveness_proof_is_usable_when_nothing_was_drained() {
        assert!(
            last_good_is_usable(1_000, &E, 1_034, &[]),
            "34 s after the tunnel carried traffic (the real 08-29 gap) the \
             proof must still count"
        );
    }

    #[test]
    fn the_proof_expires_so_a_decommissioned_exit_is_not_redialed_forever() {
        assert!(
            last_good_is_usable(1_000, &E, 1_000 + LAST_GOOD_MAX_AGE_SECS, &[]),
            "exactly at the bound is still usable"
        );
        assert!(
            !last_good_is_usable(1_000, &E, 1_000 + LAST_GOOD_MAX_AGE_SECS + 1, &[]),
            "one second past the bound we know nothing the roster does not"
        );
    }

    /// Policy outranks ground truth. "I can still reach it" is not a reason to
    /// keep using a node the operator is draining, so a drained exit is refused
    /// even with a proof measured this very second.
    #[test]
    fn a_drained_exit_is_refused_even_with_a_proof_taken_now() {
        assert!(
            !last_good_is_usable(1_000, &E, 1_000, &[*E.as_bytes()]),
            "the drain avoid-set must veto the fallback"
        );
        assert!(
            last_good_is_usable(1_000, &E, 1_000, &[OTHER]),
            "a drain on a DIFFERENT exit must not veto this one"
        );
    }

    /// A clock that jumps backwards must not read as a proof from the future
    /// that never expires. `saturating_sub` makes the age 0, which is fresh,
    /// and that is the safe direction: the bound still applies once the clock
    /// catches up, and the drain veto is unaffected.
    #[test]
    fn a_backwards_clock_does_not_produce_a_negative_age() {
        assert!(last_good_is_usable(2_000, &E, 1_000, &[]));
    }
}

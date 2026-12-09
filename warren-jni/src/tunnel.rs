// Warren Quinn tunnel session bootstrap.
//
// Spawned from `Java_..._connectTunnel`. Owns the async lifecycle:
//
//   1. Derives the wallet `SigningKey` from the supplied mnemonic.
//   2. Verifies the signed multi-hop directory prefetched by Kotlin and
//      selects the circuit (a distinct entry relay for a 2-hop circuit, or
//      the exit collapsed onto itself for a 1-hop circuit).
//   3. Brings up the `MultiHopClient` (HPKE setup + IP negotiation over the
//      control stream) and pumps between the Android TUN fd and the circuit.
//      The production fleet speaks only the multi-hop wire.
//
// All work happens on the shared [`crate::android_jni::RUNTIME`] tokio
// runtime so the JNI entry point can return synchronously while the
// session lives on. Status transitions surface through [`SessionStatus`]
// behind an atomic so [`Java_..._getTunnelStatus`] can poll them without
// further locking.

#![cfg(all(target_os = "android", feature = "tunnel"))]

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::Instant;

/// Tunnel-inner addresses the Android `VpnService` interface is configured
/// with. Mirror `WarrenTunDefaults.IPV4_ADDRESS` / `IPV6_ADDRESS` in
/// `app/.../service/WarrenTunInterfacePlan.kt`; the multi-hop data plane NATs
/// these to the exit-assigned addresses (see [`run_multi_hop_session`]).
pub(crate) const LOCAL_TUN_IPV4: Ipv4Addr = Ipv4Addr::new(10, 64, 0, 1);
pub(crate) const LOCAL_TUN_IPV6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1);

use ed25519_dalek::SigningKey;
use rand_v9::SeedableRng;
use serde::Deserialize;
use tokio::sync::oneshot;
use warrenguard_daita::{DaitaPool, DaitaState};
use warrenguard_transport::AndroidTun;
use warrenguard_transport::supervisor::SessionTokenProvider;
use warrenguard_wire::WarrenPubkey;

/// JSON config parsed from the Kotlin side. Field names mirror
/// `android/app/src/main/kotlin/com/warrenbrowse/vpn/app/service/WarrenTunnelConfig.kt`.
/// Fields the Android layer enforces on its own (allow_lan, mtu, etc.) are
/// accepted but unread here; there is no `deny_unknown_fields`.
#[derive(Debug, Deserialize)]
pub struct WarrenTunnelConfig {
    pub exit_pubkey_hex: String,
    /// Kept for wire parity with the Kotlin payload; the multi-hop datapath
    /// resolves the exit endpoint from the signed directory, so it is unread
    /// outside the parse tests.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "exit endpoint resolved from the signed multi-hop directory"
        )
    )]
    pub exit_endpoint: String,
    #[expect(dead_code, reason = "config field reserved for later wiring")]
    pub wallet_pubkey_hex: Option<String>,
    /// Multi-hop entry relay hint. When present, `run_session` routes through
    /// `MultiHopClient` (see `run_multi_hop_session`); the value carries an
    /// optional `relay_pubkey_hex` to prefer a specific entry relay.
    pub entry_hop: Option<serde_json::Value>,
    /// Raw signed multi-hop directory, fetched by Kotlin BEFORE the TUN is
    /// established (so the request egresses the physical network). When present
    /// `run_multi_hop_session` verifies + uses it instead of fetching the
    /// directory itself, which would be blackholed by the half-open tunnel.
    #[serde(default)]
    pub multihop_directory_raw: Option<String>,
    /// Preferred entry-relay country (ISO 3166-1 alpha-2, case-insensitive).
    /// `None`/empty selects automatically. Matched against `NodeEntry.country`
    /// in `run_multi_hop_session`; an explicit `entry_hop.relay_pubkey_hex`
    /// pubkey hint takes precedence over the country.
    #[serde(default)]
    pub entry_country: Option<String>,
    /// Multi-hop topology selector, mirroring the iOS FFI `multihop_two_hop`.
    /// `Some(true)` (and `None`, the older-payload default) selects a 2-hop
    /// circuit: a DISTINCT entry relay in front of the exit. `Some(false)`
    /// selects the single-hop 1-hop circuit: the exit node is dialed as its
    /// own entry relay on the unified `:443` dispatcher, so the setup frame's
    /// exit_id names that node and it terminates locally (no second hop),
    /// mirroring iOS `select_one_hop` / the daemon `select_one_hop_circuit`.
    /// The 1-hop circuit still rides the multi-hop wire (the production fleet
    /// speaks only that), so `entry_hop` + `multihop_directory_raw` remain
    /// required. Never inferred: a 2-hop request is never silently collapsed
    /// to 1-hop (that would be a privacy downgrade).
    #[serde(default)]
    pub multihop_two_hop: Option<bool>,
    /// The relay list the dial was chosen from (the `listRelays` rows Kotlin
    /// holds, with their stale marks and read time): the entry is judged
    /// against it as the exit was (`crate::exit_pin::withdrawn_nodes`).
    /// `None` from an older payload withdraws no entry.
    #[serde(default)]
    pub relay_list: Option<String>,
    /// Client-side DAITA toggle: when present the multi-hop setup requests
    /// DAITA and the pump builds a `DaitaState` from the curated pool (see
    /// `build_multihop_daita_state`). The exit accepts and emits the `0xFF`
    /// dummy frames on the multi-hop path, so the shaping is a real defense.
    /// Absent means no DAITA request.
    pub daita: Option<serde_json::Value>,
    /// Client opt-in for the NAT-PMP refresh loop. When `Some(true)`
    /// the session spawns a `warrenguard_natpmp_client::spawn_refresh_loop_from_addr`
    /// after the handshake completes, binding the UDP socket to the
    /// assigned tunnel inner IPv4 so the request egresses through the
    /// tunnel (and not the underlying mobile-data / Wi-Fi interface).
    /// Assigned external port surfacing to Kotlin is a follow-up; for
    /// now we log it at INFO.
    pub nat_pmp_enabled: Option<bool>,
    /// NAT-PMP mapping protocol: "udp" (default) or "tcp".
    #[serde(default)]
    pub nat_pmp_protocol: Option<String>,
    /// Requested external port; `0`/absent means the gateway picks one.
    #[serde(default)]
    pub nat_pmp_external_port: Option<u16>,
    /// Requested mapping lifetime in seconds (gateway may cap it).
    #[serde(default)]
    pub nat_pmp_lifetime_secs: Option<u32>,
    /// Whether IPv6 is carried through the tunnel. Enforced Android-side at
    /// the `VpnService.Builder` layer (route + address selection); accepted
    /// here so the schema stays in sync and future client-side IPv6
    /// filtering can read it. `#[serde(default)]` keeps older payloads valid.
    #[serde(default)]
    pub enable_ipv6: Option<bool>,
    /// The TUN MTU Kotlin configured (`VpnService.Builder.setMtu`). Read only
    /// by the "Reduced MTU" sampler, which compares the live path's usable
    /// inner payload against it; absent on older payloads, where the Kotlin
    /// default applies.
    #[serde(default)]
    pub mtu: Option<u16>,
    /// App-level kill switch. Enforced Android-side (the adapter keeps a
    /// blackhole interface up when the tunnel drops). Accepted here for
    /// schema parity.
    #[serde(default)]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "lockdown enforced Android-side via blackhole interface"
        )
    )]
    pub lockdown_mode: Option<bool>,
    /// DNS options. On Android the content-blocking DNS (`10.66.255.X`) is composed and
    /// applied client-side via `VpnService.Builder.addDnsServer`, and the
    /// per-category blocking is done by the exit's kresd resolver. This field is
    /// therefore unused here; it is accepted only for schema parity with desktop.
    #[serde(default)]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "DNS applied Android-side via VpnService; exit blocking done by kresd"
        )
    )]
    pub dns: Option<serde_json::Value>,
    /// Client-side bandwidth ceiling in bits per second, enforced on
    /// both directions independently at the tunnel packet device.
    /// Absent/zero = uncapped. Applied at tunnel start (a change takes
    /// effect on the next connect, like the MTU).
    #[serde(default)]
    pub max_rate_bps: Option<u64>,
    /// Whether Kotlin has another exit to fail over to when this one
    /// announces a maintenance drain. Without one, the session stays on the
    /// draining exit until the exit closes it: ending it would only redial
    /// the exit that refuses it. Absent on older payloads, which leave.
    #[serde(default)]
    pub drain_failover: Option<bool>,
    /// "Country per app" (`docs/app-routing.md` section 2): the exits in
    /// force when the tunnel starts, after the precedence rules Kotlin
    /// applies. Replaced live by `setAppRoutes`, so a change never reconnects
    /// the main session. Absent on older payloads: no app has a country.
    #[serde(default)]
    pub app_exits: Option<Vec<crate::app_routes_plan::AppExitSpec>>,
}

pub use crate::redial::SessionStatus;

/// Drive a single Warren Quinn tunnel from start to teardown.
///
/// Runs on the caller's tokio runtime (the JNI-shared `RUNTIME`). The
/// `status` cell is updated as the session progresses, waking the Kotlin
/// waiter on every edge; the `cancel_rx` oneshot is selected against the
/// pump so a `WarrenJni.disconnectTunnel()` call from Kotlin terminates the
/// task promptly. `status` is held as a `'static` reference because the JNI
/// side parks the cell in a `static`; this keeps `run_session`
/// `'static`-bounded for `runtime.spawn(...)` without an extra `Arc`
/// allocation.
///
/// The function accepts the wallet seed rather than a raw mnemonic string:
/// seed derivation happens at the JNI boundary (synchronously, before this
/// task is spawned) and the mnemonic is zeroized there - it never crosses
/// into the async lifetime. The seed, zeroized on drop, gives the wallet
/// signing key and the identities the token and entitlement mints log in
/// with under authentication `/v2` (the account keys it derives); it is
/// dropped once they are built.
pub async fn run_session(
    tun: AndroidTun,
    wallet_seed: zeroize::Zeroizing<warren_standing::api_auth::WalletSeed>,
    session_blinding: warren_api::BlindingKey,
    entitlement_blinding: warren_api::BlindingKey,
    config: WarrenTunnelConfig,
    status: &'static crate::status_watch::StatusCell,
    cancel_rx: oneshot::Receiver<()>,
) {
    status.store(SessionStatus::Connecting as i32);
    // Re-arm the egress verdict: it deliberately outlives the session it ended
    // (see `android_jni::reset_egress_dead`), so a fresh connect is what clears
    // it, not the teardown it caused.
    crate::android_jni::reset_egress_dead();
    let signing_key = warren_identity::derive_node_key(&wallet_seed);

    // The account moved to another recovery phrase: no client of this wallet
    // logs in again, so neither mint is built and nothing is dialed. A
    // record that names another wallet is erased: the user signed in with
    // another phrase.
    let closed = warren_standing::api_auth::closed_accounts();
    closed.signed_in(&signing_key.verifying_key().to_bytes());
    if closed.is_closed(&signing_key.verifying_key().to_bytes()) {
        log::warn!("Warren account moved to another recovery phrase; not dialing");
        status.store(SessionStatus::AccountClosed as i32);
        return;
    }

    // v7 anonymous admission: background-minted Privacy
    // Pass tokens are presented at setup so the exit admits the session
    // without learning the wallet. The main session is tokens-only
    // (`MAIN_SESSION_ADMISSION`): an empty stack (nothing minted yet, epoch
    // drained, no issuance) ends the attempt, and the next one takes the
    // tokens the refresh brings.
    //
    // Every session of the tunnel (the main one and each route session of
    // "Country per app") opens a provider of its own, holding the serial it
    // leads with, so two sessions of this device never lead with the same one.
    let tokens = crate::token_provider::tokens_for(&wallet_seed, session_blinding);
    let session_tokens = (tokens.source)();

    // Port entitlements ride the same wallet and the same coarse refresh:
    // without one, the exit falls back to its per-client
    // quota and a subscriber's forwarded ports multiply by the number of
    // sessions it holds. Built even when port forwarding is off, so issuance
    // timing never mirrors the moment the user turns it on.
    let port_entitlements = std::sync::Arc::new(crate::port_entitlements::provider_for(
        &wallet_seed,
        entitlement_blinding,
    ));
    drop(wallet_seed);

    // A wallet known to be banned is refused before it dials (warren-core doc
    // 105 §5.3): the issuers' refusal or the standing poll said so, and an
    // exit would only say it again. Checked after the two mints above so their
    // first refresh, which is how a ban is learned, has already started.
    clear_ban_verdict();
    let wallet_pubkey = signing_key.verifying_key().to_bytes();
    if let Some(ban) = crate::standing::store().ban_in_force(&wallet_pubkey, unix_now_secs()) {
        log::warn!("Warren account is banned; not dialing");
        block_for_ban(status, ban);
        return;
    }

    // The production fleet speaks only the multi-hop wire, so a valid config
    // always carries an entry hop: the Kotlin builder sets it even when the
    // multi-hop toggle is off (a 1-hop circuit with the exit collapsed onto
    // itself). A missing entry_hop is a malformed config, never a valid
    // request, so fail closed instead of guessing.
    if config.entry_hop.is_none() {
        log::error!("multi-hop entry hop missing from config; failing closed");
        status.store(SessionStatus::Disconnected as i32);
        return;
    }
    run_multi_hop_session(
        tun,
        signing_key,
        session_tokens,
        tokens,
        port_entitlements,
        config,
        status,
        cancel_rx,
    )
    .await;
    crate::android_jni::set_post_quantum_seal(false);
    crate::android_app_routes::reset_status();
}

/// What ended one connect attempt of [`run_multi_hop_session`].
enum AttemptEnd {
    /// Kotlin disconnected.
    Cancelled,
    /// A ban on the wallet became known while the session ran.
    Banned(warren_standing::Ban),
    /// Another device of the account revoked this one while the session ran;
    /// the status already reads [`SessionStatus::DeviceRevoked`].
    Revoked,
    /// The session itself ended.
    Session(crate::supervised_session::SessionEnd),
}

/// The ban the last session was blocked for, which `getBanVerdict` hands to
/// Kotlin with the [`SessionStatus::Banned`] edge.
static BAN_VERDICT: parking_lot::Mutex<Option<warren_standing::Ban>> =
    parking_lot::Mutex::new(None);

fn clear_ban_verdict() {
    BAN_VERDICT.lock().take();
}

/// Ends the session for `ban`: Kotlin reads the verdict, shows the
/// suspension and stops retrying, since no exit admits a banned wallet.
fn block_for_ban(status: &'static crate::status_watch::StatusCell, ban: warren_standing::Ban) {
    *BAN_VERDICT.lock() = Some(ban);
    status.store(SessionStatus::Banned as i32);
}

/// `getBanVerdict`'s answer, see [`warren_standing::ban_verdict_json`].
pub(crate) fn ban_verdict_json() -> String {
    warren_standing::ban_verdict_json(BAN_VERDICT.lock().as_ref())
}

/// Drive a multi-hop tunnel (entry relay -> exit) from start to teardown.
///
/// Mirrors the desktop reference (`talpid-warren-tunnel::start_multi_hop`) and
/// iOS: a [`MultiHopSupervisor`] owns the session across disconnects and the
/// two `supervised_pump` halves pump the Android TUN against whatever it
/// publishes. Selection uses the signed multi-hop directory
/// (`GET /v2/multihop/directory`, frozen `/v1` on an older backend), the
/// only source of the signed relay
/// descriptor, the exit X25519 HPKE key, and the operational trust anchor
/// (none of which the `/v1/exits` list carries).
///
/// [`MultiHopSupervisor`]: warrenguard_transport::supervisor::MultiHopSupervisor
#[expect(
    clippy::too_many_arguments,
    reason = "one session's whole context, passed once"
)]
async fn run_multi_hop_session(
    tun: AndroidTun,
    signing: SigningKey,
    session_tokens: SessionTokenProvider,
    tokens: crate::token_provider::SessionTokens,
    port_entitlements: std::sync::Arc<crate::port_entitlements::RuleCredential>,
    config: WarrenTunnelConfig,
    status: &'static crate::status_watch::StatusCell,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    use std::sync::Arc;

    use warrenguard_multihop::RejectionReason;
    use warrenguard_transport::IpAssignChannel;
    use warrenguard_transport::supervised_pump::ExitDrainingChannel;
    use warrenguard_transport::supervisor::{MultiHopSupervisor, SupervisorConfig};

    use crate::supervised_session::{AbortOnDrop, SessionEnd, SupervisedInputs};

    let wallet_pubkey = signing.verifying_key().to_bytes();
    let want_exit = match WarrenPubkey::from_hex(&config.exit_pubkey_hex) {
        Ok(p) => p,
        Err(e) => {
            log::error!("multi-hop: invalid exit pubkey: {e}");
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
    };
    // Optional preferred entry relay (ed25519), from the Kotlin entry_hop hint.
    let want_entry = config
        .entry_hop
        .as_ref()
        .and_then(|v| v.get("relay_pubkey_hex"))
        .and_then(|v| v.as_str())
        .and_then(|s| WarrenPubkey::from_hex(s).ok());

    // Verify + use the signed multi-hop directory. It MUST be supplied by the
    // caller (Kotlin fetches it pre-TUN via WarrenJni.fetchMultihopDirectory):
    // fetching here, after the TUN is up, would route the request into the
    // half-open tunnel and blackhole it. Fail closed if it is missing.
    let raw = match config.multihop_directory_raw.as_deref() {
        Some(raw) if !raw.is_empty() => raw.to_owned(),
        _ => {
            log::error!(
                "multi-hop: no directory supplied in config (Kotlin must prefetch it pre-TUN); \
                 failing closed"
            );
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
    };
    // A node the directory names with a composite identity proves it on
    // every dial of this tunnel, main session and routes alike.
    let (dir, node_identities) = match crate::product::verify_multihop_directory_naming_nodes(&raw)
    {
        Ok((d, identities)) => {
            // Its signed floor raises the floors every dial of this session
            // reads (`signed_floors` below).
            let _ = warren_app_routes::client_floor::adopt_directory_floor(&d);
            (Arc::new(d), identities)
        }
        Err(e) => {
            log::error!("multi-hop: directory verify failed: {e}");
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
    };

    // Choose the circuit. Single-hop collapses the entry onto the exit node
    // (1-hop, entry == exit); two-hop picks a DISTINCT entry with precedence
    // (pubkey hint > entry country > first distinct) and fails closed. The
    // topology is EXPLICIT (`config.multihop_two_hop`); a 2-hop request is
    // never silently downgraded to 1-hop. `None`/older payloads default to
    // 2-hop, preserving the shipping Android behavior. Selection logic + its
    // fail-closed contract live in the host-tested `crate::circuit_select`.
    //
    // Among the candidates only an entry this network routes is dialed: a
    // v4-only node listed first in the directory was the entry for every
    // exit, and an IPv6-only network failed every connect on it (forum
    // topic 210). The probe carries the dial socket's own protect escape.
    let bind_addr: SocketAddr = "0.0.0.0:0".parse().expect("static bind addr");
    let two_hop = config.multihop_two_hop.unwrap_or(true);
    // The entries the signed list withdraws, judged as the exit was: never
    // dialled, and a pinned entry country they all belong to yields.
    let withdrawn = Arc::new(crate::exit_pin::withdrawn_nodes(
        &dir.nodes
            .iter()
            .map(|node| node.exit.exit_ed25519_pubkey)
            .collect::<Vec<_>>(),
        config.relay_list.as_deref(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
    ));
    let (entry_idx, exit_idx) = match crate::circuit_retarget::select_dial_circuit(
        &dir,
        &withdrawn,
        want_exit.as_bytes(),
        two_hop,
        want_entry.as_ref().map(WarrenPubkey::as_bytes),
        config.entry_country.as_deref(),
        bind_addr,
    ) {
        Ok(pair) => pair,
        // No-logs: state the failure category, never the exit/entry identity.
        Err(crate::circuit_select::CircuitSelectError::ExitNotInDirectory) => {
            log::error!("multi-hop: chosen exit not in directory; failing closed");
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
        Err(crate::circuit_select::CircuitSelectError::NoDistinctEntry) => {
            log::error!("multi-hop: no distinct entry relay available; failing closed");
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
        Err(crate::circuit_select::CircuitSelectError::NoReachableEntry) => {
            log::warn!(
                "multi-hop: no entry relay reachable on this network's address families; \
                 failing closed"
            );
            crate::dial_facts::record_dial_error(crate::dial_facts::DialErrorClass::NoRoute);
            status.store(SessionStatus::NoReachableEntry as i32);
            return;
        }
    };
    // A two-hop entry outside the pinned entry country because the list
    // withdrew every node there is a pin left, named to the user as the
    // desktop does.
    crate::pin_fallback::note_entry(crate::circuit_select::entry_left_pin(
        &crate::circuit_retarget::node_views(&dir, &withdrawn),
        entry_idx,
        exit_idx,
        config.entry_country.as_deref().filter(|_| two_hop),
    ));
    // For a 1-hop circuit entry_idx == exit_idx, so the entry's relay is the
    // exit node's own relay descriptor: we dial that node's `:443` dispatcher
    // and forward to its own exit_id, which the dispatcher terminates locally.
    let exit_node = &dir.nodes[exit_idx];
    // Entry refusals (ADR 36): kept across the attempts below, so a retry
    // after a token rejection dials the entry a refusal moved to.
    let retarget = Arc::new(parking_lot::Mutex::new(
        crate::circuit_retarget::EntryRetarget::new(
            entry_idx,
            exit_idx,
            config.entry_country.as_deref(),
        ),
    ));

    // No-logs: never record the entry-relay address or the exit identity pubkey -
    // that pair would deanonymize the chosen circuit (and this tag is captured
    // into user-submitted problem reports). Only non-identifying mode booleans
    // (topology + DAITA request), never an address or a pubkey.
    log::info!(
        "multi-hop connect (two_hop={two_hop}, daita_requested={})",
        config.daita.is_some()
    );
    // The supervisor's seal floor is `KemSuite::DEFAULT_FLOOR`, so an exit publishing
    // no signed key is refused.
    #[cfg(feature = "pq-hpke")]
    let exit_mlkem768_pubkey =
        warren_app_routes::signed_exit_seal_key(&dir.operational_pubkey, &exit_node.exit);
    #[cfg(not(feature = "pq-hpke"))]
    let exit_mlkem768_pubkey: Option<Vec<u8>> = None;
    crate::android_jni::set_post_quantum_seal(crate::seal::seals_post_quantum(
        exit_mlkem768_pubkey.as_deref(),
    ));

    // v7 anonymous admission (default). The supervisor calls
    // the provider once per session establishment and is handed the whole
    // current batch, which it walks past any serial the exit refuses. `presented`
    // records whether a stack actually rode the last setup, which is what lets a
    // rejection be attributed to the TOKEN instead of the subscription.
    let presented = Arc::new(AtomicBool::new(false));
    let counting_tokens: SessionTokenProvider = {
        let presented = Arc::clone(&presented);
        Arc::new(move || {
            let stack = session_tokens();
            presented.store(!stack.is_empty(), Ordering::Relaxed);
            stack
        })
    };

    // DAITA over multi-hop: build a local DaitaState from the curated pool
    // (the exit accepts + emits 0xFF dummy frames on the multi-hop path) and
    // run the DAITA-aware pumps. A disabled state keeps them padding-free.
    // Shared across redials so the machines keep their state through a blip.
    let daita: warrenguard_transport::supervised_pump::DaitaShared =
        Arc::new(parking_lot::Mutex::new(build_multihop_daita_state(&config)));
    // Client-side bandwidth ceiling (config `max_rate_bps`): wrap the
    // remapped TUN so both pump directions pass the token-bucket gate.
    // Zero/absent = uncapped (no wrapper, no per-packet cost).
    let max_rate_bps = config.max_rate_bps.filter(|bps| *bps > 0);
    if let Some(bps) = max_rate_bps {
        log::info!("multi-hop: client-side bandwidth cap active ({bps} bps per direction)");
    }

    // "Country per app": the exits this connect was asked for, followed live
    // from here on (`setAppRoutes`).
    if let Some(app_exits) = config.app_exits.clone() {
        crate::app_routes_session::set_app_exits(crate::app_routes_plan::valid_app_exits(
            app_exits,
        ));
    }
    let main_exit = *exit_node.exit.exit_id.as_bytes();

    // The first tunnel of a process holds its main session until the
    // wallet's first refresh round, so the session is admitted on a token and
    // anchors at once (`FIRST_REFRESH_WAIT`, the desktop tunnel does the
    // same); a later tunnel, or a process that restored this epoch's tokens,
    // does not wait. The mint leaves on a protected socket while the TUN is
    // up.
    tokio::select! {
        biased;
        _ = &mut cancel_rx => {
            log::info!("multi-hop tunnel cancelled by Kotlin");
            status.store(SessionStatus::Disconnected as i32);
            return;
        }
        () = warren_app_routes::main_anchor::first_refresh(
            tokens.credentials.clone(),
            warren_app_routes::main_anchor::FIRST_REFRESH_WAIT,
        ) => {}
    }

    // At most two attempts: the second drops the anonymous tokens after a
    // rejection that was a verdict on the token, not on the account.
    let mut token_provider = Some(counting_tokens);
    loop {
        let ip_assign_channel = IpAssignChannel::new();
        let (leaving_tx, leaving) = tokio::sync::watch::channel(false);
        let exit_draining_channel = ExitDrainingChannel::new();
        let migrate_slot = Arc::new(std::sync::OnceLock::new());
        let entry_node = &dir.nodes[retarget.lock().entry()];
        // Raised by the signed floor of each verified directory, read on
        // every dial of the session.
        let floors = warren_app_routes::client_floor::session_floors(
            warrenguard_transport::KemSuite::DEFAULT_FLOOR,
        );
        let supervisor_config = SupervisorConfig {
            relay: Arc::new(entry_node.relay.clone()),
            exit_id: exit_node.exit.exit_id,
            exit_x25519_multihop_pubkey: exit_node.exit.exit_x25519_multihop_pubkey,
            exit_mlkem768_pubkey: exit_mlkem768_pubkey.clone(),
            operational_pubkey: dir.operational_pubkey,
            client_signing: signing.clone(),
            bind_addr,
            // Android has no UDP GSO on its TUN path; the dial keeps it off.
            enable_gso: false,
            use_warren_obfuscation: true,
            // Android keeps the tunnel's own carrier socket out of the VPN
            // through VpnService.protect at the platform layer, so the engine's
            // fwmark/bound-interface bypass (privileges an app does not have) is
            // unused. The protector is process-wide and is applied inside the
            // dial itself, so it covers every redial the supervisor makes.
            socket_bypass: None,
            enable_daita: config.daita.is_some(),
            // Keep the fixed keep-alive beacon: this is byte-identical to the
            // pre-supervisor dial, which used the same obfuscation preset.
            idle_cover: false,
            // Same low ceiling as the desktop daemon and iOS: the default
            // 15 s HANDSHAKE cap overshoots a mobile network-change recovery,
            // parking a redial well past the moment the link returns.
            backoff: warrenguard_backoff::Backoff::CLIENT_REDIAL,
            on_reconnect: Some(crate::android_jni::auto_recovery_observer()),
            ip_assign_channel: Some(ip_assign_channel.clone()),
            wants_ipv6: config.enable_ipv6.unwrap_or(false),
            // One connection: the mobile radio path does not benefit from
            // bonding, and each bonded dial costs a handshake.
            n_connections: 1,
            pre_swap_check: None,
            on_overlap_swapped: None,
            on_dial_refused: Some(crate::circuit_retarget::refusal_hook(
                Arc::clone(&dir),
                Arc::clone(&withdrawn),
                Arc::clone(&retarget),
                Arc::clone(&migrate_slot),
                exit_idx,
                exit_mlkem768_pubkey.clone(),
                bind_addr,
            )),
            on_path_rtt: None,
            session_token_provider: token_provider.clone(),
            setup_clock: Some(warren_standing::server_clock::setup_clock()),
            min_suite: floors.min_suite,
            min_tls_kx: floors.min_tls_kx,
            signed_floors: floors.signed_floors,
        };

        let (supervisor, sessions) = MultiHopSupervisor::new(supervisor_config);
        let supervisor = supervisor
            .with_session_admission(warren_app_routes::main_anchor::MAIN_SESSION_ADMISSION)
            .with_node_identities(node_identities.clone());
        // The main session anchors whenever apps can be attributed, a
        // country set or not, so a country chosen while connected gets its
        // route by anchor without a reconnect (the
        // desktop tunnel does the same). Before the token directory offered a
        // key (a first run) the anchor waits for it. The anchor never leaves
        // the engine.
        let route_anchor = crate::android_app_routes::lookup_available()
            .then(|| warren_app_routes::main_anchor::anchor_for(tokens.route_admission.as_ref()));
        let supervisor = match &route_anchor {
            Some(anchor) => supervisor.with_route_anchor(anchor.clone()),
            None => supervisor,
        };
        let _ = migrate_slot.set(supervisor.migrate_handle());
        // Hands the anchor the key a later refresh brings, and sets a main
        // session the wallet had to sign in up again on a token once there
        // are tokens, make before break, so it anchors without a reconnect.
        // A migrate handle holds no receiver of the supervisor's session
        // watch, so the follower never keeps the supervisor alive past
        // teardown.
        let _credentials_follower = match (&route_anchor, token_provider.is_some()) {
            (Some(anchor), true) => {
                let resetup = supervisor.migrate_handle();
                Some(AbortOnDrop::spawn(
                    warren_app_routes::main_anchor::follow_credentials(
                        tokens.credentials.clone(),
                        supervisor.token_admission_rx(),
                        anchor.clone(),
                        Arc::clone(&tokens.route_admission),
                        move || resetup.overlap_reconnect(),
                    ),
                ))
            }
            _ => None,
        };
        // The exit's own maintenance drain arrives in band on the downlink;
        // the session leaves before the exit's deadline close, spread across
        // the anti-stampede window with every other client of that exit.
        let _drain_reactor = AbortOnDrop::spawn(crate::circuit_retarget::leave_on_drain(
            exit_draining_channel.subscribe(),
            leaving_tx,
            unix_now_secs,
            warrenguard_transport::drain_policy::stampede_fraction(),
            config.drain_failover.unwrap_or(true),
        ));
        // Publish the goodput prober's verdict for Kotlin to poll. The
        // supervisor's dead-path watches cannot see the degradation class
        // where the transport stays up while nothing crosses the datapath, so
        // without this the app tells the user "You are protected" on a tunnel
        // that carries nothing. Must be taken before `run` consumes the
        // supervisor. The task ends on its own when the channel closes at
        // teardown, and `reset_path_health` clears the last verdict there.
        let mut health_rx = supervisor.path_health_rx();
        let path_health_task = tokio::spawn(async move {
            use warrenguard_transport::path_health::PathHealth;
            loop {
                let verdict = *health_rx.borrow_and_update();
                crate::android_jni::set_path_health(match verdict {
                    PathHealth::Healthy => crate::android_jni::PATH_HEALTH_HEALTHY,
                    PathHealth::DegradedLarge => crate::android_jni::PATH_HEALTH_DEGRADED_LARGE,
                    PathHealth::DegradedBoth => crate::android_jni::PATH_HEALTH_DEGRADED_BOTH,
                });
                if health_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        let _path_health_guard = PathHealthTaskGuard(path_health_task);
        // "Reduced MTU" sampler: the same post-connect probe as the desktop
        // daemon, so the chip means the same thing on both clients (the path
        // measured low, never the user's own MTU setting).
        let _effective_mtu_guard = spawn_effective_mtu_sampler(
            sessions.clone(),
            established_tun_mtu(config.mtu, config.enable_ipv6.unwrap_or(false)),
        );
        // Migration watchdog: a Wi-Fi to cellular handover rebinds the live
        // QUIC endpoint (VpnService.protect re-applied to the fresh socket
        // before quinn can send on it) and revalidates the path in about one
        // RTT, instead of the full teardown + re-handshake Kotlin used to run.
        // Fed by `WarrenJni.notifyNetworkChanged()`; when nothing recovers it
        // latches `escalated`, which ends the session so the Kotlin fail-closed
        // policy takes over.
        let (escalated_tx, escalated) = tokio::sync::watch::channel(false);
        let mut watchdog_io = crate::migration::AndroidMigrationIo::new(
            crate::migration::install_path_change_channel(),
            sessions.clone(),
            supervisor.handle(),
            escalated_tx,
        );
        // Stops feeding a watchdog whose session is gone: the closed source is
        // how `run_watchdog` exits on its own.
        let _path_channel = crate::migration::PathChannelGuard;
        // In-tunnel egress probe: the supervisor's dead-path watches and the
        // goodput prober both stay green on an exit that answers the client and
        // forwards nothing to the internet, so this is the only guard that sees
        // that class. Its verdict reaches the UI through `getPathHealth`, and
        // its escalation ends the session so Kotlin redials onto a fresh
        // circuit instead of leaving the user on a dead exit.
        let (egress_dead_tx, egress_dead) = tokio::sync::watch::channel(false);
        let _egress_probe = spawn_egress_probe(sessions.clone(), egress_dead_tx);
        let sessions_for_routes = sessions.clone();
        let inputs = SupervisedInputs {
            sessions,
            fatal: supervisor.fatal_rx(),
            datapath_dead: supervisor.datapath_dead_rx(),
            assigns: ip_assign_channel.subscribe(),
            escalated,
            egress_dead,
            leaving,
        };
        // The supervisor holds the only remaining sender once this is dropped,
        // so the driver's watch closes with it at teardown.
        drop(ip_assign_channel);
        // The terminal status the supervisor's own stop calls for, if any
        // (no entry this network routes, no token the exit admits). It is
        // sent right after the session watch the supervisor held has closed,
        // so the attempt's end reads it with a short wait.
        let (stop_tx, mut stop_rx) = oneshot::channel::<Option<SessionStatus>>();
        let _supervisor_task = AbortOnDrop::spawn(async move {
            let stop = match supervisor.run().await {
                Ok(()) => None,
                Err(e) => {
                    let class = crate::dial_facts::class_of(&e);
                    log::warn!("multi-hop supervisor terminated ({})", class.word());
                    crate::dial_facts::record_dial_error(class);
                    crate::supervised_session::supervisor_stop_status(&e)
                }
            };
            let _ = stop_tx.send(stop);
        });
        // Aborted with the attempt: the handle it holds subscribes a watch
        // receiver, which would otherwise keep the supervisor from seeing that
        // nobody reads the tunnel any more.
        let _watchdog = AbortOnDrop::spawn(async move {
            warrenguard_transport::migration_watchdog::run_watchdog(&mut watchdog_io).await;
            log::debug!("multi-hop migration watchdog terminated");
        });

        // NAT-PMP over multi-hop: bind the refresh socket to LOCAL_TUN_IPV4 so
        // the request routes through the tunnel (RemapTun rewrites it to the
        // assigned source) to the exit gateway. Guard lives for this attempt,
        // and is replaced when the session moves to another inner address.
        let nat_pmp = parking_lot::Mutex::new(maybe_spawn_nat_pmp(
            &config,
            LOCAL_TUN_IPV4,
            port_entitlements.clone(),
        ));

        // The Android VpnService TUN is fixed on LOCAL_TUN_IPV4/IPV6 (set in
        // Kotlin and immutable after establish()), so wrap it in a 1:1 NAT that
        // presents the exit-assigned source on uplink and restores the local
        // address on downlink. Built from the exit's first assignment and
        // following every later one; the v6 remap is active only while the
        // exit grants v6 (else v6 stays blackholed). Android equivalent of the
        // desktop RealTun::reassign_*.
        // "Country per app": the router sits between the TUN and every
        // session. Its policy is installed before the main pumps carry their
        // first packet, so a routed app's packets are dropped until its route
        // is connected and never go through the main session meanwhile.
        let app_routes = crate::android_app_routes::AppRoutes::start(
            crate::android_app_routes::AppRoutesSetup {
                tun: tun.clone(),
                main: crate::app_routes_session::MainCircuit {
                    directory: Arc::clone(&dir),
                    two_hop,
                    entry_country: config.entry_country.clone(),
                    main_exit,
                    // Android route sessions never lower the floor
                    // (`RouteSessionConfig` requires the post-quantum seal).
                    floor: warrenguard_transport::KemSuite::DEFAULT_FLOOR,
                },
                wants_ipv6: config.enable_ipv6.unwrap_or(false),
                enable_daita: config.daita.is_some(),
                tokens: &tokens,
                anchor: route_anchor.clone(),
                node_identities: node_identities.clone(),
                sessions: sessions_for_routes,
            },
        );
        let routed_tun = app_routes.main_device();
        // Followed in place when the exit moves the session to another inner
        // address (a setup made again make before break). The exit keys a
        // forwarded port on that address, so the port is asked for again.
        let remap_addresses = crate::remap_tun::RemapAddresses::new(Ipv4Addr::UNSPECIFIED, None);
        let readdress = crate::remap_tun::follow_moves(&remap_addresses, || {
            let mut guard = nat_pmp.lock();
            if guard.is_some() {
                // The old loop is torn down (and its status cleared) before
                // the new one publishes its own.
                *guard = None;
                *guard = maybe_spawn_nat_pmp(&config, LOCAL_TUN_IPV4, port_entitlements.clone());
            }
        });
        let remap = |spec: warrenguard_transport::IpAssignSpec| {
            // No-logs: the exit-assigned inner IPs are user-linkable; report the
            // admission mode only.
            log::info!(
                "multi-hop tunnel up (v7={})",
                presented.load(Ordering::Relaxed)
            );
            remap_addresses.set(spec.assigned, spec.assigned_v6);
            // An exit admitted this setup's time: earlier refusals no longer
            // say anything about the device clock.
            CLOCK_SKEW_TALLY.lock().admitted();
            crate::remap_tun::RemapTun::new(
                routed_tun.clone(),
                LOCAL_TUN_IPV4,
                LOCAL_TUN_IPV6,
                remap_addresses.clone(),
            )
        };
        let daita = daita.clone();
        let outcome = match max_rate_bps {
            Some(bps) => tokio::select! {
                _ = &mut cancel_rx => AttemptEnd::Cancelled,
                ban = crate::standing::store().ban_arrives(wallet_pubkey, unix_now_secs) => AttemptEnd::Banned(ban),
                () = crate::devices::session_revoked(crate::devices::registry(), status) => AttemptEnd::Revoked,
                end = crate::supervised_session::run_supervised(
                    inputs,
                    |spec| crate::rate_limited_tun::RateLimitedTun::new(remap(spec), bps),
                    readdress,
                    daita,
                    Some(exit_draining_channel.clone()),
                    status,
                    crate::supervised_session::SESSION_GRACE,
                ) => AttemptEnd::Session(end),
            },
            None => tokio::select! {
                _ = &mut cancel_rx => AttemptEnd::Cancelled,
                ban = crate::standing::store().ban_arrives(wallet_pubkey, unix_now_secs) => AttemptEnd::Banned(ban),
                () = crate::devices::session_revoked(crate::devices::registry(), status) => AttemptEnd::Revoked,
                end = crate::supervised_session::run_supervised(
                    inputs,
                    remap,
                    readdress,
                    daita,
                    Some(exit_draining_channel.clone()),
                    status,
                    crate::supervised_session::SESSION_GRACE,
                ) => AttemptEnd::Session(end),
            },
        };

        // The route sessions end with the attempt, and are awaited so none
        // outlives the TUN it writes to.
        app_routes.stop().await;

        match outcome {
            AttemptEnd::Cancelled => {
                log::info!("multi-hop tunnel cancelled by Kotlin");
                break;
            }
            // The desktop daemon blocks its tunnel on the same news: tokens
            // minted before the ban keep an admitted session alive for their
            // whole prefetch horizon otherwise.
            AttemptEnd::Banned(ban) => {
                log::warn!("multi-hop: the account was banned during the session; ending it");
                block_for_ban(status, ban);
                return;
            }
            // Revocation is the account's decision: no
            // redial, Kotlin forgets the wallet on this status.
            AttemptEnd::Revoked => {
                log::warn!("multi-hop: this device was revoked during the session; ending it");
                return;
            }
            // A rejected v7 token (spent serial, clock-skewed epoch) is a
            // verdict on the TOKEN, not the subscription, and Unauthorized is
            // terminal for Kotlin. Re-verify on the wallet-signed path before
            // surfacing anything. A walk no refusal of which said why comes
            // from an exit that predates the typed refusal: the same.
            AttemptEnd::Session(SessionEnd::Rejected(
                RejectionReason::NotAllowlisted | RejectionReason::TokensRefusedWithoutReason,
            )) if token_provider.is_some() && presented.load(Ordering::Relaxed) => {
                log::warn!("multi-hop: exit rejected the v7 token; retrying wallet-signed");
                token_provider = None;
            }
            // The exit found the wallet on its CRL: a suspension, which no
            // other exit lifts, and which the expiry message would misname.
            AttemptEnd::Session(SessionEnd::Rejected(RejectionReason::Banned(code))) => {
                log::warn!("multi-hop: exit rejected setup (account banned)");
                let ban =
                    crate::standing::store().on_exit_ban(&wallet_pubkey, code, unix_now_secs());
                block_for_ban(status, ban);
                return;
            }
            // A lapsed subscription or a full device count: a distinct
            // terminal status, so Kotlin names the cause and stops retrying
            // instead of a reconnect storm into the same refusal. After the
            // v7 arm above, so a refused token still retries wallet-signed.
            AttemptEnd::Session(SessionEnd::Rejected(reason))
                if let Some(terminal) =
                    crate::supervised_session::account_refusal_status(reason) =>
            {
                log::warn!("multi-hop: exit refused the account ({reason})");
                status.store(terminal as i32);
                return;
            }
            // One exit refusing this device's time may be that exit's clock:
            // the attempt ends for a redial. A second, different exit names
            // the device clock, and redialling would only meet it again.
            AttemptEnd::Session(SessionEnd::Rejected(reason @ RejectionReason::ClockSkew))
                if let Some(terminal) = crate::supervised_session::clock_refusal_status(
                    &mut CLOCK_SKEW_TALLY.lock(),
                    reason,
                    exit_node.exit.exit_id,
                ) =>
            {
                log::warn!("multi-hop: two exits refused this device's time");
                status.store(terminal as i32);
                return;
            }
            AttemptEnd::Session(SessionEnd::ExitLeaving) => {
                status.store(SessionStatus::ExitLeaving as i32);
                return;
            }
            AttemptEnd::Session(end) => {
                if end == SessionEnd::Down
                    && let Ok(Ok(Some(terminal))) =
                        tokio::time::timeout(SUPERVISOR_VERDICT_WAIT, &mut stop_rx).await
                {
                    log::warn!("multi-hop: the supervisor stopped the session ({terminal:?})");
                    status.store(terminal as i32);
                    return;
                }
                // No-logs: `SessionEnd` carries only a failure category, never
                // identity.
                log::info!("multi-hop session ended: {end:?}");
                break;
            }
        }
    }

    status.store(SessionStatus::Disconnected as i32);
}

/// The clock refusals of every tunnel this process starts: one exit refusing
/// the time may be that exit's clock, two different exits mean the device's.
static CLOCK_SKEW_TALLY: std::sync::LazyLock<
    parking_lot::Mutex<warrenguard_multihop::ClockSkewTally>,
> = std::sync::LazyLock::new(Default::default);

/// Seconds since the Unix epoch, 0 on a clock before it.
fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Spawn the in-tunnel egress probe for one connect attempt.
///
/// `None` when `WARREN_EGRESS_PROBE=0` disables it. The guard aborts the task
/// with the attempt, which drops the session watch receiver it holds (a
/// leftover receiver would keep the supervisor dialing for a tunnel nobody
/// reads).
fn spawn_egress_probe(
    sessions: warrenguard_transport::supervisor::ClientWatch,
    escalate: tokio::sync::watch::Sender<bool>,
) -> Option<crate::supervised_session::AbortOnDrop> {
    use warrenguard_transport::egress_probe::{EgressProbeConfig, run_egress_probe};

    let cfg = EgressProbeConfig::from_env();
    if !cfg.enabled {
        log::info!("multi-hop: in-tunnel egress probe disabled by environment");
        return None;
    }
    // No-logs: cadence and threshold only, nothing that identifies the circuit.
    log::info!(
        "multi-hop: in-tunnel egress probe armed (startup {}s, steady {}s, {} failures)",
        cfg.startup_interval.as_secs(),
        cfg.interval.as_secs(),
        cfg.failure_threshold
    );
    let mut io = crate::egress_probe::AndroidEgressProbeIo {
        interval: cfg.interval,
        startup_interval: cfg.startup_interval,
        sessions: Some(sessions),
        verdict: Some(std::sync::Arc::new(crate::android_jni::set_egress_dead)),
        escalate: Some(escalate),
        // The production in-tunnel DNS probe against the exit resolver.
        probe: None,
        // Production reads the ACK counter off the session watch above.
        acks: None,
        acks_at_streak_start: None,
        // Same: the real downlink packet count comes off the live bundle. Only
        // a test scripts it.
        real_rx: None,
        real_rx_at_streak_start: None,
    };
    Some(crate::supervised_session::AbortOnDrop::spawn(async move {
        run_egress_probe(&mut io, cfg.failure_threshold).await;
        log::debug!("multi-hop egress probe terminated");
    }))
}

/// Build the DAITA state for the multi-hop pump from the client config.
///
/// Returns [`DaitaState::disabled`] when DAITA is off or the requested padding
/// machine is not in the curated pool (logged loudly with the valid names).
/// The exit accepts and emits the `0xFF` dummy frames on the multi-hop path
/// (`warren_exit_core::multihop` drops uplink dummies and pads the downlink),
/// so a client-built state is a real defense, not just local noise.
fn build_multihop_daita_state(config: &WarrenTunnelConfig) -> DaitaState {
    let Some(daita) = config.daita.as_ref() else {
        return DaitaState::disabled();
    };
    let machine = daita
        .get("padding_machine")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("tamaraw");
    let pool = DaitaPool::default_pool();
    let mut rng = rand_v9::rngs::StdRng::from_os_rng();
    match pool.pick_named(machine, &mut rng) {
        Some(cfg) => match DaitaState::from_config(&cfg, Instant::now()) {
            Ok(state) => {
                log::info!("multi-hop DAITA enabled (machine={machine})");
                state
            }
            Err(e) => {
                log::error!("multi-hop DAITA state init failed: {e}; plain pump");
                DaitaState::disabled()
            }
        },
        None => {
            log::error!(
                "multi-hop: unknown DAITA machine {machine:?} (valid: {:?}); plain pump",
                pool.entry_names()
            );
            DaitaState::disabled()
        }
    }
}

/// Parse the JSON config blob handed in by the Kotlin caller.
///
/// # Errors
///
/// The blob is not a `WarrenTunnelConfig`.
pub fn parse_config(json: &str) -> Result<WarrenTunnelConfig, serde_json::Error> {
    serde_json::from_str(json)
}

/// How long an attempt that ended with the session watch closed waits for the
/// supervisor's own verdict. The supervisor drops that watch as it returns,
/// so its error follows the closure by a scheduling round, never by a dial.
const SUPERVISOR_VERDICT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The Kotlin-side default of `WarrenTunnelConfig.mtu`
/// (`WarrenLocalSettingsRepository.MTU_MAX`), for a payload that omits it,
/// and the ceiling every TUN is clamped to.
const DEFAULT_TUN_MTU: u16 = 1280;

/// The floor `WarrenTunInterfacePlan` clamps a requested MTU to.
const MIN_TUN_MTU: u16 = 576;

/// The IPv6 minimum link MTU (RFC 8200): `VpnService` refuses a v6 address on
/// an interface below it, so the plan raises the floor to it.
const IPV6_MIN_TUN_MTU: u16 = 1280;

/// The MTU the TUN was actually established with, from the one Kotlin
/// requested: the same clamp `WarrenTunInterfacePlan` applies. The desktop
/// sampler reads `tun_config.mtu`, the value it configured, and a sampler
/// fed the request instead would miss a real reduction against a 1280
/// interface whenever the user set the MTU below the v6 floor.
fn established_tun_mtu(requested: Option<u16>, ipv6: bool) -> u16 {
    let floor = if ipv6 { IPV6_MIN_TUN_MTU } else { MIN_TUN_MTU };
    requested
        .unwrap_or(DEFAULT_TUN_MTU)
        .clamp(floor, DEFAULT_TUN_MTU)
}

/// Sample the live bundle's usable inner payload against the TUN MTU and
/// publish the "Reduced MTU" verdict for Kotlin.
///
/// DPLPMTUD needs a few RTTs to settle, so the first sample waits 4 s after
/// the dial (sampling at once would flag every network as reduced); after
/// that a 5 s cadence, republished only when the quantized verdict moves.
/// Mirrors the desktop daemon's sampler in `talpid-warren-tunnel`, which also
/// carries whether the session rides the TLS-over-TCP carrier: a redial can
/// land it there or bring it back to UDP, so that is sampled on the same
/// cadence. Ends on its own when the supervisor closes the session watch; the
/// guard aborts it with the attempt and clears both readings.
fn spawn_effective_mtu_sampler(
    mut sessions: warrenguard_transport::supervisor::ClientWatch,
    tun_mtu: u16,
) -> EffectiveMtuGuard {
    EffectiveMtuGuard(tokio::spawn(async move {
        if let Some(bundle) = sessions.borrow().clone() {
            crate::android_jni::set_over_carrier(bundle.is_over_carrier());
        }
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        loop {
            let bundle = sessions.borrow().clone();
            if let Some(bundle) = bundle {
                crate::android_jni::set_effective_mtu(crate::path_metrics::reduced_mtu_verdict(
                    bundle.max_inner_payload(),
                    tun_mtu,
                ));
                crate::android_jni::set_over_carrier(bundle.is_over_carrier());
            }
            tokio::select! {
                () = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
                res = sessions.changed() => {
                    if res.is_err() {
                        break;
                    }
                }
            }
        }
    }))
}

struct EffectiveMtuGuard(tokio::task::JoinHandle<()>);

impl Drop for EffectiveMtuGuard {
    fn drop(&mut self) {
        self.0.abort();
        crate::android_jni::reset_effective_mtu();
        crate::android_jni::set_over_carrier(false);
    }
}

/// Stops the path-health publisher with the session and clears the last
/// verdict, so a degraded value can never colour a disconnected UI or the
/// first moments of the next session.
struct PathHealthTaskGuard(tokio::task::JoinHandle<()>);

impl Drop for PathHealthTaskGuard {
    fn drop(&mut self) {
        self.0.abort();
        crate::android_jni::reset_path_health();
    }
}

/// Guard returned by [`maybe_spawn_nat_pmp`]. Drops the NAT-PMP
/// refresh loop AND aborts the event-drain task on drop. Matches the
/// daemon-side `NatPmpManager` pattern (which stores both handles).
/// `None` from [`maybe_spawn_nat_pmp`] means NAT-PMP was disabled in
/// config.
struct NatPmpGuard {
    /// Where `starter` leaves the handle that cancels the refresh loop, and
    /// where this teardown picks it up. The third state
    /// (`NatPmpSlot::Cancelled`) is what settles the race between them; see
    /// [`warren_standing::NatPmpSlot`].
    refresh: std::sync::Arc<
        parking_lot::Mutex<
            warren_standing::NatPmpSlot<warrenguard_natpmp_client::RefreshLoopHandle>,
        >,
    >,
    starter: tokio::task::JoinHandle<()>,
    drain: tokio::task::JoinHandle<()>,
}

impl Drop for NatPmpGuard {
    fn drop(&mut self) {
        // Clear the published status so a stale "mapped" port does not
        // linger in the UI after the mapping is torn down.
        crate::android_jni::reset_natpmp_status();
        // Abort the starter first: while it is still waiting on the
        // entitlement mint that is what stops the loop from ever being
        // spawned. It is not enough on its own, because an abort cannot
        // preempt a starter already past its last await, so the slot is
        // marked cancelled too and a handle stored after this point is
        // cancelled by the starter itself.
        self.starter.abort();
        if let Some(mut refresh) = self.refresh.lock().cancel() {
            refresh.cancel();
        }
        // The drain holds a sender of its own, to restart a refused loop, so
        // cancelling the loop does not end it: only this abort does, and it
        // also removes the window where Kotlin observes `disconnectTunnel`
        // complete while the drain task is still alive on the runtime.
        self.drain.abort();
    }
}

/// Last NAT-PMP external port granted by an exit in this process, so an
/// auto-mode forward keeps the same public port when the user changes exit:
/// the next session re-suggests it (the port "follows" the client). Mirrors
/// the desktop daemon's sticky map. `0` means nothing remembered yet.
/// Updated on every `Mapped`/`Renewed`; read when spawning a session.
static LAST_GRANTED_NATPMP_EXTERNAL_PORT: AtomicU16 = AtomicU16::new(0);

/// Transport the [`LAST_GRANTED_NATPMP_EXTERNAL_PORT`] was granted for
/// (`true` = TCP). The follow only re-suggests the remembered port when the
/// new session uses the same transport, so a UDP-to-TCP switch does not
/// collide with the client's own still-leased UDP mapping on that port.
static LAST_GRANTED_NATPMP_IS_TCP: AtomicBool = AtomicBool::new(false);

fn maybe_spawn_nat_pmp(
    config: &WarrenTunnelConfig,
    bind_ipv4: std::net::Ipv4Addr,
    rule: std::sync::Arc<crate::port_entitlements::RuleCredential>,
) -> Option<NatPmpGuard> {
    if !config.nat_pmp_enabled.unwrap_or(false) {
        return None;
    }
    let server = warrenguard_natpmp_client::default_server_addr();
    // Bind the refresh socket to the TUN's own inner IPv4 so the request
    // egresses through the tunnel (to the exit gateway 10.66.0.1:5351), not the
    // underlying Wi-Fi/mobile interface. On the multi-hop path this is
    // LOCAL_TUN_IPV4 (the address the Android interface actually holds); the
    // RemapTun then rewrites it to the exit-assigned source, same as data.
    let bind_addr = std::net::IpAddr::V4(bind_ipv4);
    // Map the client-selected protocol; default to UDP for unknown values.
    let proto = match config.nat_pmp_protocol.as_deref() {
        Some("tcp") | Some("TCP") => warrenguard_natpmp_client::MapProtocol::Tcp,
        _ => warrenguard_natpmp_client::MapProtocol::Udp,
    };
    let is_tcp = matches!(proto, warrenguard_natpmp_client::MapProtocol::Tcp);
    // The internal port is informative only on the PCP/NAT-PMP wire; the
    // client does not own a specific local port, so request 0. The
    // suggested external port is the user's pin, or (auto) the last port an
    // exit granted us this process so it follows the client across an exit
    // change (only when the transport matches; see the static's doc).
    let user_pin = config.nat_pmp_external_port.unwrap_or(0);
    let suggested_external_port = crate::natpmp_follow::effective_natpmp_suggested(
        user_pin,
        is_tcp,
        LAST_GRANTED_NATPMP_EXTERNAL_PORT.load(Ordering::Relaxed),
        LAST_GRANTED_NATPMP_IS_TCP.load(Ordering::Relaxed),
    );
    // A user-pinned port is honour-or-error; the carried-over follow is
    // best-effort and downgrades to a server pick on conflict.
    let suggestion = if user_pin != 0 {
        warrenguard_natpmp_client::SuggestionKind::Pinned
    } else {
        warrenguard_natpmp_client::SuggestionKind::Sticky
    };
    let lifetime_secs = config.nat_pmp_lifetime_secs.unwrap_or(3600);
    let (tx, mut rx) =
        tokio::sync::mpsc::unbounded_channel::<warrenguard_natpmp_client::NatPmpEvent>();
    // Publish the initial "requesting" state so Kotlin shows progress
    // immediately after the toggle takes effect, including while the starter
    // below is still waiting on the mint.
    crate::android_jni::set_natpmp_status(r#"{"state":"requesting"}"#.to_owned());
    let protos = if is_tcp {
        warrenguard_natpmp_client::ForwardProtos::Tcp
    } else {
        warrenguard_natpmp_client::ForwardProtos::Udp
    };
    let refresh = std::sync::Arc::new(parking_lot::Mutex::new(
        warren_standing::NatPmpSlot::Pending,
    ));
    let refresh_slot = refresh.clone();
    // It also tells whether the last request carried an entitlement: an
    // exit's refusal means something else with and without one.
    let entitlements = rule.provider();
    // The entitlement is consulted once per refresh cycle rather than captured
    // once: a credential is valid for its own epoch only, so a mapping that
    // outlives an epoch presents the next batch at its next renewal, without
    // the loop restarting.
    let spawn_loop = {
        let entitlements = entitlements.clone();
        std::sync::Arc::new(
            move |tx: tokio::sync::mpsc::UnboundedSender<
                warrenguard_natpmp_client::NatPmpEvent,
            >| {
                warrenguard_natpmp_client::spawn_refresh_loop_with(
                    warrenguard_natpmp_client::RefreshLoopConfig {
                        server,
                        protos,
                        internal_port: 0,
                        suggested_external_port,
                        lifetime_secs,
                        suggestion,
                        bind_addr: Some(bind_addr),
                        credential: Some(entitlements.clone()),
                    },
                    tx,
                )
            },
        )
    };
    let respawn = spawn_loop.clone();
    let respawn_tx = tx.clone();
    let respawn_slot = refresh.clone();
    let starter = tokio::spawn(async move {
        // The engine reads the credential once per cycle, and the exit refuses
        // a first request that carries no entitlement envelope (warren-core doc
        // 105). The mint is cold on Android (the VpnService process is created
        // at connect), so give it a bounded head start rather than having the
        // first request refused.
        let entitlement_present = crate::port_entitlements::await_first_credential(
            &entitlements,
            warren_standing::entitlements::FIRST_CREDENTIAL_GRACE,
            warren_standing::entitlements::FIRST_CREDENTIAL_POLL,
        )
        .await
        .is_some();
        // Presence only: a credential is bearer material and never reaches a
        // log. `false` means the first request goes out bare and the exit
        // refuses it, which nothing else in the log would explain.
        log::info!("NAT-PMP refresh loop spawned (entitlement={entitlement_present})");
        let handle = spawn_loop(tx);
        // The session may have ended while this task was between the spawn
        // above and this store, a window no abort can interrupt. The slot
        // hands the handle back when it has: the loop this task just started
        // would otherwise renew its mapping against a TUN that is gone, for
        // the life of the process.
        if let Some(mut orphan) = refresh_slot.lock().store(handle) {
            orphan.cancel();
        }
    });
    let drain = tokio::spawn(async move {
        let mut refusals = warren_standing::RefusalCount::default();
        while let Some(event) = rx.recv().await {
            // The kind only: a grant's `Debug` carries the forwarded port, the
            // key of an abuse case, and problem reports
            // attach this log.
            log::info!(
                "NAT-PMP event from Android tunnel: {}",
                natpmp_event_kind(&event)
            );
            match crate::natpmp_refusal::MapOutcome::of(&event) {
                crate::natpmp_refusal::MapOutcome::Granted => refusals.on_granted(),
                // The engine stops on a refusal, which it takes for permanent.
                // Here it is not: a missing entitlement comes with the next
                // mint or epoch, and a refused one is usually the serial the
                // previous tunnel address still holds until the exit reaps it.
                // So the rule asks again on the shared schedule, the way the
                // desktop controller restarts a refused rule.
                crate::natpmp_refusal::MapOutcome::Refused => {
                    // A refused entitlement also moves the rule to another
                    // one of the batch, which the wallet's other devices hold.
                    let refusal = rule.on_refused();
                    let retry_in_secs = refusals.on_refused(refusal);
                    log::info!(
                        "NAT-PMP request refused ({refusal:?}), asking again in {retry_in_secs}s"
                    );
                    crate::android_jni::set_natpmp_status(
                        crate::natpmp_refusal::refused_status_json(refusal, retry_in_secs),
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(u64::from(retry_in_secs)))
                        .await;
                    crate::android_jni::set_natpmp_status(r#"{"state":"requesting"}"#.to_owned());
                    let handle = respawn(respawn_tx.clone());
                    // Same race as the starter's: a teardown between the spawn
                    // and the store leaves this task holding the only handle.
                    if let Some(mut orphan) = respawn_slot.lock().store(handle) {
                        orphan.cancel();
                        break;
                    }
                    continue;
                }
                crate::natpmp_refusal::MapOutcome::Other => {}
            }
            // Remember the granted external port so the next session (after
            // an exit change) re-suggests it: the public port follows the
            // client. Only a grant carries a port; 0 is never granted.
            if let warrenguard_natpmp_client::NatPmpEvent::Mapped { external_port, .. }
            | warrenguard_natpmp_client::NatPmpEvent::Renewed { external_port, .. } = &event
                && *external_port != 0
            {
                LAST_GRANTED_NATPMP_EXTERNAL_PORT.store(*external_port, Ordering::Relaxed);
                LAST_GRANTED_NATPMP_IS_TCP.store(is_tcp, Ordering::Relaxed);
            }
            if let Some(json) = natpmp_event_json(&event) {
                crate::android_jni::set_natpmp_status(json);
            }
        }
    });
    Some(NatPmpGuard {
        refresh,
        starter,
        drain,
    })
}

/// What kind of event `event` is, for the log, without the port it carries.
fn natpmp_event_kind(event: &warrenguard_natpmp_client::NatPmpEvent) -> &'static str {
    use warrenguard_natpmp_client::NatPmpEvent;
    match event {
        NatPmpEvent::Mapped { .. } => "mapped",
        NatPmpEvent::Renewed { .. } => "renewed",
        NatPmpEvent::RateLimited { .. } => "rate limited",
        NatPmpEvent::Failed { .. } => "failed",
        NatPmpEvent::Cancelled => "cancelled",
    }
}

/// Project a [`warrenguard_natpmp_client::NatPmpEvent`] to the JSON status
/// shape polled by Kotlin's `getNatPmpStatus()`. Returns `None` for
/// events that do not change the user-visible state (e.g. `Cancelled`,
/// where teardown already resets the status). The `Failed` variant only
/// surfaces the stable `reason` category, never the raw error string, so
/// no diagnostic detail leaks across the JNI boundary.
fn natpmp_event_json(event: &warrenguard_natpmp_client::NatPmpEvent) -> Option<String> {
    use warrenguard_natpmp_client::NatPmpEvent;
    let json = match event {
        NatPmpEvent::Mapped {
            external_port,
            lifetime_secs,
            ..
        }
        | NatPmpEvent::Renewed {
            external_port,
            lifetime_secs,
            ..
        } => serde_json::json!({
            "state": "mapped",
            "external_port": external_port,
            "lifetime_secs": lifetime_secs,
        }),
        NatPmpEvent::RateLimited { retry_after_secs } => serde_json::json!({
            "state": "rate_limited",
            "retry_after_secs": retry_after_secs,
        }),
        NatPmpEvent::Failed { reason, .. } => serde_json::json!({
            "state": "failed",
            "reason": format!("{reason:?}"),
        }),
        _ => return None,
    };
    Some(json.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_config;

    // The exact JSON the Kotlin `WarrenTunnelConfig.toWireJson()` produces for
    // a fully-populated config. Kept in sync with
    // `WarrenTunnelConfigSerializationTest` on the Android side: both pin the
    // same wire contract so a `@SerialName` / serde field-name drift fails
    // loudly on at least one side (neither uses `deny_unknown_fields`).
    const FULL_WIRE_JSON: &str = r#"{
        "exit_pubkey_hex": "abababababababababababababababababababababababababababababababab",
        "exit_endpoint": "1.2.3.4:443",
        "wallet_pubkey_hex": "wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB",
        "entry_hop": {
            "relay_pubkey_hex": "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
            "relay_endpoint": "5.6.7.8:443"
        },
        "multihop_two_hop": true,
        "daita": {"padding_machine": "tamaraw", "normalize_packets": false},
        "nat_pmp_enabled": true,
        "nat_pmp_protocol": "tcp",
        "nat_pmp_external_port": 51820,
        "nat_pmp_lifetime_secs": 21600,
        "enable_ipv6": true,
        "lockdown_mode": true,
        "dns": {
            "state": "custom",
            "custom_servers": ["9.9.9.9"],
            "block_ads": true,
            "block_trackers": true,
            "block_malware": true,
            "block_adult_content": true,
            "block_gambling": true,
            "block_social_media": true
        },
        "allow_lan": true,
        "mtu": 1200
    }"#;

    #[test]
    fn parses_full_kotlin_wire_payload() {
        let cfg = parse_config(FULL_WIRE_JSON).expect("full payload must parse");
        assert_eq!(
            cfg.exit_pubkey_hex,
            "abababababababababababababababababababababababababababababababab"
        );
        assert_eq!(cfg.exit_endpoint, "1.2.3.4:443");
        assert!(cfg.entry_hop.is_some());
        assert_eq!(cfg.multihop_two_hop, Some(true));
        assert!(cfg.daita.is_some());
        assert_eq!(cfg.nat_pmp_enabled, Some(true));
        assert_eq!(cfg.nat_pmp_protocol.as_deref(), Some("tcp"));
        assert_eq!(cfg.nat_pmp_external_port, Some(51820));
        assert_eq!(cfg.nat_pmp_lifetime_secs, Some(21600));
        assert_eq!(cfg.enable_ipv6, Some(true));
        assert_eq!(cfg.lockdown_mode, Some(true));
        assert!(cfg.dns.is_some());
    }

    #[test]
    fn android_only_keys_are_accepted_and_ignored() {
        // `allow_lan` and `mtu` are enforced Android-side and absent from the
        // Rust struct; parsing must not fail on them (no deny_unknown_fields).
        let json =
            r#"{"exit_pubkey_hex":"ab","exit_endpoint":"1.2.3.4:443","allow_lan":true,"mtu":1200}"#;
        assert!(parse_config(json).is_ok());
    }

    #[test]
    fn minimal_payload_defaults_optional_fields() {
        let json = r#"{"exit_pubkey_hex":"ab","exit_endpoint":"1.2.3.4:443"}"#;
        let cfg = parse_config(json).expect("minimal payload must parse");
        assert!(cfg.entry_hop.is_none());
        assert!(cfg.daita.is_none());
        assert_eq!(cfg.nat_pmp_enabled, None);
        assert_eq!(cfg.nat_pmp_protocol, None);
        // Absent selector defaults to None, which run_multi_hop_session reads
        // as 2-hop: an older payload keeps the shipping topology.
        assert_eq!(cfg.multihop_two_hop, None);
    }

    #[test]
    fn single_hop_payload_sets_multihop_two_hop_false() {
        // The Kotlin builder emits `multihop_two_hop: false` when the user
        // turns multi-hop OFF; it still ships entry_hop + the directory so the
        // 1-hop circuit rides the multi-hop wire.
        let json = r#"{
            "exit_pubkey_hex":"ab","exit_endpoint":"1.2.3.4:443",
            "entry_hop":{},"multihop_two_hop":false
        }"#;
        let cfg = parse_config(json).expect("single-hop payload must parse");
        assert_eq!(cfg.multihop_two_hop, Some(false));
        assert!(cfg.entry_hop.is_some());
    }

    #[test]
    fn the_tun_mtu_is_read_off_the_kotlin_payload() {
        let cfg = parse_config(FULL_WIRE_JSON).expect("full payload must parse");
        assert_eq!(cfg.mtu, Some(1200));
        let minimal = parse_config(r#"{"exit_pubkey_hex":"ab","exit_endpoint":"1.2.3.4:443"}"#)
            .expect("minimal payload must parse");
        assert_eq!(minimal.mtu, None);
    }

    #[test]
    fn the_sampler_compares_against_the_mtu_the_interface_was_established_with() {
        // The plan raises the floor to the IPv6 link minimum once a v6
        // address is on the interface, so a lower request is established at
        // 1280 and a path measuring 1100 IS a reduction there.
        assert_eq!(super::established_tun_mtu(Some(900), true), 1280);
        assert_eq!(super::established_tun_mtu(Some(900), false), 900);
        assert_eq!(super::established_tun_mtu(Some(500), false), 576);
        assert_eq!(super::established_tun_mtu(Some(1400), false), 1280);
        assert_eq!(super::established_tun_mtu(None, false), 1280);
    }

    #[test]
    fn missing_required_field_is_an_error() {
        // Drop `exit_pubkey_hex`: serde must reject (the field has no default).
        let json = r#"{"exit_endpoint":"1.2.3.4:443"}"#;
        assert!(parse_config(json).is_err());
    }
}

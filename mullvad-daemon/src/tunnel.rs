use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
};

use ed25519_dalek::SigningKey;
use talpid_warren_tunnel::{
    CircuitTarget, MultiHopConfig, NatPmpConfig, NatPmpEvent, NatPmpMappingObserver, NatPmpRuleId,
    WarrenMigrateHandle, WarrenTunnelParameters,
};
use tokio::sync::Mutex;

use mullvad_types::{
    location::GeoIpLocation,
    relay_constraints::RelaySettings,
    settings::{Settings, TunnelOptions},
};
use talpid_core::tunnel_state_machine::{
    SubscriptionStatus, SubscriptionStatusProvider, TunnelParametersGenerator,
};

use talpid_types::{ErrorExt, tunnel::ParameterGenerationError};

use crate::device::Error as DeviceError;
use crate::warren_query_from_settings::relay_settings_to_warren_query;
use crate::warren_relay_list_view::country_centroid_for;
use crate::warren_relay_selector::DaemonWarrenRelaySelector;
use crate::warren_sdk_client::SharedWarrenSeed;
use crate::warren_status::{NatPmpRequestOrigin, WarrenStatusCache};
use crate::warren_tunnel_params::{self, AssembleError};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("Not logged in on a valid device")]
    NoAuthDetails,

    #[error("Failed to resolve hostname for custom relay")]
    ResolveCustomHostname,

    #[error("Failed to get device data")]
    Device(#[from] DeviceError),

    /// The Warren relay selector is not configured on the generator
    /// side (should never happen: it is always wired at boot).
    #[error("Warren tunnel mode requested but no Warren relay selector configured")]
    WarrenSelectorMissing,

    /// The `signing_key` could not be loaded (BIP39 mnemonic absent or
    /// corrupted, see `warren_signer`).
    #[error("Warren tunnel mode requested but no Warren signing key available")]
    WarrenSigningKeyMissing,

    /// Failed to assemble `WarrenTunnelParameters` (selection
    /// failed, ...).
    #[error("Failed to assemble Warren tunnel parameters")]
    WarrenAssemble(#[from] AssembleError),

    /// TOFU pin verification refused the connect: the exit served
    /// a different Ed25519 pubkey than the one previously pinned for
    /// the same exit identity. The user must either `TrustNewExitKey`
    /// (update the pin) or `ResetPinnedExitKeys` (clear all pins) via
    /// the gRPC management interface before another connect attempt.
    ///
    /// In /v1 with no separate `exit_id` field at the warren-core
    /// relay-list layer (= the pin key is the pubkey itself), this
    /// error path is structurally unreachable: a `BTreeMap` lookup
    /// keyed by `pubkey_hex` can only return an entry whose
    /// `pubkey_hex` matches the lookup key. The error variant exists
    /// to ship the daemon-side scaffold ready for the future
    /// warren-core `exit_id` field.
    #[error(
        "Warren exit pubkey pin mismatch (pinned_key={pinned}, observed_key={observed}, \
         exit_id={exit_id_hex})"
    )]
    WarrenPubkeyPinMismatch {
        exit_id_hex: String,
        pinned: String,
        observed: String,
    },
}

/// ADR 36: how long a drained exit stays in the local avoid-set. The engine
/// drain policy owns the value (shared with the SDK rotation avoid-set); long
/// enough to bridge a drain-triggered reconnect to the next ambient
/// relay-list refresh, short enough that a recovered exit is offered again
/// without a daemon restart.
pub(crate) const WARREN_DRAINED_EXIT_TTL_SECS: u64 =
    talpid_warren_tunnel::drain_policy::DRAINED_EXIT_AVOID_TTL.as_secs();

/// Wall-clock unix seconds (0 on a pre-epoch clock; never panics).
fn warren_now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone)]
pub(crate) struct ParametersGenerator(Arc<Mutex<InnerParametersGenerator>>);

struct InnerParametersGenerator {
    relay_settings: RelaySettings,
    tunnel_options: TunnelOptions,

    /// Artifacts for the Warren tunnel path. Always populated at boot
    /// (Warren is the only mode); kept as `Option` for the type plumbing.
    warren_relay_selector: Option<DaemonWarrenRelaySelector>,
    // Shared, hot-swappable identity key (cloned from the daemon's
    // `WalletKey::shared`). Read live at connect time so a
    // create/restore/logout that swaps the key takes effect on the next
    // tunnel without a daemon restart.
    warren_signing_key: Option<Arc<RwLock<SigningKey>>>,
    /// Companion shared, hot-swappable BIP39 seed for the SDK-backed
    /// `warren_api::WarrenApiClient` used by the best-effort exit-down
    /// incident report below. Kept separate from `warren_signing_key`
    /// because the SDK's `WarrenIdentity` only builds from this
    /// pre-HKDF seed, never from an already-derived `SigningKey` (see
    /// `warren_sdk_client` module doc); both are re-derived from the
    /// same on-disk mnemonic at every hot-swap event so they always
    /// agree.
    warren_identity_seed: Option<SharedWarrenSeed>,
    /// Multi-hop config. `Some` only when the `warren_multi_hop.enabled`
    /// UI toggle is on AND a valid signed
    /// `<settings_dir>/warren-multihop.json` is present; `None`
    /// otherwise (single-hop). Seeded at boot and hot-swapped at
    /// runtime by [`ParametersGenerator::set_warren_multi_hop`] when
    /// the user flips the toggle. Cloned into every
    /// `produce_warren_tunnel_params` call so the multi-hop dispatcher
    /// in `talpid-warren-tunnel` can wire up the `MultiHopSupervisor`.
    warren_multi_hop: Option<MultiHopConfig>,
    /// Live tunnel status cache shared with the gRPC management
    /// interface. Cloned into the reconnect observer passed to the
    /// multi-hop supervisor so a successful reconnect bumps the
    /// `reconnect_count` field that the Electron UI displays.
    warren_status_cache: WarrenStatusCache,
    /// NAT-PMP user preference. `None` (default) leaves port-forwarding
    /// disabled; `Some(cfg)` triggers the daemon-side `NatPmpManager`
    /// to spawn a refresh loop once the tunnel is up. Mutated at
    /// runtime via [`ParametersGenerator::set_warren_nat_pmp`] when
    /// the user toggles the setting from the Electron UI; the next
    /// tunnel reconnect picks up the new value.
    warren_nat_pmp: Option<NatPmpConfig>,
    /// Last NAT-PMP external port granted per rule, so an auto-mode
    /// forward keeps the same public port across an exit change: on the
    /// next tunnel the daemon re-suggests this port to the new exit (the
    /// port "follows" the client) via [`NatPmpConfig::with_sticky_ports`].
    /// Updated by the NAT-PMP observer on every `Mapped`/`Renewed`; read
    /// in `produce_warren_tunnel_params`. Shared (`Arc`) because the
    /// observer outlives a single param-generation call. An explicit user
    /// pin is unaffected (the override only touches auto rules); the
    /// conflict-resolution "reset to auto" action clears the matching
    /// entry so the user gets a fresh port instead of the dead one.
    warren_nat_pmp_sticky: Arc<std::sync::Mutex<std::collections::HashMap<NatPmpRuleId, u16>>>,
    /// Monotonic generation stamped on remap pushes
    /// ([`ParametersGenerator::remap_warren_nat_pmp_now`]) so each one
    /// differs from the previously applied per-rule config and beats the
    /// controller's duplicate debounce.
    warren_nat_pmp_remap_epoch: u64,
    /// DAITA v2 toggle, mirroring Mullvad upstream
    /// `wireguard.daita.enabled`. Forwarded verbatim onto
    /// [`talpid_warren_tunnel::WarrenTunnelParameters::enable_daita`].
    /// Mutated at runtime when the Settings handler observes a change
    /// on the `wireguard.daita` settings slice (the DAITA toggle reuses
    /// the upstream-named settings field for the Warren backend).
    warren_enable_daita: bool,
    /// User-tunable parallel QUIC connection count, mirroring
    /// `Settings::warren_n_connections`. `None` = compiled default.
    /// Resolved (env var `WARREN_N_CONNECTIONS` override included)
    /// through [`warren_tunnel_params::resolve_n_connections`] at
    /// parameter-production time and forwarded onto
    /// [`talpid_warren_tunnel::WarrenTunnelParameters::n_connections`].
    warren_n_connections: Option<u8>,
    /// Advanced "custom exit" override (`Settings::warren_custom_exit`).
    /// When `is_active()` it diverts `produce_warren_tunnel_params` to a
    /// hand-entered exit, bypassing roster selection, failover, multi-hop
    /// and the TOFU pin. Seeded at boot from settings and hot-swapped at
    /// runtime by [`ParametersGenerator::set_warren_custom_exit`] when the
    /// user edits the advanced form; the next (re)connect picks it up.
    warren_custom_exit: mullvad_types::settings::WarrenCustomExitSettings,
    /// Multi-exit auto-failover: pubkey of the most recently
    /// assembled Warren exit. The state machine increments
    /// `retry_attempt` after every connection failure; on the next
    /// `produce_warren_tunnel_params(retry_attempt > 0)`, the
    /// generator picks an alternative exit via
    /// [`warren_tunnel_params::assemble_failover_for_attempt`] that
    /// excludes the previously failed pubkey. `None` on the very
    /// first attempt after a daemon boot.
    warren_last_exit_pubkey: Option<warren_discovery_core::warren_types::WarrenPubkey>,
    /// The exit whose datapath this client last PROVED alive, stamped by the
    /// `on_path_rtt` observer (an RTT sample only exists if packets came
    /// back). Consulted when relay selection finds no candidate at all.
    ///
    /// The roster is authoritative about policy; about reachability, only as
    /// far as the contract's judge of it says (an exit it drops while most of
    /// the fleet is listed fresh is withdrawn). On
    /// 2026-08-29 a stalled API host expired the whole fleet's heartbeats
    /// while every node was serving traffic, the client cached a list without
    /// its pinned country's only exit, and the next reconnect had nothing to
    /// select: `NoMatchingRelay` put the kill switch in `Blocked. Blocking
    /// LAN.` with no self-recovery. This is the memory that lets the client
    /// prefer what it measured over what it was told.
    ///
    /// Shared behind a mutex because the stamp comes from the tunnel's
    /// observer callback while the read happens on the parameters path.
    warren_last_good_exit: Arc<std::sync::Mutex<Option<warren_tunnel_params::LastGoodExit>>>,
    /// ADR 36 drain avoid-set: multi-hop exit ids that signalled an in-band
    /// maintenance drain, each with the unix second it was recorded. The
    /// drain reactor (in `talpid-warren-tunnel`) records the current exit via
    /// the `on_exit_draining` callback when it sees the advisory; the
    /// multi-hop directory updater consults the (TTL-pruned) snapshot so a
    /// drain-triggered reconnect lands on a DIFFERENT exit instead of
    /// re-picking the one that is leaving. Bridges the gap until the ambient
    /// relay-list refresh marks the exit inactive; entries expire so a
    /// recovered exit is offered again.
    warren_drained_exits: Vec<([u8; 16], u64)>,
    /// Client entry-RTT store: smoothed RTTs the tunnel measured toward
    /// entry nodes, keyed by the entry's Ed25519 pubkey. Fed by the
    /// multi-hop supervisor's `on_path_rtt` observer (wired in
    /// `produce_warren_tunnel_params`); snapshotted by the directory
    /// updater as the client-measured half of the shared path-aware
    /// selection. Shared (`Arc`) because the observer outlives a single
    /// param-generation call; process-lifetime, no persistence.
    warren_entry_rtt: Arc<std::sync::Mutex<warren_discovery_core::RttCache>>,
    /// ADR 36 (Option A): the current tunnel's migrate-only handle, registered
    /// at tunnel start via the `warren_register_migrate_handle` params
    /// callback. The directory updater calls [`ParametersGenerator::try_warren_migrate`]
    /// on a drain-driven re-selection to swap the live supervisor onto a
    /// non-drained exit GAP-FREE, instead of a break-before-make reconnect.
    /// Each migration names its target relay to the firewall before it dials.
    /// `None` until a multi-hop tunnel registers one; a stale handle (after
    /// teardown) is a harmless no-op and holds nothing of the tunnel alive.
    warren_migrate_handle: Option<WarrenMigrateHandle>,
    /// ADR 36 gap-free drain path: request channel into the directory
    /// updater. [`ParametersGenerator::migrate_off_drained_exit`] posts an
    /// on-demand drain pass here and awaits the migration outcome. `None`
    /// until the daemon boot wires the updater (the drain reactor then
    /// always falls back to the rebuild).
    warren_drain_migration_tx: Option<crate::warren_multi_hop_directory::DrainMigrationTx>,
    /// Asks the exit-roster updater for an immediate fetch, resolving once
    /// the fetched roster is live (`false`: it did not complete). `None`
    /// until the daemon boot wires the updater.
    warren_roster_refresh: Option<WarrenRosterRefresh>,
    /// The daemon's cache directory, handed to each tunnel. `None` until the
    /// daemon boot sets it (and in tests), which leaves the tunnel nothing
    /// to persist into.
    warren_cache_dir: Option<std::path::PathBuf>,
    /// The last roster fetch a dial refusal asked for.
    warren_roster_refresh_at: Option<RefusalRead>,
    /// When a dial refusal last ran a re-selection pass, and whether that
    /// pass dispatched a retarget (`None` while it runs).
    warren_refusal_pass: Option<(tokio::time::Instant, Option<bool>)>,
    /// Whether the last parameter generation failed because selection found
    /// no exit.
    warren_found_no_exit: bool,
    /// Candidate ladder: ordered same-country alternates to
    /// try when the pre-swap gate rejects the primary migration
    /// candidate for a pinned-port conflict. Set by the directory
    /// updater alongside each drain-driven migration; popped by
    /// [`ParametersGenerator::on_warren_pre_swap_rejected`]; cleared on
    /// a committed swap. Empty today (one country = one exit).
    warren_migration_candidates: std::collections::VecDeque<MultiHopConfig>,
    /// The node identities of the verified directory the circuits are
    /// selected from, set by the directory updater each time it adopts one:
    /// every dial of the next tunnel refuses a node it names unless the node
    /// proves that identity. Empty until a `/v3` directory names one.
    warren_node_identities: talpid_warren_tunnel::app_routes::node_identity::NodeIdentities,
    /// Warren-api URL forwarded from `lib.rs` boot. Used
    /// fire-and-forget to POST `/v1/incidents/exit-down` whenever
    /// `assemble_failover_for_attempt` is dispatched, so the
    /// operator can investigate persistent exit outages through
    /// `GET /v1/admin/exits/health`. `None` keeps the report
    /// suppressed (e.g. the user has not configured warren_api_url
    /// or the daemon runs in pure Mullvad mode).
    warren_api_url: Option<String>,
    /// Local cap on those exit-down reports, so a client flapping in a
    /// failover loop does not flood the operator feed with copies of
    /// its own outage.
    warren_exit_down_budget: crate::warren_report_budget::ExitDownReportBudget,
    /// HTTP transport for the subscription ask, built on first use and kept so
    /// the connection pool survives between asks. Built lazily because the
    /// address-cache resolver it picks up is installed after the daemon boots.
    warren_api_transport: Option<crate::warren_api_transport::WarrenApiTransport>,
    /// Where the token and entitlement refresh tasks report an issuer that
    /// refused the wallet as banned. Set once at boot.
    warren_standing: Option<crate::warren_account_standing::StandingMonitor>,
    /// Whether the wallet's credential refresh may run: off while no account
    /// is logged in. Captured by the token and entitlement managers the first
    /// time a wallet is seen, so it is wired at boot, before any tunnel.
    warren_wallet_activity: crate::warren_wallet_activity::WalletActivity,
    /// The session tokens of the wallet logged in, and their refresh.
    warren_token_wallet: crate::warren_token_provider::TokenWallet,
    /// The API server keys the daemon pins, which alone may vouch for the
    /// route KEM key of the token directory, and
    /// where the last signed block is kept. Fixed at construction,
    /// before any tunnel can build the wallet's token manager with it; empty
    /// pins leave every route on tokens.
    warren_route_kem_trust: crate::warren_token_provider::RouteKemTrust,
    /// TOFU pubkey-pinning table, keyed by `exit_id` hex.
    /// Refreshed from `Settings::warren_pinned_exit_pubkeys` on every
    /// `set_settings` call. The verify hook in
    /// `produce_warren_tunnel_params` reads + mutates this in-memory
    /// view; persistence to disk is signalled to the daemon via
    /// `warren_pin_update_tx` so the on-disk
    /// `Settings::warren_pinned_exit_pubkeys` stays in sync across
    /// restarts. In-memory state remains authoritative within one
    /// daemon lifetime: a stale `set_settings` does not clobber pins
    /// added since the last persistence flush (the channel applies
    /// the delta atomically server-side).
    warren_pinned_exit_pubkeys: mullvad_types::settings::WarrenPinnedExitPubkeys,
    /// Sender wired by the daemon boot to forward pin-table updates
    /// from the verify hook to the on-disk
    /// `Settings::warren_pinned_exit_pubkeys`. `None` keeps pin
    /// updates purely in-memory (acceptable for the first activation
    /// round: a daemon restart drops the table and the next connect
    /// re-establishes a fresh TOFU pin, with no false-positive
    /// mismatch).
    warren_pin_update_tx: Option<tokio::sync::mpsc::UnboundedSender<WarrenPinUpdate>>,
    /// Cached [`GeoIpLocation`] of the most-recently assembled Warren
    /// exit relay. Populated by [`produce_warren_tunnel_params`] after
    /// a successful selection so [`get_last_location`] can surface the
    /// country / city / centroid of the active exit on the connecting
    /// and connected tunnel states. Without this, the renderer falls
    /// back to the previous map coordinates (typically the Gothenburg
    /// default), leaving the marker stuck on the wrong continent.
    last_warren_location: Option<GeoIpLocation>,
    /// Live-reconfig channel: every push fans out to the
    /// [`talpid_warren_tunnel`] controller task spawned at tunnel
    /// start, which calls [`NatPmpManager::reconfigure`] (or
    /// `release` + drop, or fresh spawn) without a tunnel reconnect.
    ///
    /// The sender is held here so [`set_warren_nat_pmp`] can fan a
    /// new value out to every active tunnel. The receiver is cloned
    /// into [`WarrenTunnelParameters::nat_pmp_control_rx`] by
    /// [`produce_warren_tunnel_params`]; each tunnel that opts in
    /// (always, for Warren mode) holds its own clone and reacts
    /// independently.
    ///
    /// Initial value: `None` (no mapping). The daemon overrides this
    /// when applying the persisted user setting at boot, which makes
    /// the value visible to the controller task as soon as it
    /// `borrow()`s the channel.
    nat_pmp_control_tx: tokio::sync::watch::Sender<Option<talpid_warren_tunnel::NatPmpConfig>>,
    /// Live-reconfig channel for the client-side bandwidth ceiling
    /// (`Settings::warren_max_rate_bps`, bits per second, `None` =
    /// unlimited). Same discipline as `nat_pmp_control_tx`: the sender
    /// fans a settings change out to every active tunnel's rate
    /// limiter without a reconnect; the receiver is cloned into
    /// [`WarrenTunnelParameters::max_rate_control_rx`] at parameter
    /// production so fresh tunnels start on the current value.
    max_rate_control_tx: tokio::sync::watch::Sender<Option<u64>>,
    /// Per-app exits: resolves each app's exit against the directory and the
    /// main circuit, and publishes the route plan every tunnel follows.
    app_routes: crate::warren_app_routes::RoutePlanner,
}

impl InnerParametersGenerator {
    /// Resolves the app exits again against the current main circuit and
    /// the exits currently draining.
    fn replan_app_routes(&mut self) {
        let now = warren_now_unix_secs();
        let drained: Vec<[u8; 16]> = self
            .warren_drained_exits
            .iter()
            .filter(|(_, at)| now.saturating_sub(*at) < WARREN_DRAINED_EXIT_TTL_SECS)
            .map(|(id, _)| *id)
            .collect();
        let main = crate::warren_app_routes::planning_main_circuit(
            self.warren_multi_hop.as_ref(),
            self.warren_custom_exit.is_active(),
        );
        let floor = talpid_warren_tunnel::app_routes::seal_floor(
            self.tunnel_options.wireguard.quantum_resistant.enabled(),
        );
        self.app_routes.replan(main, &drained, floor);
    }
}

/// Update message produced by the verify hook and
/// consumed by the daemon-side settings flush task. The in-memory pin
/// table is authoritative within one daemon lifetime: the channel
/// only needs a subscriber to make the table survive daemon restarts
/// (settings.json persistence) and to surface mismatch events to the
/// UI through the WarrenStatusCache.
#[derive(Debug, Clone)]
pub enum WarrenPinUpdate {
    /// First connect to this `exit_id` ever: insert the observed
    /// pubkey as the TOFU baseline.
    PinNewExit {
        exit_id_hex: String,
        pubkey_hex: String,
        country_code: String,
        city: String,
        now_unix: u64,
    },
    /// Reconnect to a known `exit_id`, observed pubkey matches the
    /// stored value: bump `last_seen_unix` so the UI can surface
    /// staleness ("last connected N days ago").
    BumpLastSeen { exit_id_hex: String, now_unix: u64 },
    /// Verify hook refused a connect because the
    /// observed Ed25519 pubkey diverges from the locally pinned
    /// baseline. The consumer relays this to the UI through the
    /// WarrenStatusCache (sets `pubkey_mismatch_pending`).
    Mismatch {
        exit_id_hex: String,
        pinned_pubkey_hex: String,
        observed_pubkey_hex: String,
        country_code: String,
        city: String,
    },
    /// User accepted a key rotation through the gRPC
    /// `TrustNewExitKey` RPC. Replaces the pinned key and bumps
    /// `first_seen` so the audit trail records the explicit trust
    /// event.
    TrustReplaceKey {
        exit_id_hex: String,
        new_pubkey_hex: String,
        now_unix: u64,
    },
    /// User invoked `ResetPinnedExitKeys` from the UI.
    /// The consumer drops every entry from the table and persists
    /// the empty state to disk.
    ResetAll,
}

/// Outcome of the gRPC `TrustNewExitKey` RPC. Mirrors
/// the proto enum so the management interface layer can map 1:1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustNewExitKeyOutcome {
    /// Pin successfully updated.
    Ok,
    /// No pin exists for the supplied `exit_id`. The UI should show a
    /// "no such exit" hint rather than silently retrying.
    ExitNotFound,
}

/// The last roster fetch a dial refusal asked for. When a refusal asks for
/// another is the shared rule of [`warren_list_reads::refusal`].
#[derive(Debug, Clone, Copy)]
struct RefusalRead {
    at: tokio::time::Instant,
    /// `None` while it runs.
    answered: Option<bool>,
    /// Fetches that failed in a row, this one included once it failed.
    failures: u32,
    /// Drawn in `[0, 1)` when the fetch is asked for: the share of half the
    /// floor added to it.
    jitter: f64,
}

/// Floor between two re-selection passes requested by dial refusals: the
/// refusals of one rollout wave run one pass, whose answer stands for them.
const REFUSAL_PASS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether a dial refusal asks for a roster fetch, given the last one it asked
/// for.
fn refusal_roster_fetch_due(last: Option<RefusalRead>) -> bool {
    warren_list_reads::refusal::read_due(last.map(|read| warren_list_reads::refusal::LastRead {
        elapsed: read.at.elapsed(),
        answered: read.answered,
        failures: read.failures,
        jitter: read.jitter,
    }))
}

/// Fetches the signed exit roster now; resolves `true` once the fetched
/// roster is live in the selector.
pub type WarrenRosterRefresh =
    Arc<dyn Fn() -> futures::future::BoxFuture<'static, bool> + Send + Sync>;

impl ParametersGenerator {
    /// Builds the tunnel parameters generator.
    ///
    /// If `warren_relay_selector` or `warren_signing_key` are `None`,
    /// `generate_warren_tunnel_params` returns the corresponding typed
    /// error. The Warren tunnel is the only backend the state machine
    /// drives.
    #[expect(
        clippy::too_many_arguments,
        reason = "Constructor for the daemon-side params generator: the inputs are all required (2 upstream + 7 Warren). Bundling them into a config struct just to satisfy clippy would obscure the call site at lib.rs."
    )]
    pub fn new_with_optional_warren(
        relay_settings: RelaySettings,
        tunnel_options: TunnelOptions,
        warren_relay_selector: Option<DaemonWarrenRelaySelector>,
        warren_signing_key: Option<Arc<RwLock<SigningKey>>>,
        warren_identity_seed: Option<SharedWarrenSeed>,
        warren_multi_hop: Option<MultiHopConfig>,
        warren_status_cache: WarrenStatusCache,
        warren_api_url: Option<String>,
        warren_route_kem_trust: crate::warren_token_provider::RouteKemTrust,
    ) -> Self {
        Self(Arc::new(Mutex::new(InnerParametersGenerator {
            tunnel_options,
            relay_settings,
            warren_relay_selector,
            warren_signing_key,
            warren_identity_seed,
            warren_multi_hop,
            warren_status_cache,
            warren_nat_pmp: None,
            warren_nat_pmp_sticky: Arc::new(
                std::sync::Mutex::new(std::collections::HashMap::new()),
            ),
            warren_nat_pmp_remap_epoch: 0,
            warren_enable_daita: false,
            warren_n_connections: None,
            warren_custom_exit: mullvad_types::settings::WarrenCustomExitSettings::default(),
            warren_last_exit_pubkey: None,
            warren_last_good_exit: Arc::new(std::sync::Mutex::new(None)),
            warren_exit_down_budget: crate::warren_report_budget::ExitDownReportBudget::new(),
            warren_drained_exits: Vec::new(),
            warren_entry_rtt: Arc::new(std::sync::Mutex::new(
                warren_discovery_core::RttCache::new(),
            )),
            warren_migrate_handle: None,
            warren_drain_migration_tx: None,
            warren_roster_refresh: None,
            warren_roster_refresh_at: None,
            warren_cache_dir: None,
            warren_refusal_pass: None,
            warren_found_no_exit: false,
            warren_migration_candidates: std::collections::VecDeque::new(),
            warren_node_identities: Default::default(),
            warren_api_url,
            warren_api_transport: None,
            warren_standing: None,
            warren_wallet_activity: crate::warren_wallet_activity::WalletActivity::new(true),
            warren_token_wallet: Default::default(),
            warren_route_kem_trust,
            warren_pinned_exit_pubkeys: mullvad_types::settings::WarrenPinnedExitPubkeys::default(),
            warren_pin_update_tx: None,
            last_warren_location: None,
            // Initial watch value `None` = NAT-PMP disabled. The
            // daemon overrides via [`set_warren_nat_pmp`] when
            // applying the persisted user setting at boot, before
            // the first tunnel starts. `Sender::new` returns a
            // sender whose receivers see the initial value
            // immediately on subscription via `borrow()`.
            nat_pmp_control_tx: tokio::sync::watch::Sender::new(None),
            // Initial watch value `None` = uncapped. The daemon
            // overrides via [`set_warren_max_rate_bps`] when applying
            // the persisted user setting at boot.
            max_rate_control_tx: tokio::sync::watch::Sender::new(None),
            app_routes: crate::warren_app_routes::RoutePlanner::new(),
        })))
    }

    /// The app routing settings the route plan follows. A change reaches
    /// the running tunnel's route sessions without a reconnect.
    pub async fn set_app_routing(&self, settings: mullvad_types::app_routing::AppRoutingSettings) {
        let mut inner = self.0.lock().await;
        inner.app_routes.set_settings(settings);
        inner.replan_app_routes();
    }

    /// The verified directory and the multi-hop shape of the main
    /// connection, which the app exits are resolved against. Called by the
    /// directory updater after each pass.
    pub async fn set_warren_route_directory(
        &self,
        directory: Arc<warren_discovery_core::VerifiedMultiHopDirectory>,
        multi_hop: mullvad_types::settings::WarrenMultiHopSettings,
    ) {
        let mut inner = self.0.lock().await;
        inner.app_routes.set_directory(directory, multi_hop);
        inner.replan_app_routes();
    }

    /// Where the daemon hears how each exit in force is served.
    pub async fn app_route_resolutions(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::warren_app_routes::Resolutions> {
        self.0.lock().await.app_routes.resolutions_rx()
    }

    /// Where every tunnel reports how its route sessions stand, with its
    /// number.
    pub async fn set_app_route_observer(
        &self,
        observer: crate::warren_app_routes::TunnelRouteObserver,
    ) {
        self.0.lock().await.app_routes.observer = Some(observer);
    }

    /// Wire the channel that forwards verify-hook events
    /// (TOFU pin insert, last-seen bump, mismatch, trust, reset) to
    /// the daemon-side settings flush task. Called once at boot;
    /// subsequent calls override the previous sender. Pass `None`
    /// to detach (e.g. in tests).
    pub async fn set_warren_pin_update_tx(
        &self,
        tx: Option<tokio::sync::mpsc::UnboundedSender<WarrenPinUpdate>>,
    ) {
        self.0.lock().await.warren_pin_update_tx = tx;
    }

    /// Wire the switch the credential refresh tasks wait on while no account
    /// is logged in. Called once at boot.
    pub async fn set_warren_wallet_activity(
        &self,
        activity: crate::warren_wallet_activity::WalletActivity,
    ) {
        self.0.lock().await.warren_wallet_activity = activity;
    }

    /// Wire the account standing monitor the credential refresh tasks report
    /// a ban refusal to. Called once at boot.
    pub async fn set_warren_standing_monitor(
        &self,
        monitor: crate::warren_account_standing::StandingMonitor,
    ) {
        self.0.lock().await.warren_standing = Some(monitor);
    }

    /// Starts the refresh of the logged-in wallet's session tokens and port
    /// entitlements, if none runs yet: at boot, once the monitors it reports
    /// to are wired, and at each login, where it ends the refresh of the
    /// wallet logged in before. A connection then finds this hour's
    /// credentials at hand instead of waiting for the round it would have
    /// asked for itself, and the issuers are asked at an hour that says
    /// nothing of when the user connects. Does nothing while no account is
    /// logged in: the wallet loaded then may not be the one that logs in.
    pub async fn stock_credentials(&self) {
        let inner = self.0.lock().await;
        if let (true, Some(api_url), Some(seed)) = (
            inner.warren_wallet_activity.is_active(),
            inner.warren_api_url.as_ref(),
            inner.warren_identity_seed.as_ref(),
        ) {
            inner.warren_token_wallet.of(
                api_url,
                seed,
                inner.warren_standing.as_ref(),
                &inner.warren_route_kem_trust,
                &inner.warren_wallet_activity,
            );
            let _ = crate::warren_port_entitlements::provider_for(
                api_url,
                seed,
                inner.warren_standing.as_ref(),
                &inner.warren_wallet_activity,
            );
        }
    }

    /// Outcome of `trust_new_exit_key` consumed by the
    /// gRPC handler. The detailed variants let the UI surface a
    /// matching error message ("exit not found", "no pin to update").
    pub async fn trust_new_exit_key(
        &self,
        exit_id_hex: &str,
        new_pubkey_hex: &str,
    ) -> TrustNewExitKeyOutcome {
        let mut inner = self.0.lock().await;
        let Some(existing) = inner
            .warren_pinned_exit_pubkeys
            .entries
            .get_mut(exit_id_hex)
        else {
            return TrustNewExitKeyOutcome::ExitNotFound;
        };
        let now_unix = warrenguard_config::unix_now();
        existing.pubkey_hex = new_pubkey_hex.to_owned();
        existing.first_seen_unix = now_unix;
        existing.last_seen_unix = now_unix;
        if let Some(tx) = inner.warren_pin_update_tx.as_ref() {
            let _ = tx.send(WarrenPinUpdate::TrustReplaceKey {
                exit_id_hex: exit_id_hex.to_owned(),
                new_pubkey_hex: new_pubkey_hex.to_owned(),
                now_unix,
            });
        }
        TrustNewExitKeyOutcome::Ok
    }

    /// The shared, hot-swappable BIP39 seed handle backing the SDK-facing
    /// incident-report clients (`warren_sdk_client::SharedWarrenApiClient`).
    /// Returns `None` if Warren mode is off / the BIP39 identity was never
    /// bootstrapped. See `warren_identity_seed`'s field doc for why a seed
    /// handle rather than a `SigningKey` handle.
    pub async fn warren_seed_for_incidents(&self) -> Option<SharedWarrenSeed> {
        self.0.lock().await.warren_identity_seed.clone()
    }

    /// Clear every entry from the in-memory pin table.
    /// Returns the number of entries that were dropped so the gRPC
    /// handler can surface "Cleared N pinned keys" to the UI.
    pub async fn reset_pinned_exit_keys(&self) -> u32 {
        let mut inner = self.0.lock().await;
        let count = inner.warren_pinned_exit_pubkeys.entries.len() as u32;
        inner.warren_pinned_exit_pubkeys.entries.clear();
        if let Some(tx) = inner.warren_pin_update_tx.as_ref() {
            let _ = tx.send(WarrenPinUpdate::ResetAll);
        }
        count
    }

    /// Sets the user's NAT-PMP preference.
    ///
    /// **Live reconfig**: the value is also pushed onto an
    /// internal `tokio::sync::watch` channel. Every active tunnel
    /// holds a receiver clone via
    /// [`WarrenTunnelParameters::nat_pmp_control_rx`]; the
    /// controller task in `talpid-warren-tunnel` reacts by calling
    /// [`NatPmpManager::reconfigure`] (or releasing + dropping the
    /// manager on disable, or spawning a fresh one on enable). The
    /// tunnel stays up the whole time - the user never sees a
    /// connectivity blip when changing the protocol / preferred port
    /// / toggle.
    ///
    /// The stored value (`warren_nat_pmp`) is still updated for the
    /// next reconnect - required so a fresh `produce_warren_tunnel_params`
    /// call picks the same value the live channel currently holds
    /// (the two sources of truth stay coherent).
    ///
    /// Wired from `management_interface.rs::on_set_nat_pmp_settings`
    /// after persisting the setting to `settings.json`.
    pub async fn set_warren_nat_pmp(&self, cfg: Option<NatPmpConfig>) {
        // Before the controller maps anything: a port is in the split
        // tunnel's set by the time the exit can forward to it.
        #[cfg(target_os = "macos")]
        talpid_core::split_tunnel::set_forwarded_ports(&forwarded_ports(cfg.as_ref()));
        let mut inner = self.0.lock().await;
        inner.warren_nat_pmp = cfg.clone();
        // `send` returns Err iff no receivers exist; that's fine -
        // it just means no tunnel is currently up. The next
        // tunnel start will pick up the value via
        // `produce_warren_tunnel_params` → `Receiver::borrow()`.
        let _ = inner.nat_pmp_control_tx.send(cfg);
    }

    /// Force an immediate re-request of every NAT-PMP
    /// mapping on the CURRENT exit. Called right after a drain-driven
    /// gap-free migration, when the refresh loops would otherwise only
    /// re-create the mappings on the new exit at the next `lifetime/2`
    /// renewal (up to ~30 min of dead inbound port). No-op when
    /// port-forwarding is unset or disabled.
    pub async fn remap_warren_nat_pmp_now(&self) {
        let mut inner = self.0.lock().await;
        inner.warren_nat_pmp_remap_epoch += 1;
        let sticky = inner
            .warren_nat_pmp_sticky
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        let Some(cfg) = build_remap_config(
            inner.warren_nat_pmp.as_ref(),
            &sticky,
            inner.warren_nat_pmp_remap_epoch,
        ) else {
            return;
        };
        log::info!("Warren NAT-PMP: immediate re-map after exit migration");
        let _ = inner.nat_pmp_control_tx.send(Some(cfg));
    }

    /// ADR 36: record that `exit_id` (a multi-hop exit) signalled an in-band
    /// maintenance drain, so the multi-hop directory selection excludes it on
    /// the next (drain-triggered) reconnect. Invoked by the drain reactor via
    /// the `on_exit_draining` callback. Idempotent: a re-drain refreshes the
    /// timestamp instead of duplicating the entry.
    pub async fn record_warren_drained_exit(&self, exit_id: [u8; 16]) {
        let now = warren_now_unix_secs();
        let mut inner = self.0.lock().await;
        if let Some(entry) = inner
            .warren_drained_exits
            .iter_mut()
            .find(|(id, _)| *id == exit_id)
        {
            entry.1 = now;
        } else {
            inner.warren_drained_exits.push((exit_id, now));
        }
        // A route session on the draining exit moves to another one.
        inner.replan_app_routes();
    }

    /// ADR 36: snapshot of currently-excluded drained exit ids, pruning
    /// entries older than [`WARREN_DRAINED_EXIT_TTL_SECS`] in place (a
    /// recovered exit is offered again; the long-term authority is the
    /// ambient relay-list refresh marking the exit inactive). Consulted by
    /// the multi-hop directory updater before each circuit selection.
    pub async fn warren_drained_exits_snapshot(&self) -> Vec<[u8; 16]> {
        let now = warren_now_unix_secs();
        let mut inner = self.0.lock().await;
        inner
            .warren_drained_exits
            .retain(|(_, at)| now.saturating_sub(*at) < WARREN_DRAINED_EXIT_TTL_SECS);
        inner
            .warren_drained_exits
            .iter()
            .map(|(id, _)| *id)
            .collect()
    }

    /// Exits a client with no session may not dial, as the contract's judge
    /// of the signed exit list says, for the directory updater's selection.
    pub async fn warren_roster_unavailable_exits(&self) -> Vec<[u8; 16]> {
        self.0
            .lock()
            .await
            .warren_relay_selector
            .as_ref()
            .map(|selector| selector.unavailable_exit_ids(warren_now_unix_secs()))
            .unwrap_or_default()
    }

    /// The seal floor the tunnel's sessions dial under: the post-quantum
    /// hybrid while the quantum-resistant setting is on, else the classical
    /// seal.
    pub async fn warren_seal_floor(&self) -> warrenguard_multihop::KemSuite {
        talpid_warren_tunnel::app_routes::seal_floor(
            self.0
                .lock()
                .await
                .tunnel_options
                .wireguard
                .quantum_resistant
                .enabled(),
        )
    }

    /// Seconds since the signed exit list held was read from the API, `None`
    /// when that is unknown or no list is held.
    pub async fn warren_list_read_age_secs(&self) -> Option<u64> {
        self.0
            .lock()
            .await
            .warren_relay_selector
            .as_ref()
            .and_then(|selector| {
                selector
                    .read()
                    .map(warren_discovery_core::ListRead::age_secs)
            })
    }

    /// Exits that do not count as served for a return to the pin from a
    /// working fallback: those [`Self::warren_roster_unavailable_exits`]
    /// names, and those the judge knows nothing of.
    pub async fn warren_roster_unserved_exits(&self) -> Vec<[u8; 16]> {
        self.0
            .lock()
            .await
            .warren_relay_selector
            .as_ref()
            .map(|selector| selector.unserved_exit_ids(warren_now_unix_secs()))
            .unwrap_or_default()
    }

    /// Snapshot of the client entry-RTT store for the directory
    /// updater's path-aware selection. Empty (neutral: today's exact
    /// weight ordering) until a multi-hop tunnel feeds it.
    pub async fn warren_entry_rtt_snapshot(&self) -> warren_discovery_core::RttCache {
        self.0
            .lock()
            .await
            .warren_entry_rtt
            .lock()
            .map(|cache| cache.clone())
            .unwrap_or_default()
    }

    /// ADR 36 gap-free drain path: wire the request channel into the
    /// directory updater. Called once at daemon boot, right before the
    /// updater is spawned with the receiving half.
    pub async fn set_warren_drain_migration_tx(
        &self,
        tx: Option<crate::warren_multi_hop_directory::DrainMigrationTx>,
    ) {
        self.0.lock().await.warren_drain_migration_tx = tx;
    }

    /// The cache directory the daemon was started with: each tunnel keeps
    /// its session placement and carrier verdicts there.
    pub async fn set_warren_cache_dir(&self, cache_dir: std::path::PathBuf) {
        self.0.lock().await.warren_cache_dir = Some(cache_dir);
    }

    /// The cache directory each tunnel is handed, if the daemon set one: the
    /// carrier diagnostics read the verdicts the tunnel keeps there.
    #[cfg(target_os = "macos")]
    pub async fn warren_cache_dir(&self) -> Option<std::path::PathBuf> {
        self.0.lock().await.warren_cache_dir.clone()
    }

    /// Wires the exit-roster updater's immediate-fetch request. Called once
    /// at daemon boot, after the updater is spawned.
    pub async fn set_warren_roster_refresh(&self, refresh: WarrenRosterRefresh) {
        self.0.lock().await.warren_roster_refresh = Some(refresh);
    }

    /// Whether the roster held names an exit a connect would select now, the
    /// pin policy applied: what a dial needs, without dialling.
    pub async fn warren_selection_has_candidate(&self) -> bool {
        let inner = self.0.lock().await;
        if inner.warren_custom_exit.is_active() {
            return true;
        }
        let (Some(selector), Some(signing_key)) = (
            inner.warren_relay_selector.clone(),
            inner
                .warren_signing_key
                .as_ref()
                .map(|key| key.read().expect("signing-key RwLock poisoned").clone()),
        ) else {
            return false;
        };
        let query = relay_settings_to_warren_query(
            &inner.relay_settings,
            inner.tunnel_options.generic.enable_ipv6,
        );
        let multi_hop = inner.warren_multi_hop.clone();
        if warren_tunnel_params::assemble_for_attempt(
            &selector,
            signing_key.clone(),
            &query,
            0,
            multi_hop.clone(),
            None,
        )
        .is_ok()
        {
            return true;
        }
        // The fallbacks a connect takes when selection finds nothing: a proven
        // exit no drain contradicts, then a circuit outside the pin.
        let now = warren_now_unix_secs();
        let mut drained: Vec<[u8; 16]> = inner
            .warren_drained_exits
            .iter()
            .map(|(id, _)| *id)
            .collect();
        drained.extend(selector.unavailable_exit_ids(now));
        let proven = inner
            .warren_last_good_exit
            .lock()
            .ok()
            .is_some_and(|slot| slot.as_ref().is_some_and(|lg| lg.is_usable(now, &drained)));
        proven
            || (multi_hop.is_some()
                && warren_tunnel_params::assemble_outside_pinned_location(
                    &selector,
                    signing_key,
                    &query,
                    0,
                    multi_hop,
                    None,
                )
                .is_ok())
    }

    /// Whether the last parameter generation failed because selection found
    /// no exit, rather than for a missing login, device or key, or a broken
    /// custom exit, which share its error state.
    pub async fn warren_last_dial_found_no_exit(&self) -> bool {
        self.0.lock().await.warren_found_no_exit
    }

    /// Re-read the signed roster now and resolve once it is live in the
    /// selector. `false` when no updater is wired or the fetch did not
    /// complete; the caller then decides on the roster it already had.
    pub async fn refresh_warren_roster(&self) -> bool {
        let refresh = self.0.lock().await.warren_roster_refresh.clone();
        match refresh {
            Some(refresh) => refresh().await,
            None => false,
        }
    }

    /// ADR 36 gap-free drain path, invoked by the tunnel's drain reactor
    /// with the DRAINING exit id. Records the exit in the avoid-set FIRST
    /// (synchronously here, so the updater's re-selection is guaranteed to
    /// exclude it: the fire-and-forget `on_exit_draining` spawn offers no
    /// such ordering), then asks the directory updater for an immediate
    /// drain pass, and answers with what that pass did.
    pub async fn migrate_off_drained_exit(
        &self,
        exit_id: [u8; 16],
    ) -> talpid_warren_tunnel::WarrenDrainPass {
        self.record_warren_drained_exit(exit_id).await;
        let tx = self.0.lock().await.warren_drain_migration_tx.clone();
        crate::warren_multi_hop_directory::request_drain_migration(
            tx.as_ref(),
            crate::warren_multi_hop_directory::DrainPassCause::ExitDrained,
        )
        .await
    }

    /// ADR 36 dial-refusal path, invoked when the node a dial terminates at
    /// deliberately refuses it (a drained node). The updater records it only
    /// when it names the entry of the two-hop circuit in use and runs an
    /// immediate pass that fronts the SAME exit with another entry: the
    /// refusal is not authenticated, so it never moves the exit, and a
    /// one-hop circuit stays on the supervisor's backoff. `true` = a retarget
    /// onto another entry was dispatched.
    ///
    /// The refusal also fetches the signed roster at once: it is refreshed
    /// hourly while a rollout drains a node in minutes, and its withdrawal of
    /// the node, unlike the refusal, may move the exit. A fetch that was not
    /// answered is asked for again by the next refusal two seconds on. The
    /// re-selection pass runs once per [`REFUSAL_PASS_INTERVAL`]; a refusal
    /// within it gets the answer of the pass that ran, and one that lands
    /// while the pass runs is told a retarget may come, so the tunnel waits
    /// for the next refusal rather than leaving Connected.
    ///
    /// The fetch goes out as the refusal lands, with no random delay: a
    /// delay would lengthen the outage the read is there to end, and whoever
    /// could observe the timing of this read already sees the client's
    /// address.
    pub async fn migrate_off_refused_entry(&self, relay_id: [u8; 16]) -> bool {
        let now = tokio::time::Instant::now();
        let (tx, roster_refresh, pass_ran) = {
            let mut inner = self.0.lock().await;
            let due = refusal_roster_fetch_due(inner.warren_roster_refresh_at);
            if due {
                let failures = inner
                    .warren_roster_refresh_at
                    .filter(|read| read.answered != Some(true))
                    .map_or(0, |read| read.failures);
                inner.warren_roster_refresh_at = Some(RefusalRead {
                    at: now,
                    answered: None,
                    failures,
                    jitter: rand::random::<f64>(),
                });
            }
            let pass_ran = inner
                .warren_refusal_pass
                .filter(|(at, _)| at.elapsed() < REFUSAL_PASS_INTERVAL)
                .map(|(_, retargeted)| retargeted.unwrap_or(true));
            if pass_ran.is_none() {
                inner.warren_refusal_pass = Some((now, None));
            }
            (
                inner.warren_drain_migration_tx.clone(),
                inner.warren_roster_refresh.clone().filter(|_| due),
                pass_ran,
            )
        };
        if let Some(refresh) = roster_refresh {
            let generator = self.clone();
            let fetch = refresh();
            tokio::spawn(async move {
                let answered = fetch.await;
                let mut inner = generator.0.lock().await;
                if let Some(read) = inner.warren_roster_refresh_at.as_mut()
                    && read.at == now
                {
                    read.answered = Some(answered);
                    read.failures = if answered { 0 } else { read.failures + 1 };
                }
            });
        }
        if let Some(retargeted) = pass_ran {
            return retargeted;
        }
        let retargeted = crate::warren_multi_hop_directory::request_drain_migration(
            tx.as_ref(),
            crate::warren_multi_hop_directory::DrainPassCause::EntryRefused(relay_id),
        )
        .await
            == talpid_warren_tunnel::WarrenDrainPass::Migrating;
        self.0.lock().await.warren_refusal_pass = Some((now, Some(retargeted)));
        retargeted
    }

    /// ADR 36 (Option A): store the current tunnel's migrate handle. Wired
    /// from the `warren_register_migrate_handle` params callback, invoked once
    /// at multi-hop tunnel start. A later tunnel overwrites it; the dropped
    /// handle holds no watch receiver, so nothing leaks.
    pub async fn set_warren_migrate_handle(&self, handle: WarrenMigrateHandle) {
        self.0.lock().await.warren_migrate_handle = Some(handle);
    }

    /// ADR 36 (Option A): attempt a GAP-FREE cross-exit migration onto
    /// `target` via the registered migrate handle. `true` when the Connected
    /// tunnel took it (the supervisor make-before-breaks onto the new
    /// circuit, no tunnel rebuild); `false` when no handle is wired, the
    /// tunnel is still connecting, or it is gone, and the caller then falls
    /// back to a break-before-make reconnect.
    pub async fn try_warren_migrate(&self, target: CircuitTarget) -> bool {
        self.0
            .lock()
            .await
            .warren_migrate_handle
            .as_ref()
            .is_some_and(|handle| handle.migrate_to(target))
    }

    /// The circuit the live tunnel carries traffic on, read off the session
    /// its supervisor publishes: `None` while connecting, while the
    /// supervisor redials, after teardown, and before any tunnel started.
    pub async fn warren_circuit_in_use(&self) -> Option<talpid_warren_tunnel::SessionCircuit> {
        self.0
            .lock()
            .await
            .warren_migrate_handle
            .as_ref()
            .and_then(WarrenMigrateHandle::circuit_in_use)
    }

    /// Whether the advanced custom exit carries the tunnel instead of the
    /// circuit the directory updater picks.
    pub async fn warren_custom_exit_active(&self) -> bool {
        self.0.lock().await.warren_custom_exit.is_active()
    }

    /// Stores the ordered same-country alternates to try if
    /// the pre-swap gate rejects the primary migration candidate.
    /// Replaced on every drain-driven re-selection; cleared once a
    /// migration commits (or the ladder is exhausted).
    pub async fn set_warren_migration_candidates(&self, alternates: Vec<MultiHopConfig>) {
        self.0.lock().await.warren_migration_candidates = alternates.into();
    }

    /// Reaction to a pre-swap rejection (the candidate
    /// exit cannot honour every pinned port). Advances the D2 ladder:
    /// migrates onto the next same-country candidate, or cancels the
    /// migration (C2, stay put + C5 signal) when exhausted.
    pub async fn on_warren_pre_swap_rejected(&self) {
        let inner = &mut *self.0.lock().await;
        let handle = inner.warren_migrate_handle.as_ref();
        let mut migrate = |target: CircuitTarget| handle.is_some_and(|h| h.migrate_to(target));
        advance_migration_ladder(
            &mut inner.warren_migration_candidates,
            &mut migrate,
            &inner.warren_status_cache,
        );
    }

    /// Reaction to a COMMITTED overlap migration. Drops
    /// the now-obsolete candidate ladder and re-maps every NAT-PMP rule
    /// on the new exit immediately (auto rules are not covered by the
    /// pre-flight, which only reserves pins).
    pub async fn on_warren_overlap_swapped(&self) {
        self.0.lock().await.warren_migration_candidates.clear();
        self.remap_warren_nat_pmp_now().await;
    }

    /// The pre-swap gate run against a candidate bundle
    /// before the supervisor commits a make-before-break swap. Reads
    /// the LIVE port-forward config (pins only), reserves each pin on
    /// the candidate over the not-yet-published session, and advances
    /// the candidate ladder on rejection. `true` commits the swap.
    pub async fn run_warren_pre_swap_gate(
        &self,
        bundle: std::sync::Arc<talpid_warren_tunnel::MultiHopBundle>,
    ) -> bool {
        use talpid_warren_tunnel::natpmp_preflight;
        let rules = {
            let inner = self.0.lock().await;
            inner
                .warren_nat_pmp
                .as_ref()
                .map(natpmp_preflight::pinned_rules)
                .unwrap_or_default()
        };
        if rules.is_empty() {
            return true;
        }
        // The source IP of the pre-flight datagrams is the inner IP the
        // CANDIDATE assigned (post-Setup); without it a pin cannot be
        // verified, so the gate fails safe (C2: do not migrate).
        let src = bundle.primary().assigned_ipv4();
        if src.is_none() {
            log::warn!(
                "Warren pre-swap: candidate assigned no inner IPv4; \
                 cannot verify pinned port(s), aborting the swap"
            );
        }
        let transport = natpmp_preflight::BundlePreflightTransport::new(bundle);
        let allowed = natpmp_preflight::pre_swap_gate(&transport, src, &rules).await;
        if !allowed {
            self.on_warren_pre_swap_rejected().await;
        }
        allowed
    }

    /// Hot-swaps the Warren relay selector with a freshly fetched +
    /// signature-verified list (from `warren_relay_list_updater`). The
    /// next `produce_warren_tunnel_params` (i.e. the next tunnel connect
    /// or reconnect) selects from the new list; an in-progress tunnel is
    /// left untouched. Mirrors the runtime-mutation pattern of
    /// [`Self::set_warren_nat_pmp`].
    ///
    /// The selector is judged over the multihop directory held, if any, and
    /// the one installed is returned.
    pub async fn set_warren_relay_selector(
        &self,
        selector: DaemonWarrenRelaySelector,
    ) -> DaemonWarrenRelaySelector {
        let mut inner = self.0.lock().await;
        let held = inner
            .warren_relay_selector
            .as_ref()
            .and_then(|held| held.directory().cloned());
        let selector = match held {
            Some(directory) => selector.with_directory(directory),
            None => selector,
        };
        inner.warren_relay_selector = Some(selector.clone());
        selector
    }

    /// The exits the signed multihop directory names, the fleet the signed
    /// exit list is judged over from now on: an exit the directory names and
    /// the list no longer carries is judged with it.
    pub async fn set_warren_directory_exits(
        &self,
        exits: Arc<[crate::warren_relay_selector::DirectoryExit]>,
    ) {
        let mut inner = self.0.lock().await;
        if let Some(selector) = inner.warren_relay_selector.take() {
            inner.warren_relay_selector =
                Some(if selector.directory().is_some_and(|held| *held == exits) {
                    selector
                } else {
                    selector.with_directory(exits)
                });
        }
    }

    /// The node identities of the verified directory the directory updater
    /// adopted ([`talpid_warren_tunnel::app_routes::node_identity`]): the
    /// next call to [`Self::produce_warren_tunnel_params`] hands them to the
    /// tunnel, whose every dial asks a node they name for its proof.
    pub async fn set_warren_node_identities(
        &self,
        identities: talpid_warren_tunnel::app_routes::node_identity::NodeIdentities,
    ) {
        self.0.lock().await.warren_node_identities = identities;
    }

    /// Sets the user's DAITA v2 preference. Mirrors Mullvad
    /// upstream's `wireguard.daita.enabled`. The next call to
    /// [`Self::produce_warren_tunnel_params`] forwards the flag onto
    /// `WarrenTunnelParameters.enable_daita`. In-flight tunnels keep
    /// their current setting until the daemon reconnects.
    ///
    /// Wired from the daemon's `on_set_daita_enabled` /
    /// `on_set_daita_settings` handlers (single UI surface drives
    /// both WireGuard upstream + Quinn Warren backends) and from the
    /// daemon boot routine (initial snapshot of the persisted value).
    pub async fn set_warren_enable_daita(&self, enabled: bool) {
        self.0.lock().await.warren_enable_daita = enabled;
    }

    /// Sets the user's parallel QUIC connection preference
    /// (`Settings::warren_n_connections`). `None` = compiled default.
    /// The next call to [`Self::produce_warren_tunnel_params`] resolves
    /// it (env var override included) onto
    /// `WarrenTunnelParameters::n_connections`. In-flight tunnels keep
    /// their current count until the daemon reconnects.
    ///
    /// Wired from the daemon's `on_set_warren_n_connections` handler
    /// and from the daemon boot routine (initial snapshot of the
    /// persisted value). Mirrors the runtime-mutation pattern of
    /// [`Self::set_warren_enable_daita`].
    pub async fn set_warren_n_connections(&self, n: Option<u8>) {
        self.0.lock().await.warren_n_connections = n;
    }

    /// Sets the user's client-side bandwidth ceiling (bits per second,
    /// `None` = unlimited) and fans it out to every live tunnel over
    /// the internal watch channel, so the cap applies without a
    /// reconnect. Fresh tunnels read the current value at start via
    /// the receiver handed out by `produce_warren_tunnel_params`.
    pub async fn set_warren_max_rate_bps(&self, bps: Option<u64>) {
        let inner = self.0.lock().await;
        // `send` errs iff no receivers exist (no tunnel up), which is
        // fine: the next tunnel start reads the value via `borrow()`.
        let _ = inner.max_rate_control_tx.send(bps);
    }

    /// Sets the advanced "custom exit" override. When the stored value
    /// `is_active()` the next tunnel (re)connect dials the hand-entered
    /// exit instead of a roster-selected one. Wired from
    /// `on_set_warren_custom_exit` (live edit from the advanced UI form)
    /// and from the daemon boot routine (initial snapshot of the
    /// persisted setting). Mirrors [`Self::set_warren_n_connections`].
    pub async fn set_warren_custom_exit(
        &self,
        custom: mullvad_types::settings::WarrenCustomExitSettings,
    ) {
        let mut inner = self.0.lock().await;
        inner.warren_custom_exit = custom;
        inner.replan_app_routes();
    }

    /// Sets the user's Warren multi-hop config. `Some(cfg)`
    /// turns the next tunnel (re)connect into a two-relay HPKE
    /// multi-hop path; `None` keeps it single-hop. The signed
    /// descriptor pair in `cfg` is loaded from
    /// `<settings_dir>/warren-multihop.json` by the daemon's settings
    /// handler when the UI toggle flips on. In-flight tunnels keep
    /// their current mode until the daemon reconnects.
    ///
    /// Wired from `on_set_warren_multi_hop_settings` (live toggle) and
    /// from the daemon boot routine (initial snapshot of the persisted
    /// value). Mirrors the runtime-mutation pattern of
    /// [`Self::set_warren_enable_daita`].
    pub async fn set_warren_multi_hop(&self, cfg: Option<MultiHopConfig>) {
        let mut inner = self.0.lock().await;
        inner.warren_multi_hop = cfg;
        // An app whose exit the main circuit now matches rides the main
        // session, and one it left needs a route of its own.
        inner.replan_app_routes();
    }

    /// The circuit the next tunnel start would use.
    #[cfg(test)]
    pub(crate) async fn warren_multi_hop(&self) -> Option<MultiHopConfig> {
        self.0.lock().await.warren_multi_hop.clone()
    }

    /// Returns the current NAT-PMP preference, primarily for the
    /// gRPC `GetNatPmpSettings` handler. `None` means port-forwarding
    /// is disabled (the daemon never spawns a refresh loop).
    #[expect(
        dead_code,
        reason = "Read accessor for the NAT-PMP setting, retained for symmetry with set_warren_nat_pmp and for future health-check / diagnostic gRPC surfaces; the live status surface (NatPmpStatusUpdates) reads the WarrenStatusCache instead."
    )]
    pub async fn get_warren_nat_pmp(&self) -> Option<NatPmpConfig> {
        self.0.lock().await.warren_nat_pmp.clone()
    }

    /// Assembles a [`WarrenTunnelParameters`] for the
    /// `retry_attempt` attempt, from the stored Warren artifacts.
    /// Warren is the only mode, so the state machine always uses this
    /// path.
    ///
    /// # Errors
    ///
    /// - [`Error::WarrenSelectorMissing`] if the Warren selector was
    ///   not configured at boot.
    /// - [`Error::WarrenSigningKeyMissing`] if the BIP39 signing key
    ///   could not be loaded.
    /// - [`Error::WarrenAssemble`] if the selection itself fails
    ///   (no matching relay).
    pub async fn produce_warren_tunnel_params(
        &self,
        retry_attempt: u32,
    ) -> Result<WarrenTunnelParameters, Error> {
        let mut inner = self.0.lock().await;
        let selector = inner
            .warren_relay_selector
            .as_ref()
            .ok_or(Error::WarrenSelectorMissing)?
            .clone();
        // Read the LIVE key at connect time so a create/restore/logout
        // that swapped the shared handle is reflected in this tunnel.
        let signing_key = inner
            .warren_signing_key
            .as_ref()
            .ok_or(Error::WarrenSigningKeyMissing)?
            .read()
            .expect("signing-key RwLock poisoned")
            .clone();
        let multi_hop = inner.warren_multi_hop.clone();
        // Apply the "follow the port" override: re-suggest the last-granted
        // external port to this (possibly new) exit so an auto-mode forward
        // keeps a stable public port across a server change. No-op when the
        // sticky map is empty (first connect) or the rule is an explicit pin.
        let nat_pmp = inner.warren_nat_pmp.as_ref().map(|cfg| {
            cfg.with_sticky_ports(
                &inner
                    .warren_nat_pmp_sticky
                    .lock()
                    .expect("warren nat-pmp sticky mutex poisoned"),
            )
        });
        let enable_daita = inner.warren_enable_daita;
        let require_pq = inner.tunnel_options.wireguard.quantum_resistant.enabled();
        let node_identities = inner.warren_node_identities.clone();
        let n_connections_setting = inner.warren_n_connections;
        // IPv6 dual-stack opt-in (Mullvad `tunnel_options.generic.enable_ipv6`,
        // default false). Forwarded onto `params.features` post-assemble
        // (single-hop only). When off, the exit allocates no v6 and the
        // firewall blocks native IPv6 - no leak. It also filters the server
        // list to exits that attest v6 egress (require_ipv6_egress).
        let enable_ipv6 = inner.tunnel_options.generic.enable_ipv6;
        // The query filters the list by location AND by endpoint family:
        // "Device IP version" -> IpAvailability, "In-tunnel IPv6" ->
        // require_ipv6_egress.
        let query = relay_settings_to_warren_query(&inner.relay_settings, enable_ipv6);
        // Multi-exit failover: when this is a retry and we
        // remember which exit was used on the failed attempt, ask the
        // selector to skip it. The failover selector falls back to
        // any same-country alternative first, then global. On the
        // first attempt after boot (`retry_attempt == 0` or no
        // last-pubkey memo) we use the normal weighted selector.
        // Advanced "custom exit" override: when active it short-circuits
        // the whole roster path (no selection, no failover, no multi-hop).
        // Read once here so the failover gate and the TOFU-skip below see
        // a consistent value within this call.
        let custom_exit = inner.warren_custom_exit.clone();
        let last_pubkey = inner.warren_last_exit_pubkey;
        // Cloned before the assemble consumes them, so the last-known-good
        // fallback below can rebuild parameters without re-running selection.
        let fallback_inputs = (signing_key.clone(), multi_hop.clone(), nat_pmp.clone());
        let last_good_slot = Arc::clone(&inner.warren_last_good_exit);
        // A proven exit may outrank what the signed list does not say, never
        // what the contract's judge of it withdraws: in-band drains and the
        // exits it withdraws (an exit the directory names and a list showing
        // most of the fleet fresh dropped among them) both veto it.
        let mut drained_now = inner
            .warren_drained_exits
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        drained_now.extend(selector.unavailable_exit_ids(warren_now_unix_secs()));
        // A custom exit never enters the failover pool: there is only the
        // one hand-entered node, so retrying it is correct, not a failover.
        let is_failover = !custom_exit.is_active() && retry_attempt > 0 && last_pubkey.is_some();
        let assemble_result = if custom_exit.is_active() {
            // No address in the log: it is readable by every account.
            log::info!("Warren: custom-exit override active; bypassing roster selection");
            warren_tunnel_params::assemble_custom(
                &custom_exit,
                nat_pmp,
                talpid_warren_tunnel::app_routes::seal_floor(require_pq),
            )
        } else if let Some(excluded) = last_pubkey.filter(|_| is_failover) {
            warren_tunnel_params::assemble_failover_for_attempt(
                &selector,
                signing_key,
                &query,
                retry_attempt,
                excluded,
                multi_hop,
                nat_pmp,
            )
        } else {
            warren_tunnel_params::assemble_for_attempt(
                &selector,
                signing_key,
                &query,
                retry_attempt,
                multi_hop,
                nat_pmp,
            )
        };
        // Ground truth outranks the roster when the roster has nothing left.
        // `NoRelayMatch` means selection found no candidate, which is a claim
        // about a LIST, not about the network. If this client proved an exit
        // alive moments ago and no drain directive contradicts it, redial that
        // exit instead of failing into the blocking error state, where the
        // kill switch takes the whole host down and every recovery fetch runs
        // through the fence it needs to cross (2026-08-29).
        //
        // With no proof either, the selection widens past the location pin, but
        // only when a multi-hop circuit carries the tunnel: the circuit is what
        // is dialed, and the directory updater already decides from the signed
        // roster whether it may leave the pin, and brings it back. Without a
        // circuit, widening here would move where traffic leaves on no evidence
        // at all.
        let mut params = match assemble_result {
            Ok(params) => params,
            Err(e) => {
                let usable = last_good_slot.lock().ok().and_then(|slot| {
                    slot.as_ref()
                        .filter(|lg| lg.is_usable(warren_now_unix_secs(), &drained_now))
                        .cloned()
                });
                let (key, multi_hop, nat_pmp) = fallback_inputs;
                let widen_key = key.clone();
                let widen_multi_hop = multi_hop.clone();
                let widen_nat_pmp = nat_pmp.clone();
                let circuit_country = multi_hop.as_ref().map(|mh| mh.exit_country.clone());
                let (selector_ref, query_ref) = (&selector, &query);
                let widen = circuit_country.map(|circuit_country| {
                    move || {
                        let widened = warren_tunnel_params::assemble_outside_pinned_location(
                            selector_ref,
                            widen_key,
                            query_ref,
                            retry_attempt,
                            widen_multi_hop,
                            widen_nat_pmp,
                        )?;
                        log::warn!(
                            "Warren: no usable exit in the pinned location; the circuit dials \
                             {circuit_country:?} until one returns rather than failing closed",
                        );
                        Ok(widened)
                    }
                });
                warren_tunnel_params::recover_from_no_candidate(
                    e,
                    usable,
                    |last_good| {
                        log::warn!(
                            "Warren: no exit matched the current roster, but this client proved \
                             {}/{} alive {}s ago; redialing it rather than failing closed (a \
                             roster that lost an exit must not wall a user who can reach it)",
                            last_good.country_code,
                            last_good.city,
                            warren_now_unix_secs().saturating_sub(last_good.proven_at_unix),
                        );
                        warren_tunnel_params::assemble_from_last_good(
                            last_good, key, multi_hop, nat_pmp,
                        )
                    },
                    widen,
                )?
            }
        };
        params.cache_dir = inner.warren_cache_dir.clone();
        // v7 anonymous admission: when the daemon has an API
        // URL and a real wallet seed, present Privacy Pass tokens so the exit
        // admits without learning the account pubkey. The main session is
        // tokens-only (talpid-warren-tunnel `MAIN_SESSION_ADMISSION`): on token
        // exhaustion or a logged-out wallet it does not come up, and the state
        // machine retries once the refresh refills the store.
        if let (Some(api_url), Some(seed)) = (
            inner.warren_api_url.as_ref(),
            inner.warren_identity_seed.as_ref(),
        ) {
            // Route admission by anchor rides the same
            // wallet's token directory: with per-app routes, the main session
            // anchors and its routes need no token each where it is offered,
            // under a key one of the daemon's pinned server keys signed.
            let route_kem_trust = &inner.warren_route_kem_trust;
            let activity = &inner.warren_wallet_activity;
            let wallet = inner.warren_token_wallet.of(
                api_url,
                seed,
                inner.warren_standing.as_ref(),
                route_kem_trust,
                activity,
            );
            params.session_tokens = Some(wallet.session_tokens());
            params.route_admission = Some(wallet.route_admission(route_kem_trust));
            params.credentials = Some(wallet.credentials());
            // Port entitlements ride the same wallet and the same coarse
            // refresh. The exit refuses a Map request without one, so a
            // wallet without this provider forwards no port.
            params.port_entitlement_provider = Some(crate::warren_port_entitlements::provider_for(
                api_url,
                seed,
                inner.warren_standing.as_ref(),
                activity,
            ));
        }
        // TOFU pubkey-pinning verify hook,
        // active on both the single-hop and the multi-hop paths.
        //
        // Pin key: the 16-byte stable `exit_id`. A
        // legitimate Ed25519 rotation under the same `exit_id` flags
        // as a mismatch (pinned pubkey diverges from the observed
        // one); a wholesale new exit deployment surfaces as a fresh
        // `exit_id` and gets a clean TOFU pin.
        //
        // Pin value: the Ed25519 TLS RPK identity of the exit.
        //  - Single-hop: `params.exit_addr.id` (the TLS RPK observed
        //    on the wire of the direct QUIC handshake).
        //  - Multi-hop: `params.multi_hop.exit.exit_ed25519_pubkey`
        //    (the TLS RPK the relay forwards QUIC to; verified
        //    against the operationally-signed exit descriptor). The
        //    `exit_id` comes from the same descriptor so a single
        //    table covers both paths.
        //
        // Doctrine: pin by exit-only (not by entry+exit
        // tuple) - entry rotation is operator-authorised and the
        // entry pubkey only secures the cleartext header, not the
        // payload encryption. Adversarial entry swap is a low-severity
        // event compared to exit substitution.
        // On the multi-hop path, the
        // `params.country_code/city` carries the SELECTION-side relay
        // location (the single-hop fallback assembly), which can be
        // unrelated to the multi-hop exit. Resolve the forensic
        // snapshot from the signed relay list using
        // `multi_hop.exit.exit_id`. Falls back to empty strings if
        // the relay list has no matching entry (descriptor
        // out-of-band of the cached relays.json).
        let (exit_id_hex, label_exit_id, observed_pubkey_hex, country_code, city) =
            if let Some(multi_hop) = params.multi_hop.as_ref() {
                let exit_id = talpid_warren_tunnel::RelayExitId::from_bytes(
                    *multi_hop.exit.exit_id.as_bytes(),
                );
                // Prefer the exit hop's geo carried from the signed+attested
                // directory `NodeEntry` (`assemble`): it is authoritative and
                // works for exit-only nodes, which are absent from the
                // single-hop relay list and whose egress IP is redacted. Fall
                // back to the single-hop relay-list lookup only for the manual
                // config path (which carries no directory geo).
                let (mh_country, mh_city) = if !multi_hop.exit_country.is_empty() {
                    (multi_hop.exit_country.clone(), multi_hop.exit_city.clone())
                } else {
                    inner
                        .warren_relay_selector
                        .as_ref()
                        .and_then(|sel| sel.relay_by_exit_id(&exit_id))
                        .map(|r| {
                            (
                                r.location().country_code().to_owned(),
                                r.location().city().to_owned(),
                            )
                        })
                        .unwrap_or_default()
                };
                (
                    exit_id.to_hex(),
                    exit_id,
                    hex::encode(multi_hop.exit.exit_ed25519_pubkey),
                    mh_country,
                    mh_city,
                )
            } else {
                (
                    params.exit_id.to_hex(),
                    params.exit_id,
                    hex::encode(params.exit_addr.id.as_bytes()),
                    params.country_code.clone(),
                    params.city.clone(),
                )
            };
        // TOFU pubkey pinning is skipped for a custom exit: typing the key
        // out of band IS the pin, and a synthetic exit_id would raise a
        // spurious mismatch when the user rotates their own node's key.
        // Roster-selected exits still go through the pin gate.
        if !custom_exit.is_active() {
            let now_unix = warrenguard_config::unix_now();
            let pin_outcome = self::warren_pin_verify(
                &mut inner.warren_pinned_exit_pubkeys,
                &exit_id_hex,
                &observed_pubkey_hex,
                &country_code,
                &city,
                now_unix,
            );
            match pin_outcome {
                WarrenPinOutcome::Mismatch { pinned } => {
                    // Fire-and-forget on the channel so the daemon
                    // consumer can route the event to the UI through
                    // the WarrenStatusCache. The channel may be
                    // unsubscribed when no consumer is attached; the
                    // security gate works regardless.
                    if let Some(tx) = inner.warren_pin_update_tx.as_ref() {
                        let _ = tx.send(WarrenPinUpdate::Mismatch {
                            exit_id_hex: exit_id_hex.clone(),
                            pinned_pubkey_hex: pinned.clone(),
                            observed_pubkey_hex: observed_pubkey_hex.clone(),
                            // Forensic context
                            // resolved above (`country_code` / `city`
                            // locals). Single-hop carries the
                            // selection-side location; multi-hop
                            // resolves the descriptor's `exit_id`
                            // against the signed relay list so the
                            // pair maps to the operator-curated geo.
                            country_code: country_code.clone(),
                            city: city.clone(),
                        });
                    }
                    return Err(Error::WarrenPubkeyPinMismatch {
                        exit_id_hex,
                        pinned,
                        observed: observed_pubkey_hex,
                    });
                }
                WarrenPinOutcome::FirstSeen => {
                    log::info!("warren: TOFU pin established for exit_id={exit_id_hex}");
                    if let Some(tx) = inner.warren_pin_update_tx.as_ref() {
                        let _ = tx.send(WarrenPinUpdate::PinNewExit {
                            exit_id_hex,
                            // Clone so the surrounding scope can still
                            // use the original strings to populate
                            // `inner.last_warren_location` after the
                            // pin-update fan-out completes.
                            pubkey_hex: observed_pubkey_hex.clone(),
                            // Forensic
                            // context resolved above
                            // (`country_code` / `city` locals).
                            // Single-hop carries the
                            // selection-side location; multi-hop
                            // resolves the descriptor's `exit_id`
                            // against the signed relay list so the
                            // pair maps to the operator-curated geo.
                            country_code: country_code.clone(),
                            city: city.clone(),
                            now_unix,
                        });
                    }
                }
                WarrenPinOutcome::Match => {
                    if let Some(tx) = inner.warren_pin_update_tx.as_ref() {
                        let _ = tx.send(WarrenPinUpdate::BumpLastSeen {
                            exit_id_hex,
                            now_unix,
                        });
                    }
                }
            }
        }
        // Bump the failover counter as soon as the failover
        // assembly succeeds (a fresh exit was picked, distinct from
        // the memoized one). The UI toast layer observes increments
        // via the watch channel and surfaces "Switched to <country>"
        // for ~5 seconds. The reconnect counter is updated separately
        // on a successful reconnect by the multi-hop supervisor.
        //
        // Post a fire-and-forget exit-down report to
        // `warren-api` so the operator can correlate persistent
        // outages through `GET /v1/admin/exits/health`. The report
        // is forensically anonymous (cf. `incidents.rs` privacy
        // section): the server does not log who reported. If the
        // POST fails (network down, server outage), the failover
        // path is NOT affected - we just lose one telemetry point.
        //
        // The report rides a local token bucket: a client flapping in
        // a failover loop would otherwise report every lap and flood
        // the operator feed with copies of its own outage, drowning
        // the signal a real exit outage produces.
        if is_failover {
            inner.warren_status_cache.record_failover();
            let report_allowed = inner
                .warren_exit_down_budget
                .try_acquire(std::time::Instant::now());
            if !report_allowed {
                log::debug!("exit-down report suppressed by the local budget (telemetry only)");
            }
            if let (true, Some(api_url), Some(seed), Some(excluded)) = (
                report_allowed,
                inner.warren_api_url.clone(),
                inner.warren_identity_seed.clone(),
                last_pubkey,
            ) {
                tokio::spawn(async move {
                    let client =
                        crate::warren_sdk_client::SharedWarrenApiClient::new(api_url, seed);
                    let hex_pubkey = hex::encode(excluded.as_bytes());
                    let exit_pubkey_hex = match warren_api::PubkeyHex::try_from(hex_pubkey.as_str())
                    {
                        Ok(v) => v,
                        Err(e) => {
                            // no-log: an exit's published key, from the public exit list
                            log::debug!(
                                "exit-down report suppressed: failed to wrap pubkey \
                                     {hex_pubkey} into PubkeyHex ({e})"
                            );
                            return;
                        }
                    };
                    let req = warren_api::IncidentExitDownRequest {
                        exit_pubkey_hex,
                        // We do not know the precise failure cause
                        // from this call site (the tunnel-state
                        // machine only tells us "the previous attempt
                        // failed"). `HandshakeFail` is the closest
                        // semantic match since exit-down typically
                        // surfaces as a pre-tunnel exchange failure.
                        reason_code: warren_api::IncidentReason::HandshakeFail,
                        ts_unix: warrenguard_config::unix_now(),
                    };
                    if let Err(e) = client.report_exit_down(&req).await {
                        log::debug!(
                            "exit-down report best-effort POST failed: {e} (telemetry only, \
                             does not affect failover path)"
                        );
                    }
                });
            }
        }
        // Memo the freshly-picked exit pubkey so the next retry can
        // exclude it (failover loop). The pubkey lives in
        // `WarrenExitAddr::id`.
        inner.warren_last_exit_pubkey = Some(params.exit_addr.id);
        // Forward the DAITA opt-in onto the params. The flag is
        // driven by Mullvad upstream's `wireguard.daita.enabled` toggle
        // so the user surface stays a single switch even though the
        // wire path differs (Quinn + warrenguard-wire v3 here vs
        // WireGuard + maybenot-ffi in the upstream backend).
        params.enable_daita = enable_daita;
        // The quantum-resistant tunnel setting requires the post-quantum seal:
        // an exit offering no signed ML-KEM key fails the dial instead of
        // sealing classically.
        params.require_pq = require_pq;
        // A node the verified `/v3` directory names with a composite identity
        // proves it in band on every dial of this tunnel.
        params.node_identities = node_identities;
        // Resolve the parallel-connection count (env var override >
        // persisted setting > compiled default). Mirrors the
        // post-assemble wiring of `enable_daita`.
        params.n_connections = warren_tunnel_params::resolve_n_connections(n_connections_setting);
        // Forward the IPv6 opt-in onto the Setup-frame features bitmask,
        // but only when the selected exit attests working IPv6 egress.
        // A v4-only exit that receives the IPV6 feature allocates an
        // in-tunnel v6 the client routes ::/0 into, yet cannot egress
        // it: every v6 packet is silently dropped. Gating here connects
        // such an exit v4-only; the
        // firewall keeps native v6 blocked (no leak, no blackhole).
        // The capability is derived per-node from the v6 list's
        // per-endpoint egress flags (`WarrenRelay::egress_v6`); resolve it
        // for the exit we are
        // about to dial (multi-hop via the descriptor's exit_id,
        // single-hop via `params.exit_id`). Unknown exit (descriptor
        // out-of-band of the cached list) => treat as no egress, the
        // safe direction. Mirrors the post-assemble wiring of
        // `enable_daita`.
        let exit_attests_ipv6_egress = inner
            .warren_relay_selector
            .as_ref()
            .and_then(|sel| {
                let exit_id = params.multi_hop.as_ref().map_or(params.exit_id, |mh| {
                    talpid_warren_tunnel::RelayExitId::from_bytes(*mh.exit.exit_id.as_bytes())
                });
                sel.relay_by_exit_id(&exit_id)
            })
            .is_some_and(warren_discovery_core::WarrenRelay::egress_v6);
        if enable_ipv6 && !exit_attests_ipv6_egress {
            log::info!(
                "Warren: IPv6 is enabled but the selected exit does not attest IPv6 \
                 egress; connecting IPv4-only to avoid blackholing in-tunnel IPv6"
            );
        }
        let negotiate_ipv6 =
            warren_tunnel_params::negotiate_in_tunnel_ipv6(enable_ipv6, exit_attests_ipv6_egress);
        params.features = warren_tunnel_params::features_for(negotiate_ipv6);
        // Wire the multi-hop reconnect observer that bumps the
        // daemon-side WarrenStatusCache so the Electron UI
        // `reconnect_count` row advances on every successful reconnect.
        let cache = inner.warren_status_cache.clone();
        params.on_reconnect = Some(Arc::new(move || cache.record_reconnect()));
        // Feed the client entry-RTT store from the supervisor's lifecycle
        // samples (session publish + close), keyed by the DIALED relay's
        // Ed25519 pubkey: the client-measured half of the shared
        // path-aware selection the directory updater snapshots. Sync and
        // lock-brief.
        let rtt_store = inner.warren_entry_rtt.clone();
        // Stamp the last-known-good exit from the same observer. An RTT
        // sample exists only because packets came back, so it is a direct
        // proof of life for the exit we are dialing right now, which is
        // exactly the evidence the roster cannot contradict. Built here (the
        // params are final) and refreshed on every sample, so the stored
        // proof always carries the age of the most recent one.
        let last_good_store = Arc::clone(&inner.warren_last_good_exit);
        let proven = warren_tunnel_params::LastGoodExit {
            exit_addr: params.exit_addr.clone(),
            exit_id: params.exit_id,
            country_code: params.country_code.clone(),
            city: params.city.clone(),
            alpn_protocols: params.alpn_protocols.clone(),
            proven_at_unix: 0,
        };
        params.on_path_rtt = Some(Arc::new(move |relay_pubkey: [u8; 32], rtt_ms: u32| {
            let now = warren_now_unix_secs();
            if let Ok(mut cache) = rtt_store.lock() {
                cache.record(relay_pubkey, rtt_ms, now);
            }
            if let Ok(mut slot) = last_good_store.lock() {
                let mut fresh = proven.clone();
                fresh.proven_at_unix = now;
                *slot = Some(fresh);
            }
        }));
        // ADR 36: wire the drain avoid-set callback. When the multi-hop drain
        // reactor reports a draining exit, record it so the next reconnect's
        // directory selection excludes it (`warren_drained_exits_snapshot`).
        // Harmless on single-hop (no reactor consumes the drain channel). The
        // closure is sync (`Fn`), so it hops onto the runtime to run the async
        // record; the reactor invokes it from a tokio task, so a runtime is live.
        let drain_gen = self.clone();
        params.on_exit_draining = Some(Arc::new(move |exit_id: [u8; 16]| {
            let g = drain_gen.clone();
            tokio::spawn(async move {
                g.record_warren_drained_exit(exit_id).await;
            });
        }));
        // ADR 36 (Option A): register this tunnel's migrate handle so the
        // directory updater can swap the supervisor onto a non-drained exit
        // GAP-FREE on a drain-driven re-selection. Sync closure hops onto the
        // runtime to store the handle (the tunnel start path runs in a tokio
        // task, so a runtime is live). Harmless on single-hop (no supervisor).
        let migrate_gen = self.clone();
        params.warren_register_migrate_handle =
            Some(Arc::new(move |handle: WarrenMigrateHandle| {
                let g = migrate_gen.clone();
                tokio::spawn(async move {
                    g.set_warren_migrate_handle(handle).await;
                });
            }));
        // ADR 36 gap-free drain path: the drain reactor invokes this hook
        // with the draining exit id (after its jitter) instead of rebuilding
        // outright. The avoid-set record + directory-updater drain pass +
        // supervisor migrate all happen behind `migrate_off_drained_exit`;
        // a `false` outcome sends the reactor to its escalate fallback.
        let drain_migrate_gen = self.clone();
        params.warren_drain_migrate = Some(Arc::new(move |exit_id: [u8; 16]| {
            let g = drain_migrate_gen.clone();
            Box::pin(async move { g.migrate_off_drained_exit(exit_id).await })
        }));
        // The in-tunnel egress probe publishes its
        // verdict edges here; the cache flag drives the gRPC
        // `exit_egress_dead` field and the UI's exit-not-forwarding
        // banner. A fresh tunnel starts with a clean verdict (the
        // daemon also clears it whenever the tunnel leaves Connected).
        let egress_cache = inner.warren_status_cache.clone();
        egress_cache.set_exit_egress_dead(false);
        params.on_egress_verdict = Some(Arc::new(move |dead: bool| {
            egress_cache.set_exit_egress_dead(dead);
        }));
        // ADR 36 dial-refusal path: a drained node deliberately refuses
        // the dial itself (CONNECTION_REFUSED or a drain close from the node
        // the connection terminates at), which the in-band drain reactor
        // never sees (no session exists yet). The refusal is unauthenticated,
        // so it may only move a two-hop circuit to another entry for the same
        // exit; the sealed drain advisory above is what moves an exit.
        let dial_refused_gen = self.clone();
        params.warren_dial_refused = Some(Arc::new(
            move |refused: talpid_warren_tunnel::WarrenRefusedEntry| {
                let g = dial_refused_gen.clone();
                Box::pin(async move { g.migrate_off_refused_entry(refused.0).await })
            },
        ));
        // Pre-swap NAT-PMP reservation gate + post-swap
        // re-map observer, behind the explicit activation knob (the
        // fields stay `None` by default: identical pre-Lot-3 behavior;
        // the guard is enabled by env at the validation rollout).
        if preswap_guard_enabled() {
            log::info!(
                "Warren: pre-swap port guard ENABLED ({PRESWAP_PORT_GUARD_ENV}=1); \
                 maintenance migrations reserve pinned ports before committing"
            );
            let gate_gen = self.clone();
            params.warren_pre_swap_check = Some(Arc::new(move |bundle| {
                let g = gate_gen.clone();
                Box::pin(async move { g.run_warren_pre_swap_gate(bundle).await })
            }));
            let swapped_gen = self.clone();
            params.warren_on_overlap_swapped = Some(Arc::new(move |_target: &CircuitTarget| {
                let g = swapped_gen.clone();
                tokio::spawn(async move {
                    g.on_warren_overlap_swapped().await;
                });
            }));
        }
        // Wire the NAT-PMP observer that forwards every event from the
        // refresh loop into the same WarrenStatusCache. The cache
        // updates drive the gRPC `NatPmpStatusUpdates` stream the UI
        // subscribes to. If `params.nat_pmp` is `None` or disabled,
        // `talpid-warren-tunnel` short-circuits the manager spawn and
        // ALWAYS wire the observer + control receiver, regardless of
        // the initial `cfg.enabled`. The live-reconfig controller
        // task ([`run_nat_pmp_controller`] in talpid-warren-tunnel)
        // needs both to be present at tunnel start so it can react
        // to a later `set_warren_nat_pmp(Some(cfg)) where cfg.enabled
        // == true` push without requiring a tunnel reconnect.
        //
        // Previously we gated this on `cfg.enabled` - which meant
        // that a user starting the tunnel with NAT-PMP off and then
        // toggling it on saw NO controller spawned (observer was
        // None → `spawn_nat_pmp_runtime` short-circuited → no
        // refresh loop ever fired → UI stuck on "inactive,
        // disconnect and reconnect"). Always-wired closes that gap.
        {
            let cache_for_nat_pmp = inner.warren_status_cache.clone();
            let sticky = inner.warren_nat_pmp_sticky.clone();
            let observer: NatPmpMappingObserver = Arc::new(move |id, event| match event {
                talpid_warren_tunnel::NatPmpRuleEvent::Engine(event) => {
                    // Remember the granted external port per rule so the next
                    // exit is asked for the SAME port (the port follows the
                    // client across a server change).
                    record_granted_external_port(&sticky, id, &event);
                    // The exit forwards an auto rule to its granted port.
                    #[cfg(target_os = "macos")]
                    for (protocol, port) in granted_auto_ports(id, &event) {
                        talpid_core::split_tunnel::grant_forwarded_port(protocol, port);
                    }
                    if let Some(line) = nat_pmp_event_line(id, &event) {
                        log::info!("{line}");
                    }
                    cache_for_nat_pmp.record_nat_pmp_event(id, event);
                }
                talpid_warren_tunnel::NatPmpRuleEvent::Refused {
                    refusal,
                    retry_in_secs,
                } => cache_for_nat_pmp.record_nat_pmp_refusal(id, refusal, retry_in_secs),
            });
            params.nat_pmp_observer = Some(observer);
        }
        // Surface the in-flight `requesting` state up-front so the
        // UI shows the right pending feedback the moment the user
        // toggles the feature on (the manager spawn + the first
        // request_map happen asynchronously after the watch push,
        // so without this pre-set the UI briefly shows the stale
        // `disabled` cache value).
        //
        // `NewTunnel` because this runs once per tunnel epoch: no grant
        // from the previous tunnel is verifiable here (new session,
        // usually a new exit and a new inner address), so every rule
        // waits for this tunnel's own answer.
        if let Some(cfg) = params.nat_pmp.as_ref().filter(|cfg| cfg.enabled) {
            let ids: Vec<_> = cfg.effective_rules().iter().map(|r| r.id()).collect();
            inner
                .warren_status_cache
                .set_nat_pmp_requesting(&ids, NatPmpRequestOrigin::NewTunnel);
        }
        // Cache the selected exit's geo so `get_last_location` can
        // surface it on the connecting / connected tunnel state.
        // Nothing else populates the map marker location, so the
        // renderer would otherwise show the previous / default
        // coordinates (Gothenburg). Reuse the
        // `country_code`/`city` already resolved earlier in this
        // function (which accounts for the multi-hop forensic
        // resolution caveat C1) and pair them with the static
        // centroid table.
        let fleet_name = inner
            .warren_relay_selector
            .as_ref()
            .and_then(|sel| sel.relay_by_exit_id(&label_exit_id))
            .and_then(|relay| relay.fleet_name());
        inner.last_warren_location = Some(warren_exit_location(
            &country_code,
            &city,
            exit_display_name(
                custom_exit
                    .is_active()
                    .then_some(custom_exit.label.as_str()),
                fleet_name,
                &observed_pubkey_hex,
            ),
        ));
        // Live-reconfig wiring: hand a receiver clone to the
        // tunnel so its controller task can react to subsequent
        // `set_warren_nat_pmp` pushes without requiring a reconnect.
        params.nat_pmp_control_rx = Some(inner.nat_pmp_control_tx.subscribe());
        // Same live wiring for the client-side bandwidth ceiling: the
        // tunnel's rate limiter follows `set_warren_max_rate_bps`
        // pushes and reads the current value at start via `borrow()`.
        params.max_rate_control_rx = Some(inner.max_rate_control_tx.subscribe());
        // Per-app exits run where a flow can be attributed to its app.
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            params.app_routes_rx = Some(inner.app_routes.plan_rx());
            params.on_app_routes = inner.app_routes.observer_for_next_tunnel();
        }
        Ok(params)
    }

    /// Sets the tunnel options to use when generating new tunnel parameters.
    pub async fn set_tunnel_options(&self, tunnel_options: &TunnelOptions) {
        self.0.lock().await.tunnel_options = tunnel_options.clone();
    }

    /// Updates generator state from full settings.
    pub async fn set_settings(&self, settings: Settings) {
        let mut inner = self.0.lock().await;
        inner.relay_settings = settings.relay_settings.clone();
        // Rehydrate the in-memory pin table from the
        // persisted settings snapshot. Merging strategy: the on-disk
        // table is authoritative when it carries an entry, otherwise
        // any in-memory pin that the verify hook minted since the
        // last persistence flush survives. This avoids the race where
        // a settings reload clobbers an entry that the
        // `warren_pin_update_tx` flush task has not yet committed.
        for (exit_id_hex, entry) in &settings.warren_pinned_exit_pubkeys.entries {
            inner
                .warren_pinned_exit_pubkeys
                .entries
                .entry(exit_id_hex.clone())
                .and_modify(|existing| {
                    // Disk wins on `pubkey_hex` so an admin-applied
                    // reset (DELETE + reload) actually clears the
                    // pin in-memory.
                    *existing = entry.clone();
                })
                .or_insert_with(|| entry.clone());
        }
        // Drop in-memory entries that disappeared from disk (= the
        // user invoked ResetPinnedExitKeys or edited settings.json by
        // hand).
        inner
            .warren_pinned_exit_pubkeys
            .entries
            .retain(|k, _| settings.warren_pinned_exit_pubkeys.entries.contains_key(k));
    }

    #[expect(
        clippy::unused_async,
        reason = "kept async to match the `.await` call site in lib.rs and the upstream signature; the Warren tunnel has no server-override concept so the body is trivial"
    )]
    pub async fn last_relay_was_overridden(&self) -> bool {
        // The Warren tunnel has no Mullvad server-override concept.
        false
    }

    /// Gets the location associated with the last generated tunnel
    /// parameters. `produce_warren_tunnel_params` snapshots the selected
    /// exit's country / city / centroid into `last_warren_location`.
    /// Returns `None` only when no parameters have been produced yet
    /// (typically the disconnected state right after boot).
    pub async fn get_last_location(&self) -> Option<GeoIpLocation> {
        let inner = self.0.lock().await;
        // Clone so the mutex guard can drop before the caller awaits
        // anything downstream.
        inner.last_warren_location.clone()
    }
}

impl TunnelParametersGenerator for ParametersGenerator {
    /// Wires the Warren path on the daemon side. Delegates to
    /// [`Self::produce_warren_tunnel_params`] which consumes the
    /// Warren artifacts stored in `InnerParametersGenerator`.
    fn generate_warren_tunnel_params(
        &mut self,
        retry_attempt: u32,
    ) -> Pin<Box<dyn Future<Output = Result<WarrenTunnelParameters, ParameterGenerationError>>>>
    {
        let this = self.clone();
        Box::pin(async move {
            let result = this.produce_warren_tunnel_params(retry_attempt).await;
            this.0.lock().await.warren_found_no_exit = matches!(
                &result,
                Err(Error::WarrenAssemble(
                    warren_tunnel_params::AssembleError::Selector(_)
                ))
            );
            result
                .inspect_err(|error| {
                    log::error!(
                        "{}",
                        error.display_chain_with_msg("Failed to generate Warren tunnel parameters")
                    );
                })
                .map_err(ParameterGenerationError::from)
        })
    }
}

impl SubscriptionStatusProvider for ParametersGenerator {
    /// Signed `GET /v1/subscription`, mapped to the three answers the tunnel
    /// state machine can act on.
    ///
    /// Called only after an exit has refused a session, i.e. while the
    /// blocking state is up, which is why it must go through the daemon's own
    /// API transport: that one resolves the host from the address cache the
    /// firewall permits by IP, so this reaches the API where system DNS
    /// cannot. Anything short of a definite answer is `Unknown`, which leaves
    /// the state machine on its timed fallback rather than on a guess derived
    /// from a network failure.
    ///
    /// See [`subscription_status_from`] for how one answer becomes a verdict.
    fn subscription_status(&self) -> Pin<Box<dyn Future<Output = SubscriptionStatus>>> {
        let this = self.clone();
        Box::pin(async move {
            let (api_url, seed) = {
                let inner = this.0.lock().await;
                (
                    inner.warren_api_url.clone(),
                    inner.warren_identity_seed.clone(),
                )
            };
            let (Some(api_url), Some(seed)) = (api_url, seed) else {
                // No wallet or no API configured: nothing to ask, and nothing
                // to conclude from not asking.
                return SubscriptionStatus::Unknown;
            };
            // One transport for the life of the daemon: an ask lands in the
            // middle of a refusal loop, on a 3 s budget, and a fresh client
            // would pay a cold TLS handshake out of it every time.
            let transport = {
                let mut inner = this.0.lock().await;
                inner
                    .warren_api_transport
                    .get_or_insert_with(crate::warren_api_transport::WarrenApiTransport::new)
                    .clone()
            };
            let client = crate::warren_sdk_client::SharedWarrenApiClient::with_transport(
                api_url, seed, transport,
            );
            let answer = client.get_subscription().await;
            if let Err(error) = &answer {
                // The `Display` of a `ClientError` carries a status code or a
                // transport class, never the body, the URL or the address.
                log::debug!("subscription status: {error}");
            }
            subscription_status_from(answer, warrenguard_config::unix_now())
        })
    }
}

/// How far in the past an expiry must be before it is called expired.
///
/// The API answers `200 {expires_at}` for a subscription that exists, expired
/// or not, so the client's own wall clock is what separates "expired" from
/// "active" here. A clock that runs fast would otherwise tell a paying user
/// their account has run out, which is the failure this whole mechanism
/// exists to remove. Inside the margin the answer is `Unknown`, which costs
/// the genuinely just-expired user the old timed wait and nothing else.
const EXPIRY_SKEW_MARGIN_SECS: u64 = 3600;

/// One `GET /v1/subscription` answer, as a verdict the tunnel state machine
/// can act on.
///
/// Pure, so the mapping is testable without a server: it decides whether a
/// user is told their account has run out.
fn subscription_status_from(
    answer: Result<warren_api::SubscriptionResponse, warren_api::ClientError>,
    now_unix: u64,
) -> SubscriptionStatus {
    match answer {
        Ok(subscription) if subscription.expires_at > now_unix => SubscriptionStatus::Active,
        // Expired, and by more than any ordinary clock drift.
        Ok(subscription)
            if subscription
                .expires_at
                .saturating_add(EXPIRY_SKEW_MARGIN_SECS)
                <= now_unix =>
        {
            SubscriptionStatus::Inactive
        }
        // Expired by less than the margin: our clock could be the wrong one.
        Ok(_) => SubscriptionStatus::Unknown,
        // The API's "this wallet has no subscription" answer, which owes
        // nothing to any clock.
        Err(warren_api::ClientError::ServerStatus { status: 404, .. }) => {
            SubscriptionStatus::Inactive
        }
        // Unreachable, rate-limited, 5xx, malformed: no verdict, so the state
        // machine stays on its timed fallback instead of reading a network
        // failure as an account verdict.
        Err(_) => SubscriptionStatus::Unknown,
    }
}

impl From<Error> for ParameterGenerationError {
    fn from(error: Error) -> Self {
        match error {
            Error::ResolveCustomHostname => {
                ParameterGenerationError::CustomTunnelHostResolutionError
            }
            Error::NoAuthDetails | Error::Device(_) => ParameterGenerationError::NoMatchingRelay,
            // Its own cause, so the app tells the owner what to do with the
            // server rather than that no server matched.
            Error::WarrenAssemble(AssembleError::CustomExitBelowSealFloor) => {
                ParameterGenerationError::CustomExitBelowSealFloor
            }
            // Warren-generic errors map to `NoMatchingRelay`: they are
            // configuration or transient failures that should cause the
            // state machine to stop trying with the current constraints.
            Error::WarrenSelectorMissing
            | Error::WarrenSigningKeyMissing
            | Error::WarrenAssemble(_) => ParameterGenerationError::NoMatchingRelay,
            // M-8: TOFU pubkey mismatch surfaces as a dedicated variant so
            // the UI can show a meaningful modal rather than the generic
            // "No matching server" message.
            Error::WarrenPubkeyPinMismatch {
                exit_id_hex,
                pinned,
                observed,
            } => ParameterGenerationError::WarrenPubkeyMismatch {
                exit_id_hex,
                pinned,
                observed,
            },
        }
    }
}

/// The name the tunnel state gives the exit. A custom exit goes by the label
/// its owner typed in the form, which promises that name while connected.
/// Any other exit, and a custom exit left unnamed, goes by the fleet name the
/// list carries for it, the label the location list shows for it too.
fn exit_display_name(
    custom_label: Option<&str>,
    fleet_name: Option<&str>,
    pubkey_hex: &str,
) -> String {
    match custom_label
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        Some(label) => label.to_owned(),
        None => crate::warren_relay_list_view::exit_label(fleet_name, pubkey_hex),
    }
}

/// The location the connecting and connected states carry for the exit,
/// which is what the map marker and the connection panel show. A custom exit
/// has no country or city the app can vouch for: it carries neither. The
/// centroid of a country the table does not know is `(0.0, 0.0)`, which cues
/// an operator that the table needs a new entry. `mullvad_exit_ip` mirrors
/// the WireGuard path semantics: the connected endpoint IS the exit.
fn warren_exit_location(country_code: &str, city: &str, name: String) -> GeoIpLocation {
    let (latitude, longitude) = country_centroid_for(country_code);
    GeoIpLocation {
        ipv4: None,
        ipv6: None,
        country: crate::warren_relay_list_view::country_display_name_pub(country_code),
        city: (!city.is_empty()).then(|| city.to_owned()),
        latitude,
        longitude,
        mullvad_exit_ip: true,
        hostname: Some(name),
        entry_hostname: None,
        obfuscator_hostname: None,
    }
}

/// Outcome of the pubkey-pinning verify hook.
#[derive(Debug, PartialEq, Eq)]
enum WarrenPinOutcome {
    /// First time seeing this `exit_id`: the pin table was updated
    /// in-memory with a TOFU baseline; the caller forwards the same
    /// event onto the persistence channel.
    FirstSeen,
    /// Reconnect to a known `exit_id` with the matching pubkey: the
    /// in-memory `last_seen_unix` is bumped.
    Match,
    /// Reconnect to a known `exit_id` but the observed pubkey
    /// diverges from the pinned one. The caller must refuse the
    /// connect and surface the mismatch to the UI.
    Mismatch {
        /// Pubkey hex stored in the pin table.
        pinned: String,
    },
}

/// Apply the pubkey-pinning policy to an in-memory pin
/// table. Pure function on a mutable `WarrenPinnedExitPubkeys`
/// reference so it tests trivially without a daemon harness.
///
/// `exit_id_hex` is the 16-byte stable identifier from the signed v3
/// relay list, in lowercase hex. `observed_pubkey_hex` is the
/// exit's Ed25519 pubkey carried by `WarrenExitAddr.id`, also in
/// lowercase hex. `now_unix` is the wall-clock seconds the caller
/// captured at the start of the connection attempt.
///
/// `country_code` and `city` are the forensic snapshot
/// captured at TOFU time. On a `FirstSeen` insert they are recorded
/// alongside the pubkey so future mismatch reports can surface a
/// user-readable location. On `Match` and `Mismatch` they are
/// ignored (the existing pin keeps its original snapshot).
fn warren_pin_verify(
    table: &mut mullvad_types::settings::WarrenPinnedExitPubkeys,
    exit_id_hex: &str,
    observed_pubkey_hex: &str,
    country_code: &str,
    city: &str,
    now_unix: u64,
) -> WarrenPinOutcome {
    match table.entries.get_mut(exit_id_hex) {
        None => {
            table.entries.insert(
                exit_id_hex.to_owned(),
                mullvad_types::settings::WarrenPinnedExitPubkey {
                    pubkey_hex: observed_pubkey_hex.to_owned(),
                    first_seen_unix: now_unix,
                    last_seen_unix: now_unix,
                    country_code: country_code.to_owned(),
                    city: city.to_owned(),
                },
            );
            WarrenPinOutcome::FirstSeen
        }
        Some(existing) if existing.pubkey_hex == observed_pubkey_hex => {
            existing.last_seen_unix = now_unix;
            WarrenPinOutcome::Match
        }
        Some(existing) => WarrenPinOutcome::Mismatch {
            pinned: existing.pubkey_hex.clone(),
        },
    }
}

/// `WARREN_PRESWAP_PORT_GUARD=1` wires
/// the pre-swap NAT-PMP reservation gate + candidate ladder onto every
/// new tunnel. Off by default: the guard ships inert and is enabled at
/// the real-exit validation rollout.
pub const PRESWAP_PORT_GUARD_ENV: &str = "WARREN_PRESWAP_PORT_GUARD";

fn preswap_guard_enabled_from(env: Option<&str>) -> bool {
    env.is_some_and(|v| v.trim() == "1")
}

fn preswap_guard_enabled() -> bool {
    preswap_guard_enabled_from(std::env::var(PRESWAP_PORT_GUARD_ENV).ok().as_deref())
}

/// Advances the candidate ladder after a pre-swap rejection:
/// dispatches a migration onto the next candidate via `migrate` (which
/// reports whether a live migrate handle accepted the target). Returns
/// `true` when a candidate was dispatched; `false` when the ladder is
/// exhausted or no handle is wired, in which case the migration is
/// CANCELLED (C2: the client stays on the draining exit, ports kept)
/// and the dedicated C5 signal is recorded on the status cache.
fn advance_migration_ladder<F: FnMut(CircuitTarget) -> bool>(
    candidates: &mut std::collections::VecDeque<MultiHopConfig>,
    migrate: &mut F,
    cache: &WarrenStatusCache,
) -> bool {
    if let Some(next) = candidates.pop_front() {
        let target = talpid_warren_tunnel::migration_target(&next);
        if migrate(target) {
            log::info!(
                "Warren pre-swap: candidate rejected for port conflict; \
                 trying the next same-country exit"
            );
            return true;
        }
        // No live handle: retrying any remaining candidate is equally
        // impossible, drop them all and cancel.
        candidates.clear();
    }
    log::info!(
        "Warren pre-swap: no candidate exit can honour the pinned port(s); \
         migration cancelled, staying on the current exit (ports kept)"
    );
    cache.record_port_migration_cancelled();
    false
}

/// Builds the config pushed on the NAT-PMP control channel to force an
/// immediate re-map of every rule on the CURRENT exit:
/// sticky ports applied so the public port follows best-effort, and the
/// remap epoch set so the per-rule config differs from the last applied
/// one (the controller reconfigures instead of debouncing). `None` when
/// port-forwarding is unset or disabled (nothing to re-map).
fn build_remap_config(
    stored: Option<&talpid_warren_tunnel::NatPmpConfig>,
    sticky: &std::collections::HashMap<NatPmpRuleId, u16>,
    next_epoch: u64,
) -> Option<talpid_warren_tunnel::NatPmpConfig> {
    let cfg = stored.filter(|c| c.enabled)?;
    let mut cfg = cfg.with_sticky_ports(sticky);
    cfg.remap_epoch = next_epoch;
    Some(cfg)
}

/// The line a NAT-PMP answer leaves in the daemon log, or `None` for a
/// same-port renewal. The engine logs each request it sends and nothing of
/// the answer, so without this a support report cannot tell a port granted
/// within a second from one never granted. A public port is the one thing
/// named: it is already published to the internet, and the line carries no
/// address.
fn nat_pmp_event_line(id: NatPmpRuleId, event: &NatPmpEvent) -> Option<String> {
    let rule = format!("{}/{:?}", id.internal_port, id.protocol);
    match event {
        NatPmpEvent::Mapped {
            external_port,
            lifetime_secs,
            ..
        } => Some(format!(
            "Warren NAT-PMP rule {rule}: granted public port {external_port} for {lifetime_secs}s"
        )),
        NatPmpEvent::Renewed { .. } => None,
        NatPmpEvent::RateLimited { retry_after_secs } => Some(format!(
            "Warren NAT-PMP rule {rule}: rate limited, asking again in {retry_after_secs}s"
        )),
        NatPmpEvent::Failed { reason, error } => Some(format!(
            "Warren NAT-PMP rule {rule}: failed ({reason:?}): {error}"
        )),
        NatPmpEvent::Cancelled => Some(format!("Warren NAT-PMP rule {rule}: released")),
    }
}

/// Records the granted external port for `id` into the sticky map so the next
/// tunnel re-suggests it (the port follows the client across an exit change).
/// Only a `Mapped`/`Renewed` carries a grant; a zero port is never granted,
/// and a poisoned lock is skipped (the follow is a best-effort hint, not a
/// correctness requirement).
fn record_granted_external_port(
    sticky: &std::sync::Mutex<std::collections::HashMap<NatPmpRuleId, u16>>,
    id: NatPmpRuleId,
    event: &NatPmpEvent,
) {
    if let NatPmpEvent::Mapped { external_port, .. } | NatPmpEvent::Renewed { external_port, .. } =
        event
        && *external_port != 0
        && let Ok(mut map) = sticky.lock()
    {
        map.insert(id, *external_port);
    }
}

#[cfg(test)]
mod session_token_stock_tests {
    use std::time::Duration;

    use mockito::{Matcher, Mock, ServerGuard};

    use super::*;
    use crate::warren_wallet_activity::WalletActivity;

    /// A generator for the wallet of `seed` on `api`, whose tunnel nobody
    /// asked for. The daemon keeps one manager per wallet for its whole life,
    /// so each test takes a seed of its own.
    fn generator(api: &ServerGuard, seed: [u8; 32]) -> ParametersGenerator {
        let settings = mullvad_types::settings::Settings::default();
        ParametersGenerator::new_with_optional_warren(
            settings.relay_settings.clone(),
            settings.tunnel_options.clone(),
            None,
            None,
            Some(Arc::new(RwLock::new(zeroize::Zeroizing::new(seed)))),
            None,
            WarrenStatusCache::new(),
            Some(api.url()),
            crate::warren_token_provider::RouteKemTrust::default(),
        )
    }

    /// The issuer's directory, the first request of every refresh round.
    async fn directory(api: &mut ServerGuard) -> Mock {
        api.mock("GET", Matcher::Regex("tokens/keys".to_owned()))
            .with_status(503)
            .create_async()
            .await
    }

    async fn asked_within(directory: &Mock, bound: Duration) -> bool {
        tokio::time::timeout(bound, async {
            while !directory.matched_async().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn a_logged_in_wallets_tokens_are_asked_for_before_any_connection() {
        let mut api = mockito::Server::new_async().await;
        let directory = directory(&mut api).await;
        let generator = generator(&api, [0xA1; 32]);

        generator.stock_credentials().await;

        assert!(asked_within(&directory, Duration::from_secs(10)).await);
    }

    #[tokio::test]
    async fn the_wallet_of_a_logged_out_daemon_asks_nothing_even_once_another_logs_in() {
        let mut api = mockito::Server::new_async().await;
        let directory = directory(&mut api).await;
        let generator = generator(&api, [0xA2; 32]);
        let activity = WalletActivity::new(false);
        generator.set_warren_wallet_activity(activity.clone()).await;

        generator.stock_credentials().await;
        activity.set(true);

        assert!(!asked_within(&directory, Duration::from_secs(1)).await);
    }
}

#[cfg(test)]
mod warren_preswap_tests {
    use std::collections::VecDeque;

    use super::*;

    #[test]
    fn preswap_guard_is_off_by_default() {
        // Ships wired but INERT: activation is an explicit
        // env opt-in at the validation rollout, never a silent default.
        assert!(!preswap_guard_enabled_from(None));
        assert!(!preswap_guard_enabled_from(Some("")));
        assert!(!preswap_guard_enabled_from(Some("0")));
        assert!(!preswap_guard_enabled_from(Some("yes")));
    }

    #[test]
    fn preswap_guard_enables_on_exactly_one() {
        assert!(preswap_guard_enabled_from(Some("1")));
        assert!(preswap_guard_enabled_from(Some(" 1 ")));
    }

    fn fake_circuit(tag: u8) -> MultiHopConfig {
        use ed25519_dalek::SigningKey;
        use talpid_warren_tunnel::{ExitId, MultiHopExitDescriptor, MultiHopRelayDescriptor};
        MultiHopConfig {
            relay: MultiHopRelayDescriptor {
                relay_id: [tag; 16],
                relay_ed25519_pubkey: [tag; 32],
                endpoint: "198.51.100.10:443".parse().unwrap(),
                endpoint_v6: None,
                signature: [tag; 64],
                cover_domain: None,
                tcp_fallback: false,
            },
            exit: MultiHopExitDescriptor {
                exit_id: ExitId::from_bytes([tag; 16]),
                exit_ed25519_pubkey: [tag; 32],
                exit_x25519_multihop_pubkey: [tag; 32],
                exit_mlkem768_pubkey: None,
                endpoint: None,
                signature: [tag; 64],
                dns_disabled: false,
                cover_domain: None,
            },
            operational_pubkey: SigningKey::from_bytes(&[9u8; 32]).verifying_key(),
            exit_country: "nl".to_owned(),
            exit_city: "Amsterdam".to_owned(),
            enable_gso: false,
            use_warren_obfuscation: true,
            single_node: false,
        }
    }

    #[test]
    fn ladder_dispatches_alternates_in_order_then_cancels() {
        // C2 + D2: each pre-swap rejection tries the NEXT same-country
        // candidate; once the ladder is exhausted the migration is
        // cancelled and the dedicated C5 signal fires.
        let cache = crate::warren_status::WarrenStatusCache::new();
        let mut candidates: VecDeque<MultiHopConfig> =
            vec![fake_circuit(1), fake_circuit(2)].into();
        let dispatched: std::cell::RefCell<Vec<[u8; 16]>> = std::cell::RefCell::new(Vec::new());

        let mut migrate = |target: CircuitTarget| {
            dispatched.borrow_mut().push(*target.exit_id.as_bytes());
            true
        };
        assert!(advance_migration_ladder(
            &mut candidates,
            &mut migrate,
            &cache
        ));
        assert!(advance_migration_ladder(
            &mut candidates,
            &mut migrate,
            &cache
        ));
        assert_eq!(
            *dispatched.borrow(),
            vec![[1; 16], [2; 16]],
            "selector order"
        );
        assert_eq!(cache.snapshot().port_migration_cancellations, 0);

        assert!(!advance_migration_ladder(
            &mut candidates,
            &mut migrate,
            &cache
        ));
        assert_eq!(
            cache.snapshot().port_migration_cancellations,
            1,
            "an exhausted ladder must surface the C5 cancellation"
        );
    }

    #[test]
    fn ladder_cancels_when_no_migrate_handle_is_wired() {
        // Fail-safe: without a live handle nothing can be retried, so
        // the remaining candidates are dropped and the user is told.
        let cache = crate::warren_status::WarrenStatusCache::new();
        let mut candidates: VecDeque<MultiHopConfig> =
            vec![fake_circuit(1), fake_circuit(2)].into();
        let mut no_handle = |_: CircuitTarget| false;
        assert!(!advance_migration_ladder(
            &mut candidates,
            &mut no_handle,
            &cache
        ));
        assert!(
            candidates.is_empty(),
            "a dead handle must not leave stale candidates behind"
        );
        assert_eq!(cache.snapshot().port_migration_cancellations, 1);
    }
}

/// The transports of a rule of `protocol`.
#[cfg(any(target_os = "macos", test))]
fn transports(
    protocol: talpid_warren_tunnel::NatPmpProto,
) -> &'static [talpid_types::net::TransportProtocol] {
    use talpid_types::net::TransportProtocol::{Tcp, Udp};
    use talpid_warren_tunnel::NatPmpProto;
    match protocol {
        NatPmpProto::Udp => &[Udp],
        NatPmpProto::Tcp => &[Tcp],
        NatPmpProto::Both => &[Udp, Tcp],
    }
}

/// The ports `cfg` forwards to, by transport: what an excluded application
/// must not answer from outside the tunnel. A rule forwards to its internal
/// port; an auto rule (no internal port) to the external port the exit
/// grants, which a sticky suggestion already names before any grant.
#[cfg(any(target_os = "macos", test))]
fn forwarded_ports(cfg: Option<&NatPmpConfig>) -> Vec<(talpid_types::net::TransportProtocol, u16)> {
    let Some(cfg) = cfg.filter(|cfg| cfg.enabled) else {
        return Vec::new();
    };
    cfg.effective_rules()
        .iter()
        .filter_map(|rule| {
            let port = match rule.internal_port {
                0 => rule.suggested_external_port,
                internal => internal,
            };
            (port != 0).then_some((rule.protocol, port))
        })
        .flat_map(|(protocol, port)| transports(protocol).iter().map(move |t| (*t, port)))
        .collect()
}

/// The ports an exit's grant to an auto rule forwards to: the granted
/// external port, on the rule's transports. Nothing for a rule with an
/// internal port, which [`forwarded_ports`] already holds.
#[cfg(any(target_os = "macos", test))]
fn granted_auto_ports(
    id: NatPmpRuleId,
    event: &NatPmpEvent,
) -> Vec<(talpid_types::net::TransportProtocol, u16)> {
    let external_port = match event {
        NatPmpEvent::Mapped { external_port, .. } | NatPmpEvent::Renewed { external_port, .. } => {
            *external_port
        }
        _ => return Vec::new(),
    };
    if id.internal_port != 0 || external_port == 0 {
        return Vec::new();
    }
    transports(id.protocol)
        .iter()
        .map(|t| (*t, external_port))
        .collect()
}

#[cfg(test)]
mod warren_forwarded_ports_tests {
    use talpid_types::net::TransportProtocol::{Tcp, Udp};
    use talpid_warren_tunnel::{NatPmpConfig, NatPmpProto, NatPmpRule};

    use super::forwarded_ports;

    fn rule(protocol: NatPmpProto, internal_port: u16) -> NatPmpRule {
        NatPmpRule {
            protocol,
            suggested_external_port: 0,
            internal_port,
            sticky_suggestion: false,
        }
    }

    #[test]
    fn every_rule_forwards_its_internal_port_on_its_transports() {
        let mut cfg = NatPmpConfig::default_enabled();
        cfg.rules = vec![
            rule(NatPmpProto::Udp, 47001),
            rule(NatPmpProto::Both, 8080),
            rule(NatPmpProto::Tcp, 0),
        ];

        assert_eq!(
            forwarded_ports(Some(&cfg)),
            vec![(Udp, 47001), (Udp, 8080), (Tcp, 8080)]
        );
    }

    #[test]
    fn an_auto_rule_forwards_its_sticky_port_before_any_grant() {
        let mut cfg = NatPmpConfig::default_enabled();
        let mut auto = rule(NatPmpProto::Udp, 0);
        auto.suggested_external_port = 61234;
        cfg.rules = vec![auto];

        assert_eq!(forwarded_ports(Some(&cfg)), vec![(Udp, 61234)]);
    }

    #[test]
    fn an_auto_rule_forwards_the_port_its_exit_granted() {
        use talpid_warren_tunnel::{NatPmpEvent, NatPmpRuleId};
        let mapped = |external_port| NatPmpEvent::Mapped {
            external_port,
            lifetime_secs: 3600,
            attempts_remaining: None,
            window_reset_secs: 0,
        };
        let auto = NatPmpRuleId {
            internal_port: 0,
            protocol: NatPmpProto::Both,
        };
        let manual = NatPmpRuleId {
            internal_port: 47001,
            protocol: NatPmpProto::Udp,
        };

        assert_eq!(
            super::granted_auto_ports(auto, &mapped(61234)),
            vec![(Udp, 61234), (Tcp, 61234)]
        );
        assert!(super::granted_auto_ports(manual, &mapped(61234)).is_empty());
    }

    #[test]
    fn port_forwarding_off_forwards_nothing() {
        let mut cfg = NatPmpConfig::default_disabled();
        cfg.rules = vec![rule(NatPmpProto::Udp, 47001)];

        assert!(forwarded_ports(Some(&cfg)).is_empty());
        assert!(forwarded_ports(None).is_empty());
    }
}

#[cfg(test)]
mod warren_nat_pmp_remap_tests {
    use std::collections::HashMap;

    use talpid_warren_tunnel::{NatPmpConfig, NatPmpProto, NatPmpRule, NatPmpRuleId};

    use super::build_remap_config;

    fn enabled_auto_cfg(internal_port: u16) -> NatPmpConfig {
        let mut cfg = NatPmpConfig::default_enabled();
        cfg.rules = vec![NatPmpRule {
            protocol: NatPmpProto::Udp,
            suggested_external_port: 0,
            internal_port,
            sticky_suggestion: false,
        }];
        cfg
    }

    #[test]
    fn remap_config_applies_sticky_and_bumps_epoch() {
        let cfg = enabled_auto_cfg(51820);
        let mut sticky = HashMap::new();
        sticky.insert(
            NatPmpRuleId {
                internal_port: 51820,
                protocol: NatPmpProto::Udp,
            },
            49200,
        );

        let remapped = build_remap_config(Some(&cfg), &sticky, 7).expect("enabled cfg remaps");

        assert_eq!(remapped.remap_epoch, 7, "epoch must force the reconfigure");
        let rules = remapped.effective_rules();
        assert_eq!(rules[0].suggested_external_port, 49200);
        assert!(
            rules[0].sticky_suggestion,
            "a followed port is a preference, not a pin"
        );
        // A second remap with a higher epoch differs from the first even
        // with identical rules, so the controller never debounces it away.
        let again = build_remap_config(Some(&cfg), &sticky, 8).expect("remaps again");
        assert_ne!(remapped, again);
    }

    #[test]
    fn remap_config_absent_when_disabled_or_unset() {
        assert!(build_remap_config(None, &HashMap::new(), 1).is_none());
        let mut disabled = enabled_auto_cfg(51820);
        disabled.enabled = false;
        assert!(build_remap_config(Some(&disabled), &HashMap::new(), 1).is_none());
    }
}

#[cfg(test)]
mod warren_nat_pmp_sticky_tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use talpid_warren_tunnel::{NatPmpEvent, NatPmpFailureReason, NatPmpProto, NatPmpRuleId};

    use super::record_granted_external_port;

    fn udp_rule() -> NatPmpRuleId {
        NatPmpRuleId {
            internal_port: 51820,
            protocol: NatPmpProto::Udp,
        }
    }

    fn mapped(external_port: u16) -> NatPmpEvent {
        NatPmpEvent::Mapped {
            external_port,
            lifetime_secs: 3600,
            attempts_remaining: None,
            window_reset_secs: 0,
        }
    }

    #[test]
    fn mapped_event_records_the_granted_port() {
        let sticky = Mutex::new(HashMap::new());
        let id = udp_rule();
        record_granted_external_port(&sticky, id, &mapped(49200));
        assert_eq!(sticky.lock().unwrap().get(&id), Some(&49200));
    }

    #[test]
    fn renewed_event_updates_the_recorded_port() {
        let sticky = Mutex::new(HashMap::new());
        let id = udp_rule();
        record_granted_external_port(&sticky, id, &mapped(49200));
        record_granted_external_port(
            &sticky,
            id,
            &NatPmpEvent::Renewed {
                external_port: 49300,
                lifetime_secs: 3600,
                attempts_remaining: None,
                window_reset_secs: 0,
            },
        );
        assert_eq!(sticky.lock().unwrap().get(&id), Some(&49300));
    }

    #[test]
    fn failed_event_does_not_record_anything() {
        let sticky = Mutex::new(HashMap::new());
        let id = udp_rule();
        record_granted_external_port(
            &sticky,
            id,
            &NatPmpEvent::Failed {
                error: "x".to_owned(),
                reason: NatPmpFailureReason::SuggestedPortInUse,
            },
        );
        assert!(sticky.lock().unwrap().is_empty());
    }

    #[test]
    fn a_zero_granted_port_is_not_recorded() {
        let sticky = Mutex::new(HashMap::new());
        record_granted_external_port(&sticky, udp_rule(), &mapped(0));
        assert!(sticky.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod warren_pin_tests {
    use mullvad_types::settings::{WarrenPinnedExitPubkey, WarrenPinnedExitPubkeys};

    use super::{WarrenPinOutcome, warren_pin_verify};

    // Convenience wrapper for tests that do not exercise the H.6
    // forensic surface: empty country/city, matching the
    // pre-H.6 verify-hook contract.
    fn pv(
        table: &mut WarrenPinnedExitPubkeys,
        exit_id_hex: &str,
        observed_pubkey_hex: &str,
        now_unix: u64,
    ) -> WarrenPinOutcome {
        warren_pin_verify(table, exit_id_hex, observed_pubkey_hex, "", "", now_unix)
    }

    #[test]
    fn first_seen_inserts_tofu_baseline() {
        let mut table = WarrenPinnedExitPubkeys::default();
        let outcome = pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            100,
        );
        assert_eq!(outcome, WarrenPinOutcome::FirstSeen);
        let entry = table.entries.get(&"aa".repeat(16)).expect("inserted");
        assert_eq!(entry.pubkey_hex, "bb".repeat(32));
        assert_eq!(entry.first_seen_unix, 100);
        assert_eq!(entry.last_seen_unix, 100);
    }

    #[test]
    fn second_visit_with_same_pubkey_bumps_last_seen() {
        let mut table = WarrenPinnedExitPubkeys::default();
        pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            100,
        );
        let outcome = pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            250,
        );
        assert_eq!(outcome, WarrenPinOutcome::Match);
        let entry = table.entries.get(&"aa".repeat(16)).expect("still pinned");
        assert_eq!(entry.first_seen_unix, 100, "first_seen frozen at TOFU time");
        assert_eq!(entry.last_seen_unix, 250, "last_seen bumped");
    }

    #[test]
    fn divergent_pubkey_on_same_exit_id_reports_mismatch() {
        // Substitution attack: a compromised backend serves a new
        // pubkey for the same `exit_id`. The hook must refuse the
        // connect by returning Mismatch carrying the pinned hex so
        // the daemon can plumb both values into the gRPC event.
        let mut table = WarrenPinnedExitPubkeys::default();
        pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            100,
        );
        let outcome = pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "cc".repeat(32).as_str(),
            200,
        );
        match outcome {
            WarrenPinOutcome::Mismatch { pinned } => {
                assert_eq!(pinned, "bb".repeat(32));
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }
        // The pin table MUST stay unchanged on mismatch: silently
        // accepting the new key would defeat the whole pinning model.
        let entry = table.entries.get(&"aa".repeat(16)).expect("still pinned");
        assert_eq!(
            entry.pubkey_hex,
            "bb".repeat(32),
            "pin unchanged on mismatch"
        );
        assert_eq!(
            entry.last_seen_unix, 100,
            "last_seen NOT bumped on mismatch"
        );
    }

    #[test]
    fn distinct_exit_ids_pin_independently() {
        // A wholesale new exit deployment surfaces as a new exit_id;
        // the existing pin for a different exit_id stays untouched
        // and the new exit_id gets its own TOFU baseline.
        let mut table = WarrenPinnedExitPubkeys::default();
        pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            100,
        );
        let outcome = pv(
            &mut table,
            "cd".repeat(16).as_str(),
            "ef".repeat(32).as_str(),
            200,
        );
        assert_eq!(outcome, WarrenPinOutcome::FirstSeen);
        assert_eq!(table.entries.len(), 2, "two independent pins");
    }

    #[test]
    fn manual_reset_then_reconnect_re_establishes_a_clean_pin() {
        // The user invoked ResetPinnedExitKeys (or the daemon
        // observed it via set_settings). The next connect to the
        // same exit_id should TOFU-pin a fresh entry rather than
        // emit Mismatch.
        let mut table = WarrenPinnedExitPubkeys::default();
        pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            100,
        );
        // Simulate the daemon receiving a reset.
        table.entries.clear();
        let outcome = pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "cc".repeat(32).as_str(),
            200,
        );
        assert_eq!(outcome, WarrenPinOutcome::FirstSeen);
        assert_eq!(table.entries.len(), 1);
        let entry = table.entries.get(&"aa".repeat(16)).unwrap();
        assert_eq!(entry.pubkey_hex, "cc".repeat(32), "fresh TOFU baseline");
    }

    #[test]
    fn first_seen_propagates_country_city_when_blank_then_keeps_disk_values() {
        // Backwards-compat: when the caller does not have the
        // forensic context in hand (the `pv` test helper passes
        // empty strings), the inserted row carries empty country/city
        // strings. This locks the contract for legacy call sites and
        // multi-hop paths where the descriptor lacks geo info.
        let mut table = WarrenPinnedExitPubkeys::default();
        pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            42,
        );
        let entry = table.entries.get(&"aa".repeat(16)).unwrap();
        assert_eq!(entry.country_code, "");
        assert_eq!(entry.city, "");
    }

    #[test]
    fn first_seen_records_forensic_country_city_from_caller() {
        // The verify hook now receives the forensic
        // snapshot from `WarrenSelection::country_code/city` (threaded
        // through `WarrenTunnelParameters`). The TOFU insert records
        // it alongside the pubkey so a later mismatch report can
        // surface "FR/Paris" instead of an empty fingerprint.
        let mut table = WarrenPinnedExitPubkeys::default();
        let outcome = warren_pin_verify(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            "fr",
            "Paris",
            100,
        );
        assert_eq!(outcome, WarrenPinOutcome::FirstSeen);
        let entry = table.entries.get(&"aa".repeat(16)).unwrap();
        assert_eq!(entry.country_code, "fr");
        assert_eq!(entry.city, "Paris");
    }

    #[test]
    fn match_does_not_overwrite_existing_forensic_fields() {
        // A reconnect that hits the same pubkey must NOT alter the
        // forensic snapshot pinned at TOFU time (the location is
        // frozen at first-seen). This protects against the case
        // where a downstream caller passes empty country/city on a
        // reconnect (multi-hop today) and the pin's original
        // location would otherwise be wiped.
        let mut table = WarrenPinnedExitPubkeys::default();
        warren_pin_verify(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            "se",
            "Stockholm",
            10,
        );
        let outcome = warren_pin_verify(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            "",
            "",
            42,
        );
        assert_eq!(outcome, WarrenPinOutcome::Match);
        let entry = table.entries.get(&"aa".repeat(16)).unwrap();
        assert_eq!(entry.country_code, "se", "TOFU forensic snapshot preserved");
        assert_eq!(entry.city, "Stockholm");
        assert_eq!(entry.last_seen_unix, 42, "last_seen bumped");
    }

    #[test]
    fn multi_hop_path_pins_against_exit_descriptor_id_and_ed25519() {
        // The multi-hop path uses the descriptor's
        // `exit_id` (operator-signed) and `exit_ed25519_pubkey` (TLS
        // RPK identity advertised by the operational signer) as the
        // pin key/value. Since the table is keyed by `exit_id_hex`
        // string, the verify hook does not care whether the caller
        // sourced the value from single-hop `params.exit_id` or
        // multi-hop `params.multi_hop.exit.exit_id` - both map to the
        // same lookup. This test locks the cross-path equivalence.
        let mut table = WarrenPinnedExitPubkeys::default();
        let exit_id_hex = "aa".repeat(16);
        let single_hop_pubkey = "bb".repeat(32);
        // First connect on the multi-hop path establishes the pin.
        pv(&mut table, &exit_id_hex, &single_hop_pubkey, 100);
        // Same exit reached via single-hop (operator switched the
        // user's path) MUST match the existing pin: the trust anchor
        // identity is the same Ed25519 key advertised in both the
        // signed single-hop `WarrenRelay` and the multi-hop
        // `ExitDescriptorSigned`. The verify hook treats them as
        // interchangeable, just like a desktop and a phone client
        // would.
        let outcome = pv(&mut table, &exit_id_hex, &single_hop_pubkey, 200);
        assert_eq!(outcome, WarrenPinOutcome::Match);
        // An operator key rotation under the same `exit_id` flags
        // as a mismatch on EITHER path - that's the whole point of
        // pinning by exit-only (the brief's recommendation), not by
        // (entry, exit) tuple.
        let rotated_pubkey = "cc".repeat(32);
        let outcome_rot = pv(&mut table, &exit_id_hex, &rotated_pubkey, 300);
        match outcome_rot {
            WarrenPinOutcome::Mismatch { pinned } => {
                assert_eq!(pinned, single_hop_pubkey);
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }
    }

    #[test]
    fn manual_pre_populated_pin_with_forensic_fields_survives_match() {
        // Operator pre-populated the settings.json table with a
        // forensic snapshot (country/city). A reconnect with the
        // same pubkey MUST NOT clobber those values; it only bumps
        // `last_seen_unix`.
        let mut table = WarrenPinnedExitPubkeys::default();
        table.entries.insert(
            "aa".repeat(16),
            WarrenPinnedExitPubkey {
                pubkey_hex: "bb".repeat(32),
                first_seen_unix: 50,
                last_seen_unix: 50,
                country_code: "fr".into(),
                city: "Paris".into(),
            },
        );
        let outcome = pv(
            &mut table,
            "aa".repeat(16).as_str(),
            "bb".repeat(32).as_str(),
            80,
        );
        assert_eq!(outcome, WarrenPinOutcome::Match);
        let entry = table.entries.get(&"aa".repeat(16)).unwrap();
        assert_eq!(entry.country_code, "fr");
        assert_eq!(entry.city, "Paris");
        assert_eq!(entry.last_seen_unix, 80);
    }
}

/// M-8: verify the `From<Error>` conversion maps `WarrenPubkeyPinMismatch`
/// to the dedicated `ParameterGenerationError::WarrenPubkeyMismatch` variant
/// rather than the generic `NoMatchingRelay`.
#[cfg(test)]
mod m8_pubkey_mismatch_tests {
    use talpid_types::tunnel::ParameterGenerationError;

    use super::Error;

    #[test]
    fn warren_pubkey_pin_mismatch_maps_to_dedicated_variant_not_no_matching_relay() {
        let err = Error::WarrenPubkeyPinMismatch {
            exit_id_hex: "deadbeef01234567".to_string(),
            pinned: "aabbcc".to_string(),
            observed: "ddeeff".to_string(),
        };
        let gen_err = ParameterGenerationError::from(err);
        match &gen_err {
            ParameterGenerationError::WarrenPubkeyMismatch {
                exit_id_hex,
                pinned,
                observed,
            } => {
                assert_eq!(exit_id_hex, "deadbeef01234567");
                assert_eq!(pinned, "aabbcc");
                assert_eq!(observed, "ddeeff");
            }
            other => panic!(
                "expected WarrenPubkeyMismatch, got {other:?} - \
                 M-8 regression: pin mismatch must not map to NoMatchingRelay"
            ),
        }
    }

    /// Verify that the generic Warren errors still map to `NoMatchingRelay`
    /// (regression guard: we must not break the other Warren error paths).
    #[test]
    fn warren_selector_missing_maps_to_no_matching_relay() {
        let err = Error::WarrenSelectorMissing;
        let gen_err = ParameterGenerationError::from(err);
        assert!(
            matches!(gen_err, ParameterGenerationError::NoMatchingRelay),
            "WarrenSelectorMissing must still produce NoMatchingRelay, got {gen_err:?}"
        );
    }

    /// A custom exit below the floor reaches the app as its own cause, which
    /// names the owner's remedy, and not as "no server matched".
    #[test]
    fn a_custom_exit_below_the_seal_floor_maps_to_its_own_cause() {
        let err = Error::WarrenAssemble(
            crate::warren_tunnel_params::AssembleError::CustomExitBelowSealFloor,
        );
        let gen_err = ParameterGenerationError::from(err);
        assert!(
            matches!(gen_err, ParameterGenerationError::CustomExitBelowSealFloor),
            "got {gen_err:?}"
        );
    }
}

#[cfg(test)]
mod warren_exit_location_tests {
    use super::{exit_display_name, warren_exit_location};

    const PUBKEY_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_listed_exit_is_named_by_its_fleet_name() {
        assert_eq!(
            exit_display_name(None, Some("fi-hel-bveh1"), PUBKEY_HEX),
            "fi-hel-bveh1"
        );
    }

    /// The custom exit form promises the name its owner gives the exit
    /// "while you are connected to it".
    #[test]
    fn a_custom_exit_is_named_by_its_owner_s_label() {
        assert_eq!(
            exit_display_name(Some(" Home exit "), None, PUBKEY_HEX),
            "Home exit"
        );
    }

    #[test]
    fn a_custom_exit_left_unnamed_is_named_by_its_key() {
        assert_eq!(
            exit_display_name(Some("  "), None, PUBKEY_HEX),
            "warren-0123456789abcdef"
        );
    }

    /// A custom exit has no country or city the app can vouch for. An empty
    /// city came out as ", " after the empty country on the CLI.
    #[test]
    fn an_exit_with_no_city_carries_none() {
        let location = warren_exit_location("", "", "Home exit".to_owned());

        assert_eq!(location.country, "");
        assert_eq!(location.city, None);
        assert_eq!(location.hostname.as_deref(), Some("Home exit"));
    }

    #[test]
    fn a_listed_exit_keeps_its_country_and_city() {
        let location = warren_exit_location("fi", "Helsinki", "fi-hel-bveh1".to_owned());

        assert_eq!(location.country, "Finland");
        assert_eq!(location.city.as_deref(), Some("Helsinki"));
    }
}

#[cfg(test)]
mod subscription_status_tests {
    use super::{EXPIRY_SKEW_MARGIN_SECS, SubscriptionStatus, subscription_status_from};

    const NOW: u64 = 1_800_000_000;

    fn subscription(
        expires_at: u64,
    ) -> Result<warren_api::SubscriptionResponse, warren_api::ClientError> {
        Ok(warren_api::SubscriptionResponse { expires_at })
    }

    fn server_status(
        status: u16,
    ) -> Result<warren_api::SubscriptionResponse, warren_api::ClientError> {
        Err(warren_api::ClientError::ServerStatus {
            status,
            body: String::new(),
        })
    }

    #[test]
    fn a_subscription_with_time_left_is_active() {
        assert_eq!(
            subscription_status_from(subscription(NOW + 1), NOW),
            SubscriptionStatus::Active,
            "an exit refusing this wallet is behind, and the refusal must be waited out"
        );
    }

    #[test]
    fn a_wallet_the_api_does_not_know_is_inactive() {
        // The measured case: a wallet that never registered. Nothing here
        // depends on a clock, so it is answered at the first refusal.
        assert_eq!(
            subscription_status_from(server_status(404), NOW),
            SubscriptionStatus::Inactive
        );
    }

    #[test]
    fn a_long_expired_subscription_is_inactive() {
        assert_eq!(
            subscription_status_from(subscription(NOW - EXPIRY_SKEW_MARGIN_SECS), NOW),
            SubscriptionStatus::Inactive
        );
    }

    #[test]
    fn an_expiry_within_clock_drift_is_not_called_expired() {
        // The API returns 200 for a subscription row whether or not it has
        // run out, so this comparison is the only thing standing between a
        // fast client clock and telling a paying user their account is over.
        assert_eq!(
            subscription_status_from(subscription(NOW - 1), NOW),
            SubscriptionStatus::Unknown,
            "a barely-past expiry must fall back to the timed policy, never accuse"
        );
    }

    #[test]
    fn an_api_that_cannot_answer_yields_no_verdict() {
        for answer in [
            server_status(500),
            server_status(429),
            Err(warren_api::ClientError::AllHostsBlocked),
        ] {
            assert_eq!(
                subscription_status_from(answer, NOW),
                SubscriptionStatus::Unknown,
                "a network or server failure is not an account verdict"
            );
        }
    }
}

#[cfg(test)]
mod nat_pmp_event_line_tests {
    use super::*;
    use talpid_warren_tunnel::{NatPmpFailureReason, NatPmpProto};

    fn rule() -> NatPmpRuleId {
        NatPmpRuleId {
            internal_port: 60504,
            protocol: NatPmpProto::Both,
        }
    }

    // The grant was the one fact a support report could not show: the
    // engine logs every request it sends and nothing of the answer, so a
    // port granted in a second read the same as one never granted.
    #[test]
    fn a_grant_names_the_public_port_and_its_lifetime() {
        let line = nat_pmp_event_line(
            rule(),
            &NatPmpEvent::Mapped {
                external_port: 60504,
                lifetime_secs: 3600,
                attempts_remaining: None,
                window_reset_secs: 0,
            },
        );
        let line = line.expect("a grant is logged");
        assert!(line.contains("60504"), "{line}");
        assert!(line.contains("3600"), "{line}");
    }

    #[test]
    fn a_failure_names_its_reason() {
        let line = nat_pmp_event_line(
            rule(),
            &NatPmpEvent::Failed {
                reason: NatPmpFailureReason::SuggestedPortInUse,
                error: "server refused: suggested port unavailable".to_owned(),
            },
        )
        .expect("a failure is logged");
        assert!(line.contains("SuggestedPortInUse"), "{line}");
    }

    // A renewal on the same port happens every half lifetime and says
    // nothing a reader needs.
    #[test]
    fn a_renewal_is_not_logged() {
        assert!(
            nat_pmp_event_line(
                rule(),
                &NatPmpEvent::Renewed {
                    external_port: 60504,
                    lifetime_secs: 3600,
                    attempts_remaining: None,
                    window_reset_secs: 0,
                },
            )
            .is_none()
        );
    }
}

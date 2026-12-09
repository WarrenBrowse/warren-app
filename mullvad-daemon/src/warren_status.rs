//! Live Warren tunnel status surfaced to the gRPC management interface.
//!
//! Carries the auto-reconnect metrics (`reconnect_count` +
//! `last_reconnect_age`) and the obfuscation indicator that the
//! Electron UI displays in the connection details view. The values are
//! held in a [`WarrenStatusCache`] shared between the daemon main loop
//! and the multi-hop supervisor (when in multi-hop mode); for
//! single-hop mode the `reconnect_count` stays at 0 and
//! `obfuscation_active` is true per doctrine
//! `warren_obfuscation_doctrine_v1` (HTTP/3 mimicry always-on /v1).

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use std::collections::HashMap;

use talpid_warren_tunnel::{
    NatPmpEvent, NatPmpFailureReason, NatPmpProto, NatPmpRefusal, NatPmpRuleId,
};
use tokio::sync::watch;

use crate::warren_forum_digest_updater::{DemandSource, ForumDigestDemand};

/// Snapshot of the NAT-PMP refresh loop, surfaced to the UI alongside
/// the connection status. `Disabled` is the default (no toggle, no
/// loop spawned); `Requesting` is set when the daemon-side
/// `NatPmpManager` is created but no event has been observed yet;
/// `Mapped` carries the public port granted by the exit; `Failed`
/// carries the last error string from `NatPmpEvent::Failed`. The state
/// is `Disabled` again as soon as the user turns the toggle off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NatPmpStateSnapshot {
    /// Port-forwarding is OFF in the user settings (no refresh loop
    /// spawned). The Electron UI hides the public-port row entirely
    /// in this state.
    #[default]
    Disabled,
    /// Port-forwarding is ON but the first mapping has not arrived
    /// yet (initial `request_map` in flight).
    Requesting,
    /// Mapping is active. `external_port` is the public-facing port
    /// the user advertises to incoming peers; `lifetime_secs` is the
    /// last lifetime granted by the exit. The UI displays a countdown
    /// based on this value + the wall clock since the last event.
    Mapped {
        /// Allocated public port (the differentiator surface).
        external_port: u16,
        /// Granted lifetime in seconds (renewals at `secs / 2`).
        lifetime_secs: u32,
        /// Per-source rate-limit slots still available (reported by the
        /// exit). `None` when the exit sent no budget trailer. The UI
        /// warns when this is 0 or 1 and blocks the port control at 0.
        attempts_remaining: Option<u8>,
        /// Seconds until the rate-limit budget grows by one. `0` when
        /// unknown / full. Drives the "wait before next change"
        /// countdown when `attempts_remaining == 0`.
        window_reset_secs: u16,
    },
    /// The exit rate-limited the last (re)mapping request (too many port
    /// changes in a row). Recoverable: the daemon's refresh loop retries
    /// automatically after `retry_after_secs`. The UI blocks the port
    /// control and shows a countdown until then.
    RateLimited {
        /// Seconds to wait before a rate-limit slot frees.
        retry_after_secs: u16,
    },
    /// The last `request_map` failed and the loop has terminated. The
    /// UI surfaces a localised message keyed on `reason`; `error` is the
    /// raw string kept for logs / diagnostics.
    Failed {
        /// Free-form error string from `NatPmpEvent::Failed`.
        error: String,
        /// Stable, translatable failure category. Lets the renderer
        /// show e.g. "this port is already in use" for a strict
        /// suggested-port rejection instead of a raw English string.
        reason: NatPmpFailureReason,
    },
    /// The exit refused the rule as not authorized, and the controller asks
    /// again after `retry_in_secs`. The UI says whether the rule had no
    /// entitlement to present or had it refused.
    Refused {
        /// What the rule presented.
        refusal: NatPmpRefusal,
        /// Seconds until the controller asks again, as of the refusal.
        retry_in_secs: u32,
    },
}

/// One NAT-PMP mapping surfaced to the UI, tagged with the rule it
/// belongs to. Multi-port: the UI renders one row per snapshot,
/// identified by `internal_port` + `protocol` (the rule identity). The
/// `state` is never `Disabled` here - a removed rule is dropped from the
/// list rather than marked disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NatPmpMappingSnapshot {
    /// Internal port the user's application binds (the rule identity the
    /// UI keys its row on).
    pub internal_port: u16,
    /// Transport protocol of this rule.
    pub protocol: NatPmpProto,
    /// Lifecycle state of this rule's mapping.
    pub state: NatPmpStateSnapshot,
    /// Whether the rule's port is held by an application that cannot
    /// answer on it (outside the tunnel, or routed to another exit), as
    /// last judged: [`Verdict::Untold`] until it is, and where the host does
    /// not tell (`warren_forward_holder`).
    ///
    /// [`Verdict::Untold`]: crate::warren_forward_holder::Verdict::Untold
    pub holder: crate::warren_forward_holder::Verdict,
}

/// Judges the ports of every rule at once, in the order given: see
/// [`WarrenStatusCache::set_forward_judge`]. It reads host tables, so it runs
/// off the async runtime.
/// The judgement of a set of ports, one verdict per port in order.
/// The routes in force are the plan's, `None` until the daemon publishes one.
type JudgePorts = dyn Fn(
        &[crate::warren_forward_holder::PortQuery],
        Option<&crate::warren_forward_holder::RoutesInForce>,
    ) -> Vec<crate::warren_forward_holder::Verdict>
    + Send
    + Sync;

#[derive(Clone)]
pub struct ForwardJudge(pub Arc<JudgePorts>);

impl std::fmt::Debug for ForwardJudge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ForwardJudge")
    }
}

/// Why the daemon is reconciling the NAT-PMP rule list, which decides
/// what a rule already in `Mapped` becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatPmpRequestOrigin {
    /// The user edited the port-forwarding settings on a live tunnel.
    /// A rule that is already `Mapped` keeps its grant: the exit still
    /// holds it, and flipping it to `Requesting` because an unrelated
    /// rule moved shows the UI a flicker that describes nothing.
    SettingsChanged,
    /// A tunnel is starting, so every rule is being requested again. A
    /// grant the previous tunnel held is unverifiable from here: the
    /// session is new, and usually the exit and the assigned inner
    /// address are too. Only this tunnel's own answer may put a rule
    /// back into `Mapped`.
    NewTunnel,
}

/// Forensic payload pushed to the UI when the
/// TOFU verify hook refuses a connect. All fields are operator
/// metadata (`exit_id` and the Ed25519 pubkeys are public via the
/// signed relay-list; the location is the snapshot pinned at TOFU
/// time). The renderer mounts the `WarrenPubKeyWarning` modal while
/// `WarrenStatusSnapshot::pubkey_mismatch_pending` is `Some`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PubkeyMismatchPending {
    /// 32-character lower-case hex of the 16-byte stable `exit_id`.
    pub exit_id_hex: String,
    /// 64-character lower-case hex of the previously pinned Ed25519
    /// verifying key.
    pub pinned_pubkey_hex: String,
    /// 64-character lower-case hex of the newly observed key.
    pub observed_pubkey_hex: String,
    /// ISO 3166 alpha-2 country code captured at TOFU time. Empty
    /// when the pin pre-dates the forensic enrichment.
    pub country_code: String,
    /// City label captured at TOFU time. Empty when the pin pre-dates
    /// the forensic enrichment.
    pub city: String,
}

/// Cached copy of the public `GET /v1/network` environment descriptor
/// (see `warren_contract::dto::NetworkInfoResponse`), fetched by the
/// daemon's network-info refresh loop and surfaced to both UIs through
/// the status stream. Display data only: the compiled product
/// environment stays the authority on WHICH build this is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInfoSnapshot {
    /// Environment name reported by the API, e.g. `"beta"`.
    pub environment: String,
    /// True when the service is deliberately degraded (bandwidth-capped
    /// free beta). The UIs surface the label; enforcement is exit-side.
    pub degraded: bool,
    /// Default per-subscriber bandwidth cap in bits per second, absent
    /// when the environment applies no cap.
    pub default_rate_bps: Option<u64>,
    /// False when this environment must not expose payment flows.
    pub payments_enabled: bool,
}

/// Snapshot returned by `GetWarrenStatus` rpc. Trivially cloneable so
/// the watch channel can broadcast it without locking issues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarrenStatusSnapshot {
    /// Number of successful reconnects since the supervisor was last
    /// spawned. 0 in single-hop mode (no auto-reconnect supervisor).
    pub reconnect_count: u32,
    /// Time since the last successful reconnect. `None` if there has
    /// not been any reconnect yet (e.g. fresh session, single-hop, or
    /// connection currently failing).
    pub last_reconnect_age: Option<Duration>,
    /// True when the HTTP/3 mimicry obfuscation is active. /v1 has
    /// this always-on (doctrine), so this is always true.
    pub obfuscation_active: bool,
    /// Live NAT-PMP mappings for the port-forwarding UI, one entry per
    /// active rule, sorted by `internal_port` for a stable UI order.
    /// Empty when the user has not opted into port-forwarding (or all
    /// rules were removed).
    pub nat_pmp_mappings: Vec<NatPmpMappingSnapshot>,
    /// Multi-exit failover counter. Bumped each time the
    /// `assemble_failover_for_attempt` path is taken (retry > 0 with a
    /// memoized previous exit). The UI displays a toast when this
    /// counter increments so the user knows their exit was swapped.
    pub failover_count: u32,
    /// Time since the last failover. `None` if no failover has been
    /// recorded in the current session. Matches `last_reconnect_age`
    /// semantics (computed against the calling thread's clock).
    pub last_failover_age: Option<Duration>,
    /// `None` (steady state) when no TOFU mismatch is
    /// pending review; `Some` while the verify hook refused a connect
    /// because the observed Ed25519 pubkey differs from the pinned
    /// baseline. The UI mounts the `WarrenPubKeyWarning` modal until
    /// the user picks Trust / Reject / Report and the daemon clears
    /// the flag.
    pub pubkey_mismatch_pending: Option<PubkeyMismatchPending>,
    /// True while the last drain-triggered exit switch (ADR 36
    /// maintenance migration) is younger than
    /// [`MAINTENANCE_MIGRATION_TTL`]. The UI shows a self-expiring
    /// "server maintenance" banner while this holds; the daemon
    /// re-broadcasts at expiry so the banner drops without a poll.
    pub maintenance_migration_active: bool,
    /// Number of maintenance migrations CANCELLED because a
    /// user-pinned port could not be reserved on any candidate exit.
    /// The client stays on the draining exit with its ports intact; the
    /// UI toasts "migration postponed, port kept" on each increment.
    pub port_migration_cancellations: u32,
    /// True while the last port-conflict cancellation is inside its
    /// display window ([`MAINTENANCE_MIGRATION_TTL`], same discipline as
    /// the maintenance banner). The recorder schedules a rebroadcast at
    /// expiry so the UI banner self-dismisses.
    pub port_migration_cancellation_active: bool,
    /// True while the offline monitor reports the host offline. Pushed
    /// on the very edge (no grace): the tunnel state machine holds
    /// Connected for its migration grace window, so without this flag
    /// the UI has no way to tell the user the network is gone until
    /// the grace expires. The UI shows an immediate "no internet
    /// connection" banner keyed on it, in every tunnel state.
    pub host_offline: bool,
    /// True while the in-tunnel egress liveness probe
    /// reports the exit not forwarding (N consecutive probe failures
    /// with the QUIC session otherwise alive, e.g. a drained or
    /// half-swapped exit during a fleet rollout). Cleared by a single
    /// successful probe, and whenever the tunnel leaves Connected. The
    /// UI renders the "interrupted" phase with an exit-not-forwarding
    /// cause while this holds.
    pub exit_egress_dead: bool,
    /// True when this daemon restored a `Secured` target state that a
    /// previous run left behind after failing to exit cleanly (a host
    /// crash, a power loss, a SIGKILL), rather than because the user or
    /// the `auto_connect` setting asked for a tunnel.
    ///
    /// It exists because that path is invisible everywhere else: it is
    /// gated by neither `auto_connect` nor the GUI's launch-at-login, so
    /// a user who turned both off is still connected at the next boot
    /// with nothing on screen to say why. Cleared as soon as the user
    /// takes control of the target state, and deliberately never by a
    /// timer: the machine can sit untouched for hours, and the
    /// explanation must still be there when someone finally looks.
    pub restored_after_unclean_shutdown: bool,
    /// Latest `GET /v1/network` descriptor, `None` until the first
    /// successful fetch (or when the API predates the endpoint).
    pub network_info: Option<NetworkInfoSnapshot>,
    /// Broadcast notices the operator has published, already verified
    /// against the pinned server key and filtered for expiry and this
    /// app's version by the notices updater. Empty in the steady state.
    /// The UI shows them above every other banner: an operator-authored
    /// message is the only thing that outranks the app's own reading of
    /// the connection.
    pub notices: Vec<crate::warren_notices_updater::DisplayNotice>,
    /// Verified forum activity counts, one lowercase hex character per
    /// anonymous slot, or `None` while no fresh document is held.
    ///
    /// Published verbatim: the daemon checks the signature and the expiry,
    /// and the renderer indexes the one slot it knows is the user's. That
    /// slot lives in the renderer's sealed store beside the forum handle,
    /// so no part of the daemon, and nothing on the wire, ties the
    /// document to an account.
    pub forum_digest: Option<String>,
    /// Every OTHER Warren product environment installed alongside this
    /// build, as the cross-environment watcher last saw it. Empty until the
    /// first observation, and on a machine that runs a single product it
    /// stays a list of environments that are never asserting.
    ///
    /// Published so a GUI renders the whole picture from one snapshot: a
    /// beta app can say prod holds the machine, and a prod app can say beta
    /// holds a tunnel and will stand down.
    pub foreign_environments: Vec<ForeignEnvSnapshot>,
    /// Set while this build has stood down for a higher-priority
    /// environment. `None` is the ordinary state.
    pub env_yield: Option<EnvYieldSnapshot>,
    /// Launch announcements the operator has published, already verified
    /// against the pinned server key, filtered for expiry and this app's
    /// version, with an unsafe call to action already withheld and this
    /// account's campaign code already drawn. Empty in the steady state.
    ///
    /// Everything the card needs travels here, the code included: the
    /// renderer has no second query to make, and the daemon is the only
    /// side that holds the wallet the code was drawn for.
    pub announcements: Vec<crate::warren_announcements_updater::DisplayAnnouncement>,
    /// Port-forward abuse standing of the wallet, from
    /// the last standing poll or an issuer's ban refusal. `None` until one of
    /// them answered, and without a wallet. Account-bound: the management
    /// interface withholds it from a caller that may not see the owner.
    pub account_standing: Option<warren_standing::Standing>,
    /// The token issuer refused this wallet's last refresh because the
    /// device clock is outside its window; `None` once a refresh succeeds.
    /// With no token to admit the main session on, the tunnel cannot come
    /// up until the clock is fixed, so the UI names the cause instead of
    /// showing an endless connect.
    pub token_clock_skew: Option<TokenClockSkew>,
    /// The API refused this device as revoked from another device of the
    /// account, but the wallet did not sign that revocation: the daemon
    /// disconnected and kept the identity, and the UI says so.
    pub device_revocation_unconfirmed: bool,
    /// The API answered that the account moved to another recovery phrase:
    /// the daemon disconnected and logged the wallet out of this device, and
    /// the login screen says why. Cleared at the next sign-in.
    pub account_closed: bool,
    /// True while the circuit runs outside the location the user pinned,
    /// because the signed roster withdrew every exit there (a rollout
    /// drains them). The UI says the chosen location is under maintenance
    /// and the connection temporarily elsewhere, for as long as it lasts.
    pub pin_fallback_active: bool,
}

/// A token refresh refused for this device's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenClockSkew {
    /// The servers' clock minus this device's, in seconds, when the refusal
    /// carried it: negative for a device running ahead.
    pub offset_secs: Option<i64>,
}

/// One other product environment, as the watcher last saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignEnvSnapshot {
    /// Stable lowercase environment name ("prod", "staging", "beta").
    pub name: String,
    /// True when that environment outranks this build, so it is one this
    /// build would stand down for.
    pub outranks_us: bool,
    /// True when it holds a tunnel in any state other than disconnected, or
    /// has its kill switch armed. An environment that cannot be reached, or
    /// whose socket the OS does not vouch for, reads as false.
    pub asserting: bool,
}

/// The stand-down this build currently holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvYieldSnapshot {
    /// Stable lowercase name of the environment that holds the machine.
    pub yielded_to: String,
    /// True when the manual re-enable would be accepted right now, which is
    /// the only window the design promises: the higher environment stopped,
    /// or disconnected with its kill switch off. A GUI enables the button on
    /// this rather than guessing from the states above.
    pub restorable: bool,
}

impl Default for WarrenStatusSnapshot {
    /// Default: fresh boot, no reconnects observed, obfuscation
    /// enabled per /v1 doctrine, NAT-PMP disabled.
    fn default() -> Self {
        Self {
            reconnect_count: 0,
            last_reconnect_age: None,
            obfuscation_active: true,
            nat_pmp_mappings: Vec::new(),
            failover_count: 0,
            last_failover_age: None,
            pubkey_mismatch_pending: None,
            maintenance_migration_active: false,
            port_migration_cancellations: 0,
            port_migration_cancellation_active: false,
            host_offline: false,
            exit_egress_dead: false,
            restored_after_unclean_shutdown: false,
            network_info: None,
            notices: Vec::new(),
            forum_digest: None,
            foreign_environments: Vec::new(),
            env_yield: None,
            announcements: Vec::new(),
            account_standing: None,
            token_clock_skew: None,
            device_revocation_unconfirmed: false,
            account_closed: false,
            pin_fallback_active: false,
        }
    }
}

/// How long a drain-triggered migration is surfaced as "maintenance in
/// progress". Matches the drained-exit avoid-set TTL
/// (`crate::tunnel::WARREN_DRAINED_EXIT_TTL_SECS`): once the avoid-set
/// entry expires the exit is selectable again, i.e. its maintenance
/// window is considered over from this client's viewpoint.
pub const MAINTENANCE_MIGRATION_TTL: Duration =
    Duration::from_secs(crate::tunnel::WARREN_DRAINED_EXIT_TTL_SECS);

/// Whether a maintenance migration recorded at `at` is still inside its
/// display window at `now`. Pure so the TTL boundary is unit-testable.
fn maintenance_active(at: Option<Instant>, now: Instant) -> bool {
    at.is_some_and(|t| now.saturating_duration_since(t) < MAINTENANCE_MIGRATION_TTL)
}

/// Internal state held by [`WarrenStatusCache`]. Separated to keep the
/// public snapshot trivially `Clone` while letting the cache hold an
/// `Instant` (which is not `Serialize` / not stable wire format).
#[derive(Debug, Clone)]
struct InternalState {
    reconnect_count: u32,
    last_reconnect_at: Option<Instant>,
    obfuscation_active: bool,
    /// Per-rule NAT-PMP mappings keyed by rule identity. Materialised
    /// into a sorted `Vec` in [`WarrenStatusCache::snapshot_of`].
    nat_pmp: HashMap<NatPmpRuleId, NatPmpStateSnapshot>,
    /// What the last judgement of each rule's port came to.
    nat_pmp_holders: HashMap<NatPmpRuleId, crate::warren_forward_holder::Verdict>,
    forward_judge: Option<ForwardJudge>,
    /// How each app given an exit leaves now, by the route plan in force;
    /// `None` until the daemon publishes the plan's routes.
    routes_in_force: Option<crate::warren_forward_holder::RoutesInForce>,
    failover_count: u32,
    last_failover_at: Option<Instant>,
    pubkey_mismatch_pending: Option<PubkeyMismatchPending>,
    last_maintenance_migration_at: Option<Instant>,
    port_migration_cancellations: u32,
    last_port_migration_cancelled_at: Option<Instant>,
    host_offline: bool,
    exit_egress_dead: bool,
    restored_after_unclean_shutdown: bool,
    network_info: Option<NetworkInfoSnapshot>,
    notices: Vec<crate::warren_notices_updater::DisplayNotice>,
    forum_digest: Option<String>,
    foreign_environments: Vec<ForeignEnvSnapshot>,
    env_yield: Option<EnvYieldSnapshot>,
    announcements: Vec<crate::warren_announcements_updater::DisplayAnnouncement>,
    account_standing: Option<warren_standing::Standing>,
    token_clock_skew: Option<TokenClockSkew>,
    device_revocation_unconfirmed: bool,
    account_closed: bool,
    pin_fallback_active: bool,
}

impl Default for InternalState {
    fn default() -> Self {
        Self {
            reconnect_count: 0,
            last_reconnect_at: None,
            obfuscation_active: true,
            nat_pmp: HashMap::new(),
            nat_pmp_holders: HashMap::new(),
            forward_judge: None,
            routes_in_force: None,
            failover_count: 0,
            last_failover_at: None,
            pubkey_mismatch_pending: None,
            last_maintenance_migration_at: None,
            port_migration_cancellations: 0,
            last_port_migration_cancelled_at: None,
            host_offline: false,
            exit_egress_dead: false,
            restored_after_unclean_shutdown: false,
            network_info: None,
            notices: Vec::new(),
            forum_digest: None,
            foreign_environments: Vec::new(),
            env_yield: None,
            announcements: Vec::new(),
            account_standing: None,
            token_clock_skew: None,
            device_revocation_unconfirmed: false,
            account_closed: false,
            pin_fallback_active: false,
        }
    }
}

/// Shared cache populated by the multi-hop supervisor and read by the
/// gRPC handlers. Cloneable handle around an [`RwLock`] + a watch
/// sender for push updates to the `WarrenStatusUpdates` stream.
#[derive(Clone)]
pub struct WarrenStatusCache {
    state: Arc<RwLock<InternalState>>,
    tx: watch::Sender<WarrenStatusSnapshot>,
    /// What the frontend does with the forum digest, as it last reported.
    /// Lives here because the frontend that reports it is the one holding
    /// the status subscription the digest is published on.
    forum_digest_demand: watch::Sender<ForumDigestDemand>,
    /// The judgements of the forwarded ports' holders: one at a time.
    holder_judgements: Arc<SingleFlight>,
    /// When a reader last got the judgement it asked for, and whether an
    /// event asked for another since: a read that follows another within
    /// [`HOLDERS_REUSED_FOR`] with no event between reuses its judgement.
    last_holder_read: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    holder_event_since_read: Arc<std::sync::atomic::AtomicBool>,
}

/// How long a reader's holder judgement serves the reads that follow it,
/// when no event asked for another: a client polling `status` back to back
/// walked every process's descriptors on each read (3,583 reads in a minute
/// took 80 % of a core on the bench).
const HOLDERS_REUSED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

const FLIGHT_IDLE: u8 = 0;
const FLIGHT_RUNNING: u8 = 1;
const FLIGHT_AGAIN: u8 = 2;

/// One run at a time of a job asked for from anywhere: a request the run under
/// way did not cover makes it run once more after, however many are made.
#[derive(Debug)]
struct SingleFlight {
    /// [`FLIGHT_IDLE`], [`FLIGHT_RUNNING`], or [`FLIGHT_AGAIN`] when a request
    /// came in during the run.
    state: std::sync::atomic::AtomicU8,
    /// Requests made so far: each run covers those made before it began.
    asked: std::sync::atomic::AtomicU64,
    /// The last request a finished run covered.
    covered: watch::Sender<u64>,
}

impl SingleFlight {
    fn new() -> Self {
        Self {
            state: std::sync::atomic::AtomicU8::new(FLIGHT_IDLE),
            asked: std::sync::atomic::AtomicU64::new(0),
            covered: watch::Sender::new(0),
        }
    }

    /// Makes a request: its ticket, and whether the caller is to run now.
    fn request(&self) -> (u64, bool) {
        self.request_with(&mut || {})
    }

    /// [`Self::request`], running `between` after it read the state and
    /// before it acts on it: where a run may finish.
    fn request_with(&self, between: &mut dyn FnMut()) -> (u64, bool) {
        // Sequentially consistent with `finish_with`: a request that finds
        // AGAIN must be one the ending run sees in `asked`.
        use std::sync::atomic::Ordering::SeqCst;
        let ticket = self.asked.fetch_add(1, SeqCst) + 1;
        loop {
            let seen = self.state.load(SeqCst);
            between();
            let (next, runs) = match seen {
                FLIGHT_IDLE => (FLIGHT_RUNNING, true),
                FLIGHT_RUNNING => (FLIGHT_AGAIN, false),
                _ => return (ticket, false),
            };
            if self
                .state
                .compare_exchange(seen, next, SeqCst, SeqCst)
                .is_ok()
            {
                return (ticket, runs);
            }
        }
    }

    /// At the start of a run: the last request it covers.
    fn begin(&self) -> u64 {
        self.asked.load(std::sync::atomic::Ordering::Acquire)
    }

    /// After a run that ended by unwinding: idle, covering nothing, so the
    /// next request runs again rather than finding a run that will never end.
    fn abandon(&self) {
        self.state
            .store(FLIGHT_IDLE, std::sync::atomic::Ordering::Release);
    }

    /// At the end of a run that covered `upto`: whether to run once more,
    /// which only a request the run did not cover asks for.
    fn finish(&self, upto: u64) -> bool {
        self.finish_with(upto, &mut || {})
    }

    /// [`Self::finish`], running `between` after the run found every request
    /// covered and before it goes idle: where a request may still find it
    /// running and leave the judgement to it.
    fn finish_with(&self, upto: u64, between: &mut dyn FnMut()) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        self.covered.send_if_modified(|covered| {
            let newer = upto > *covered;
            if newer {
                *covered = upto;
            }
            newer
        });
        if self
            .state
            .compare_exchange(FLIGHT_RUNNING, FLIGHT_IDLE, SeqCst, SeqCst)
            .is_ok()
        {
            return false;
        }
        // A request came in during the run. One made before the run began is
        // covered by it, and judging again would be for nobody.
        if self.asked.load(SeqCst) > upto {
            self.state.store(FLIGHT_RUNNING, SeqCst);
            return true;
        }
        between();
        self.state.store(FLIGHT_IDLE, SeqCst);
        // A request made since found the run going and left it the
        // judgement, unless another request took the idle flight and runs.
        self.asked.load(SeqCst) > upto
            && self
                .state
                .compare_exchange(FLIGHT_IDLE, FLIGHT_RUNNING, SeqCst, SeqCst)
                .is_ok()
    }

    /// Whether every request made so far is covered by a published run. A
    /// run publishes before it goes idle, so its state alone still reads
    /// running to the reader its publication woke.
    fn settled(&self) -> bool {
        self.asked.load(std::sync::atomic::Ordering::SeqCst) <= *self.covered.borrow()
    }
}

impl WarrenStatusCache {
    /// Create a fresh cache with default state. The internal watch
    /// channel is initialised with the default snapshot so subscribers
    /// always get an immediate read.
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(WarrenStatusSnapshot::default());
        let (forum_digest_demand, _demand_rx) = watch::channel(ForumDigestDemand::None);
        Self {
            state: Arc::new(RwLock::new(InternalState::default())),
            tx,
            forum_digest_demand,
            holder_judgements: Arc::new(SingleFlight::new()),
            last_holder_read: Arc::new(std::sync::Mutex::new(None)),
            holder_event_since_read: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Record what the frontend does with the forum digest.
    pub fn set_forum_digest_demand(&self, demand: ForumDigestDemand) {
        self.forum_digest_demand.send_replace(demand);
    }

    /// The demand as the digest updater reads it: the frontend's last word,
    /// counted only while some frontend still holds a status subscription,
    /// so a GUI that quit or crashed without a word stops the poll.
    pub fn forum_digest_demand_source(&self) -> DemandSource {
        let status = self.tx.clone();
        DemandSource {
            demand: self.forum_digest_demand.subscribe(),
            frontend_attached: Box::new(move || status.receiver_count() > 0),
        }
    }

    /// Subscribe to push status updates. The returned receiver yields
    /// a fresh snapshot whenever the supervisor records a reconnect
    /// (or other tracked transitions).
    pub fn subscribe(&self) -> watch::Receiver<WarrenStatusSnapshot> {
        self.tx.subscribe()
    }

    /// Get the current snapshot. Cheap: snapshot of the internal
    /// state with the `Instant` materialised into a `Duration` against
    /// the calling thread's clock.
    pub fn snapshot(&self) -> WarrenStatusSnapshot {
        let inner = self
            .state
            .read()
            .expect("warren_status state lock poisoned");
        Self::snapshot_of(&inner)
    }

    /// Build a [`WarrenStatusSnapshot`] from the internal state. Used
    /// by every `record_*` / `set_*` method to avoid drift between the
    /// construction sites whenever new fields are added.
    fn snapshot_of(inner: &InternalState) -> WarrenStatusSnapshot {
        WarrenStatusSnapshot {
            reconnect_count: inner.reconnect_count,
            last_reconnect_age: inner.last_reconnect_at.map(|t| t.elapsed()),
            obfuscation_active: inner.obfuscation_active,
            nat_pmp_mappings: Self::nat_pmp_mappings_of(&inner.nat_pmp, &inner.nat_pmp_holders),
            failover_count: inner.failover_count,
            last_failover_age: inner.last_failover_at.map(|t| t.elapsed()),
            pubkey_mismatch_pending: inner.pubkey_mismatch_pending.clone(),
            maintenance_migration_active: maintenance_active(
                inner.last_maintenance_migration_at,
                Instant::now(),
            ),
            port_migration_cancellations: inner.port_migration_cancellations,
            port_migration_cancellation_active: maintenance_active(
                inner.last_port_migration_cancelled_at,
                Instant::now(),
            ),
            host_offline: inner.host_offline,
            exit_egress_dead: inner.exit_egress_dead,
            restored_after_unclean_shutdown: inner.restored_after_unclean_shutdown,
            network_info: inner.network_info.clone(),
            notices: inner.notices.clone(),
            forum_digest: inner.forum_digest.clone(),
            foreign_environments: inner.foreign_environments.clone(),
            env_yield: inner.env_yield.clone(),
            announcements: inner.announcements.clone(),
            account_standing: inner.account_standing.clone(),
            token_clock_skew: inner.token_clock_skew,
            device_revocation_unconfirmed: inner.device_revocation_unconfirmed,
            account_closed: inner.account_closed,
            pin_fallback_active: inner.pin_fallback_active,
        }
    }

    /// Materialise the per-rule NAT-PMP map into a `Vec` sorted by
    /// `(internal_port, protocol)` so the UI sees a stable row order
    /// regardless of `HashMap` iteration order.
    fn nat_pmp_mappings_of(
        map: &HashMap<NatPmpRuleId, NatPmpStateSnapshot>,
        holders: &HashMap<NatPmpRuleId, crate::warren_forward_holder::Verdict>,
    ) -> Vec<NatPmpMappingSnapshot> {
        let mut v: Vec<NatPmpMappingSnapshot> = map
            .iter()
            .map(|(id, state)| NatPmpMappingSnapshot {
                internal_port: id.internal_port,
                protocol: id.protocol,
                state: state.clone(),
                holder: holders
                    .get(id)
                    .cloned()
                    .unwrap_or(crate::warren_forward_holder::Verdict::Untold),
            })
            .collect();
        v.sort_by_key(|m| {
            let proto_rank = match m.protocol {
                NatPmpProto::Udp => 0u8,
                NatPmpProto::Tcp => 1,
                NatPmpProto::Both => 2,
            };
            (m.internal_port, proto_rank)
        });
        v
    }

    /// Called by the multi-hop supervisor whenever it successfully
    /// reconnects after a transient failure. Bumps the counter and
    /// stamps the moment, then broadcasts the new snapshot to all
    /// `WarrenStatusUpdates` stream subscribers.
    pub fn record_reconnect(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            inner.reconnect_count = inner.reconnect_count.saturating_add(1);
            inner.last_reconnect_at = Some(Instant::now());
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Bumps the failover counter and stamps the moment.
    /// Called from the tunnel-state-machine right when
    /// `assemble_failover_for_attempt` is dispatched, i.e. when a
    /// retry > 0 will exclude the previous exit. The UI toast layer
    /// observes `failover_count` increments via the watch channel.
    pub fn record_failover(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            inner.failover_count = inner.failover_count.saturating_add(1);
            inner.last_failover_at = Some(Instant::now());
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Stamps a drain-triggered exit switch (ADR 36 maintenance
    /// migration) and broadcasts. The snapshot reports
    /// `maintenance_migration_active` until [`MAINTENANCE_MIGRATION_TTL`]
    /// elapses; the caller schedules a [`Self::rebroadcast`] at expiry so
    /// subscribers observe the flip back to inactive.
    pub fn record_maintenance_migration(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            inner.last_maintenance_migration_at = Some(Instant::now());
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Records that a maintenance migration was cancelled
    /// because a user-pinned port could not be reserved on any candidate
    /// exit (the client stays put, ports kept), and broadcasts so the UI
    /// can toast the dedicated signal.
    pub fn record_port_migration_cancelled(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            inner.port_migration_cancellations =
                inner.port_migration_cancellations.saturating_add(1);
            inner.last_port_migration_cancelled_at = Some(Instant::now());
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
        // Time-driven flip back to inactive, mirroring the maintenance
        // banner: rebroadcast once the display TTL elapses so the UI
        // drops the banner without polling. Skipped outside a runtime
        // (plain unit tests): the flag then just decays unobserved.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let cache = self.clone();
            handle.spawn(async move {
                tokio::time::sleep(MAINTENANCE_MIGRATION_TTL + Duration::from_secs(1)).await;
                cache.rebroadcast();
            });
        }
    }

    /// Re-broadcasts the current snapshot unconditionally. Needed for
    /// time-driven flips (the maintenance banner expiry) where no state
    /// write happens but subscribers must observe the recomputed value.
    pub fn rebroadcast(&self) {
        let snapshot = {
            let inner = self
                .state
                .read()
                .expect("warren_status state lock poisoned");
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Judge the rules' ports with `judge` from now on.
    pub fn set_forward_judge(&self, judge: ForwardJudge) {
        self.state
            .write()
            .expect("warren_status state lock poisoned")
            .forward_judge = Some(judge);
        self.request_holder_refresh();
    }

    /// The routes the plan in force gives the apps with an exit: a holder is
    /// judged by the route its traffic takes, not by the exit it was given.
    /// A change is judged again.
    pub fn set_routes_in_force(&self, routes: crate::warren_forward_holder::RoutesInForce) {
        {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.routes_in_force.as_ref() == Some(&routes) {
                return;
            }
            inner.routes_in_force = Some(routes);
        }
        self.request_holder_refresh();
    }

    /// Judge again who holds the rules' ports, off the async runtime, one
    /// judgement at a time: one asked for while another runs runs once after
    /// it, however many were asked for. Without a runtime (tests) it runs
    /// here.
    pub fn request_holder_refresh(&self) {
        self.holder_event_since_read
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.request_holder_judgement();
    }

    /// [`Self::request_holder_refresh`], resolving once a judgement that began
    /// after this request has been published, or after `within`: what a client
    /// about to read the status waits on, so it reads the verdict it asked for.
    ///
    /// The wait is one judgement: a read of the four socket tables and a walk
    /// of every process's descriptors, a few milliseconds on a desktop, or the
    /// end of a judgement already running plus one. With no rule, or no judge,
    /// there is nothing to judge and it returns at once.
    ///
    /// Whether the verdicts now published are the ones asked for: `false` when
    /// `within` ran out first, in which case they are an older judgement's.
    pub async fn judge_holders_and_wait(&self, within: std::time::Duration) -> bool {
        use std::sync::atomic::Ordering;
        let recent = self
            .last_holder_read
            .lock()
            .ok()
            .and_then(|at| *at)
            .is_some_and(|at| at.elapsed() < HOLDERS_REUSED_FOR);
        if recent
            && !self.holder_event_since_read.load(Ordering::SeqCst)
            && self.holder_judgements.settled()
        {
            return true;
        }
        // Cleared before the request: an event after it is one this read's
        // judgement may not cover, and the next read judges again.
        self.holder_event_since_read.store(false, Ordering::SeqCst);
        let Some(ticket) = self.request_holder_judgement() else {
            return true;
        };
        let mut covered = self.holder_judgements.covered.subscribe();
        let judged = tokio::time::timeout(within, covered.wait_for(|covered| *covered >= ticket))
            .await
            .is_ok_and(|covered| covered.is_ok());
        if judged && let Ok(mut at) = self.last_holder_read.lock() {
            *at = Some(std::time::Instant::now());
        }
        judged
    }

    /// The ticket of the request, `None` without a judge or without a rule.
    fn request_holder_judgement(&self) -> Option<u64> {
        {
            let inner = self
                .state
                .read()
                .expect("warren_status state lock poisoned");
            inner.forward_judge.as_ref()?;
            if inner.nat_pmp.is_empty() && inner.nat_pmp_holders.is_empty() {
                return None;
            }
        }
        let (ticket, runs) = self.holder_judgements.request();
        if !runs {
            return Some(ticket);
        }
        let cache = self.clone();
        let run = move || {
            // A judge that panics must not leave the flight running for ever:
            // every later request would wait on a run that never ends.
            struct Abandon<'a>(&'a SingleFlight);
            impl Drop for Abandon<'_> {
                fn drop(&mut self) {
                    if std::thread::panicking() {
                        self.0.abandon();
                    }
                }
            }
            let _abandon = Abandon(&cache.holder_judgements);
            loop {
                let upto = cache.holder_judgements.begin();
                cache.refresh_holders_now();
                if !cache.holder_judgements.finish(upto) {
                    return;
                }
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(run);
            }
            Err(_) => run(),
        }
        Some(ticket)
    }

    /// One judgement of every rule's port, published when it changed. A rule
    /// with internal port 0 binds the external port its grant names, so that
    /// port is judged once granted.
    fn refresh_holders_now(&self) {
        use crate::warren_forward_holder::{PortQuery, Verdict};
        let (judge, rules, routes) = {
            let inner = self
                .state
                .read()
                .expect("warren_status state lock poisoned");
            let Some(judge) = inner.forward_judge.clone() else {
                return;
            };
            let routes = inner.routes_in_force.clone();
            let rules: Vec<(NatPmpRuleId, PortQuery)> = inner
                .nat_pmp
                .iter()
                .filter_map(|(id, state)| {
                    let port = match (id.internal_port, state) {
                        (0, NatPmpStateSnapshot::Mapped { external_port, .. }) => *external_port,
                        (0, _) => return None,
                        (port, _) => port,
                    };
                    Some((
                        *id,
                        PortQuery {
                            port,
                            tcp: matches!(id.protocol, NatPmpProto::Tcp | NatPmpProto::Both),
                            udp: matches!(id.protocol, NatPmpProto::Udp | NatPmpProto::Both),
                        },
                    ))
                })
                .collect();
            (judge, rules, routes)
        };
        let queries: Vec<PortQuery> = rules.iter().map(|(_, query)| *query).collect();
        let verdicts = (judge.0)(&queries, routes.as_ref());
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            // Rules gone or changed while the judgement ran are left out.
            let held: HashMap<NatPmpRuleId, Verdict> = rules
                .iter()
                .zip(verdicts)
                .filter(|((id, _), _)| inner.nat_pmp.contains_key(id))
                .map(|((id, _), verdict)| (*id, verdict))
                .collect();
            if inner.nat_pmp_holders == held {
                return;
            }
            inner.nat_pmp_holders = held;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Records a NAT-PMP event coming from the daemon-side
    /// `NatPmpManager` and broadcasts the resulting snapshot on the
    /// watch channel so the Electron UI updates.
    ///
    /// Event -> state mapping:
    /// - `Mapped { .. }` / `Renewed { .. }` -> `Mapped { .. }`
    ///   (UI reuses the same row; the lifetime countdown resets). The
    ///   rate-limit budget is carried through so the UI can warn before
    ///   the next ban.
    /// - `RateLimited { retry_after_secs }` -> `RateLimited { .. }`
    ///   (UI blocks the port control and counts down; the loop retries).
    /// - `Failed { error, reason }` -> `Failed { .. }`.
    /// - `Cancelled` -> the rule is dropped from the list (the user
    ///   disabled the toggle, removed the rule, or the tunnel went
    ///   down). The list carries live mappings, so a rule with no
    ///   mapping left keeps no row.
    pub fn record_nat_pmp_event(&self, id: NatPmpRuleId, event: NatPmpEvent) {
        let granted = matches!(
            event,
            NatPmpEvent::Mapped { .. } | NatPmpEvent::Renewed { .. }
        );
        self.record_nat_pmp_event_inner(id, event);
        if granted {
            self.request_holder_refresh();
        }
    }

    fn record_nat_pmp_event_inner(&self, id: NatPmpRuleId, event: NatPmpEvent) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            match event {
                NatPmpEvent::Mapped {
                    external_port,
                    lifetime_secs,
                    attempts_remaining,
                    window_reset_secs,
                }
                | NatPmpEvent::Renewed {
                    external_port,
                    lifetime_secs,
                    attempts_remaining,
                    window_reset_secs,
                } => {
                    inner.nat_pmp.insert(
                        id,
                        NatPmpStateSnapshot::Mapped {
                            external_port,
                            lifetime_secs,
                            attempts_remaining,
                            window_reset_secs,
                        },
                    );
                }
                NatPmpEvent::RateLimited { retry_after_secs } => {
                    inner
                        .nat_pmp
                        .insert(id, NatPmpStateSnapshot::RateLimited { retry_after_secs });
                }
                NatPmpEvent::Failed { error, reason } => {
                    inner.nat_pmp_holders.remove(&id);
                    inner
                        .nat_pmp
                        .insert(id, NatPmpStateSnapshot::Failed { error, reason });
                }
                // The rule's mapping was released (toggle off, rule
                // removed, or tunnel down): drop it from the list.
                NatPmpEvent::Cancelled => {
                    inner.nat_pmp.remove(&id);
                    inner.nat_pmp_holders.remove(&id);
                }
            }
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record that the exit refused `id` as not authorized and when the
    /// controller asks again.
    pub fn record_nat_pmp_refusal(
        &self,
        id: NatPmpRuleId,
        refusal: NatPmpRefusal,
        retry_in_secs: u32,
    ) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            inner.nat_pmp_holders.remove(&id);
            inner.nat_pmp.insert(
                id,
                NatPmpStateSnapshot::Refused {
                    refusal,
                    retry_in_secs,
                },
            );
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Reconcile the NAT-PMP mapping list against the rules the user now
    /// wants active: drop mappings whose rule disappeared, and set any
    /// rule with no live state to `Requesting` so the UI reflects the
    /// in-flight state immediately (before the manager's first event).
    ///
    /// What happens to a rule that is already `Mapped` depends on
    /// `origin`; see [`NatPmpRequestOrigin`].
    pub fn set_nat_pmp_requesting(&self, rules: &[NatPmpRuleId], origin: NatPmpRequestOrigin) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            let wanted: std::collections::HashSet<NatPmpRuleId> = rules.iter().copied().collect();
            inner.nat_pmp.retain(|id, _| wanted.contains(id));
            inner.nat_pmp_holders.retain(|id, _| wanted.contains(id));
            for id in rules {
                match origin {
                    NatPmpRequestOrigin::SettingsChanged => {
                        inner
                            .nat_pmp
                            .entry(*id)
                            .or_insert(NatPmpStateSnapshot::Requesting);
                    }
                    NatPmpRequestOrigin::NewTunnel => {
                        inner.nat_pmp.insert(*id, NatPmpStateSnapshot::Requesting);
                    }
                }
            }
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Clears all NAT-PMP mappings, broadcasting the resulting snapshot.
    /// Called when the user toggles port-forwarding off or when a tunnel
    /// goes down without firing a `Cancelled` event (defensive).
    pub fn set_nat_pmp_disabled(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.nat_pmp.is_empty() {
                return;
            }
            inner.nat_pmp.clear();
            inner.nat_pmp_holders.clear();
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Surface a TOFU pubkey-mismatch event to the UI.
    /// Mounts the `WarrenPubKeyWarning` modal on the next watch tick.
    /// Idempotent: passing the same payload again does not re-push.
    pub fn set_pubkey_mismatch_pending(&self, pending: PubkeyMismatchPending) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.pubkey_mismatch_pending.as_ref() == Some(&pending) {
                return;
            }
            inner.pubkey_mismatch_pending = Some(pending);
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Clear the pending mismatch flag (= the user
    /// picked Trust / Reject / Report from the modal). Idempotent.
    pub fn clear_pubkey_mismatch_pending(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.pubkey_mismatch_pending.is_none() {
                return;
            }
            inner.pubkey_mismatch_pending = None;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record whether the token issuer refused the last refresh for this
    /// device's clock, pushed by the token refresh loop after each round.
    /// Idempotent: every failed round repeats the verdict.
    pub fn set_token_clock_skew(&self, skew: Option<TokenClockSkew>) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.token_clock_skew == skew {
                return;
            }
            inner.token_clock_skew = skew;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record whether the API refused this device as revoked without the
    /// wallet's signature over it. Answers whether the flag changed, so the
    /// daemon acts on such a refusal once.
    pub fn set_device_revocation_unconfirmed(&self, unconfirmed: bool) -> bool {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.device_revocation_unconfirmed == unconfirmed {
                return false;
            }
            inner.device_revocation_unconfirmed = unconfirmed;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
        true
    }

    /// Record whether the API answered that the account moved to another
    /// recovery phrase. Answers whether the flag changed.
    pub fn set_account_closed(&self, closed: bool) -> bool {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.account_closed == closed {
                return false;
            }
            inner.account_closed = closed;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
        true
    }

    /// Record whether the circuit runs outside the pinned location.
    /// Idempotent: an unchanged value pushes nothing.
    pub fn set_pin_fallback(&self, active: bool) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.pin_fallback_active == active {
                return;
            }
            inner.pin_fallback_active = active;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the offline monitor's verdict, pushed by the daemon on
    /// every connectivity edge (T+0, before any tunnel grace). The UI
    /// banner keys on the snapshot flag. Idempotent: repeated equal
    /// verdicts do not re-push (route-event storms would otherwise
    /// spam the stream).
    pub fn set_host_offline(&self, offline: bool) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.host_offline == offline {
                return;
            }
            inner.host_offline = offline;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the in-tunnel egress probe's verdict.
    /// Pushed on verdict edges by the probe callback and cleared by the
    /// daemon whenever the tunnel leaves Connected (a rebuilt tunnel
    /// starts with a clean verdict). Idempotent: repeated equal
    /// verdicts do not re-push.
    /// Records that this daemon restored the tunnel from a target state
    /// cache the previous run left behind, so every client can tell the
    /// user why they are connected without having asked. Broadcasts, so a
    /// client that attaches later still receives it in its first snapshot.
    pub fn record_restored_after_unclean_shutdown(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.restored_after_unclean_shutdown {
                return;
            }
            inner.restored_after_unclean_shutdown = true;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Clears the restore flag once the user has taken control of the
    /// target state (any explicit connect or disconnect). From that point
    /// the tunnel state is theirs and needs no explanation.
    pub fn clear_restored_after_unclean_shutdown(&self) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if !inner.restored_after_unclean_shutdown {
                return;
            }
            inner.restored_after_unclean_shutdown = false;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    pub fn set_exit_egress_dead(&self, dead: bool) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.exit_egress_dead == dead {
                return;
            }
            inner.exit_egress_dead = dead;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the latest `GET /v1/network` descriptor fetched by the
    /// daemon's network-info refresh loop and broadcast it to the
    /// status stream. Idempotent: re-recording an equal descriptor
    /// does not re-push (the loop refreshes periodically and the
    /// payload rarely changes).
    pub fn set_network_info(&self, info: Option<NetworkInfoSnapshot>) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.network_info == info {
                return;
            }
            inner.network_info = info;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the notices the client must display, as published by the
    /// notices updater after signature verification. Idempotent: the
    /// updater re-publishes on every refresh (including every `304`), so
    /// re-pushing an identical set must not wake the UI.
    ///
    /// The empty vector is a meaningful value, not a no-op: it is how an
    /// erasure, an expiry or a failed verification clears the banner.
    pub fn set_notices(&self, notices: Vec<crate::warren_notices_updater::DisplayNotice>) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.notices == notices {
                return;
            }
            inner.notices = notices;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the launch announcements the client must display, as
    /// published by the announcements updater after signature
    /// verification and after this account's campaign code was drawn.
    /// Idempotent, like [`Self::set_notices`]: the updater re-publishes on
    /// every refresh (including every `304`), so re-pushing an identical
    /// set must not wake the UI.
    ///
    /// The empty vector is a meaningful value, not a no-op: it is how a
    /// withdrawal, an expiry or a failed verification clears the card.
    pub fn set_announcements(
        &self,
        announcements: Vec<crate::warren_announcements_updater::DisplayAnnouncement>,
    ) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.announcements == announcements {
                return;
            }
            inner.announcements = announcements;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the wallet's port-forward standing. Idempotent: an equal
    /// standing does not wake the UI.
    pub fn set_account_standing(&self, standing: Option<warren_standing::Standing>) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.account_standing == standing {
                return;
            }
            inner.account_standing = standing;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Push the state that is already held, unchanged.
    ///
    /// What a subscriber is shown is not only the state: the account-bound
    /// secrets a snapshot carries are withheld from a caller the daemon does
    /// not yet know to be the wallet's owner. When that becomes known, the
    /// state has not moved and nothing else would wake the stream, so the
    /// subscriber would keep the redacted copy for as long as nothing else
    /// changed.
    pub fn republish(&self) {
        let snapshot = self.snapshot();
        let _ = self.tx.send_replace(snapshot);
    }

    /// Take the published announcements down because the identity moved.
    ///
    /// A card carries the code drawn for ONE account, and the snapshot every
    /// client holds outlives a logout: on a shared machine the next person to
    /// restore their wallet would read the previous account's code, under
    /// "Your code", with a copy button, until the five minute refresh came
    /// round. The next refresh republishes what the new identity is entitled
    /// to, which is the empty set until it draws its own.
    pub fn forget_announcements(&self) {
        self.set_announcements(Vec::new());
    }

    /// Record what the cross-environment watcher sees: every other product
    /// environment and the stand-down this build holds, if any.
    ///
    /// Idempotent, like [`Self::set_notices`]: the watcher recomputes on
    /// every observation and most observations change nothing, so an equal
    /// snapshot must not wake the UI.
    ///
    /// Written as one call rather than two setters because the two halves
    /// are one decision: a client that saw the yield without the states that
    /// produced it, or the reverse, would render a contradiction for the
    /// length of one push.
    pub fn set_env_arbitration(
        &self,
        foreign_environments: Vec<ForeignEnvSnapshot>,
        env_yield: Option<EnvYieldSnapshot>,
    ) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.foreign_environments == foreign_environments && inner.env_yield == env_yield {
                return;
            }
            inner.foreign_environments = foreign_environments;
            inner.env_yield = env_yield;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Record the verified forum activity counts, as published by the
    /// digest updater after signature verification. Idempotent: the
    /// updater re-publishes on every cycle so freshness keeps being
    /// applied, and re-pushing an identical document must not wake the UI.
    ///
    /// `None` is a meaningful value, not a no-op: it is how an expiry, a
    /// server that stopped answering, or a failed verification clears the
    /// badge.
    pub fn set_forum_digest(&self, counts: Option<String>) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.forum_digest == counts {
                return;
            }
            inner.forum_digest = counts;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }

    /// Toggle the obfuscation indicator. Always-on /v1 means this
    /// stays true in production; the setter exists so a future /v2
    /// toggle can flip it without touching the cache shape.
    pub fn set_obfuscation_active(&self, active: bool) {
        let snapshot = {
            let mut inner = self
                .state
                .write()
                .expect("warren_status state lock poisoned");
            if inner.obfuscation_active == active {
                return;
            }
            inner.obfuscation_active = active;
            Self::snapshot_of(&inner)
        };
        let _ = self.tx.send_replace(snapshot);
    }
}

impl Default for WarrenStatusCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Coarse tunnel-state kind consumed by [`auto_recovery_step`]. The
/// daemon maps its `TunnelState` to this before each step so the
/// attribution logic stays a pure, platform-free function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelStateKind {
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Error,
}

/// One step of the auto-recovery attribution driving the UI
/// `reconnect_count` row alongside the supervisor's silent redials.
///
/// The supervisor observer only fires when the QUIC session is redialed
/// UNDER a live tunnel; recoveries that go through the state machine
/// (offline grace -> Error(IsOffline) -> auto reconnect, or the
/// session-liveness escalation -> Connecting -> Connected) never touch
/// it, which left the counter frozen at 0 through real network-loss
/// recoveries. This function attributes those: it arms a pending flag
/// on the state edges that only automation produces, and reports a
/// count when a Connected arrives with the flag armed.
///
/// Returns `(pending_after, count_now)`.
pub fn auto_recovery_step(
    pending: bool,
    prev: TunnelStateKind,
    next: TunnelStateKind,
    target_secured: bool,
) -> (bool, bool) {
    match next {
        // The daemon auto-retries out of a blocked error while the user
        // still wants the tunnel up; reaching Connected from here is a
        // recovery, not a user action.
        TunnelStateKind::Error if target_secured => (true, false),
        // Connected -> Connecting without a Disconnecting in between
        // only happens when the tunnel died under us (liveness
        // escalation, transient backend error). Every user-initiated
        // reconnect (button, relay change) passes through
        // Disconnecting first.
        TunnelStateKind::Connecting if prev == TunnelStateKind::Connected => (true, false),
        TunnelStateKind::Connected => (false, pending),
        // The user gave up (manual disconnect) or the target flipped:
        // whatever comes next is not an automatic recovery.
        TunnelStateKind::Disconnected => (false, false),
        _ => (pending, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digest_demand_counts_only_while_a_frontend_is_subscribed() {
        let cache = WarrenStatusCache::new();
        let mut source = cache.forum_digest_demand_source();
        cache.set_forum_digest_demand(ForumDigestDemand::Foreground);
        assert_eq!(
            source.current(),
            ForumDigestDemand::None,
            "no status subscriber means no frontend to show a badge"
        );

        let frontend = cache.subscribe();
        assert_eq!(source.current(), ForumDigestDemand::Foreground);
        cache.set_forum_digest_demand(ForumDigestDemand::Background);
        assert_eq!(source.current(), ForumDigestDemand::Background);

        drop(frontend);
        assert_eq!(source.current(), ForumDigestDemand::None);
    }

    #[test]
    fn default_snapshot_matches_v1_doctrine() {
        let s = WarrenStatusSnapshot::default();
        assert_eq!(s.reconnect_count, 0);
        assert_eq!(s.last_reconnect_age, None);
        assert!(s.obfuscation_active, "obfuscation always-on /v1");
    }

    #[test]
    fn cache_default_returns_doctrine_defaults() {
        let cache = WarrenStatusCache::new();
        let snap = cache.snapshot();
        assert_eq!(snap.reconnect_count, 0);
        assert_eq!(snap.last_reconnect_age, None);
        assert!(snap.obfuscation_active);
    }

    #[test]
    fn record_reconnect_bumps_counter_and_resets_age() {
        let cache = WarrenStatusCache::new();
        cache.record_reconnect();
        let snap = cache.snapshot();
        assert_eq!(snap.reconnect_count, 1);
        // last_reconnect_age must be very small (just set), not None.
        let age = snap
            .last_reconnect_age
            .expect("last_reconnect_age must be Some after record_reconnect");
        assert!(age < Duration::from_secs(1));
    }

    #[test]
    fn record_reconnect_increments_monotonically() {
        let cache = WarrenStatusCache::new();
        cache.record_reconnect();
        cache.record_reconnect();
        cache.record_reconnect();
        assert_eq!(cache.snapshot().reconnect_count, 3);
    }

    #[test]
    fn subscribe_yields_snapshot_on_record_reconnect() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        assert_eq!(rx.borrow().reconnect_count, 0);
        cache.record_reconnect();
        // mark_changed is exercised by Sender::send; the receiver
        // should now see the bumped count.
        assert_eq!(rx.borrow_and_update().reconnect_count, 1);
    }

    #[test]
    fn set_obfuscation_active_no_change_does_not_send() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        // Default already true; flipping to true again must NOT mark
        // the watch channel as changed (avoids spurious UI redraws).
        rx.borrow_and_update();
        cache.set_obfuscation_active(true);
        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn set_obfuscation_active_false_then_true_emits_two_snapshots() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_obfuscation_active(false);
        assert!(rx.has_changed().unwrap_or(false));
        let s = rx.borrow_and_update();
        assert!(!s.obfuscation_active);
    }

    fn banned_standing() -> warren_standing::Standing {
        warren_standing::Standing::ban_only(warren_standing::Ban {
            reason: warren_standing::BanReasonCode::PortForwardingAbuse,
            banned_at_unix_secs: None,
            lapses_at_unix_secs: Some(1_821_571_200),
        })
    }

    #[test]
    fn a_new_account_standing_is_published() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        cache.set_account_standing(Some(banned_standing()));

        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(
            rx.borrow_and_update().account_standing,
            Some(banned_standing())
        );
    }

    #[test]
    fn an_unchanged_account_standing_does_not_wake_the_ui() {
        let cache = WarrenStatusCache::new();
        cache.set_account_standing(Some(banned_standing()));
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        cache.set_account_standing(Some(banned_standing()));

        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn reconnect_count_saturates_at_u32_max() {
        let cache = WarrenStatusCache::new();
        // Pre-set internal counter close to the cap to exercise the
        // saturating add without spending billions of cycles in a loop.
        {
            let mut inner = cache.state.write().unwrap();
            inner.reconnect_count = u32::MAX - 1;
        }
        cache.record_reconnect();
        cache.record_reconnect();
        assert_eq!(cache.snapshot().reconnect_count, u32::MAX);
    }

    // --- Restore after an unclean shutdown -----------------------------------

    #[test]
    fn default_snapshot_reports_no_restore() {
        assert!(!WarrenStatusSnapshot::default().restored_after_unclean_shutdown);
        assert!(
            !WarrenStatusCache::new()
                .snapshot()
                .restored_after_unclean_shutdown
        );
    }

    #[test]
    fn record_restore_activates_snapshot_and_broadcasts() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.record_restored_after_unclean_shutdown();
        assert!(rx.has_changed().unwrap_or(false));
        assert!(cache.snapshot().restored_after_unclean_shutdown);
    }

    /// The flag survives until the user takes control, with no timer: it is
    /// cleared by an explicit connect or disconnect, never by elapsed time.
    /// A machine can sit untouched for hours after the boot that restored it,
    /// and an expiring flag would erase the one explanation the user needs.
    #[test]
    fn clear_restore_deactivates_snapshot_and_broadcasts() {
        let cache = WarrenStatusCache::new();
        cache.record_restored_after_unclean_shutdown();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.clear_restored_after_unclean_shutdown();
        assert!(rx.has_changed().unwrap_or(false));
        assert!(!cache.snapshot().restored_after_unclean_shutdown);
    }

    // --- Exit maintenance migration (ADR 36 banner) --------------------------

    #[test]
    fn default_snapshot_has_no_maintenance_migration() {
        assert!(!WarrenStatusSnapshot::default().maintenance_migration_active);
        assert!(
            !WarrenStatusCache::new()
                .snapshot()
                .maintenance_migration_active
        );
    }

    #[test]
    fn record_maintenance_migration_activates_snapshot() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.record_maintenance_migration();
        assert!(rx.has_changed().unwrap_or(false));
        assert!(cache.snapshot().maintenance_migration_active);
    }

    #[test]
    fn maintenance_active_expires_after_ttl() {
        let now = Instant::now();
        assert!(!maintenance_active(None, now));
        assert!(maintenance_active(Some(now), now));
        let inside = now
            .checked_sub(MAINTENANCE_MIGRATION_TTL - Duration::from_secs(1))
            .expect("clock supports subtraction");
        assert!(maintenance_active(Some(inside), now));
        let expired = now
            .checked_sub(MAINTENANCE_MIGRATION_TTL + Duration::from_secs(1))
            .expect("clock supports subtraction");
        assert!(!maintenance_active(Some(expired), now));
    }

    // --- Port-conflict migration cancellation -------------------

    #[test]
    fn default_snapshot_has_no_port_migration_cancellation() {
        assert_eq!(
            WarrenStatusSnapshot::default().port_migration_cancellations,
            0
        );
        assert_eq!(
            WarrenStatusCache::new()
                .snapshot()
                .port_migration_cancellations,
            0
        );
    }

    #[test]
    fn record_port_migration_cancelled_bumps_counter_and_broadcasts() {
        // C5: the UI toasts "migration postponed, port kept" on each
        // increment, so the record must both bump and push.
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.record_port_migration_cancelled();
        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(cache.snapshot().port_migration_cancellations, 1);
        cache.record_port_migration_cancelled();
        assert_eq!(cache.snapshot().port_migration_cancellations, 2);
    }

    #[test]
    fn record_port_migration_cancelled_opens_the_display_window() {
        // The UI banner keys on the windowed flag (same TTL discipline
        // as the maintenance banner: self-expiring, rebroadcast-driven).
        let cache = WarrenStatusCache::new();
        assert!(!cache.snapshot().port_migration_cancellation_active);
        cache.record_port_migration_cancelled();
        assert!(cache.snapshot().port_migration_cancellation_active);
    }

    #[test]
    fn record_port_migration_cancelled_saturates_at_u32_max() {
        let cache = WarrenStatusCache::new();
        {
            let mut inner = cache.state.write().unwrap();
            inner.port_migration_cancellations = u32::MAX - 1;
        }
        cache.record_port_migration_cancelled();
        cache.record_port_migration_cancelled();
        assert_eq!(cache.snapshot().port_migration_cancellations, u32::MAX);
    }

    #[test]
    fn rebroadcast_reemits_current_snapshot() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.rebroadcast();
        // The expiry timer relies on an unconditional re-send so the UI
        // observes the active -> inactive flip without a state change.
        assert!(rx.has_changed().unwrap_or(false));
    }

    // --- NAT-PMP surface ----------------------------------------------------

    /// Build a rule id for tests (UDP on the given internal port).
    fn rule(internal_port: u16) -> NatPmpRuleId {
        NatPmpRuleId {
            internal_port,
            protocol: NatPmpProto::Udp,
        }
    }

    /// The state of the single mapping in the snapshot (panics if not
    /// exactly one).
    fn only_state(cache: &WarrenStatusCache) -> NatPmpStateSnapshot {
        let mappings = cache.snapshot().nat_pmp_mappings;
        assert_eq!(mappings.len(), 1, "expected exactly one mapping");
        mappings[0].state.clone()
    }

    fn mapped(external_port: u16) -> NatPmpEvent {
        NatPmpEvent::Mapped {
            external_port,
            lifetime_secs: 3600,
            attempts_remaining: None,
            window_reset_secs: 0,
        }
    }

    /// A judge that answers `verdict` for every port, and records the ports
    /// it was asked about.
    fn judging(
        verdict: std::sync::Arc<std::sync::Mutex<crate::warren_forward_holder::Verdict>>,
        asked: std::sync::Arc<std::sync::Mutex<Vec<crate::warren_forward_holder::PortQuery>>>,
    ) -> ForwardJudge {
        ForwardJudge(std::sync::Arc::new(move |queries, _routes| {
            asked.lock().unwrap().extend_from_slice(queries);
            vec![verdict.lock().unwrap().clone(); queries.len()]
        }))
    }

    #[test]
    fn a_rule_whose_port_an_application_outside_the_tunnel_holds_says_so() {
        use crate::warren_forward_holder::{HeldOutside, Verdict};
        let cache = WarrenStatusCache::new();
        let verdict = std::sync::Arc::new(std::sync::Mutex::new(Verdict::Inside));
        let asked = std::sync::Arc::default();
        cache.set_forward_judge(judging(verdict.clone(), asked));
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, Verdict::Inside);

        let excluded = Verdict::Outside(HeldOutside::Excluded {
            app: "peer-app".to_owned(),
        });
        *verdict.lock().unwrap() = excluded.clone();
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, excluded);

        *verdict.lock().unwrap() = Verdict::Inside;
        cache.request_holder_refresh();
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, Verdict::Inside);
    }

    #[test]
    fn a_rule_on_port_zero_is_judged_on_the_port_its_grant_names() {
        use crate::warren_forward_holder::Verdict;
        let cache = WarrenStatusCache::new();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        cache.set_forward_judge(judging(
            std::sync::Arc::new(std::sync::Mutex::new(Verdict::Inside)),
            asked.clone(),
        ));

        cache.record_nat_pmp_event(rule(0), mapped(51413));

        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].port, 51413);
    }

    #[test]
    fn a_rule_that_fails_or_goes_is_no_longer_said_to_be_held() {
        use crate::warren_forward_holder::{HeldOutside, Verdict};
        let cache = WarrenStatusCache::new();
        let excluded = Verdict::Outside(HeldOutside::Excluded {
            app: "peer-app".to_owned(),
        });
        cache.set_forward_judge(judging(
            std::sync::Arc::new(std::sync::Mutex::new(excluded.clone())),
            std::sync::Arc::default(),
        ));
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, excluded);

        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Failed {
                error: "server returned error: OutOfResources".to_owned(),
                reason: NatPmpFailureReason::OutOfResources,
            },
        );
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, Verdict::Untold);

        cache.record_nat_pmp_event(rule(22), mapped(49152));
        cache.record_nat_pmp_event(rule(22), NatPmpEvent::Cancelled);
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::RateLimited {
                retry_after_secs: 5,
            },
        );
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, Verdict::Untold);
    }

    #[test]
    fn a_request_racing_the_end_of_a_run_starts_the_next_one() {
        // The requester read RUNNING; the run then ended. Left on AGAIN with
        // no runner, nothing would ever judge again until a restart.
        let flight = SingleFlight::new();
        assert!(flight.request().1, "the first request runs");
        let upto = flight.begin();

        let mut run_ends = Some(|| {
            assert!(!flight.finish(upto), "the run ends with nothing pending");
        });
        let (_, runs) = flight.request_with(&mut || {
            if let Some(end) = run_ends.take() {
                end();
            }
        });

        assert!(runs, "the request that lost the race runs itself");
        assert!(!flight.request().1, "and one runner is enough");
    }

    #[test]
    fn a_judge_that_panics_does_not_stop_the_judgements() {
        use crate::warren_forward_holder::Verdict;
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        let judge = ForwardJudge(std::sync::Arc::new(move |queries, _routes| {
            if counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                panic!("a judge that fails");
            }
            vec![Verdict::Inside; queries.len()]
        }));

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cache.set_forward_judge(judge);
        }));
        assert!(panicked.is_err());
        cache.request_holder_refresh();

        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, Verdict::Inside);
    }

    #[tokio::test]
    async fn a_client_whose_judgement_does_not_come_in_time_is_told_so() {
        use crate::warren_forward_holder::Verdict;
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        cache.set_forward_judge(ForwardJudge(std::sync::Arc::new(|queries, _routes| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            vec![Verdict::Inside; queries.len()]
        })));

        assert!(
            !cache
                .judge_holders_and_wait(std::time::Duration::from_millis(10))
                .await
        );
        assert!(
            cache
                .judge_holders_and_wait(std::time::Duration::from_secs(10))
                .await
        );
    }

    #[tokio::test]
    async fn with_no_rule_nothing_is_judged_nor_waited_for() {
        let cache = WarrenStatusCache::new();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        cache.set_forward_judge(ForwardJudge(std::sync::Arc::new(
            move |queries, _routes| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_secs(5));
                vec![crate::warren_forward_holder::Verdict::Inside; queries.len()]
            },
        )));

        let started = std::time::Instant::now();
        assert!(
            cache
                .judge_holders_and_wait(std::time::Duration::from_secs(10))
                .await
        );

        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// Reads that follow each other within a second and a half reuse the
    /// judgement the first asked for; an event between them, or a longer
    /// pause, judges again. The owner-only rule is the caller's, unchanged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sequential_reads_reuse_a_fresh_judgement_until_an_event() {
        let cache = WarrenStatusCache::new();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        cache.set_forward_judge(ForwardJudge(std::sync::Arc::new(
            move |queries, _routes| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                vec![crate::warren_forward_holder::Verdict::Inside; queries.len()]
            },
        )));
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        let read = || cache.judge_holders_and_wait(std::time::Duration::from_secs(10));
        let judged = || calls.load(std::sync::atomic::Ordering::SeqCst);

        assert!(read().await);
        let first = judged();
        assert!(read().await);
        assert!(read().await);
        assert_eq!(judged(), first, "back-to-back reads reuse the judgement");

        cache.request_holder_refresh();
        assert!(read().await);
        assert!(judged() > first, "an event asks for a new one");

        let after_event = judged();
        tokio::time::sleep(HOLDERS_REUSED_FOR + std::time::Duration::from_millis(100)).await;
        assert!(read().await);
        assert!(judged() > after_event, "a later read judges again");
    }

    #[test]
    fn requests_during_a_run_make_it_run_once_more() {
        let flight = SingleFlight::new();
        assert!(flight.request().1);
        let upto = flight.begin();
        for _ in 0..5 {
            assert!(!flight.request().1);
        }
        assert!(flight.finish(upto), "once more");
        let upto = flight.begin();
        assert!(!flight.finish(upto), "and no more");
        assert!(flight.request().1, "idle again");
    }

    #[test]
    fn a_request_the_run_began_after_is_covered_and_runs_nothing_more() {
        // An event spawns a run and a read asks before the run's thread has
        // begun: the run covers both, and a second one would judge for nobody.
        let flight = SingleFlight::new();
        assert!(flight.request().1);
        let (pending, runs) = flight.request();
        assert!(!runs);
        let upto = flight.begin();
        assert!(upto >= pending);

        assert!(!flight.finish(upto), "the run covered it");
        assert!(flight.request().1, "idle again");
    }

    #[test]
    fn a_request_made_as_a_covering_run_goes_idle_is_judged_by_it() {
        // The run found every request covered; one more comes in, finds the
        // run still going and leaves the judgement to it. Left idle, the run
        // would drop that request until the next one.
        let flight = SingleFlight::new();
        assert!(flight.request().1);
        assert!(!flight.request().1);
        let upto = flight.begin();

        let mut late = None;
        let again = flight.finish_with(upto, &mut || late = Some(flight.request()));

        assert_eq!(late.map(|(_, runs)| runs), Some(false), "it found the run");
        assert!(again, "so the run judges once more");
        assert!(!flight.request().1, "and one runner is enough");
    }

    /// The read that a judgement's publication wakes returns before the run
    /// that published it is idle again. The next read, within the reuse
    /// window, must not take that run for one still to come and ask for
    /// another judgement.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_read_reuses_a_published_judgement_while_its_run_winds_down() {
        use std::sync::atomic::Ordering;
        let cache = WarrenStatusCache::new();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        cache.set_forward_judge(ForwardJudge(std::sync::Arc::new(
            move |queries, _routes| {
                counted.fetch_add(1, Ordering::SeqCst);
                vec![crate::warren_forward_holder::Verdict::Inside; queries.len()]
            },
        )));
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        assert!(
            cache
                .judge_holders_and_wait(std::time::Duration::from_secs(10))
                .await
        );
        // Every run has ended: hold the flight where a run stands between
        // publishing its judgement and going idle.
        while cache.holder_judgements.state.load(Ordering::Acquire) != FLIGHT_IDLE {
            std::thread::yield_now();
        }
        let judged = calls.load(Ordering::SeqCst);
        cache
            .holder_judgements
            .state
            .store(FLIGHT_RUNNING, Ordering::Release);

        let reused = cache
            .judge_holders_and_wait(std::time::Duration::from_millis(500))
            .await;

        cache
            .holder_judgements
            .state
            .store(FLIGHT_IDLE, Ordering::Release);
        assert!(reused, "the read reuses the judgement already published");
        assert_eq!(calls.load(Ordering::SeqCst), judged);
    }

    #[tokio::test]
    async fn a_client_that_waits_reads_the_judgement_it_asked_for() {
        use crate::warren_forward_holder::{HeldOutside, Verdict};
        let cache = WarrenStatusCache::new();
        let excluded = Verdict::Outside(HeldOutside::Excluded {
            app: "peer-app".to_owned(),
        });
        let verdict = std::sync::Arc::new(std::sync::Mutex::new(Verdict::Inside));
        let answer = verdict.clone();
        cache.set_forward_judge(ForwardJudge(std::sync::Arc::new(
            move |queries, _routes| {
                // A slow `/proc` walk.
                std::thread::sleep(std::time::Duration::from_millis(50));
                vec![answer.lock().unwrap().clone(); queries.len()]
            },
        )));
        cache.record_nat_pmp_event(rule(22), mapped(49152));
        *verdict.lock().unwrap() = excluded.clone();

        cache
            .judge_holders_and_wait(std::time::Duration::from_secs(10))
            .await;

        assert_eq!(cache.snapshot().nat_pmp_mappings[0].holder, excluded);
    }

    #[test]
    fn default_snapshot_has_no_nat_pmp_mappings() {
        let s = WarrenStatusSnapshot::default();
        assert!(s.nat_pmp_mappings.is_empty());
    }

    #[test]
    fn record_nat_pmp_mapped_event_updates_state_to_mapped() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 49152,
                lifetime_secs: 3600,
                attempts_remaining: Some(4),
                window_reset_secs: 0,
            },
        );
        let m = &cache.snapshot().nat_pmp_mappings[0];
        assert_eq!(m.internal_port, 22);
        match &m.state {
            NatPmpStateSnapshot::Mapped {
                external_port,
                lifetime_secs,
                attempts_remaining,
                window_reset_secs,
            } => {
                assert_eq!(*external_port, 49152);
                assert_eq!(*lifetime_secs, 3600);
                assert_eq!(*attempts_remaining, Some(4));
                assert_eq!(*window_reset_secs, 0);
            }
            other => panic!("expected Mapped, got {other:?}"),
        }
    }

    #[test]
    fn late_subscriber_initial_snapshot_carries_events_recorded_while_unobserved() {
        // Headless daemon (no GUI stream): the cache has ZERO receivers
        // when the refresh loop delivers Mapped. `watch::Sender::send`
        // refuses to store a value on a receiverless channel, so every
        // later one-shot `port-forward status` subscription was served
        // the stale default snapshot ("No active mappings") while the
        // exit held a granted mapping. A subscriber arriving after the
        // event must see it in the stream's initial value.
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(40000),
            NatPmpEvent::Mapped {
                external_port: 64163,
                lifetime_secs: 3600,
                attempts_remaining: None,
                window_reset_secs: 0,
            },
        );
        let rx = cache.subscribe();
        let snap = rx.borrow();
        assert_eq!(
            snap.nat_pmp_mappings.len(),
            1,
            "a late subscriber's initial snapshot must carry the mapping"
        );
        assert!(
            matches!(
                snap.nat_pmp_mappings[0].state,
                NatPmpStateSnapshot::Mapped {
                    external_port: 64163,
                    ..
                }
            ),
            "expected the Mapped state, got {:?}",
            snap.nat_pmp_mappings[0].state
        );
    }

    #[test]
    fn record_nat_pmp_two_rules_yields_two_sorted_mappings() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(8080),
            NatPmpEvent::Mapped {
                external_port: 50000,
                lifetime_secs: 60,
                attempts_remaining: None,
                window_reset_secs: 0,
            },
        );
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 49152,
                lifetime_secs: 60,
                attempts_remaining: None,
                window_reset_secs: 0,
            },
        );
        let mappings = cache.snapshot().nat_pmp_mappings;
        assert_eq!(mappings.len(), 2);
        // Sorted by internal_port ascending.
        assert_eq!(mappings[0].internal_port, 22);
        assert_eq!(mappings[1].internal_port, 8080);
    }

    #[test]
    fn record_nat_pmp_rate_limited_event_updates_state_with_retry_after() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::RateLimited {
                retry_after_secs: 47,
            },
        );
        match only_state(&cache) {
            NatPmpStateSnapshot::RateLimited { retry_after_secs } => {
                assert_eq!(retry_after_secs, 47);
            }
            other => panic!("expected RateLimited, got {other:?}"),
        }
    }

    #[test]
    fn record_nat_pmp_renewed_event_updates_state_keeps_lifetime_fresh() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 49152,
                lifetime_secs: 3600,
                attempts_remaining: Some(4),
                window_reset_secs: 0,
            },
        );
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Renewed {
                external_port: 49152,
                lifetime_secs: 3600,
                attempts_remaining: Some(3),
                window_reset_secs: 12,
            },
        );
        match only_state(&cache) {
            NatPmpStateSnapshot::Mapped {
                external_port,
                lifetime_secs,
                ..
            } => {
                assert_eq!(external_port, 49152);
                assert_eq!(lifetime_secs, 3600);
            }
            other => panic!("expected Mapped after Renewed, got {other:?}"),
        }
    }

    #[test]
    fn record_nat_pmp_failed_event_updates_state_and_surfaces_error() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Failed {
                error: "server returned error: OutOfResources".to_owned(),
                reason: NatPmpFailureReason::OutOfResources,
            },
        );
        match only_state(&cache) {
            NatPmpStateSnapshot::Failed { error, reason } => {
                assert!(
                    error.contains("OutOfResources"),
                    "error must propagate: {error}"
                );
                assert_eq!(reason, NatPmpFailureReason::OutOfResources);
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn a_refusal_is_recorded_with_its_meaning_and_its_retry() {
        let cache = WarrenStatusCache::new();

        cache.record_nat_pmp_refusal(rule(22), NatPmpRefusal::NoEntitlement, 30);

        assert_eq!(
            only_state(&cache),
            NatPmpStateSnapshot::Refused {
                refusal: NatPmpRefusal::NoEntitlement,
                retry_in_secs: 30,
            }
        );
    }

    #[test]
    fn record_nat_pmp_cancelled_removes_only_that_rule() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 49152,
                lifetime_secs: 3600,
                attempts_remaining: Some(4),
                window_reset_secs: 0,
            },
        );
        cache.record_nat_pmp_event(
            rule(8080),
            NatPmpEvent::Mapped {
                external_port: 50000,
                lifetime_secs: 3600,
                attempts_remaining: Some(4),
                window_reset_secs: 0,
            },
        );
        cache.record_nat_pmp_event(rule(22), NatPmpEvent::Cancelled);
        let mappings = cache.snapshot().nat_pmp_mappings;
        assert_eq!(mappings.len(), 1, "only rule 22 removed");
        assert_eq!(mappings[0].internal_port, 8080);
    }

    #[test]
    fn set_nat_pmp_requesting_then_mapped_round_trip() {
        let cache = WarrenStatusCache::new();
        cache.set_nat_pmp_requesting(&[rule(22)], NatPmpRequestOrigin::SettingsChanged);
        assert_eq!(only_state(&cache), NatPmpStateSnapshot::Requesting);
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 60000,
                lifetime_secs: 60,
                attempts_remaining: Some(5),
                window_reset_secs: 0,
            },
        );
        assert!(matches!(
            only_state(&cache),
            NatPmpStateSnapshot::Mapped {
                external_port: 60000,
                lifetime_secs: 60,
                ..
            }
        ));
    }

    #[test]
    fn set_nat_pmp_requesting_drops_removed_rules_and_keeps_mapped() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 60000,
                lifetime_secs: 60,
                attempts_remaining: Some(5),
                window_reset_secs: 0,
            },
        );
        // Reconcile to a set that drops rule 22 and adds rule 8080.
        cache.set_nat_pmp_requesting(&[rule(8080)], NatPmpRequestOrigin::SettingsChanged);
        let mappings = cache.snapshot().nat_pmp_mappings;
        assert_eq!(mappings.len(), 1);
        assert_eq!(mappings[0].internal_port, 8080);
        assert_eq!(mappings[0].state, NatPmpStateSnapshot::Requesting);
    }

    #[test]
    fn set_nat_pmp_requesting_preserves_existing_mapped_state() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 60000,
                lifetime_secs: 60,
                attempts_remaining: Some(5),
                window_reset_secs: 0,
            },
        );
        // Re-asserting the same rule set must NOT flip 22 back to Requesting.
        cache.set_nat_pmp_requesting(&[rule(22)], NatPmpRequestOrigin::SettingsChanged);
        assert!(matches!(
            only_state(&cache),
            NatPmpStateSnapshot::Mapped { .. }
        ));
    }

    #[test]
    fn set_nat_pmp_requesting_on_a_new_tunnel_drops_a_stale_mapped() {
        let cache = WarrenStatusCache::new();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 60000,
                lifetime_secs: 60,
                attempts_remaining: Some(5),
                window_reset_secs: 0,
            },
        );
        // The exit allocates per session, so the previous tunnel's grant is
        // gone whatever the client last heard: the new tunnel's own answer
        // is the only thing that may put the rule back into `Mapped`.
        cache.set_nat_pmp_requesting(&[rule(22)], NatPmpRequestOrigin::NewTunnel);
        assert_eq!(only_state(&cache), NatPmpStateSnapshot::Requesting);
    }

    #[test]
    fn set_nat_pmp_disabled_idempotent_when_already_empty() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        // No mappings by default; another disable must not push.
        cache.set_nat_pmp_disabled();
        assert!(!rx.has_changed().unwrap_or(false));
    }

    // --- Auto-recovery attribution ---------------------------------

    use TunnelStateKind::*;

    #[test]
    fn offline_block_then_reconnect_counts_one_recovery() {
        // Connected -> Error(IsOffline, grace expired) -> Connecting
        // (online edge) -> Connected: the exact poka/topic-37 flow.
        let (p, c) = auto_recovery_step(false, Connected, Error, true);
        assert!(p && !c);
        let (p, c) = auto_recovery_step(p, Error, Connecting, true);
        assert!(p && !c);
        let (p, c) = auto_recovery_step(p, Connecting, Connected, true);
        assert!(!p);
        assert!(
            c,
            "reaching Connected out of an offline block is a recovery"
        );
    }

    #[test]
    fn tunnel_dying_under_us_then_recovering_counts() {
        // Session-liveness escalation: Connected -> Connecting directly
        // (no Disconnecting edge), then Connected again.
        let (p, c) = auto_recovery_step(false, Connected, Connecting, true);
        assert!(p && !c);
        let (p, c) = auto_recovery_step(p, Connecting, Connected, true);
        assert!(!p);
        assert!(c);
    }

    #[test]
    fn user_reconnect_does_not_count() {
        // Button / relay change: Connected -> Disconnecting ->
        // Connecting -> Connected. Never arms the flag.
        let (p, c) = auto_recovery_step(false, Connected, Disconnecting, true);
        assert!(!p && !c);
        let (p, c) = auto_recovery_step(p, Disconnecting, Connecting, true);
        assert!(!p && !c);
        let (p, c) = auto_recovery_step(p, Connecting, Connected, true);
        assert!(!p && !c);
    }

    #[test]
    fn manual_disconnect_clears_the_pending_flag() {
        let (p, _) = auto_recovery_step(false, Connected, Error, true);
        assert!(p);
        let (p, c) = auto_recovery_step(p, Error, Disconnected, true);
        assert!(!p && !c);
        // A later manual connect must not count as a recovery.
        let (p, c) = auto_recovery_step(p, Connecting, Connected, true);
        assert!(!p && !c);
    }

    #[test]
    fn error_while_unsecured_never_arms() {
        let (p, c) = auto_recovery_step(false, Connected, Error, false);
        assert!(!p && !c);
    }

    // --- Host offline surface -------------------------------------

    #[test]
    fn default_snapshot_reports_host_online() {
        assert!(!WarrenStatusSnapshot::default().host_offline);
        assert!(!WarrenStatusCache::new().snapshot().host_offline);
    }

    #[test]
    fn set_host_offline_pushes_edge_and_clears_on_online() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_host_offline(true);
        assert!(rx.has_changed().unwrap_or(false));
        assert!(rx.borrow_and_update().host_offline);
        cache.set_host_offline(false);
        assert!(rx.has_changed().unwrap_or(false));
        assert!(!rx.borrow_and_update().host_offline);
    }

    #[test]
    fn the_pin_fallback_reaches_subscribers_on_each_edge_only() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        cache.set_pin_fallback(true);
        assert!(rx.has_changed().unwrap_or(false));
        assert!(rx.borrow_and_update().pin_fallback_active);
        cache.set_pin_fallback(true);
        assert!(!rx.has_changed().unwrap_or(false));
        cache.set_pin_fallback(false);
        assert!(!rx.borrow_and_update().pin_fallback_active);
    }

    #[test]
    fn set_host_offline_idempotent_same_verdict() {
        // Route-event storms repeat the same verdict; the stream must
        // not be spammed with identical snapshots.
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_host_offline(false);
        assert!(!rx.has_changed().unwrap_or(false));
        cache.set_host_offline(true);
        rx.borrow_and_update();
        cache.set_host_offline(true);
        assert!(!rx.has_changed().unwrap_or(false));
    }

    // --- Token issuer clock refusal ---------------------------------

    #[test]
    fn an_unconfirmed_revocation_is_pushed_once_and_cleared() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        assert!(!rx.borrow_and_update().device_revocation_unconfirmed);

        assert!(cache.set_device_revocation_unconfirmed(true));
        assert!(rx.borrow_and_update().device_revocation_unconfirmed);
        assert!(
            !cache.set_device_revocation_unconfirmed(true),
            "a second refusal changes nothing"
        );
        assert!(!rx.has_changed().unwrap());

        assert!(cache.set_device_revocation_unconfirmed(false));
        assert!(!rx.borrow_and_update().device_revocation_unconfirmed);
    }

    #[test]
    fn a_closed_account_is_pushed_once_and_cleared() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        assert!(!rx.borrow_and_update().account_closed);

        assert!(cache.set_account_closed(true));
        assert!(rx.borrow_and_update().account_closed);
        assert!(
            !cache.set_account_closed(true),
            "a second answer changes nothing"
        );
        assert!(!rx.has_changed().unwrap());

        assert!(cache.set_account_closed(false));
        assert!(!rx.borrow_and_update().account_closed);
    }

    #[test]
    fn default_snapshot_reports_no_token_clock_skew() {
        assert_eq!(WarrenStatusSnapshot::default().token_clock_skew, None);
        assert_eq!(WarrenStatusCache::new().snapshot().token_clock_skew, None);
    }

    #[test]
    fn a_clock_refusal_is_pushed_and_a_successful_refresh_drops_it() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        let skew = TokenClockSkew {
            offset_secs: Some(-300),
        };
        cache.set_token_clock_skew(Some(skew));
        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(rx.borrow_and_update().token_clock_skew, Some(skew));
        cache.set_token_clock_skew(None);
        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(rx.borrow_and_update().token_clock_skew, None);
    }

    #[test]
    fn an_unchanged_clock_verdict_is_not_pushed_again() {
        // Every failed refresh round repeats the verdict; the stream must not
        // repaint the banner for an identical one.
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        let skew = TokenClockSkew { offset_secs: None };
        cache.set_token_clock_skew(Some(skew));
        rx.borrow_and_update();
        cache.set_token_clock_skew(Some(skew));
        assert!(!rx.has_changed().unwrap_or(false));
    }

    // --- Exit egress surface -----------------------

    #[test]
    fn default_snapshot_reports_egress_alive() {
        assert!(!WarrenStatusSnapshot::default().exit_egress_dead);
        assert!(!WarrenStatusCache::new().snapshot().exit_egress_dead);
    }

    #[test]
    fn set_exit_egress_dead_pushes_edge_and_clears_on_recovery() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_exit_egress_dead(true);
        assert!(rx.has_changed().unwrap_or(false));
        assert!(rx.borrow_and_update().exit_egress_dead);
        cache.set_exit_egress_dead(false);
        assert!(rx.has_changed().unwrap_or(false));
        assert!(!rx.borrow_and_update().exit_egress_dead);
    }

    #[test]
    fn set_exit_egress_dead_idempotent_same_verdict() {
        // The probe publishes on edges, but a defensive daemon-side
        // clear (tunnel leaving Connected) may repeat the verdict; the
        // stream must not be spammed with identical snapshots.
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_exit_egress_dead(false);
        assert!(!rx.has_changed().unwrap_or(false));
        cache.set_exit_egress_dead(true);
        rx.borrow_and_update();
        cache.set_exit_egress_dead(true);
        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn set_exit_egress_dead_does_not_perturb_host_offline() {
        // The two "interrupted" causes are independent bits: an egress
        // verdict must never mask or clear the offline monitor's.
        let cache = WarrenStatusCache::new();
        cache.set_host_offline(true);
        cache.set_exit_egress_dead(true);
        let s = cache.snapshot();
        assert!(s.host_offline && s.exit_egress_dead);
        cache.set_exit_egress_dead(false);
        assert!(cache.snapshot().host_offline, "host_offline untouched");
    }

    // --- Network info surface --------------------------------------

    fn beta_network_info() -> NetworkInfoSnapshot {
        NetworkInfoSnapshot {
            environment: "beta".to_owned(),
            degraded: true,
            default_rate_bps: Some(20_000_000),
            payments_enabled: false,
        }
    }

    #[test]
    fn default_snapshot_has_no_network_info() {
        assert!(WarrenStatusSnapshot::default().network_info.is_none());
        assert!(WarrenStatusCache::new().snapshot().network_info.is_none());
    }

    #[test]
    fn set_network_info_pushes_payload_to_subscribers() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_network_info(Some(beta_network_info()));
        assert!(rx.has_changed().unwrap_or(false));
        let snap = rx.borrow_and_update().clone();
        assert_eq!(snap.network_info, Some(beta_network_info()));
    }

    #[test]
    fn set_network_info_idempotent_same_payload() {
        // The refresh loop re-fetches periodically; an unchanged
        // descriptor must not spam the status stream.
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_network_info(Some(beta_network_info()));
        rx.borrow_and_update();
        cache.set_network_info(Some(beta_network_info()));
        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn set_network_info_does_not_perturb_other_fields() {
        let cache = WarrenStatusCache::new();
        cache.record_reconnect();
        cache.set_network_info(Some(beta_network_info()));
        let snap = cache.snapshot();
        assert_eq!(snap.reconnect_count, 1);
        assert_eq!(snap.network_info, Some(beta_network_info()));
    }

    // --- Failover surface ---------------------------------------

    #[test]
    fn default_snapshot_has_failover_count_zero_and_age_none() {
        let s = WarrenStatusSnapshot::default();
        assert_eq!(s.failover_count, 0);
        assert_eq!(s.last_failover_age, None);
    }

    #[test]
    fn record_failover_bumps_counter_and_resets_age() {
        let cache = WarrenStatusCache::new();
        cache.record_failover();
        let snap = cache.snapshot();
        assert_eq!(snap.failover_count, 1, "first failover bumps from 0 -> 1");
        let age = snap
            .last_failover_age
            .expect("last_failover_age must be Some after record_failover");
        assert!(age < Duration::from_secs(1));
    }

    #[test]
    fn record_failover_increments_monotonically() {
        let cache = WarrenStatusCache::new();
        cache.record_failover();
        cache.record_failover();
        cache.record_failover();
        assert_eq!(cache.snapshot().failover_count, 3);
    }

    #[test]
    fn record_failover_saturates_at_u32_max() {
        let cache = WarrenStatusCache::new();
        {
            let mut inner = cache.state.write().unwrap();
            inner.failover_count = u32::MAX - 1;
        }
        cache.record_failover();
        cache.record_failover();
        assert_eq!(cache.snapshot().failover_count, u32::MAX);
    }

    #[test]
    fn subscribe_yields_snapshot_on_record_failover() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.record_failover();
        assert!(rx.has_changed().unwrap_or(false));
        let s = rx.borrow_and_update();
        assert_eq!(s.failover_count, 1);
    }

    // --- Pubkey-mismatch surface --------------------

    fn make_mismatch() -> PubkeyMismatchPending {
        PubkeyMismatchPending {
            exit_id_hex: "aa".repeat(16),
            pinned_pubkey_hex: "bb".repeat(32),
            observed_pubkey_hex: "cc".repeat(32),
            country_code: "fr".to_owned(),
            city: "Paris".to_owned(),
        }
    }

    #[test]
    fn default_snapshot_has_no_pubkey_mismatch_pending() {
        assert!(
            WarrenStatusSnapshot::default()
                .pubkey_mismatch_pending
                .is_none()
        );
    }

    #[test]
    fn set_pubkey_mismatch_pending_pushes_payload_and_clears_on_clear() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        let mismatch = make_mismatch();
        cache.set_pubkey_mismatch_pending(mismatch.clone());
        assert!(rx.has_changed().unwrap_or(false));
        let snap_set = rx.borrow_and_update().clone();
        assert_eq!(snap_set.pubkey_mismatch_pending.as_ref(), Some(&mismatch));
        cache.clear_pubkey_mismatch_pending();
        assert!(rx.has_changed().unwrap_or(false));
        let snap_clear = rx.borrow_and_update().clone();
        assert!(snap_clear.pubkey_mismatch_pending.is_none());
    }

    #[test]
    fn set_pubkey_mismatch_pending_idempotent_same_payload() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        let mismatch = make_mismatch();
        cache.set_pubkey_mismatch_pending(mismatch.clone());
        rx.borrow_and_update();
        cache.set_pubkey_mismatch_pending(mismatch);
        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn clear_pubkey_mismatch_pending_idempotent_when_already_clear() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.clear_pubkey_mismatch_pending();
        assert!(!rx.has_changed().unwrap_or(false));
    }

    #[test]
    fn record_failover_does_not_perturb_reconnect_count_or_nat_pmp() {
        let cache = WarrenStatusCache::new();
        cache.record_reconnect();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 60123,
                lifetime_secs: 3600,
                attempts_remaining: Some(4),
                window_reset_secs: 0,
            },
        );
        cache.record_failover();
        let s = cache.snapshot();
        assert_eq!(s.failover_count, 1);
        assert_eq!(
            s.reconnect_count, 1,
            "failover must not touch reconnect counter"
        );
        assert!(
            matches!(
                s.nat_pmp_mappings.first().map(|m| &m.state),
                Some(NatPmpStateSnapshot::Mapped {
                    external_port: 60123,
                    ..
                })
            ),
            "failover must not touch nat_pmp state"
        );
    }

    fn foreign(name: &str, outranks_us: bool, asserting: bool) -> ForeignEnvSnapshot {
        ForeignEnvSnapshot {
            name: name.to_owned(),
            outranks_us,
            asserting,
        }
    }

    /// The UI must be able to render the whole picture from one snapshot:
    /// every other environment, whether it outranks this build, and whether
    /// it is asserting, plus the yield and whether it can be cleared now.
    #[test]
    fn set_env_arbitration_publishes_every_environment_and_the_yield() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        let envs = vec![foreign("prod", true, true), foreign("staging", true, false)];
        let held = Some(EnvYieldSnapshot {
            yielded_to: "prod".to_owned(),
            restorable: false,
        });
        cache.set_env_arbitration(envs.clone(), held.clone());

        assert!(rx.has_changed().unwrap_or(false));
        let snap = rx.borrow_and_update().clone();
        assert_eq!(snap.foreign_environments, envs);
        assert_eq!(snap.env_yield, held);
    }

    /// Idempotent like `set_notices`: the watcher republishes on every
    /// observation, and most observations change nothing.
    #[test]
    fn set_env_arbitration_is_idempotent_on_an_unchanged_snapshot() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        let envs = vec![foreign("prod", true, false)];
        cache.set_env_arbitration(envs.clone(), None);
        rx.borrow_and_update();
        cache.set_env_arbitration(envs, None);
        assert!(
            !rx.has_changed().unwrap_or(false),
            "an unchanged arbitration snapshot must not wake the UI"
        );
    }

    fn card(
        id: &str,
        code: Option<&str>,
    ) -> crate::warren_announcements_updater::DisplayAnnouncement {
        crate::warren_announcements_updater::DisplayAnnouncement {
            id: id.to_owned(),
            headline: "Warren production is open".to_owned(),
            body: "One free month on production.".to_owned(),
            level: crate::warren_notices_updater::NoticeLevel::Info,
            cta: None,
            voucher_code: code.map(str::to_owned),
        }
    }

    /// The renderer needs the whole card from one snapshot, the account's
    /// own code included, because there is no second query it could make.
    #[test]
    fn set_announcements_publishes_the_cards_and_the_account_code() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        let cards = vec![card("a1", Some("ABCDEFGHJKMNPQRS"))];
        cache.set_announcements(cards.clone());

        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(rx.borrow_and_update().announcements, cards);
    }

    /// Idempotent like `set_notices`: the updater re-publishes on every
    /// refresh, including every `304`, and an identical set must not wake
    /// the UI.
    #[test]
    fn set_announcements_is_idempotent_on_an_unchanged_set() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        let cards = vec![card("a1", None)];
        cache.set_announcements(cards.clone());
        rx.borrow_and_update();
        cache.set_announcements(cards);

        assert!(
            !rx.has_changed().unwrap_or(false),
            "an unchanged announcement set must not wake the UI"
        );
    }

    /// The empty vector is a meaningful value: it is how a withdrawal, an
    /// expiry or a failed verification clears the card.
    #[test]
    fn set_announcements_clears_the_card_with_the_empty_set() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_announcements(vec![card("a1", None)]);
        rx.borrow_and_update();

        cache.set_announcements(Vec::new());

        assert!(rx.has_changed().unwrap_or(false));
        assert!(rx.borrow_and_update().announcements.is_empty());
    }

    /// A subscriber that was shown a redacted snapshot has to be given the
    /// same state again once it may see all of it, and nothing else would
    /// wake it: the state itself has not moved.
    #[test]
    fn republishing_wakes_the_stream_without_changing_the_state() {
        let cache = WarrenStatusCache::new();
        let cards = vec![card("a1", Some("ABCDEFGHJKMNPQRS"))];
        cache.set_announcements(cards.clone());
        let mut rx = cache.subscribe();
        rx.borrow_and_update();

        cache.republish();

        assert!(rx.has_changed().unwrap_or(false));
        assert_eq!(rx.borrow_and_update().announcements, cards);
    }

    /// A code belongs to one account. The snapshot outlives a logout, so
    /// nothing but this takes it off the screen before the next refresh.
    #[test]
    fn forgetting_the_announcements_takes_this_account_code_off_the_snapshot() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.set_announcements(vec![card("a1", Some("ABCDEFGHJKMNPQRS"))]);
        rx.borrow_and_update();

        cache.forget_announcements();

        assert!(rx.has_changed().unwrap_or(false));
        assert!(rx.borrow_and_update().announcements.is_empty());
    }

    #[test]
    fn default_snapshot_has_no_announcements() {
        assert!(WarrenStatusSnapshot::default().announcements.is_empty());
    }

    /// A fresh daemon has observed nothing and holds no yield, so the very
    /// first snapshot a client reads says exactly that.
    #[test]
    fn default_snapshot_has_no_foreign_environments_and_no_yield() {
        let snap = WarrenStatusSnapshot::default();
        assert!(snap.foreign_environments.is_empty());
        assert_eq!(snap.env_yield, None);
    }

    #[test]
    fn subscribe_yields_snapshot_on_record_nat_pmp_event() {
        let cache = WarrenStatusCache::new();
        let mut rx = cache.subscribe();
        rx.borrow_and_update();
        cache.record_nat_pmp_event(
            rule(22),
            NatPmpEvent::Mapped {
                external_port: 51234,
                lifetime_secs: 60,
                attempts_remaining: Some(5),
                window_reset_secs: 0,
            },
        );
        assert!(rx.has_changed().unwrap_or(false));
        let s = rx.borrow_and_update();
        assert!(matches!(
            s.nat_pmp_mappings.first().map(|m| &m.state),
            Some(NatPmpStateSnapshot::Mapped {
                external_port: 51234,
                ..
            })
        ));
    }
}

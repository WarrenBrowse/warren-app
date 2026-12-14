//! Daemon-side wrapper around the
//! [`warren_discovery_core::WarrenRelaySelector`] crate.
//!
//! Encapsulates the state of the `WarrenRelayList` on the daemon side
//! (loaded from `<cache_dir>/warren-relays.json` and refreshed by
//! `warren_relay_list_updater`), and exposes a
//! stable API for the `ParametersGenerator`. The wrapper returns only
//! the endpoint components (`EndpointId` + `EndpointAddr`); final
//! assembly into `WarrenTunnelParameters` (with `signing_key`,
//! `n_connections`, `features`) is done by
//! [`crate::warren_tunnel_params::assemble_for_attempt`].
//!
//! Dedicated module for two reasons: testable in isolation, and does
//! not import `talpid-warren-tunnel` in the wrapper's public API.

use std::path::Path;
use std::sync::Arc;

use warren_discovery_core::warren_types::{ExitId, WarrenExitAddr, WarrenPubkey};
use warren_discovery_core::{
    ListJudge, ListRead, SelectorError, SignedError, VerifiedRelayList, WarrenRelay,
    WarrenRelayList, WarrenRelayQuery, WarrenRelaySelector, verify_signed_relay_list,
};

/// Errors when loading `warren-relays.json` at boot.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// I/O on the `warren-relays.json` file (path present but
    /// unreadable).
    #[error("failed to read warren relays at {0}: {1}")]
    Io(String, #[source] std::io::Error),

    /// The JSON is invalid, does not have the supported version, or
    /// the server signature does not verify. Wire format v2 mandatory
    /// post fork audit (see `warren_discovery_core::signed`).
    #[error("invalid warren-relays.json at {0}: {1}")]
    Json(String, #[source] SignedError),
}

/// Minimal selection output: the two fields needed to build a
/// `WarrenTunnelParameters` on the caller side. Cloneable so the
/// caller can keep a copy before producing the tunnel parameters.
///
/// Note: post-Quinn migration, `WarrenExitAddr.id` carries the same
/// Ed25519 pubkey as `endpoint_id`. The pair is kept here to preserve
/// the caller's accessor pattern; long-term the duplicate can be
/// dropped once consumers read from `endpoint_addr.id` directly.
#[derive(Debug, Clone)]
pub struct WarrenSelection {
    /// Ed25519 identity of the selected Warren exit.
    pub endpoint_id: WarrenPubkey,

    /// Operator-assigned 16-byte stable identifier for this exit
    /// (signed v3 relay-list field). The TOFU pubkey
    /// pinning verify hook keys its lookup on this value so a
    /// legitimate Ed25519 rotation stays detectable across reconnects.
    pub exit_id: ExitId,

    /// Candidate addresses of the exit (UDP IPv4/IPv6).
    pub endpoint_addr: WarrenExitAddr,

    /// Forensic snapshot threaded through to the TOFU
    /// pin so the renderer modal + `/v1/incidents/pubkey-mismatch`
    /// report carry the user-readable location, not just the pubkey
    /// fingerprint. ISO 3166 alpha-2 code, lower case (matches the
    /// signed relay-list `Location::country_code`).
    pub country_code: String,
    /// Free-form city label captured at selection time.
    pub city: String,

    /// ALPN tokens advertised by the selected exit's v6 ingress
    /// listeners (preference order). Threaded into the tunnel params so
    /// the client offers the exit-driven ALPN instead of a hardcoded
    /// constant. Empty keeps the `ALPN_H3` default.
    pub alpns: Vec<String>,
}

impl From<&WarrenRelay> for WarrenSelection {
    fn from(relay: &WarrenRelay) -> Self {
        Self {
            endpoint_id: relay.endpoint_id(),
            exit_id: relay.exit_id(),
            endpoint_addr: relay.endpoint_addr().clone(),
            country_code: relay.location().country_code().to_owned(),
            city: relay.location().city().to_owned(),
            alpns: relay.dial_alpns(),
        }
    }
}

/// Daemon-side wrapper around `WarrenRelaySelector`.
///
/// Holds an `Arc<WarrenRelaySelector>` to allow thread-safe sharing
/// between the tunnel state machine and the gRPC management
/// interface (future).
#[derive(Debug, Clone)]
pub struct DaemonWarrenRelaySelector {
    inner: Arc<WarrenRelaySelector>,
    /// Raw list kept separately to allow the caller (daemon boot)
    /// to convert it to Mullvad-format `RelayList` and
    /// broadcast it to the Electron GUI via `notify_relay_list`. See
    /// `warren_relay_list_view::to_mullvad_relay_list`.
    list: Arc<WarrenRelayList>,
    /// The list's signed expiry, past which its withdrawals no longer speak
    /// for the fleet (see [`Self::unavailable_exit_ids`]). `None` for a list
    /// built without one.
    expires_at: Option<u64>,
    /// When the list was read from the API, which the contract ages; `None`
    /// when unknown.
    read: Option<ListRead>,
    /// The exits the signed multihop directory names, the fleet the list is
    /// judged over; `None` until a directory is held, when the list is
    /// judged over itself.
    directory: Option<Arc<[DirectoryExit]>>,
    /// The exits the signed list names as evicted: withdrawn whatever the
    /// list's age or expiry, and out of the fleet it is judged over.
    evicted: Arc<[WarrenPubkey]>,
}

/// An exit the signed multihop directory names: its 16-byte id and its
/// Ed25519 key, the key the signed exit list carries it under.
///
/// The same key on both sides: the API keys the list by the SS58 identity an
/// exit's heartbeat authenticates with, and the operator puts the key derived
/// from that exit's mnemonic in the directory's `exit_ed25519_pubkey`
/// (`warren-exit-ed25519-pubkey`). The API joins the two on that equality
/// itself (its TCP-fallback and certificate overlays), but nothing refuses a
/// directory that breaks it, so the daemon counts the matches (see
/// [`directory_coverage`]).
pub type DirectoryExit = ([u8; 16], [u8; 32]);

/// How many of `directory`'s exits `list` carries, as the line the daemon
/// logs (a count, no key), and whether it is a warning: none carried by a
/// non-empty list, when the two disagree on exit keys.
fn directory_coverage(list: &WarrenRelayList, directory: &[DirectoryExit]) -> (bool, String) {
    let listed: std::collections::HashSet<[u8; 32]> = list
        .relays()
        .iter()
        .map(|relay| *relay.endpoint_id().as_bytes())
        .collect();
    let carried = directory
        .iter()
        .filter(|(_, key)| listed.contains(key))
        .count();
    if carried == 0 && !listed.is_empty() && !directory.is_empty() {
        return (
            true,
            format!(
                "Warren exit list: carries none of the {} exits the multihop directory names, so \
                 no listed exit can be selected and the location list shows every exit inactive; \
                 the list and the directory disagree on exit keys",
                directory.len()
            ),
        );
    }
    (
        false,
        format!(
            "Warren exit list: carries {carried} of the {} exits the multihop directory names",
            directory.len()
        ),
    )
}

/// The contract's judge of `list`, read from the API at `read` (`None` when
/// unknown), over the exits `directory` names (the list's own when `None`),
/// past its signed expiry or not. Every daemon consumer of the list asks this
/// one judge, and decides none of the rule itself.
///
/// A directory newer than the list (a cached list kept because the API is out
/// of reach at boot) names exits deployed since that list: absent from it,
/// they are withdrawn while half the fleet is listed fresh, until a list is
/// read. The exits the list names as `evicted` are withdrawn in every shape.
#[must_use]
pub fn judge_list(
    list: &WarrenRelayList,
    directory: Option<&[DirectoryExit]>,
    read: Option<&ListRead>,
    expired: bool,
    evicted: &[WarrenPubkey],
) -> ListJudge {
    let listed = list
        .relays()
        .iter()
        .map(|relay| (*relay.endpoint_id().as_bytes(), relay.marks()));
    let age = read.map_or(u64::MAX, ListRead::age_secs);
    match directory {
        Some(directory) => {
            ListJudge::new(directory.iter().map(|(_, key)| *key), listed, age, expired)
        }
        None => ListJudge::new(
            list.relays()
                .iter()
                .map(|relay| *relay.endpoint_id().as_bytes()),
            listed,
            age,
            expired,
        ),
    }
    .with_evicted(evicted)
}

/// Name of the file containing the locally bootstrapped
/// `WarrenRelayList`. Fixed convention: a future move imposes a
/// cache migration. To be replaced by a periodic fetch to
/// `mullvad-api` once the Warren endpoint is available.
pub const WARREN_RELAYS_FILENAME: &str = "warren-relays.json";

impl DaemonWarrenRelaySelector {
    /// Builds a wrapper from a [`WarrenRelayList`] whose read time is
    /// unknown: no stale mark of it is believed. [`Self::read_at`] says when
    /// it was read.
    #[must_use]
    pub fn new(relays: WarrenRelayList) -> Self {
        let list = Arc::new(relays.clone());
        Self {
            inner: Arc::new(WarrenRelaySelector::new(relays)),
            list,
            expires_at: None,
            read: None,
            directory: None,
            evicted: Arc::new([]),
        }
    }

    /// Builds a wrapper from a list signed to expire at `expires_at` (unix
    /// seconds).
    #[must_use]
    pub fn with_expiry(relays: WarrenRelayList, expires_at: u64) -> Self {
        Self {
            expires_at: Some(expires_at),
            ..Self::new(relays)
        }
    }

    /// Builds the boot selector from the list cached on disk (or baked into
    /// the build), which the boot uses whatever its age; its withdrawals
    /// lapse with its signed expiry like a fetched list's. `read` is the read
    /// time saved beside the cached list
    /// ([`crate::warren_relay_list_updater::saved_read`]), `None` when there
    /// is none for it (a baked list, or a cache an older build wrote).
    #[must_use]
    pub fn from_bootstrap(verified: VerifiedRelayList, read: Option<ListRead>) -> Self {
        let selector =
            Self::with_expiry(verified.relays, verified.expires_at).with_evicted(verified.evicted);
        match read {
            Some(read) => selector.read_at(read),
            None => selector,
        }
    }

    /// The same list, naming the exits of `evicted` as evicted
    /// ([`VerifiedRelayList::evicted`]): never selected, and withdrawn by its
    /// judge whatever its age or expiry.
    #[must_use]
    pub fn with_evicted(self, evicted: Vec<WarrenPubkey>) -> Self {
        Self {
            evicted: evicted.into(),
            ..self
        }
        .rebuilt()
    }

    /// The same list, read from the API at `read`: judged by the contract at
    /// every selection, at its age then.
    #[must_use]
    pub fn read_at(self, read: ListRead) -> Self {
        Self {
            read: Some(read),
            ..self
        }
        .rebuilt()
    }

    /// The same list, judged over the exits the signed multihop directory
    /// names: an exit the directory names and the list no longer carries is
    /// judged too, and the fleet whose fresh share the contract counts is the
    /// directory's.
    #[must_use]
    pub fn with_directory(self, directory: Arc<[DirectoryExit]>) -> Self {
        let (warning, line) = directory_coverage(&self.list, &directory);
        if warning {
            log::warn!("{line}");
        } else {
            log::info!("{line}");
        }
        Self {
            directory: Some(directory),
            ..self
        }
        .rebuilt()
    }

    /// The inner selector over what this one holds. A list of unknown read
    /// time believes no stale mark, and the inner selector picks among
    /// listed exits only, so the directory changes nothing for it then.
    /// The inner selector has no eviction of its own: it is handed the list
    /// and the directory without the evicted exits, which is exactly what
    /// [`ListJudge::with_evicted`] judges.
    fn rebuilt(self) -> Self {
        let kept = |key: &WarrenPubkey| !self.evicted.contains(key);
        let list = WarrenRelayList::new(
            self.list
                .relays()
                .iter()
                .filter(|relay| kept(&relay.endpoint_id()))
                .cloned()
                .collect(),
        );
        let inner = match (self.read, &self.directory) {
            (Some(read), Some(directory)) => WarrenRelaySelector::read_with_directory(
                list,
                directory
                    .iter()
                    .map(|(_, key)| *key)
                    .filter(|key| kept(&WarrenPubkey::from_bytes(*key)))
                    .collect(),
                read,
            ),
            (Some(read), None) => WarrenRelaySelector::read_at(list, read),
            (None, _) => WarrenRelaySelector::new(list),
        };
        Self {
            inner: Arc::new(inner),
            ..self
        }
    }

    /// When the list was read from the API, `None` when unknown.
    #[must_use]
    pub fn read(&self) -> Option<&ListRead> {
        self.read.as_ref()
    }

    /// The exits of the signed multihop directory, when held.
    #[must_use]
    pub fn directory(&self) -> Option<&Arc<[DirectoryExit]>> {
        self.directory.as_ref()
    }

    /// The contract's judge of the list held, at `now_unix`.
    #[must_use]
    pub fn judge(&self, now_unix: u64) -> ListJudge {
        judge_list(
            &self.list,
            self.directory.as_deref(),
            self.read.as_ref(),
            self.expires_at
                .is_some_and(|expires_at| now_unix >= expires_at),
            &self.evicted,
        )
    }

    /// The contract's judge of the list held, now.
    #[must_use]
    pub fn judge_now(&self) -> ListJudge {
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.judge(now_unix)
    }

    /// The exits judged: the directory's, or the list's own without one.
    fn judged_exits(&self) -> Vec<DirectoryExit> {
        match &self.directory {
            Some(directory) => directory.to_vec(),
            None => self
                .list
                .relays()
                .iter()
                .map(|relay| (*relay.exit_id().as_bytes(), *relay.endpoint_id().as_bytes()))
                .collect(),
        }
    }

    /// Read access to the raw `WarrenRelayList` (= what was
    /// passed to [`Self::new`] or loaded from the cache). Used by
    /// the daemon boot to broadcast the list to the GUI via
    /// [`crate::warren_relay_list_view`].
    #[must_use]
    pub fn list(&self) -> &WarrenRelayList {
        &self.list
    }

    /// Read access to the inner [`WarrenRelaySelector`]. Exposed so
    /// callers (multi-exit failover) can invoke selector methods that the
    /// wrapper does not directly mirror (e.g.
    /// `select_failover_alternative`).
    #[must_use]
    pub fn inner(&self) -> &WarrenRelaySelector {
        &self.inner
    }

    /// Returns the relay whose `endpoint_id` matches `pubkey`, or
    /// `None` if the list has no such entry. Failover uses this
    /// to resolve the "previously failed exit's pubkey" back into the
    /// full [`WarrenRelay`] needed by
    /// [`WarrenRelaySelector::select_failover_alternative`].
    #[must_use]
    pub fn relay_by_pubkey(&self, pubkey: &WarrenPubkey) -> Option<&WarrenRelay> {
        self.list
            .relays()
            .iter()
            .find(|r| r.endpoint_id() == *pubkey)
    }

    /// Returns the relay whose `exit_id` matches
    /// the supplied identifier, or `None` if the list has no such
    /// entry. Used by the multi-hop verify hook to recover the
    /// operator-curated `Location` for the exit identified by
    /// `MultiHopConfig::exit::exit_id`. The 16-byte representation is
    /// canonical across both sides (`warrenguard_multihop::session::ExitId`
    /// and `warrenguard_wire::ExitId` share the same byte layout).
    #[must_use]
    pub fn relay_by_exit_id(&self, exit_id: &ExitId) -> Option<&WarrenRelay> {
        self.list.relays().iter().find(|r| r.exit_id() == *exit_id)
    }

    /// Exit ids a client with no session may not dial at `now_unix`, as the
    /// contract's judge says ([`warren_discovery_core::Candidacy::may_dial`]):
    /// drained or parked while the list's signature holds, marked stale while
    /// the list is young and most of the fleet fresh, and named by the
    /// directory but dropped from the list while most of the fleet is fresh.
    /// The signed list is an authenticated reason to move a circuit off an
    /// exit, unlike an in-band dial refusal.
    #[must_use]
    pub fn unavailable_exit_ids(&self, now_unix: u64) -> Vec<[u8; 16]> {
        let judge = self.judge(now_unix);
        self.judged_exits()
            .into_iter()
            .filter(|(_, key)| !judge.candidacy(key).may_dial())
            .map(|(exit_id, _)| exit_id)
            .collect()
    }

    /// Exit ids that do not count as served for a client on a working
    /// fallback to go back to at `now_unix`
    /// ([`warren_discovery_core::Candidacy::serves_a_return`]): those it may
    /// not dial, and those the judge knows nothing of, which may be dead.
    #[must_use]
    pub fn unserved_exit_ids(&self, now_unix: u64) -> Vec<[u8; 16]> {
        let judge = self.judge(now_unix);
        self.judged_exits()
            .into_iter()
            .filter(|(_, key)| !judge.candidacy(key).serves_a_return())
            .map(|(exit_id, _)| exit_id)
            .collect()
    }

    /// Loads the `WarrenRelayList` from `<cache_dir>/warren-relays.json`.
    ///
    /// No-fail policy at boot: if the file is absent or
    /// unreadable, returns a wrapper with an empty list + log warn,
    /// to allow the daemon to keep booting in WG mode. The
    /// state machine will see an empty `WarrenRelayList` and return
    /// `NoRelayMatch` on the first selection - expected behavior:
    /// the user is not in Warren mode.
    ///
    /// # Errors
    ///
    /// Returns an error only if the file exists but
    /// contains invalid JSON (= silent corruption to signal
    /// explicitly). The caller (daemon boot) may choose to
    /// fall back to an empty list via `unwrap_or_else`.
    pub fn load_from_cache_dir(cache_dir: &Path) -> Result<Self, LoadError> {
        Self::load_from_cache_dir_with_pin(cache_dir, None)
    }

    /// Variant of [`Self::load_from_cache_dir`] with **server pubkey
    /// pinning**. If `expected_server_pubkey_hex` is `Some(hex)`,
    /// rejects any list signed by a different pubkey (=
    /// MITM-on-bootstrap protection). If `None`, TOFU mode: accepts any
    /// self-consistent signature (useful for the first fetch or tests).
    ///
    /// Expected format: v2 signed Ed25519 (see
    /// [`warren_discovery_core::verify_signed_relay_list`]). The
    /// unsigned v1 format is **rejected** post fork audit (anti-downgrade
    /// attack - an attacker serving an unsigned v1 could
    /// substitute the list without detection).
    ///
    /// # Errors
    ///
    /// - [`LoadError::Io`] if the file exists but is unreadable.
    /// - [`LoadError::Json`] if the JSON is invalid, version != 2,
    ///   the server pubkey differs from the pin, or the signature
    ///   does not verify.
    pub fn load_from_cache_dir_with_pin(
        cache_dir: &Path,
        expected_server_pubkey_hex: Option<&str>,
    ) -> Result<Self, LoadError> {
        let path = cache_dir.join(WARREN_RELAYS_FILENAME);
        if !path.exists() {
            log::info!(
                "Warren relays file not found at {} - booting with empty relay list",
                path.display()
            );
            return Ok(Self::new(WarrenRelayList::default()));
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| LoadError::Io(path.display().to_string(), e))?;
        let verified = verify_signed_relay_list(&raw, expected_server_pubkey_hex)
            .map_err(|e| LoadError::Json(path.display().to_string(), e))?;
        log::info!(
            "Loaded {} Warren relays from {} (signature verified, generation {})",
            verified.relays.len(),
            path.display(),
            verified.generation
        );
        Ok(Self::new(verified.relays))
    }

    /// Selects a relay for the `retry_attempt` attempt and
    /// returns its endpoint components.
    ///
    /// Mirror API of
    /// [`mullvad_relay_selector::RelaySelector::get_relay`] on the
    /// WireGuard side - eases dispatch via
    /// `ParametersGenerator::generate(retry_attempt, ...)`.
    ///
    /// # Errors
    ///
    /// Returns [`SelectorError::NoRelayMatch`] if no active relay
    /// with `weight > 0` satisfies the constraints.
    pub fn select_for_attempt(
        &self,
        query: &WarrenRelayQuery,
        retry_attempt: u32,
    ) -> Result<WarrenSelection, SelectorError> {
        self.inner
            .select_for_attempt(query, retry_attempt)
            .map(WarrenSelection::from)
    }
}

#[cfg(test)]
mod tests {
    use warren_discovery_core::{
        Addr, Ingress, Listener, Location, LocationConstraint, WarrenRelay,
    };

    use super::*;

    fn endpoint_id(seed: u8) -> WarrenPubkey {
        WarrenPubkey::from_bytes([seed; 32])
    }

    fn relay(seed: u8, country: &str, addr_str: &str) -> WarrenRelay {
        let socket: std::net::SocketAddr = addr_str.parse().unwrap();
        let v6 = socket.is_ipv6();
        WarrenRelay::from_public(
            endpoint_id(seed),
            ExitId::from_bytes([seed; 16]),
            Location::new(country, "_"),
            100,
            true,
            vec![Ingress::new(
                Addr::new(socket.ip(), None),
                vec![Listener::new(socket.port(), "quic", "h3")],
            )],
            !v6,
            v6,
        )
    }

    #[test]
    fn daemon_selector_returns_warren_components_for_unconstrained_query() {
        // The wrapper must delegate to the upstream crate and return a
        // `WarrenSelection` with the two fields needed downstream by
        // `WarrenTunnelParameters`.
        let list = WarrenRelayList::new(vec![relay(1, "se", "198.51.100.1:51820")]);
        let selector = DaemonWarrenRelaySelector::new(list);

        let selection = selector
            .select_for_attempt(&WarrenRelayQuery::any(), 0)
            .expect("must select the only available relay");

        assert_eq!(selection.endpoint_id, endpoint_id(1));
        assert!(
            selection
                .endpoint_addr
                .ip_addrs()
                .any(|s| s.to_string() == "198.51.100.1:51820"),
            "endpoint_addr must contain the source IP"
        );
    }

    #[test]
    fn daemon_selector_propagates_location_constraint() {
        // The wrapper must honor the query's geo constraint. Asking
        // for FR must never return SE.
        let list = WarrenRelayList::new(vec![
            relay(1, "se", "198.51.100.1:51820"),
            relay(2, "fr", "198.51.100.2:51820"),
        ]);
        let selector = DaemonWarrenRelaySelector::new(list);

        let query = WarrenRelayQuery::any().with_location(LocationConstraint::Country("fr".into()));
        for attempt in 0..10 {
            let selection = selector
                .select_for_attempt(&query, attempt)
                .expect("must select FR relay");
            assert_eq!(
                selection.endpoint_id,
                endpoint_id(2),
                "attempt {attempt} must always return the FR relay"
            );
        }
    }

    #[test]
    fn relay_by_exit_id_resolves_matching_entry_with_location() {
        // The multi-hop verify hook uses this
        // accessor to recover the forensic snapshot (country/city)
        // for the exit identified by `MultiHopConfig.exit.exit_id`.
        // The relay's `Location` must come back intact so the TOFU
        // pin insert + the `/v1/incidents/pubkey-mismatch` report
        // both carry the user-readable geo.
        let list = WarrenRelayList::new(vec![
            relay(1, "se", "198.51.100.1:51820"),
            relay(7, "fr", "198.51.100.2:51820"),
        ]);
        let selector = DaemonWarrenRelaySelector::new(list);
        let resolved = selector
            .relay_by_exit_id(&ExitId::from_bytes([7; 16]))
            .expect("seed=7 relay must be found");
        assert_eq!(resolved.location().country_code(), "fr");
        assert_eq!(resolved.location().city(), "_");
    }

    #[test]
    fn relay_by_exit_id_returns_none_on_unknown_id() {
        // If the relay list does not contain the supplied exit_id
        // (descriptor out-of-band of the cached relays.json), the
        // accessor must return None so the caller can fall back to
        // empty forensic fields without crashing.
        let list = WarrenRelayList::new(vec![relay(1, "se", "198.51.100.1:51820")]);
        let selector = DaemonWarrenRelaySelector::new(list);
        assert!(
            selector
                .relay_by_exit_id(&ExitId::from_bytes([99; 16]))
                .is_none()
        );
    }

    /// A read `secs` seconds ago on the wall clock, as a cached list's.
    fn read_ago(secs: u64) -> ListRead {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        ListRead::from_saved_wall(now.saturating_sub(secs))
    }

    fn bootstrap_with_inactive_nl(expires_at: u64) -> VerifiedRelayList {
        let inactive = WarrenRelay::from_public(
            endpoint_id(2),
            ExitId::from_bytes([2; 16]),
            Location::new("nl", "_"),
            100,
            false,
            Vec::new(),
            true,
            false,
        );
        VerifiedRelayList {
            relays: WarrenRelayList::new(vec![inactive]),
            evicted: Vec::new(),
            seal_rotations: Vec::new(),
            generation: 7,
            signed_at: 1_000,
            expires_at,
            server_pubkey_hex: String::new(),
        }
    }

    #[test]
    fn a_boot_cache_past_its_signed_expiry_withdraws_no_exit_it_lists() {
        let selector =
            DaemonWarrenRelaySelector::from_bootstrap(bootstrap_with_inactive_nl(2_000), None);

        assert!(selector.unavailable_exit_ids(2_000).is_empty());
    }

    #[test]
    fn a_boot_cache_within_its_signed_expiry_still_withdraws() {
        let selector =
            DaemonWarrenRelaySelector::from_bootstrap(bootstrap_with_inactive_nl(2_000), None);

        assert_eq!(selector.unavailable_exit_ids(1_999), vec![[2; 16]]);
    }

    /// A list that still carries the DE exit as live while it names it as
    /// evicted, as an API that evicts an exit before dropping it signs it.
    fn bootstrap_evicting_de(expires_at: u64) -> VerifiedRelayList {
        VerifiedRelayList {
            relays: WarrenRelayList::new(vec![
                relay(1, "se", "198.51.100.1:51820"),
                relay(4, "de", "198.51.100.4:51820"),
            ]),
            evicted: vec![endpoint_id(4)],
            seal_rotations: Vec::new(),
            generation: 7,
            signed_at: 1_000,
            expires_at,
            server_pubkey_hex: String::new(),
        }
    }

    #[test]
    fn an_exit_the_signed_list_names_as_evicted_is_never_selected() {
        let de = WarrenRelayQuery::any().with_location(LocationConstraint::Country("de".into()));

        let selector =
            DaemonWarrenRelaySelector::from_bootstrap(bootstrap_evicting_de(u64::MAX), None);

        assert!(matches!(
            selector.select_for_attempt(&de, 0),
            Err(SelectorError::NoRelayMatch)
        ));
    }

    #[test]
    fn an_exit_the_signed_list_names_as_evicted_stays_unavailable_past_its_expiry() {
        let selector =
            DaemonWarrenRelaySelector::from_bootstrap(bootstrap_evicting_de(2_000), None);

        assert_eq!(selector.unavailable_exit_ids(5_000), vec![[4; 16]]);
    }

    #[test]
    fn a_fetched_list_stops_withdrawing_once_its_signature_expires() {
        // The re-reads keep failing, so the list held is the last one the
        // server signed: its withdrawal lapses with it, at run time too.
        let list = bootstrap_with_inactive_nl(2_000).relays;
        let selector = DaemonWarrenRelaySelector::with_expiry(list, 2_000);

        assert_eq!(selector.unavailable_exit_ids(1_999), vec![[2; 16]]);
        assert!(selector.unavailable_exit_ids(2_000).is_empty());
    }

    /// The directory naming the exits of `seeds`.
    fn directory(seeds: &[u8]) -> Arc<[DirectoryExit]> {
        seeds
            .iter()
            .map(|seed| ([*seed; 16], *endpoint_id(*seed).as_bytes()))
            .collect::<Vec<_>>()
            .into()
    }

    #[test]
    fn the_daemon_counts_the_directory_exits_the_list_carries_and_warns_on_none() {
        let list = WarrenRelayList::new(vec![listed(1, false), listed(2, false)]);

        assert_eq!(
            directory_coverage(&list, &directory(&[1, 2, 4])),
            (
                false,
                "Warren exit list: carries 2 of the 3 exits the multihop directory names"
                    .to_owned()
            )
        );
        let (warning, line) = directory_coverage(&list, &directory(&[7, 8]));
        assert!(warning, "{line}");
        assert!(line.contains("no listed exit can be selected"), "{line}");
        // An empty list is the stall shape, not a disagreement.
        assert!(!directory_coverage(&WarrenRelayList::new(vec![]), &directory(&[1])).0);
    }

    #[test]
    fn a_pinned_exit_absent_from_a_young_list_among_fresh_exits_is_left() {
        // Dead for an hour: the API dropped it from the list 690 s after its
        // last heartbeat, while the directory still names it.
        let list = WarrenRelayList::new(vec![listed(1, false), listed(2, false)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, u64::MAX)
            .read_at(ListRead::now())
            .with_directory(directory(&[1, 2, 4]));

        assert_eq!(selector.unavailable_exit_ids(0), vec![[4; 16]]);
        assert_eq!(selector.unserved_exit_ids(0), vec![[4; 16]]);
    }

    #[test]
    fn an_absence_where_most_of_the_fleet_is_absent_moves_nobody() {
        // 2026-08-29: the API stopped recording heartbeats, marked the fleet
        // stale, then dropped every node. The exits served all along.
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        let all_stale = WarrenRelayList::new(vec![listed(1, true), listed(2, true)]);
        let one_left = WarrenRelayList::new(vec![listed(1, false)]);
        let none_left = WarrenRelayList::new(vec![]);
        for list in [all_stale, one_left, none_left] {
            let selector = DaemonWarrenRelaySelector::with_expiry(list, u64::MAX)
                .read_at(read_ago(window / 2))
                .with_directory(directory(&[1, 2, 4]));
            assert!(
                selector.unavailable_exit_ids(0).is_empty(),
                "no exit withdrawn: {:?}",
                selector.unavailable_exit_ids(0)
            );
        }
    }

    #[test]
    fn an_evicted_exit_is_not_dialled_while_the_api_is_blocked() {
        // Whoever blocks the API keeps the list from being read again: it ages
        // and expires, and the evicted exit stays withdrawn.
        let list = WarrenRelayList::new(vec![listed(1, false), listed(2, false)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, 2_000)
            .read_at(read_ago(7_200))
            .with_directory(directory(&[1, 2, 4]));

        assert_eq!(selector.unavailable_exit_ids(5_000), vec![[4; 16]]);
    }

    #[test]
    fn an_exit_the_judge_knows_nothing_of_may_be_dialled_but_serves_no_return() {
        // A stale mark past the API's window: unknown.
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        let list = WarrenRelayList::new(vec![listed(1, false), listed(4, true)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, u64::MAX)
            .read_at(read_ago(window))
            .with_directory(directory(&[1, 4]));

        assert!(selector.unavailable_exit_ids(0).is_empty());
        assert_eq!(selector.unserved_exit_ids(0), vec![[4; 16]]);
    }

    fn listed(seed: u8, stale: bool) -> WarrenRelay {
        WarrenRelay::from_public(
            endpoint_id(seed),
            ExitId::from_bytes([seed; 16]),
            Location::new("de", "_"),
            100,
            true,
            Vec::new(),
            true,
            false,
        )
        .with_stale(stale)
    }

    #[test]
    fn an_exit_the_list_marks_stale_beside_a_live_one_is_unavailable() {
        // Bench 2026-12-02 (SDK, real exit): an exit that dies without a
        // drain stays active and weighted in the signed list, which marks it
        // stale once it is silent past its heartbeat window.
        let list = WarrenRelayList::new(vec![listed(1, false), listed(4, true)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, 2_000).read_at(ListRead::now());

        assert_eq!(selector.unavailable_exit_ids(1_999), vec![[4; 16]]);
    }

    #[test]
    fn a_list_where_every_exit_is_stale_withdraws_none() {
        // The API stopped hearing every heartbeat (the 2026-08-29 class):
        // that says nothing about the exits.
        let list = WarrenRelayList::new(vec![listed(1, true), listed(4, true)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, 2_000).read_at(ListRead::now());

        assert!(selector.unavailable_exit_ids(1_999).is_empty());
    }

    #[test]
    fn a_stale_mark_older_than_the_api_window_withdraws_nothing() {
        let list = WarrenRelayList::new(vec![listed(1, false), listed(4, true)]);
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        let young = DaemonWarrenRelaySelector::with_expiry(list.clone(), u64::MAX)
            .read_at(read_ago(window - 60));
        let old = DaemonWarrenRelaySelector::with_expiry(list, u64::MAX).read_at(read_ago(window));

        assert_eq!(young.unavailable_exit_ids(0), vec![[4; 16]]);
        assert!(old.unavailable_exit_ids(0).is_empty());
    }

    #[test]
    fn a_list_whose_read_time_is_unknown_believes_no_stale_mark() {
        let list = WarrenRelayList::new(vec![listed(1, false), listed(4, true)]);
        let selector = DaemonWarrenRelaySelector::with_expiry(list, u64::MAX);

        assert!(selector.unavailable_exit_ids(0).is_empty());
    }

    #[test]
    fn a_boot_cache_believes_its_stale_marks_only_on_the_read_time_saved_with_it() {
        // A cache an older build wrote carries no read time: nothing says how
        // old its marks are, so none is believed.
        let cached = || VerifiedRelayList {
            relays: WarrenRelayList::new(vec![listed(1, false), listed(4, true)]),
            evicted: Vec::new(),
            seal_rotations: Vec::new(),
            generation: 7,
            signed_at: 1_000,
            expires_at: u64::MAX,
            server_pubkey_hex: String::new(),
        };

        let unsaved = DaemonWarrenRelaySelector::from_bootstrap(cached(), None);
        let saved = DaemonWarrenRelaySelector::from_bootstrap(cached(), Some(read_ago(30)));

        assert!(unsaved.unavailable_exit_ids(0).is_empty());
        assert_eq!(saved.unavailable_exit_ids(0), vec![[4; 16]]);
    }

    #[test]
    fn a_selection_judges_the_stale_marks_on_the_read_time() {
        // A list just read withdraws the stale DE exit; read past the API's
        // window, its mark says nothing and the exit may be dialled.
        let list = WarrenRelayList::new(vec![
            relay(1, "se", "198.51.100.1:51820"),
            relay(4, "de", "198.51.100.4:51820").with_stale(true),
        ]);
        let de = WarrenRelayQuery::any().with_location(LocationConstraint::Country("de".into()));
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;

        let fresh = DaemonWarrenRelaySelector::new(list.clone()).read_at(ListRead::now());
        let old = DaemonWarrenRelaySelector::new(list).read_at(read_ago(window));

        assert!(matches!(
            fresh.select_for_attempt(&de, 0),
            Err(SelectorError::NoRelayMatch)
        ));
        assert_eq!(
            old.select_for_attempt(&de, 0).unwrap().endpoint_id,
            endpoint_id(4)
        );
    }

    #[test]
    fn unavailable_exit_ids_names_the_exits_the_roster_withholds() {
        // A rollout drains a node by flipping `active` off in the signed
        // roster, and an operator parks one with weight 0: neither is a
        // candidate, and the circuit picker must learn it from here.
        let inactive = WarrenRelay::from_public(
            endpoint_id(2),
            ExitId::from_bytes([2; 16]),
            Location::new("nl", "_"),
            100,
            false,
            Vec::new(),
            true,
            false,
        );
        let parked = WarrenRelay::from_public(
            endpoint_id(3),
            ExitId::from_bytes([3; 16]),
            Location::new("de", "_"),
            0,
            true,
            Vec::new(),
            true,
            false,
        );
        let selector = DaemonWarrenRelaySelector::new(WarrenRelayList::new(vec![
            relay(1, "se", "198.51.100.1:51820"),
            inactive,
            parked,
        ]));

        assert_eq!(selector.unavailable_exit_ids(0), vec![[2; 16], [3; 16]]);
    }

    #[test]
    fn daemon_selector_returns_error_when_no_match() {
        // With an empty list, the upstream error must propagate
        // verbatim (no silent remap).
        let selector = DaemonWarrenRelaySelector::new(WarrenRelayList::new(vec![]));
        assert!(matches!(
            selector.select_for_attempt(&WarrenRelayQuery::any(), 0),
            Err(SelectorError::NoRelayMatch)
        ));
    }

    #[test]
    fn load_from_cache_dir_returns_empty_list_when_file_absent() {
        // On first boot, the file does not exist -> wrapper with
        // empty list, no error. Allows the daemon to start
        // without necessarily having a Warren RelayList.
        let dir = isolated_tempdir();
        let selector = DaemonWarrenRelaySelector::load_from_cache_dir(&dir)
            .expect("must succeed without file");
        assert!(matches!(
            selector.select_for_attempt(&WarrenRelayQuery::any(), 0),
            Err(SelectorError::NoRelayMatch)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_cache_dir_parses_v2_signed_json_emitted_by_warren_api() {
        // Fork audit: warren-api `/v1/exits` returns a
        // **signed v2** format (`SignedRelayList` with server_pubkey + Ed25519
        // signature). The daemon must parse it and verify the signature
        // - not accept unsigned v1. Frozen format: if serde changes
        // the order of v2 fields, this test (and any existing
        // installation) breaks -> `/v3` rotation mandatory.
        use ed25519_dalek::SigningKey;
        use warren_discovery_core::{
            JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode as SignedJsonNode,
            sign_relay_list,
        };

        let dir = isolated_tempdir();

        // Fixed server signing key for the test (deterministic).
        let server_key = SigningKey::from_bytes(&[0xab; 32]);
        let relay_pubkey = WarrenPubkey::from_bytes([5u8; 32]);
        let relay_pubkey_hex = hex::encode(relay_pubkey.as_bytes());

        let signed = sign_relay_list(
            vec![SignedJsonNode {
                id: relay_pubkey_hex,
                exit_id: ExitId::from_bytes([0xe1; 16]),
                cover_domain: None,
                tcp_fallback: None,
                last_seen_unix: None,
                stale: None,
                name: None,
                provider: None,
                virt: None,
                asn: None,
                attestation_hex: None,
                relay_descriptor: None,
                exit_descriptor: None,
                edge_cert_sha256: None,
                location: JsonLocation {
                    country: "se".to_owned(),
                    city: "Stockholm".to_owned(),
                },
                weight: 100,
                active: true,
                egress: JsonEgress {
                    ipv4: true,
                    ipv6: false,
                },
                endpoints: vec![JsonEndpoint {
                    addr: "198.51.100.1".to_owned(),
                    family: "ipv4".to_owned(),
                    listeners: vec![JsonListener {
                        port: 51820,
                        transport: "quic".to_owned(),
                        alpn: "h3".to_owned(),
                    }],
                }],
                port_forward: None,
            }],
            &server_key,
            1,
            1_700_000_000,
            1_700_086_400,
        );
        let json = serde_json::to_string(&signed).expect("serialize signed v3");
        std::fs::write(dir.join(WARREN_RELAYS_FILENAME), &json).expect("write file");

        let selector = DaemonWarrenRelaySelector::load_from_cache_dir(&dir).expect("must parse v2");
        let selection = selector
            .select_for_attempt(&WarrenRelayQuery::any(), 0)
            .expect("must find the relay");
        assert_eq!(selection.endpoint_id, relay_pubkey);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_cache_dir_rejects_v2_with_tampered_relay_signature() {
        // Anti-MITM: an attacker who serves their own signed list OR
        // modifies a relay without re-signing must see the daemon
        // refuse to load (= falls back to empty list / error,
        // tunnel remains impossible rather than connecting to an
        // attacker).
        use ed25519_dalek::SigningKey;
        use warren_discovery_core::{
            JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode as SignedJsonNode,
            sign_relay_list,
        };

        let dir = isolated_tempdir();
        let server_key = SigningKey::from_bytes(&[0xab; 32]);
        let relay_pubkey_hex = hex::encode(WarrenPubkey::from_bytes([5u8; 32]).as_bytes());

        let mut signed = sign_relay_list(
            vec![SignedJsonNode {
                id: relay_pubkey_hex,
                exit_id: ExitId::from_bytes([0xe2; 16]),
                cover_domain: None,
                tcp_fallback: None,
                last_seen_unix: None,
                stale: None,
                name: None,
                provider: None,
                virt: None,
                asn: None,
                attestation_hex: None,
                relay_descriptor: None,
                exit_descriptor: None,
                edge_cert_sha256: None,
                location: JsonLocation {
                    country: "se".to_owned(),
                    city: "Stockholm".to_owned(),
                },
                weight: 100,
                active: true,
                egress: JsonEgress {
                    ipv4: true,
                    ipv6: false,
                },
                endpoints: vec![JsonEndpoint {
                    addr: "198.51.100.1".to_owned(),
                    family: "ipv4".to_owned(),
                    listeners: vec![JsonListener {
                        port: 51820,
                        transport: "quic".to_owned(),
                        alpn: "h3".to_owned(),
                    }],
                }],
                port_forward: None,
            }],
            &server_key,
            1,
            1_700_000_000,
            1_700_086_400,
        );
        // Tamper the port (= MITM re-routing to its relay) without
        // re-signing.
        signed.nodes[0].endpoints[0].addr = "198.51.100.2".to_owned();
        let json = serde_json::to_string(&signed).expect("serialize tampered");
        std::fs::write(dir.join(WARREN_RELAYS_FILENAME), &json).expect("write");

        let result = DaemonWarrenRelaySelector::load_from_cache_dir(&dir);
        assert!(
            matches!(result, Err(LoadError::Json(_, _))),
            "tampered relay must produce LoadError::Json (signature verify fail)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_cache_dir_rejects_v1_unsigned_legacy_format() {
        // Anti-rollback: an attacker serving an unsigned v1 must
        // be rejected. v1 has been deprecated (see fork audit) and
        // the daemon must refuse to ingest it (otherwise downgrade attack).
        let dir = isolated_tempdir();
        let pubkey_hex = hex::encode(WarrenPubkey::from_bytes([5u8; 32]).as_bytes());
        let json_v1 = format!(
            r#"{{"version":1,"relays":[{{"endpoint_id":"{pubkey_hex}","ip_addrs":["198.51.100.1:51820"],"country":"se","city":"Stockholm","weight":100,"active":true}}]}}"#
        );
        std::fs::write(dir.join(WARREN_RELAYS_FILENAME), &json_v1).expect("write v1");

        let result = DaemonWarrenRelaySelector::load_from_cache_dir(&dir);
        assert!(
            matches!(result, Err(LoadError::Json(_, _))),
            "v1 unsigned format must be rejected post-F3 (got {result:?})"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_cache_dir_returns_json_error_on_corrupt_file() {
        // If the file exists but contains invalid JSON, we
        // raise a typed error rather than silence it (silent
        // corruption would mask a bug).
        let dir = isolated_tempdir();
        std::fs::write(dir.join(WARREN_RELAYS_FILENAME), "not valid json").expect("write");

        let result = DaemonWarrenRelaySelector::load_from_cache_dir(&dir);
        assert!(matches!(result, Err(LoadError::Json(_, _))));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tempdir isolated per test (pid + nanos + atomic counter).
    fn isolated_tempdir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("warren-relay-selector-{pid}-{nanos}-{n}"));
        std::fs::create_dir_all(&dir).expect("create tempdir");
        dir
    }
}

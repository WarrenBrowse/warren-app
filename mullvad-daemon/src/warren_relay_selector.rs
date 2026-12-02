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
    ListRead, SelectorError, SignedError, StaleMarks, VerifiedRelayList, WarrenRelay,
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
    /// When the list was read from the API, which the contract ages to say
    /// whether its stale marks are believed; `None` when unknown, which
    /// believes none.
    read: Option<ListRead>,
}

/// The stale marks of `list`, read from the API at `read`, as the contract
/// judges them now. A list whose read time is unknown is passed as the
/// contract asks, with an age of `u64::MAX`, which believes no mark.
#[must_use]
pub fn list_stale_marks(list: &WarrenRelayList, read: Option<&ListRead>) -> StaleMarks {
    list.stale_marks(read.map_or(u64::MAX, ListRead::age_secs))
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
        let selector = Self::with_expiry(verified.relays, verified.expires_at);
        match read {
            Some(read) => selector.read_at(read),
            None => selector,
        }
    }

    /// The same list, read from the API at `read`: its stale marks are
    /// believed while the contract says so, judged at every selection.
    #[must_use]
    pub fn read_at(self, read: ListRead) -> Self {
        Self {
            inner: Arc::new(WarrenRelaySelector::read_at((*self.list).clone(), read)),
            read: Some(read),
            ..self
        }
    }

    /// When the list was read from the API, `None` when unknown.
    #[must_use]
    pub fn read(&self) -> Option<&ListRead> {
        self.read.as_ref()
    }

    /// The list's stale marks, as the contract judges them now.
    #[must_use]
    pub fn stale_marks(&self) -> StaleMarks {
        list_stale_marks(&self.list, self.read.as_ref())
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

    /// Exit ids the signed roster lists but withholds from selection at
    /// `now_unix`: deactivated (a rollout drains a node this way), weighted
    /// to zero, or marked stale (silent past its heartbeat window) while the
    /// list's stale marks are believed, as the contract's candidacy rule says
    /// on the list's age since it was read and its share of fresh exits. A
    /// stale node of a list whose marks are not believed, or whose read time
    /// is unknown, is unknown, which never moves a client.
    ///
    /// The roster is signed, so unlike an in-band dial refusal this is an
    /// authenticated reason to move a circuit off an exit, for as long as its
    /// signature is valid. Past its expiry it withdraws nothing: re-reads
    /// that keep failing (whoever can drop the client's API traffic can make
    /// them fail) must not keep a pinned client off its location on an
    /// outdated word. The client dials its pin, and an exit still drained
    /// refuses it, which asks for the current list.
    #[must_use]
    pub fn unavailable_exit_ids(&self, now_unix: u64) -> Vec<[u8; 16]> {
        if self
            .expires_at
            .is_some_and(|expires_at| now_unix >= expires_at)
        {
            return Vec::new();
        }
        let stale_marks = self.stale_marks();
        self.list
            .relays()
            .iter()
            .filter(|r| !r.marks().candidacy(stale_marks).may_dial())
            .map(|r| *r.exit_id().as_bytes())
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
            generation: 7,
            signed_at: 1_000,
            expires_at,
            server_pubkey_hex: String::new(),
        }
    }

    #[test]
    fn a_boot_cache_past_its_signed_expiry_withdraws_no_exit() {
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

    #[test]
    fn a_fetched_list_stops_withdrawing_once_its_signature_expires() {
        // The re-reads keep failing, so the list held is the last one the
        // server signed: its withdrawal lapses with it, at run time too.
        let list = bootstrap_with_inactive_nl(2_000).relays;
        let selector = DaemonWarrenRelaySelector::with_expiry(list, 2_000);

        assert_eq!(selector.unavailable_exit_ids(1_999), vec![[2; 16]]);
        assert!(selector.unavailable_exit_ids(2_000).is_empty());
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

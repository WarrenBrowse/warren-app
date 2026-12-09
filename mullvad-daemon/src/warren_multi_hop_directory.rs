//! Dynamic multi-hop directory client: fetch + verify + select + assemble.
//!
//! This is the client half of the dynamic, secure multi-hop design. It
//! mirrors [`crate::warren_relay_list_updater`] (periodic fetch of a
//! signed artifact from warren-api, verified before use) but targets
//! `GET {api_url}/v3/multihop/directory` when the build ships composite
//! anchors, read under the server and root anchors as this daemon follows
//! them, then `/v2` (falling back to the frozen `/v1` route on a backend
//! that predates it) only on a `404` from a `/v3` route no verified copy was
//! taken from yet, a [`warren_discovery_core::SignedMultiHopDirectory`].
//!
//! Trust chain enforced on every fetch (see
//! [`warren_discovery_core::verify_multihop_directory_body`]):
//! server envelope (pinned server key, freshness/anti-rollback) → root
//! certificate (pinned **root** key) → operational-signed node
//! descriptors, each step under the composite anchors on `/v3`.
//! warren-api can never forge a node.
//!
//! From a verified directory the client selects a **circuit**: two
//! distinct nodes (entry + exit). Security rule enforced by
//! [`valid_circuits`]: entry and exit are different nodes in **different
//! countries**; when the fleet spans ≥ 2 autonomous systems, they must
//! also be on different ASNs. The resulting
//! [`talpid_warren_tunnel::MultiHopConfig`] is pushed to the
//! [`crate::tunnel::ParametersGenerator`] and a reconnect is requested so
//! the new circuit comes up - no manual `warren-multihop.json`.

use std::time::Duration;

use futures::FutureExt;
use talpid_warren_tunnel::app_routes::node_identity::{
    NodeIdentities, node_identities_of, verify_directory_body,
};
use talpid_warren_tunnel::{MultiHopConfig, WarrenDrainPass};
use warren_discovery_core::{
    Continent, DEFAULT_RTT_TTL_SECS, DirectoryBodyError, DirectoryError, DirectoryTrustV3,
    ExitCandidate, MULTIHOP_DIRECTORY_PATH_V1, MULTIHOP_DIRECTORY_PATH_V2, NodeEntry,
    PATH_QUALITY_VERSION, PathAwareParams, PathQualityAdvisory, RttCache,
    VerifiedMultiHopDirectory, continent_of_country, node_rtt_from, pick_exit,
    prefer_client_continent, select_circuit_path_aware, valid_circuits,
};
use warren_product_env::followed::{
    AnchorFollower, DocumentRead, Floor, read_multihop_directory_under,
};

use crate::warren_artifact_refresh::{
    FETCH_TIMEOUT, FetchResponse, TransportRetryBackoff, conditional_get, now_unix, split_pins,
    write_cache_atomic,
};

/// The multi-hop root keys compiled into this build: its product
/// environment's row of the contract table. Empty when that environment has
/// no root provisioned, which [`root_pin_mode_from`] turns into
/// [`RootPinMode::Unconfigured`] (multi-hop refused), never into TOFU.
fn baked_root_pins(env: warren_product_env::ProductEnv) -> &'static [&'static str] {
    env.multihop_root_keys()
        .map(warren_product_env::PinnedKeys::keys)
        .unwrap_or_default()
}

/// Periodic refresh cadence. The directory's signed `expires_at` (6 h,
/// stamped fresh by warren-api on each fetch) is the real freshness
/// authority; this just decides how often we re-pull.
const REFRESH_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// Ceiling on how far past its signed `expires_at` a cached directory may
/// be and still serve as the cold-start stale seed. Covers any realistic
/// powered-off stretch (overnight to a long vacation) while keeping the
/// disk cache from pinning the boot circuit to an arbitrarily old signed
/// body: a signed directory is public, so without a ceiling an attacker
/// with settings-dir write could park a years-old body there and make it
/// the circuit source on every boot until a live fetch lands.
const STALE_SEED_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 3600);

/// First fast-retry delay after a *transport* fetch failure (no network).
/// The periodic [`REFRESH_INTERVAL`] is far too coarse for the wake case:
/// right after a sleep/wake the network is unreachable for a few seconds,
/// the one catch-up tick fails, and the daemon would otherwise sit on a
/// stale directory for up to 30 min (observed wedge: `no relay matches`
/// → blocked state until the user manually switches exit). We instead
/// retry on a short exponential backoff so the directory converges within
/// ~a minute of connectivity returning.
const RETRY_BACKOFF_MIN: Duration = Duration::from_secs(15);
/// Backoff ceiling. Kept well under [`REFRESH_INTERVAL`] so a persistently
/// unreachable API still re-probes every few minutes (e.g. captive portal
/// that clears) without hammering it.
const RETRY_BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HTTP request failed")]
    Http(#[from] reqwest::Error),
    #[error("no multi-hop directory published (404)")]
    NotPublished,
    #[error("server returned non-success status {0}")]
    Status(u16),
    #[error("server response exceeds the size limit")]
    Oversized,
    #[error("directory verification failed")]
    Verify(#[from] DirectoryError),
    #[error("directory verification failed")]
    VerifyBody(#[from] DirectoryBodyError),
    #[error("directory is expired")]
    Expired,
    /// The build pins no server key, so no directory can be trusted.
    #[error("no server key is pinned for this build")]
    NoPinnedServerKey,
    /// The `/v3` answer is refused, and `/v2` is not read on it: a directory
    /// that does not verify or has lapsed, or a `404` on a route a verified
    /// directory was taken from (no status), or another status.
    #[error("the /v3 directory is refused (status {0:?})")]
    V3Refused(Option<u16>),
    /// The `/v3` route gave no HTTP answer.
    #[error("the /v3 directory route did not answer")]
    V3Unanswered,
}

/// Explicit sentinel that opts a deployment into TOFU (trust the carried
/// operational key without a pinned root). Required so an empty/missing
/// pin **fails closed** (no multi-hop) instead of silently trusting the
/// online server - see [`root_pin_mode`].
const INSECURE_TOFU_SENTINEL: &str = "INSECURE_TOFU";

/// How the client should treat the root trust anchor for the directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RootPinMode {
    /// One or more pinned root pubkeys (hex). Comma-separated entries
    /// support root-key rotation (accept any during a flag-day).
    Pinned(Vec<String>),
    /// Explicit opt-in to TOFU (dev/bench only): the carried operational
    /// key is trusted as-is. Requires `WARREN_MULTIHOP_ROOT_PUBKEY=INSECURE_TOFU`.
    InsecureTofu,
    /// No pin and no explicit TOFU opt-in. Multi-hop is **refused**
    /// (fail closed) - the client stays single-hop rather than trust an
    /// unpinned, server-supplied operational key.
    Unconfigured,
}

/// Resolves the root trust anchor: `WARREN_MULTIHOP_ROOT_PUBKEY` env
/// override wins (the `INSECURE_TOFU` sentinel opts into TOFU; otherwise
/// it is a comma-separated pin set), else the baked constant. An empty /
/// whitespace / garbage configuration yields [`RootPinMode::Unconfigured`] -
/// a deliberate **fail-closed** default so a missing or fat-fingered
/// pin disables multi-hop instead of degrading to trusting the server.
#[must_use]
pub(crate) fn root_pin_mode() -> RootPinMode {
    root_pin_mode_from(
        crate::warren_product_config::anchor_override(
            crate::warren_product_config::MULTIHOP_ROOT_OVERRIDE,
        )
        .as_deref(),
        baked_root_pins(warren_product_env::CURRENT),
    )
}

/// Pure core of [`root_pin_mode`], parameterized on the env value and the
/// baked pin so it is testable without touching process env.
fn root_pin_mode_from(env: Option<&str>, baked: &[&str]) -> RootPinMode {
    let parse = |raw: &str| -> Vec<String> {
        split_pins(Some(raw))
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    if let Some(env) = env.map(str::trim).filter(|s| !s.is_empty()) {
        if env.eq_ignore_ascii_case(INSECURE_TOFU_SENTINEL) {
            return RootPinMode::InsecureTofu;
        }
        let pins = parse(env);
        return if pins.is_empty() {
            RootPinMode::Unconfigured
        } else {
            RootPinMode::Pinned(pins)
        };
    }
    let baked: Vec<String> = baked
        .iter()
        .map(|pin| pin.trim())
        .filter(|pin| !pin.is_empty())
        .map(str::to_owned)
        .collect();
    if baked.is_empty() {
        RootPinMode::Unconfigured
    } else {
        RootPinMode::Pinned(baked)
    }
}

fn country_matches(filter: &str, country: &str) -> bool {
    filter.is_empty() || filter.eq_ignore_ascii_case(country)
}

/// Builds a [`MultiHopConfig`] from the chosen entry/exit node indices.
/// Returns `None` if either index is out of range (defensive: callers
/// pass indices from [`valid_circuits`] over the same directory, so this
/// is unreachable in practice, but it must never panic the updater task).
#[must_use]
pub(crate) fn assemble(
    dir: &VerifiedMultiHopDirectory,
    entry_idx: usize,
    exit_idx: usize,
    enable_gso: bool,
    use_warren_obfuscation: bool,
) -> Option<MultiHopConfig> {
    let exit_node = dir.nodes.get(exit_idx)?;
    Some(MultiHopConfig {
        relay: dir.nodes.get(entry_idx)?.relay.clone(),
        exit: exit_node.exit.clone(),
        operational_pubkey: dir.operational_pubkey,
        // Carry the exit hop's attested geo from the directory: the exit
        // egress IP is redacted and an exit-only node is absent
        // from the single-hop list, so this is the only place the daemon
        // can learn the exit's country/city for the GUI location label.
        exit_country: exit_node.country.clone(),
        exit_city: exit_node.city.clone(),
        enable_gso,
        use_warren_obfuscation,
        // A 1-hop circuit collapses entry and exit onto the same directory
        // node (toggle OFF, assembled via `assemble(dir, idx, idx, ..)`).
        // The GUI must then present a single hop. A genuine 2-hop circuit
        // (toggle ON) picks two distinct nodes, so `entry_idx != exit_idx`.
        single_node: entry_idx == exit_idx,
    })
}

/// Candidate ladder: the OTHER exits of the SAME COUNTRY as
/// `primary`'s exit, each assembled into a full circuit, ordered by
/// exit weight (descending, index tiebreak) so the ladder is
/// deterministic. The primary's exit and every `exclude_exit_ids` entry
/// are skipped; a pinned exit country never leaves its country (the
/// exit filter is structural via [`valid_circuits`]). Each alternate
/// exit is fronted by the primary's entry relay whenever it still forms a
/// valid pair, otherwise by the heaviest valid entry, choosing among the
/// entries that did not refuse a dial (`refused_entries`) first, since a
/// dial through a refusing one meets the same refusal. When every valid
/// entry refused, the exit keeps its rung all the same: a refusal is
/// unauthenticated and moves only an entry, never an exit (see
/// [`RefusedEntries`]). A one-hop circuit has no entry to replace.
/// Empty today (one country = one exit) and for the manual-config path
/// (no attested exit country).
#[must_use]
pub fn same_country_migration_alternates(
    dir: &VerifiedMultiHopDirectory,
    primary: &MultiHopConfig,
    entry_country: &str,
    exclude_exit_ids: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
) -> Vec<MultiHopConfig> {
    let country = primary.exit_country.as_str();
    if country.is_empty() {
        return Vec::new();
    }
    let primary_exit = *primary.exit.exit_id.as_bytes();
    if primary.single_node {
        // 1-hop mode: an alternate is simply another same-country node
        // collapsed onto itself.
        let mut alternates: Vec<usize> = dir
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.country.eq_ignore_ascii_case(country)
                    && *n.exit.exit_id.as_bytes() != primary_exit
                    && !exclude_exit_ids.contains(n.exit.exit_id.as_bytes())
            })
            .map(|(j, _)| j)
            .collect();
        alternates.sort_by_key(|&j| (std::cmp::Reverse(dir.nodes[j].weight), j));
        return alternates
            .into_iter()
            .filter_map(|j| {
                assemble(
                    dir,
                    j,
                    j,
                    primary.enable_gso,
                    primary.use_warren_obfuscation,
                )
            })
            .collect();
    }
    let pairs = valid_circuits(dir, entry_country, country, exclude_exit_ids);
    let mut exit_indices: Vec<usize> = pairs
        .iter()
        .map(|&(_, j)| j)
        .filter(|&j| *dir.nodes[j].exit.exit_id.as_bytes() != primary_exit)
        .collect();
    exit_indices.sort_unstable();
    exit_indices.dedup();
    exit_indices.sort_by_key(|&j| (std::cmp::Reverse(dir.nodes[j].weight), j));
    exit_indices
        .into_iter()
        .filter_map(|j| {
            let entries: Vec<usize> = pairs
                .iter()
                .filter(|&&(_, x)| x == j)
                .map(|&(e, _)| e)
                .collect();
            let front = |usable: &dyn Fn(usize) -> bool| {
                let candidates = || entries.iter().copied().filter(|&e| usable(e));
                candidates()
                    .find(|&e| dir.nodes[e].relay.relay_id == primary.relay.relay_id)
                    .or_else(|| {
                        candidates().max_by_key(|&e| (dir.nodes[e].weight, std::cmp::Reverse(e)))
                    })
            };
            let refused = |e: usize| refused_entries.contains(&dir.nodes[e].relay.relay_id);
            let entry = front(&|e| !refused(e)).or_else(|| front(&|_| true))?;
            assemble(
                dir,
                entry,
                j,
                primary.enable_gso,
                primary.use_warren_obfuscation,
            )
        })
        .collect()
}

/// Stable identity of a circuit (entry routing tag + exit routing tag),
/// used to skip a reconnect when a refreshed directory yields the same
/// two hops.
fn circuit_identity(cfg: &MultiHopConfig) -> ([u8; 16], [u8; 16]) {
    (cfg.relay.relay_id, *cfg.exit.exit_id.as_bytes())
}

/// Continent from an IANA timezone name's area prefix
/// (`Europe/Paris` → Europe). Ambiguous areas (`Etc`, `UTC`,
/// `Atlantic`, `Indian`) return `None` so they never steer the pick.
fn continent_of_timezone(tz: &str) -> Option<Continent> {
    match tz.split('/').next()? {
        "Europe" => Some(Continent::Europe),
        "America" => Some(Continent::Americas),
        "Asia" => Some(Continent::Asia),
        "Africa" => Some(Continent::Africa),
        "Australia" | "Pacific" => Some(Continent::Oceania),
        _ => None,
    }
}

/// What the client knows about its own coarse location, derived
/// exclusively from LOCAL signals (system timezone). Drives two entry
/// rules: prefer a same-continent entry (latency), and avoid an entry
/// in the client's own country (the entry sees the client's real IP,
/// so it should not sit in the client's own jurisdiction).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ClientLocality {
    pub continent: Option<Continent>,
    pub country: Option<&'static str>,
}

/// ISO country of an IANA timezone, for the countries where the fleet
/// plausibly has (or will have) nodes. Only used to keep the ENTRY out
/// of the client's own country, so an unmapped zone (`None`) simply
/// disables that rule - never a wrong guess.
fn client_country_from_timezone(tz: &str) -> Option<&'static str> {
    Some(match tz {
        "Europe/Berlin" | "Europe/Busingen" => "de",
        "Europe/Amsterdam" => "nl",
        "Asia/Singapore" => "sg",
        "Europe/Paris" => "fr",
        "Europe/London" => "gb",
        "Europe/Zurich" => "ch",
        "Europe/Vienna" => "at",
        "Europe/Brussels" => "be",
        "Europe/Madrid" => "es",
        "Europe/Rome" => "it",
        "Europe/Stockholm" => "se",
        "Europe/Warsaw" => "pl",
        "America/New_York" | "America/Chicago" | "America/Denver" | "America/Los_Angeles" => "us",
        "Asia/Tokyo" => "jp",
        "Asia/Hong_Kong" => "hk",
        _ => return None,
    })
}

/// Pure core of [`detect_client_locality`], parameterized on the env
/// gate and the timezone so both are testable without process state.
fn locality_from(location_blind: bool, tz: Option<&str>) -> ClientLocality {
    if location_blind {
        return ClientLocality::default();
    }
    ClientLocality {
        continent: tz.and_then(continent_of_timezone),
        country: tz.and_then(client_country_from_timezone),
    }
}

/// Detect the client's coarse locality, honoring the
/// `WARREN_ENTRY_LOCATION_BLIND=1` opt-out: the paranoid mode restores
/// the fully location-independent legacy pick (pure server weight), at
/// the cost of possibly intercontinental entry latency.
///
/// Anonymity trade, stated plainly: a location-blind pick carries zero
/// client information; a continent-preferring pick partitions clients
/// by continent, so the exit learns ~1-2 bits of client location from
/// which entry fronts the circuit (once, thanks to stickiness). This
/// is deliberate: the entry hop's RTT taxes every packet, the fleet's
/// directory is operator-signed (no guard-placement attack surface),
/// the granularity is capped at continent, and the blind knob restores
/// full neutrality for users who want it.
#[must_use]
pub fn detect_client_locality() -> ClientLocality {
    let blind = std::env::var("WARREN_ENTRY_LOCATION_BLIND").is_ok_and(|v| v.trim() == "1");
    let tz = iana_time_zone::get_timezone().ok();
    locality_from(blind, tz.as_deref())
}

/// Drop the pairs whose ENTRY sits in the client's own country, unless
/// that would leave nothing (fail-open: a sole home entry beats no
/// multi-hop at all). Only applied when the user did not explicitly
/// pin the entry country - an informed manual choice always wins.
fn without_home_entries(
    dir: &VerifiedMultiHopDirectory,
    pairs: Vec<(usize, usize)>,
    home: Option<&str>,
) -> Vec<(usize, usize)> {
    let Some(home) = home else {
        return pairs;
    };
    let filtered: Vec<(usize, usize)> = pairs
        .iter()
        .copied()
        .filter(|&(e, _)| !dir.nodes[e].country.eq_ignore_ascii_case(home))
        .collect();
    if filtered.is_empty() { pairs } else { filtered }
}

/// Drop the pairs whose ENTRY this host cannot route on any family it
/// publishes (`unroutable`, from `talpid_warren_tunnel::warren_unroutable_relays`),
/// unless that would leave nothing. Ranking alone ignores address families:
/// on an IPv6-only network a v4-only entry was picked for every exit and
/// failed before its first packet (forum topic 210). When no pair is left
/// the unfiltered set is dialed as before, and the engine ends that dial in
/// its typed `NoReachableEntry` rather than this selection inventing a
/// circuit outside the user's constraints.
fn routable_pairs(
    dir: &VerifiedMultiHopDirectory,
    pairs: Vec<(usize, usize)>,
    unroutable: &[[u8; 16]],
) -> Vec<(usize, usize)> {
    let routed: Vec<(usize, usize)> = pairs
        .iter()
        .copied()
        .filter(|&(e, _)| !unroutable.contains(&dir.nodes[e].relay.relay_id))
        .collect();
    if routed.is_empty() { pairs } else { routed }
}

/// Selects a circuit from a verified directory honoring the country
/// hints, ranking entries by client proximity then the shared
/// path-aware score (weight-ordered when `advisory` is `None`).
/// Returns `None` when no pair satisfies the rules (the caller then
/// stays single-hop).
#[must_use]
// Mirrors the selection surface flat like `pick_two_hop_circuit`; a
// param struct would obscure that 1:1 mapping.
#[expect(clippy::too_many_arguments)]
pub fn select_circuit(
    dir: &VerifiedMultiHopDirectory,
    entry_country: &str,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    exclude_exit_ids: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    select_circuit_exiting_through(
        dir,
        entry_country,
        exit_country,
        enable_gso,
        use_warren_obfuscation,
        exclude_exit_ids,
        |_| true,
        &[],
        locality,
        advisory,
        now_unix,
    )
}

/// [`select_circuit`] restricted to the exits `exit_admits` accepts. The
/// filter narrows the exit leg only: the entry keeps the country hint and
/// the home-country rule, so a per-app city choice (which names an exit)
/// can enter anywhere the main connection could, and like it only through
/// an entry this host routes ([`routable_pairs`]).
#[must_use]
#[expect(clippy::too_many_arguments)]
pub fn select_circuit_exiting_through(
    dir: &VerifiedMultiHopDirectory,
    entry_country: &str,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    exclude_exit_ids: &[[u8; 16]],
    exit_admits: impl Fn(&NodeEntry) -> bool,
    unroutable_entries: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    let pairs: Vec<(usize, usize)> =
        valid_circuits(dir, entry_country, exit_country, exclude_exit_ids)
            .into_iter()
            .filter(|&(_, exit)| exit_admits(&dir.nodes[exit]))
            .collect();
    if pairs.is_empty() {
        return None;
    }
    let pairs = if entry_country.is_empty() {
        without_home_entries(dir, pairs, locality.country)
    } else {
        pairs
    };
    let pairs = routable_pairs(dir, pairs, unroutable_entries);
    let (entry_idx, exit_idx) = pick_pair_path_aware(
        dir,
        &pairs,
        locality.continent,
        advisory,
        &RttCache::new(),
        now_unix,
    )?;
    assemble(dir, entry_idx, exit_idx, enable_gso, use_warren_obfuscation)
}

/// Index of the directory node whose relay routing tag matches `relay_id`.
fn relay_index(dir: &VerifiedMultiHopDirectory, relay_id: &[u8; 16]) -> Option<usize> {
    dir.nodes.iter().position(|n| n.relay.relay_id == *relay_id)
}

/// Index of the directory node whose exit id matches `exit_id`.
fn exit_index(dir: &VerifiedMultiHopDirectory, exit_id: &[u8; 16]) -> Option<usize> {
    dir.nodes
        .iter()
        .position(|n| n.exit.exit_id.as_bytes() == exit_id)
}

/// Picks a **2-hop** circuit with sticky stability. If `current` is still a
/// valid circuit under the live directory + country hints, it is KEPT
/// (re-assembled from the current directory so refreshed node data is
/// picked up, but the same two nodes - no churn). Only when the current
/// circuit is gone (a node left the directory) or no longer satisfies the
/// hints (the user changed the exit/entry country) is a fresh weighted
/// pick made. A fresh pick is therefore a ONE-TIME event that then sticks
/// until invalidated, instead of re-randomizing on every updater wake.
/// [`pick_two_hop_circuit_with_rtt`] with an empty (neutral) RTT store:
/// the exact pre-store selection surface, kept so the characterization
/// tests pin the no-signal parity behavior.
#[cfg(test)]
#[must_use]
#[expect(clippy::too_many_arguments)]
fn pick_two_hop_circuit(
    dir: &VerifiedMultiHopDirectory,
    entry_country: &str,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    current: Option<&MultiHopConfig>,
    exclude_exit_ids: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    pick_two_hop_circuit_with_rtt(
        dir,
        entry_country,
        exit_country,
        enable_gso,
        use_warren_obfuscation,
        current,
        exclude_exit_ids,
        &[],
        &[],
        locality,
        advisory,
        &RttCache::new(),
        now_unix,
    )
}

#[must_use]
// Mirrors `select_circuit`'s surface plus the stickiness inputs; a param
// struct would obscure that 1:1 mapping without removing any argument.
#[expect(clippy::too_many_arguments)]
fn pick_two_hop_circuit_with_rtt(
    dir: &VerifiedMultiHopDirectory,
    entry_country: &str,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    current: Option<&MultiHopConfig>,
    exclude_exit_ids: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
    unroutable_entries: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    entry_rtt: &RttCache,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    let pairs = valid_circuits(dir, entry_country, exit_country, exclude_exit_ids);
    if pairs.is_empty() {
        return None;
    }
    // A sticky circuit whose entry sits in the client's own country is
    // filtered out of `pairs` here, so the stickiness check below
    // naturally invalidates it (one-time repick, same as a node that
    // left the directory).
    let pairs = if entry_country.is_empty() {
        without_home_entries(dir, pairs, locality.country)
    } else {
        pairs
    };
    // An entry this network cannot route leaves `pairs` here, so a sticky
    // circuit through one is repicked like a node that left the directory.
    let pairs = routable_pairs(dir, pairs, unroutable_entries);
    let rank = |pairs: &[(usize, usize)]| {
        pick_pair_path_aware(
            dir,
            pairs,
            locality.continent,
            advisory,
            entry_rtt,
            now_unix,
        )
    };
    // A current circuit whose entry the network stopped routing keeps its
    // exit when a routable entry can front it: only the entry is the
    // network's business, and a fresh ranking could move the exit, and with
    // it the user's public address, for nothing.
    let keep_exit = current.and_then(|cur| {
        let (relay, exit) = circuit_identity(cur);
        let xi = exit_index(dir, &exit)?;
        (unroutable_entries.contains(&relay) && pairs.iter().any(|&(_, x)| x == xi)).then_some(xi)
    });
    let pick = match keep_exit {
        Some(xi) => {
            let same_exit: Vec<(usize, usize)> =
                pairs.iter().copied().filter(|&(_, x)| x == xi).collect();
            rank(&same_exit)?
        }
        None => sticky_or_fresh_pair(dir, &pairs, current, locality, advisory, now_unix, &rank)?,
    };
    let in_use = current.and_then(|cur| {
        let (relay, exit) = circuit_identity(cur);
        Some((relay_index(dir, &relay)?, exit_index(dir, &exit)?))
    });
    let (entry_idx, exit_idx) =
        off_refused_entry(dir, &pairs, pick, in_use, refused_entries, &rank);
    assemble(dir, entry_idx, exit_idx, enable_gso, use_warren_obfuscation)
}

/// Ranks candidate `(entry, exit)` index pairs, best first; `None` on none.
type PairRanker<'a> = dyn Fn(&[(usize, usize)]) -> Option<(usize, usize)> + 'a;

/// `pick`, unless its entry refused a dial: then the circuit `in_use` when it
/// fronts the same exit through an entry that did not refuse, else the best
/// such entry, else `pick` itself for the supervisor's backoff to redial. The
/// exit never changes here (see [`RefusedEntries`]). Keeping the entry in use
/// matters because re-ranking the others could trade it for one that merely
/// has no measured RTT yet, a reconnect for nothing.
fn off_refused_entry(
    dir: &VerifiedMultiHopDirectory,
    pairs: &[(usize, usize)],
    pick: (usize, usize),
    in_use: Option<(usize, usize)>,
    refused_entries: &[[u8; 16]],
    rank: &PairRanker<'_>,
) -> (usize, usize) {
    let refused = |entry: usize| refused_entries.contains(&dir.nodes[entry].relay.relay_id);
    if !refused(pick.0) {
        return pick;
    }
    if let Some(in_use) = in_use.filter(|&(entry, exit)| {
        exit == pick.1 && !refused(entry) && pairs.contains(&(entry, exit))
    }) {
        return in_use;
    }
    let same_exit: Vec<(usize, usize)> = pairs
        .iter()
        .copied()
        .filter(|&(entry, exit)| exit == pick.1 && !refused(entry))
        .collect();
    rank(&same_exit).unwrap_or(pick)
}

/// The `(entry, exit)` indices of `current` when it is still a valid, healthy
/// circuit under `pairs`, else a fresh ranked pick (see
/// [`pick_two_hop_circuit`]). `None` on empty `pairs`.
fn sticky_or_fresh_pair(
    dir: &VerifiedMultiHopDirectory,
    pairs: &[(usize, usize)],
    current: Option<&MultiHopConfig>,
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    now_unix: u64,
    rank: &PairRanker<'_>,
) -> Option<(usize, usize)> {
    let client_continent = locality.continent;
    let (entry_idx, exit_idx) = rank(pairs)?;
    if let Some(cur) = current {
        let (cur_relay, cur_exit) = circuit_identity(cur);
        if let (Some(ei), Some(xi)) = (relay_index(dir, &cur_relay), exit_index(dir, &cur_exit))
            && pairs.contains(&(ei, xi))
            // A sticky circuit whose relayed leg the advisory marks
            // degraded (fresh sample only) loses its retention and falls
            // through to the fresh pick, which penalizes that leg itself.
            // This is the client-observable fix for the lossy-relayed-leg
            // class: the client cannot measure the entry->exit leg, so
            // without the advisory a degraded circuit would stay sticky
            // forever. Absent, stale, or garbage advisory = no change.
            && !leg_freshly_degraded(dir, advisory, ei, xi, now_unix)
        {
            // Proximity exception to stickiness: a sticky entry OFF the
            // client's continent is upgraded (once, deterministically -
            // the upgraded pick is itself on-continent and then sticks)
            // when the fresh ranking found an on-continent entry. An
            // intercontinental entry hop taxes every packet with ~10x
            // the RTT, which is worth the one-time reconnect.
            let cur_local = client_continent.is_some()
                && continent_of_country(&dir.nodes[ei].country) == client_continent;
            let best_local = client_continent.is_some()
                && continent_of_country(&dir.nodes[entry_idx].country) == client_continent;
            if cur_local || !best_local {
                return Some((ei, xi));
            }
            // Only the ENTRY hop has a latency justification: keep the
            // still-valid exit when a local entry can front it, so the
            // upgrade never churns the user's public egress IP.
            let keep_exit: Vec<(usize, usize)> = pairs
                .iter()
                .copied()
                .filter(|&(e, x)| {
                    x == xi && continent_of_country(&dir.nodes[e].country) == client_continent
                })
                .collect();
            if let Some(upgraded) = rank(&keep_exit) {
                return Some(upgraded);
            }
        }
    }
    Some((entry_idx, exit_idx))
}

/// Whether the advisory carries a FRESH degraded sample for the
/// `entry -> exit` relayed leg of the given pair. Staleness rides the
/// shared [`PathAwareParams`] window so retention and ranking agree on
/// what "fresh" means.
fn leg_freshly_degraded(
    dir: &VerifiedMultiHopDirectory,
    advisory: Option<&PathQualityAdvisory>,
    entry_idx: usize,
    exit_idx: usize,
    now_unix: u64,
) -> bool {
    advisory
        .and_then(|a| {
            a.leg(
                &dir.nodes[entry_idx].relay.relay_id,
                dir.nodes[exit_idx].exit.exit_id.as_bytes(),
            )
        })
        .is_some_and(|l| {
            l.degraded
                && now_unix.saturating_sub(l.sampled_at)
                    <= PathAwareParams::default().stale_after_secs
        })
}

/// Deterministic `(entry_idx, exit_idx)` pick over `pairs`: entries on
/// the client's continent first (the entry hop's RTT dominates both
/// connect latency and steady-state latency), then the shared path-aware
/// ranking within that partition. `None` on empty `pairs`.
///
/// Both halves are single-homed in warren-discovery-core: the partition is
/// `prefer_client_continent` (applied here to the pairs through their entry
/// node, so the SDK's `pick_entry` and this pair ranking cannot narrow
/// differently), and with no path signal `select_circuit_path_aware` is
/// bit-identical to `pick_circuit_by_weight` (the daemon's historical
/// weight ranking, promoted there), so the legacy `(continent, weight,
/// ids)` order is preserved exactly. The client continent itself stays a
/// daemon input on purpose: it derives from purely local signals (the
/// timezone), while the shared code only compares it to the advertised
/// node country. Both sides are deterministic; do NOT reintroduce per-call
/// randomness (a weighted RNG here once churned the tunnel into a
/// reconnect loop on every updater poll).
fn pick_pair_path_aware(
    dir: &VerifiedMultiHopDirectory,
    pairs: &[(usize, usize)],
    client_continent: Option<Continent>,
    advisory: Option<&PathQualityAdvisory>,
    entry_rtt: &RttCache,
    now_unix: u64,
) -> Option<(usize, usize)> {
    let entry_countries: Vec<&str> = pairs
        .iter()
        .map(|&(i, _)| dir.nodes[i].country.as_str())
        .collect();
    let scoped: Vec<(usize, usize)> =
        prefer_client_continent(&entry_countries, client_continent, |c| c)
            .into_iter()
            .map(|k| pairs[k])
            .collect();
    select_circuit_path_aware(
        dir,
        &scoped,
        advisory,
        node_rtt_from(entry_rtt, now_unix, DEFAULT_RTT_TTL_SECS),
        now_unix,
        None,
        &PathAwareParams::default(),
    )
}

/// Picks a **1-hop** circuit with sticky stability (toggle OFF). Keeps
/// `current` when its single node is still present and still matches the
/// `exit_country` hint; otherwise makes a fresh weighted pick.
///
/// The node is the entry too, so one this network cannot route is neither
/// kept nor picked while another can serve.
#[must_use]
fn pick_one_hop_circuit(
    dir: &VerifiedMultiHopDirectory,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    current: Option<&MultiHopConfig>,
    exclude_exit_ids: &[[u8; 16]],
    unroutable_entries: &[[u8; 16]],
) -> Option<MultiHopConfig> {
    if let Some(cur) = current {
        let (cur_relay, cur_exit) = circuit_identity(cur);
        // A 1-hop circuit's entry and exit resolve to the SAME directory
        // node. Keep it when that node is still present, still matches the
        // exit-country hint, and (ADR 36) is not draining: a draining exit
        // must NOT be kept sticky, else a drain-triggered reconnect re-picks
        // it instead of migrating away.
        if let (Some(ri), Some(xi)) = (relay_index(dir, &cur_relay), exit_index(dir, &cur_exit))
            && ri == xi
            && country_matches(exit_country, &dir.nodes[ri].country)
            && !exclude_exit_ids.contains(&cur_exit)
            && !unroutable_entries.contains(&cur_relay)
        {
            return assemble(dir, ri, ri, enable_gso, use_warren_obfuscation);
        }
    }
    select_one_hop_among(
        dir,
        exit_country,
        enable_gso,
        use_warren_obfuscation,
        exclude_exit_ids,
        unroutable_entries,
    )
}

/// Selects a **1-hop** circuit: one node serves as both the entry relay
/// and the exit, both reached on the node's unified `:443` dispatcher.
/// Honors the `exit_country` hint and picks the heaviest node,
/// deterministically.
///
/// Toggle OFF uses this. The fleet is multi-hop only, so OFF must still
/// ride the multi-hop wire protocol, it just collapses the circuit onto a
/// single trusted node (1-hop privacy, same as a classic VPN). Returning
/// `None` here would make the exit reject the handshake and strand the daemon in the
/// blocked state.
#[must_use]
pub fn select_one_hop_circuit(
    dir: &VerifiedMultiHopDirectory,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    exclude_exit_ids: &[[u8; 16]],
) -> Option<MultiHopConfig> {
    select_one_hop_among(
        dir,
        exit_country,
        enable_gso,
        use_warren_obfuscation,
        exclude_exit_ids,
        &[],
    )
}

/// [`select_one_hop_circuit`] among the nodes this network routes, or among
/// all of them when it routes none (see [`routable_pairs`]).
pub(crate) fn select_one_hop_among(
    dir: &VerifiedMultiHopDirectory,
    exit_country: &str,
    enable_gso: bool,
    use_warren_obfuscation: bool,
    exclude_exit_ids: &[[u8; 16]],
    unroutable_entries: &[[u8; 16]],
) -> Option<MultiHopConfig> {
    let matching: Vec<usize> = dir
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| country_matches(exit_country, &n.country))
        // ADR 36: a draining exit is skipped so a drain-triggered reconnect
        // migrates to a different node (1-hop collapses entry+exit onto one
        // node, so excluding the exit excludes the whole circuit).
        .filter(|(_, n)| !exclude_exit_ids.contains(n.exit.exit_id.as_bytes()))
        .map(|(i, _)| i)
        .collect();
    let routed: Vec<usize> = matching
        .iter()
        .copied()
        .filter(|&i| !unroutable_entries.contains(&dir.nodes[i].relay.relay_id))
        .collect();
    let candidates = if routed.is_empty() { matching } else { routed };
    // The pick is the shared deterministic rule (highest weight, ties broken
    // by the smallest exit_id): `warren_discovery_core::pick_exit`, promoted
    // from this very function so every client family lands on the same node
    // for the same directory. Previously this rolled a weighted RNG on every
    // call, so when more than one node was a candidate (notably when the
    // exit-country hint is empty, which makes every node match) the
    // selection changed on each poll. The directory updater saw a
    // "different" circuit each time and tore the tunnel down to reconnect,
    // an endless reconnect loop that blocked all traffic. Do NOT reintroduce
    // per-call randomness here or in the shared crate.
    let ranked: Vec<ExitCandidate> = candidates
        .iter()
        .map(|&i| ExitCandidate::from(&dir.nodes[i]))
        .collect();
    let idx = candidates[pick_exit(&ranked)?];
    assemble(dir, idx, idx, enable_gso, use_warren_obfuscation)
}

/// Fetches and fully verifies the directory from warren-api.
///
/// # Errors
/// - [`Error::NotPublished`] on `404` (no directory yet).
/// - [`Error::Status`] on any other non-200.
/// - [`Error::VerifyBody`] if the trust chain does not verify.
/// - [`Error::Expired`] if the signed `expires_at` is in the past.
///
/// The node identities a `/v3` copy names come with it, for every dial
/// through the directory.
pub async fn fetch_and_verify(
    http: &reqwest::Client,
    api_url: &str,
    server_pins: &[String],
    root_pins: &[String],
    now_unix: u64,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), Error> {
    match fetch_verify_with_body(
        http,
        api_url,
        server_pins,
        root_pins,
        crate::warren_product_config::directory_followers(),
        now_unix,
        &Floor::new(Vec::new(), 0),
        None,
    )
    .await?
    {
        DirectoryFetch::Updated {
            dir, identities, ..
        } => Ok((dir, identities)),
        // Unreachable without a validator (the request carries no
        // If-None-Match); surfaced as the raw status defensively.
        DirectoryFetch::NotModified => Err(Error::Status(304)),
    }
}

/// One conditional directory fetch.
enum DirectoryFetch {
    /// `304`: the cached directory is current.
    NotModified,
    /// A fresh, fully verified directory plus its raw signed body (to
    /// persist for the cold-start cache), the next request validator, and
    /// the node identities a `/v3` copy names (empty for `/v1` and `/v2`).
    Updated {
        dir: VerifiedMultiHopDirectory,
        body: String,
        etag: Option<String>,
        identities: NodeIdentities,
        /// The server and root generations a `/v3` copy verified under, which
        /// the high-water mark is judged and raised under; `None` for a
        /// legacy copy, verified under the compiled pins that no chain
        /// rotates, which the whole mark binds.
        anchors: Option<Vec<u64>>,
    },
}

/// Like [`fetch_and_verify`] but conditional (`etag`) and returning the raw
/// signed JSON body, so the caller can persist it for a cold-start disk
/// cache and later re-verify it from scratch (see
/// [`verify_cached_directory`]). `followers` are the server and root anchors
/// of the compiled environment as this daemon follows them
/// ([`crate::warren_product_config::directory_followers`]): with them the
/// `/v3` route is read first, and `/v2` only on a `404` from a route no
/// verified `/v3` directory was taken from yet. `high_water` is the
/// caller's anti-rollback high-water mark: a `/v3` copy below it, under the
/// anchors it verified under, is refused inside its verification.
#[expect(clippy::too_many_arguments)]
async fn fetch_verify_with_body(
    http: &reqwest::Client,
    api_url: &str,
    server_pins: &[String],
    root_pins: &[String],
    followers: Option<(&AnchorFollower, &AnchorFollower)>,
    now_unix: u64,
    high_water: &Floor,
    etag: Option<String>,
) -> Result<DirectoryFetch, Error> {
    if let Some(followers) = followers
        && let Some(fetched) = fetch_v3(http, api_url, followers, now_unix, high_water).await?
    {
        return Ok(fetched);
    }
    let trust_v3 = followers.map(|(server, root)| DirectoryTrustV3 {
        server: server.trust(),
        root: root.trust(),
    });
    let trust_v3 = trust_v3.as_ref();
    // The DUAL-STACK route first: it is the only copy carrying each relay's
    // second address family, without which a host on an IPv6-only network has
    // nothing to dial. A backend that predates the route answers 404, and the
    // frozen route answers everything else, so this daemon keeps working
    // against both (`incidents/2026-09-21-a-new-directory-field-*` explains why
    // it is a route and not a field).
    let base = api_url.trim_end_matches('/');
    let dual_stack = format!("{base}{MULTIHOP_DIRECTORY_PATH_V2}");
    let frozen = format!("{base}{MULTIHOP_DIRECTORY_PATH_V1}");
    let (body, etag) = match conditional_get(http, &dual_stack, etag.clone()).await? {
        FetchResponse::NotModified => return Ok(DirectoryFetch::NotModified),
        FetchResponse::Status(404) => match conditional_get(http, &frozen, etag).await? {
            FetchResponse::NotModified => return Ok(DirectoryFetch::NotModified),
            FetchResponse::Status(404) => return Err(Error::NotPublished),
            FetchResponse::Status(status) => return Err(Error::Status(status)),
            FetchResponse::Oversized => return Err(Error::Oversized),
            FetchResponse::Body { body, etag } => (body, etag),
        },
        FetchResponse::Status(status) => return Err(Error::Status(status)),
        FetchResponse::Oversized => return Err(Error::Oversized),
        FetchResponse::Body { body, etag } => (body, etag),
    };
    let (verified, identities) =
        verify_pinned_directory_under(&body, server_pins, root_pins, trust_v3)?;
    if verified.is_expired(now_unix) {
        return Err(Error::Expired);
    }
    Ok(DirectoryFetch::Updated {
        dir: verified,
        body,
        etag,
        identities,
        anchors: None,
    })
}

/// The generations of the server and root anchors `followers` hold, `[0, 0]`
/// without them: what the high-water mark is recorded under when a copy that
/// verified under no followed anchor (a legacy copy, the cached seed) raises
/// it.
fn anchors_of(followers: Option<(&AnchorFollower, &AnchorFollower)>) -> Vec<u64> {
    followers.map_or_else(
        || vec![0, 0],
        |(server, root)| vec![server.generation(), root.generation()],
    )
}

/// The `/v3` directory under the followed server and root anchors, read as
/// every `/v3` document of the app is
/// ([`warren_product_env::followed::read_multihop_directory_under`]), or
/// `None` to read `/v2`: a `404` from a route no verified `/v3` directory was
/// taken from yet (a backend without anchor keys or chain). The `/v3` read is
/// unconditional: a copy read there is downloaded and verified in full.
///
/// # Errors
///
/// [`Error::V3Refused`] for any other answer that is not a verified, unexpired
/// directory, a `404` on a route one was taken from included: the cached
/// directory stays, and `/v2` is not read on it. [`Error::V3Unanswered`] when
/// the host does not answer: `/v2` lives on the same host, and asking it
/// would only cost the refresh a second timeout.
async fn fetch_v3(
    http: &reqwest::Client,
    api_url: &str,
    (server, root): (&AnchorFollower, &AnchorFollower),
    now_unix: u64,
    high_water: &Floor,
) -> Result<Option<DirectoryFetch>, Error> {
    // The loop's anti-rollback gate runs inside the verification, under the
    // anchors the copy verified under, so a copy below the generation it
    // holds never marks its route, and a rotation releases it.
    let read = read_multihop_directory_under(
        Some(server),
        Some(root),
        &|path| crate::warren_artifact_refresh::v3_get(http, api_url, path),
        |_, verified, anchors| {
            verified.directory.is_expired(now_unix)
                || verified.directory.generation < high_water.under(anchors)
        },
    )
    .await;
    match read {
        DocumentRead::Verified(((body, verified), anchors)) => {
            // The stack signs under its composite server anchor: from now on
            // its route KEM key must carry the envelope of that anchor too.
            warren_api::CompositeServer::process().learned(server.trust());
            // Every dial asks a node this copy names with a composite
            // identity for its proof.
            let identities = node_identities_of(&verified);
            // Its signed client floor raises the floors every dial of the
            // daemon reads; a lower one later lowers nothing.
            let _ = talpid_warren_tunnel::app_routes::client_floor::adopt_directory_floor(
                &verified.directory,
            );
            Ok(Some(DirectoryFetch::Updated {
                dir: verified.directory,
                body,
                etag: None,
                identities,
                anchors: Some(anchors),
            }))
        }
        DocumentRead::Legacy => Ok(None),
        DocumentRead::Refused { status } => Err(Error::V3Refused(status)),
        DocumentRead::Unanswered => Err(Error::V3Unanswered),
    }
}

/// Parse + version-gate a path-quality advisory body. `None` on any
/// mismatch: the advisory is best-effort and absence is always neutral.
fn parse_path_quality(body: &str) -> Option<PathQualityAdvisory> {
    let advisory: PathQualityAdvisory = serde_json::from_str(body).ok()?;
    (advisory.version == PATH_QUALITY_VERSION).then_some(advisory)
}

/// Best-effort fetch of the UNSIGNED path-quality advisory
/// (`GET /v1/multihop/path-quality`). Any transport, status, parse, or
/// version failure is simply "no advisory": it may only ever bias the
/// order of circuits the signed directory already admitted, so there is
/// nothing to fail closed over.
async fn fetch_path_quality(http: &reqwest::Client, api_url: &str) -> Option<PathQualityAdvisory> {
    let url = format!("{}/v1/multihop/path-quality", api_url.trim_end_matches('/'));
    let resp = http.get(&url).send().await.ok()?;
    if resp.status() != reqwest::StatusCode::OK {
        return None;
    }
    let body = crate::warren_artifact_refresh::read_capped(
        resp,
        crate::warren_artifact_refresh::MAX_RESPONSE_BYTES,
    )
    .await
    .ok()??;
    parse_path_quality(&String::from_utf8_lossy(&body))
}

/// File name of the on-disk directory cache (sits next to the daemon's
/// other Warren caches). The stored bytes are the SIGNED API payload, so
/// loading re-runs the full verification (signature + root pin +
/// structure) and a tampered or unsigned file is rejected exactly like a
/// hostile server response. Freshness alone is softer: an expired body
/// within [`STALE_SEED_MAX_AGE`] still seeds the boot selection
/// ([`CachedSeed::Stale`]); older than that it is rejected.
const DIRECTORY_CACHE_FILE: &str = "warren-multihop-directory.json";

/// Outcome of re-verifying the on-disk cache for the cold-start seed.
#[derive(Debug)]
enum CachedSeed {
    /// Verified and within its signed `expires_at`.
    Fresh(VerifiedMultiHopDirectory),
    /// Signature, pins and structure all verified, but `expires_at` is
    /// past: trustworthy authorship, stale content. A machine that was
    /// off longer than the 6 h expiry window (any overnight shutdown)
    /// always boots in this state, and refusing the seed here left the
    /// first connect with no circuit: NoCircuit fails closed, the blocked
    /// state takes DNS down, and the live refresh that would fix it
    /// cannot resolve the API host until the user manually disconnects.
    /// Usable as a boot seed only; the immediate live fetch replaces it.
    /// The updater already keeps an in-memory directory past its expiry
    /// when fetches fail, so this matches steady-state behavior. Staleness
    /// is bounded by [`STALE_SEED_MAX_AGE`]; within it, dialing a
    /// decommissioned endpoint fails the key-pinned handshake
    /// (recoverable, retried) while the live fetch converges, which still
    /// beats booting with no circuit.
    Stale(VerifiedMultiHopDirectory),
}

/// The one trust path of every directory, live or cached. An empty server
/// pin set is refused here: the contract verifier reads it as
/// trust-on-first-use, and a build whose environment has no server key must
/// trust no directory at all. (An empty ROOT set is the explicit
/// `INSECURE_TOFU` development mode, decided by [`root_pin_mode`].)
///
/// A body of either form is accepted, as the cache holds whichever route
/// served it: a `/v3` envelope only under the composite anchors of the
/// compiled environment, anything else under the Ed25519 pins. The node
/// identities a `/v3` copy names come with it, so a cached copy holds every
/// dial to the same proof as the live one. `trust_v3` is the compiled
/// environment's (`directory_trust_v3`) outside the tests.
fn verify_pinned_directory_under(
    body: &str,
    server_pins: &[String],
    root_pins: &[String],
    trust_v3: Option<&DirectoryTrustV3>,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), Error> {
    if server_pins.is_empty() {
        return Err(Error::NoPinnedServerKey);
    }
    let server_refs: Vec<&str> = server_pins.iter().map(String::as_str).collect();
    let root_refs: Vec<&str> = root_pins.iter().map(String::as_str).collect();
    Ok(verify_directory_body(
        body,
        &server_refs,
        &root_refs,
        trust_v3,
    )?)
}

/// Re-verify a cached signed directory body. Same trust path as a live
/// fetch: a tampered or unsigned file fails closed. Freshness is
/// reported, not enforced ([`CachedSeed::Stale`]): the boot seed is the
/// one consumer for which an expired-but-authentic directory beats none.
/// The node identities the body names come with it. The boot seed reads it
/// through [`verify_cached_directory_under`]; this form, under the compiled
/// environment's anchors, is the one the tests hold to that trust path.
#[cfg(test)]
fn verify_cached_directory(
    body: &str,
    server_pins: &[String],
    root_pins: &[String],
    now_unix: u64,
) -> Result<(CachedSeed, NodeIdentities), Error> {
    verify_cached_directory_under(
        body,
        server_pins,
        root_pins,
        crate::warren_product_config::directory_trust_v3().as_ref(),
        now_unix,
    )
}

/// [`verify_cached_directory`] with a `/v3` body held to `trust_v3`.
fn verify_cached_directory_under(
    body: &str,
    server_pins: &[String],
    root_pins: &[String],
    trust_v3: Option<&DirectoryTrustV3>,
    now_unix: u64,
) -> Result<(CachedSeed, NodeIdentities), Error> {
    let (verified, identities) =
        verify_pinned_directory_under(body, server_pins, root_pins, trust_v3)?;
    if verified.is_expired(now_unix) {
        if now_unix.saturating_sub(verified.expires_at) > STALE_SEED_MAX_AGE.as_secs() {
            return Err(Error::Expired);
        }
        return Ok((CachedSeed::Stale(verified), identities));
    }
    Ok((CachedSeed::Fresh(verified), identities))
}

/// What a synchronous boot seed produced from the on-disk cache.
pub(crate) struct BootSeed {
    /// The verified directory, handed to the updater so its first pass
    /// starts from the same trusted set instead of re-reading the file.
    pub directory: VerifiedMultiHopDirectory,
    /// The node identities the directory names, handed to every dial of
    /// the boot connect.
    pub identities: NodeIdentities,
    /// The circuit selected from it. `None` when the directory holds no
    /// pair satisfying the country hints.
    pub circuit: Option<MultiHopConfig>,
    /// Whether the body was past its signed `expires_at`.
    pub stale: bool,
}

/// Reads and verifies the on-disk directory cache and selects a circuit
/// from it, synchronously.
///
/// The daemon dispatches its boot `Connect` with no barrier on the
/// updater's first pass, so a circuit published from that pass can lose
/// the race by under a millisecond, leaving the tunnel start with `None`.
/// That fails closed on `NoCircuit`, which is non-recoverable, so the
/// host parks in a blocking error state with no retry (incident
/// 2026-08-08). Seeding before the daemon can dial removes the race
/// instead of widening the window it has to win.
pub(crate) fn boot_seed(
    settings_dir: &std::path::Path,
    server_pins: &[String],
    root_mode: &RootPinMode,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
) -> Option<BootSeed> {
    let (root_pins, unconfigured) = root_pins_of(root_mode);
    if unconfigured {
        return None;
    }
    let body = std::fs::read_to_string(settings_dir.join(DIRECTORY_CACHE_FILE)).ok();
    boot_seed_from(
        body.as_deref(),
        server_pins,
        &root_pins,
        settings,
        now_unix(),
    )
}

/// How old the signed list held may be for a connect to dial without reading
/// it again beside the dial.
const CONNECT_READ_OLDER_THAN: Duration = Duration::from_secs(30);

/// Hands the boot seed's directory to the judge of the signed list held, and
/// moves the seed's circuit off an exit that judge withdraws, before the boot
/// connect dials it: the directory's own first pass, which does both, runs
/// after that connect is dispatched, and a boot would otherwise make one dial
/// of an evicted exit.
pub(crate) async fn settle_boot_seed(
    seed: &mut BootSeed,
    generator: &crate::tunnel::ParametersGenerator,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
) {
    generator
        .set_warren_directory_exits(directory_exits(&seed.directory))
        .await;
    generator
        .set_warren_node_identities(seed.identities.clone())
        .await;
    let mut unavailable = generator.warren_roster_unavailable_exits().await;
    for exit_id in talpid_warren_tunnel::app_routes::exits_below_floor(
        &seed.directory,
        generator.warren_seal_floor().await,
    ) {
        if !unavailable.contains(&exit_id) {
            unavailable.push(exit_id);
        }
    }
    let Some(circuit) = seed.circuit.as_ref() else {
        return;
    };
    if circuit_still_usable(&seed.directory, settings, circuit, &unavailable) {
        return;
    }
    seed.circuit = select_circuit_for_pass(
        &seed.directory,
        settings,
        None,
        &unavailable,
        &unavailable,
        &[],
        &unroutable_entries_of(&seed.directory),
        detect_client_locality(),
        None,
        &RttCache::new(),
        now_unix(),
    )
    .map(|(circuit, _)| circuit);
}

/// Pure core of [`boot_seed`], parameterized on the cache body so the
/// trust path and the selection are testable without touching disk.
fn boot_seed_from(
    body: Option<&str>,
    server_pins: &[String],
    root_pins: &[String],
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    now_unix: u64,
) -> Option<BootSeed> {
    boot_seed_under(
        body,
        server_pins,
        root_pins,
        crate::warren_product_config::directory_trust_v3().as_ref(),
        settings,
        now_unix,
    )
}

/// [`boot_seed_from`] with a cached `/v3` body held to `trust_v3`.
fn boot_seed_under(
    body: Option<&str>,
    server_pins: &[String],
    root_pins: &[String],
    trust_v3: Option<&DirectoryTrustV3>,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    now_unix: u64,
) -> Option<BootSeed> {
    let (directory, identities, stale) =
        match verify_cached_directory_under(body?, server_pins, root_pins, trust_v3, now_unix) {
            Ok((CachedSeed::Fresh(dir), identities)) => (dir, identities, false),
            Ok((CachedSeed::Stale(dir), identities)) => (dir, identities, true),
            Err(_) => return None,
        };
    // The boot connect dials before the first live read: the cached copy's
    // signed floor applies to it already.
    let _ = talpid_warren_tunnel::app_routes::client_floor::adopt_directory_floor(&directory);
    let circuit = select_boot_circuit(&directory, settings, now_unix);
    Some(BootSeed {
        directory,
        identities,
        circuit,
        stale,
    })
}

/// The updater's first-pass selection, with the inputs a cold boot has:
/// no current circuit, nothing drained, no advisory and no measured RTT.
/// Kept identical to the loop's own call so the seed and the first pass
/// agree, which is what lets the updater adopt the seeded circuit as its
/// `last_circuit` and skip a reconnect it has no reason to request.
fn select_boot_circuit(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    select_next_circuit(
        dir,
        settings,
        None,
        &[],
        &[],
        &unroutable_entries_of(dir),
        detect_client_locality(),
        None,
        &RttCache::new(),
        now_unix,
    )
}

/// The directory's entries this host cannot route now (see
/// [`routable_pairs`]).
pub(crate) fn unroutable_entries_of(dir: &VerifiedMultiHopDirectory) -> Vec<[u8; 16]> {
    let relays: Vec<&warrenguard_multihop::RelayDescriptorSigned> =
        dir.nodes.iter().map(|n| &n.relay).collect();
    talpid_warren_tunnel::warren_unroutable_relays(&relays)
}

/// Resolves a [`RootPinMode`] to its pin set plus whether multi-hop is
/// unconfigured (fail-closed). Pure: the operator-facing warnings stay in
/// [`spawn`] so resolving the same mode twice does not log twice.
fn root_pins_of(mode: &RootPinMode) -> (Vec<String>, bool) {
    match mode {
        RootPinMode::Pinned(pins) => (pins.clone(), false),
        RootPinMode::InsecureTofu => (Vec::new(), false),
        RootPinMode::Unconfigured => (Vec::new(), true),
    }
}

/// Why a caller asks the updater for an immediate pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrainPassCause {
    /// An exit announced a drain: the drain reactor or the egress probe,
    /// which recorded the exit in the drained set first. It rebuilds the
    /// tunnel itself when the pass answers [`WarrenDrainPass::Rebuild`].
    ExitDrained,
    /// The entry relay with this directory `relay_id` deliberately refused a
    /// dial: the dial-refusal hook, which stays on the supervisor's backoff
    /// whatever the answer. The updater records it only when it names the
    /// entry of the two-hop circuit in use, then moves that circuit to
    /// another entry for the same exit (see [`RefusedEntries`]).
    EntryRefused([u8; 16]),
}

/// ADR 36 gap-free drain path: a request the drain reactor, the egress probe
/// or the dial-refusal hook posts to the updater. The updater runs an
/// immediate cache-only selection pass and answers with what it did.
pub(crate) struct DrainMigrationRequest {
    pub cause: DrainPassCause,
    /// Answered with the pass outcome.
    pub reply: tokio::sync::oneshot::Sender<WarrenDrainPass>,
}

/// Sender half handed to [`crate::tunnel::ParametersGenerator`] so the
/// tunnel's drain reactor can trigger an on-demand drain pass.
pub(crate) type DrainMigrationTx = tokio::sync::mpsc::UnboundedSender<DrainMigrationRequest>;

/// Ceiling on waiting for a roster re-read to land before a pass selects on
/// it. A pass that gives up decides on the roster it holds, and the re-read,
/// left running, wakes another pass when it lands: a read never holds a dial
/// back for longer than this.
pub(crate) const ROSTER_REFRESH_WAIT: Duration = Duration::from_secs(2);

/// How long a gap-free return to the pin may take to land before the daemon
/// takes it as failed: the supervisor keeps the session on the fallback when
/// the overlap dial or the pre-swap gate refuses the pin.
const RETURN_LAND_WAIT: Duration = Duration::from_secs(20);

/// How often a hold checks that the fallback it keeps still carries traffic.
///
/// What a fallback that dies during the hold costs, measured on the bench
/// (2026-12-02): 12.5 s without traffic, from the
/// last packet on the fallback to the first on the pin. It adds up as:
/// - 6.3 s for the hold to notice: two missed checks in a row, this far apart,
///   so between 5 and 10 s after the loss depending on where the checks fall;
/// - 5.6 s for the reconnect attempt already dialling the stopped fallback to
///   fail: the return to the pin retargets the supervisor, and a retarget
///   takes effect at the next attempt, by design (the engine's tests pin it:
///   a refusal is charged to the node the attempt dialled);
/// - 0.4 s to rebuild the tunnel, the pin's exit having assigned another
///   inner IPv4.
const HOLD_SESSION_CHECK: Duration = Duration::from_secs(5);

/// The circuit a session runs on when it is on `c`.
fn session_circuit_of(c: &MultiHopConfig) -> talpid_warren_tunnel::SessionCircuit {
    let (relay_id, exit_id) = circuit_identity(c);
    talpid_warren_tunnel::SessionCircuit {
        relay_id: Some(relay_id),
        exit_id,
    }
}

/// Whether a return onto `pin` landed within `within`, judged on the circuit
/// of the session the supervisor publishes, entry and exit: a committed swap
/// and a cold redial onto the retargeted circuit both put it there, and only
/// the swap reports itself. Only a session still published on another
/// circuit at the deadline says the return failed; none published then means
/// the supervisor is redialling, and it redials its target, the pin.
async fn return_landed(
    generator: &crate::tunnel::ParametersGenerator,
    pin: talpid_warren_tunnel::SessionCircuit,
    within: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let in_use = generator.warren_circuit_in_use().await;
        if in_use == Some(pin) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return in_use.is_none();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Resolves once the session of the tunnel stops carrying traffic: checked
/// twice in a row, [`HOLD_SESSION_CHECK`] apart, so a redial that brings the
/// session back at once does not end a hold.
async fn fallback_session_lost(generator: crate::tunnel::ParametersGenerator) {
    let mut missed = 0;
    loop {
        tokio::time::sleep(HOLD_SESSION_CHECK).await;
        if generator.warren_circuit_in_use().await.is_some() {
            missed = 0;
        } else {
            missed += 1;
            if missed >= 2 {
                return;
            }
        }
    }
}

/// Ceiling on waiting for the updater's drain-pass answer. Slightly above
/// [`FETCH_TIMEOUT`] so a request queued behind an in-flight periodic fetch
/// still gets its real answer; past it the caller stops waiting instead of
/// staying wedged on a dead updater.
const DRAIN_MIGRATION_REPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// Ask the updater for an immediate drain pass and report what it did.
/// [`WarrenDrainPass::Stay`] on every degraded path (no updater wired,
/// updater gone, reply timeout): without a pass no other circuit is known, and
/// a rebuild would redial the circuit in use, the draining exit.
pub(crate) async fn request_drain_migration(
    tx: Option<&DrainMigrationTx>,
    cause: DrainPassCause,
) -> WarrenDrainPass {
    let Some(tx) = tx else {
        return WarrenDrainPass::Stay;
    };
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    if tx
        .send(DrainMigrationRequest {
            cause,
            reply: reply_tx,
        })
        .is_err()
    {
        return WarrenDrainPass::Stay;
    }
    match tokio::time::timeout(DRAIN_MIGRATION_REPLY_TIMEOUT, reply_rx).await {
        Ok(Ok(outcome)) => outcome,
        _ => WarrenDrainPass::Stay,
    }
}

/// Resolve the directory node whose entry relay carries `relay_id` to
/// its exit identity (the drain avoid-set key). `None` when the relay is
/// not in the directory (stale circuit against a refreshed directory).
fn entry_node_exit_id(dir: &VerifiedMultiHopDirectory, relay_id: [u8; 16]) -> Option<[u8; 16]> {
    dir.nodes
        .iter()
        .find(|n| n.relay.relay_id == relay_id)
        .map(|n| *n.exit.exit_id.as_bytes())
}

/// Entry relays that refused a dial, by directory `relay_id`, each with the
/// unix second of its last refusal; forgotten after the drain avoid window.
///
/// A refusal is not authenticated: a close in the handshake can be forged on
/// path, and a peer holding only the cover certificate can refuse before the
/// relay proves its identity. So it only ever moves a two-hop circuit to
/// another entry for the same exit ([`off_refused_entry`]). Acted on for an
/// exit, it would let whoever forges it choose the user's exit by
/// elimination, and a hostile entry, which sees the client's address and
/// reads the exit id in the setup frame, could then hold both ends of the
/// circuit. Only the exit's sealed drain advisory moves the exit.
#[derive(Debug, Default)]
struct RefusedEntries(Vec<([u8; 16], u64)>);

impl RefusedEntries {
    /// Record a refusal by `relay_id` when it names the entry of `current`, a
    /// two-hop circuit, and say whether it was recorded. A refusal naming any
    /// other node says nothing about the circuit in use (a dial still in
    /// flight to an entry it already left), and on a one-hop circuit the
    /// refusing node is the exit: that circuit stays on the supervisor's
    /// backoff.
    fn record(
        &mut self,
        current: Option<&MultiHopConfig>,
        relay_id: [u8; 16],
        now_unix: u64,
    ) -> bool {
        if !current.is_some_and(|c| !c.single_node && c.relay.relay_id == relay_id) {
            return false;
        }
        self.0
            .retain(|&(id, at)| id != relay_id && Self::live(at, now_unix));
        self.0.push((relay_id, now_unix));
        true
    }

    /// The entries refused within the avoid window.
    fn active(&mut self, now_unix: u64) -> Vec<[u8; 16]> {
        self.0.retain(|&(_, at)| Self::live(at, now_unix));
        self.0.iter().map(|&(id, _)| id).collect()
    }

    fn live(at: u64, now_unix: u64) -> bool {
        now_unix.saturating_sub(at) < crate::tunnel::WARREN_DRAINED_EXIT_TTL_SECS
    }
}

/// Why an updater pass changed the circuit, which decides how the change is
/// applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CircuitChange {
    /// A node of the previous circuit announced a drain: move gap-free, with
    /// the same-country exit ladder for a pinned-port conflict.
    Drained,
    /// The previous entry refused a dial and the new circuit keeps its exit:
    /// move gap-free onto the new entry, with no ladder, since every rung of
    /// it is another exit.
    RefusedEntry,
    /// The location the circuit had left can be served again: move
    /// gap-free, with no ladder, and without a maintenance notice.
    ReturnToPin,
    /// A directory refresh or a settings edit: reconnect.
    Other,
}

fn circuit_change(
    dir: Option<&VerifiedMultiHopDirectory>,
    prev: Option<&MultiHopConfig>,
    next: Option<&MultiHopConfig>,
    drained: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
) -> CircuitChange {
    let Some(prev) = prev else {
        return CircuitChange::Other;
    };
    let (prev_entry, prev_exit) = circuit_identity(prev);
    let entry_node_drained = dir
        .and_then(|dir| entry_node_exit_id(dir, prev_entry))
        .is_some_and(|node| drained.contains(&node));
    if drained.contains(&prev_exit) || entry_node_drained {
        return CircuitChange::Drained;
    }
    if !prev.single_node
        && refused_entries.contains(&prev_entry)
        && next.is_some_and(|next| !next.single_node && circuit_identity(next).1 == prev_exit)
    {
        return CircuitChange::RefusedEntry;
    }
    CircuitChange::Other
}

/// The circuit an updater pass selects from the cached directory: two-hop
/// when multi-hop is on, one-hop otherwise. `drained` holds the exits whose
/// sealed drain advisory arrived, left out in both roles; `refused_entries`
/// only ever replaces the entry of a two-hop circuit.
// The updater's selection surface, flat like the pickers it dispatches to.
#[expect(clippy::too_many_arguments)]
fn select_next_circuit(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    current: Option<&MultiHopConfig>,
    drained: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
    unroutable_entries: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    entry_rtt: &RttCache,
    now_unix: u64,
) -> Option<MultiHopConfig> {
    if settings.enabled {
        pick_two_hop_circuit_with_rtt(
            dir,
            &settings.entry_country,
            &settings.exit_country,
            true,
            true,
            current,
            drained,
            refused_entries,
            unroutable_entries,
            locality,
            advisory,
            entry_rtt,
            now_unix,
        )
    } else {
        pick_one_hop_circuit(
            dir,
            &settings.exit_country,
            true,
            true,
            current,
            drained,
            unroutable_entries,
        )
    }
}

/// Whether a pass's circuit honours the location the user pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinFallback {
    WithinPin,
    /// Every exit of the pinned location is withdrawn, so the circuit runs
    /// elsewhere until one returns.
    OutsidePin,
}

/// [`select_next_circuit`], widened past the user's location pin when the
/// pinned location has no usable exit.
///
/// A pin is a preference about where traffic leaves, and the kill switch
/// turns an unsatisfiable one into a host with no network at all: on
/// 2026-12-01 a rollout drained the only NL exit and every connect of a
/// client pinned to NL failed closed until the drain ended. Widening keeps
/// the tunnel up; the next pass returns to the pin as soon as an exit there
/// is usable again, since the strict selection always runs first.
///
/// A circuit in use is kept while no node of it is among `unavailable` (the
/// signed roster and the sealed drain advisories) and it still has the shape
/// the settings ask for: a directory that momentarily lacks a country then
/// moves nobody. Widening drops the exit pin first, then the entry pin, then
/// both, so a withdrawn entry does not cost the user their exit country.
#[expect(
    clippy::too_many_arguments,
    reason = "Mirrors select_next_circuit, whose inputs are all independent per-pass snapshots."
)]
fn select_circuit_for_pass(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    current: Option<&MultiHopConfig>,
    pin_unavailable: &[[u8; 16]],
    unavailable: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
    unroutable_entries: &[[u8; 16]],
    locality: ClientLocality,
    advisory: Option<&PathQualityAdvisory>,
    entry_rtt: &RttCache,
    now_unix: u64,
) -> Option<(MultiHopConfig, PinFallback)> {
    let select = |settings: &mullvad_types::settings::WarrenMultiHopSettings,
                  unavailable: &[[u8; 16]]| {
        select_next_circuit(
            dir,
            settings,
            current,
            unavailable,
            refused_entries,
            unroutable_entries,
            locality,
            advisory,
            entry_rtt,
            now_unix,
        )
    };
    // Within the pin, `pin_unavailable` says what may not serve it: what may
    // not be dialled, and on a working fallback what is not known to serve.
    if let Some(circuit) = select(settings, pin_unavailable) {
        return Some((circuit, PinFallback::WithinPin));
    }
    if current.is_some_and(|c| {
        !refused_entries.contains(&circuit_identity(c).0)
            && circuit_still_usable(dir, settings, c, unavailable)
    }) {
        return None;
    }
    let any_exit = mullvad_types::settings::WarrenMultiHopSettings {
        exit_country: String::new(),
        ..settings.clone()
    };
    let mut widenings = vec![any_exit];
    if settings.enabled {
        let any_entry = mullvad_types::settings::WarrenMultiHopSettings {
            entry_country: String::new(),
            ..settings.clone()
        };
        let any_location = mullvad_types::settings::WarrenMultiHopSettings {
            entry_country: String::new(),
            exit_country: String::new(),
            ..settings.clone()
        };
        widenings.extend([any_entry, any_location]);
    }
    widenings
        .iter()
        .find_map(|widened| select(widened, unavailable))
        .map(|circuit| (circuit, PinFallback::OutsidePin))
}

/// The exits `dir` names, by id and Ed25519 key: the fleet the signed exit
/// list is judged over.
fn directory_exits(
    dir: &VerifiedMultiHopDirectory,
) -> std::sync::Arc<[crate::warren_relay_selector::DirectoryExit]> {
    dir.nodes
        .iter()
        .map(|node| (*node.exit.exit_id.as_bytes(), node.exit.exit_ed25519_pubkey))
        .collect::<Vec<_>>()
        .into()
}

/// Whether a circuit in use may carry on: it has the shape the settings ask
/// for, and neither of its nodes is among `unavailable`.
fn circuit_still_usable(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    c: &MultiHopConfig,
    unavailable: &[[u8; 16]],
) -> bool {
    let (entry, exit) = circuit_identity(c);
    c.single_node != settings.enabled
        && !unavailable.contains(&exit)
        && entry_node_exit_id(dir, entry).is_none_or(|node| !unavailable.contains(&node))
}

/// Whether the return to a servable pin may wait out its hold on the circuit
/// in use: only while that circuit still carries traffic. A tunnel with no
/// session up (not Connected, or its supervisor redialling a dead fallback),
/// or an entry that refused a dial, carries none, and holding it would keep
/// the kill switch blocking the host while the pin can serve.
fn fallback_worth_holding(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    current: &MultiHopConfig,
    unavailable: &[[u8; 16]],
    refused_entries: &[[u8; 16]],
    carrying: bool,
) -> bool {
    carrying
        && !refused_entries.contains(&circuit_identity(current).0)
        && circuit_still_usable(dir, settings, current, unavailable)
}

/// Whether a circuit leaves where the user pinned: its exit country, and on
/// two hops its entry country.
fn circuit_honours_pin(
    dir: &VerifiedMultiHopDirectory,
    settings: &mullvad_types::settings::WarrenMultiHopSettings,
    c: &MultiHopConfig,
) -> bool {
    let entry_country = || {
        dir.nodes
            .iter()
            .find(|n| n.relay.relay_id == c.relay.relay_id)
            .map(|n| n.country.as_str())
    };
    country_matches(&settings.exit_country, &c.exit_country)
        && (!settings.enabled
            || settings.entry_country.is_empty()
            || entry_country()
                .is_some_and(|country| country_matches(&settings.entry_country, country)))
}

/// Answer every caller waiting on this updater pass with its outcome. A
/// caller that stopped waiting (tunnel torn down mid-pass, reply timeout) is
/// skipped harmlessly.
fn settle_drain_replies(pending: &mut Vec<PassWaiter>, outcome: WarrenDrainPass) {
    for waiter in pending.drain(..) {
        let _ = waiter.reply.send(outcome);
    }
}

/// Whether a caller that rebuilds the tunnel itself still waits on this pass.
/// One that stopped waiting (reply timeout) rebuilds nothing, so the pass must
/// then reconnect itself.
fn rebuilder_waiting(pending: &[PassWaiter]) -> bool {
    pending
        .iter()
        .any(|waiter| waiter.rebuilds && !waiter.reply.is_closed())
}

/// A caller waiting on the next updater pass.
struct PassWaiter {
    reply: tokio::sync::oneshot::Sender<WarrenDrainPass>,
    /// It rebuilds the tunnel itself on [`WarrenDrainPass::Rebuild`] (see
    /// [`DrainPassCause::ExitDrained`]).
    rebuilds: bool,
}

/// Break-before-make fallback for a circuit change that was not applied
/// gap-free. When a caller that rebuilds the tunnel itself is waiting on this
/// pass (see [`DrainPassCause::ExitDrained`]), the reconnect is NOT requested
/// here: it escalates the rebuild on the [`WarrenDrainPass::Rebuild`] reply,
/// and firing both triggers would rebuild the tunnel twice. A pass only dial
/// refusals wait on still reconnects, or the change is lost.
fn dispatch_reconnect_fallback(rebuilder_waiting: bool, request_reconnect: &dyn Fn()) {
    if rebuilder_waiting {
        log::info!(
            "Warren multi-hop: no gap-free migration possible; deferring the \
             rebuild to the drain reactor or egress probe waiting on this pass"
        );
        return;
    }
    request_reconnect();
}

/// Inputs the daemon hands the background updater at boot.
pub(crate) struct UpdaterConfig {
    /// warren-api base URL.
    pub api_url: String,
    /// Pinned server pubkey(s) (the relay-list server pin is reused).
    pub server_pins: Vec<String>,
    /// Root trust anchor handling ([`root_pin_mode`]).
    pub root_mode: RootPinMode,
    /// Live view of the user's multi-hop setting (enabled + country
    /// hints). The daemon pushes updates on every settings change so a
    /// toggle flip refreshes the circuit without a restart.
    pub settings_rx: tokio::sync::watch::Receiver<mullvad_types::settings::WarrenMultiHopSettings>,
    /// Generator the assembled config is pushed onto.
    pub parameters_generator: crate::tunnel::ParametersGenerator,
    /// Requests a tunnel reconnect when the active circuit changes. The
    /// daemon wires this to send `DaemonCommand::ReconnectIfWanted`.
    pub request_reconnect: std::sync::Arc<dyn Fn() + Send + Sync>,
    /// Invoked when a circuit change was CAUSED by a node of the previous
    /// circuit leaving (ADR 36 maintenance): a drained node, or an entry
    /// that refused a dial. The daemon wires this to the status cache so
    /// the UI can surface a self-expiring "server maintenance" banner.
    /// `None` disables the hook (tests).
    pub on_maintenance_migration: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Settings dir holding the optional `warren-multihop.json` dev
    /// override, used as a fallback when the directory API is
    /// unreachable (no network / dev without warren-api).
    pub settings_dir: std::path::PathBuf,
    /// Connectivity online-edge signal: the daemon bumps this counter on
    /// every offline→online transition (network reachability restored,
    /// notably on sleep/wake). The updater forces an immediate directory
    /// refresh on each bump instead of waiting out the coarse
    /// [`REFRESH_INTERVAL`] (whose tokio timer does not even advance while
    /// the host is asleep on macOS). `None` disables the hook (tests).
    pub online_edge_rx: Option<tokio::sync::watch::Receiver<u64>>,
    /// ADR 36 gap-free drain path: on-demand pass requests from the drain
    /// reactor (via [`crate::tunnel::ParametersGenerator::migrate_off_drained_exit`]).
    /// Each request triggers an immediate cache-only re-selection whose
    /// migration outcome is sent back on the carried oneshot. `None`
    /// disables the hook (the reactor then always rebuilds).
    pub drain_migration_rx: Option<tokio::sync::mpsc::UnboundedReceiver<DrainMigrationRequest>>,
    /// Bumped each time the signed exit roster is swapped in. The roster
    /// says which exits are withdrawn, so each bump re-selects from the
    /// cached directory at once: a pinned exit a rollout just drained is
    /// left, and one that came back is returned to, without waiting for the
    /// periodic pass. `None` disables the hook (tests).
    pub roster_changed_rx: Option<tokio::sync::watch::Receiver<u64>>,
    /// Counts the reads of the signed list the server answered, a list
    /// unchanged since the last included: such an answer swaps nothing, yet
    /// says the roster held is current.
    pub roster_answered_rx: Option<tokio::sync::watch::Receiver<u64>>,
    /// Told `true` when the circuit leaves the location the user pinned
    /// because the signed roster withdrew it, and `false` when it is back on
    /// it (or the user chose another location). The UI says so while it
    /// lasts. `None` disables the hook (tests).
    pub on_pin_fallback: Option<std::sync::Arc<dyn Fn(bool) + Send + Sync>>,
    /// Whether the user wants a tunnel (target state secured). The re-reads
    /// off a withdrawn pin run only then: a disconnected client fetching the
    /// list from its own address on that cadence would tell the API which
    /// country it pinned. `None` counts as always wanted (tests).
    pub secured_rx: Option<tokio::sync::watch::Receiver<bool>>,
    /// Cold-start seed from [`boot_seed`], already published to the
    /// generator by the daemon before it dispatched its boot connect. The
    /// updater adopts it as its starting directory and circuit so the first
    /// pass agrees with what the tunnel is already using. `None` when no
    /// usable cache existed, which leaves the live fetch as the only
    /// source (and the boot connect exposed to the race this seed exists
    /// to remove).
    pub boot_seed: Option<BootSeed>,
}

/// Spawns the background directory updater. It refreshes on a timer and
/// whenever the multi-hop setting changes, pushing the assembled
/// (or `None`) [`MultiHopConfig`] onto the generator and requesting a
/// reconnect when the active circuit changes.
pub(crate) fn spawn(mut cfg: UpdaterConfig) {
    // The API host resolves from the daemon's address cache
    // (`crate::warren_api_dns`): this refresh is one of the ways out of the
    // blocking state, and that state drops every DNS query on the host.
    let http = crate::warren_tls::configure(
        crate::warren_api_dns::with_api_resolver(reqwest::Client::builder().timeout(FETCH_TIMEOUT)),
        true,
    )
    .build()
    .expect("reqwest client build failed: invalid TLS backend configuration");

    // Resolve the root trust anchor once. `Unconfigured` fails closed:
    // multi-hop is refused so the client never trusts an unpinned,
    // server-supplied operational key.
    let (root_pins, unconfigured): (Vec<String>, bool) = match cfg.root_mode.clone() {
        RootPinMode::Pinned(pins) => (pins, false),
        RootPinMode::InsecureTofu => {
            log::warn!(
                "Warren multi-hop root pin is INSECURE_TOFU: the operational key is trusted \
                 as carried by the server. Dev/bench only - set WARREN_MULTIHOP_ROOT_PUBKEY \
                 to a pinned root pubkey in production."
            );
            (Vec::new(), false)
        }
        RootPinMode::Unconfigured => {
            log::warn!(
                "Warren multi-hop has no pinned root pubkey (WARREN_MULTIHOP_ROOT_PUBKEY unset \
                 and none baked); multi-hop is DISABLED (fail-closed). Set a root pin to enable."
            );
            (Vec::new(), true)
        }
    };

    tokio::spawn(async move {
        // The currently-applied circuit (full config). Retained so a sticky
        // selection can KEEP it when it is still valid under the live
        // directory + settings, instead of re-randomizing on every wake
        // (which would churn the tunnel between equally-valid circuits).
        let mut last_circuit: Option<MultiHopConfig> = None;
        // Last verified directory, retained across iterations so a settings
        // change (toggle / exit-country) re-selects a circuit from cache even
        // when the live fetch fails (e.g. a DNS blip during a reconnect).
        let mut cached_dir: Option<VerifiedMultiHopDirectory> = None;
        // Last path-quality advisory, refreshed alongside the directory.
        // Unsigned and advisory-only: it biases circuit order, never
        // admission, and `None` is the neutral weight-ordered baseline.
        let mut cached_advisory: Option<PathQualityAdvisory> = None;
        // Anti-rollback high-water mark: a directory whose generation is
        // below the highest already trusted is rejected (a compromised
        // server replaying an older, validly-signed set). In-memory only
        // (resets on daemon restart, like the boot seed); the sliding
        // server-stamped expiry covers anti-freeze. Kept with the server and
        // root generations it was taken under, so the rotation of either
        // anchor releases it ([`Floor::under`]).
        let directory_followers = crate::warren_product_config::directory_followers();
        let mut high_water = Floor::new(anchors_of(directory_followers), 0);

        // Cold-start seed, produced by [`boot_seed`] BEFORE the daemon could
        // dial: the boot connect is dispatched with no barrier on this task,
        // so a directory read here loses the race often enough to park the
        // host in a blocking error state (incident 2026-08-08). Adopting the
        // seed's circuit as `last_circuit` is what keeps the first pass from
        // requesting a reconnect it has no reason to request: the generator
        // already carries that exact circuit.
        let dir_cache_path = cfg.settings_dir.join(DIRECTORY_CACHE_FILE);
        let seeded_from_cache = cfg.boot_seed.is_some();
        if let Some(seed) = cfg.boot_seed.take() {
            if seed.stale {
                log::info!(
                    "Warren multi-hop: seeded EXPIRED directory from disk cache \
                     (generation {}); stale boot seed, live refresh due now",
                    seed.directory.generation
                );
            } else {
                log::info!(
                    "Warren multi-hop: seeded directory from disk cache \
                     (generation {})",
                    seed.directory.generation
                );
            }
            high_water = Floor::new(anchors_of(directory_followers), seed.directory.generation);
            cfg.parameters_generator
                .set_warren_node_identities(seed.identities)
                .await;
            cached_dir = Some(seed.directory);
            last_circuit = seed.circuit;
        }

        // Connectivity online-edge receiver (wake hook). Taken out of `cfg`
        // so the select branch can hold a mutable borrow without fighting
        // the rest of the config. `online_watch_active` latches off if the
        // sender is dropped (daemon shutdown) so we never busy-loop on a
        // closed channel.
        let mut online_edge_rx = cfg.online_edge_rx.take();
        let mut online_watch_active = online_edge_rx.is_some();
        // Drain-reactor request channel (same take/latch pattern as the
        // online-edge hook). Reactors waiting on the CURRENT pass; answered
        // with the pass outcome by `settle_drain_replies` after apply.
        let mut drain_migration_rx = cfg.drain_migration_rx.take();
        let mut drain_watch_active = drain_migration_rx.is_some();
        let mut roster_changed_rx = cfg.roster_changed_rx.take();
        let mut roster_watch_active = roster_changed_rx.is_some();
        let mut roster_answered_rx = cfg.roster_answered_rx.take();
        let mut answers_watch_active = roster_answered_rx.is_some();
        let mut pending_drain_replies: Vec<PassWaiter> = Vec::new();
        // Refused entry relays queued for the next pass, which checks each
        // against the circuit in use before recording it.
        let mut pending_refused_entries: Vec<[u8; 16]> = Vec::new();
        let mut refused_entries = RefusedEntries::default();
        // The way back to a pin the circuit left (see `warren_pin_return`):
        // while off it, the roster is re-read on its own timer, since
        // nothing else fetches it while the tunnel is up.
        let mut pin_return = crate::warren_pin_return::PinReturn::default();
        let mut roster_poll_at: Option<tokio::time::Instant> = None;
        let mut roster_poll_due = false;
        // A re-read to start beside the next pass, which does not wait on it:
        // its swap wakes the pass after.
        let mut roster_read_beside = false;
        // A connect: the list is read beside its dial when the one held is
        // older than [`CONNECT_READ_OLDER_THAN`].
        let mut read_at_connect = false;
        // The hold's own watch saw the fallback miss twice: the one judgement
        // of a dead fallback, which one pass landing mid-redial is not.
        let mut fallback_lost = false;
        // The user just asked for a tunnel: the connect dials the circuit
        // held, and its session may be up before this pass decides; the
        // first pass decides as a fresh connect would, on no fallback.
        let mut just_connected = false;
        // Whether the roster this pass selects on was just read: a re-read
        // that succeeded, or a swap the exit-list updater announced.
        let mut roster_fresh = false;
        let mut secured_rx = cfg.secured_rx.take();
        let mut secured_watch_active = secured_rx.is_some();
        // What the status last said about the pin, so it is told on change.
        let mut reported_off_pin = false;
        // The settings last logged as selection inputs.
        let mut logged_inputs: Option<mullvad_types::settings::WarrenMultiHopSettings> = None;
        // A gap-free return whose swap never landed: the circuit the session
        // stays on, sent back by the watcher spawned with the migration.
        let (return_failed_tx, mut return_failed_rx) =
            tokio::sync::mpsc::unbounded_channel::<(MultiHopConfig, MultiHopConfig)>();

        let mut ticker = tokio::time::interval(REFRESH_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Whether this pass should hit the network to refresh the directory.
        // A SETTINGS change (toggle / exit-country) re-selects from the
        // cached directory INSTANTLY (refresh_due=false) so an exit switch is
        // immediate; only the periodic timer and the first boot pass do the
        // slow fetch (FETCH_TIMEOUT). Without this, a transient fetch failure
        // stalls an exit switch for up to 15 s with no visible state change.
        //
        // A cold-start seed gets the same instant treatment, and it is what
        // makes the seed worth anything: the first pass otherwise blocks on
        // the boot fetch, so the trusted on-disk directory published no
        // circuit for as long as that fetch took. The tunnel start needs a
        // circuit, so a connect in that window died on "no circuit supplied"
        // and the state machine parked in its blocking error state, host-wide
        // dark (measured 2026-08-03 on a daemon restart: 30 s, twice out of
        // three runs). The interval's first tick is already due, so the very
        // next pass does the network refresh: the fetch is deferred by one
        // instant pass, never skipped.
        let mut refresh_due = !seeded_from_cache;
        // Armed only after a due fetch failed at the transport level
        // (network unreachable): the next loop pass waits this short backoff
        // instead of the full [`REFRESH_INTERVAL`], then retries. Cleared on
        // any successful fetch or non-transport outcome.
        let mut retry_backoff = TransportRetryBackoff::new(RETRY_BACKOFF_MIN, RETRY_BACKOFF_MAX);
        // Last validator returned by the directory endpoint: an unchanged
        // directory then costs a header round trip (304), not a body
        // re-download + full PKI re-verification every half hour.
        let mut dir_etag: Option<String> = None;

        loop {
            let settings = cfg.settings_rx.borrow().clone();
            // Diagnostic: the effective (bridged) country hints the selector
            // sees. An empty exit_country makes every node a candidate, which
            // (with a non-deterministic picker) churns the circuit on every
            // poll → reconnect loop. Logged so a churn report can be triaged
            // from the daemon log alone.
            if logged_inputs.as_ref() != Some(&settings) {
                log::info!(
                    "Warren multi-hop selection inputs: enabled={} entry={:?} exit={:?}",
                    settings.enabled,
                    settings.entry_country,
                    settings.exit_country
                );
                logged_inputs = Some(settings.clone());
            }

            // `skip_apply` keeps the currently-active circuit untouched
            // when we cannot trust a fresh answer (rollback, verification
            // failure): such cases must NEVER clear a good circuit nor
            // fall back to an unsigned local file.
            let mut skip_apply = false;
            if roster_poll_due {
                roster_poll_due = false;
                roster_fresh = cfg.parameters_generator.refresh_warren_roster().await;
                if !roster_fresh {
                    log::info!(
                        "Warren multi-hop: the signed roster re-read did not complete; \
                         deciding on the roster already held"
                    );
                }
                // This pass reads the roster just swapped in: the swap's own
                // wake would only repeat it.
                if let Some(rx) = roster_changed_rx.as_mut() {
                    rx.borrow_and_update();
                }
                if let Some(rx) = roster_answered_rx.as_mut() {
                    rx.borrow_and_update();
                }
            }
            let read_beside = std::mem::take(&mut roster_read_beside)
                || (std::mem::take(&mut read_at_connect)
                    && cfg
                        .parameters_generator
                        .warren_list_read_age_secs()
                        .await
                        .is_none_or(|age| age >= CONNECT_READ_OLDER_THAN.as_secs()));
            if read_beside {
                let generator = cfg.parameters_generator.clone();
                tokio::spawn(async move {
                    generator.refresh_warren_roster().await;
                });
            }
            let pin = crate::warren_pin_return::PinKey::of(&settings);
            let pass_now = tokio::time::Instant::now();
            let fresh = std::mem::take(&mut roster_fresh);
            // A Connected tunnel whose supervisor redials a dead fallback
            // carries nothing: only a published session counts.
            let first_after_connect = std::mem::take(&mut just_connected);
            let carrying = !first_after_connect
                && cfg
                    .parameters_generator
                    .warren_circuit_in_use()
                    .await
                    .is_some();
            // Whether the user wants a tunnel (connected, or connecting).
            // Without one, the way back to the pin is suspended: nothing of it
            // runs, logs or asks for a reconnect until a connect decides.
            let secured_now = secured_rx.as_ref().is_none_or(|rx| *rx.borrow());
            // A tunnel is wanted and carries nothing: the pin policy dials,
            // whatever a hold would wait for. Carrying nothing is what the
            // hold's two misses say, or a connect that has not decided yet;
            // one look at a fallback mid-redial is not.
            let dead_while_wanted =
                secured_now && (std::mem::take(&mut fallback_lost) || first_after_connect);
            let custom_exit = cfg.parameters_generator.warren_custom_exit_active().await;
            // Set by the selection: this pass leaves the pin, returns to it,
            // or holds the return back.
            let mut pass_leaves_pin = false;
            let mut pass_returns_to_pin = false;
            let mut return_held = false;
            // Dial refusals queued since the last pass, recorded before the
            // selection below so this very pass already moves off a refusing
            // entry.
            for relay_id in pending_refused_entries.drain(..) {
                if !refused_entries.record(last_circuit.as_ref(), relay_id, now_unix()) {
                    log::info!(
                        "Warren multi-hop: a dial refusal that does not name the entry of the \
                         two-hop circuit in use; staying on the supervisor's backoff"
                    );
                }
            }
            // The drained exits and refused entries used for this selection,
            // hoisted so the apply step below can tell why the circuit changed
            // (see `circuit_change`).
            let mut excluded: Vec<[u8; 16]> = Vec::new();
            let refused = refused_entries.active(now_unix());
            let desired: Option<MultiHopConfig> = if unconfigured {
                None
            } else {
                // Refresh the cached directory only when due (periodic timer
                // or first boot pass) - NOT on a settings change, which
                // re-selects from the cache instantly below so an exit switch
                // is immediate (never blocks on the 15 s fetch timeout). On
                // ANY fetch/verify failure keep the last verified directory
                // and select from it.
                if refresh_due {
                    match fetch_verify_with_body(
                        &http,
                        &cfg.api_url,
                        &cfg.server_pins,
                        &root_pins,
                        directory_followers,
                        now_unix(),
                        &high_water,
                        dir_etag.clone(),
                    )
                    .await
                    {
                        // Unchanged on the server: the cached directory is
                        // current, nothing to persist or re-verify.
                        Ok(DirectoryFetch::NotModified) => retry_backoff.clear(),
                        Ok(DirectoryFetch::Updated {
                            dir,
                            body,
                            etag,
                            identities,
                            anchors,
                        }) => {
                            // Advance the validator even on a rollback
                            // reject, so the rejected body is not
                            // re-downloaded every cycle.
                            dir_etag = etag;
                            // A `/v3` copy is held to the mark under the
                            // anchors it verified under; a legacy copy, signed
                            // under pins no chain rotates, to the whole mark.
                            let held = high_water.bound(anchors.as_deref());
                            if dir.generation < held {
                                log::warn!(
                                    "Warren multi-hop directory rejected by anti-rollback gate \
                                     (generation {} < {held}); keeping cached directory",
                                    dir.generation,
                                );
                            } else {
                                high_water = Floor::new(
                                    anchors.unwrap_or_else(|| anchors_of(directory_followers)),
                                    dir.generation,
                                );
                                if dir.dropped > 0 {
                                    log::warn!(
                                        "Warren multi-hop directory: {} node(s) dropped - \
                                         descriptor not vouched by the operational key \
                                         (possible server injection)",
                                        dir.dropped
                                    );
                                }
                                // Persist the signed body for the next
                                // cold-start seed (best-effort; a write
                                // failure only costs the boot optimization).
                                if let Err(e) = write_cache_atomic(&dir_cache_path, &body) {
                                    log::debug!(
                                        "Warren multi-hop: could not write directory cache: {e}"
                                    );
                                }
                                // The next tunnel dials every node of this
                                // directory under the identities it names.
                                cfg.parameters_generator
                                    .set_warren_node_identities(identities)
                                    .await;
                                cached_dir = Some(dir);
                            }
                            // Fresh directory in hand: drop any fast-retry.
                            retry_backoff.clear();
                        }
                        // Network unreachable (the post-wake case): keep the
                        // cached directory but schedule a SHORT retry so we
                        // converge as soon as connectivity returns instead of
                        // sitting stale until the next 30 min tick.
                        Err(e @ (Error::Http(_) | Error::V3Unanswered)) => {
                            let next = retry_backoff.on_transport_failure();
                            log::warn!(
                                "Warren multi-hop directory fetch failed ({e}); \
                                 selecting from cached directory, retrying in {}s",
                                next.as_secs()
                            );
                        }
                        // Server reachable but no/!published directory: not a
                        // connectivity problem, fast-retry would not help.
                        // Keep the cached directory and wait for the timer.
                        Err(
                            e @ (Error::Status(_)
                            | Error::NotPublished
                            | Error::Oversized
                            | Error::V3Refused(Some(_))),
                        ) => {
                            retry_backoff.clear();
                            log::warn!(
                                "Warren multi-hop directory fetch failed ({e}); \
                                 selecting from cached directory"
                            );
                        }
                        // Verification / freshness failures are SECURITY
                        // failures: never trust the forged answer; keep cache.
                        // So is a `/v3` route withdrawn after it served a
                        // verified directory.
                        Err(
                            e @ (Error::Verify(_)
                            | Error::VerifyBody(_)
                            | Error::Expired
                            | Error::NoPinnedServerKey
                            | Error::V3Refused(None)),
                        ) => {
                            retry_backoff.clear();
                            log::warn!(
                                "Warren multi-hop directory failed verification ({e}); \
                                 keeping cached directory"
                            );
                        }
                    }
                    // Refreshed alongside the directory; a failure CLEARS it
                    // (samples go stale well within one refresh interval and
                    // a missing advisory is the neutral baseline).
                    cached_advisory = fetch_path_quality(&http, &cfg.api_url).await;
                }

                // Select the circuit from the cached directory using the live
                // settings. Toggle ON → 2-hop (entry != exit, country/AS
                // diverse). Toggle OFF → 1-hop (one node is both relay and
                // exit, unified on :443). The fleet is multi-hop only, so OFF must NOT
                // clear the circuit: the exits speak only the multi-hop wire,
                // the handshake fails, tunnel params cannot be generated, and
                // the daemon blocks all traffic.
                match cached_dir.as_ref() {
                    Some(dir) => {
                        // ADR 36: exits that signalled a maintenance drain (via
                        // the in-band advisory, recorded by the drain reactor)
                        // are excluded from this selection so a drain-triggered
                        // reconnect migrates to a different exit. Entries expire
                        // on a TTL, so a recovered exit is offered again. The
                        // signed roster's withdrawn exits join them: a client
                        // with no tunnel up never hears the in-band advisory.
                        // The signed exit list is judged over the exits this
                        // directory names: one it names and the list dropped
                        // is judged too.
                        cfg.parameters_generator
                            .set_warren_directory_exits(directory_exits(dir))
                            .await;
                        excluded = cfg
                            .parameters_generator
                            .warren_drained_exits_snapshot()
                            .await;
                        for exit_id in cfg
                            .parameters_generator
                            .warren_roster_unavailable_exits()
                            .await
                        {
                            if !excluded.contains(&exit_id) {
                                excluded.push(exit_id);
                            }
                        }
                        // An exit offering no seal at the session's floor
                        // would be refused by the supervisor, so it is left
                        // out like a withdrawn one.
                        let floor = cfg.parameters_generator.warren_seal_floor().await;
                        for exit_id in
                            talpid_warren_tunnel::app_routes::exits_below_floor(dir, floor)
                        {
                            if !excluded.contains(&exit_id) {
                                excluded.push(exit_id);
                            }
                        }
                        // A return to the pin from a fallback that carries
                        // traffic asks whether the pin serves, a stronger
                        // question than whether it may be dialled: an exit
                        // the judge knows nothing of may be dead, and a
                        // working session is not left for it.
                        let mut pin_excluded = excluded.clone();
                        if pin_return.is_off_pin() && carrying && !dead_while_wanted {
                            for exit_id in cfg
                                .parameters_generator
                                .warren_roster_unserved_exits()
                                .await
                            {
                                if !pin_excluded.contains(&exit_id) {
                                    pin_excluded.push(exit_id);
                                }
                            }
                        }
                        // The client-measured entry-RTT half of the shared
                        // path-aware score: snapshotted fresh each pass (the
                        // live tunnel feeds it between wakes); empty until a
                        // tunnel measured something, which keeps this pick
                        // bit-identical to the no-store selection.
                        let entry_rtt = cfg.parameters_generator.warren_entry_rtt_snapshot().await;
                        // Measured each pass: a network change moves it, and
                        // the online edge wakes this loop.
                        let unroutable = unroutable_entries_of(dir);
                        let c = select_circuit_for_pass(
                            dir,
                            &settings,
                            last_circuit.as_ref(),
                            &pin_excluded,
                            &excluded,
                            &refused,
                            &unroutable,
                            detect_client_locality(),
                            cached_advisory.as_ref(),
                            &entry_rtt,
                            now_unix(),
                        );
                        let c = match c {
                            // Off the pin with no tunnel wanted: the circuit
                            // stays where the disconnect left it, and the
                            // connect decides on a read of its own.
                            Some((_, PinFallback::WithinPin))
                                if !secured_now && pin_return.is_off_pin() =>
                            {
                                return_held = true;
                                skip_apply = true;
                                None
                            }
                            Some((circuit, PinFallback::WithinPin)) => {
                                let fallback_kept = last_circuit.as_ref().is_some_and(|current| {
                                    fallback_worth_holding(
                                        dir, &settings, current, &excluded, &refused, carrying,
                                    )
                                });
                                match pin_return.decide(&pin, true, fresh, pass_now) {
                                    crate::warren_pin_return::Pace::Free => Some(circuit),
                                    crate::warren_pin_return::Pace::Hold(left) if fallback_kept => {
                                        log::info!(
                                            "Warren multi-hop: the pinned location can be served \
                                             again; returning to it in {}s if the signed roster \
                                             still says so",
                                            left.as_secs()
                                        );
                                        return_held = true;
                                        skip_apply = true;
                                        None
                                    }
                                    // Without a fallback worth holding the
                                    // return need not wait, but only a roster
                                    // just read says the pin can serve: a
                                    // disconnect or a settings edit wakes a
                                    // pass on the one held. A tunnel that is
                                    // wanted and carries nothing is the
                                    // exception: it dials the pin the roster
                                    // held names, and a re-read runs beside.
                                    crate::warren_pin_return::Pace::Hold(_)
                                        if !fresh && !dead_while_wanted =>
                                    {
                                        return_held = true;
                                        skip_apply = true;
                                        None
                                    }
                                    _ => {
                                        pass_returns_to_pin = true;
                                        Some(circuit)
                                    }
                                }
                            }
                            Some((circuit, PinFallback::OutsidePin)) => {
                                log::warn!(
                                    "Warren multi-hop: no usable exit in the pinned location \
                                     (entry={:?} exit={:?}); running the circuit through \
                                     {:?} until one returns rather than failing closed",
                                    settings.entry_country,
                                    settings.exit_country,
                                    circuit.exit_country,
                                );
                                pass_leaves_pin = true;
                                Some(circuit)
                            }
                            None => {
                                // A kept circuit outside a newly chosen pin
                                // that is withdrawn too is off that pin.
                                if last_circuit.as_ref().is_some_and(|current| {
                                    !circuit_honours_pin(dir, &settings, current)
                                }) {
                                    pin_return.left_pin(pin.clone(), pass_now);
                                }
                                pin_return.decide(&pin, false, fresh, pass_now);
                                None
                            }
                        };
                        if c.is_none()
                            && !return_held
                            && pin_return.is_off_pin()
                            && last_circuit.is_some()
                        {
                            if secured_now {
                                log::info!(
                                    "Warren multi-hop: the pinned location is still withdrawn by \
                                     the signed roster; staying on the circuit outside it"
                                );
                            }
                            skip_apply = true;
                        } else if c.is_none() && !return_held {
                            log::warn!(
                                "Warren multi-hop ({}) but no valid circuit in directory \
                                 (entry={:?} exit={:?}, {} nodes)",
                                if settings.enabled { "2-hop" } else { "1-hop" },
                                settings.entry_country,
                                settings.exit_country,
                                dir.nodes.len()
                            );
                            // A directory that momentarily yields no circuit
                            // (post-wake stale cache, exit just rebooted out of
                            // the set, transient country filter) must NOT clear
                            // a working circuit: pushing `None` clears the
                            // circuit, whose reselection then fails
                            // (`no relay matches`) and blocks ALL traffic. Keep
                            // the last good circuit and let the fast-retry above
                            // refresh the directory; a real circuit change still
                            // applies normally.
                            if last_circuit.is_some() {
                                skip_apply = true;
                            }
                        }
                        c
                    }
                    // No verified directory ever obtained (cold start + fetch
                    // failure). Last-resort dev fallback: an unsigned local
                    // file override (absent in production).
                    None => {
                        match crate::warren_multi_hop::load_from_settings_dir(&cfg.settings_dir) {
                            Ok(Some(c)) => Some(c),
                            Ok(None) => {
                                skip_apply = true;
                                None
                            }
                            Err(file_err) => {
                                log::warn!(
                                    "Warren multi-hop file override unavailable: {file_err}; \
                                     keeping current"
                                );
                                skip_apply = true;
                                None
                            }
                        }
                    }
                }
            };

            // What THIS pass did, the answer sent to every caller waiting on
            // it. It stays `Stay` unless the circuit changes: a drain with no
            // other circuit to go to keeps the session on the draining exit.
            let mut pass_outcome = WarrenDrainPass::Stay;
            // Apply only when allowed and when the active circuit actually
            // changed, so a periodic refresh or an unrelated settings
            // change does not churn the tunnel.
            if !skip_apply {
                let desired_id = desired.as_ref().map(circuit_identity);
                let last_id = last_circuit.as_ref().map(circuit_identity);
                if desired_id != last_id {
                    // Always store the new circuit so the NEXT cold (re)connect
                    // uses it, regardless of how we apply the switch now.
                    cfg.parameters_generator
                        .set_warren_multi_hop(desired.clone())
                        .await;
                    let prev_circuit = last_circuit.clone();
                    last_circuit = desired.clone();

                    // ADR 36 (Option A) GAP-FREE migration: when the circuit
                    // changed because a node of the previous one is leaving
                    // (a drain, or a refusing entry), swap the LIVE supervisor
                    // onto the new circuit (make-before-break) instead of a
                    // reconnect, so the tunnel never drops. Any other change
                    // (directory refresh, settings edit, no live supervisor)
                    // keeps the break-before-make reconnect.
                    let change = match circuit_change(
                        cached_dir.as_ref(),
                        prev_circuit.as_ref(),
                        desired.as_ref(),
                        &excluded,
                        &refused,
                    ) {
                        CircuitChange::Other if pass_returns_to_pin => CircuitChange::ReturnToPin,
                        change => change,
                    };
                    if secured_now
                        && matches!(change, CircuitChange::Drained | CircuitChange::RefusedEntry)
                        && let Some(notify) = cfg.on_maintenance_migration.as_ref()
                    {
                        notify();
                    }
                    let migrated = match (change, desired.as_ref()) {
                        (
                            CircuitChange::Drained
                            | CircuitChange::RefusedEntry
                            | CircuitChange::ReturnToPin,
                            Some(new_cfg),
                        ) if !custom_exit && secured_now => {
                            // Arm the candidate ladder BEFORE
                            // dispatching the migration, so a pre-swap
                            // rejection of this primary candidate can
                            // retry the other same-country exits (no-op
                            // today: one country = one exit). Inert while
                            // the pre-swap guard is off (nothing rejects).
                            // A refused entry arms none: every rung is
                            // another exit.
                            let alternates = match (change, cached_dir.as_ref()) {
                                (CircuitChange::Drained, Some(dir)) => {
                                    same_country_migration_alternates(
                                        dir,
                                        new_cfg,
                                        &settings.entry_country,
                                        &excluded,
                                        &refused,
                                    )
                                }
                                _ => Vec::new(),
                            };
                            cfg.parameters_generator
                                .set_warren_migration_candidates(alternates)
                                .await;
                            cfg.parameters_generator
                                .try_warren_migrate(talpid_warren_tunnel::migration_target(new_cfg))
                                .await
                        }
                        _ => {
                            // Any non-drain circuit change invalidates a
                            // previously-armed ladder.
                            cfg.parameters_generator
                                .set_warren_migration_candidates(Vec::new())
                                .await;
                            false
                        }
                    };
                    if migrated
                        && change == CircuitChange::ReturnToPin
                        && let (Some(fallback), Some(back)) =
                            (prev_circuit.clone(), desired.clone())
                    {
                        let generator = cfg.parameters_generator.clone();
                        let failed = return_failed_tx.clone();
                        let pin_circuit = session_circuit_of(&back);
                        tokio::spawn(async move {
                            if !return_landed(&generator, pin_circuit, RETURN_LAND_WAIT).await {
                                let _ = failed.send((back, fallback));
                            }
                        });
                    }
                    if migrated {
                        pass_outcome = WarrenDrainPass::Migrating;
                        // Dispatched, not done: the engine logs the swap and
                        // the old session's close, and the tunnel logs a
                        // rebuild when the exit hands the session another
                        // address. Whether packets were lost is measured from
                        // outside, never read off this line.
                        log::info!(
                            "Warren multi-hop: make-before-break migration {} dispatched",
                            match change {
                                CircuitChange::RefusedEntry => "off the refusing entry, same exit",
                                CircuitChange::ReturnToPin => "back to the pinned location",
                                _ => "off the drained node",
                            }
                        );
                        // The tunnel survived the swap, so
                        // the NAT-PMP refresh loops were NOT restarted and
                        // would only re-create the mappings on the new exit
                        // at the next lifetime/2 renewal. Re-map now.
                        cfg.parameters_generator.remap_warren_nat_pmp_now().await;
                    } else if !secured_now {
                        // No tunnel is wanted: nothing to move, and a
                        // reconnect asked for here could start one (from an
                        // error state the daemon connects whatever the target
                        // state). The next connect dials the circuit stored.
                        log::debug!(
                            "Warren multi-hop circuit changed while no tunnel is wanted; the next \
                             connect uses it"
                        );
                    } else if custom_exit {
                        // The custom exit carries the tunnel: the circuit is
                        // kept for when it is switched off, and the tunnel on
                        // the exit the user set is left alone. Its tunnel
                        // registers a migrate handle like any multi-hop one,
                        // so a migration would move it off that exit.
                        log::info!(
                            "Warren multi-hop circuit changed while a custom exit carries the \
                             tunnel; applying it once the custom exit is off"
                        );
                    } else {
                        match &desired {
                            Some(_) => {
                                log::info!("Warren multi-hop circuit changed; reconnecting")
                            }
                            None => log::info!(
                                "Warren multi-hop circuit cleared; reconnecting single-hop"
                            ),
                        }
                        pass_outcome = WarrenDrainPass::Rebuild;
                        dispatch_reconnect_fallback(
                            rebuilder_waiting(&pending_drain_replies),
                            &*cfg.request_reconnect,
                        );
                    }
                }
            }
            if !skip_apply {
                if pass_leaves_pin {
                    pin_return.left_pin(pin.clone(), pass_now);
                } else if pass_returns_to_pin {
                    pin_return.returned(pass_now);
                    log::info!("Warren multi-hop: back on the pinned location");
                }
            }
            let off_pin_shown = pin_return.is_off_pin()
                && !cfg.parameters_generator.warren_custom_exit_active().await;
            if off_pin_shown != reported_off_pin {
                reported_off_pin = off_pin_shown;
                if let Some(report) = cfg.on_pin_fallback.as_ref() {
                    report(off_pin_shown);
                }
            }
            let secured = secured_rx.as_ref().is_none_or(|rx| *rx.borrow());
            roster_poll_at = if secured {
                pin_return.poll_deadline(roster_poll_at, pass_now, rand::random::<f64>())
            } else {
                None
            };
            // Per-app exits resolve against the same directory and the same
            // multi-hop shape as the main circuit.
            if let Some(dir) = cached_dir.as_ref() {
                cfg.parameters_generator
                    .set_warren_route_directory(std::sync::Arc::new(dir.clone()), settings.clone())
                    .await;
            }
            // Answer the callers waiting on this pass: a drain reactor
            // rebuilds on `Rebuild` (another circuit, no live handle) and keeps
            // the session on `Stay` (no directory, no other exit, circuit
            // unchanged).
            settle_drain_replies(&mut pending_drain_replies, pass_outcome);

            // Optional short backoff after a transport fetch failure: re-probe
            // the network soon instead of waiting the full periodic interval.
            let retry_tick = async {
                match retry_backoff.delay() {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending::<()>().await,
                }
            }
            .fuse();
            // Optional connectivity online-edge wake. Returns `true` on a real
            // bump, `false` if the sender was dropped (then we stop watching).
            // `watch_active` is copied by value so the future does not borrow
            // `online_watch_active`, which the arm body below reassigns.
            let watch_active = online_watch_active;
            let online_changed = async {
                if watch_active && let Some(rx) = online_edge_rx.as_mut() {
                    return rx.changed().await.is_ok();
                }
                std::future::pending::<bool>().await
            }
            .fuse();
            // ADR 36: on-demand drain pass request from a tunnel's drain
            // reactor. `None` from `recv` = sender dropped; latch off like
            // the online-edge hook. Same by-value copy dance as above so the
            // arm body can reassign the latch.
            let drain_active = drain_watch_active;
            let drain_requested = async {
                if drain_active && let Some(rx) = drain_migration_rx.as_mut() {
                    return rx.recv().await;
                }
                std::future::pending::<Option<DrainMigrationRequest>>().await
            }
            .fuse();
            let roster_active = roster_watch_active;
            let roster_changed = async {
                if roster_active && let Some(rx) = roster_changed_rx.as_mut() {
                    return rx.changed().await.is_ok();
                }
                std::future::pending::<bool>().await
            }
            .fuse();
            // A read the server answered with the list already held swaps
            // nothing, yet says the roster held is current: a 304 landing
            // after the wait a pass allows it must still let the pass decide.
            let answers_active = answers_watch_active;
            let roster_answered = async {
                if answers_active && let Some(rx) = roster_answered_rx.as_mut() {
                    return rx.changed().await.is_ok();
                }
                std::future::pending::<bool>().await
            }
            .fuse();
            // Off the pin: the next roster re-read, or the end of the hold.
            let secured_active = secured_watch_active;
            let secured_changed = async {
                if secured_active && let Some(rx) = secured_rx.as_mut() {
                    return rx.changed().await.ok().map(|()| *rx.borrow());
                }
                std::future::pending::<Option<bool>>().await
            }
            .fuse();
            // A hold keeps the fallback only while it carries traffic, and a
            // dead fallback wakes no pass by itself.
            let hold_watched = return_held && carrying && secured_now;
            let held_on = cfg.parameters_generator.clone();
            let hold_lost = async move {
                if hold_watched {
                    fallback_session_lost(held_on).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }
            .fuse();
            let poll_at = roster_poll_at;
            let roster_poll = async {
                match poll_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            }
            .fuse();
            // These async blocks are `!Unpin`; `select!` needs `Unpin`.
            futures::pin_mut!(
                retry_tick,
                online_changed,
                drain_requested,
                roster_changed,
                roster_answered,
                roster_poll,
                secured_changed,
                hold_lost
            );

            // Wake on the refresh timer, a fast retry, a connectivity online
            // edge, or a settings change.
            futures::select! {
                _ = ticker.tick().fuse() => {
                    // Periodic refresh: do the network fetch next pass.
                    refresh_due = true;
                }
                _ = retry_tick => {
                    // Fast retry after a failed fetch (post-wake convergence).
                    refresh_due = true;
                }
                woke = online_changed => {
                    if woke {
                        log::info!(
                            "Warren multi-hop: connectivity restored; \
                             refreshing directory now"
                        );
                        refresh_due = true;
                    } else {
                        // Online-edge sender dropped: keep the periodic timer
                        // running, stop watching the closed channel.
                        online_watch_active = false;
                        refresh_due = false;
                    }
                }
                swapped = roster_changed => {
                    if swapped {
                        roster_fresh = true;
                    } else {
                        roster_watch_active = false;
                    }
                    // The roster's withdrawn exits feed the selection: re-select
                    // from the cached directory at once, no fetch.
                    refresh_due = false;
                }
                answered = roster_answered => {
                    if answered {
                        roster_fresh = true;
                    } else {
                        answers_watch_active = false;
                    }
                    refresh_due = false;
                }
                wanted = secured_changed => {
                    // A connect off a withdrawn pin decides on one fresh read
                    // of the roster; a disconnect stops the re-reads.
                    let now_secured = wanted == Some(true);
                    if wanted.is_none() {
                        secured_watch_active = false;
                    }
                    // A disconnect ends a hold in progress: the connect after
                    // it decides as a fresh one does.
                    if wanted == Some(false) && pin_return.is_off_pin() {
                        let settings = cfg.settings_rx.borrow().clone();
                        pin_return.left_pin(
                            crate::warren_pin_return::PinKey::of(&settings),
                            tokio::time::Instant::now(),
                        );
                    }
                    roster_poll_due = now_secured && pin_return.is_off_pin();
                    // On the pin, the connect dials the circuit held at once,
                    // and a list read beside it moves the circuit off an exit
                    // that died since: while disconnected the list is read
                    // hourly, and the outage reads only start once the dial
                    // has failed.
                    read_at_connect = now_secured && !roster_poll_due;
                    just_connected = now_secured;
                    roster_poll_at = None;
                    refresh_due = false;
                }
                landed = return_failed_rx.recv().fuse() => {
                    if let Some((back, fallback)) = landed
                        && last_circuit.as_ref().map(circuit_identity)
                            == Some(circuit_identity(&back))
                    {
                        // The session never left the fallback: say so, and
                        // hold the next return like a flap.
                        log::warn!(
                            "Warren multi-hop: the return to the pinned location did not land; \
                             staying on the circuit outside it"
                        );
                        cfg.parameters_generator
                            .set_warren_multi_hop(Some(fallback.clone()))
                            .await;
                        // The migration retargeted the supervisor at the pin:
                        // left there, its next cold redial, or an overlap that
                        // commits late, lands where the daemon says it is not.
                        cfg.parameters_generator
                            .try_warren_migrate(talpid_warren_tunnel::migration_target(&fallback))
                            .await;
                        last_circuit = Some(fallback);
                        let settings = cfg.settings_rx.borrow().clone();
                        pin_return.left_pin(
                            crate::warren_pin_return::PinKey::of(&settings),
                            tokio::time::Instant::now(),
                        );
                    }
                    refresh_due = false;
                }
                () = hold_lost => {
                    // The hold is over: the pass dials the pin on the roster
                    // held, and the re-read runs beside it. A fallback that
                    // carries nothing has the tunnel's routes, so the read may
                    // not land until the tunnel moves.
                    log::info!(
                        "Warren multi-hop: the circuit outside the pinned location stopped \
                         carrying traffic during the hold; returning to the pinned location \
                         and re-reading the signed roster"
                    );
                    roster_read_beside = true;
                    fallback_lost = true;
                    refresh_due = false;
                }
                _ = roster_poll => {
                    // Re-read the roster at the top of the next pass, which
                    // then selects on it.
                    roster_poll_at = None;
                    roster_poll_due = true;
                    refresh_due = false;
                }
                changed = cfg.settings_rx.changed().fuse() => {
                    if changed.is_err() {
                        // Sender dropped (daemon shutting down).
                        break;
                    }
                    // Settings change (toggle / exit-country): re-select from
                    // the cached directory instantly - do NOT block on a fetch.
                    refresh_due = false;
                }
                request = drain_requested => {
                    match request {
                        Some(request) => {
                            // Drain pass: re-select from the cached directory
                            // instantly (the avoid-set already holds the
                            // draining exit; a fetch would burn the reactor's
                            // deadline budget) and answer after apply. A
                            // refused entry relay rides along, checked at the
                            // top of the pass.
                            let rebuilds = match request.cause {
                                DrainPassCause::ExitDrained => true,
                                DrainPassCause::EntryRefused(relay_id) => {
                                    pending_refused_entries.push(relay_id);
                                    false
                                }
                            };
                            pending_drain_replies.push(PassWaiter {
                                reply: request.reply,
                                rebuilds,
                            });
                            refresh_due = false;
                        }
                        None => {
                            // Sender dropped: stop watching the closed channel.
                            drain_watch_active = false;
                            refresh_due = false;
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use ed25519_dalek::{Signer, SigningKey};
    use warren_discovery_core::{
        EntryPathQuality, LegQuality, MULTIHOP_DIRECTORY_PATH_V3, NodeEntry,
    };
    use warrenguard_multihop::{
        ExitDescriptorSigned, ExitId, MLKEM768_ENCAPS_KEY_LEN, RelayDescriptorSigned,
        exit_descriptor_signing_payload, exit_descriptor_signing_payload_pq,
        relay_descriptor_signing_payload, sign_node_attestation,
    };

    use super::*;

    fn op_key() -> SigningKey {
        SigningKey::from_bytes(&[0x42; 32])
    }

    /// European client with no known country (continent rule only).
    fn eu_locality() -> ClientLocality {
        ClientLocality {
            continent: Some(Continent::Europe),
            country: None,
        }
    }

    fn mlkem_key() -> Vec<u8> {
        (0..MLKEM768_ENCAPS_KEY_LEN)
            .map(|i| (i % 251) as u8)
            .collect()
    }

    /// A node as the fleet publishes it: its exit signed with its ML-KEM key.
    fn node(op: &SigningKey, tag: u8, country: &str, asn: u32, weight: u64) -> NodeEntry {
        let mut n = classical_node(op, tag, country, asn, weight);
        let payload = exit_descriptor_signing_payload_pq(
            n.exit.exit_id,
            &n.exit.exit_x25519_multihop_pubkey,
            n.exit.dns_disabled,
            &mlkem_key(),
        );
        n.exit.signature = op.sign(&payload).to_bytes();
        n.exit.exit_mlkem768_pubkey = Some(mlkem_key());
        n
    }

    /// A node whose exit offers the classical seal alone.
    fn classical_node(op: &SigningKey, tag: u8, country: &str, asn: u32, weight: u64) -> NodeEntry {
        let endpoint: SocketAddr = format!("198.51.100.{tag}:443").parse().unwrap();
        let relay_id = [tag; 16];
        let relay_ed = [tag.wrapping_add(1); 32];
        let relay_sig = op
            .sign(&relay_descriptor_signing_payload(&relay_id, &relay_ed))
            .to_bytes();
        let exit_id = ExitId::from_bytes([tag; 16]);
        let exit_x = [tag.wrapping_add(2); 32];
        let exit_sig = op
            .sign(&exit_descriptor_signing_payload(exit_id, &exit_x))
            .to_bytes();
        NodeEntry {
            relay: RelayDescriptorSigned {
                relay_id,
                relay_ed25519_pubkey: relay_ed,
                endpoint,
                endpoint_v6: None,
                signature: relay_sig,
                cover_domain: None,
                tcp_fallback: false,
            },
            exit: ExitDescriptorSigned {
                exit_id,
                exit_ed25519_pubkey: relay_ed,
                exit_x25519_multihop_pubkey: exit_x,
                exit_mlkem768_pubkey: None,
                endpoint: Some(endpoint),
                signature: exit_sig,
                dns_disabled: false,
                cover_domain: None,
            },
            country: country.to_owned(),
            city: "City".to_owned(),
            asn,
            weight,
            attestation_hex: hex::encode(sign_node_attestation(
                op, &relay_id, &relay_ed, asn, country,
            )),
            edge_cert_sha256: None,
        }
    }

    fn dir(nodes: Vec<NodeEntry>) -> VerifiedMultiHopDirectory {
        VerifiedMultiHopDirectory {
            operational_pubkey: op_key().verifying_key(),
            nodes,
            generation: 1,
            signed_at: 0,
            expires_at: u64::MAX,
            dropped: 0,
            client_floor: None,
        }
    }

    fn pinned(
        enabled: bool,
        entry: &str,
        exit: &str,
    ) -> mullvad_types::settings::WarrenMultiHopSettings {
        mullvad_types::settings::WarrenMultiHopSettings {
            enabled,
            entry_country: entry.to_owned(),
            exit_country: exit.to_owned(),
            ..Default::default()
        }
    }

    fn pass(
        d: &VerifiedMultiHopDirectory,
        settings: &mullvad_types::settings::WarrenMultiHopSettings,
        current: Option<&MultiHopConfig>,
        unavailable: &[[u8; 16]],
    ) -> Option<(MultiHopConfig, PinFallback)> {
        select_circuit_for_pass(
            d,
            settings,
            current,
            unavailable,
            unavailable,
            &[],
            &[],
            eu_locality(),
            None,
            &RttCache::new(),
            0,
        )
    }

    #[test]
    fn a_pinned_country_whose_only_exit_the_roster_withdrew_moves_to_another_country() {
        // 2026-12-01: a rollout drained nl-ams-bded1, the only NL exit, while
        // the user pinned NL. Every connect failed selection and the kill
        // switch took the whole host offline until the drain ended.
        let op = op_key();
        let d = dir(vec![node(&op, 2, "de", 2, 100), node(&op, 3, "nl", 3, 100)]);

        let (cfg, fallback) = pass(&d, &pinned(false, "", "nl"), None, &[[3; 16]])
            .expect("a withdrawn pin must not leave the client without a circuit");

        assert_eq!(
            circuit_identity(&cfg).1,
            [2; 16],
            "the live exit must carry the tunnel"
        );
        assert_eq!(fallback, PinFallback::OutsidePin);
    }

    #[test]
    fn a_circuit_in_use_is_kept_when_the_directory_momentarily_lacks_its_country() {
        // Nothing authenticated says the exit in use is gone, so the pass
        // keeps it rather than moving the user to another country.
        let op = op_key();
        let nl = node(&op, 3, "nl", 3, 100);
        let current =
            select_one_hop_circuit(&dir(vec![nl]), "nl", true, true, &[]).expect("circuit");
        let d = dir(vec![node(&op, 2, "de", 2, 100)]);

        assert!(pass(&d, &pinned(false, "", "nl"), Some(&current), &[]).is_none());
    }

    #[test]
    fn the_pin_is_honoured_again_once_its_exit_returns() {
        let op = op_key();
        let d = dir(vec![node(&op, 2, "de", 2, 100), node(&op, 3, "nl", 3, 100)]);
        let outside = select_one_hop_circuit(&d, "de", true, true, &[]).expect("circuit");

        let (cfg, fallback) =
            pass(&d, &pinned(false, "", "nl"), Some(&outside), &[]).expect("circuit");

        assert_eq!(circuit_identity(&cfg).1, [3; 16], "the pinned exit is back");
        assert_eq!(fallback, PinFallback::WithinPin);
    }

    #[test]
    fn two_hop_keeps_the_pinned_entry_when_only_the_exit_country_is_withdrawn() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 4, "fi", 4, 100),
        ]);

        let (cfg, fallback) =
            pass(&d, &pinned(true, "de", "nl"), None, &[[3; 16]]).expect("circuit");

        assert_eq!(circuit_identity(&cfg), ([1; 16], [4; 16]));
        assert_eq!(fallback, PinFallback::OutsidePin);
    }

    #[test]
    fn two_hop_leaves_a_withdrawn_pinned_entry_and_keeps_the_exit_pin() {
        // The rollout withdrew the only node of the pinned ENTRY country while
        // the circuit in use runs through it: keeping that circuit redials a
        // node about to restart, and widening the exit too would cost the user
        // the exit country they chose for no reason.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 1, 100),
            node(&op, 2, "ee", 2, 100),
            node(&op, 3, "lv", 3, 100),
        ]);
        let current = assemble(&d, 0, 1, true, true).expect("is -> ee");

        let (cfg, fallback) =
            pass(&d, &pinned(true, "is", "ee"), Some(&current), &[[1; 16]]).expect("circuit");

        assert_eq!(circuit_identity(&cfg), ([3; 16], [2; 16]), "lv -> ee");
        assert_eq!(fallback, PinFallback::OutsidePin);
    }

    #[test]
    fn a_fallback_circuit_follows_a_multi_hop_toggle() {
        // Outside the pin, the 1-hop fallback in use is not what the user asks
        // for once multi-hop is on: the pass must not keep it.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 1, 100),
            node(&op, 2, "ee", 2, 100),
            node(&op, 3, "lv", 3, 100),
        ]);
        let one_hop_is = select_one_hop_circuit(&d, "is", true, true, &[]).expect("is");

        let (cfg, _) =
            pass(&d, &pinned(true, "", "lv"), Some(&one_hop_is), &[[3; 16]]).expect("circuit");

        assert!(
            !cfg.single_node,
            "the toggle must produce a two-hop circuit"
        );
    }

    #[test]
    fn a_fallback_circuit_stays_put_while_the_pin_is_still_withdrawn() {
        // The steady state outside the pin: later passes keep the fallback
        // instead of churning the tunnel.
        let op = op_key();
        let d = dir(vec![node(&op, 2, "de", 2, 100), node(&op, 3, "nl", 3, 100)]);
        let outside = select_one_hop_circuit(&d, "de", true, true, &[]).expect("de");

        assert!(pass(&d, &pinned(false, "", "nl"), Some(&outside), &[[3; 16]]).is_none());
    }

    #[test]
    fn no_circuit_when_the_roster_withdrew_every_exit() {
        let op = op_key();
        let d = dir(vec![node(&op, 2, "de", 2, 100), node(&op, 3, "nl", 3, 100)]);

        assert!(pass(&d, &pinned(false, "", "nl"), None, &[[2; 16], [3; 16]]).is_none());
    }

    #[test]
    fn entry_prefers_the_client_continent_over_server_weight() {
        let op = op_key();
        // Heavy SG entry, light DE entry, NL exit. A European client
        // dialing an NL exit must not cross the planet to enter: the
        // entry hop's RTT taxes every serialized connect round trip
        // AND every steady-state packet (France→SG→NL measures ~2.1 s
        // connects vs ~0.7 s via a European entry).
        let d = dir(vec![
            node(&op, 1, "sg", 0, 100),
            node(&op, 2, "de", 0, 1),
            node(&op, 3, "nl", 0, 50),
        ]);
        let cfg = select_circuit(&d, "", "nl", true, false, &[], eu_locality(), None, 0)
            .expect("circuit");
        assert_eq!(
            cfg.relay.relay_id, [2; 16],
            "same-continent entry must win over a heavier cross-continent one"
        );
    }

    #[test]
    fn an_exit_filter_narrows_the_exit_and_leaves_the_entry_free() {
        let op = op_key();
        // The filter admits the light DE exit only. The entry it cannot admit
        // is still the one the circuit enters through.
        let d = dir(vec![
            node(&op, 1, "nl", 0, 10),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "de", 0, 1),
        ]);
        let cfg = select_circuit_exiting_through(
            &d,
            "",
            "de",
            true,
            false,
            &[],
            |exit| exit.relay.relay_id == [3; 16],
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        assert_eq!(cfg.exit.exit_id.as_bytes()[0], 3);
        assert_eq!(cfg.relay.relay_id, [1; 16]);
    }

    #[test]
    fn entry_falls_back_to_weight_without_a_client_continent() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "sg", 0, 100),
            node(&op, 2, "de", 0, 1),
            node(&op, 3, "nl", 0, 50),
        ]);
        let cfg = select_circuit(
            &d,
            "",
            "nl",
            true,
            false,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        assert_eq!(
            cfg.relay.relay_id, [1; 16],
            "unknown client location must preserve the pure weight order"
        );
    }

    #[test]
    fn sticky_cross_continent_entry_is_repicked_once_a_local_one_exists() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "sg", 0, 100),
            node(&op, 2, "de", 0, 1),
            node(&op, 3, "nl", 0, 50),
        ]);
        // Sticky circuit from the weight-only era: SG entry, NL exit.
        let current = select_circuit(
            &d,
            "",
            "nl",
            true,
            true,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("legacy circuit");
        assert_eq!(current.relay.relay_id, [1; 16], "precondition: SG entry");
        // A European client must not stay pinned across the planet: the
        // proximity upgrade wins over stickiness, exactly once (the
        // repicked DE entry is itself stable afterwards).
        let repicked = pick_two_hop_circuit(
            &d,
            "",
            "nl",
            true,
            true,
            Some(&current),
            &[],
            eu_locality(),
            None,
            0,
        )
        .expect("circuit");
        assert_eq!(
            repicked.relay.relay_id, [2; 16],
            "off-continent sticky entry must upgrade to the local one"
        );
        // And the upgraded circuit is sticky: no churn on the next tick.
        let kept = pick_two_hop_circuit(
            &d,
            "",
            "nl",
            true,
            true,
            Some(&repicked),
            &[],
            eu_locality(),
            None,
            0,
        )
        .expect("circuit");
        assert_eq!(kept.relay.relay_id, [2; 16], "same-continent entry sticks");
    }

    #[test]
    fn proximity_upgrade_keeps_the_current_exit_when_still_valid() {
        let op = op_key();
        // Two European entries + the sticky exit (us) + an alternate
        // exit (nl) that outweighs it. Upgrading the SG entry must not
        // also churn the user's exit (their public egress IP): only the
        // entry hop had a latency justification.
        let d = dir(vec![
            node(&op, 1, "sg", 0, 100),
            node(&op, 2, "de", 0, 1),
            node(&op, 3, "us", 0, 1),
            node(&op, 4, "nl", 0, 90),
        ]);
        let current = select_circuit(
            &d,
            "",
            "us",
            true,
            true,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("legacy circuit");
        assert_eq!(current.relay.relay_id, [1; 16], "precondition: SG entry");
        let repicked = pick_two_hop_circuit(
            &d,
            "",
            "",
            true,
            true,
            Some(&current),
            &[],
            eu_locality(),
            None,
            0,
        )
        .expect("circuit");
        assert_eq!(
            repicked.relay.relay_id, [4; 16],
            "entry must upgrade to a local one (heaviest local entry wins the tiebreak)"
        );
        assert_eq!(
            repicked.exit.exit_id.as_bytes(),
            &[3; 16],
            "the still-valid sticky exit must be preserved through the entry upgrade"
        );
    }

    // --- Migration candidate ladder ------------------------------

    #[test]
    fn migration_alternates_empty_when_the_country_has_one_exit() {
        // Today's fleet: one country = one exit, so the ladder
        // degenerates to primary-then-cancel.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 0, 100), node(&op, 2, "nl", 0, 50)]);
        let primary = assemble(&d, 0, 1, true, true).expect("primary circuit");
        assert!(same_country_migration_alternates(&d, &primary, "", &[], &[]).is_empty());
    }

    #[test]
    fn migration_alternates_lists_other_exits_of_the_same_country_by_weight() {
        // D2: the ladder never leaves the exit's country, never repeats
        // the primary exit, and is deterministic (weight-descending).
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 50),
            node(&op, 3, "nl", 0, 10),
            node(&op, 4, "nl", 0, 80),
            node(&op, 5, "sg", 0, 90),
        ]);
        let primary = assemble(&d, 0, 1, true, true).expect("primary circuit");
        let alternates = same_country_migration_alternates(&d, &primary, "", &[], &[]);
        let exits: Vec<[u8; 16]> = alternates
            .iter()
            .map(|c| *c.exit.exit_id.as_bytes())
            .collect();
        assert_eq!(
            exits,
            vec![[4; 16], [3; 16]],
            "same-country exits only (no sg), primary excluded, weight-descending"
        );
        assert!(
            alternates
                .iter()
                .all(|c| c.relay.relay_id == primary.relay.relay_id),
            "the entry hop is preserved when it still forms a valid pair"
        );
        assert!(
            alternates.iter().all(|c| c.exit_country == "nl"),
            "the attested exit geo must ride along for the GUI label"
        );
    }

    #[test]
    fn migration_alternates_skip_drained_exits() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 50),
            node(&op, 3, "nl", 0, 10),
        ]);
        let primary = assemble(&d, 0, 1, true, true).expect("primary circuit");
        let drained = [[3u8; 16]];
        assert!(
            same_country_migration_alternates(&d, &primary, "", &drained, &[]).is_empty(),
            "a drained alternate must not be offered as a migration candidate"
        );
    }

    #[test]
    fn migration_alternates_repick_an_entry_when_the_primary_pair_is_invalid() {
        // The alternate exit shares the primary's entry country: that
        // pair violates country diversity, so a different valid entry
        // must be picked instead of silently dropping the candidate.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "nl", 0, 100),
            node(&op, 2, "nl", 0, 50),
            node(&op, 3, "de", 0, 10),
        ]);
        // Primary: DE entry -> NL exit (node 1).
        let primary = assemble(&d, 2, 0, true, true).expect("primary circuit");
        // Alternate exit: node 2 (nl). Entry candidates: node 3 (de) only
        // (node 1 is same-country as the exit).
        let alternates = same_country_migration_alternates(&d, &primary, "", &[], &[]);
        assert_eq!(alternates.len(), 1);
        assert_eq!(alternates[0].exit.exit_id.as_bytes(), &[2; 16]);
        assert_eq!(alternates[0].relay.relay_id, [3; 16]);
    }

    #[test]
    fn migration_alternates_front_their_exit_with_an_entry_that_did_not_refuse() {
        // The primary's entry refused a dial: fronting an alternate exit
        // with it would dial the node that is refusing.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 50),
            node(&op, 3, "nl", 0, 10),
            node(&op, 4, "fr", 0, 30),
        ]);
        let primary = assemble(&d, 0, 1, true, true).expect("de -> nl");

        let alternates = same_country_migration_alternates(&d, &primary, "", &[], &[[1; 16]]);

        assert_eq!(alternates.len(), 1);
        assert_eq!(alternates[0].exit.exit_id.as_bytes(), &[3; 16]);
        assert_eq!(alternates[0].relay.relay_id, [4; 16]);
    }

    #[test]
    fn a_refusal_never_takes_an_exit_off_the_migration_alternates() {
        // A refusal is unauthenticated: were it to drop the exits its entries
        // front, whoever forges refusals would pick the exit by elimination.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 50),
            node(&op, 3, "nl", 0, 10),
        ]);
        let primary = assemble(&d, 0, 1, true, true).expect("de -> nl");

        let alternates = same_country_migration_alternates(&d, &primary, "", &[], &[[1; 16]]);

        assert_eq!(alternates.len(), 1, "the other nl exit keeps its rung");
        assert_eq!(alternates[0].exit.exit_id.as_bytes(), &[3; 16]);
        assert_eq!(
            alternates[0].relay.relay_id, [1; 16],
            "the only entry that can front it, refusing or not"
        );
    }

    #[test]
    fn home_country_entry_is_never_picked_when_an_alternative_exists() {
        let op = op_key();
        // German client, heavy DE entry available: the entry sees the
        // client's REAL IP, so it must not sit in the client's own
        // jurisdiction when any alternative exists, regardless of
        // weight or proximity rank.
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 1),
            node(&op, 3, "sg", 0, 50),
        ]);
        let loc = ClientLocality {
            continent: Some(Continent::Europe),
            country: Some("de"),
        };
        let cfg = select_circuit(&d, "", "sg", true, false, &[], loc, None, 0).expect("circuit");
        assert_eq!(
            cfg.relay.relay_id, [2; 16],
            "the client's home-country entry must be excluded when an alternative exists"
        );
    }

    #[test]
    fn home_country_exclusion_yields_to_an_explicit_entry_pin() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 1),
            node(&op, 3, "sg", 0, 50),
        ]);
        let loc = ClientLocality {
            continent: Some(Continent::Europe),
            country: Some("de"),
        };
        // The user explicitly pinned the entry to DE: their informed
        // choice wins over the automatic jurisdiction rule.
        let cfg = select_circuit(&d, "de", "sg", true, false, &[], loc, None, 0).expect("circuit");
        assert_eq!(
            cfg.relay.relay_id, [1; 16],
            "user entry pin must be honored"
        );
    }

    #[test]
    fn home_country_entry_is_still_used_when_it_is_the_only_option() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 0, 100), node(&op, 2, "sg", 0, 50)]);
        let loc = ClientLocality {
            continent: Some(Continent::Europe),
            country: Some("de"),
        };
        // Fail-open: a German client dialing the SG exit has only the
        // DE entry; refusing it would black out multi-hop entirely.
        let cfg = select_circuit(&d, "", "sg", true, false, &[], loc, None, 0).expect("circuit");
        assert_eq!(cfg.relay.relay_id, [1; 16], "sole entry must remain usable");
    }

    #[test]
    fn location_blind_mode_disables_every_locality_signal() {
        // Paranoid opt-out: with the env knob set the pick must be
        // exactly the legacy weight-deterministic one, carrying zero
        // client-location information.
        let blind = locality_from(true, Some("Europe/Berlin"));
        assert_eq!(
            blind,
            ClientLocality::default(),
            "blind mode must be fully blind"
        );
        let seeing = locality_from(false, Some("Europe/Berlin"));
        assert_eq!(seeing.continent, Some(Continent::Europe));
        assert_eq!(seeing.country, Some("de"));
        assert_eq!(
            locality_from(false, Some("Pacific/Nowhere")),
            ClientLocality {
                continent: Some(Continent::Oceania),
                country: None
            },
            "unknown zone: continent from the area prefix only, no country guess"
        );
    }

    #[test]
    fn timezone_areas_map_onto_the_shared_continents() {
        // The country side of the match lives in warren-discovery-core
        // (`continent_of_country`, pinned by its exit_pick vector); this
        // half derives the CLIENT's continent from the timezone and must
        // land in the same enum, or a Turkish client would never see a TR
        // entry as local.
        assert_eq!(
            continent_of_timezone("Europe/Istanbul"),
            continent_of_country("tr"),
            "the tz area and the country table must agree on Turkey"
        );
        assert_eq!(
            continent_of_timezone("Europe/Paris"),
            Some(Continent::Europe)
        );
        assert_eq!(
            continent_of_timezone("America/New_York"),
            Some(Continent::Americas)
        );
        assert_eq!(
            continent_of_timezone("Asia/Singapore"),
            Some(Continent::Asia)
        );
        assert_eq!(
            continent_of_timezone("Etc/UTC"),
            None,
            "ambiguous areas must not steer the pick"
        );
    }

    #[test]
    fn distinct_country_pairs_only() {
        let op = op_key();
        // 2 FR + 1 DE, single AS (asn 0 everywhere) → AS rule relaxed.
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "fr", 0, 100),
            node(&op, 3, "de", 0, 100),
        ]);
        let pairs = valid_circuits(&d, "", "", &[]);
        // Only cross-country ordered pairs: (fr,de) x2 + (de,fr) x2 = 4.
        // The two FR↔FR and self pairs are excluded.
        assert_eq!(pairs.len(), 4);
        for (i, j) in pairs {
            assert_ne!(d.nodes[i].country, d.nodes[j].country);
        }
    }

    #[test]
    fn same_entry_and_exit_country_yields_no_circuit() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "fr", 0, 100), node(&op, 2, "de", 0, 100)]);
        // User pinned both hops to FR → mandatory country diversity makes
        // it impossible → no circuit (single-hop fallback).
        assert!(valid_circuits(&d, "fr", "fr", &[]).is_empty());
        assert!(
            select_circuit(
                &d,
                "fr",
                "fr",
                true,
                true,
                &[],
                ClientLocality::default(),
                None,
                0
            )
            .is_none()
        );
    }

    #[test]
    fn country_hints_filter_each_hop() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "se", 0, 100),
        ]);
        // entry fr, exit se → exactly one pair (0,2).
        let pairs = valid_circuits(&d, "fr", "se", &[]);
        assert_eq!(pairs, vec![(0, 2)]);
    }

    #[test]
    fn as_diversity_enforced_when_fleet_multi_as() {
        let op = op_key();
        // Fleet spans 2 ASNs → entry/exit must differ in AS too.
        let d = dir(vec![
            node(&op, 1, "fr", 100, 100),
            node(&op, 2, "de", 100, 100), // same AS as node1
            node(&op, 3, "se", 200, 100),
        ]);
        let pairs = valid_circuits(&d, "", "", &[]);
        // node1(fr,as100) ↔ node2(de,as100) excluded by AS rule despite
        // different countries; only pairs involving node3(as200) survive.
        for (i, j) in &pairs {
            assert_ne!(d.nodes[*i].asn, d.nodes[*j].asn);
            assert_ne!(d.nodes[*i].asn, 0);
            assert_ne!(d.nodes[*j].asn, 0);
        }
        // Expected surviving ordered pairs: (fr,se),(de,se),(se,fr),(se,de).
        assert_eq!(pairs.len(), 4);
    }

    #[test]
    fn select_assembles_distinct_entry_exit() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "fr", 0, 100), node(&op, 2, "de", 0, 100)]);
        let cfg = select_circuit(
            &d,
            "",
            "",
            true,
            false,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        assert_ne!(cfg.relay.relay_id, *cfg.exit.exit_id.as_bytes());
        assert_eq!(cfg.operational_pubkey, op.verifying_key());
        assert!(cfg.enable_gso);
        assert!(!cfg.use_warren_obfuscation);
    }

    #[test]
    fn empty_directory_yields_no_circuit() {
        let d = dir(vec![]);
        assert!(
            select_circuit(
                &d,
                "",
                "",
                true,
                true,
                &[],
                ClientLocality::default(),
                None,
                0
            )
            .is_none()
        );
    }

    #[test]
    fn drained_exit_is_excluded_from_selection() {
        // ADR 36: an exit that signalled an in-band maintenance drain must be
        // dropped from circuit selection so a drain-triggered reconnect lands
        // on a DIFFERENT exit instead of re-picking the one that is leaving.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "se", 0, 100),
        ]);
        let de_exit = *d.nodes[1].exit.exit_id.as_bytes();

        // Baseline: DE is a reachable exit when nothing is excluded.
        let all = valid_circuits(&d, "", "", &[]);
        assert!(
            all.iter()
                .any(|&(_, x)| *d.nodes[x].exit.exit_id.as_bytes() == de_exit),
            "DE must be a selectable exit before it drains"
        );

        // 2-hop: excluding the drained DE exit removes every pair that exits
        // via it, while other exits remain selectable.
        let pairs = valid_circuits(&d, "", "", &[de_exit]);
        assert!(!pairs.is_empty(), "other exits must remain selectable");
        for (_, x) in &pairs {
            assert_ne!(
                *d.nodes[*x].exit.exit_id.as_bytes(),
                de_exit,
                "a drained exit must never appear in a selected circuit"
            );
        }

        // 2-hop: the drained node must not be picked as the ENTRY either.
        // A drain precedes a whole-box restart (fleet rollout), so routing
        // through it as the first hop dies with it; and a drained entry
        // refuses new QUIC connections outright, so a circuit entering
        // through it can never even be dialed.
        for (e, _) in &pairs {
            assert_ne!(
                *d.nodes[*e].exit.exit_id.as_bytes(),
                de_exit,
                "a drained node must never appear as the entry of a selected circuit"
            );
        }

        // 1-hop: the drained node is dropped from the candidate set.
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[de_exit])
            .expect("a non-drained node remains for the 1-hop circuit");
        assert_ne!(one_hop.exit.exit_id.as_bytes(), &de_exit);

        // Sticky path: a CURRENT circuit whose exit just drained must NOT be
        // kept; the pick must migrate off it.
        let de_circuit = assemble(&d, 0, 1, true, true).expect("fr->de circuit");
        let repicked = pick_two_hop_circuit(
            &d,
            "",
            "",
            true,
            true,
            Some(&de_circuit),
            &[de_exit],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("must migrate to a non-drained exit");
        assert_ne!(
            repicked.exit.exit_id.as_bytes(),
            &de_exit,
            "a drained current exit must not be kept sticky"
        );
    }

    fn multi_hop_settings(enabled: bool) -> mullvad_types::settings::WarrenMultiHopSettings {
        mullvad_types::settings::WarrenMultiHopSettings {
            enabled,
            entry_country: String::new(),
            exit_country: String::new(),
            ..Default::default()
        }
    }

    /// An updater pass over `d` from `current`, with `unroutable` the
    /// entries this network cannot route.
    fn pass_with_unroutable(
        d: &VerifiedMultiHopDirectory,
        enabled: bool,
        current: Option<&MultiHopConfig>,
        unroutable: &[[u8; 16]],
    ) -> MultiHopConfig {
        select_next_circuit(
            d,
            &multi_hop_settings(enabled),
            current,
            &[],
            &[],
            unroutable,
            ClientLocality::default(),
            None,
            &RttCache::new(),
            NOW,
        )
        .expect("a circuit")
    }

    #[test]
    fn a_two_hop_pass_enters_through_a_node_this_network_routes() {
        // Forum topic 210: the heaviest entry publishes IPv4 only and the
        // network is IPv6-only.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let ranked = pass_with_unroutable(&d, true, None, &[]);
        assert_eq!(
            ranked.relay.relay_id, [1; 16],
            "precondition: RO ranks first"
        );

        let routed = pass_with_unroutable(&d, true, None, &[[1; 16]]);

        assert_ne!(routed.relay.relay_id, [1; 16]);
    }

    #[test]
    fn a_circuit_whose_entry_the_network_stopped_routing_is_not_kept() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let current = pass_with_unroutable(&d, true, None, &[]);

        let next = pass_with_unroutable(&d, true, Some(&current), &[current.relay.relay_id]);

        assert_ne!(next.relay.relay_id, current.relay.relay_id);
    }

    #[test]
    fn a_circuit_whose_entry_the_network_stopped_routing_keeps_its_exit() {
        // Only the entry is the network's business: moving the exit would
        // change the user's public address for nothing.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
            node(&op, 3, "nl", 3, 10),
            node(&op, 4, "fi", 4, 500),
        ]);
        let current = pass_with_unroutable(&d, true, None, &[]);
        assert_eq!(current.relay.relay_id, [1; 16], "precondition: RO enters");

        let next = pass_with_unroutable(&d, true, Some(&current), &[[1; 16]]);

        assert_eq!(moved(&current, &next), Moved::Entry);
    }

    #[test]
    fn a_network_that_routes_no_entry_leaves_the_selection_as_it_was() {
        // Nothing to prefer: the dial ends in the engine's typed
        // NoReachableEntry instead of this selection inventing a circuit.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
        ]);
        let ranked = pass_with_unroutable(&d, true, None, &[]);

        let unroutable = pass_with_unroutable(&d, true, None, &[[1; 16], [2; 16]]);

        assert_eq!(circuit_identity(&unroutable), circuit_identity(&ranked));
    }

    #[test]
    fn a_one_hop_node_this_network_cannot_route_is_neither_kept_nor_picked() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
        ]);
        let current = pass_with_unroutable(&d, false, None, &[]);
        assert_eq!(
            current.relay.relay_id, [1; 16],
            "precondition: RO is heaviest"
        );

        let next = pass_with_unroutable(&d, false, Some(&current), &[[1; 16]]);

        assert_eq!(next.relay.relay_id, [2; 16]);
    }

    /// Which hop of the circuit in use an updater pass replaced.
    #[derive(Debug, PartialEq, Eq)]
    enum Moved {
        Nothing,
        Entry,
        Exit,
    }

    fn moved(from: &MultiHopConfig, to: &MultiHopConfig) -> Moved {
        let (from_entry, from_exit) = circuit_identity(from);
        let (to_entry, to_exit) = circuit_identity(to);
        if to_exit != from_exit {
            Moved::Exit
        } else if to_entry != from_entry {
            Moved::Entry
        } else {
            Moved::Nothing
        }
    }

    /// A refusal, then the pass the updater runs on it, from the circuit
    /// `current` under the multi-hop toggle `enabled`.
    fn after_refusal(
        d: &VerifiedMultiHopDirectory,
        enabled: bool,
        current: &MultiHopConfig,
        refused_relay: [u8; 16],
    ) -> Moved {
        let mut refused = RefusedEntries::default();
        refused.record(Some(current), refused_relay, NOW);
        let next = select_next_circuit(
            d,
            &multi_hop_settings(enabled),
            Some(current),
            &[],
            &refused.active(NOW),
            &[],
            ClientLocality::default(),
            None,
            &RttCache::new(),
            NOW,
        )
        .expect("a circuit");
        moved(current, &next)
    }

    #[test]
    fn only_the_sealed_drain_advisory_moves_the_exit() {
        // A refusal is not authenticated (a close in the handshake can be
        // forged on path, a cover-certificate peer can refuse before the
        // relay proves itself), while the drain advisory is sealed by the
        // exit's session. The weights make every fresh pick land on another
        // exit than FR, so a refusal that re-selected freely would show here.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "fr", 0, 1),
            node(&op, 3, "se", 0, 50),
            node(&op, 4, "nl", 0, 40),
        ]);
        let two_hop = assemble(&d, 0, 1, true, true).expect("de -> fr");
        let one_hop = assemble(&d, 1, 1, true, true).expect("fr");
        let relay = |i: usize| d.nodes[i].relay.relay_id;
        let exit = |i: usize| *d.nodes[i].exit.exit_id.as_bytes();
        let after_drain = |enabled: bool, current: &MultiHopConfig, draining: [u8; 16]| {
            let next = select_next_circuit(
                &d,
                &multi_hop_settings(enabled),
                Some(current),
                &[draining],
                &[],
                &[],
                ClientLocality::default(),
                None,
                &RttCache::new(),
                NOW,
            )
            .expect("a circuit");
            moved(current, &next)
        };

        assert_eq!(
            after_refusal(&d, true, &two_hop, relay(0)),
            Moved::Entry,
            "two-hop, refused by its entry: another entry for the same exit"
        );
        assert_eq!(
            after_refusal(&d, false, &one_hop, relay(1)),
            Moved::Nothing,
            "one-hop, refused by its node: the exit stays, on its backoff"
        );
        let after_toggle = select_next_circuit(
            &d,
            &multi_hop_settings(false),
            Some(&one_hop),
            &[],
            &[relay(1)],
            &[],
            ClientLocality::default(),
            None,
            &RttCache::new(),
            NOW,
        )
        .expect("a circuit");
        assert_eq!(
            moved(&one_hop, &after_toggle),
            Moved::Nothing,
            "one-hop, its node refused as an entry before multi-hop was turned off"
        );
        assert_eq!(
            after_drain(true, &two_hop, exit(1)),
            Moved::Exit,
            "two-hop, the exit announces a drain"
        );
        assert_eq!(
            after_drain(false, &one_hop, exit(1)),
            Moved::Exit,
            "one-hop, the node announces a drain"
        );
    }

    #[test]
    fn a_refused_entry_with_no_other_entry_for_its_exit_keeps_the_circuit() {
        // Only DE can front the FR exit: SE shares its AS, the second FR node
        // its country. Other circuits exist (SE -> FR2), so leaving the exit
        // is possible, and a refusal must not do it.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 100, 100),
            node(&op, 2, "fr", 200, 100),
            node(&op, 3, "se", 200, 100),
            node(&op, 4, "fr", 300, 100),
        ]);
        let current = assemble(&d, 0, 1, true, true).expect("de -> fr");

        assert_eq!(
            after_refusal(&d, true, &current, d.nodes[0].relay.relay_id),
            Moved::Nothing
        );
    }

    #[test]
    fn the_entry_that_replaced_a_refused_one_keeps_its_place() {
        // The European client's only local entry for the NL exit refused, and
        // the circuit moved to the SG entry. Each later pass still upgrades
        // toward the refused local entry, and must then settle on the entry
        // in use rather than re-rank the others: the SG entry has a measured
        // RTT, the US one does not, and trading one for the other is a
        // reconnect for nothing.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "nl", 0, 100),
            node(&op, 3, "sg", 0, 100),
            node(&op, 4, "us", 0, 100),
        ]);
        let current = assemble(&d, 2, 1, true, true).expect("sg -> nl");
        let mut rtt = RttCache::new();
        rtt.record(d.nodes[2].relay.relay_ed25519_pubkey, 150, NOW);
        let settings = mullvad_types::settings::WarrenMultiHopSettings {
            exit_country: "nl".to_owned(),
            ..multi_hop_settings(true)
        };

        let next = select_next_circuit(
            &d,
            &settings,
            Some(&current),
            &[],
            &[d.nodes[0].relay.relay_id],
            &[],
            eu_locality(),
            None,
            &rtt,
            NOW,
        )
        .expect("a circuit");

        assert_eq!(moved(&current, &next), Moved::Nothing);
    }

    #[test]
    fn a_refused_entry_never_changes_the_exit_of_a_fresh_pick() {
        // A fresh pick happens when something else invalidated the circuit
        // (here, none yet). The refused node is the entry of the best pair;
        // whatever replaces it, the exit is the one the pick made without the
        // refusal.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "fr", 0, 90),
            node(&op, 3, "se", 0, 1),
            node(&op, 4, "nl", 0, 2),
        ]);
        let pick = |refused: &[[u8; 16]]| {
            select_next_circuit(
                &d,
                &multi_hop_settings(true),
                None,
                &[],
                refused,
                &[],
                ClientLocality::default(),
                None,
                &RttCache::new(),
                NOW,
            )
            .expect("a circuit")
        };
        let unrefused = pick(&[]);

        let refused = pick(&[unrefused.relay.relay_id]);

        assert_eq!(refused.exit.exit_id, unrefused.exit.exit_id);
        assert_ne!(refused.relay.relay_id, unrefused.relay.relay_id);
    }

    #[test]
    fn a_refusal_is_recorded_only_for_the_entry_of_the_two_hop_circuit_in_use() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "fr", 0, 100),
            node(&op, 3, "se", 0, 100),
        ]);
        let two_hop = assemble(&d, 0, 1, true, true).expect("de -> fr");
        let one_hop = assemble(&d, 1, 1, true, true).expect("fr");
        let mut refused = RefusedEntries::default();

        assert!(!refused.record(None, [1; 16], NOW), "no circuit in use");
        assert!(
            !refused.record(Some(&two_hop), [3; 16], NOW),
            "a node the circuit does not use"
        );
        assert!(
            !refused.record(Some(&two_hop), [2; 16], NOW),
            "a refusal names the entry, never the exit behind it"
        );
        assert!(
            !refused.record(Some(&one_hop), [2; 16], NOW),
            "the node of a one-hop circuit is its exit"
        );
        assert!(refused.active(NOW).is_empty());

        assert!(refused.record(Some(&two_hop), [1; 16], NOW));
        assert_eq!(refused.active(NOW), vec![[1; 16]]);
    }

    #[test]
    fn a_refused_entry_is_held_once_for_the_drain_avoid_window() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 0, 100), node(&op, 2, "fr", 0, 100)]);
        let current = assemble(&d, 0, 1, true, true).expect("de -> fr");
        let ttl = crate::tunnel::WARREN_DRAINED_EXIT_TTL_SECS;
        let mut refused = RefusedEntries::default();

        // The supervisor redials a refusing entry on its backoff; each
        // refusal renews the window instead of adding a copy.
        for second in 0..3 {
            refused.record(Some(&current), [1; 16], NOW + second);
        }

        assert_eq!(
            refused.active(NOW + 2),
            vec![[1; 16]],
            "one entry per relay"
        );
        assert_eq!(
            refused.active(NOW + 2 + ttl - 1),
            vec![[1; 16]],
            "the window runs from the last refusal"
        );
        assert!(refused.active(NOW + 2 + ttl).is_empty());
    }

    #[test]
    fn a_circuit_change_is_applied_by_its_cause() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 0, 100),
            node(&op, 2, "fr", 0, 100),
            node(&op, 3, "se", 0, 100),
            node(&op, 4, "nl", 0, 100),
        ]);
        let circuit = |e: usize, x: usize| assemble(&d, e, x, true, true).expect("circuit");
        let de_fr = circuit(0, 1);
        let de_exit = *d.nodes[0].exit.exit_id.as_bytes();
        let fr_exit = *d.nodes[1].exit.exit_id.as_bytes();
        let de_relay = d.nodes[0].relay.relay_id;
        let change = |next: &MultiHopConfig, drained: &[[u8; 16]], refused: &[[u8; 16]]| {
            circuit_change(Some(&d), Some(&de_fr), Some(next), drained, refused)
        };

        assert_eq!(
            change(&circuit(2, 1), &[], &[de_relay]),
            CircuitChange::RefusedEntry,
            "the refused entry replaced in front of the same exit"
        );
        assert_eq!(
            change(&circuit(2, 3), &[], &[de_relay]),
            CircuitChange::Other,
            "a new exit is never a refusal's doing"
        );
        assert_eq!(
            change(&circuit(0, 2), &[fr_exit], &[]),
            CircuitChange::Drained,
            "the exit announced a drain"
        );
        assert_eq!(
            change(&circuit(2, 1), &[de_exit], &[]),
            CircuitChange::Drained,
            "the entry node announced a drain as an exit"
        );
        assert_eq!(
            change(&circuit(2, 3), &[], &[]),
            CircuitChange::Other,
            "a directory refresh or a settings edit"
        );
        assert_eq!(
            change(&circuit(1, 1), &[], &[de_relay]),
            CircuitChange::Other,
            "multi-hop turned off, landing on the same exit node"
        );
        assert_eq!(
            circuit_change(Some(&d), None, Some(&de_fr), &[], &[de_relay]),
            CircuitChange::Other,
            "no circuit before"
        );
    }

    fn generator_on(circuit: &MultiHopConfig) -> crate::tunnel::ParametersGenerator {
        let settings = mullvad_types::settings::Settings::default();
        crate::tunnel::ParametersGenerator::new_with_optional_warren(
            settings.relay_settings.clone(),
            settings.tunnel_options.clone(),
            None,
            None,
            None,
            Some(circuit.clone()),
            crate::warren_status::WarrenStatusCache::new(),
            None,
            crate::warren_token_provider::RouteKemTrust::default(),
        )
    }

    fn roster(
        withdrawn: &[u8],
        tags: &[(u8, &str)],
    ) -> crate::warren_relay_selector::DaemonWarrenRelaySelector {
        roster_marking(withdrawn, &[], &[], tags)
    }

    /// [`roster`], with the exits of `stale` marked stale and those of
    /// `dropped` left out of the list, in a list whose read time is unknown:
    /// a stale mark says nothing, and an absence counts as the contract says.
    fn roster_marking(
        withdrawn: &[u8],
        stale: &[u8],
        dropped: &[u8],
        tags: &[(u8, &str)],
    ) -> crate::warren_relay_selector::DaemonWarrenRelaySelector {
        let relays = tags
            .iter()
            .filter(|(tag, _)| !dropped.contains(tag))
            .map(|&(tag, country)| {
                // Listed under the key the directory's `node` gives its exit.
                warren_discovery_core::WarrenRelay::from_public(
                    warren_discovery_core::warren_types::WarrenPubkey::from_bytes(
                        [tag.wrapping_add(1); 32],
                    ),
                    warren_discovery_core::warren_types::ExitId::from_bytes([tag; 16]),
                    warren_discovery_core::Location::new(country, "_"),
                    100,
                    !withdrawn.contains(&tag),
                    Vec::new(),
                    true,
                    false,
                )
                .with_stale(stale.contains(&tag))
            })
            .collect();
        crate::warren_relay_selector::DaemonWarrenRelaySelector::new(
            warren_discovery_core::WarrenRelayList::new(relays),
        )
    }

    async fn circuit_exit_within(
        generator: &crate::tunnel::ParametersGenerator,
        exit: [u8; 16],
        within: Duration,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if let Some(cfg) = generator.warren_multi_hop().await
                && circuit_identity(&cfg).1 == exit
            {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn automatic_selection_leaves_out_an_exit_without_a_suite_at_or_above_the_floor() {
        // IS is the heaviest node and offers the classical seal alone. The
        // daemon requires the post-quantum seal by default, so the supervisor
        // would refuse IS: the updater moves the circuit to EE.
        let op = op_key();
        let d = dir(vec![
            classical_node(&op, 1, "is", 1, 100),
            node(&op, 2, "ee", 2, 10),
        ]);
        let on_is = assemble(&d, 0, 0, true, true).expect("is");
        let generator = generator_on(&on_is);
        let (_settings_tx, settings_rx) = tokio::sync::watch::channel(multi_hop_settings(false));
        spawn(UpdaterConfig {
            api_url: String::new(),
            server_pins: Vec::new(),
            root_mode: RootPinMode::InsecureTofu,
            settings_rx,
            parameters_generator: generator.clone(),
            request_reconnect: std::sync::Arc::new(|| {}),
            on_maintenance_migration: None,
            settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
            online_edge_rx: None,
            drain_migration_rx: None,
            roster_changed_rx: None,
            roster_answered_rx: None,
            on_pin_fallback: None,
            secured_rx: None,
            boot_seed: Some(BootSeed {
                directory: d.clone(),
                identities: Default::default(),
                circuit: Some(on_is.clone()),
                stale: false,
            }),
        });

        assert!(
            circuit_exit_within(&generator, [2; 16], Duration::from_secs(5)).await,
            "the circuit leaves the exit below the floor"
        );
    }

    #[tokio::test]
    async fn a_dial_refusal_fetches_the_signed_roster_at_once() {
        // The roster is refreshed hourly while a rollout drains a node in
        // minutes, so a client can still believe a draining exit is live. The
        // node's refusal is unauthenticated and moves nothing by itself; it
        // only makes the client fetch the signed roster, whose withdrawal of
        // the node then moves the circuit.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let refreshes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = refreshes.clone();
        generator
            .set_warren_roster_refresh(std::sync::Arc::new(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Box::pin(async { true })
            }))
            .await;

        for _ in 0..3 {
            generator
                .migrate_off_refused_entry(one_hop.relay.relay_id)
                .await;
        }

        assert_eq!(
            refreshes.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a refusal loop must not turn every client of a draining node into a \
             stream of roster fetches during the rollout"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_roster_read_that_failed_is_asked_for_again_while_the_refusals_keep_coming() {
        // Bench 2026-12-02 (scenario idle): the read the first refusal asked
        // for failed, and the refusals of the next 20 s asked for none, so the
        // next read was the updater's own retry, 30 s after the exit went.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let answered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (counted, answer) = (reads.clone(), answered.clone());
        generator
            .set_warren_roster_refresh(std::sync::Arc::new(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let answer = answer.load(std::sync::atomic::Ordering::SeqCst);
                Box::pin(async move { answer })
            }))
            .await;
        let refused = || generator.migrate_off_refused_entry(one_hop.relay.relay_id);

        refused().await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        refused().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "a failed read is asked for again two seconds later"
        );

        answered.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(6)).await;
        refused().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        refused().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "a read that answered is not asked for again so soon"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_roster_read_backs_off_before_it_is_asked_for_again() {
        // A degraded API answers 503 at once: each refused client asking
        // every 2 s would send it half a request a second during a rollout.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let reads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let answer = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (logged, answering) = (reads.clone(), answer.clone());
        let started = tokio::time::Instant::now();
        generator
            .set_warren_roster_refresh(std::sync::Arc::new(move || {
                logged.lock().unwrap().push(started.elapsed());
                let answered = answering.load(std::sync::atomic::Ordering::SeqCst);
                Box::pin(async move { answered })
            }))
            .await;

        for _ in 0..60 {
            generator
                .migrate_off_refused_entry(one_hop.relay.relay_id)
                .await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }

        let at: Vec<u64> = reads.lock().unwrap().iter().map(|t| t.as_secs()).collect();
        assert!(at.len() <= 6, "{} reads in a minute: {at:?}", at.len());
        let gaps: Vec<u64> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(
            gaps.windows(2).all(|g| g[1] >= g[0]),
            "the gaps grow: {gaps:?}"
        );
        assert!(gaps.iter().all(|gap| *gap <= 46), "capped: {gaps:?}");

        // An answer resets it: the next failure is retried soon again.
        answer.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(60)).await;
        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        answer.store(false, std::sync::atomic::Ordering::SeqCst);
        let before = reads.lock().unwrap().len();
        tokio::time::sleep(Duration::from_secs(31)).await;
        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;
        assert_eq!(reads.lock().unwrap().len(), before + 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_reselection_pass_runs_once_the_interval_has_passed() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DrainMigrationRequest>();
        generator.set_warren_drain_migration_tx(Some(tx)).await;
        let passes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = passes.clone();
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = request.reply.send(WarrenDrainPass::Stay);
            }
        });

        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;
        tokio::time::sleep(Duration::from_secs(21)).await;
        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;

        assert_eq!(passes.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_while_a_pass_runs_queues_no_other_and_waits_for_none() {
        // The pass answers after a slow fetch; refusals keep coming every
        // two seconds meanwhile, and none may queue a pass behind it nor
        // hold the tunnel's reaction for the pass's whole wait.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DrainMigrationRequest>();
        generator.set_warren_drain_migration_tx(Some(tx)).await;
        let passes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = passes.clone();
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(10)).await;
                let _ = request.reply.send(WarrenDrainPass::Stay);
            }
        });
        let first = generator.clone();
        let relay = one_hop.relay.relay_id;
        tokio::spawn(async move { first.migrate_off_refused_entry(relay).await });
        tokio::time::sleep(Duration::from_secs(2)).await;

        let started = tokio::time::Instant::now();
        generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;

        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(passes.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_refusals_of_one_wave_run_one_reselection_pass() {
        // The tunnel reports a refusal every two seconds so that a failed
        // roster read is retried; the re-selection pass stays one per wave,
        // and its answer stands for the refusals that follow it.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let generator = generator_on(&one_hop);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DrainMigrationRequest>();
        generator.set_warren_drain_migration_tx(Some(tx)).await;
        let passes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = passes.clone();
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = request.reply.send(WarrenDrainPass::Migrating);
            }
        });

        let first = generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        let second = generator
            .migrate_off_refused_entry(one_hop.relay.relay_id)
            .await;

        assert_eq!(passes.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(first && second, "the pass's retarget stands for the wave");
    }

    #[tokio::test]
    async fn only_a_selection_that_found_no_exit_is_said_to_have_found_none() {
        use talpid_core::tunnel_state_machine::TunnelParametersGenerator;
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100)]);
        let one_hop = select_one_hop_circuit(&d, "", true, true, &[]).expect("is");
        let settings = mullvad_types::settings::Settings::default();
        // A key, and a roster with no exit in it.
        let mut generator = crate::tunnel::ParametersGenerator::new_with_optional_warren(
            settings.relay_settings.clone(),
            settings.tunnel_options.clone(),
            Some(roster(&[], &[])),
            Some(std::sync::Arc::new(std::sync::RwLock::new(
                ed25519_dalek::SigningKey::from_bytes(&[7; 32]),
            ))),
            None,
            Some(one_hop.clone()),
            crate::warren_status::WarrenStatusCache::new(),
            None,
            crate::warren_token_provider::RouteKemTrust::default(),
        );
        assert!(generator.generate_warren_tunnel_params(0).await.is_err());
        assert!(generator.warren_last_dial_found_no_exit().await);

        // No key: the same error state, and no roster can answer it.
        let mut keyless = generator_on(&one_hop);
        keyless.set_warren_relay_selector(roster(&[], &[])).await;
        assert!(keyless.generate_warren_tunnel_params(0).await.is_err());
        assert!(!keyless.warren_last_dial_found_no_exit().await);
    }

    #[tokio::test]
    async fn the_roster_held_names_an_exit_to_dial_only_when_a_connect_would_select_one() {
        // A roster whose exits listen somewhere, as a connect selects them.
        fn dialable(withdrawn: &[u8]) -> crate::warren_relay_selector::DaemonWarrenRelaySelector {
            let relays = [(1u8, "is"), (2u8, "ee")]
                .into_iter()
                .map(|(tag, country)| {
                    warren_discovery_core::WarrenRelay::from_public(
                        warren_discovery_core::warren_types::WarrenPubkey::from_bytes([tag; 32]),
                        warren_discovery_core::warren_types::ExitId::from_bytes([tag; 16]),
                        warren_discovery_core::Location::new(country, "_"),
                        100,
                        !withdrawn.contains(&tag),
                        vec![warren_discovery_core::Ingress::new(
                            warren_discovery_core::Addr::new(
                                std::net::IpAddr::from([198, 51, 100, tag]),
                                None,
                            ),
                            vec![warren_discovery_core::Listener::new(443, "quic", "h3")],
                        )],
                        true,
                        false,
                    )
                })
                .collect();
            crate::warren_relay_selector::DaemonWarrenRelaySelector::new(
                warren_discovery_core::WarrenRelayList::new(relays),
            )
        }
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100), node(&op, 2, "ee", 2, 100)]);
        let pinned_ee = select_one_hop_circuit(&d, "ee", true, true, &[]).expect("ee");
        let settings = mullvad_types::settings::Settings::default();
        let generator = crate::tunnel::ParametersGenerator::new_with_optional_warren(
            settings.relay_settings.clone(),
            settings.tunnel_options.clone(),
            None,
            Some(std::sync::Arc::new(std::sync::RwLock::new(
                ed25519_dalek::SigningKey::from_bytes(&[7; 32]),
            ))),
            None,
            Some(pinned_ee),
            crate::warren_status::WarrenStatusCache::new(),
            None,
            crate::warren_token_provider::RouteKemTrust::default(),
        );
        generator.set_warren_relay_selector(dialable(&[])).await;
        assert!(generator.warren_selection_has_candidate().await);

        generator.set_warren_relay_selector(dialable(&[1, 2])).await;
        assert!(!generator.warren_selection_has_candidate().await);
    }

    /// The real updater loop pinned to EE (tag 2, one exit) beside IS (tag 1),
    /// with a roster re-read that swaps in what `served` withdraws.
    struct PinnedLoop {
        generator: crate::tunnel::ParametersGenerator,
        served: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        /// The exits the next read marks stale.
        stale: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        /// The exits the next read no longer lists.
        dropped: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        reported: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
        reconnects: std::sync::Arc<std::sync::atomic::AtomicU32>,
        rereads: std::sync::Arc<std::sync::atomic::AtomicU32>,
        /// Set while the API is out of reach: a re-read gives up after the
        /// wait the daemon allows it.
        unreachable: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Set while each read answers 3 s late with the list already held:
        /// it swaps nothing, and lands past the wait a pass allows it.
        slow_unchanged: std::sync::Arc<std::sync::atomic::AtomicBool>,
        secured_tx: tokio::sync::watch::Sender<bool>,
        _settings_tx: tokio::sync::watch::Sender<mullvad_types::settings::WarrenMultiHopSettings>,
    }

    impl PinnedLoop {
        async fn start(
            secured: bool,
            migrate: Option<talpid_warren_tunnel::WarrenMigrateHandle>,
            custom_exit: bool,
        ) -> Self {
            let op = op_key();
            let d = dir(vec![node(&op, 1, "is", 1, 100), node(&op, 2, "ee", 2, 100)]);
            let pinned_ee = select_one_hop_circuit(&d, "ee", true, true, &[]).expect("ee");
            Self::start_on(
                d,
                pinned(false, "", "ee"),
                pinned_ee,
                &[(1, "is"), (2, "ee")],
                secured,
                migrate,
                custom_exit,
            )
            .await
        }

        /// A two-hop pin, entry in IS and exit in EE, with an entry in LV
        /// besides: withdrawing the IS entry keeps the same exit.
        async fn start_two_hop(migrate: talpid_warren_tunnel::WarrenMigrateHandle) -> Self {
            let op = op_key();
            let d = dir(vec![
                node(&op, 1, "is", 1, 100),
                node(&op, 2, "ee", 2, 100),
                node(&op, 3, "lv", 3, 100),
            ]);
            let pinned_is_ee = assemble(&d, 0, 1, true, true).expect("is -> ee");
            Self::start_on(
                d,
                pinned(true, "is", "ee"),
                pinned_is_ee,
                &[(1, "is"), (2, "ee"), (3, "lv")],
                true,
                Some(migrate),
                false,
            )
            .await
        }

        async fn start_on(
            d: VerifiedMultiHopDirectory,
            settings: mullvad_types::settings::WarrenMultiHopSettings,
            circuit: MultiHopConfig,
            tags: &'static [(u8, &'static str)],
            secured: bool,
            migrate: Option<talpid_warren_tunnel::WarrenMigrateHandle>,
            custom_exit: bool,
        ) -> Self {
            let pinned_ee = circuit;
            let generator = generator_on(&pinned_ee);
            generator.set_warren_relay_selector(roster(&[], tags)).await;
            if let Some(handle) = migrate {
                generator.set_warren_migrate_handle(handle).await;
            }
            if custom_exit {
                generator
                    .set_warren_custom_exit(mullvad_types::settings::WarrenCustomExitSettings {
                        enabled: true,
                        endpoint: "203.0.113.5:443".to_owned(),
                        pubkey_hex: "aa".repeat(32),
                        x25519_multihop_pubkey_hex: "bb".repeat(32),
                        exit_id_hex: "cc".repeat(16),
                        cover_domain: None,
                        label: String::new(),
                        exit_string: String::new(),
                    })
                    .await;
            }
            let (roster_tx, roster_rx) = tokio::sync::watch::channel(0u64);
            let roster_tx = std::sync::Arc::new(roster_tx);
            let served: std::sync::Arc<std::sync::Mutex<Vec<u8>>> = std::sync::Arc::default();
            let stale: std::sync::Arc<std::sync::Mutex<Vec<u8>>> = std::sync::Arc::default();
            let dropped: std::sync::Arc<std::sync::Mutex<Vec<u8>>> = std::sync::Arc::default();
            let rereads = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let unreachable = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let slow_unchanged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (answers_tx, answers_rx) = tokio::sync::watch::channel(0u64);
            let answers_tx = std::sync::Arc::new(answers_tx);
            {
                let (served, generator_in_hook, roster_tx, rereads, unreachable) = (
                    served.clone(),
                    generator.clone(),
                    roster_tx.clone(),
                    rereads.clone(),
                    unreachable.clone(),
                );
                let (slow_unchanged, answers_tx) = (slow_unchanged.clone(), answers_tx.clone());
                let (stale, dropped) = (stale.clone(), dropped.clone());
                generator
                    .set_warren_roster_refresh(std::sync::Arc::new(move || {
                        rereads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let withdrawn = served.lock().unwrap().clone();
                        let marked = stale.lock().unwrap().clone();
                        let unlisted = dropped.lock().unwrap().clone();
                        let (generator, roster_tx) = (generator_in_hook.clone(), roster_tx.clone());
                        let unreachable = unreachable.load(std::sync::atomic::Ordering::SeqCst);
                        let slow = slow_unchanged.load(std::sync::atomic::Ordering::SeqCst);
                        let answers_tx = answers_tx.clone();
                        Box::pin(async move {
                            if unreachable {
                                tokio::time::sleep(ROSTER_REFRESH_WAIT).await;
                                return false;
                            }
                            if slow {
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_secs(3)).await;
                                    answers_tx.send_modify(|n| *n += 1);
                                });
                                tokio::time::sleep(ROSTER_REFRESH_WAIT).await;
                                return false;
                            }
                            generator
                                .set_warren_relay_selector(roster_marking(
                                    &withdrawn, &marked, &unlisted, tags,
                                ))
                                .await;
                            roster_tx.send_modify(|n| *n += 1);
                            true
                        })
                    }))
                    .await;
            }
            let reported: std::sync::Arc<std::sync::Mutex<Vec<bool>>> = std::sync::Arc::default();
            let report = reported.clone();
            let reconnects = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let counted = reconnects.clone();
            let (settings_tx, settings_rx) = tokio::sync::watch::channel(settings);
            let (secured_tx, secured_rx) = tokio::sync::watch::channel(secured);
            spawn(UpdaterConfig {
                api_url: String::new(),
                server_pins: Vec::new(),
                root_mode: RootPinMode::InsecureTofu,
                settings_rx,
                parameters_generator: generator.clone(),
                request_reconnect: std::sync::Arc::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                on_maintenance_migration: None,
                settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
                online_edge_rx: None,
                drain_migration_rx: None,
                roster_changed_rx: Some(roster_rx),
                roster_answered_rx: Some(answers_rx),
                on_pin_fallback: Some(std::sync::Arc::new(move |active| {
                    report.lock().unwrap().push(active);
                })),
                secured_rx: Some(secured_rx),
                boot_seed: Some(BootSeed {
                    directory: d.clone(),
                    identities: Default::default(),
                    circuit: Some(pinned_ee.clone()),
                    stale: false,
                }),
            });
            Self {
                generator,
                served,
                stale,
                dropped,
                reported,
                reconnects,
                rereads,
                unreachable,
                slow_unchanged,
                secured_tx,
                _settings_tx: settings_tx,
            }
        }

        /// A rollout drains EE, read by the fetch a refusal asks for.
        async fn drain(&self) {
            self.withdraw(&[2]).await;
            assert!(
                circuit_exit_within(&self.generator, [1; 16], Duration::from_secs(5)).await,
                "the withdrawn pin is left"
            );
        }

        fn undrain(&self) {
            self.served.lock().unwrap().clear();
        }

        /// The next reads no longer drain `tags` but mark them stale, in a
        /// list of unknown age: nothing is known of them.
        fn mark_stale_unknown(&self, tags: &[u8]) {
            self.served.lock().unwrap().clear();
            *self.stale.lock().unwrap() = tags.to_vec();
        }

        /// The list no longer carries `tags`, which the daemon has not read yet.
        fn drop_unread(&self, tags: &[u8]) {
            *self.dropped.lock().unwrap() = tags.to_vec();
        }

        /// The list no longer carries `tags`, read by a fetch.
        async fn drop_from_list(&self, tags: &[u8]) {
            *self.dropped.lock().unwrap() = tags.to_vec();
            assert!(self.generator.refresh_warren_roster().await);
        }

        /// The roster withdraws `tags`, read by the fetch a refusal asks for.
        async fn withdraw(&self, tags: &[u8]) {
            *self.served.lock().unwrap() = tags.to_vec();
            assert!(self.generator.refresh_warren_roster().await);
        }

        /// The roster withdraws `tags`, which the daemon has not read yet.
        fn withdraw_unread(&self, tags: &[u8]) {
            *self.served.lock().unwrap() = tags.to_vec();
        }

        /// The circuit the generator holds, as the tunnel would dial it.
        async fn circuit(&self) -> ([u8; 16], [u8; 16]) {
            circuit_identity(&self.generator.warren_multi_hop().await.expect("a circuit"))
        }

        fn reconnects(&self) -> u32 {
            self.reconnects.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn rereads(&self) -> u32 {
            self.rereads.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn reported(&self) -> Vec<bool> {
            self.reported.lock().unwrap().clone()
        }
    }

    /// The pinned circuit of [`PinnedLoop`] (relay and exit EE), and the one
    /// it leaves for (IS).
    const PIN: ([u8; 16], [u8; 16]) = ([2; 16], [2; 16]);
    const FALLBACK: ([u8; 16], [u8; 16]) = ([1; 16], [1; 16]);

    type Targets = tokio::sync::mpsc::UnboundedReceiver<talpid_warren_tunnel::CircuitTarget>;
    type Handle = talpid_warren_tunnel::WarrenMigrateHandle;
    type Sessions = talpid_warren_tunnel::TestSessions;

    /// A connected tunnel whose supervisor publishes a session on `circuit`.
    fn tunnel_on(circuit: ([u8; 16], [u8; 16])) -> (Handle, Targets, Sessions) {
        let (handle, targets, sessions) = Handle::for_test(true);
        sessions.publish(circuit.0, circuit.1);
        (handle, targets, sessions)
    }

    async fn connected_on_the_pin() -> (PinnedLoop, Handle, Targets, Sessions) {
        let (handle, targets, sessions) = tunnel_on(PIN);
        let pinned = PinnedLoop::start(true, Some(handle.clone()), false).await;
        (pinned, handle, targets, sessions)
    }

    async fn dialled_circuit(
        targets: &mut Targets,
        within: Duration,
    ) -> Option<([u8; 16], [u8; 16])> {
        tokio::time::timeout(within, targets.recv())
            .await
            .ok()
            .flatten()
            .map(|t| (t.relay.relay_id, *t.exit_id.as_bytes()))
    }

    /// The pin is drained and the session migrates off it: the supervisor
    /// commits the overlap swap and publishes the session on the fallback.
    async fn leave_the_pin(pinned: &PinnedLoop, targets: &mut Targets, sessions: &Sessions) {
        pinned.drain().await;
        assert_eq!(
            dialled_circuit(targets, Duration::from_secs(5)).await,
            Some(FALLBACK)
        );
        sessions.publish(FALLBACK.0, FALLBACK.1);
    }

    /// The pin comes back and the return is dispatched as a migration.
    async fn return_dispatched(pinned: &PinnedLoop, targets: &mut Targets) {
        pinned.undrain();
        assert_eq!(
            dialled_circuit(targets, Duration::from_secs(4 * 60)).await,
            Some(PIN),
            "the return is a migration onto the pin"
        );
    }

    /// The tunnel is rebuilt onto the circuit the generator holds, as the
    /// exit reassigning the tunnel address makes it: the old tunnel goes, a
    /// new one comes up on `circuit` and registers its own handle.
    async fn rebuilt_on(
        pinned: &PinnedLoop,
        old: &Sessions,
        circuit: ([u8; 16], [u8; 16]),
    ) -> (Handle, Targets, Sessions) {
        old.torn_down();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let (handle, targets, sessions) = tunnel_on(circuit);
        pinned
            .generator
            .set_warren_migrate_handle(handle.clone())
            .await;
        (handle, targets, sessions)
    }

    /// Nothing more happens about the pin for `within`: no move, no rebuild.
    async fn no_further_move(pinned: &PinnedLoop, targets: &mut Targets, within: Duration) {
        let reconnects = pinned.reconnects();
        assert_eq!(dialled_circuit(targets, within).await, None, "no migration");
        assert_eq!(pinned.reconnects(), reconnects, "no rebuild");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connect_on_an_old_list_reads_it_beside_the_dial_and_leaves_a_dropped_pin() {
        // Disconnected on a list of unknown age, the read hourly; the pinned
        // exit died and left the list since.
        let pinned = PinnedLoop::start(false, None, false).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        pinned.drop_unread(&[2]);
        let rereads = pinned.rereads();

        pinned.secured_tx.send_replace(true);

        assert!(
            circuit_exit_within(&pinned.generator, [1; 16], Duration::from_secs(5)).await,
            "the connect leaves the pin the list no longer carries"
        );
        assert_eq!(pinned.rereads(), rereads + 1, "one read beside the dial");
    }

    #[tokio::test]
    async fn a_boot_does_not_dial_an_exit_the_list_held_dropped() {
        // Booted on a cached circuit through EE, which the list held no
        // longer carries while IS is fresh.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 1, 100), node(&op, 2, "ee", 2, 100)]);
        let settings = pinned(false, "", "ee");
        let cached = select_one_hop_circuit(&d, "ee", true, true, &[]).expect("ee");
        let generator = generator_on(&cached);
        generator
            .set_warren_relay_selector(roster_marking(&[], &[], &[2], &[(1, "is"), (2, "ee")]))
            .await;
        let mut seed = BootSeed {
            directory: d,
            identities: Default::default(),
            circuit: Some(cached),
            stale: false,
        };

        settle_boot_seed(&mut seed, &generator, &settings).await;

        let circuit = seed.circuit.expect("a circuit outside the pin");
        assert_eq!(circuit_identity(&circuit).1, [1; 16]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pinned_exit_the_list_dropped_among_fresh_exits_is_left() {
        // Dead past the API's 690 s window: the list no longer carries it,
        // the directory still names it, and the other exit is fresh.
        let (pinned, _handle, mut targets, _sessions) = connected_on_the_pin().await;

        pinned.drop_from_list(&[2]).await;

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(5)).await,
            Some(FALLBACK),
            "the dropped pin is left"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_api_that_stops_recording_heartbeats_then_drops_every_exit_moves_no_pinned_client() {
        // 2026-08-29: every exit served while the API, stalled, marked the
        // fleet stale and then dropped it. Neither says anything of the exits.
        let (pinned, _handle, mut targets, _sessions) = connected_on_the_pin().await;

        pinned.mark_stale_unknown(&[1, 2]);
        assert!(pinned.generator.refresh_warren_roster().await);
        pinned.drop_from_list(&[1, 2]).await;

        no_further_move(&pinned, &mut targets, Duration::from_secs(10 * 60)).await;
        assert_eq!(pinned.circuit().await, PIN);
        assert!(
            pinned
                .generator
                .warren_roster_unavailable_exits()
                .await
                .is_empty(),
            "no exit is withdrawn, so a dial walls nobody"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_on_its_fallback_does_not_return_for_an_exit_nothing_is_known_of() {
        // A stale mark the list cannot be believed on: the exit may be dialled
        // with no session, never left for from a session that works.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        pinned.mark_stale_unknown(&[2]);

        no_further_move(&pinned, &mut targets, Duration::from_secs(10 * 60)).await;
        assert_eq!(pinned.circuit().await, FALLBACK);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pin_back_in_service_is_returned_to_after_the_hold_gap_free_without_a_reconnect() {
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        // Measured on a real exit (2026-12-01): the client was still off its
        // pin 35 min after the exit came back, since nothing re-read the
        // roster while connected. Only the updater's own re-reads see it here.
        pinned.undrain();
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(55)).await,
            None,
            "the return waits for the pin to stay servable through the hold"
        );
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(4 * 60)).await,
            Some(PIN),
            "the return is a migration onto the pin"
        );
        sessions.publish(PIN.0, PIN.1);

        no_further_move(&pinned, &mut targets, Duration::from_secs(10 * 60)).await;
        assert_eq!(pinned.reconnects(), 0, "a gap-free return rebuilds nothing");
        assert_eq!(pinned.reported(), vec![true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_return_whose_overlap_never_lands_is_taken_back_with_the_supervisor() {
        // The overlap dial was refused, or the pre-swap gate cancelled the
        // move: the session is still on the fallback. The daemon must not
        // record the pin nor clear the notice, and the supervisor, retargeted
        // at the pin by the migration, must be pointed back at the fallback,
        // or its next cold redial lands where the daemon thinks it is not.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        assert_eq!(
            dialled_circuit(&mut targets, RETURN_LAND_WAIT + Duration::from_secs(1)).await,
            Some(FALLBACK),
            "the supervisor follows the daemon back to the fallback"
        );

        assert_eq!(pinned.reported(), vec![true, false, true]);
        assert_eq!(pinned.circuit().await, FALLBACK);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cold_redial_onto_the_pin_after_a_failed_overlap_has_landed() {
        // The overlap fails but retargets the supervisor; then the fallback
        // session dies and the cold redial lands on the pin, with no swap
        // reported. Only the published session shows where traffic runs.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        sessions.redialling();
        tokio::time::sleep(Duration::from_secs(1)).await;
        sessions.publish(PIN.0, PIN.1);

        no_further_move(&pinned, &mut targets, Duration::from_secs(20 * 60)).await;
        assert_eq!(pinned.reported(), vec![true, false], "no notice on the pin");
        assert_eq!(pinned.circuit().await, PIN);
    }

    #[tokio::test(start_paused = true)]
    async fn an_overlap_that_commits_after_the_verdict_leaves_supervisor_and_daemon_agreeing() {
        // The overlap's token loop outlasts the 20 s: the verdict takes the
        // return back and points the supervisor at the fallback, so the late
        // commit onto the pin is followed by the move the verdict queued.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        assert_eq!(
            dialled_circuit(&mut targets, RETURN_LAND_WAIT + Duration::from_secs(1)).await,
            Some(FALLBACK)
        );
        sessions.publish(PIN.0, PIN.1);
        tokio::time::sleep(Duration::from_secs(3)).await;
        sessions.publish(FALLBACK.0, FALLBACK.1);
        tokio::time::sleep(Duration::from_secs(30)).await;

        assert_eq!(pinned.circuit().await, FALLBACK);
        assert_eq!(pinned.reported().last(), Some(&true));
    }

    #[tokio::test(start_paused = true)]
    async fn a_return_completed_by_a_rebuild_has_landed() {
        // Real exit, 2026-12-01: the overlap dial to the pin got a new tunnel
        // address, the tunnel was rebuilt onto the pin, and 20 s later the
        // daemon judged the return failed while the session ran on the pin.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        let (_handle, mut targets, _sessions) = rebuilt_on(&pinned, &sessions, PIN).await;

        no_further_move(&pinned, &mut targets, Duration::from_secs(20 * 60)).await;
        assert_eq!(pinned.reported(), vec![true, false], "no notice on the pin");
        assert_eq!(pinned.circuit().await, PIN);
    }

    #[tokio::test(start_paused = true)]
    async fn a_swap_that_commits_then_a_rebuild_right_after_has_landed() {
        // The swap onto the pin commits, then the exit reassigns the tunnel
        // address and the tunnel is rebuilt on the same exit.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        sessions.publish(PIN.0, PIN.1);
        let (_handle, mut targets, _sessions) = rebuilt_on(&pinned, &sessions, PIN).await;

        no_further_move(&pinned, &mut targets, Duration::from_secs(20 * 60)).await;
        assert_eq!(pinned.reported(), vec![true, false], "no notice on the pin");
    }

    #[tokio::test(start_paused = true)]
    async fn a_return_whose_rebuild_lands_outside_the_pin_is_taken_back() {
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        return_dispatched(&pinned, &mut targets).await;
        let (_handle, _targets, _sessions) = rebuilt_on(&pinned, &sessions, FALLBACK).await;
        tokio::time::sleep(RETURN_LAND_WAIT + Duration::from_secs(1)).await;

        assert_eq!(pinned.reported(), vec![true, false, true]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_two_hop_return_whose_entry_swap_fails_is_taken_back() {
        // The pinned entry was withdrawn and the fallback kept the same exit
        // behind another entry: the exit alone cannot tell the return landed.
        let pin = ([1; 16], [2; 16]);
        let (handle, mut targets, sessions) = tunnel_on(pin);
        let pinned = PinnedLoop::start_two_hop(handle).await;
        assert_eq!(pinned.circuit().await, pin);
        pinned.withdraw(&[1]).await;
        let fallback = dialled_circuit(&mut targets, Duration::from_secs(5))
            .await
            .expect("the withdrawn entry is left");
        assert_eq!(fallback.1, pin.1, "the fallback keeps the pinned exit");
        sessions.publish(fallback.0, fallback.1);

        pinned.undrain();
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(4 * 60)).await,
            Some(pin)
        );
        tokio::time::sleep(RETURN_LAND_WAIT + Duration::from_secs(1)).await;

        assert_eq!(pinned.reported(), vec![true, false, true]);
        assert_eq!(pinned.circuit().await, fallback);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_return_that_landed_the_next_drain_reads_at_30_s_and_holds_60_s() {
        // Real exit, 2026-12-01: every return judged failed doubled the hold
        // (120, 240, 480, then 960 s), and the next episode inherited it.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        return_dispatched(&pinned, &mut targets).await;
        let (_handle, mut targets, sessions) = rebuilt_on(&pinned, &sessions, PIN).await;
        tokio::time::sleep(warren_pin_return::FLAP_WINDOW + Duration::from_secs(1)).await;

        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let left = tokio::time::Instant::now();
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            left.elapsed() <= Duration::from_secs(36),
            "the first re-read is 30 s +/-20 % after leaving, came after {:?}",
            left.elapsed()
        );
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(130)).await,
            Some(PIN),
            "a 60 s hold, not a doubled one"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnect_off_the_pin_announces_no_return_while_the_pin_is_withdrawn() {
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;

        pinned.secured_tx.send_replace(false);
        sessions.torn_down();
        let reads = pinned.rereads();
        no_further_move(&pinned, &mut targets, Duration::from_secs(10 * 60)).await;
        assert_eq!(pinned.rereads(), reads, "no re-read while disconnected");
        assert_eq!(pinned.reported().last(), Some(&true), "still off the pin");

        pinned.secured_tx.send_replace(true);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(pinned.rereads(), reads + 1, "one read at connect");
        assert_eq!(
            pinned.circuit().await,
            FALLBACK,
            "the connect stays off the withdrawn pin"
        );
        assert_eq!(pinned.reported(), vec![true]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnect_during_a_hold_returns_nowhere_on_a_roster_it_did_not_read() {
        // Real exit, 2026-12-01: in a hold on a roster that showed the pin
        // servable, the pin was drained again; the disconnect then moved the
        // circuit to the pin and logged it back, on a roster nobody re-read.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        pinned.withdraw_unread(&[2]);

        pinned.secured_tx.send_replace(false);
        sessions.torn_down();
        tokio::time::sleep(Duration::from_secs(5 * 60)).await;
        assert_eq!(
            pinned.circuit().await,
            FALLBACK,
            "no return on a roster not read since"
        );

        pinned.secured_tx.send_replace(true);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            pinned.circuit().await,
            FALLBACK,
            "the read at connect sees the pin withdrawn"
        );
        assert_eq!(pinned.reported(), vec![true]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnect_during_the_hold_ends_it_and_moves_nothing_until_a_connect() {
        // Bench 2026-12-02 (scenario dischold): the user disconnected 11 s
        // into the hold. While Disconnected the daemon still said the
        // fallback stopped carrying traffic, re-read the roster, logged the
        // circuit changed and "reconnecting", went back on the pin and
        // dropped the fallback flag, all with no connect asked for.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(11)).await;
        let reads = pinned.rereads();
        let reconnects = pinned.reconnects();

        pinned.secured_tx.send_replace(false);
        tokio::time::sleep(Duration::from_millis(80)).await;
        sessions.torn_down();
        tokio::time::sleep(Duration::from_secs(2 * 60)).await;

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_millis(10)).await,
            None,
            "nothing is dialled for a user who disconnected"
        );
        assert_eq!(pinned.reconnects(), reconnects, "no reconnect is asked for");
        assert_eq!(pinned.rereads(), reads, "no roster read while disconnected");
        assert_eq!(pinned.circuit().await, FALLBACK);
        assert_eq!(pinned.reported(), vec![true]);

        // A connect decides on one read, as a fresh one does: the pin serves.
        // The connect dials the fallback the circuit holds, which comes up in
        // a quarter of a second on the bench, before the pass decides.
        let (_handle, mut targets, _sessions) = rebuilt_on(&pinned, &sessions, FALLBACK).await;
        pinned.secured_tx.send_replace(true);
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(5)).await,
            Some(PIN),
            "the connect goes to the pin the roster serves, not into a new hold"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_pass_during_a_brief_redial_of_the_fallback_keeps_the_hold() {
        // A Wi-Fi roam makes the fallback's supervisor redial for a second; a
        // pass that lands then (a settings edit here) must not take that for
        // a dead fallback: only two misses five seconds apart do.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;

        sessions.redialling();
        pinned._settings_tx.send_modify(|_| {});
        tokio::time::sleep(Duration::from_secs(1)).await;
        sessions.publish(FALLBACK.0, FALLBACK.1);

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(30)).await,
            None,
            "the hold outlives a one-second redial"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_that_answers_late_with_the_list_held_still_ends_the_hold() {
        // A 304 that lands after the 2 s a pass waits swaps nothing, so no
        // swap wakes the directory: its answer must, or a client whose reads
        // take more than 2 s never returns to its pin.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        pinned
            .slow_unchanged
            .store(true, std::sync::atomic::Ordering::SeqCst);

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(5 * 60)).await,
            Some(PIN),
            "the late answer says the pin still serves"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_fallback_whose_session_dies_during_the_hold_gives_way_to_the_pin() {
        // A hold keeps a fallback only while it carries traffic. The tunnel
        // stays Connected while its supervisor redials a dead fallback, so
        // the published session, not the gate, says whether it carries any.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let held = tokio::time::Instant::now();

        sessions.redialling();

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(30)).await,
            Some(PIN),
            "the return does not wait out the hold for a fallback that is down"
        );
        assert!(held.elapsed() < warren_pin_return::RETURN_HOLD);
    }

    #[tokio::test(start_paused = true)]
    async fn a_fallback_that_dies_during_the_hold_gives_way_to_the_pin_on_the_roster_held() {
        // Bench 2026-12-02 (scenario fbmid): the pin came back and the hold
        // began; the fallback exit died 3 s later. The tunnel carried nothing,
        // so the re-read went nowhere and the pass waited it out, then decided
        // nothing on the roster it held, which already said the pin served:
        // 35 s without egress, ended by the updater's own retry.
        let (pinned, _handle, mut targets, sessions) = connected_on_the_pin().await;
        leave_the_pin(&pinned, &mut targets, &sessions).await;
        let reads = pinned.rereads();
        pinned.undrain();
        while pinned.rereads() == reads {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        pinned
            .unreachable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let lost = tokio::time::Instant::now();

        sessions.redialling();

        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_secs(30)).await,
            Some(PIN),
            "the pin is dialled on the roster held"
        );
        assert!(
            lost.elapsed() <= HOLD_SESSION_CHECK * 2 + Duration::from_secs(1),
            "dialled {:?} after the fallback died; no re-read gates it",
            lost.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_custom_exit_carrying_the_tunnel_is_never_moved_by_the_pin_pacing() {
        // The custom exit's tunnel registers a migrate handle like any
        // multi-hop tunnel: a move onto a directory circuit would take it off
        // the exit the user set.
        let (handle, mut targets, _sessions) = tunnel_on(([0xCC; 16], [0xCC; 16]));
        let pinned = PinnedLoop::start(true, Some(handle), true).await;

        pinned.drain().await;
        pinned.undrain();

        no_further_move(&pinned, &mut targets, Duration::from_secs(10 * 60)).await;
        assert_eq!(pinned.reported(), Vec::<bool>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn a_return_while_the_tunnel_is_not_connected_rebuilds() {
        let (handle, mut targets, _sessions) = Handle::for_test(false);
        let pinned = PinnedLoop::start(true, Some(handle), false).await;
        pinned.drain().await;
        assert_eq!(pinned.reconnects(), 1, "leaving while connecting rebuilds");

        pinned.undrain();

        assert!(circuit_exit_within(&pinned.generator, PIN.1, Duration::from_secs(4 * 60)).await);
        assert_eq!(pinned.reconnects(), 2, "so does returning");
        assert_eq!(
            dialled_circuit(&mut targets, Duration::from_millis(10)).await,
            None
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnected_client_rereads_nothing_and_decides_on_one_read_at_connect() {
        // A disconnected client fetching the list from its own address every
        // minute or two would tell the API which country it pinned.
        let pinned = PinnedLoop::start(false, None, false).await;
        pinned.drain().await;
        let after_drain = pinned.rereads();

        tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        assert_eq!(
            pinned.rereads(),
            after_drain,
            "no re-read while disconnected"
        );

        pinned.secured_tx.send_replace(true);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(pinned.rereads(), after_drain + 1, "one read at connect");
    }

    #[tokio::test(start_paused = true)]
    async fn a_custom_exit_carrying_the_tunnel_shows_no_pin_notice() {
        let pinned = PinnedLoop::start(true, None, true).await;

        pinned.drain().await;
        tokio::time::sleep(Duration::from_secs(5)).await;

        assert_eq!(pinned.reported(), Vec::<bool>::new());
    }

    #[test]
    fn a_fallback_is_held_only_while_it_carries_traffic() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 1, 100),
            node(&op, 2, "ee", 2, 100),
            node(&op, 3, "lv", 3, 100),
        ]);
        let two_hop = assemble(&d, 0, 2, true, true).expect("is -> lv");
        let settings = pinned(true, "", "ee");

        assert!(fallback_worth_holding(
            &d,
            &settings,
            &two_hop,
            &[],
            &[],
            true
        ));
        assert!(
            !fallback_worth_holding(&d, &settings, &two_hop, &[], &[], false),
            "a tunnel with no session up carries nothing"
        );
        assert!(
            !fallback_worth_holding(&d, &settings, &two_hop, &[], &[[1; 16]], true),
            "nor does an entry that refused"
        );
    }

    #[test]
    fn a_fallback_whose_entry_refused_is_not_kept_while_the_pin_is_withdrawn() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 1, 100),
            node(&op, 2, "ee", 2, 100),
            node(&op, 3, "lv", 3, 100),
            node(&op, 4, "fi", 4, 100),
        ]);
        let current = assemble(&d, 0, 2, true, true).expect("is -> lv");

        let moved = select_circuit_for_pass(
            &d,
            &pinned(true, "", "ee"),
            Some(&current),
            &[[2; 16]],
            &[[2; 16]],
            &[[1; 16]],
            &[],
            eu_locality(),
            None,
            &RttCache::new(),
            0,
        );

        assert!(moved.is_some(), "the refusing entry is not kept");
    }

    #[tokio::test]
    async fn the_updater_answers_a_refusal_without_touching_the_exit_or_the_drain_set() {
        // The real updater loop, seeded like a daemon boot, from a queued
        // refusal to the circuit it hands the tunnel. The countries are ones
        // no timezone maps to a home country, so the host's own timezone
        // cannot shape the pick. The empty API base forms no URL, so every
        // refresh fails at once without reaching the network, and every pass
        // selects from the seeded directory.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 0, 100),
            node(&op, 2, "ee", 0, 100),
            node(&op, 3, "lv", 0, 50),
            node(&op, 4, "lt", 0, 40),
        ]);
        let two_hop = assemble(&d, 0, 1, true, true).expect("is -> ee");
        let one_hop = assemble(&d, 1, 1, true, true).expect("ee");

        for (enabled, current, expected) in [
            (true, &two_hop, Moved::Entry),
            (false, &one_hop, Moved::Nothing),
        ] {
            let generator = generator_on(current);
            let (settings_tx, settings_rx) =
                tokio::sync::watch::channel(multi_hop_settings(enabled));
            let (drain_tx, drain_rx) = tokio::sync::mpsc::unbounded_channel();
            spawn(UpdaterConfig {
                api_url: String::new(),
                server_pins: Vec::new(),
                root_mode: RootPinMode::InsecureTofu,
                settings_rx,
                parameters_generator: generator.clone(),
                request_reconnect: std::sync::Arc::new(|| {}),
                on_maintenance_migration: None,
                settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
                online_edge_rx: None,
                drain_migration_rx: Some(drain_rx),
                roster_changed_rx: None,
                roster_answered_rx: None,
                on_pin_fallback: None,
                secured_rx: None,
                boot_seed: Some(BootSeed {
                    directory: d.clone(),
                    identities: Default::default(),
                    circuit: Some(current.clone()),
                    stale: false,
                }),
            });

            request_drain_migration(
                Some(&drain_tx),
                DrainPassCause::EntryRefused(current.relay.relay_id),
            )
            .await;

            assert!(
                generator.warren_drained_exits_snapshot().await.is_empty(),
                "multi-hop {enabled}: a refusal must never reach the drained-exit set"
            );
            let handed = generator
                .warren_multi_hop()
                .await
                .expect("the circuit handed to the tunnel");
            assert_eq!(moved(current, &handed), expected, "multi-hop {enabled}");
            drop(settings_tx);
        }
    }

    #[tokio::test]
    async fn a_pass_a_refusal_woke_still_reconnects_for_a_settings_change() {
        // The user moved the exit while a refusal was queued, and the refusal
        // woke the pass that picked the change up. The refusal hook stays on
        // the supervisor's backoff when its pass migrates nothing, so the pass
        // must reconnect onto the new circuit itself. A drain reactor
        // escalates the rebuild on that same answer, so for it the pass must
        // not.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "is", 0, 100),
            node(&op, 2, "ee", 0, 100),
            node(&op, 3, "lv", 0, 50),
            node(&op, 4, "lt", 0, 40),
        ]);
        let two_hop = assemble(&d, 0, 1, true, true).expect("is -> ee");

        for (waiting, cause, expected_reconnects) in [
            (
                "the refusal hook",
                DrainPassCause::EntryRefused(two_hop.relay.relay_id),
                1,
            ),
            ("a drain reactor", DrainPassCause::ExitDrained, 0),
        ] {
            let reconnects = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let counted = reconnects.clone();
            let (settings_tx, settings_rx) = tokio::sync::watch::channel(multi_hop_settings(true));
            let (drain_tx, drain_rx) = tokio::sync::mpsc::unbounded_channel();
            spawn(UpdaterConfig {
                api_url: String::new(),
                server_pins: Vec::new(),
                root_mode: RootPinMode::InsecureTofu,
                settings_rx,
                parameters_generator: generator_on(&two_hop),
                request_reconnect: std::sync::Arc::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                on_maintenance_migration: None,
                settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
                online_edge_rx: None,
                drain_migration_rx: Some(drain_rx),
                roster_changed_rx: None,
                roster_answered_rx: None,
                on_pin_fallback: None,
                secured_rx: None,
                boot_seed: Some(BootSeed {
                    directory: d.clone(),
                    identities: Default::default(),
                    circuit: Some(two_hop.clone()),
                    stale: false,
                }),
            });
            // Let the boot pass and the first timer tick (due at once) settle
            // on the seeded circuit, so the only thing left to wake the
            // updater is the request below. The updater shares this
            // single-threaded runtime: each yield lets it run until it parks.
            // A drain reactor waited on the earlier pass, which must not
            // outlive it.
            request_drain_migration(Some(&drain_tx), DrainPassCause::ExitDrained).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            assert_eq!(reconnects.load(std::sync::atomic::Ordering::SeqCst), 0);

            // A settings edit the updater has not been woken for yet.
            settings_tx.send_if_modified(|settings| {
                settings.exit_country = "lv".to_owned();
                false
            });
            request_drain_migration(Some(&drain_tx), cause).await;

            assert_eq!(
                reconnects.load(std::sync::atomic::Ordering::SeqCst),
                expected_reconnects,
                "{waiting} waiting on the pass"
            );
        }
    }

    #[tokio::test]
    async fn a_drain_pass_keeps_the_session_only_when_no_other_exit_can_serve() {
        // The cause matrix of a drain on a one-hop circuit. Any other live
        // exit is reached by a rebuild when no live tunnel can move gap-free
        // (no migrate handle is registered here), even outside a location
        // pinned to the draining node's country: staying would redial a node
        // that refuses until it restarts, with the kill switch walling the
        // host meanwhile (2026-12-01). Only when every exit is drained is
        // there nowhere to go. The updater itself never reconnects: the
        // reactor waiting on the pass owns that.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "is", 0, 100), node(&op, 2, "ee", 0, 100)]);
        let on_is = assemble(&d, 0, 0, true, true).expect("is");

        for (exit_country, other_drained, expected) in [
            ("is", false, WarrenDrainPass::Rebuild),
            ("", false, WarrenDrainPass::Rebuild),
            ("is", true, WarrenDrainPass::Stay),
        ] {
            let reconnects = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let counted = reconnects.clone();
            let generator = generator_on(&on_is);
            let settings = mullvad_types::settings::WarrenMultiHopSettings {
                exit_country: exit_country.to_owned(),
                ..multi_hop_settings(false)
            };
            let (settings_tx, settings_rx) = tokio::sync::watch::channel(settings);
            let (drain_tx, drain_rx) = tokio::sync::mpsc::unbounded_channel();
            spawn(UpdaterConfig {
                api_url: String::new(),
                server_pins: Vec::new(),
                root_mode: RootPinMode::InsecureTofu,
                settings_rx,
                parameters_generator: generator.clone(),
                request_reconnect: std::sync::Arc::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                on_maintenance_migration: None,
                settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
                online_edge_rx: None,
                drain_migration_rx: Some(drain_rx),
                roster_changed_rx: None,
                roster_answered_rx: None,
                on_pin_fallback: None,
                secured_rx: None,
                boot_seed: Some(BootSeed {
                    directory: d.clone(),
                    identities: Default::default(),
                    circuit: Some(on_is.clone()),
                    stale: false,
                }),
            });
            // Let the boot pass and the first timer tick settle before the
            // drain, as in `a_pass_a_refusal_woke_still_reconnects_...`.
            request_drain_migration(Some(&drain_tx), DrainPassCause::ExitDrained).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            generator
                .record_warren_drained_exit(*on_is.exit.exit_id.as_bytes())
                .await;
            if other_drained {
                generator.record_warren_drained_exit([2; 16]).await;
            }

            let outcome =
                request_drain_migration(Some(&drain_tx), DrainPassCause::ExitDrained).await;

            assert_eq!(
                outcome, expected,
                "exit country {exit_country:?}, other exit drained: {other_drained}"
            );
            assert_eq!(reconnects.load(std::sync::atomic::Ordering::SeqCst), 0);
            drop(settings_tx);
        }
    }

    #[tokio::test]
    async fn a_floor_refusal_moves_an_automatic_circuit_and_leaves_a_custom_exit_in_place() {
        // The tunnel hands the daemon an exit the engine refused below the
        // seal floor through the drain path. IS offers the classical seal
        // alone, and the session still dials it when the quantum-resistant
        // setting turned on before the updater's next pass. An automatic
        // circuit moves to EE and the tunnel redials it; a custom exit is
        // never replaced, so the pass answers that nothing else serves and the
        // tunnel names the reason.
        let op = op_key();
        let d = dir(vec![
            classical_node(&op, 1, "is", 0, 100),
            node(&op, 2, "ee", 0, 100),
        ]);
        let on_is = assemble(&d, 0, 0, true, true).expect("is");

        for (custom_exit, expected) in [
            (false, WarrenDrainPass::Rebuild),
            (true, WarrenDrainPass::Stay),
        ] {
            let generator = generator_on(&on_is);
            let mut options = mullvad_types::settings::Settings::default().tunnel_options;
            options.wireguard.quantum_resistant =
                mullvad_types::wireguard::QuantumResistantState::Off;
            generator.set_tunnel_options(&options).await;
            if custom_exit {
                generator
                    .set_warren_custom_exit(mullvad_types::settings::WarrenCustomExitSettings {
                        enabled: true,
                        endpoint: "203.0.113.5:443".to_owned(),
                        pubkey_hex: "aa".repeat(32),
                        x25519_multihop_pubkey_hex: "bb".repeat(32),
                        exit_id_hex: "cc".repeat(16),
                        cover_domain: None,
                        label: String::new(),
                        exit_string: String::new(),
                    })
                    .await;
            }
            let (settings_tx, settings_rx) = tokio::sync::watch::channel(multi_hop_settings(false));
            let (drain_tx, drain_rx) = tokio::sync::mpsc::unbounded_channel();
            generator
                .set_warren_drain_migration_tx(Some(drain_tx.clone()))
                .await;
            spawn(UpdaterConfig {
                api_url: String::new(),
                server_pins: Vec::new(),
                root_mode: RootPinMode::InsecureTofu,
                settings_rx,
                parameters_generator: generator.clone(),
                request_reconnect: std::sync::Arc::new(|| {}),
                on_maintenance_migration: None,
                settings_dir: std::path::PathBuf::from("/nonexistent/warren-updater-test"),
                online_edge_rx: None,
                drain_migration_rx: Some(drain_rx),
                roster_changed_rx: None,
                roster_answered_rx: None,
                on_pin_fallback: None,
                secured_rx: None,
                boot_seed: Some(BootSeed {
                    directory: d.clone(),
                    identities: Default::default(),
                    circuit: Some(on_is.clone()),
                    stale: false,
                }),
            });
            // Let the boot pass and the first timer tick settle on IS, which
            // the classical floor still accepts.
            request_drain_migration(Some(&drain_tx), DrainPassCause::ExitDrained).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            options.wireguard.quantum_resistant =
                mullvad_types::wireguard::QuantumResistantState::On;
            generator.set_tunnel_options(&options).await;

            let pass = generator.migrate_off_drained_exit([1; 16]).await;

            assert_eq!(pass, expected, "custom exit: {custom_exit}");
            if !custom_exit {
                assert!(
                    circuit_exit_within(&generator, [2; 16], Duration::from_secs(1)).await,
                    "the redial goes to the exit at the floor"
                );
            }
            drop(settings_tx);
        }
    }

    #[test]
    fn root_pin_mode_fails_closed_when_unconfigured() {
        // No env, no baked pin → Unconfigured (fail closed), NOT TOFU.
        assert_eq!(root_pin_mode_from(None, &[]), RootPinMode::Unconfigured);
        // Whitespace / garbage env with no usable pin → Unconfigured.
        assert_eq!(
            root_pin_mode_from(Some("   "), &[]),
            RootPinMode::Unconfigured
        );
        assert_eq!(
            root_pin_mode_from(Some(",, ,"), &[]),
            RootPinMode::Unconfigured
        );
    }

    #[test]
    fn each_build_bakes_its_own_environments_root_and_prod_refuses_multi_hop() {
        use warren_product_env::ProductEnv;

        assert_eq!(
            root_pin_mode_from(None, baked_root_pins(ProductEnv::Prod)),
            RootPinMode::Unconfigured,
            "prod has no root yet: multi-hop is refused, never trusted on first use"
        );
        for env in [ProductEnv::Beta, ProductEnv::Staging] {
            let expected = env
                .contract_environment()
                .multihop_root_pubkeys_hex()
                .expect("provisioned")
                .iter()
                .map(|pin| (*pin).to_owned())
                .collect();
            assert_eq!(
                root_pin_mode_from(None, baked_root_pins(env)),
                RootPinMode::Pinned(expected),
                "{}",
                env.name()
            );
        }
    }

    #[test]
    fn root_pin_mode_tofu_requires_explicit_sentinel() {
        assert_eq!(
            root_pin_mode_from(Some("INSECURE_TOFU"), &[]),
            RootPinMode::InsecureTofu
        );
        assert_eq!(
            root_pin_mode_from(Some("insecure_tofu"), &["baked_ignored"]),
            RootPinMode::InsecureTofu
        );
    }

    #[test]
    fn root_pin_mode_env_overrides_baked_and_supports_rotation() {
        assert_eq!(
            root_pin_mode_from(Some("aa,bb"), &["cc"]),
            RootPinMode::Pinned(vec!["aa".to_owned(), "bb".to_owned()])
        );
        // Baked used only when env is absent.
        assert_eq!(
            root_pin_mode_from(None, &["cc"]),
            RootPinMode::Pinned(vec!["cc".to_owned()])
        );
    }

    #[test]
    fn two_hop_keeps_current_circuit_when_still_valid() {
        let op = op_key();
        // Several valid (entry,exit) pairs so a re-randomize would likely
        // pick a DIFFERENT circuit on each call.
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "se", 0, 100),
            node(&op, 4, "us", 0, 100),
        ]);
        let first = pick_two_hop_circuit(
            &d,
            "",
            "",
            true,
            true,
            None,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        let first_id = circuit_identity(&first);
        // 50 sticky picks with the current circuit fed back in must all keep
        // the SAME circuit (no churn), despite multiple valid alternatives.
        let mut cur = first;
        for _ in 0..50 {
            let next = pick_two_hop_circuit(
                &d,
                "",
                "",
                true,
                true,
                Some(&cur),
                &[],
                ClientLocality::default(),
                None,
                0,
            )
            .expect("circuit");
            assert_eq!(circuit_identity(&next), first_id, "circuit must stick");
            cur = next;
        }
    }

    #[test]
    fn two_hop_repicks_when_exit_country_pins_a_different_circuit() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "sg", 0, 100),
        ]);
        // Current circuit exits via DE.
        let de_idx = 1usize;
        let fr_idx = 0usize;
        let current = assemble(&d, fr_idx, de_idx, true, true).unwrap();
        // User pins exit to SG → the DE-exit circuit is no longer valid, so
        // the sticky pick must move to an SG-exit circuit deterministically.
        let picked = pick_two_hop_circuit(
            &d,
            "",
            "sg",
            true,
            true,
            Some(&current),
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("sg circuit");
        assert_eq!(
            picked.exit.exit_id.as_bytes(),
            d.nodes[2].exit.exit_id.as_bytes()
        );
    }

    #[test]
    fn two_hop_repicks_when_current_node_left_directory() {
        let op = op_key();
        let d_before = dir(vec![node(&op, 1, "fr", 0, 100), node(&op, 2, "de", 0, 100)]);
        let current = pick_two_hop_circuit(
            &d_before,
            "",
            "",
            true,
            true,
            None,
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        // New directory no longer contains the current exit node; a fresh
        // pick must still produce a valid circuit (never keep a stale node).
        let d_after = dir(vec![node(&op, 1, "fr", 0, 100), node(&op, 3, "se", 0, 100)]);
        let picked = pick_two_hop_circuit(
            &d_after,
            "",
            "",
            true,
            true,
            Some(&current),
            &[],
            ClientLocality::default(),
            None,
            0,
        )
        .expect("circuit");
        let (r, x) = circuit_identity(&picked);
        assert!(relay_index(&d_after, &r).is_some());
        assert!(exit_index(&d_after, &x).is_some());
    }

    #[test]
    fn one_hop_keeps_current_node_when_still_present() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "fr", 0, 100),
            node(&op, 2, "de", 0, 100),
            node(&op, 3, "se", 0, 100),
        ]);
        let first = pick_one_hop_circuit(&d, "", true, true, None, &[], &[]).expect("circuit");
        let first_id = circuit_identity(&first);
        let mut cur = first;
        for _ in 0..50 {
            let next =
                pick_one_hop_circuit(&d, "", true, true, Some(&cur), &[], &[]).expect("circuit");
            assert_eq!(circuit_identity(&next), first_id, "1-hop node must stick");
            cur = next;
        }
    }

    #[test]
    fn one_hop_selection_is_deterministic_across_calls() {
        // Regression (reconnect loop): when the exit-country hint is empty
        // every node is a candidate. The fallback picker MUST be
        // deterministic so re-evaluating the same directory yields the SAME
        // circuit - a non-deterministic pick churned the tunnel (DE↔SG) on
        // every updater poll and blocked all traffic. Independent of the
        // stickiness path (current = None here), so it guards the fallback
        // itself.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 0, 100), node(&op, 2, "sg", 0, 100)]);
        let first =
            circuit_identity(&select_one_hop_circuit(&d, "", true, true, &[]).expect("circuit"));
        for _ in 0..50 {
            let again = circuit_identity(
                &select_one_hop_circuit(&d, "", true, true, &[]).expect("circuit"),
            );
            assert_eq!(
                first, again,
                "1-hop fallback selection must be stable across calls (no churn)"
            );
        }
    }

    /// The shared crate's `exit_pick.json` vector. warren-discovery-core
    /// replays it against `pick_exit` / `pick_entry`; these two tests replay
    /// it through the daemon's OWN selection path (the candidate projection,
    /// the pair partition, the path-aware ranking with no signal), so "the
    /// shared rule" and "what the production daemon dials" cannot drift
    /// apart without one of the two readers going red.
    fn exit_pick_fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../warren-contract/warren-discovery/tests/fixtures/exit_pick.json"
        ))
        .expect("exit_pick.json must parse")
    }

    fn id16(hex_id: &str) -> [u8; 16] {
        hex::decode(hex_id)
            .expect("fixture ids are hex")
            .try_into()
            .expect("fixture ids are 16 bytes")
    }

    #[test]
    fn exit_vectors_replay_through_the_one_hop_selection() {
        let op = op_key();
        let fixture = exit_pick_fixture();
        let cases = fixture["exit"].as_array().expect("exit section");
        assert!(cases.len() >= 8, "the exit section must keep its cases");
        for case in cases {
            let name = case["name"].as_str().expect("case name");
            // The tag numbers the node (endpoint, pubkeys, relay id) while the
            // exit id comes from the vector, so a full-tie case with duplicate
            // exit ids is still told apart by the relay id of the pick.
            let nodes: Vec<NodeEntry> = case["candidates"]
                .as_array()
                .expect("candidates")
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let tag = u8::try_from(i + 1).expect("small fixtures");
                    let mut n = node(&op, tag, "de", 0, c["weight"].as_u64().expect("weight"));
                    n.exit.exit_id = ExitId::from_bytes(id16(c["exit_id"].as_str().expect("id")));
                    n
                })
                .collect();
            let d = dir(nodes);
            let picked =
                select_one_hop_circuit(&d, "", true, true, &[]).map(|cfg| cfg.relay.relay_id);
            let expected = case["expected"]
                .as_u64()
                .map(|i| d.nodes[usize::try_from(i).expect("index")].relay.relay_id);
            assert_eq!(
                picked, expected,
                "exit vector `{name}` diverged from the daemon's 1-hop pick"
            );
        }
    }

    #[test]
    fn entry_vectors_replay_through_the_pair_ranking() {
        let op = op_key();
        let fixture = exit_pick_fixture();
        let cases = fixture["entry"].as_array().expect("entry section");
        assert!(cases.len() >= 14, "the entry section must keep its cases");
        for case in cases {
            let name = case["name"].as_str().expect("case name");
            let client_continent: Option<Continent> =
                serde_json::from_value(case["client_continent"].clone())
                    .expect("continent spelling");
            let mut nodes: Vec<NodeEntry> = case["candidates"]
                .as_array()
                .expect("candidates")
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let tag = u8::try_from(i + 1).expect("small fixtures");
                    let country = c["country"].as_str().expect("country");
                    let mut n = node(&op, tag, country, 0, c["weight"].as_u64().expect("weight"));
                    n.relay.relay_id = id16(c["node_id"].as_str().expect("id"));
                    n
                })
                .collect();
            // The exit every candidate fronts: weight 1, so the pair product
            // the ranking scores is the entry's own weight.
            let exit_idx = nodes.len();
            nodes.push(node(&op, 0xF0, "zz", 0, 1));
            let d = dir(nodes);
            let pairs: Vec<(usize, usize)> = (0..exit_idx).map(|i| (i, exit_idx)).collect();
            let picked =
                pick_pair_path_aware(&d, &pairs, client_continent, None, &RttCache::new(), 0);
            let expected = case["expected"]
                .as_u64()
                .map(|i| (usize::try_from(i).expect("index"), exit_idx));
            assert_eq!(
                picked, expected,
                "entry vector `{name}` diverged from the daemon's pair ranking"
            );
        }
    }

    #[test]
    fn assemble_out_of_range_is_none_not_panic() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "fr", 0, 100)]);
        assert!(assemble(&d, 0, 9, true, true).is_none());
        assert!(assemble(&d, 9, 0, true, true).is_none());
    }

    #[tokio::test]
    async fn drain_request_without_updater_keeps_the_session() {
        assert_eq!(
            request_drain_migration(None, DrainPassCause::ExitDrained).await,
            WarrenDrainPass::Stay
        );
    }

    #[tokio::test]
    async fn drain_request_propagates_the_updaters_answer() {
        let outcomes = [
            WarrenDrainPass::Migrating,
            WarrenDrainPass::Rebuild,
            WarrenDrainPass::Stay,
        ];
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let updater = tokio::spawn(async move {
            for outcome in outcomes {
                let request: DrainMigrationRequest = rx.recv().await.expect("request");
                request.reply.send(outcome).expect("reactor is waiting");
            }
        });
        for outcome in outcomes {
            assert_eq!(
                request_drain_migration(Some(&tx), DrainPassCause::ExitDrained).await,
                outcome,
                "the pass outcome must reach the caller unchanged"
            );
        }
        updater.await.expect("fake updater");
    }

    #[tokio::test]
    async fn drain_request_carries_the_refused_entry_relay_to_the_updater() {
        // The dial-refusal path must hand the refused entry relay to the
        // updater verbatim: only the updater holds the directory that maps
        // a relay id back to a node identity for the avoid-set.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let updater = tokio::spawn(async move {
            let request: DrainMigrationRequest = rx.recv().await.expect("request");
            assert_eq!(request.cause, DrainPassCause::EntryRefused([0xAB; 16]));
            request
                .reply
                .send(WarrenDrainPass::Migrating)
                .expect("caller is waiting");
        });
        assert_eq!(
            request_drain_migration(Some(&tx), DrainPassCause::EntryRefused([0xAB; 16])).await,
            WarrenDrainPass::Migrating
        );
        updater.await.expect("fake updater");
    }

    #[tokio::test]
    async fn drain_request_to_a_dead_updater_keeps_the_session() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<DrainMigrationRequest>();
        drop(rx);
        assert_eq!(
            request_drain_migration(Some(&tx), DrainPassCause::ExitDrained).await,
            WarrenDrainPass::Stay
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drain_request_times_out_instead_of_wedging_the_reactor() {
        // A wedged updater (never answers, never drops the reply sender)
        // must not pin the reactor past the reply ceiling. Paused time
        // auto-advances.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let wedged = tokio::spawn(async move {
            let request: DrainMigrationRequest = rx.recv().await.expect("request");
            tokio::time::sleep(Duration::from_secs(3600)).await;
            drop(request);
        });
        assert_eq!(
            request_drain_migration(Some(&tx), DrainPassCause::ExitDrained).await,
            WarrenDrainPass::Stay
        );
        wedged.abort();
    }

    #[test]
    fn entry_node_exit_id_resolves_only_known_relays() {
        // The avoid-set is keyed on node exit ids; a refused ENTRY arrives
        // as a relay id and must resolve to the same node's exit identity.
        // An unknown relay (stale circuit vs refreshed directory) must
        // resolve to None, never to some other node.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "fr", 0, 100), node(&op, 2, "de", 0, 100)]);
        let relay_id = d.nodes[1].relay.relay_id;
        assert_eq!(
            entry_node_exit_id(&d, relay_id),
            Some(*d.nodes[1].exit.exit_id.as_bytes())
        );
        assert_eq!(entry_node_exit_id(&d, [0xFF; 16]), None);
    }

    #[tokio::test]
    async fn drain_pass_outcome_reaches_every_waiting_reactor() {
        let (tx_a, rx_a) = tokio::sync::oneshot::channel();
        let (tx_b, rx_b) = tokio::sync::oneshot::channel();
        let mut pending = vec![
            PassWaiter {
                reply: tx_a,
                rebuilds: true,
            },
            PassWaiter {
                reply: tx_b,
                rebuilds: false,
            },
        ];
        settle_drain_replies(&mut pending, WarrenDrainPass::Migrating);
        assert!(pending.is_empty(), "the pass must consume every waiter");
        assert_eq!(rx_a.await, Ok(WarrenDrainPass::Migrating));
        assert_eq!(rx_b.await, Ok(WarrenDrainPass::Migrating));
    }

    #[test]
    fn a_rebuilder_that_stopped_waiting_leaves_the_reconnect_to_the_pass() {
        let waiter = |rebuilds: bool| {
            let (reply, answer) = tokio::sync::oneshot::channel();
            (PassWaiter { reply, rebuilds }, answer)
        };
        let (reactor, reactor_answer) = waiter(true);
        let (refusal, _refusal_answer) = waiter(false);
        let pending = vec![reactor, refusal];
        assert!(rebuilder_waiting(&pending));

        drop(reactor_answer);

        assert!(
            !rebuilder_waiting(&pending),
            "a reactor past its reply timeout rebuilds nothing"
        );
    }

    #[test]
    fn reconnect_fallback_defers_to_a_waiting_drain_reactor() {
        // A reactor-initiated pass that could not migrate must NOT also fire
        // the updater's own reconnect: the reactor escalates the rebuild on
        // its `Rebuild` reply, and two triggers would rebuild the tunnel twice.
        let fired = std::cell::Cell::new(0u32);
        let request_reconnect = || fired.set(fired.get() + 1);
        dispatch_reconnect_fallback(true, &request_reconnect);
        assert_eq!(fired.get(), 0, "reactor-initiated pass owns the fallback");
        dispatch_reconnect_fallback(false, &request_reconnect);
        assert_eq!(
            fired.get(),
            1,
            "an updater-initiated circuit change still reconnects itself"
        );
    }

    #[test]
    fn cold_start_cache_rejects_untrusted_bodies_fail_closed() {
        // The cold-start disk seed re-verifies the stored body through the
        // exact live-fetch trust path. A corrupt, empty, or unsigned file
        // must fail closed (no directory seeded) rather than be trusted.
        let server = ["00".repeat(32)];
        let root = ["11".repeat(32)];
        for bad in ["", "   ", "not json", "{}", r#"{"nodes":[]}"#] {
            assert!(
                verify_cached_directory(bad, &server, &root, 0).is_err(),
                "untrusted cache body {bad:?} must be rejected (fail-closed)"
            );
        }
    }

    /// Keys and pins for the signed-body cache tests below.
    fn minted_cache_body(expires_at: u64) -> (String, [String; 1], [String; 1]) {
        let root = SigningKey::from_bytes(&[0x01; 32]);
        let op = SigningKey::from_bytes(&[0x02; 32]);
        let server = SigningKey::from_bytes(&[0x03; 32]);
        let body = warren_discovery_core::test_helpers::mint_directory_json(
            &root, &op, &server, 7, 1_000, expires_at,
        );
        let server_pins = [hex::encode(server.verifying_key().as_bytes())];
        let root_pins = [hex::encode(root.verifying_key().as_bytes())];
        (body, server_pins, root_pins)
    }

    fn composite(class: &'static str, seed: u8) -> warren_discovery_core::suite_types::SigningKey {
        use warren_discovery_core::suite_types::{HolderSeed, KeyClass, KeyPurpose, SigAlg};
        warren_discovery_core::suite_types::SigningKey::derive(
            &HolderSeed::from_bytes([seed; 32]),
            KeyClass::new(class).unwrap(),
            SigAlg::ANCHOR,
            KeyPurpose::Objects,
        )
        .unwrap()
    }

    fn envelope_trust(
        key: &warren_discovery_core::suite_types::SigningKey,
    ) -> warren_discovery_core::EnvelopeTrust {
        use warren_discovery_core::suite_types::{
            AnchorKey, PolicyRow, SigAlg, SigPolicy, TrustAnchor,
        };
        warren_discovery_core::EnvelopeTrust {
            anchor: TrustAnchor::new(
                b"warren/test/anchor".to_vec(),
                1,
                vec![AnchorKey {
                    key: key.public_key().clone(),
                    purpose: key.purpose(),
                }],
            ),
            row: PolicyRow::new(
                SigPolicy::Hybrid,
                vec![SigAlg::ANCHOR],
                vec![SigAlg::ANCHOR],
                Vec::new(),
            )
            .unwrap(),
        }
    }

    #[test]
    fn a_cached_v3_body_is_verified_under_the_composite_anchors_only() {
        let (_, server_pins, root_pins) = minted_cache_body(100_000);
        let (root, operational, server) = (
            composite("root", 4),
            composite("operational", 5),
            composite("server", 6),
        );
        let body = warren_discovery_core::test_helpers::mint_directory_v3_json(
            &warren_discovery_core::test_helpers::DirectoryV3Signers {
                root: &root,
                operational: &operational,
                operational_legacy: &SigningKey::from_bytes(&[0x02; 32]),
                server: &server,
            },
            9,
            1_000,
            100_000,
        );
        let trust = DirectoryTrustV3 {
            server: envelope_trust(&server),
            root: envelope_trust(&root),
        };

        let (verified, _) =
            verify_pinned_directory_under(&body, &server_pins, &root_pins, Some(&trust))
                .expect("the /v3 copy verifies under its anchors");
        assert_eq!(verified.generation, 9);
        assert!(
            verify_pinned_directory_under(&body, &server_pins, &root_pins, None).is_err(),
            "a build without composite anchors trusts no /v3 copy"
        );
    }

    /// The server and root followers a build ships at `trust`, fresh: no
    /// `/v3` route seen yet.
    fn followers_at(
        trust: &DirectoryTrustV3,
    ) -> (&'static AnchorFollower, &'static AnchorFollower) {
        use warren_product_env::Anchor;
        use warren_product_env::followed::test_helpers::follower_trusting;
        (
            follower_trusting(Anchor::ServerKey, &trust.server, None),
            follower_trusting(Anchor::MultihopRoot, &trust.root, None),
        )
    }

    /// A stack serving `/v2` (generation 7, from [`minted_cache_body`]) and,
    /// when `v3` is set, `/v3` with that status and body, plus the followers
    /// a build holds for its composite anchors and the `/v3` copy a stack
    /// signed under them (generation 9).
    struct DualStack {
        server: mockito::ServerGuard,
        v2: mockito::Mock,
        server_pins: [String; 1],
        root_pins: [String; 1],
        followers: (&'static AnchorFollower, &'static AnchorFollower),
        /// The anchors the followers start from, for the cached-copy reads.
        trust: DirectoryTrustV3,
        signers: (
            warren_discovery_core::suite_types::SigningKey,
            warren_discovery_core::suite_types::SigningKey,
            warren_discovery_core::suite_types::SigningKey,
        ),
    }

    impl DualStack {
        async fn new() -> Self {
            let (v2, server_pins, root_pins) = minted_cache_body(100_000);
            let mut server = mockito::Server::new_async().await;
            let v2 = server
                .mock("GET", MULTIHOP_DIRECTORY_PATH_V2)
                .with_status(200)
                .with_body(v2)
                .create_async()
                .await;
            let signers = (
                composite("root", 4),
                composite("operational", 5),
                composite("server", 6),
            );
            let trust = DirectoryTrustV3 {
                server: envelope_trust(&signers.2),
                root: envelope_trust(&signers.0),
            };
            let followers = followers_at(&trust);
            Self {
                server,
                v2,
                server_pins,
                root_pins,
                followers,
                trust,
                signers,
            }
        }

        /// Whether `/v2` was read.
        async fn read_v2(&self) -> bool {
            self.v2.matched_async().await
        }

        fn v3_body(&self, server: &warren_discovery_core::suite_types::SigningKey) -> String {
            self.v3_body_expiring(server, 100_000)
        }

        fn v3_body_expiring(
            &self,
            server: &warren_discovery_core::suite_types::SigningKey,
            expires_at: u64,
        ) -> String {
            warren_discovery_core::test_helpers::mint_directory_v3_json(
                &warren_discovery_core::test_helpers::DirectoryV3Signers {
                    root: &self.signers.0,
                    operational: &self.signers.1,
                    operational_legacy: &SigningKey::from_bytes(&[0x02; 32]),
                    server,
                },
                9,
                1_000,
                expires_at,
            )
        }

        /// The `/v3` copy whose server envelope carries the signed
        /// key-exchange floor `min_tls_kx`.
        fn v3_body_with_tls_kx_floor(&self, min_tls_kx: &str) -> String {
            warren_discovery_core::test_helpers::mint_directory_v3_json_with_floor(
                &warren_discovery_core::test_helpers::DirectoryV3Signers {
                    root: &self.signers.0,
                    operational: &self.signers.1,
                    operational_legacy: &SigningKey::from_bytes(&[0x02; 32]),
                    server: &self.signers.2,
                },
                9,
                1_000,
                100_000,
                Some(&warren_discovery_core::ClientFloorV3 {
                    min_seal_suite: None,
                    min_tls_kx: Some(min_tls_kx.to_owned()),
                }),
            )
        }

        async fn serve_v3(&mut self, status: usize, body: String) -> mockito::Mock {
            self.server
                .mock("GET", MULTIHOP_DIRECTORY_PATH_V3)
                .with_status(status)
                .with_body(body)
                .create_async()
                .await
        }

        /// The generation the daemon's fetch reads at `now`, with or
        /// without the composite anchors.
        async fn read(&self, with_trust: bool, now: u64) -> Result<u64, Error> {
            self.read_above(with_trust, now, 0).await
        }

        /// [`Self::read`] by a loop that holds `highest_generation`, taken
        /// under the anchors the followers hold.
        async fn read_above(
            &self,
            with_trust: bool,
            now: u64,
            highest_generation: u64,
        ) -> Result<u64, Error> {
            let followers = with_trust.then_some(self.followers);
            let high_water = Floor::new(anchors_of(followers), highest_generation);
            self.read_under(with_trust, now, &high_water).await
        }

        /// [`Self::read`] by a loop that holds `high_water`.
        async fn read_under(
            &self,
            with_trust: bool,
            now: u64,
            high_water: &Floor,
        ) -> Result<u64, Error> {
            let fetched = fetch_verify_with_body(
                &reqwest::Client::new(),
                &self.server.url(),
                &self.server_pins,
                &self.root_pins,
                with_trust.then_some(self.followers),
                now,
                high_water,
                None,
            )
            .await?;
            match fetched {
                DirectoryFetch::Updated { dir, .. } => Ok(dir.generation),
                DirectoryFetch::NotModified => Err(Error::Status(304)),
            }
        }
    }

    #[tokio::test]
    async fn a_build_with_composite_anchors_reads_the_v3_directory() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body(&stack.signers.2);
        stack.serve_v3(200, body).await;

        assert_eq!(stack.read(true, 50_000).await.unwrap(), 9);
        assert!(
            warren_api::CompositeServer::process().required().is_some(),
            "the route KEM key is now held to the composite anchor's envelope"
        );
        assert!(!stack.read_v2().await);
        assert_eq!(
            stack.read(false, 50_000).await.unwrap(),
            7,
            "a build without composite anchors never asks /v3"
        );
    }

    /// The daemon's read of a `/v3` copy raises the floors every dial of the
    /// tunnel reads (`talpid-warren-tunnel` hands the same process holder to
    /// each supervisor it starts). Only the key-exchange floor is raised,
    /// which no exit of this crate's tests is below, so the process-wide
    /// raise disturbs no other test.
    #[tokio::test]
    async fn a_v3_directory_raising_the_key_exchange_floor_makes_the_next_dial_hybrid() {
        use warrenguard_transport::KxFloor;
        // The floor fields `talpid-warren-tunnel` gives the main session.
        let dial = || {
            talpid_warren_tunnel::app_routes::client_floor::session_floors(
                talpid_warren_tunnel::app_routes::seal_floor(true),
            )
            .at_dial()
            .tls_kx()
        };
        for (served, next_dial) in [("hybrid", KxFloor::Hybrid), ("classical", KxFloor::Hybrid)] {
            let mut stack = DualStack::new().await;
            let body = stack.v3_body_with_tls_kx_floor(served);
            stack.serve_v3(200, body).await;

            assert_eq!(stack.read(true, 50_000).await.unwrap(), 9);
            assert_eq!(dial(), next_dial, "after a directory serving {served}");
        }
    }

    /// The boot connect dials from the cached copy before the first live
    /// read, so the cached copy's signed floor applies to it. Same
    /// process-wide key-exchange raise as above, harmless to other tests.
    #[tokio::test]
    async fn a_cached_v3_directory_raises_the_floor_of_the_boot_dial() {
        use warrenguard_transport::KxFloor;
        let stack = DualStack::new().await;
        let body = stack.v3_body_with_tls_kx_floor("hybrid");
        let seed = boot_seed_under(
            Some(&body),
            &stack.server_pins,
            &stack.root_pins,
            Some(&stack.trust),
            &mullvad_types::settings::WarrenMultiHopSettings::default(),
            50_000,
        )
        .expect("the cached /v3 copy seeds the boot");
        assert_eq!(
            seed.directory
                .client_floor
                .and_then(|f| f.min_tls_kx)
                .as_deref(),
            Some("hybrid")
        );
        let boot_dial = talpid_warren_tunnel::app_routes::client_floor::session_floors(
            talpid_warren_tunnel::app_routes::seal_floor(true),
        )
        .at_dial();
        assert_eq!(boot_dial.tls_kx(), KxFloor::Hybrid);
    }

    #[tokio::test]
    async fn a_404_before_any_verified_v3_directory_falls_back_to_v2() {
        let mut stack = DualStack::new().await;
        stack.serve_v3(404, String::new()).await;

        assert_eq!(stack.read(true, 50_000).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn a_failing_v3_route_is_refused_and_never_reads_v2() {
        let mut stack = DualStack::new().await;
        stack.serve_v3(500, String::new()).await;

        assert!(matches!(
            stack.read(true, 50_000).await,
            Err(Error::V3Refused(Some(500)))
        ));
        assert!(!stack.read_v2().await, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn a_forged_v3_directory_is_refused_and_never_reads_v2() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body(&composite("server", 0x41));
        stack.serve_v3(200, body).await;

        assert!(matches!(
            stack.read(true, 50_000).await,
            Err(Error::V3Refused(None))
        ));
        assert!(!stack.read_v2().await, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn an_expired_v3_directory_is_refused_and_never_reads_v2() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body_expiring(&stack.signers.2, 40_000);
        stack.serve_v3(200, body).await;

        assert!(matches!(
            stack.read(true, 50_000).await,
            Err(Error::V3Refused(None))
        ));
        assert!(!stack.read_v2().await, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn a_v3_directory_older_than_the_one_held_is_refused_and_sets_no_mark() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body(&stack.signers.2);
        stack.serve_v3(200, body).await;

        // The copy is generation 9; the loop holds 10.
        assert!(matches!(
            stack.read_above(true, 50_000, 10).await,
            Err(Error::V3Refused(None))
        ));
        assert!(!stack.read_v2().await, "/v2 is read on a 404 alone");
        assert!(
            !stack.followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3),
            "a rolled-back copy is refused inside its verification, before any mark"
        );
    }

    /// The recovery from a compromised root: the high-water mark a copy of
    /// an inflated generation set under the retired root binds nothing once
    /// the root moved on.
    #[tokio::test]
    async fn a_v3_directory_is_taken_past_a_mark_set_under_a_retired_root() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body(&stack.signers.2);
        stack.serve_v3(200, body).await;
        let (server, root) = (
            stack.followers.0.generation(),
            stack.followers.1.generation(),
        );
        let retired = Floor::new(vec![server, root - 1], u64::MAX - 1);
        let held = Floor::new(vec![server, root], u64::MAX - 1);

        assert!(matches!(
            stack.read_under(true, 50_000, &held).await,
            Err(Error::V3Refused(None))
        ));
        assert_eq!(stack.read_under(true, 50_000, &retired).await.unwrap(), 9);
    }

    #[tokio::test]
    async fn a_404_after_a_verified_v3_directory_is_refused_and_never_reads_v2() {
        let mut stack = DualStack::new().await;
        let body = stack.v3_body(&stack.signers.2);
        let served = stack.serve_v3(200, body).await;
        assert_eq!(stack.read(true, 50_000).await.unwrap(), 9);
        served.remove_async().await;
        stack.serve_v3(404, String::new()).await;

        assert!(matches!(
            stack.read(true, 50_000).await,
            Err(Error::V3Refused(None))
        ));
        assert!(!stack.read_v2().await, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn a_v3_not_modified_answer_keeps_the_cached_directory() {
        let mut stack = DualStack::new().await;
        stack.serve_v3(304, String::new()).await;

        assert!(matches!(
            stack.read(true, 50_000).await,
            Err(Error::V3Refused(Some(304)))
        ));
    }

    /// The node identities a fetch hands on, `None` for no directory.
    fn fetched_identities(fetched: Result<DirectoryFetch, Error>) -> Option<NodeIdentities> {
        match fetched {
            Ok(DirectoryFetch::Updated { identities, .. }) => Some(identities),
            Ok(DirectoryFetch::NotModified) | Err(_) => None,
        }
    }

    #[tokio::test]
    async fn a_v3_directory_naming_a_composite_identity_hands_it_to_every_dial() {
        use warren_app_routes::node_identity::fixture::{
            COMPOSITE_NODE, Fleet, TLS_ONLY_NODE, node_key,
        };
        let fleet = Fleet::new();
        let v3 = fleet.v3(Some(&node_key(0x31)), 1_000, 100_000);
        let mut server = mockito::Server::new_async().await;
        server
            .mock("GET", MULTIHOP_DIRECTORY_PATH_V2)
            .with_status(200)
            .with_body(fleet.v2(1_000, 100_000))
            .create_async()
            .await;
        server
            .mock("GET", MULTIHOP_DIRECTORY_PATH_V3)
            .with_status(200)
            .with_body(v3.clone())
            .create_async()
            .await;
        let (server_pins, root_pins) = ([fleet.server_pin()], [fleet.root_pin()]);
        let trust = fleet.trust();
        let (http, url) = (reqwest::Client::new(), server.url());
        let none_held = Floor::new(Vec::new(), 0);
        let fetch = |followers| {
            fetch_verify_with_body(
                &http,
                &url,
                &server_pins,
                &root_pins,
                followers,
                50_000,
                &none_held,
                None,
            )
        };

        let live =
            fetched_identities(fetch(Some(followers_at(&trust))).await).expect("the /v3 copy");
        assert!(
            live.get(&[COMPOSITE_NODE; 16]).is_some(),
            "the dial to that node must ask it for the node proof /v2"
        );
        assert!(
            live.get(&[TLS_ONLY_NODE; 16]).is_none(),
            "a node named by its TLS key alone is dialed as before"
        );

        let (_, cached) =
            verify_pinned_directory_under(&v3, &server_pins, &root_pins, Some(&trust))
                .expect("the cached /v3 copy verifies");
        assert!(
            cached.get(&[COMPOSITE_NODE; 16]).is_some(),
            "a boot from the cached copy holds the dial to the same proof"
        );

        let v2 = fetched_identities(fetch(None).await).expect("the /v2 copy");
        assert!(
            v2.is_empty(),
            "a directory read under /v2 asks no node for a proof"
        );
    }

    #[test]
    fn a_directory_is_refused_when_the_build_pins_no_server_key() {
        let (body, _, root_pins) = minted_cache_body(100_000);

        let verified = verify_cached_directory(&body, &[], &root_pins, 50_000);

        assert!(
            matches!(verified, Err(Error::NoPinnedServerKey)),
            "an empty server pin set must never verify as trust-on-first-use"
        );
    }

    #[test]
    fn cold_start_cache_seeds_an_expired_body_as_stale() {
        // Any overnight shutdown boots past the 6 h signed expiry, so an
        // expired-but-authentic cache must seed (see [`CachedSeed::Stale`]
        // for the full rationale); rejecting it booted the host into a
        // blocked state with no self-recovery (user report, 2026-08-04).
        let (body, server_pins, root_pins) = minted_cache_body(2_000);
        match verify_cached_directory(&body, &server_pins, &root_pins, 50_000) {
            Ok((CachedSeed::Stale(dir), _)) => {
                assert_eq!(dir.generation, 7, "stale seed must keep its generation");
            }
            other => panic!("expired-but-authentic cache must seed as stale, got {other:?}"),
        }
    }

    #[test]
    fn cold_start_cache_returns_an_unexpired_body_as_fresh() {
        let (body, server_pins, root_pins) = minted_cache_body(100_000);
        match verify_cached_directory(&body, &server_pins, &root_pins, 50_000) {
            Ok((CachedSeed::Fresh(dir), _)) => {
                assert_eq!(dir.generation, 7, "fresh seed must keep its generation");
            }
            other => panic!("unexpired cache must seed as fresh, got {other:?}"),
        }
    }

    #[test]
    fn cold_start_cache_rejects_a_body_expired_beyond_the_stale_ceiling() {
        // The stale seed is for machines that were merely switched off
        // (overnight, a vacation), never a license to pin the boot
        // circuit to an arbitrarily old signed body planted in the
        // settings dir: past the ceiling the cache is rejected exactly
        // as before the stale seed existed.
        let (body, server_pins, root_pins) = minted_cache_body(2_000);
        let past_ceiling = 2_000 + STALE_SEED_MAX_AGE.as_secs() + 1;
        assert!(
            verify_cached_directory(&body, &server_pins, &root_pins, past_ceiling).is_err(),
            "a cache expired beyond the ceiling must be rejected"
        );
        let at_ceiling = 2_000 + STALE_SEED_MAX_AGE.as_secs();
        assert!(
            matches!(
                verify_cached_directory(&body, &server_pins, &root_pins, at_ceiling),
                Ok((CachedSeed::Stale(_), _))
            ),
            "a cache within the ceiling must still seed as stale"
        );
    }

    #[test]
    fn boot_seed_yields_a_circuit_synchronously_from_a_fresh_cache() {
        // The boot connect is dispatched with no barrier on the updater's
        // first pass, so a circuit published from that pass loses the race
        // and the tunnel fails closed on NoCircuit with no retry (incident
        // 2026-08-08, measured at under a millisecond). The seed must
        // therefore be obtainable synchronously, before the daemon dials.
        let (body, server_pins, root_pins) = minted_cache_body(100_000);
        let seed = boot_seed_from(
            Some(&body),
            &server_pins,
            &root_pins,
            &mullvad_types::settings::WarrenMultiHopSettings::default(),
            50_000,
        )
        .expect("a fresh signed cache must seed the boot circuit");

        assert!(!seed.stale, "an unexpired body must not seed as stale");
        assert_eq!(seed.directory.generation, 7);
        assert!(
            seed.circuit.is_some(),
            "the seed must carry a dialable circuit, else the boot connect \
             still reaches the tunnel with none"
        );
    }

    #[test]
    fn boot_seed_fails_closed_without_a_usable_cache() {
        // No cache file, and an unsigned or corrupt one, must both yield
        // nothing rather than a circuit the trust path never verified.
        // The updater's live fetch is then the only source, exactly as
        // before the seed existed.
        let (_, server_pins, root_pins) = minted_cache_body(100_000);
        let settings = mullvad_types::settings::WarrenMultiHopSettings::default();
        assert!(
            boot_seed_from(None, &server_pins, &root_pins, &settings, 50_000).is_none(),
            "a missing cache file must seed nothing"
        );
        for bad in ["", "not json", "{}", r#"{"nodes":[]}"#] {
            assert!(
                boot_seed_from(Some(bad), &server_pins, &root_pins, &settings, 50_000).is_none(),
                "untrusted cache body {bad:?} must seed nothing (fail-closed)"
            );
        }
    }

    #[test]
    fn boot_seed_accepts_an_expired_but_authentic_cache() {
        // Same rule as the updater's own cold-start seed: a machine that
        // was merely switched off overnight is past the 6 h signed expiry,
        // and booting with no circuit is what blocks the host.
        let (body, server_pins, root_pins) = minted_cache_body(2_000);
        let seed = boot_seed_from(
            Some(&body),
            &server_pins,
            &root_pins,
            &mullvad_types::settings::WarrenMultiHopSettings::default(),
            50_000,
        )
        .expect("an expired but authentic cache must still seed");

        assert!(seed.stale, "an expired body must be marked stale");
        assert!(seed.circuit.is_some());
    }

    #[test]
    fn cold_start_cache_still_rejects_a_tampered_expired_body() {
        // Stale acceptance is about freshness only: it must never bypass
        // the signature. One flipped byte in the signed content fails
        // closed exactly like an unsigned file.
        let (body, server_pins, root_pins) = minted_cache_body(2_000);
        let tampered = body.replacen("\"RO\"", "\"XX\"", 1);
        assert_ne!(tampered, body, "fixture must contain the tampered field");
        assert!(
            verify_cached_directory(&tampered, &server_pins, &root_pins, 50_000).is_err(),
            "a tampered body must be rejected even on the stale-seed path"
        );
    }

    /// The daemon's historical `(continent distance, weight product, ids)`
    /// pair ranking, kept verbatim as the parity oracle: with no
    /// path-quality signal the production selection must keep matching it
    /// bit-for-bit, whatever implements it.
    fn legacy_pick_pair(
        dir: &VerifiedMultiHopDirectory,
        pairs: &[(usize, usize)],
        client_continent: Option<Continent>,
    ) -> (usize, usize) {
        let weight = |&(i, j): &(usize, usize)| {
            dir.nodes[i]
                .weight
                .max(1)
                .saturating_mul(dir.nodes[j].weight.max(1))
        };
        let distance = |&(i, _): &(usize, usize)| -> u8 {
            match (
                client_continent,
                continent_of_country(&dir.nodes[i].country),
            ) {
                (Some(client), Some(entry)) if client == entry => 0,
                _ => 1,
            }
        };
        let mut ranked: Vec<(usize, usize)> = pairs.to_vec();
        ranked.sort_by(|a, b| {
            distance(a)
                .cmp(&distance(b))
                .then_with(|| weight(b).cmp(&weight(a)))
                .then_with(|| {
                    dir.nodes[a.0]
                        .relay
                        .relay_id
                        .cmp(&dir.nodes[b.0].relay.relay_id)
                })
                .then_with(|| {
                    dir.nodes[a.1]
                        .exit
                        .exit_id
                        .as_bytes()
                        .cmp(dir.nodes[b.1].exit.exit_id.as_bytes())
                })
        });
        ranked[0]
    }

    #[test]
    fn fresh_pick_matches_the_legacy_ranking_across_a_directory_matrix() {
        let op = op_key();
        // Country rows cover: all-local, mixed continents, no-local,
        // unknown codes, and a duplicate country (policy-filtered pairs).
        let country_rows: [[&str; 3]; 5] = [
            ["de", "nl", "fr"],
            ["sg", "de", "nl"],
            ["sg", "us", "zz"],
            ["de", "de", "nl"],
            ["au", "ke", "br"],
        ];
        // Weight rows cover: full tie, spread, all-zero (max(1) floor),
        // saturating product, and a heavy off-continent entry.
        let weight_rows: [[u64; 3]; 5] = [
            [100, 100, 100],
            [1, 500, 20],
            [0, 0, 0],
            [u64::MAX, 2, 3],
            [900, 7, 7],
        ];
        let localities = [
            ClientLocality::default(),
            eu_locality(),
            ClientLocality {
                continent: Some(Continent::Asia),
                country: None,
            },
        ];
        for countries in &country_rows {
            for weights in &weight_rows {
                let d = dir(vec![
                    node(&op, 1, countries[0], 1, weights[0]),
                    node(&op, 2, countries[1], 2, weights[1]),
                    node(&op, 3, countries[2], 3, weights[2]),
                ]);
                let pairs = valid_circuits(&d, "", "", &[]);
                if pairs.is_empty() {
                    continue;
                }
                for locality in localities {
                    let (e, x) = legacy_pick_pair(&d, &pairs, locality.continent);
                    let cfg = select_circuit(&d, "", "", true, false, &[], locality, None, 0)
                        .expect("non-empty pairs must yield a circuit");
                    assert_eq!(
                        (cfg.relay.relay_id, *cfg.exit.exit_id.as_bytes()),
                        (
                            d.nodes[e].relay.relay_id,
                            *d.nodes[x].exit.exit_id.as_bytes()
                        ),
                        "fresh pick must match the legacy ranking \
                         (countries {countries:?}, weights {weights:?}, locality {locality:?})"
                    );
                }
            }
        }
    }

    fn adv_leg(exit_tag: u8, rtt_ms: u32, degraded: bool, sampled_at: u64) -> LegQuality {
        LegQuality {
            exit_id: hex::encode([exit_tag; 16]),
            rtt_ms,
            degraded,
            sampled_at,
        }
    }

    fn advisory(entries: Vec<(u8, Vec<LegQuality>)>) -> PathQualityAdvisory {
        PathQualityAdvisory {
            version: PATH_QUALITY_VERSION,
            generated_at: NOW,
            entries: entries
                .into_iter()
                .map(|(tag, legs)| EntryPathQuality {
                    relay_id: hex::encode([tag; 16]),
                    legs,
                })
                .collect(),
        }
    }

    const NOW: u64 = 1_000_000;

    #[test]
    fn advisory_biases_the_fresh_pick_within_the_continent_partition() {
        let op = op_key();
        // Two equal-weight EU entries toward the NL exit: without a path
        // signal the id tie-break favors the DE entry; a fresh advisory
        // showing DE's relayed leg at 290 ms vs FR's at 11 ms must flip
        // the pick to FR, still inside the client's continent partition.
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 2, "fr", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let baseline = select_circuit(&d, "", "nl", true, false, &[], eu_locality(), None, NOW)
            .expect("circuit");
        assert_eq!(
            baseline.relay.relay_id, [1; 16],
            "precondition: id tie-break"
        );
        let adv = advisory(vec![
            (1, vec![adv_leg(3, 290, false, NOW)]),
            (2, vec![adv_leg(3, 11, false, NOW)]),
        ]);
        let biased = select_circuit(
            &d,
            "",
            "nl",
            true,
            false,
            &[],
            eu_locality(),
            Some(&adv),
            NOW,
        )
        .expect("circuit");
        assert_eq!(
            biased.relay.relay_id, [2; 16],
            "a fresh low-RTT relayed leg must outrank the id tie-break"
        );
    }

    #[test]
    fn client_measured_entry_rtt_biases_the_two_hop_pick() {
        let op = op_key();
        // Same equal-weight EU fleet as the advisory test: with no signal
        // the id tie-break picks the DE entry. A client-measured 15 ms RTT
        // to the FR entry vs 200 ms to DE must flip the pick with NO
        // advisory at all: the client half of the shared score, keyed by
        // the entry's Ed25519 pubkey (node tag N mints [N+1; 32]).
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 2, "fr", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let baseline = pick_two_hop_circuit(
            &d,
            "",
            "nl",
            true,
            false,
            None,
            &[],
            eu_locality(),
            None,
            NOW,
        )
        .expect("circuit");
        assert_eq!(
            baseline.relay.relay_id, [1; 16],
            "precondition: id tie-break"
        );
        let mut store = RttCache::new();
        store.record([2; 32], 200, NOW);
        store.record([3; 32], 15, NOW);
        let biased = pick_two_hop_circuit_with_rtt(
            &d,
            "",
            "nl",
            true,
            false,
            None,
            &[],
            &[],
            &[],
            eu_locality(),
            None,
            &store,
            NOW,
        )
        .expect("circuit");
        assert_eq!(
            biased.relay.relay_id, [2; 16],
            "the measured near entry must outrank the id tie-break"
        );
    }

    #[test]
    fn an_empty_rtt_store_keeps_the_two_hop_pick_bit_identical() {
        let op = op_key();
        // The safety law of the client half: no measurement, no change.
        for weights in [[100, 100, 100], [1, 500, 20], [7, 7, 900]] {
            let d = dir(vec![
                node(&op, 1, "de", 1, weights[0]),
                node(&op, 2, "fr", 2, weights[1]),
                node(&op, 3, "nl", 3, weights[2]),
            ]);
            let no_store = pick_two_hop_circuit(
                &d,
                "",
                "nl",
                true,
                false,
                None,
                &[],
                eu_locality(),
                None,
                NOW,
            );
            let empty_store = pick_two_hop_circuit_with_rtt(
                &d,
                "",
                "nl",
                true,
                false,
                None,
                &[],
                &[],
                &[],
                eu_locality(),
                None,
                &RttCache::new(),
                NOW,
            );
            assert_eq!(
                no_store.map(|c| circuit_identity(&c)),
                empty_store.map(|c| circuit_identity(&c)),
                "weights {weights:?}"
            );
        }
    }

    #[test]
    fn degraded_sticky_circuit_yields_to_the_fresh_pick() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 2, "fr", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let current = select_circuit(&d, "", "nl", true, true, &[], eu_locality(), None, NOW)
            .expect("circuit");
        assert_eq!(current.relay.relay_id, [1; 16], "precondition: DE entry");
        // The advisory latches the DE->NL leg degraded (fresh sample):
        // retention must yield and the fresh pick must move off it, even
        // though the degraded leg's smoothed RTT looks better.
        let adv = advisory(vec![
            (1, vec![adv_leg(3, 10, true, NOW)]),
            (2, vec![adv_leg(3, 60, false, NOW)]),
        ]);
        let repicked = pick_two_hop_circuit(
            &d,
            "",
            "nl",
            true,
            true,
            Some(&current),
            &[],
            eu_locality(),
            Some(&adv),
            NOW,
        )
        .expect("circuit");
        assert_eq!(
            repicked.relay.relay_id, [2; 16],
            "a freshly degraded relayed leg must break stickiness"
        );
    }

    #[test]
    fn sticky_circuit_survives_a_stale_degraded_advisory_sample() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 2, "fr", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let current = select_circuit(&d, "", "nl", true, true, &[], eu_locality(), None, NOW)
            .expect("circuit");
        let stale = NOW - PathAwareParams::default().stale_after_secs - 1;
        // The challenger has a FRESH fast leg, so a wrongly-honored stale
        // degraded sample would visibly move the circuit off the incumbent.
        let adv = advisory(vec![
            (1, vec![adv_leg(3, 10, true, stale)]),
            (2, vec![adv_leg(3, 11, false, NOW)]),
        ]);
        let kept = pick_two_hop_circuit(
            &d,
            "",
            "nl",
            true,
            true,
            Some(&current),
            &[],
            eu_locality(),
            Some(&adv),
            NOW,
        )
        .expect("circuit");
        assert_eq!(
            kept.relay.relay_id, [1; 16],
            "a stale degraded sample is no sample: stickiness holds"
        );
    }

    #[test]
    fn path_quality_parse_gates_on_version_and_garbage() {
        let good = advisory(vec![(1, vec![adv_leg(3, 30, false, NOW)])]);
        let body = serde_json::to_string(&good).unwrap();
        assert_eq!(parse_path_quality(&body), Some(good.clone()));

        let mut wrong_version = good;
        wrong_version.version = PATH_QUALITY_VERSION + 1;
        let body = serde_json::to_string(&wrong_version).unwrap();
        assert_eq!(
            parse_path_quality(&body),
            None,
            "unknown version is no advisory"
        );
        assert_eq!(parse_path_quality("not json"), None);
        assert_eq!(parse_path_quality("{}"), None);
    }
}

//! iOS-side multi-hop directory verification + circuit selection.
//!
//! The Warren fleet is multi-hop only: production exits run the unified
//! `:443` dispatcher (server side `warrenguard-multihop-server`) and
//! accept only the multi-hop setup. So every iOS connection rides
//! the multi-hop wire protocol, either as a 2-hop circuit (entry != exit,
//! country diverse) or a 1-hop circuit collapsed onto a single trusted
//! node (classic-VPN privacy, same wire).
//!
//! Transport split: Swift fetches `GET {api}/v2/multihop/directory` (frozen
//! `/v1` on an older backend) over
//! URLSession (native TLS, no reqwest on the iOS Rust target) and hands
//! the raw JSON to the FFI. This module performs the SECURITY half in
//! Rust, mirroring `mullvad-daemon::warren_multi_hop_directory`: it
//! verifies the signed directory against the pinned offline root
//! (`verify_multihop_directory_any`) and selects a circuit. The trust
//! anchor is the baked root pubkey; warren-api cannot forge a node
//! without the offline operational key the root vouches for.
//!
//! Anti-rollback: `verify_directory` takes a `min_generation` and rejects
//! a directory whose `generation` is below the highest already trusted (a
//! compromised server replaying an older, validly-signed set). The caller
//! persists the high-water mark across connects (the FFI keeps it in an App
//! Group file, since iOS has no long-lived daemon to hold it in memory).
//!
//! Defense-in-depth: the directory envelope is signature-checked against the
//! baked API **server** pin
//! (`crate::warren_product_config::WARREN_SERVER_PUBKEY_HEX`, the same
//! value the daemon pins), on top of the root-anchored operational
//! certificate.
//!
//! Periodic refresh: Swift re-fetches every 30 min and calls
//! [`verify_generation`]; when the trusted generation advances (a fleet
//! change) it re-applies the fresh directory and reconnects onto a freshly
//! selected circuit, mirroring the daemon's timer-driven updater.

use ed25519_dalek::VerifyingKey;
use warren_discovery_core::{
    DEFAULT_RTT_TTL_SECS, DirectoryError, ExitCandidate, PathAwareParams, RttCache,
    VerifiedMultiHopDirectory, node_rtt_from, pick_exit, select_circuit_path_aware, valid_circuits,
    verify_multihop_directory_any,
};
use warrenguard_multihop::{ExitDescriptorSigned, RelayDescriptorSigned};

/// Failure to verify + select a circuit from a fetched directory.
#[derive(Debug, thiserror::Error)]
pub enum SelectError {
    /// The signed directory failed the trust-chain verification.
    #[error("directory verification failed")]
    Verify(#[from] DirectoryError),
    /// The signed directory is past its `expires_at` (replay defense).
    #[error("directory is expired")]
    Expired,
    /// The signed directory's `generation` is below the high-water mark
    /// (rollback defense): a validly-signed but stale set being replayed.
    #[error("directory generation {got} is below the trusted high-water mark {min}")]
    Rollback { got: u64, min: u64 },
}

/// Build-time-baked **root** pubkey pin (64-char hex), identical to the
/// daemon's (`mullvad-daemon::warren_multi_hop_directory`). This is the
/// production multi-hop trust anchor: the offline root key whose public
/// half is compiled in so the directory's operational certificate is
/// verified without any runtime configuration.
const WARREN_MULTIHOP_ROOT_PUBKEY_BAKED: &str =
    "33cd9279ad06d1ee884235e763b876fa70598094944bdcfb82375bd9aaa67b08";

/// A selected circuit: the descriptors `MultiHopClient::connect` /
/// `SupervisorConfig` need. For a 1-hop circuit `relay` and `exit` are
/// the two roles of the SAME directory node.
pub struct SelectedCircuit {
    pub relay: RelayDescriptorSigned,
    pub exit: ExitDescriptorSigned,
    pub operational_pubkey: VerifyingKey,
    /// The verified directory's monotonic content version. The caller
    /// raises its persisted high-water mark to this after a successful
    /// selection (anti-rollback).
    pub generation: u64,
}

impl SelectedCircuit {
    /// The exit's ML-KEM-768 key to seal the session with, or `None` for the
    /// classical seal: only a key the operational signature covers, as on
    /// desktop and Android. A descriptor signed under a classical context
    /// still verifies with a key added afterwards.
    #[must_use]
    pub fn signed_mlkem768_pubkey(&self) -> Option<Vec<u8>> {
        match warrenguard_multihop::negotiate_pq(&self.operational_pubkey, &self.exit, false) {
            Ok(warrenguard_multihop::PqAvailability::Available) => {
                self.exit.exit_mlkem768_pubkey.clone()
            }
            _ => None,
        }
    }
}

/// Which of `candidates` (directory indices of entry nodes, in order of
/// preference) this host's network can route, in the same order.
///
/// Choosing an entry by ranking alone ignores address families: on an
/// IPv6-only network a v4-only node was the entry for every exit and failed
/// before its first packet (forum topic 210).
pub type EntryProbe = fn(&VerifiedMultiHopDirectory, &[usize]) -> Vec<usize>;

/// The production [`EntryProbe`]: the engine's kernel route lookup from the
/// wildcard bind the supervisor dials with. The packet tunnel's own sockets
/// leave on the physical network, so the answer describes that network. A
/// probe that cannot answer keeps the candidate.
#[cfg(target_os = "ios")]
#[must_use]
pub fn engine_entry_probe(dir: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
    warrenguard_transport::reachable_entries(
        candidates.iter().map(|&i| &dir.nodes[i].relay),
        std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0)),
        None,
    )
    .map(|kept| kept.into_iter().map(|k| candidates[k]).collect())
    .unwrap_or_default()
}

/// Selects a circuit from a verified directory honoring the optional
/// country hints. `two_hop` picks a 2-hop circuit (entry != exit, different
/// countries); otherwise a 1-hop circuit (one node as both relay and exit).
/// Returns `None` when no node/pair satisfies the rules.
///
/// `entry_rtt` is the client-measured entry-RTT store fed by the
/// supervisor's `on_path_rtt` observer; an empty store keeps the legacy
/// weight ordering bit-identical.
///
/// `avoid` lists the nodes (by exit id) left out in both roles: those that
/// refused a dial or announced a drain. `reachable` leaves out the entries
/// this network cannot route (production: [`engine_entry_probe`]); a pinned
/// entry country the network cannot route selects nothing rather than an
/// entry elsewhere.
// The selection surface, flat like the pickers it dispatches to.
#[expect(clippy::too_many_arguments)]
pub fn select_circuit(
    dir: &VerifiedMultiHopDirectory,
    two_hop: bool,
    entry_country: &str,
    exit_country: &str,
    entry_rtt: &RttCache,
    now_unix: u64,
    avoid: &[[u8; 16]],
    reachable: EntryProbe,
) -> Option<SelectedCircuit> {
    if two_hop {
        select_two_hop(
            dir,
            entry_country,
            exit_country,
            entry_rtt,
            now_unix,
            avoid,
            None,
            reachable,
        )
    } else {
        select_one_hop(dir, exit_country, avoid, reachable)
    }
}

/// The exits of `dir` the signed exit list `list` withdraws at `now_unix`, by
/// exit id: drained, parked, believed stale, or dropped from the list while
/// it shows most of the fleet fresh. Nothing without a list. What no new
/// circuit may dial.
#[must_use]
pub fn withdrawn_exits(
    dir: &VerifiedMultiHopDirectory,
    list: Option<&crate::warren_exit_list::HeldExitList>,
    now_unix: u64,
) -> Vec<[u8; 16]> {
    exits_where(dir, list, now_unix, |candidacy| !candidacy.may_dial())
}

/// The exits of `dir` the signed exit list does not show serving at
/// `now_unix`: withdrawn, or unknown. What a session on a working fallback
/// does not return to. Nothing without a list.
#[must_use]
pub fn unserved_exits(
    dir: &VerifiedMultiHopDirectory,
    list: Option<&crate::warren_exit_list::HeldExitList>,
    now_unix: u64,
) -> Vec<[u8; 16]> {
    exits_where(dir, list, now_unix, |candidacy| {
        !candidacy.serves_a_return()
    })
}

fn exits_where(
    dir: &VerifiedMultiHopDirectory,
    list: Option<&crate::warren_exit_list::HeldExitList>,
    now_unix: u64,
    keep: impl Fn(warren_discovery_core::Candidacy) -> bool,
) -> Vec<[u8; 16]> {
    let Some(list) = list else {
        return Vec::new();
    };
    // Judged over the exits the directory names, by the key the list carries
    // each under, so an exit the list no longer carries is judged too.
    let judge = list.judge(
        dir.nodes.iter().map(|node| node.exit.exit_ed25519_pubkey),
        now_unix,
    );
    dir.nodes
        .iter()
        .filter(|node| keep(judge.candidacy(&node.exit.exit_ed25519_pubkey)))
        .map(|node| *node.exit.exit_id.as_bytes())
        .collect()
}

/// The location a session is pinned to: the circuit shape, and the entry and
/// exit countries the user chose, `""` for any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub two_hop: bool,
    pub entry_country: String,
    pub exit_country: String,
}

impl Pin {
    /// The pin, widened in the desktop's order: the exit country first, then
    /// the entry country, then both, so a withdrawn entry does not cost the
    /// user their exit country. Address families are never widened: every
    /// widening selects through the same entry probe.
    fn widenings(&self) -> Vec<Pin> {
        let any_exit = Pin {
            exit_country: String::new(),
            ..self.clone()
        };
        if !self.two_hop {
            return vec![any_exit];
        }
        let any_entry = Pin {
            entry_country: String::new(),
            ..self.clone()
        };
        let anywhere = Pin {
            entry_country: String::new(),
            exit_country: String::new(),
            ..self.clone()
        };
        vec![any_exit, any_entry, anywhere]
    }

    fn select(
        &self,
        dir: &VerifiedMultiHopDirectory,
        entry_rtt: &RttCache,
        now_unix: u64,
        avoid: &[[u8; 16]],
        reachable: EntryProbe,
    ) -> Option<SelectedCircuit> {
        select_circuit(
            dir,
            self.two_hop,
            &self.entry_country,
            &self.exit_country,
            entry_rtt,
            now_unix,
            avoid,
            reachable,
        )
    }
}

/// What the selection of a session found.
pub enum SessionCircuit {
    /// A circuit in the pinned location.
    WithinPin(SelectedCircuit),
    /// The list withdraws every usable circuit of the pin: a circuit of the
    /// widened location `under`, until the pin serves again.
    OutsidePin {
        circuit: SelectedCircuit,
        under: Pin,
    },
    /// The list withdraws every usable circuit, in the pin and in every
    /// widening of it: the error stands.
    EveryExitWithdrawn,
    /// No circuit at all, list or not: nothing widens on a guess.
    NoCircuit,
}

/// How a selection treats the pin.
#[derive(Debug, Clone, Copy)]
pub enum PinEntry<'a> {
    /// On its pin, or no way back in progress: the pin first, out of the
    /// exits the list withdraws.
    Dial,
    /// Off its pin with the hold over: the pin first, out of `unserved`, the
    /// exits the list does not show serving. Only a candidate moves a client
    /// back; an exit nothing is known of may be dead.
    Return(&'a [[u8; 16]]),
    /// Off its pin with the hold not over: a fallback outside the pin.
    Hold,
}

/// Keeps every candidate: no route lookup.
fn every_candidate(_: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
    candidates.to_vec()
}

/// The exit ids of the nodes in `country`; none for any country.
fn nodes_in(dir: &VerifiedMultiHopDirectory, country: &str) -> Vec<[u8; 16]> {
    if country.is_empty() {
        return Vec::new();
    }
    dir.nodes
        .iter()
        .filter(|node| node.country.eq_ignore_ascii_case(country))
        .map(|node| *node.exit.exit_id.as_bytes())
        .collect()
}

/// The circuit of a session pinned to `pin`, out of the exits the list
/// withdraws. The pin is left only on the list's word: when the pin has
/// circuits without the list and none with it, both judged with no route
/// lookup so a network change between two lookups cannot stand in for a
/// signed withdrawal. A pin with no circuit for any other reason widens
/// nothing. A widening never lands in the pinned country it widened, so a
/// session outside its pin is outside it.
#[must_use]
pub fn select_session_circuit(
    dir: &VerifiedMultiHopDirectory,
    pin: &Pin,
    entry_rtt: &RttCache,
    now_unix: u64,
    withdrawn: &[[u8; 16]],
    entry: PinEntry<'_>,
    reachable: EntryProbe,
) -> SessionCircuit {
    let select =
        |at: &Pin, avoid: &[[u8; 16]]| at.select(dir, entry_rtt, now_unix, avoid, reachable);
    let pin_avoid = match entry {
        PinEntry::Dial => Some(withdrawn),
        PinEntry::Return(unserved) => Some(unserved),
        PinEntry::Hold => None,
    };
    if let Some(avoid) = pin_avoid
        && let Some(circuit) = select(pin, avoid)
    {
        return SessionCircuit::WithinPin(circuit);
    }
    // The list is what removes the pin's circuits: the pin has some without
    // it and none with it, both judged with no route lookup.
    let pin_withdrawn = pin
        .select(dir, entry_rtt, now_unix, &[], every_candidate)
        .is_some()
        && pin
            .select(dir, entry_rtt, now_unix, withdrawn, every_candidate)
            .is_none();
    let holding = matches!(entry, PinEntry::Hold);
    if !holding && !pin_withdrawn {
        return SessionCircuit::NoCircuit;
    }
    for under in pin.widenings() {
        let mut avoid = withdrawn.to_vec();
        if under.exit_country != pin.exit_country {
            avoid.extend(nodes_in(dir, &pin.exit_country));
        }
        if under.entry_country != pin.entry_country {
            avoid.extend(nodes_in(dir, &pin.entry_country));
        }
        if let Some(circuit) = select(&under, &avoid) {
            return SessionCircuit::OutsidePin { circuit, under };
        }
    }
    // Held off a pin that serves again, and no fallback left: the pin it is.
    if holding && let Some(circuit) = select(pin, withdrawn) {
        return SessionCircuit::WithinPin(circuit);
    }
    if pin_withdrawn {
        SessionCircuit::EveryExitWithdrawn
    } else {
        SessionCircuit::NoCircuit
    }
}

/// Whether a circuit of `pin` avoiding `unserved` exists: the pin serves a
/// session that left it.
#[must_use]
pub fn pin_serves(
    dir: &VerifiedMultiHopDirectory,
    pin: &Pin,
    unserved: &[[u8; 16]],
    reachable: EntryProbe,
) -> bool {
    pin.select(dir, &RttCache::new(), 0, unserved, reachable)
        .is_some()
}

/// The way back to a pin the session left, keyed on the pin: the desktop's
/// pacing and hold, from the shared crate.
pub type PinReturnPacing = warren_pin_return::PinReturn<Pin>;

/// What a session dials, as a newly read exit list is judged against it.
pub enum ListedSession {
    /// A circuit is dialled, held by the retarget its moves go through, in
    /// the pin or, when `outside_pin`, in a widening of it.
    Running {
        retarget: std::sync::Arc<std::sync::Mutex<CircuitRetarget>>,
        pin: Pin,
        outside_pin: bool,
    },
    /// The list withdrew every usable exit: nothing is dialled.
    Parked {
        dir: VerifiedMultiHopDirectory,
        pin: Pin,
        reachable: EntryProbe,
    },
}

impl ListedSession {
    /// Whether the session must be selected again under `list` at
    /// `now_unix`: a node of its circuit is withdrawn, or, off its pin, the
    /// pin has served for the whole hold (`fresh`: the list was just read),
    /// or, parked, some circuit serves again. `now` is the hold's clock.
    pub fn select_again(
        &self,
        list: Option<&crate::warren_exit_list::HeldExitList>,
        now_unix: u64,
        pin_return: &mut PinReturnPacing,
        fresh: bool,
        now: tokio::time::Instant,
    ) -> bool {
        match self {
            ListedSession::Running {
                retarget,
                pin,
                outside_pin,
            } => {
                let Ok(mut retarget) = retarget.lock() else {
                    return false;
                };
                if retarget.adopt_list(list, now_unix) {
                    return true;
                }
                if !*outside_pin {
                    return false;
                }
                // A working fallback returns only to a pin the list shows
                // serving: an exit nothing is known of may be dead.
                let serves = pin_serves(
                    &retarget.dir,
                    pin,
                    &unserved_exits(&retarget.dir, list, now_unix),
                    retarget.reachable,
                );
                pin_return.decide(pin, serves, fresh, now) == warren_pin_return::Pace::Return
            }
            ListedSession::Parked {
                dir,
                pin,
                reachable,
            } => matches!(
                select_session_circuit(
                    dir,
                    pin,
                    &RttCache::new(),
                    now_unix,
                    &withdrawn_exits(dir, list, now_unix),
                    PinEntry::Dial,
                    *reachable,
                ),
                SessionCircuit::WithinPin(_) | SessionCircuit::OutsidePin { .. }
            ),
        }
    }
}

/// Verify the signed directory and return its trusted `generation` without
/// selecting a circuit. Used by the periodic refresh to decide whether the
/// fleet changed (a higher generation) and a re-selection is warranted.
///
/// Like [`verify_directory`], this does NOT raise the persisted high-water
/// mark: that happens only on a successful connect, so a verified-but-unused
/// directory (e.g. an inflated-generation forgery under a server-key
/// compromise) cannot poison the mark via a periodic check.
///
/// # Errors
/// Same as [`verify_directory`] (verification, expiry, rollback).
pub fn verify_generation(
    json: &str,
    now_unix: u64,
    min_generation: u64,
) -> Result<u64, SelectError> {
    Ok(verify_directory(json, now_unix, min_generation)?.generation)
}

/// Verifies the signed directory JSON: envelope signature + server pin +
/// root-anchored operational certificate, then expiry and the anti-rollback
/// gate. The `generation` field is trusted only here, strictly AFTER the
/// signature verification, so a forged generation cannot clear the gate.
///
/// `min_generation` is the caller's persisted anti-rollback high-water
/// mark: a verified directory whose `generation` is strictly below it is
/// rejected. Pass `0` to disable the gate (first connect / no stored mark).
///
/// # Errors
/// [`DirectoryError`] when the JSON does not parse or the trust chain
/// (envelope signature, operational certificate under the baked root,
/// per-node attestation) does not verify; [`SelectError::Expired`] when the
/// signed directory is past its `expires_at`; [`SelectError::Rollback`]
/// when its `generation` is below `min_generation`.
pub fn verify_directory(
    json: &str,
    now_unix: u64,
    min_generation: u64,
) -> Result<VerifiedMultiHopDirectory, SelectError> {
    // Root pin is the anchor (operational cert is verified against the
    // offline root). The server pin is defense-in-depth: the envelope
    // signature is additionally checked against the baked API server key,
    // so a compromised server cannot present a validly-rooted directory
    // signed by a different envelope key.
    let dir = verify_multihop_directory_any(
        json,
        &[crate::warren_product_config::WARREN_SERVER_PUBKEY_HEX],
        &[WARREN_MULTIHOP_ROOT_PUBKEY_BAKED],
    )?;
    if dir.is_expired(now_unix) {
        return Err(SelectError::Expired);
    }
    if dir.generation < min_generation {
        return Err(SelectError::Rollback {
            got: dir.generation,
            min: min_generation,
        });
    }
    Ok(dir)
}

fn country_matches(filter: &str, country: &str) -> bool {
    filter.is_empty() || filter.eq_ignore_ascii_case(country)
}

fn circuit_from(
    dir: &VerifiedMultiHopDirectory,
    entry_idx: usize,
    exit_idx: usize,
) -> SelectedCircuit {
    SelectedCircuit {
        relay: dir.nodes[entry_idx].relay.clone(),
        exit: dir.nodes[exit_idx].exit.clone(),
        operational_pubkey: dir.operational_pubkey,
        generation: dir.generation,
    }
}

/// `only_exit` restricts the pairs to those ending at that exit; `reachable`
/// keeps only the pairs whose entry this network routes.
#[expect(clippy::too_many_arguments)]
fn select_two_hop(
    dir: &VerifiedMultiHopDirectory,
    entry_country: &str,
    exit_country: &str,
    entry_rtt: &RttCache,
    now_unix: u64,
    avoid: &[[u8; 16]],
    only_exit: Option<[u8; 16]>,
    reachable: EntryProbe,
) -> Option<SelectedCircuit> {
    // The diversity rule is the shared neutral one, and the pick is the shared
    // path-aware selector fed by the client-measured entry RTTs (None on empty
    // pairs). No advisory on iOS yet: Swift owns HTTP and does not fetch
    // `/v1/path-quality`, and an absent advisory is neutral. With an empty
    // store this is bit-identical to the legacy `pick_circuit_by_weight`.
    let mut pairs = valid_circuits(dir, entry_country, exit_country, avoid);
    if let Some(exit) = only_exit {
        pairs.retain(|&(_, x)| *dir.nodes[x].exit.exit_id.as_bytes() == exit);
    }
    let mut entries: Vec<usize> = pairs.iter().map(|&(e, _)| e).collect();
    entries.sort_unstable();
    entries.dedup();
    let routed = reachable(dir, &entries);
    pairs.retain(|(e, _)| routed.contains(e));
    let (entry_idx, exit_idx) = select_circuit_path_aware(
        dir,
        &pairs,
        None,
        node_rtt_from(entry_rtt, now_unix, DEFAULT_RTT_TTL_SECS),
        now_unix,
        None,
        &PathAwareParams::default(),
    )?;
    Some(circuit_from(dir, entry_idx, exit_idx))
}

/// Selects a 1-hop circuit: one node serves as both entry relay and exit
/// (reached on the node's unified `:443` dispatcher). Honors the
/// `exit_country` hint; the pick among the matching nodes is the shared
/// `warren_discovery_core::pick_exit` (highest weight, ties broken by the
/// smallest `exit_id`), the same call the daemon's `select_one_hop_circuit`
/// makes, so a directory resolves to one node on every platform.
///
/// The node is the entry too, so only a node this network routes is a
/// candidate.
fn select_one_hop(
    dir: &VerifiedMultiHopDirectory,
    exit_country: &str,
    avoid: &[[u8; 16]],
    reachable: EntryProbe,
) -> Option<SelectedCircuit> {
    let matching: Vec<usize> = dir
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| country_matches(exit_country, &n.country))
        .filter(|(_, n)| !avoid.contains(n.exit.exit_id.as_bytes()))
        .map(|(i, _)| i)
        .collect();
    let candidates = reachable(dir, &matching);
    let ranked: Vec<ExitCandidate> = candidates
        .iter()
        .map(|&i| ExitCandidate::from(&dir.nodes[i]))
        .collect();
    let idx = candidates[pick_exit(&ranked)?];
    Some(circuit_from(dir, idx, idx))
}

/// The circuit an iOS session dials, and the nodes it moved off.
///
/// A refused dial is charged to the node the connection terminates at: the
/// entry relay, which on a one-hop circuit is the exit itself. A refusal is
/// not authenticated (a close in the handshake can be forged on path, and a
/// peer holding only the cover certificate can refuse before the relay proves
/// its identity), so it only ever moves the session to another entry for the
/// same exit: acted on for an exit, it would let whoever forges it choose the
/// user's exit by elimination. A one-hop circuit therefore stays on its
/// backoff when refused. The drain advisory is sealed by the exit's session,
/// so a drain may move the session to another exit.
pub struct CircuitRetarget {
    dir: VerifiedMultiHopDirectory,
    two_hop: bool,
    entry_country: String,
    exit_country: String,
    relay_id: [u8; 16],
    exit_id: [u8; 16],
    /// Nodes left out of the selection, by exit id, with the unix second
    /// each was recorded; offered again after `avoid_ttl_secs`, once a drain
    /// can be over.
    avoided: Vec<([u8; 16], u64)>,
    avoid_ttl_secs: u64,
    /// Nodes the signed exit list withdraws, by exit id, left out of every
    /// move until a list says otherwise.
    withdrawn: Vec<[u8; 16]>,
    reachable: EntryProbe,
}

impl CircuitRetarget {
    /// Start from the circuit the session dialed first. `avoid_ttl_secs` is
    /// the engine's drained-exit avoid window; `reachable` is the probe every
    /// move selects through, so a refusal (the engine reports an entry it
    /// cannot route as one) is never answered with an unroutable entry.
    #[must_use]
    pub fn new(
        dir: VerifiedMultiHopDirectory,
        two_hop: bool,
        entry_country: &str,
        exit_country: &str,
        current: &SelectedCircuit,
        avoid_ttl_secs: u64,
        reachable: EntryProbe,
    ) -> Self {
        Self {
            dir,
            two_hop,
            entry_country: entry_country.to_owned(),
            exit_country: exit_country.to_owned(),
            relay_id: current.relay.relay_id,
            exit_id: *current.exit.exit_id.as_bytes(),
            avoided: Vec::new(),
            withdrawn: Vec::new(),
            avoid_ttl_secs,
            reachable,
        }
    }

    /// Takes what the signed exit list `list` withdraws at `now_unix` and
    /// says whether the circuit in use runs through a withdrawn node: the
    /// session must then be selected again. The withdrawn nodes are left out
    /// of every later move.
    pub fn adopt_list(
        &mut self,
        list: Option<&crate::warren_exit_list::HeldExitList>,
        now_unix: u64,
    ) -> bool {
        let withdrawn = withdrawn_exits(&self.dir, list, now_unix);
        self.adopt_withdrawn(withdrawn)
    }

    fn adopt_withdrawn(&mut self, withdrawn: Vec<[u8; 16]>) -> bool {
        let entry = self
            .dir
            .nodes
            .iter()
            .find(|n| n.relay.relay_id == self.relay_id)
            .map(|n| *n.exit.exit_id.as_bytes());
        self.withdrawn = withdrawn;
        self.withdrawn.contains(&self.exit_id)
            || entry.is_some_and(|entry| self.withdrawn.contains(&entry))
    }

    /// The exit the session dials now, by exit id.
    #[must_use]
    pub fn exit_id(&self) -> [u8; 16] {
        self.exit_id
    }

    /// The circuit to move to after the node carrying `refused_relay_id`
    /// refused a dial: another entry for the same exit, or `None` to stay on
    /// the supervisor's backoff. `admits` is the key-pin check a candidate
    /// exit must pass.
    pub fn on_refusal(
        &mut self,
        refused_relay_id: &[u8; 16],
        entry_rtt: &RttCache,
        now_unix: u64,
        admits: impl Fn(&SelectedCircuit) -> bool,
    ) -> Option<SelectedCircuit> {
        // Only a refusal naming the entry dialed now counts. The move keeps
        // the exit, so on a one-hop circuit, where the refusing node is the
        // exit, nothing qualifies and the session stays on its backoff.
        if *refused_relay_id != self.relay_id {
            return None;
        }
        let node = self
            .dir
            .nodes
            .iter()
            .find(|n| n.relay.relay_id == *refused_relay_id)
            .map(|n| *n.exit.exit_id.as_bytes())?;
        self.avoid(node, now_unix);
        self.move_to(entry_rtt, now_unix, Some(self.exit_id), admits)
    }

    /// The circuit to move to after `draining_exit` announced a drain, or
    /// `None` when the session already left it or no other exit can serve.
    pub fn on_drain(
        &mut self,
        draining_exit: [u8; 16],
        entry_rtt: &RttCache,
        now_unix: u64,
        admits: impl Fn(&SelectedCircuit) -> bool,
    ) -> Option<SelectedCircuit> {
        if draining_exit != self.exit_id {
            return None;
        }
        self.avoid(draining_exit, now_unix);
        self.move_to(entry_rtt, now_unix, None, admits)
    }

    fn avoid(&mut self, node_exit_id: [u8; 16], now_unix: u64) {
        let ttl = self.avoid_ttl_secs;
        self.avoided
            .retain(|&(id, at)| id != node_exit_id && now_unix.saturating_sub(at) < ttl);
        self.avoided.push((node_exit_id, now_unix));
    }

    /// Select with the avoided nodes left out and adopt the result when it is
    /// a different circuit the key pins admit. A candidate the pins refuse is
    /// left out in turn, so one mismatched exit does not block the move.
    /// `keep_exit` restricts the selection to circuits ending at that exit.
    fn move_to(
        &mut self,
        entry_rtt: &RttCache,
        now_unix: u64,
        keep_exit: Option<[u8; 16]>,
        admits: impl Fn(&SelectedCircuit) -> bool,
    ) -> Option<SelectedCircuit> {
        let mut avoid: Vec<[u8; 16]> = self.avoided.iter().map(|&(id, _)| id).collect();
        avoid.extend_from_slice(&self.withdrawn);
        for _ in 0..self.dir.nodes.len() {
            let candidate = if self.two_hop {
                select_two_hop(
                    &self.dir,
                    &self.entry_country,
                    &self.exit_country,
                    entry_rtt,
                    now_unix,
                    &avoid,
                    keep_exit,
                    self.reachable,
                )
            } else {
                select_one_hop(&self.dir, &self.exit_country, &avoid, self.reachable)
            }?;
            let ids = (candidate.relay.relay_id, *candidate.exit.exit_id.as_bytes());
            if keep_exit.is_some_and(|exit| exit != ids.1) || ids == (self.relay_id, self.exit_id) {
                return None;
            }
            if admits(&candidate) {
                (self.relay_id, self.exit_id) = ids;
                return Some(candidate);
            }
            avoid.push(ids.1);
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::SocketAddr;

    use ed25519_dalek::{Signer, SigningKey};
    use warren_discovery_core::{ListVersion, NodeEntry, NodeMarks, pick_circuit_by_weight};
    use warrenguard_multihop::{
        ExitDescriptorSigned, ExitId, MLKEM768_ENCAPS_KEY_LEN, RelayDescriptorSigned,
        exit_descriptor_signing_payload, exit_descriptor_signing_payload_pq,
        relay_descriptor_signing_payload, sign_node_attestation,
    };

    use super::*;
    use std::time::Duration;

    use crate::warren_exit_list::HeldExitList;

    pub(crate) const NOW: u64 = 1_000_000;

    fn mlkem_key() -> Vec<u8> {
        (0..MLKEM768_ENCAPS_KEY_LEN)
            .map(|i| (i % 251) as u8)
            .collect()
    }

    #[test]
    fn a_circuit_seals_with_an_ml_kem_key_only_when_the_operational_signature_covers_it() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "DE", 1, 1)]);
        let mut circuit = circuit_from(&d, 0, 0);
        circuit.exit.exit_mlkem768_pubkey = Some(mlkem_key());
        assert!(
            circuit.signed_mlkem768_pubkey().is_none(),
            "a key added to a classically signed descriptor"
        );

        let payload = exit_descriptor_signing_payload_pq(
            circuit.exit.exit_id,
            &circuit.exit.exit_x25519_multihop_pubkey,
            circuit.exit.dns_disabled,
            &mlkem_key(),
        );
        circuit.exit.signature = op.sign(&payload).to_bytes();
        assert_eq!(circuit.signed_mlkem768_pubkey(), Some(mlkem_key()));
    }

    /// A network that routes every entry.
    pub(crate) fn every_entry(_: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
        candidates.to_vec()
    }

    /// A network that routes nothing published in Romania or France: the
    /// v4-only nodes of the live beta directory, seen from an IPv6-only
    /// network (forum topic 210).
    fn not_ro_or_fr(dir: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
        candidates
            .iter()
            .copied()
            .filter(|&i| !matches!(dir.nodes[i].country.as_str(), "ro" | "fr"))
            .collect()
    }

    #[test]
    fn a_two_hop_circuit_enters_through_a_node_this_network_routes() {
        let op = op_key();
        // RO is the heaviest entry, so the ranking alone picks it.
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let first = select_two_hop(&d, "", "nl", &RttCache::new(), NOW, &[], None, every_entry)
            .expect("circuit");
        assert_eq!(
            first.relay.relay_id, [1; 16],
            "precondition: RO ranks first"
        );

        let routed = select_two_hop(&d, "", "nl", &RttCache::new(), NOW, &[], None, not_ro_or_fr)
            .expect("DE can front NL");

        assert_eq!(routed.relay.relay_id, [2; 16]);
    }

    #[test]
    fn a_pinned_entry_country_this_network_cannot_route_selects_nothing() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "fr", 1, 100),
            node(&op, 2, "de", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let routed = select_circuit(
            &d,
            true,
            "fr",
            "nl",
            &RttCache::new(),
            NOW,
            &[],
            not_ro_or_fr,
        );
        assert!(
            routed.is_none(),
            "never an entry outside the pinned country"
        );
    }

    #[test]
    fn a_one_hop_pick_passes_over_a_node_this_network_cannot_route() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "ro", 1, 1_000),
            node(&op, 2, "de", 2, 10),
        ]);
        let routed = select_one_hop(&d, "", &[], not_ro_or_fr).expect("DE is routable");
        assert_eq!(routed.relay.relay_id, [2; 16]);
    }

    fn op_key() -> SigningKey {
        SigningKey::from_bytes(&[0x42; 32])
    }

    fn node(op: &SigningKey, tag: u8, country: &str, asn: u32, weight: u64) -> NodeEntry {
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
                exit_ed25519_pubkey: exit_key(tag),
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
        }
    }

    /// The shared crate's `exit_pick.json` vector through THIS platform's
    /// 1-hop pick, the way the daemon replays it through its own: the shared
    /// rule and what iOS actually dials cannot drift apart unseen.
    #[test]
    fn exit_vectors_replay_through_the_one_hop_selection() {
        let op = op_key();
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../warren-contract/warren-discovery/tests/fixtures/exit_pick.json"
        ))
        .expect("exit_pick.json must parse");
        let cases = fixture["exit"].as_array().expect("exit section");
        assert!(cases.len() >= 8, "the exit section must keep its cases");
        for case in cases {
            let name = case["name"].as_str().expect("case name");
            // The tag numbers the node (relay id included) while the exit id
            // comes from the vector, so a full tie on duplicate exit ids is
            // still told apart by the relay id of the pick.
            let nodes: Vec<NodeEntry> = case["candidates"]
                .as_array()
                .expect("candidates")
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let tag = u8::try_from(i + 1).expect("small fixtures");
                    let mut n = node(&op, tag, "de", 0, c["weight"].as_u64().expect("weight"));
                    let id: [u8; 16] = hex::decode(c["exit_id"].as_str().expect("id"))
                        .expect("fixture ids are hex")
                        .try_into()
                        .expect("fixture ids are 16 bytes");
                    n.exit.exit_id = ExitId::from_bytes(id);
                    n
                })
                .collect();
            let d = dir(nodes);
            let picked = select_one_hop(&d, "", &[], every_entry).map(|c| c.relay.relay_id);
            let expected = case["expected"]
                .as_u64()
                .map(|i| d.nodes[usize::try_from(i).expect("index")].relay.relay_id);
            assert_eq!(
                picked, expected,
                "exit vector `{name}` diverged from the iOS 1-hop pick"
            );
        }
    }

    #[test]
    fn client_measured_entry_rtt_biases_the_two_hop_pick() {
        let op = op_key();
        // Equal weights: the legacy order tie-breaks on ids and picks the
        // DE entry. The store keys by the entry's Ed25519 pubkey (node tag
        // N mints [N+1; 32]).
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 2, "fr", 2, 100),
            node(&op, 3, "nl", 3, 100),
        ]);
        let baseline = select_two_hop(&d, "", "nl", &RttCache::new(), NOW, &[], None, every_entry)
            .expect("circuit");
        assert_eq!(
            baseline.relay.relay_id, [1; 16],
            "precondition: id tie-break"
        );
        let mut store = RttCache::new();
        store.record([2; 32], 200, NOW);
        store.record([3; 32], 15, NOW);
        let biased =
            select_two_hop(&d, "", "nl", &store, NOW, &[], None, every_entry).expect("circuit");
        assert_eq!(
            biased.relay.relay_id, [2; 16],
            "the measured near entry must outrank the id tie-break"
        );
    }

    #[test]
    fn an_empty_rtt_store_keeps_the_two_hop_pick_bit_identical() {
        let op = op_key();
        for weights in [[100, 100, 100], [1, 500, 20], [7, 7, 900]] {
            let d = dir(vec![
                node(&op, 1, "de", 1, weights[0]),
                node(&op, 2, "fr", 2, weights[1]),
                node(&op, 3, "nl", 3, weights[2]),
            ]);
            let pairs = valid_circuits(&d, "", "nl", &[]);
            let legacy = pick_circuit_by_weight(&d, &pairs).map(|(e, x)| {
                (
                    d.nodes[e].relay.relay_id,
                    *d.nodes[x].exit.exit_id.as_bytes(),
                )
            });
            let got = select_two_hop(&d, "", "nl", &RttCache::new(), NOW, &[], None, every_entry)
                .map(|c| (c.relay.relay_id, *c.exit.exit_id.as_bytes()));
            assert_eq!(got, legacy, "weights {weights:?}");
        }
    }

    #[test]
    fn selected_circuit_carries_the_directory_trust_context() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 3, "nl", 3, 100)]);
        let c = select_two_hop(&d, "", "nl", &RttCache::new(), NOW, &[], None, every_entry)
            .expect("circuit");
        assert_eq!(c.generation, 1);
        assert_eq!(c.operational_pubkey, op.verifying_key());
    }

    /// The engine's drained-exit avoid window.
    const TTL: u64 = 300;

    /// A 2-hop circuit and the retarget that holds it.
    fn two_hop_session(
        d: &VerifiedMultiHopDirectory,
        entry_country: &str,
        exit_country: &str,
    ) -> (SelectedCircuit, CircuitRetarget) {
        let first = select_circuit(
            d,
            true,
            entry_country,
            exit_country,
            &RttCache::new(),
            NOW,
            &[],
            every_entry,
        )
        .expect("a first circuit");
        let retarget = CircuitRetarget::new(
            d.clone(),
            true,
            entry_country,
            exit_country,
            &first,
            TTL,
            every_entry,
        );
        (first, retarget)
    }

    fn ids(c: &SelectedCircuit) -> ([u8; 16], [u8; 16]) {
        (c.relay.relay_id, *c.exit.exit_id.as_bytes())
    }

    #[test]
    fn a_refusing_entry_is_replaced_and_the_exit_kept() {
        let op = op_key();
        // The heavy FR entry shares NL3's AS, so it can only front NL5: once
        // DE refuses, the best pair overall is FR -> NL5, and keeping the
        // user's egress takes the light SE entry in front of NL3.
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            node(&op, 2, "fr", 3, 500),
            node(&op, 3, "nl", 3, 100),
            node(&op, 4, "se", 4, 10),
            node(&op, 5, "nl", 5, 50),
        ]);
        let (first, mut retarget) = two_hop_session(&d, "", "nl");
        assert_eq!(
            ids(&first),
            ([1; 16], [3; 16]),
            "precondition: DE fronts NL3"
        );

        let moved = retarget
            .on_refusal(&[1; 16], &RttCache::new(), NOW, |_| true)
            .expect("another entry can front the same exit");

        assert_eq!(ids(&moved), ([4; 16], [3; 16]), "the egress stays");
    }

    #[test]
    fn a_refusal_never_moves_the_session_to_another_exit() {
        let op = op_key();
        // No entry but DE can front NL3 (FR shares its AS): a refusal the
        // client cannot authenticate must not pick the user's exit.
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            node(&op, 2, "fr", 3, 500),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 50),
        ]);
        let (first, mut retarget) = two_hop_session(&d, "", "nl");
        assert_eq!(ids(&first), ([1; 16], [3; 16]));

        assert!(
            retarget
                .on_refusal(&[1; 16], &RttCache::new(), NOW, |_| true)
                .is_none()
        );
        assert_eq!(retarget.exit_id(), [3; 16]);
    }

    #[test]
    fn a_refused_one_hop_circuit_stays_on_its_exit() {
        // On a one-hop circuit the refusing node is the exit itself.
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 2, "fr", 2, 50)]);
        let first = select_circuit(&d, false, "", "", &RttCache::new(), NOW, &[], every_entry)
            .expect("circuit");
        let mut retarget = CircuitRetarget::new(d.clone(), false, "", "", &first, TTL, every_entry);

        assert!(
            retarget
                .on_refusal(&[1; 16], &RttCache::new(), NOW, |_| true)
                .is_none()
        );
        assert_eq!(retarget.exit_id(), [1; 16]);
    }

    #[test]
    fn a_refusal_by_a_node_the_session_left_is_ignored() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            node(&op, 2, "fr", 2, 500),
            node(&op, 3, "nl", 3, 100),
            node(&op, 4, "se", 4, 10),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");
        let moved = retarget
            .on_refusal(&[1; 16], &RttCache::new(), NOW, |_| true)
            .expect("FR can front NL3");
        assert_eq!(ids(&moved), ([2; 16], [3; 16]));

        // A report naming the entry the session left arrives just before that
        // entry's avoid window ends.
        assert!(
            retarget
                .on_refusal(&[1; 16], &RttCache::new(), NOW + TTL - 1, |_| true)
                .is_none()
        );

        // It said nothing about the circuit dialed now, so it must not have
        // renewed that entry's window: once the window of the refusal that
        // counted is over, the entry can take the session back.
        let back = retarget
            .on_refusal(&[2; 16], &RttCache::new(), NOW + TTL, |_| true)
            .expect("DE is available again");
        assert_eq!(ids(&back), ([1; 16], [3; 16]));
    }

    #[test]
    fn a_drain_moves_the_session_to_another_exit_of_the_pinned_country() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
        ]);
        let (first, mut retarget) = two_hop_session(&d, "", "nl");
        assert_eq!(*first.exit.exit_id.as_bytes(), [3; 16]);

        let moved = retarget
            .on_drain([3; 16], &RttCache::new(), NOW, |_| true)
            .expect("the other NL exit can serve");

        assert_eq!(*moved.exit.exit_id.as_bytes(), [5; 16]);
    }

    #[test]
    fn a_drain_of_an_exit_the_session_already_left_changes_nothing() {
        // The exit re-sends its advisory every few seconds until the session
        // is gone, and each re-send wakes the reactor: it must not move the
        // session off the exit it just moved to.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
            node(&op, 6, "nl", 6, 80),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");
        assert!(
            retarget
                .on_drain([3; 16], &RttCache::new(), NOW, |_| true)
                .is_some()
        );

        assert!(
            retarget
                .on_drain([3; 16], &RttCache::new(), NOW + 3, |_| true)
                .is_none()
        );
        assert_eq!(retarget.exit_id(), [5; 16]);
    }

    #[test]
    fn a_drain_with_no_other_exit_in_the_pinned_country_finds_nothing() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 3, "nl", 3, 100)]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");

        assert!(
            retarget
                .on_drain([3; 16], &RttCache::new(), NOW, |_| true)
                .is_none()
        );
    }

    #[test]
    fn a_candidate_the_key_pins_refuse_is_passed_over_for_the_next() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
            node(&op, 6, "nl", 6, 80),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");

        let moved = retarget
            .on_drain([3; 16], &RttCache::new(), NOW, |c| {
                *c.exit.exit_id.as_bytes() != [5; 16]
            })
            .expect("NL6 passes the pins");

        assert_eq!(*moved.exit.exit_id.as_bytes(), [6; 16]);
    }

    #[test]
    fn a_session_the_key_pins_let_go_nowhere_stays_where_it_is() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");

        assert!(
            retarget
                .on_drain([3; 16], &RttCache::new(), NOW, |_| false)
                .is_none()
        );
        assert_eq!(retarget.exit_id(), [3; 16], "nothing was adopted");
    }

    pub(crate) const SERVES: NodeMarks = NodeMarks {
        active: true,
        weight: 100,
        stale: false,
    };
    pub(crate) const DRAINED: NodeMarks = NodeMarks {
        active: false,
        weight: 100,
        stale: false,
    };
    pub(crate) const STALE: NodeMarks = NodeMarks {
        active: true,
        weight: 100,
        stale: true,
    };

    /// The key the exit of node `tag` is listed under: distinct from its
    /// relay key, so a judge keyed on the wrong one fails.
    fn exit_key(tag: u8) -> [u8; 32] {
        [tag.wrapping_add(0x80); 32]
    }

    /// A signed exit list carrying `entries` (node tag, marks) under the key
    /// the directory's `node` gives each exit, read at `read_at`.
    pub(crate) fn list_of(entries: &[(u8, NodeMarks)], read_at: Option<u64>) -> HeldExitList {
        HeldExitList::new(
            entries
                .iter()
                .map(|&(tag, marks)| (exit_key(tag), marks))
                .collect(),
            ListVersion {
                generation: 1,
                signed_at: NOW,
            },
            u64::MAX,
            read_at,
        )
    }

    pub(crate) fn one_hop_pin(exit_country: &str) -> Pin {
        Pin {
            two_hop: false,
            entry_country: String::new(),
            exit_country: exit_country.to_owned(),
        }
    }

    fn two_hop_pin(entry_country: &str, exit_country: &str) -> Pin {
        Pin {
            two_hop: true,
            entry_country: entry_country.to_owned(),
            exit_country: exit_country.to_owned(),
        }
    }

    fn session_circuit(
        d: &VerifiedMultiHopDirectory,
        pin: &Pin,
        list: &HeldExitList,
        entry: PinEntry<'_>,
    ) -> SessionCircuit {
        select_session_circuit(
            d,
            pin,
            &RttCache::new(),
            NOW,
            &withdrawn_exits(d, Some(list), NOW),
            entry,
            every_entry,
        )
    }

    /// The exit of the first circuit pinned to `exit_country`, one hop, when
    /// it is in the pin.
    fn first_exit(
        d: &VerifiedMultiHopDirectory,
        exit_country: &str,
        list: &HeldExitList,
    ) -> Option<[u8; 16]> {
        match session_circuit(d, &one_hop_pin(exit_country), list, PinEntry::Dial) {
            SessionCircuit::WithinPin(c) => Some(*c.exit.exit_id.as_bytes()),
            _ => None,
        }
    }

    #[test]
    fn an_exit_the_list_drains_is_never_the_first_circuit_of_its_pin() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
        ]);
        let list = list_of(&[(1, SERVES), (3, DRAINED), (5, SERVES)], Some(NOW));

        assert_eq!(first_exit(&d, "nl", &list), Some([5; 16]));
    }

    /// DE, NL3 (the heavier) and NL5, and a fourth exit in FR, so one node
    /// marked or dropped leaves most of the fleet fresh.
    pub(crate) fn four_exits() -> VerifiedMultiHopDirectory {
        let op = op_key();
        dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
            node(&op, 7, "fr", 7, 100),
        ])
    }

    #[test]
    fn an_exit_a_list_read_a_minute_ago_marks_stale_is_not_the_first_circuit() {
        let list = list_of(
            &[(1, SERVES), (3, STALE), (5, SERVES), (7, SERVES)],
            Some(NOW - 60),
        );

        assert_eq!(first_exit(&four_exits(), "nl", &list), Some([5; 16]));
    }

    #[test]
    fn a_stale_mark_in_a_list_read_more_than_ten_minutes_ago_withdraws_nothing() {
        // The API keeps a mark for 600 s at most: one held longer describes a
        // state the API no longer reports.
        let list = list_of(
            &[(1, SERVES), (3, STALE), (5, SERVES), (7, SERVES)],
            Some(NOW - 601),
        );

        assert_eq!(first_exit(&four_exits(), "nl", &list), Some([3; 16]));
    }

    #[test]
    fn an_exit_the_list_no_longer_carries_is_not_the_first_circuit() {
        // Dead past the API's 690 s window, or evicted: the directory still
        // names it, the list does not, and the rest of the fleet is fresh.
        let list = list_of(&[(1, SERVES), (5, SERVES), (7, SERVES)], Some(NOW - 60));

        assert_eq!(first_exit(&four_exits(), "nl", &list), Some([5; 16]));
    }

    #[test]
    fn a_list_that_no_longer_carries_most_of_the_fleet_withdraws_nothing() {
        // The 2026-08-29 shape: an API that stopped recording heartbeats drops
        // every exit at once. That is evidence about the API, not the exits.
        let list = list_of(&[(5, SERVES)], Some(NOW - 60));

        assert_eq!(first_exit(&four_exits(), "nl", &list), Some([3; 16]));
    }

    #[test]
    fn a_pin_whose_every_exit_the_list_withdraws_is_left_for_another_country() {
        let list = list_of(
            &[(1, SERVES), (3, DRAINED), (5, DRAINED), (7, SERVES)],
            Some(NOW - 60),
        );

        let SessionCircuit::OutsidePin { circuit, under } =
            session_circuit(&four_exits(), &one_hop_pin("nl"), &list, PinEntry::Dial)
        else {
            panic!("the pin is left on the list's word");
        };

        assert_ne!(circuit.exit.exit_id.as_bytes()[0], 3);
        assert_ne!(circuit.exit.exit_id.as_bytes()[0], 5);
        assert_eq!(under, one_hop_pin(""));
    }

    /// DE (the entry), FR and NL3, NL5, for two-hop pins.
    fn entry_and_exits() -> VerifiedMultiHopDirectory {
        let op = op_key();
        dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
            node(&op, 7, "fr", 7, 100),
        ])
    }

    #[test]
    fn a_two_hop_pin_whose_exits_are_withdrawn_keeps_its_entry_country() {
        let list = list_of(
            &[(1, SERVES), (3, DRAINED), (5, DRAINED), (7, SERVES)],
            Some(NOW - 60),
        );

        let SessionCircuit::OutsidePin { circuit, under } = session_circuit(
            &entry_and_exits(),
            &two_hop_pin("de", "nl"),
            &list,
            PinEntry::Dial,
        ) else {
            panic!("the exit country is widened");
        };

        assert_eq!(under, two_hop_pin("de", ""));
        assert_eq!(circuit.relay.relay_id, [1; 16], "still enters in DE");
    }

    #[test]
    fn a_two_hop_pin_whose_entry_is_withdrawn_keeps_its_exit_country() {
        let list = list_of(
            &[(1, DRAINED), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(NOW - 60),
        );

        let SessionCircuit::OutsidePin { circuit, under } = session_circuit(
            &entry_and_exits(),
            &two_hop_pin("de", "nl"),
            &list,
            PinEntry::Dial,
        ) else {
            panic!("the entry country is widened");
        };

        assert_eq!(under, two_hop_pin("", "nl"));
        assert_eq!(circuit.exit.exit_id.as_bytes()[0], 3, "still leaves in NL");
    }

    #[test]
    fn a_pin_with_no_circuit_for_another_reason_widens_nothing() {
        let list = list_of(
            &[(1, SERVES), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(NOW - 60),
        );

        assert!(matches!(
            session_circuit(&four_exits(), &one_hop_pin("se"), &list, PinEntry::Dial),
            SessionCircuit::NoCircuit
        ));
    }

    #[test]
    fn with_no_usable_exit_anywhere_the_error_stands() {
        let list = list_of(
            &[(1, DRAINED), (3, DRAINED), (5, DRAINED), (7, DRAINED)],
            Some(NOW - 60),
        );

        assert!(matches!(
            session_circuit(&four_exits(), &one_hop_pin("nl"), &list, PinEntry::Dial),
            SessionCircuit::EveryExitWithdrawn
        ));
    }

    #[test]
    fn a_session_holding_off_its_pin_keeps_a_fallback_where_the_pin_serves() {
        let list = list_of(
            &[(1, SERVES), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(NOW - 60),
        );

        // NL3 outweighs every other exit: an "any country" pick would land on it.
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 200),
            node(&op, 5, "nl", 5, 90),
            node(&op, 7, "fr", 7, 100),
        ]);

        let SessionCircuit::OutsidePin { circuit, .. } =
            session_circuit(&d, &one_hop_pin("nl"), &list, PinEntry::Hold)
        else {
            panic!("a fallback while the hold runs");
        };

        // Not NL3 nor NL5: outside the pin means outside the pinned country.
        let exit = circuit.exit.exit_id.as_bytes()[0];
        assert!(exit == 1 || exit == 7, "exit {exit}");
    }

    #[test]
    fn a_return_lands_on_an_exit_the_list_shows_serving_not_on_one_it_knows_nothing_of() {
        // NL3, the heavier, is marked stale in a list too old for the mark to
        // be believed: unknown. NL5 serves.
        let d = four_exits();
        let list = list_of(
            &[(1, SERVES), (3, STALE), (5, SERVES), (7, SERVES)],
            Some(NOW - 700),
        );
        let unserved = unserved_exits(&d, Some(&list), NOW);

        let SessionCircuit::WithinPin(circuit) =
            session_circuit(&d, &one_hop_pin("nl"), &list, PinEntry::Return(&unserved))
        else {
            panic!("the pin serves");
        };

        assert_eq!(*circuit.exit.exit_id.as_bytes(), [5; 16]);
    }

    /// A network that routes no NL node: v4-only entries seen from an
    /// IPv6-only network.
    fn routes_nothing_in_nl(dir: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
        candidates
            .iter()
            .copied()
            .filter(|&i| dir.nodes[i].country != "nl")
            .collect()
    }

    #[test]
    fn a_pin_this_network_cannot_route_is_not_left_because_the_list_withdraws_another_exit() {
        // FR7 is absent from the list (withdrawn); the NL exits serve, but
        // this network routes none of them. The pin has no circuit for a
        // reason the list did not give: nothing widens, no maintenance.
        let d = four_exits();
        let list = list_of(&[(1, SERVES), (3, SERVES), (5, SERVES)], Some(NOW - 60));

        let selected = select_session_circuit(
            &d,
            &one_hop_pin("nl"),
            &RttCache::new(),
            NOW,
            &withdrawn_exits(&d, Some(&list), NOW),
            PinEntry::Dial,
            routes_nothing_in_nl,
        );

        assert!(matches!(selected, SessionCircuit::NoCircuit));
    }

    /// Answers nothing at its first lookup and every entry at the next: a
    /// network that changes between two lookups.
    fn routes_only_from_the_second_lookup(
        _: &VerifiedMultiHopDirectory,
        candidates: &[usize],
    ) -> Vec<usize> {
        static LOOKUPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if LOOKUPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            Vec::new()
        } else {
            candidates.to_vec()
        }
    }

    #[test]
    fn a_list_that_withdraws_nothing_leaves_no_pin_whatever_the_route_lookups_say() {
        let d = four_exits();
        let list = list_of(
            &[(1, SERVES), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(NOW - 60),
        );

        let selected = select_session_circuit(
            &d,
            &one_hop_pin("nl"),
            &RttCache::new(),
            NOW,
            &withdrawn_exits(&d, Some(&list), NOW),
            PinEntry::Dial,
            routes_only_from_the_second_lookup,
        );

        assert!(matches!(selected, SessionCircuit::NoCircuit));
    }

    /// A one-hop session on `four_exits`: on its NL pin, or off it on FR.
    pub(crate) fn running(pin_exit: &str, on: u8) -> ListedSession {
        let d = four_exits();
        let under = one_hop_pin(if on == 7 { "fr" } else { pin_exit });
        let first = under
            .select(&d, &RttCache::new(), NOW, &[], every_entry)
            .expect("a circuit");
        assert_eq!(first.exit.exit_id.as_bytes()[0], on, "precondition");
        ListedSession::Running {
            retarget: std::sync::Arc::new(std::sync::Mutex::new(CircuitRetarget::new(
                d,
                false,
                "",
                &under.exit_country,
                &first,
                TTL,
                every_entry,
            ))),
            pin: one_hop_pin(pin_exit),
            outside_pin: on == 7,
        }
    }

    #[test]
    fn a_session_off_its_pin_returns_once_the_pin_served_for_the_hold() {
        let t0 = tokio::time::Instant::now();
        let mut pin_return = PinReturnPacing::default();
        pin_return.left_pin(one_hop_pin("nl"), t0);
        let session = running("nl", 7);
        let list = list_of(
            &[(1, SERVES), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(NOW),
        );

        let early = session.select_again(Some(&list), NOW, &mut pin_return, true, t0);
        let after_the_hold = session.select_again(
            Some(&list),
            NOW + 60,
            &mut pin_return,
            true,
            t0 + Duration::from_secs(60),
        );

        assert!(!early, "the pin must serve for the whole hold first");
        assert!(after_the_hold);
    }

    #[test]
    fn a_session_off_its_pin_does_not_return_to_an_exit_nothing_is_known_of() {
        // The pin's exits are marked stale in a list too old for the mark to
        // be believed: they may be dialled with no session, never left for.
        let t0 = tokio::time::Instant::now();
        let mut pin_return = PinReturnPacing::default();
        pin_return.left_pin(one_hop_pin("nl"), t0);
        let session = running("nl", 7);
        let list = list_of(
            &[(1, SERVES), (3, STALE), (5, STALE), (7, SERVES)],
            Some(NOW - 700),
        );

        session.select_again(Some(&list), NOW, &mut pin_return, true, t0);
        let later = session.select_again(
            Some(&list),
            NOW + 120,
            &mut pin_return,
            true,
            t0 + Duration::from_secs(120),
        );

        assert!(!later);
    }

    #[test]
    fn a_session_on_its_pin_whose_exit_the_list_withdraws_is_selected_again() {
        let mut pin_return = PinReturnPacing::default();
        let session = running("nl", 3);
        let list = list_of(
            &[(1, SERVES), (3, DRAINED), (5, SERVES), (7, SERVES)],
            Some(NOW),
        );

        assert!(session.select_again(
            Some(&list),
            NOW,
            &mut pin_return,
            true,
            tokio::time::Instant::now()
        ));
    }

    /// A session that found every exit withdrawn.
    fn parked_on_nl() -> ListedSession {
        ListedSession::Parked {
            dir: four_exits(),
            pin: one_hop_pin("nl"),
            reachable: every_entry,
        }
    }

    #[test]
    fn a_parked_session_is_selected_again_once_an_exit_serves() {
        let mut pin_return = PinReturnPacing::default();
        let list = list_of(
            &[(1, DRAINED), (3, DRAINED), (5, DRAINED), (7, SERVES)],
            Some(NOW - 60),
        );

        assert!(parked_on_nl().select_again(
            Some(&list),
            NOW,
            &mut pin_return,
            true,
            tokio::time::Instant::now()
        ));
    }

    #[test]
    fn a_parked_session_stays_parked_while_every_exit_is_withdrawn() {
        let mut pin_return = PinReturnPacing::default();
        let list = list_of(
            &[(1, DRAINED), (3, DRAINED), (5, DRAINED), (7, DRAINED)],
            Some(NOW - 60),
        );

        assert!(!parked_on_nl().select_again(
            Some(&list),
            NOW,
            &mut pin_return,
            true,
            tokio::time::Instant::now()
        ));
    }

    #[test]
    fn a_drain_never_moves_the_session_to_an_exit_the_list_withdraws() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
            node(&op, 6, "nl", 6, 80),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");
        retarget.adopt_list(
            Some(&list_of(
                &[(1, SERVES), (3, SERVES), (5, DRAINED), (6, SERVES)],
                None,
            )),
            NOW,
        );

        let moved = retarget
            .on_drain([3; 16], &RttCache::new(), NOW, |_| true)
            .expect("NL6 serves");

        assert_eq!(*moved.exit.exit_id.as_bytes(), [6; 16]);
    }

    #[test]
    fn a_session_whose_exit_the_list_withdraws_is_selected_again() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 3, "nl", 3, 100)]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");

        assert!(retarget.adopt_list(Some(&list_of(&[(1, SERVES), (3, DRAINED)], None)), NOW));
    }

    #[test]
    fn a_session_whose_entry_the_list_withdraws_is_selected_again() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 3, "nl", 3, 100)]);
        let (first, mut retarget) = two_hop_session(&d, "", "nl");
        assert_eq!(first.relay.relay_id, [1; 16], "precondition: enters in DE");

        assert!(retarget.adopt_list(Some(&list_of(&[(1, DRAINED), (3, SERVES)], None)), NOW));
    }

    #[test]
    fn a_session_on_nodes_the_list_serves_is_kept() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 100),
            node(&op, 3, "nl", 3, 100),
            node(&op, 5, "nl", 5, 90),
        ]);
        let (_, mut retarget) = two_hop_session(&d, "", "nl");

        assert!(!retarget.adopt_list(
            Some(&list_of(&[(1, SERVES), (3, SERVES), (5, DRAINED)], None)),
            NOW
        ));
    }

    #[test]
    fn verify_entry_points_reject_unparseable_json() {
        assert!(matches!(
            verify_directory("not json", NOW, 0),
            Err(SelectError::Verify(_))
        ));
        assert!(matches!(
            verify_generation("not json", NOW, 0),
            Err(SelectError::Verify(_))
        ));
    }
}

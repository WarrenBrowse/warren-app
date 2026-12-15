//! iOS-side multi-hop directory verification + circuit selection.
//!
//! The Warren fleet is multi-hop only: production exits run the unified
//! `:443` dispatcher (server side `warrenguard-multihop-server`) and
//! accept only the multi-hop setup. So every iOS connection rides
//! the multi-hop wire protocol, either as a 2-hop circuit (entry != exit,
//! country diverse) or a 1-hop circuit collapsed onto a single trusted
//! node (classic-VPN privacy, same wire).
//!
//! Transport split: Rust reads `GET {api}/v3/multihop/directory` under the
//! server and root anchors it follows ([`read_v3`], the read of the desktop
//! daemon and Android); Swift fetches `/v2` (frozen `/v1` on an older
//! backend) over URLSession only when that read answers `legacy`, and hands
//! the raw JSON to the FFI. This module performs the SECURITY half in
//! Rust, mirroring `mullvad-daemon::warren_multi_hop_directory`: it
//! verifies the signed directory against the pinned offline root
//! (`verify_multihop_directory_body`, which also takes the `/v3` envelope,
//! under the followed anchors) and selects a circuit. The trust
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
//! compiled environment's API **server** keys (the set the daemon pins), on
//! top of the root-anchored operational certificate.
//!
//! Periodic refresh: Swift re-fetches every 30 min and calls
//! [`verify_generation`]; when the trusted generation advances (a fleet
//! change) it re-applies the fresh directory and reconnects onto a freshly
//! selected circuit, mirroring the daemon's timer-driven updater.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

use ed25519_dalek::VerifyingKey;
use warren_discovery_core::suite_types::NodeDescriptorV3;
use warren_discovery_core::{
    DEFAULT_RTT_TTL_SECS, DirectoryBodyError, DirectoryTrustV3, ExitCandidate, PathAwareParams,
    RttCache, VerifiedExit, VerifiedMultiHopDirectory, node_rtt_from, pick_exit,
    select_circuit_path_aware, valid_circuits, verify_multihop_directory_body,
    verify_multihop_directory_v3,
};
use warrenguard_multihop::{ExitDescriptorSigned, KemSuite, RelayDescriptorSigned};
#[cfg(test)]
use warrenguard_transport::ClientFloors;
use warrenguard_transport::supervisor::{CircuitTarget, SealKeySource, SealKeys as EngineSealKeys};
use warrenguard_transport::{
    KxFloor, NodeIdentities, NodeIdentity, SharedClientFloors, SignedFloorOutcome,
};

/// Failure to verify + select a circuit from a fetched directory.
#[derive(Debug, thiserror::Error)]
pub enum SelectError {
    /// The signed directory, of either form, failed the trust-chain
    /// verification.
    #[error("directory verification failed")]
    Verify(#[from] DirectoryBodyError),
    /// The signed directory is past its `expires_at` (replay defense).
    #[error("directory is expired")]
    Expired,
    /// The signed directory's `generation` is below the high-water mark
    /// (rollback defense): a validly-signed but stale set being replayed.
    #[error("directory generation {got} is below the trusted high-water mark {min}")]
    Rollback { got: u64, min: u64 },
    /// The compiled environment pins no server key or no root, so no
    /// directory can be trusted.
    #[error(transparent)]
    Unprovisioned(#[from] warren_product_env::UnprovisionedAnchor),
}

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
        warrenguard_multihop::signed_exit_seal_key(&self.operational_pubkey, &self.exit)
    }

    /// The keys every dial of this circuit seals its setups with: those the
    /// exit list this process holds certifies for the exit under the node key
    /// its descriptor names, else the descriptor's own
    /// ([`adopt_seal_rotations`]). The exit is remembered for the redials of
    /// [`seal_key_source`].
    #[must_use]
    pub fn seal_keys(&self) -> SealKeys {
        SEALS.seal(self, unix_now())
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

const CLASSICAL_KEY_LEN: usize = KemSuite::FROZEN_CLASSICAL.public_key_len();

/// The keys a session seals its setups to an exit with.
pub struct SealKeys {
    /// The classical recipient key.
    pub classical: [u8; CLASSICAL_KEY_LEN],
    /// The post-quantum encapsulation key, or `None` for the classical seal.
    pub encapsulation_key: Option<Vec<u8>>,
}

/// The seal rotation statements of the last `/v3` exit list this process
/// verified, which every circuit it dials seals to, and the exits its
/// circuits sealed to, which every redial of a supervisor reads again.
struct SealHolder {
    statements: RwLock<Vec<Vec<u8>>>,
    sealed_to: RwLock<BTreeMap<[u8; 16], VerifiedExit>>,
}

static SEALS: SealHolder = SealHolder::new();

impl SealHolder {
    const fn new() -> Self {
        Self {
            statements: RwLock::new(Vec::new()),
            sealed_to: RwLock::new(BTreeMap::new()),
        }
    }

    fn adopt(&self, statements: Vec<Vec<u8>>) {
        *self
            .statements
            .write()
            .unwrap_or_else(PoisonError::into_inner) = statements;
    }

    /// The keys to seal to the exit of `circuit` at `now_unix_secs`,
    /// remembering it.
    fn seal(&self, circuit: &SelectedCircuit, now_unix_secs: u64) -> SealKeys {
        let exit = &circuit.exit;
        // The shared rule reads the id, the node key and the seal keys of
        // the exit the directory projects: the dial fields are left empty.
        let view = VerifiedExit {
            exit_id: *exit.exit_id.as_bytes(),
            exit_ed25519_pubkey: exit.exit_ed25519_pubkey,
            exit_x25519_multihop_pubkey: exit.exit_x25519_multihop_pubkey,
            endpoint: std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0)),
            endpoint_v6: None,
            country: String::new(),
            asn: 0,
            city: String::new(),
            weight: 0,
            dns_disabled: exit.dns_disabled,
            cover_domain: None,
            tcp_fallback: false,
            edge_cert_sha256: None,
            exit_mlkem768_pubkey: circuit.signed_mlkem768_pubkey(),
        };
        self.sealed_to
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(view.exit_id, view.clone());
        self.sealed(view, now_unix_secs)
    }

    /// The keys a redial of `exit_id` seals to at `now_unix_secs`, or `None`
    /// for an exit no circuit sealed to.
    fn redial(&self, exit_id: &[u8; 16], now_unix_secs: u64) -> Option<SealKeys> {
        let view = self
            .sealed_to
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(exit_id)
            .cloned()?;
        Some(self.sealed(view, now_unix_secs))
    }

    fn sealed(&self, view: VerifiedExit, now_unix_secs: u64) -> SealKeys {
        let mut view = [view];
        warren_discovery_core::apply_seal_rotations(
            &mut view,
            &self
                .statements
                .read()
                .unwrap_or_else(PoisonError::into_inner),
            now_unix_secs,
        );
        let [sealed] = view;
        SealKeys {
            classical: sealed.exit_x25519_multihop_pubkey,
            encapsulation_key: sealed.exit_mlkem768_pubkey,
        }
    }
}

/// Hold the statements a newly verified exit list carries, in place of the
/// previous list's: a list that drops an exit's statement returns it to its
/// directory keys.
pub fn adopt_seal_rotations(statements: Vec<Vec<u8>>) {
    SEALS.adopt(statements);
}

/// The seal key source of every supervisor of this process: each dial of an
/// exit a circuit sealed to ([`SelectedCircuit::seal_keys`]) reads the keys
/// the statements held at that dial certify, so a session that outlives a
/// statement's window redials with the keys the exit certifies then. A target
/// whose exit no circuit sealed to keeps its own keys.
#[must_use]
pub fn seal_key_source() -> SealKeySource {
    Arc::new(|target: &CircuitTarget| {
        SEALS
            .redial(target.exit_id.as_bytes(), unix_now())
            .map(|keys| EngineSealKeys {
                classical: keys.classical,
                encapsulation_key: keys.encapsulation_key,
            })
    })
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
/// entry elsewhere. `floor` is the session's seal floor: an exit whose signed
/// descriptor offers no suite at or above it is never chosen as the exit,
/// since the supervisor would refuse to dial it.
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
    floor: KemSuite,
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
            floor,
        )
    } else {
        select_one_hop(dir, exit_country, avoid, reachable, floor)
    }
}

/// Whether [`select_circuit`] finds nothing only because of `floor`: the same
/// selection under the classical seal finds a circuit. The user's location
/// then names exits that must be updated, which the session says instead of
/// failing without a reason.
// The selection surface of `select_circuit`, which this repeats.
#[expect(clippy::too_many_arguments)]
#[must_use]
pub fn selection_refused_by_floor(
    dir: &VerifiedMultiHopDirectory,
    two_hop: bool,
    entry_country: &str,
    exit_country: &str,
    entry_rtt: &RttCache,
    now_unix: u64,
    reachable: EntryProbe,
    floor: KemSuite,
) -> bool {
    let select = |floor| {
        select_circuit(
            dir,
            two_hop,
            entry_country,
            exit_country,
            entry_rtt,
            now_unix,
            &[],
            reachable,
            floor,
        )
    };
    select(floor).is_none() && select(KemSuite::Dhkem).is_some()
}

/// Verify the signed directory and return its trusted `generation` without
/// selecting a circuit. Used by the periodic refresh to decide whether the
/// fleet changed (a higher generation) and a re-selection is warranted.
///
/// Like [`verify_directory`], this does NOT raise the persisted high-water
/// mark: that happens only on a successful connect, so a verified-but-unused
/// directory (e.g. an inflated-generation forgery under a server-key
/// compromise) cannot poison the mark via a periodic check. The floor of the
/// `/v3` route ([`read_v3`]) is another one: any copy the read takes raises
/// it, and it binds only under the anchors it was taken under, so the
/// rotation that retires a compromised key leaves it behind.
///
/// # Errors
/// Same as [`verify_directory`] (verification, expiry, rollback).
pub fn verify_generation(
    json: &str,
    now_unix: u64,
    min_generation: impl Into<RollbackGate>,
) -> Result<u64, SelectError> {
    Ok(verify_directory(json, now_unix, min_generation)?.generation)
}

/// The generation below which a verified directory is refused, by the trust
/// it verified under: a `/v3` copy, verified under the anchors this process
/// follows, is held to the high-water mark under those anchors
/// ([`warren_product_env::followed::Floor::under`]), so a rotation releases a
/// mark a retired key set; a legacy copy, verified under the pins the build
/// compiles in, which no succession chain rotates, is held to the whole mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RollbackGate {
    v3: u64,
    legacy: u64,
}

impl RollbackGate {
    /// The gate of the high-water mark `high_water` for a process holding
    /// the server and root anchor generations `anchors`.
    #[must_use]
    pub fn of(high_water: &warren_product_env::followed::Floor, anchors: &[u64]) -> Self {
        Self {
            v3: high_water.under(anchors),
            legacy: high_water.generation(),
        }
    }
}

/// One generation for both kinds of copy: `0` disables the gate.
impl From<u64> for RollbackGate {
    fn from(generation: u64) -> Self {
        Self {
            v3: generation,
            legacy: generation,
        }
    }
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
/// [`SelectError::Verify`] when the JSON does not parse or the trust chain
/// (envelope signature, operational certificate under the baked root,
/// per-node attestation) does not verify; [`SelectError::Expired`] when the
/// signed directory is past its `expires_at`; [`SelectError::Rollback`]
/// when its `generation` is below `min_generation`.
pub fn verify_directory(
    json: &str,
    now_unix: u64,
    min_generation: impl Into<RollbackGate>,
) -> Result<VerifiedMultiHopDirectory, SelectError> {
    verify_directory_naming_nodes(json, now_unix, min_generation).map(|(dir, _)| dir)
}

#[cfg(test)]
fn verify_directory_for(
    env: warren_product_env::ProductEnv,
    json: &str,
    now_unix: u64,
    min_generation: impl Into<RollbackGate>,
) -> Result<VerifiedMultiHopDirectory, SelectError> {
    verify_directory_naming_nodes_for(env, None, json, now_unix, min_generation).map(|(dir, _)| dir)
}

/// [`verify_directory`], with the node identities a `/v3` copy names: the
/// tunnel's supervisor asks every node they name for its proof on each dial
/// (the node proof `/v2`). A `/v1` or `/v2` copy names none.
///
/// # Errors
///
/// As [`verify_directory`].
pub fn verify_directory_naming_nodes(
    json: &str,
    now_unix: u64,
    min_generation: impl Into<RollbackGate>,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), SelectError> {
    // A `/v3` copy is held to the anchors as this process follows them, the
    // anchors its live read verified it under.
    verify_directory_naming_nodes_for(
        warren_product_env::CURRENT,
        warren_product_env::followed::directory_trust(),
        json,
        now_unix,
        min_generation,
    )
}

/// What one `/v3` read of the directory hands Swift, which reads `/v2` (and
/// the frozen `/v1`) on `legacy` alone.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum DirectoryV3Read {
    /// A `/v3` directory that verified under the followed anchors, is
    /// unexpired, holds the generation high-water mark and passed the dial's
    /// check, all inside the read and before its route was marked: Swift
    /// uses it with no second check.
    Verified {
        /// The signed body, for the tunnel and the App Group cache.
        body: String,
        /// Its signed generation, which the refresh loop compares.
        generation: u64,
    },
    /// `/v3` answered `404` on a route no verified directory was taken from
    /// yet, or the build follows no anchor a `/v3` copy verifies under.
    Legacy,
    /// The answer is refused: the session keeps the directory it holds.
    Refused,
    /// The route gave no HTTP answer.
    Unanswered,
}

/// The `/v3` directory read under `server` and `root`
/// ([`warren_product_env::followed::read_multihop_directory_under`]): a copy
/// expired at `now_unix`, below the high-water mark `high_water` under the
/// anchors it verified under (released once either anchor moved past those it
/// was taken under), or one `dial_accepts` refuses (the dial's own check,
/// [`verify_generation`] at the same `now_unix`) is refused like one that does
/// not verify, and marks nothing. Swift never checks a copy the read took
/// again; the engine verifies it once more at connect, on its own clock, as
/// any dial does.
pub async fn read_v3<G, F>(
    server: Option<&warren_product_env::followed::AnchorFollower>,
    root: Option<&warren_product_env::followed::AnchorFollower>,
    get: &G,
    now_unix: u64,
    high_water: &warren_product_env::followed::Floor,
    dial_accepts: impl Fn(&str) -> bool,
) -> DirectoryV3Read
where
    G: Fn(String) -> F,
    F: std::future::Future<Output = warren_product_env::followed::Answer>,
{
    use warren_product_env::followed::{DocumentRead, read_multihop_directory_under};
    let read = read_multihop_directory_under(server, root, get, |raw, verified, anchors| {
        verified.directory.is_expired(now_unix)
            || verified.directory.generation < high_water.under(anchors)
            // Swift holds the generation as an `Int64`: one past it would be
            // taken here and refused there.
            || i64::try_from(verified.directory.generation).is_err()
            || !dial_accepts(raw)
    });
    match read.await {
        DocumentRead::Verified(((body, verified), _)) => DirectoryV3Read::Verified {
            body,
            generation: verified.directory.generation,
        },
        DocumentRead::Legacy => DirectoryV3Read::Legacy,
        DocumentRead::Refused { .. } => DirectoryV3Read::Refused,
        DocumentRead::Unanswered => DirectoryV3Read::Unanswered,
    }
}

/// `trust_v3` stands in for the environment's composite anchors, for a test
/// of a fleet signed under its own, and for the followed ones.
fn verify_directory_naming_nodes_for(
    env: warren_product_env::ProductEnv,
    trust_v3: Option<DirectoryTrustV3>,
    json: &str,
    now_unix: u64,
    min_generation: impl Into<RollbackGate>,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), SelectError> {
    let gate = min_generation.into();
    let servers = env.server_keys()?;
    let roots = env.multihop_root_keys()?;
    // Root pin is the anchor (operational cert is verified against the
    // offline root). The server pin is defense-in-depth: the envelope
    // signature is additionally checked against the baked API server key,
    // so a compromised server cannot present a validly-rooted directory
    // signed by a different envelope key. A `/v3` body is held to the
    // composite anchors of the same environment instead.
    let trust_v3 = trust_v3.or_else(|| DirectoryTrustV3::shipped(env.contract_environment()).ok());
    // A `/v3` envelope verifies here or nowhere: the body verifier below
    // holds it to the same anchors and gives the same verdict.
    let (dir, identities, min_generation) = match trust_v3
        .as_ref()
        .and_then(|trust| verify_multihop_directory_v3(json, trust).ok())
    {
        Some(verified) => {
            let identities = node_identities_of(&verified.directory, &verified.descriptors);
            (verified.directory, identities, gate.v3)
        }
        None => (
            verify_multihop_directory_body(json, servers.keys(), roots.keys(), trust_v3.as_ref())?,
            NodeIdentities::new(),
            gate.legacy,
        ),
    };
    if dir.is_expired(now_unix) {
        return Err(SelectError::Expired);
    }
    if dir.generation < min_generation {
        return Err(SelectError::Rollback {
            got: dir.generation,
            min: min_generation,
        });
    }
    Ok((dir, identities))
}

/// The book of every node of `dir` its `/v3` `descriptors` name with a
/// composite identity ([`crate::warren_node_identity`]), by the relay id of
/// the node.
fn node_identities_of(
    dir: &VerifiedMultiHopDirectory,
    descriptors: &[NodeDescriptorV3],
) -> NodeIdentities {
    let row = crate::warren_node_identity::node_row();
    let mut book = NodeIdentities::new();
    for node in crate::warren_node_identity::named_nodes(dir, descriptors) {
        book.insert(node.relay_id, NodeIdentity::new(node.keys, row.clone()));
    }
    book
}

/// Whether the exit of directory node `idx` offers a seal at or above
/// `floor` under its operational signature, as the supervisor's dial reads it.
fn exit_offers_floor(dir: &VerifiedMultiHopDirectory, idx: usize, floor: KemSuite) -> bool {
    warrenguard_multihop::negotiate_seal_suite(&dir.operational_pubkey, &dir.nodes[idx].exit, floor)
        .is_ok()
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
    floor: KemSuite,
) -> Option<SelectedCircuit> {
    // The diversity rule is the shared neutral one, and the pick is the shared
    // path-aware selector fed by the client-measured entry RTTs (None on empty
    // pairs). No advisory on iOS yet: Swift owns HTTP and does not fetch
    // `/v1/path-quality`, and an absent advisory is neutral. With an empty
    // store this is bit-identical to the legacy `pick_circuit_by_weight`.
    let mut pairs = valid_circuits(dir, entry_country, exit_country, avoid);
    pairs.retain(|&(_, x)| exit_offers_floor(dir, x, floor));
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
    floor: KemSuite,
) -> Option<SelectedCircuit> {
    let matching: Vec<usize> = dir
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| country_matches(exit_country, &n.country))
        .filter(|(_, n)| !avoid.contains(n.exit.exit_id.as_bytes()))
        .map(|(i, _)| i)
        .filter(|&i| exit_offers_floor(dir, i, floor))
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
    reachable: EntryProbe,
    floor: KemSuite,
}

impl CircuitRetarget {
    /// Start from the circuit the session dialed first. `avoid_ttl_secs` is
    /// the engine's drained-exit avoid window; `reachable` is the probe every
    /// move selects through, so a refusal (the engine reports an entry it
    /// cannot route as one) is never answered with an unroutable entry.
    /// `floor` is the session's seal floor, which every move selects under.
    // The same selection inputs as `select_circuit`, plus the avoid window.
    #[expect(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        dir: VerifiedMultiHopDirectory,
        two_hop: bool,
        entry_country: &str,
        exit_country: &str,
        current: &SelectedCircuit,
        avoid_ttl_secs: u64,
        reachable: EntryProbe,
        floor: KemSuite,
    ) -> Self {
        Self {
            dir,
            two_hop,
            entry_country: entry_country.to_owned(),
            exit_country: exit_country.to_owned(),
            relay_id: current.relay.relay_id,
            exit_id: *current.exit.exit_id.as_bytes(),
            avoided: Vec::new(),
            avoid_ttl_secs,
            reachable,
            floor,
        }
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

    /// The circuit to move to after the engine reported a refused dial on
    /// the circuit of `relay_id` and `exit_id`, naming `hop`.
    ///
    /// A refusal by the entry is [`Self::on_refusal`]'s. A refusal by the
    /// exit is the engine's verdict that the exit's signed descriptor offers
    /// no seal at the floor, computed before any packet leaves, so unlike a
    /// refusal on the path it may move the exit, as a sealed drain advisory
    /// does: to another exit the user's location allows, or `None` when there
    /// is none, and the supervisor then stops on the refusal.
    pub fn on_dial_refused(
        &mut self,
        hop: warrenguard_transport::multihop::DialRefusedHop,
        relay_id: &[u8; 16],
        exit_id: [u8; 16],
        entry_rtt: &RttCache,
        now_unix: u64,
        admits: impl Fn(&SelectedCircuit) -> bool,
    ) -> Option<SelectedCircuit> {
        match hop {
            warrenguard_transport::multihop::DialRefusedHop::Entry => {
                self.on_refusal(relay_id, entry_rtt, now_unix, admits)
            }
            warrenguard_transport::multihop::DialRefusedHop::Exit => {
                self.on_drain(exit_id, entry_rtt, now_unix, admits)
            }
        }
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
                    self.floor,
                )
            } else {
                select_one_hop(
                    &self.dir,
                    &self.exit_country,
                    &avoid,
                    self.reachable,
                    self.floor,
                )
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

// The signed client floor helpers below mirror `warren-app-routes`'
// `client_floor` module, which the desktop and Android engines share:
// warren-ios does not depend on that crate, so it carries its own copy.

/// The three floor fields of the tunnel's supervisor configuration
/// (`min_suite`, `min_tls_kx`, `signed_floors`).
pub(crate) struct SessionFloors {
    pub(crate) min_suite: KemSuite,
    /// Classical until the signed floor of a verified directory raises it,
    /// once every exit of the environment negotiates the hybrid.
    pub(crate) min_tls_kx: KxFloor,
    /// The engine's process holder, raised by the signed floor of each
    /// directory a connect dials from ([`adopt_directory_floor`]) and read
    /// on every dial.
    pub(crate) signed_floors: Option<SharedClientFloors>,
}

impl SessionFloors {
    /// The floors the next dial starts under, as the supervisor computes
    /// them (`SupervisorConfig::dial_floors`).
    #[cfg(test)]
    fn at_dial(&self) -> ClientFloors {
        ClientFloors::compiled(self.min_suite, self.min_tls_kx)
            .raised_by(self.signed_floors.as_ref())
    }
}

/// The floor fields of a session sealed at `min_suite` or above.
pub(crate) fn session_floors(min_suite: KemSuite) -> SessionFloors {
    SessionFloors {
        min_suite,
        min_tls_kx: KxFloor::Classical,
        signed_floors: Some(SharedClientFloors::process().clone()),
    }
}

/// The seal floor a connect selects and seals at: the post-quantum setting's
/// floor, never below the one a verified directory raised.
pub(crate) fn connect_seal_floor(require_pq: bool) -> KemSuite {
    let setting = if require_pq {
        KemSuite::DEFAULT_FLOOR
    } else {
        KemSuite::Dhkem
    };
    setting.max(SharedClientFloors::process().current().seal())
}

/// Raise this process's floors from the signed floor of `dir`, the verified
/// directory a connect dials from.
pub(crate) fn adopt_directory_floor(dir: &VerifiedMultiHopDirectory) -> SignedFloorOutcome {
    apply_directory_floor(SharedClientFloors::process(), dir)
}

/// Raise `floors` from the signed floor `dir` carries: a member above its
/// floor raises it, one at or below it is ignored, and one this build cannot
/// read is refused alone and logged, the build being outdated for it.
fn apply_directory_floor(
    floors: &SharedClientFloors,
    dir: &VerifiedMultiHopDirectory,
) -> SignedFloorOutcome {
    let floor = dir.client_floor.as_ref();
    let outcome = floors.apply_signed(
        floor.and_then(|f| f.min_seal_suite),
        floor.and_then(|f| f.min_tls_kx.as_deref()),
    );
    if outcome.refused() {
        tracing::warn!(
            "signed client floor: the directory names a floor this build does not know; \
             that member is ignored until the app is updated"
        );
    }
    if outcome.raised() {
        let now = floors.current();
        tracing::info!(
            seal = ?now.seal(),
            tls_kx = now.tls_kx().name(),
            "signed client floor raised"
        );
    }
    outcome
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use ed25519_dalek::{Signer, SigningKey};
    use warren_discovery_core::{NodeEntry, pick_circuit_by_weight};
    use warrenguard_multihop::{
        ExitDescriptorSigned, ExitId, MLKEM768_ENCAPS_KEY_LEN, RelayDescriptorSigned,
        exit_descriptor_signing_payload, exit_descriptor_signing_payload_pq,
        relay_descriptor_signing_payload, sign_node_attestation,
    };
    use warrenguard_transport::multihop::DialRefusedHop;

    use super::*;

    const NOW: u64 = 1_000_000;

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

    #[test]
    fn a_circuit_seals_to_the_key_the_exit_list_held_certifies_for_its_exit() {
        use warrenguard_multihop::directory_chain_v3::TypedKey;
        use warrenguard_multihop::seal_rotation::{SealRotationStatement, SignedSealRotation};
        let op = op_key();
        let d = dir(vec![
            node(&op, 0x3a, "DE", 1, 1),
            node(&op, 0x3c, "NL", 2, 1),
        ]);
        let node_key = SigningKey::from_bytes(&[0x3d; 32]);
        let mut rotating = circuit_from(&d, 0, 0);
        rotating.exit.exit_ed25519_pubkey = node_key.verifying_key().to_bytes();
        let unnamed = circuit_from(&d, 1, 1);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock after the epoch")
            .as_secs();
        let rotated = [0x3b; 32];
        // The only test of this crate that writes the process holder: the exit
        // it certifies is named by no other circuit here.
        adopt_seal_rotations(vec![
            SignedSealRotation::sign(
                SealRotationStatement {
                    node_id: *rotating.exit.exit_id.as_bytes(),
                    seal_keys: vec![TypedKey {
                        id: KemSuite::FROZEN_CLASSICAL.id(),
                        public_key: rotated.to_vec(),
                    }],
                    not_before: now - 60,
                    not_after: now + 3600,
                },
                &node_key,
            )
            .to_bytes(),
        ]);

        assert_eq!(rotating.seal_keys().classical, rotated);
        assert_eq!(
            unnamed.seal_keys().classical,
            unnamed.exit.exit_x25519_multihop_pubkey
        );
    }

    fn certifying(
        node_key: &SigningKey,
        exit: &ExitDescriptorSigned,
        rotated: [u8; 32],
    ) -> Vec<u8> {
        use warrenguard_multihop::directory_chain_v3::TypedKey;
        use warrenguard_multihop::seal_rotation::{SealRotationStatement, SignedSealRotation};
        SignedSealRotation::sign(
            SealRotationStatement {
                node_id: *exit.exit_id.as_bytes(),
                seal_keys: vec![TypedKey {
                    id: KemSuite::FROZEN_CLASSICAL.id(),
                    public_key: rotated.to_vec(),
                }],
                not_before: NOW - 60,
                not_after: NOW + 3600,
            },
            node_key,
        )
        .to_bytes()
    }

    #[test]
    fn a_redial_of_an_exit_a_circuit_sealed_to_takes_the_key_a_later_list_certifies() {
        let op = op_key();
        let d = dir(vec![node(&op, 0x31, "DE", 1, 1)]);
        let node_key = SigningKey::from_bytes(&[0x32; 32]);
        let mut circuit = circuit_from(&d, 0, 0);
        circuit.exit.exit_ed25519_pubkey = node_key.verifying_key().to_bytes();
        let holder = SealHolder::new();
        holder.adopt(vec![certifying(&node_key, &circuit.exit, [0x33; 32])]);
        let _ = holder.seal(&circuit, NOW);

        holder.adopt(vec![certifying(&node_key, &circuit.exit, [0x34; 32])]);

        assert_eq!(
            holder
                .redial(circuit.exit.exit_id.as_bytes(), NOW)
                .map(|keys| keys.classical),
            Some([0x34; 32]),
            "the exit erased the key the session began with"
        );
    }

    #[test]
    fn a_redial_of_an_exit_no_circuit_sealed_to_keeps_its_target_keys() {
        let holder = SealHolder::new();

        assert!(holder.redial(&[0x35; 16], NOW).is_none());
    }

    #[test]
    fn the_source_hands_a_supervisor_dial_the_keys_held_for_the_exit_of_a_circuit() {
        let op = op_key();
        let d = dir(vec![node(&op, 0x36, "DE", 1, 1)]);
        let circuit = circuit_from(&d, 0, 0);
        let target = warrenguard_transport::supervisor::CircuitTarget {
            relay: std::sync::Arc::new(circuit.relay.clone()),
            exit_id: circuit.exit.exit_id,
            exit_x25519_multihop_pubkey: [0x01; 32],
            exit_mlkem768_pubkey: None,
        };
        let source = seal_key_source();

        let _ = circuit.seal_keys();

        assert_eq!(
            source(&target).map(|keys| keys.classical),
            Some(circuit.exit.exit_x25519_multihop_pubkey)
        );
    }

    /// A network that routes every entry.
    fn every_entry(_: &VerifiedMultiHopDirectory, candidates: &[usize]) -> Vec<usize> {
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
        let first = select_two_hop(
            &d,
            "",
            "nl",
            &RttCache::new(),
            NOW,
            &[],
            None,
            every_entry,
            KemSuite::Dhkem,
        )
        .expect("circuit");
        assert_eq!(
            first.relay.relay_id, [1; 16],
            "precondition: RO ranks first"
        );

        let routed = select_two_hop(
            &d,
            "",
            "nl",
            &RttCache::new(),
            NOW,
            &[],
            None,
            not_ro_or_fr,
            KemSuite::Dhkem,
        )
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
            KemSuite::Dhkem,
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
        let routed =
            select_one_hop(&d, "", &[], not_ro_or_fr, KemSuite::Dhkem).expect("DE is routable");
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

    /// [`node`] with an ML-KEM key its operational signature covers.
    fn sealed_node(op: &SigningKey, tag: u8, country: &str, asn: u32, weight: u64) -> NodeEntry {
        let mut n = node(op, tag, country, asn, weight);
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

    #[test]
    fn automatic_selection_leaves_out_an_exit_without_a_suite_at_or_above_the_floor() {
        let op = op_key();
        // DE is the heaviest node and offers the classical seal alone.
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            sealed_node(&op, 2, "nl", 2, 10),
            sealed_node(&op, 3, "fr", 3, 10),
        ]);
        let floor = KemSuite::DEFAULT_FLOOR;

        let one_hop = select_circuit(
            &d,
            false,
            "",
            "",
            &RttCache::new(),
            NOW,
            &[],
            every_entry,
            floor,
        )
        .expect("a sealed node serves");
        let two_hop = select_circuit(
            &d,
            true,
            "",
            "",
            &RttCache::new(),
            NOW,
            &[],
            every_entry,
            floor,
        )
        .expect("a sealed exit serves");
        let pinned_de = select_circuit(
            &d,
            false,
            "",
            "de",
            &RttCache::new(),
            NOW,
            &[],
            every_entry,
            floor,
        );

        assert_ne!(*one_hop.exit.exit_id.as_bytes(), [1; 16]);
        assert_ne!(*two_hop.exit.exit_id.as_bytes(), [1; 16]);
        assert!(
            pinned_de.is_none(),
            "the pinned country has no exit at the floor"
        );
    }

    /// A retarget on a one-hop circuit through node `current` of `d`, as a
    /// session holds it once the engine refused that node's exit.
    fn retarget_on(
        d: &VerifiedMultiHopDirectory,
        current: usize,
        exit_country: &str,
    ) -> CircuitRetarget {
        CircuitRetarget::new(
            d.clone(),
            false,
            "",
            exit_country,
            &circuit_from(d, current, current),
            600,
            every_entry,
            KemSuite::DEFAULT_FLOOR,
        )
    }

    #[test]
    fn a_session_stopped_on_a_floor_refusal_reconnects_through_another_exit_when_the_choice_was_automatic()
     {
        let op = op_key();
        // DE offers the classical seal alone: a directory that changed under
        // the session, which the engine refuses to dial under the floor.
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            sealed_node(&op, 2, "nl", 2, 10),
            sealed_node(&op, 3, "fr", 3, 10),
        ]);
        let mut retarget = retarget_on(&d, 0, "");
        let refused = |retarget: &mut CircuitRetarget| {
            retarget.on_dial_refused(
                DialRefusedHop::Exit,
                &[1; 16],
                [1; 16],
                &RttCache::new(),
                NOW,
                |_| true,
            )
        };

        let moved = refused(&mut retarget).expect("another exit offers the seal at the floor");

        assert_ne!(*moved.exit.exit_id.as_bytes(), [1; 16]);
        assert!(
            moved.signed_mlkem768_pubkey().is_some(),
            "the session moves to an exit it can seal post-quantum"
        );
        assert_eq!(retarget.exit_id(), *moved.exit.exit_id.as_bytes());
        assert!(
            refused(&mut retarget).is_none(),
            "a late report of the exit already left moves nothing"
        );
    }

    #[test]
    fn a_pinned_exit_below_the_floor_ends_with_a_named_reason_and_is_not_replaced() {
        let op = op_key();
        let d = dir(vec![
            node(&op, 1, "de", 1, 1_000),
            sealed_node(&op, 2, "nl", 2, 10),
        ]);
        let mut pinned_de = retarget_on(&d, 0, "de");

        assert!(
            pinned_de
                .on_dial_refused(
                    DialRefusedHop::Exit,
                    &[1; 16],
                    [1; 16],
                    &RttCache::new(),
                    NOW,
                    |_| true
                )
                .is_none(),
            "no exit of the pinned country offers the floor: the session stops"
        );
        assert_eq!(pinned_de.exit_id(), [1; 16], "the pinned exit is kept");
        let refused = |exit_country| {
            selection_refused_by_floor(
                &d,
                false,
                "",
                exit_country,
                &RttCache::new(),
                NOW,
                every_entry,
                KemSuite::DEFAULT_FLOOR,
            )
        };
        assert!(refused("de"), "the pin names an exit that must be updated");
        assert!(!refused(""), "an automatic choice has an exit at the floor");
        assert!(
            !refused("se"),
            "a country with no exit at all is not the floor's"
        );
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

    fn dir_with_floor(min_seal_suite: Option<u16>, min_tls_kx: &str) -> VerifiedMultiHopDirectory {
        let mut directory = dir(Vec::new());
        directory.client_floor = Some(warren_discovery_core::ClientFloorV3 {
            min_seal_suite,
            min_tls_kx: Some(min_tls_kx.to_owned()),
        });
        directory
    }

    /// Through the process holder the tunnel's supervisor reads
    /// (`warren_tunnel_ffi` takes its floor fields from [`session_floors`]).
    /// Only the key-exchange floor is raised, which no exit of these tests
    /// is below, so the process-wide raise disturbs no other test.
    #[test]
    fn a_directory_raising_the_key_exchange_floor_makes_the_next_dial_hybrid() {
        let dial = || session_floors(connect_seal_floor(true)).at_dial().tls_kx();
        assert_eq!(
            session_floors(KemSuite::Dhkem).min_tls_kx,
            KxFloor::Classical
        );

        assert!(!adopt_directory_floor(&dir_with_floor(None, "hybrid")).refused());
        assert_eq!(dial(), KxFloor::Hybrid);

        let later = adopt_directory_floor(&dir_with_floor(None, "classical"));
        assert_eq!(
            later.tls_kx,
            Some(Ok(warrenguard_transport::KxFloorChange::Kept))
        );
        assert_eq!(
            dial(),
            KxFloor::Hybrid,
            "a later directory naming the classical floor leaves the next dial hybrid"
        );
    }

    #[test]
    fn an_unknown_floor_member_is_refused_alone() {
        use warrenguard_transport::{ClientFloors, KxFloor};
        let floors =
            SharedClientFloors::new(ClientFloors::compiled(KemSuite::Dhkem, KxFloor::Classical));
        let outcome = apply_directory_floor(
            &floors,
            &dir_with_floor(Some(KemSuite::XWing768.id()), "hybrid-1024"),
        );
        assert!(outcome.refused() && outcome.raised());
        assert_eq!(
            floors.current(),
            ClientFloors::compiled(KemSuite::XWing768, KxFloor::Classical)
        );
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
            let picked =
                select_one_hop(&d, "", &[], every_entry, KemSuite::Dhkem).map(|c| c.relay.relay_id);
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
        let baseline = select_two_hop(
            &d,
            "",
            "nl",
            &RttCache::new(),
            NOW,
            &[],
            None,
            every_entry,
            KemSuite::Dhkem,
        )
        .expect("circuit");
        assert_eq!(
            baseline.relay.relay_id, [1; 16],
            "precondition: id tie-break"
        );
        let mut store = RttCache::new();
        store.record([2; 32], 200, NOW);
        store.record([3; 32], 15, NOW);
        let biased = select_two_hop(
            &d,
            "",
            "nl",
            &store,
            NOW,
            &[],
            None,
            every_entry,
            KemSuite::Dhkem,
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
            let got = select_two_hop(
                &d,
                "",
                "nl",
                &RttCache::new(),
                NOW,
                &[],
                None,
                every_entry,
                KemSuite::Dhkem,
            )
            .map(|c| (c.relay.relay_id, *c.exit.exit_id.as_bytes()));
            assert_eq!(got, legacy, "weights {weights:?}");
        }
    }

    #[test]
    fn selected_circuit_carries_the_directory_trust_context() {
        let op = op_key();
        let d = dir(vec![node(&op, 1, "de", 1, 100), node(&op, 3, "nl", 3, 100)]);
        let c = select_two_hop(
            &d,
            "",
            "nl",
            &RttCache::new(),
            NOW,
            &[],
            None,
            every_entry,
            KemSuite::Dhkem,
        )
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
            KemSuite::Dhkem,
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
            KemSuite::Dhkem,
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
        let first = select_circuit(
            &d,
            false,
            "",
            "",
            &RttCache::new(),
            NOW,
            &[],
            every_entry,
            KemSuite::Dhkem,
        )
        .expect("circuit");
        let mut retarget = CircuitRetarget::new(
            d.clone(),
            false,
            "",
            "",
            &first,
            TTL,
            every_entry,
            KemSuite::Dhkem,
        );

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

    /// Every environment pins keys, so the refusal is the parser's and never
    /// the unprovisioned anchor's.
    #[test]
    fn every_build_rejects_unparseable_json() {
        for env in warren_product_env::ALL {
            let refused = verify_directory_for(env, "not json", NOW, 0);

            assert!(
                matches!(refused, Err(SelectError::Verify(_))),
                "{}: got {refused:?}",
                env.name()
            );
        }
    }

    /// `verify_generation` refuses exactly what the compiled environment's
    /// `verify_directory` refuses.
    #[test]
    fn verify_generation_refuses_what_verify_directory_refuses() {
        let directory = verify_directory("not json", NOW, 0).expect_err("refused");
        let generation = verify_generation("not json", NOW, 0).expect_err("refused");

        assert_eq!(
            std::mem::discriminant(&generation),
            std::mem::discriminant(&directory)
        );
    }

    /// The `/v3` read of the tunnel: what it hands Swift, which reads `/v2`
    /// on `Legacy` alone.
    mod v3 {
        use std::collections::HashMap;
        use std::sync::Mutex;

        use warren_discovery_core::suite_types::{
            AnchorKey, HolderSeed, KeyClass, KeyPurpose, PolicyRow, SigAlg, SigPolicy,
            SigningKey as CompositeKey, TrustAnchor,
        };
        use warren_discovery_core::test_helpers::{DirectoryV3Signers, mint_directory_v3_json};
        use warren_discovery_core::{DirectoryTrustV3, EnvelopeTrust, MULTIHOP_DIRECTORY_PATH_V3};
        use warren_product_env::Anchor;
        use warren_product_env::followed::test_helpers::{
            MemoryStore, floor_at, follower_trusting, follower_trusting_kept,
        };
        use warren_product_env::followed::{AnchorFollower, Answer, Floor};

        use super::super::{DirectoryV3Read, RollbackGate, SelectError, read_v3};
        use super::NOW;

        fn composite(class: &'static str, seed: u8) -> CompositeKey {
            CompositeKey::derive(
                &HolderSeed::from_bytes([seed; 32]),
                KeyClass::new(class).expect("a key class"),
                SigAlg::ANCHOR,
                KeyPurpose::Objects,
            )
            .expect("a composite key")
        }

        fn trust(key: &CompositeKey) -> EnvelopeTrust {
            EnvelopeTrust {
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
                .expect("a hybrid row"),
            }
        }

        /// A stack signing its directory under `server` and `root`, and the
        /// fresh followers of a build shipped at the stack's own anchors.
        struct Stack {
            server: CompositeKey,
            root: CompositeKey,
            followers: (&'static AnchorFollower, &'static AnchorFollower),
            answer: Mutex<HashMap<String, (u16, String)>>,
        }

        impl Stack {
            fn new() -> Self {
                let (server, root) = (composite("server", 6), composite("root", 4));
                let followers = (
                    follower_trusting(Anchor::ServerKey, &trust(&server), None),
                    follower_trusting(Anchor::MultihopRoot, &trust(&root), None),
                );
                Self {
                    server,
                    root,
                    followers,
                    answer: Mutex::new(HashMap::new()),
                }
            }

            /// A directory of generation `generation`, its envelope signed
            /// by `server`.
            fn directory(&self, server: &CompositeKey, generation: u64) -> String {
                mint_directory_v3_json(
                    &DirectoryV3Signers {
                        root: &self.root,
                        operational: &composite("operational", 5),
                        operational_legacy: &ed25519_dalek::SigningKey::from_bytes(&[0x02; 32]),
                        server,
                    },
                    generation,
                    NOW - 10,
                    NOW + 3_600,
                )
            }

            fn serve(&self, status: u16, body: String) {
                self.answer
                    .lock()
                    .expect("answers")
                    .insert(MULTIHOP_DIRECTORY_PATH_V3.to_owned(), (status, body));
            }

            /// A read whose high-water mark is `generation`, taken under
            /// the anchors the stack's followers hold.
            async fn read(&self, generation: u64) -> DirectoryV3Read {
                self.read_past(&Floor::new(vec![1, 1], generation)).await
            }

            async fn read_past(&self, high_water: &Floor) -> DirectoryV3Read {
                self.read_checked_past(high_water, |_| true).await
            }

            /// [`Self::read`], the dial's check of the copy being
            /// `dial_accepts`.
            async fn read_checked(
                &self,
                generation: u64,
                dial_accepts: impl Fn(&str) -> bool,
            ) -> DirectoryV3Read {
                self.read_checked_past(&Floor::new(vec![1, 1], generation), dial_accepts)
                    .await
            }

            async fn read_checked_past(
                &self,
                high_water: &Floor,
                dial_accepts: impl Fn(&str) -> bool,
            ) -> DirectoryV3Read {
                let get = |path: String| {
                    let (status, body) = self
                        .answer
                        .lock()
                        .expect("answers")
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, String::new()));
                    std::future::ready(Answer::Http { status, body })
                };
                read_v3(
                    Some(self.followers.0),
                    Some(self.followers.1),
                    &get,
                    NOW,
                    high_water,
                    dial_accepts,
                )
                .await
            }
        }

        #[tokio::test]
        async fn a_v3_directory_under_the_followed_anchors_is_handed_on_verbatim() {
            let stack = Stack::new();
            let body = stack.directory(&stack.server, 9);
            stack.serve(200, body.clone());

            assert_eq!(
                stack.read(0).await,
                DirectoryV3Read::Verified {
                    body,
                    generation: 9
                }
            );
        }

        #[tokio::test]
        async fn a_v3_directory_past_the_generations_swift_holds_is_refused_and_marks_nothing() {
            let stack = Stack::new();
            stack.serve(200, stack.directory(&stack.server, u64::MAX));

            assert_eq!(stack.read(0).await, DirectoryV3Read::Refused);
            assert!(!stack.followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
        }

        #[tokio::test]
        async fn a_v3_copy_the_dial_check_refuses_is_refused_and_marks_nothing() {
            let stack = Stack::new();
            stack.serve(200, stack.directory(&stack.server, 9));

            assert_eq!(
                stack.read_checked(0, |_| false).await,
                DirectoryV3Read::Refused
            );
            assert!(
                !stack.followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3),
                "the dial's check runs inside the read, before the route is marked"
            );
        }

        #[tokio::test]
        async fn a_v3_directory_below_the_floor_of_its_route_is_refused_and_marks_nothing() {
            // A run of this process took generation 10 from the route.
            let mut stack = Stack::new();
            let seen = MemoryStore::default();
            stack.followers.0 = follower_trusting_kept(
                Anchor::ServerKey,
                &trust(&stack.server),
                Some(Box::new(seen.clone())),
                // Under the server and root anchors of the stack, both at
                // generation 1.
                Some(Box::new(floor_at(MULTIHOP_DIRECTORY_PATH_V3, &[1, 1], 10))),
            );
            stack.serve(200, stack.directory(&stack.server, 9));

            assert_eq!(stack.read(0).await, DirectoryV3Read::Refused);
            assert_eq!(seen.routes(), None, "a rolled-back copy marks nothing");
        }

        #[tokio::test]
        async fn a_forged_v3_directory_is_refused_and_never_a_legacy_read() {
            let stack = Stack::new();
            stack.serve(200, stack.directory(&composite("server", 0x41), 9));

            assert_eq!(stack.read(0).await, DirectoryV3Read::Refused);
        }

        #[tokio::test]
        async fn a_404_before_any_verified_v3_directory_is_a_legacy_read() {
            let stack = Stack::new();
            stack.serve(404, String::new());

            assert_eq!(stack.read(0).await, DirectoryV3Read::Legacy);
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_directory_is_refused() {
            let stack = Stack::new();
            stack.serve(200, stack.directory(&stack.server, 9));
            assert!(matches!(
                stack.read(0).await,
                DirectoryV3Read::Verified { .. }
            ));
            stack.serve(404, String::new());

            assert_eq!(stack.read(0).await, DirectoryV3Read::Refused);
        }

        #[tokio::test]
        async fn a_server_error_is_refused_and_never_a_legacy_read() {
            let stack = Stack::new();
            stack.serve(500, String::new());

            assert_eq!(stack.read(0).await, DirectoryV3Read::Refused);
        }

        #[tokio::test]
        async fn a_v3_directory_below_the_high_water_mark_is_refused_and_marks_nothing() {
            let stack = Stack::new();
            stack.serve(200, stack.directory(&stack.server, 9));

            assert_eq!(stack.read(10).await, DirectoryV3Read::Refused);
            assert!(!stack.followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
        }

        #[tokio::test]
        async fn a_high_water_mark_saved_under_a_retired_root_binds_no_more_after_the_rotation() {
            // The mark of generation 10 was saved while the multihop root
            // stood at generation 0; the followers now hold its successor.
            let stack = Stack::new();
            let body = stack.directory(&stack.server, 9);
            stack.serve(200, body.clone());

            assert_eq!(
                stack.read_past(&Floor::new(vec![1, 0], 10)).await,
                DirectoryV3Read::Verified {
                    body,
                    generation: 9
                }
            );
        }

        #[test]
        fn a_v3_copy_the_tunnel_dials_is_held_to_the_mark_under_the_anchors_it_verified_under() {
            let stack = Stack::new();
            let json = stack.directory(&stack.server, 9);
            let verify = |high_water: Floor| {
                // An environment that pins keys: the verdict is the gate's,
                // never the unprovisioned anchor's.
                super::super::verify_directory_naming_nodes_for(
                    warren_product_env::ProductEnv::Beta,
                    Some(DirectoryTrustV3 {
                        server: trust(&stack.server),
                        root: trust(&stack.root),
                    }),
                    &json,
                    NOW,
                    RollbackGate::of(&high_water, &[1, 1]),
                )
                .map(|(dir, _)| dir.generation)
            };

            let bound = verify(Floor::new(vec![1, 1], 10));
            assert!(
                matches!(bound, Err(SelectError::Rollback { got: 9, min: 10 })),
                "got {bound:?}"
            );
            assert_eq!(
                verify(Floor::new(vec![1, 0], 10)).ok(),
                Some(9),
                "a mark set under the retired root binds no more"
            );
        }

        #[test]
        fn the_outcome_crosses_the_ffi_in_the_shape_swift_decodes() {
            let verified = DirectoryV3Read::Verified {
                body: "{}".to_owned(),
                generation: 9,
            };
            assert_eq!(
                serde_json::to_string(&verified).expect("rendered"),
                r#"{"outcome":"verified","body":"{}","generation":9}"#
            );
            for (read, outcome) in [
                (DirectoryV3Read::Legacy, "legacy"),
                (DirectoryV3Read::Refused, "refused"),
                (DirectoryV3Read::Unanswered, "unanswered"),
            ] {
                assert_eq!(
                    serde_json::to_string(&read).expect("rendered"),
                    format!(r#"{{"outcome":"{outcome}"}}"#)
                );
            }
        }
    }
}

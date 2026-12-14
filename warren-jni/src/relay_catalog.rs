//! The relay catalogue the Kotlin side reads (`WarrenJni.listRelays`): one row
//! per verified exit, in the schema `RelayInfo` decodes. Host-tested here
//! because the JNI export that serves it only compiles for Android.

use warren_discovery_core::{Candidacy, ListJudge, ListVersion, VerifiedRelayList, WarrenRelay};
use warrenguard_wire::{PUBKEY_LEN, WarrenPubkey};

/// Projects each verified exit to its Kotlin row: `exit_id`,
/// `exit_pubkey_hex`, `endpoint` (the first entry address, the Kotlin schema
/// being single-endpoint), `country`, `city`, `active`, `weight`, `name`,
/// the fleet name the exit is shown by (`null` for an unnamed node), `stale`,
/// the list's mark that the API stopped hearing the exit, `read_at_unix`,
/// when the list was read from the API, `expires_at_unix`, the list's
/// signed expiry, and `evicted`, the keys (hex) of the exits the list names
/// as evicted, listed or not. The dial judges the rows on the last four
/// (`crate::exit_pin`), at its own time.
pub(crate) fn project_relays(
    relays: &[WarrenRelay],
    evicted: &[WarrenPubkey],
    read_at_unix: u64,
    expires_at_unix: u64,
) -> Vec<serde_json::Value> {
    let evicted: Vec<String> = evicted.iter().map(WarrenPubkey::to_hex).collect();
    relays
        .iter()
        .map(|r| {
            let endpoint = r
                .endpoint_addr()
                .ip_addrs()
                .next()
                .map(|sa| sa.to_string())
                .unwrap_or_else(|| "0.0.0.0:443".to_owned());
            serde_json::json!({
                "exit_id": r.exit_id().to_hex(),
                "exit_pubkey_hex": r.endpoint_id().to_hex(),
                "endpoint": endpoint,
                "country": r.location().country_code(),
                "city": r.location().city(),
                "active": r.is_active(),
                "weight": r.weight(),
                "name": r.fleet_name(),
                "stale": r.is_stale(),
                "read_at_unix": read_at_unix,
                "expires_at_unix": expires_at_unix,
                "evicted": evicted,
            })
        })
        .collect()
}

/// What `listRelaysOutsideTunnel` answers: whether the read replaced the list
/// held (a verified list newer than it, [`admit`]), and the rows served
/// (`relays_json`, a `listRelays` array). Rows that are not an array read as
/// none.
pub(crate) fn read_envelope(answered: bool, relays_json: &str) -> String {
    let relays = serde_json::from_str::<Vec<serde_json::Value>>(relays_json).unwrap_or_default();
    serde_json::json!({ "answered": answered, "relays": relays }).to_string()
}

/// The fleet a newly read list is judged over: the exit keys of the signed
/// multihop directory when one is held, otherwise those of the last list
/// served (its `exit_pubkey_hex` rows).
pub(crate) fn reference_fleet(
    directory_keys: Option<Vec<[u8; PUBKEY_LEN]>>,
    last_good: Option<&str>,
) -> Vec<[u8; PUBKEY_LEN]> {
    if let Some(keys) = directory_keys.filter(|keys| !keys.is_empty()) {
        return keys;
    }
    last_good
        .and_then(|json| serde_json::from_str::<Vec<serde_json::Value>>(json).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(|row| {
            hex::decode(row["exit_pubkey_hex"].as_str()?)
                .ok()?
                .try_into()
                .ok()
        })
        .collect()
}

/// Whether `listRelays` keeps serving the list it holds rather than `fresh`,
/// a verified read, by the contract's rule for an exit the list drops
/// ([`ListJudge`] over `reference`): a dropped exit is withdrawn while the new
/// list still shows at least half the reference fleet fresh, and nothing is
/// known of it when most of the fleet left at once. That shape says the API
/// stopped recording heartbeats (2026-08-29), not that the exits died, so the
/// held list keeps serving the dials. A list that lists no exit is its limit
/// case. An exit the list names as `evicted` left the fleet: its absence is
/// no sign of a stall.
pub(crate) fn keeps_held_list(
    fresh: &[WarrenRelay],
    reference: &[[u8; PUBKEY_LEN]],
    expired: bool,
    evicted: &[WarrenPubkey],
) -> bool {
    let listed: std::collections::HashSet<[u8; PUBKEY_LEN]> = fresh
        .iter()
        .map(|relay| *relay.endpoint_id().as_bytes())
        .collect();
    let judge = ListJudge::new(
        reference.iter().copied(),
        fresh
            .iter()
            .map(|relay| (*relay.endpoint_id().as_bytes(), relay.marks())),
        0,
        expired,
    )
    .with_evicted(evicted);
    reference
        .iter()
        .any(|key| !listed.contains(key) && judge.candidacy(key) == Candidacy::Unknown)
}

/// The list `listRelays` serves, and the version a later read is ordered
/// against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeldList {
    /// The rows served, a `listRelays` array, each carrying the list's read
    /// time and signed expiry.
    pub json: String,
    /// The held list's version: only a newer read replaces it.
    pub version: ListVersion,
    /// The seal rotation statements the list carries, which the sessions of
    /// this process seal to once it is held
    /// (`warren_app_routes::SealRotations`).
    pub seal_rotations: Vec<Vec<u8>>,
}

/// Why a verified read leaves the held list serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kept {
    /// The read is not newer than the held list (a shared cache re-serving it,
    /// or a rollback): it renews nothing, its read time included.
    NotNewer,
    /// Most of the fleet left the read at once ([`keeps_held_list`]).
    StallShape,
}

/// What a verified read does to the list held: the list that replaces it, or
/// why the held one keeps serving. A read replaces the held list only when it
/// is newer ([`ListVersion::is_newer_than`]) and does not have the stall
/// shape; with nothing held it is served whatever its shape, since an empty
/// catalogue would leave the dial nothing at all. `reference` is the fleet it
/// is judged over ([`reference_fleet`]), `now_unix` the read time its rows
/// carry.
pub(crate) fn admit(
    held: Option<&HeldList>,
    read: &VerifiedRelayList,
    reference: &[[u8; PUBKEY_LEN]],
    now_unix: u64,
) -> Result<HeldList, Kept> {
    let version = read.version();
    if !version.is_newer_than(held.map(|held| held.version)) {
        return Err(Kept::NotNewer);
    }
    let relays = read.relays.relays();
    if held.is_some()
        && keeps_held_list(relays, reference, read.is_expired(now_unix), &read.evicted)
    {
        return Err(Kept::StallShape);
    }
    let rows = project_relays(relays, &read.evicted, now_unix, read.expires_at);
    Ok(HeldList {
        json: serde_json::Value::Array(rows).to_string(),
        version,
        seal_rotations: read.seal_rotations.clone(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use warren_discovery_core::warren_types::{ExitId, SigningKey, WarrenPubkey};
    use warren_discovery_core::{
        JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode, sign_relay_list_v2,
        verify_signed_relay_list,
    };

    /// One exit in Helsinki, named by `seed`.
    pub(crate) fn node(seed: u8, name: Option<&str>) -> JsonNode {
        JsonNode {
            id: hex::encode(WarrenPubkey::from_bytes([seed; 32]).as_bytes()),
            exit_id: ExitId::from_bytes([seed; 16]),
            location: JsonLocation {
                country: "FI".to_owned(),
                city: "Helsinki".to_owned(),
            },
            weight: 100,
            active: true,
            egress: JsonEgress {
                ipv4: true,
                ipv6: false,
            },
            endpoints: vec![JsonEndpoint {
                addr: format!("198.51.100.{seed}"),
                family: "ipv4".to_owned(),
                listeners: vec![JsonListener {
                    port: 443,
                    transport: "quic".to_owned(),
                    alpn: "h3".to_owned(),
                }],
            }],
            cover_domain: None,
            port_forward: None,
            tcp_fallback: None,
            last_seen_unix: None,
            stale: None,
            name: name.map(str::to_owned),
            provider: None,
            virt: None,
            asn: None,
            attestation_hex: None,
            relay_descriptor: None,
            exit_descriptor: None,
            edge_cert_sha256: None,
        }
    }

    /// The app shows an exit by the fleet name the v11 list carries, and by
    /// nothing it invents when a node has none.
    #[test]
    fn each_row_carries_the_fleet_name_or_null() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let signed = sign_relay_list_v2(
            vec![node(5, Some("fi-hel-bveh1")), node(6, None)],
            &key,
            1,
            1_700_000_000,
            4_000_000_000,
        );
        let raw = serde_json::to_string(&signed).expect("serialize");
        let verified = verify_signed_relay_list(&raw, None).expect("verifies");

        let rows = project_relays(verified.relays.relays(), &[], 1_700_000_100, 4_000_000_000);

        assert_eq!(rows[0]["name"], "fi-hel-bveh1");
        assert!(rows[1]["name"].is_null());
        assert_eq!(rows[0]["city"], "Helsinki");
        assert_eq!(rows[0]["endpoint"], "198.51.100.5:443");
    }

    #[test]
    fn each_row_carries_its_stale_mark_and_the_read_time_of_its_list() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let mut dead = node(6, None);
        dead.stale = Some(true);
        let signed = sign_relay_list_v2(
            vec![node(5, None), dead],
            &key,
            1,
            1_700_000_000,
            4_000_000_000,
        );
        let raw = serde_json::to_string(&signed).expect("serialize");
        let verified = verify_signed_relay_list(&raw, None).expect("verifies");

        let rows = project_relays(verified.relays.relays(), &[], 1_700_000_100, 4_000_000_000);

        assert_eq!(rows[0]["stale"], false);
        assert_eq!(rows[1]["expires_at_unix"], 4_000_000_000_u64);
        assert_eq!(rows[1]["stale"], true);
        assert_eq!(rows[1]["read_at_unix"], 1_700_000_100);
        assert_eq!(rows[1]["active"], true, "the operator's word, unjudged");
    }

    /// The verified relays of a list carrying the exits of `seeds`, those of
    /// `stale` marked stale.
    fn listed(seeds: &[u8], stale: &[u8]) -> Vec<WarrenRelay> {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let nodes = seeds
            .iter()
            .map(|&seed| {
                let mut node = node(seed, None);
                node.stale = Some(stale.contains(&seed));
                node
            })
            .collect();
        let signed = sign_relay_list_v2(nodes, &key, 1, 1_700_000_000, 4_000_000_000);
        let raw = serde_json::to_string(&signed).expect("serialize");
        verify_signed_relay_list(&raw, None)
            .expect("verifies")
            .relays
            .relays()
            .to_vec()
    }

    fn fleet(seeds: &[u8]) -> Vec<[u8; 32]> {
        seeds.iter().map(|&seed| [seed; 32]).collect()
    }

    #[test]
    fn a_list_that_drops_one_exit_while_most_of_the_fleet_is_fresh_replaces_the_held_one() {
        // Dead past the API's window: the exit leaves the list, the rest is fresh.
        assert!(!keeps_held_list(
            &listed(&[1, 2, 3], &[]),
            &fleet(&[1, 2, 3, 4]),
            false,
            &[]
        ));
        // Exactly half the fleet fresh is still the ordinary case.
        assert!(!keeps_held_list(
            &listed(&[1, 2], &[]),
            &fleet(&[1, 2, 3, 4]),
            false,
            &[]
        ));
    }

    #[test]
    fn a_list_that_loses_most_of_the_fleet_at_once_keeps_the_held_one_serving() {
        // The API stopped recording heartbeats: most of the fleet left, or is
        // marked stale, in one read.
        assert!(keeps_held_list(
            &listed(&[1], &[]),
            &fleet(&[1, 2, 3, 4]),
            false,
            &[]
        ));
        assert!(keeps_held_list(
            &listed(&[1, 2, 3], &[2, 3]),
            &fleet(&[1, 2, 3, 4]),
            false,
            &[]
        ));
        // Its limit case: a list with no exit at all.
        assert!(keeps_held_list(&[], &fleet(&[1, 2]), false, &[]));
    }

    #[test]
    fn a_list_that_drops_nothing_or_has_nothing_to_be_judged_over_is_served() {
        assert!(!keeps_held_list(
            &listed(&[1, 2], &[1, 2]),
            &fleet(&[1, 2]),
            false,
            &[]
        ));
        assert!(!keeps_held_list(&[], &[], false, &[]));
    }

    /// A verified list of the exits of `seeds`, of `generation`, signed at
    /// `signed_at`.
    fn read(seeds: &[u8], generation: u64, signed_at: u64) -> VerifiedRelayList {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let nodes = seeds.iter().map(|&seed| node(seed, None)).collect();
        let signed = sign_relay_list_v2(nodes, &key, generation, signed_at, 4_000_000_000);
        let raw = serde_json::to_string(&signed).expect("serialize");
        verify_signed_relay_list(&raw, None).expect("verifies")
    }

    fn held(read: &VerifiedRelayList) -> HeldList {
        admit(None, read, &[], 1_700_000_500).expect("nothing held")
    }

    #[test]
    fn a_read_not_newer_than_the_held_list_never_replaces_it() {
        let held = held(&read(&[1, 2], 2, 1_700_000_000));

        for (generation, signed_at) in [(1, 1_700_000_900), (2, 1_700_000_000), (2, 1_699_999_999)]
        {
            assert_eq!(
                admit(
                    Some(&held),
                    &read(&[1, 2], generation, signed_at),
                    &fleet(&[1, 2]),
                    1_700_001_000
                ),
                Err(Kept::NotNewer),
                "generation {generation} signed at {signed_at}"
            );
        }
        let later = admit(
            Some(&held),
            &read(&[1, 2], 2, 1_700_000_001),
            &fleet(&[1, 2]),
            1_700_001_000,
        )
        .expect("signed later");
        assert_eq!(
            later.version,
            ListVersion {
                generation: 2,
                signed_at: 1_700_000_001
            }
        );
        assert!(
            admit(
                Some(&held),
                &read(&[1], 3, 1_699_000_000),
                &fleet(&[1, 2]),
                1_700_001_000
            )
            .is_ok()
        );
    }

    #[test]
    fn a_read_that_lost_most_of_the_fleet_keeps_the_held_list_and_is_not_fresh() {
        let held = held(&read(&[1, 2, 3, 4], 1, 1_700_000_000));

        assert_eq!(
            admit(
                Some(&held),
                &read(&[1], 2, 1_700_000_100),
                &fleet(&[1, 2, 3, 4]),
                1_700_000_200
            ),
            Err(Kept::StallShape)
        );
    }

    /// `read` naming the exits of `seeds` as evicted.
    fn evicting(mut read: VerifiedRelayList, seeds: &[u8]) -> VerifiedRelayList {
        read.evicted = seeds
            .iter()
            .map(|&seed| WarrenPubkey::from_bytes([seed; 32]))
            .collect();
        read
    }

    #[test]
    fn a_read_that_evicts_the_exits_it_drops_replaces_the_held_list() {
        let held = held(&read(&[1, 2, 3, 4], 1, 1_700_000_000));

        let verdict = admit(
            Some(&held),
            &evicting(read(&[1], 2, 1_700_000_100), &[2, 3, 4]),
            &fleet(&[1, 2, 3, 4]),
            1_700_000_200,
        );

        assert!(verdict.is_ok(), "{verdict:?}");
    }

    #[test]
    fn the_rows_served_carry_the_exits_their_list_names_as_evicted() {
        let served = held(&evicting(read(&[1, 2], 1, 1_700_000_000), &[2, 9]));

        let rows: Vec<serde_json::Value> = serde_json::from_str(&served.json).expect("rows");

        let named = serde_json::json!([hex::encode([2u8; 32]), hex::encode([9u8; 32])]);
        assert_eq!(rows[0]["evicted"], named);
        assert_eq!(rows[1]["evicted"], named);
    }

    #[test]
    fn the_list_admitted_holds_the_seal_rotations_its_read_carries() {
        let mut rotating = read(&[1, 2], 1, 1_700_000_000);
        rotating.seal_rotations = vec![vec![0x5e; 3]];

        let served = held(&rotating);

        assert_eq!(served.seal_rotations, vec![vec![0x5e; 3]]);
    }

    /// A process that starts during a stall has nothing to keep serving: the
    /// verified read is served rather than an empty catalogue.
    #[test]
    fn with_nothing_held_a_read_that_lost_most_of_the_fleet_is_served() {
        let served = admit(
            None,
            &read(&[1], 2, 1_700_000_100),
            &fleet(&[1, 2, 3, 4]),
            1_700_000_200,
        )
        .expect("served");

        let rows: Vec<serde_json::Value> = serde_json::from_str(&served.json).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["exit_pubkey_hex"], hex::encode([1u8; 32]));
        assert_eq!(rows[0]["read_at_unix"], 1_700_000_200_u64);
        assert_eq!(rows[0]["expires_at_unix"], 4_000_000_000_u64);
    }

    #[test]
    fn a_read_outside_the_tunnel_says_whether_it_was_answered_beside_its_rows() {
        assert_eq!(
            read_envelope(true, r#"[{"exit_id":"01"}]"#),
            r#"{"answered":true,"relays":[{"exit_id":"01"}]}"#
        );
        assert_eq!(
            read_envelope(false, "{"),
            r#"{"answered":false,"relays":[]}"#
        );
    }

    #[test]
    fn the_reference_fleet_is_the_directory_else_the_last_list_served() {
        let last = serde_json::json!([
            {"exit_pubkey_hex": hex::encode([7u8; 32])},
            {"exit_pubkey_hex": "not hex"},
        ])
        .to_string();
        assert_eq!(
            reference_fleet(Some(fleet(&[1, 2])), Some(&last)),
            fleet(&[1, 2])
        );
        assert_eq!(reference_fleet(None, Some(&last)), fleet(&[7]));
        assert_eq!(reference_fleet(Some(Vec::new()), Some(&last)), fleet(&[7]));
        assert!(reference_fleet(None, None).is_empty());
    }
}

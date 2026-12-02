//! The relay catalogue the Kotlin side reads (`WarrenJni.listRelays`): one row
//! per verified exit, in the schema `RelayInfo` decodes. Host-tested here
//! because the JNI export that serves it only compiles for Android.

use warren_discovery_core::{Candidacy, ListJudge, WarrenRelay};

/// Projects each verified exit to its Kotlin row: `exit_id`,
/// `exit_pubkey_hex`, `endpoint` (the first entry address, the Kotlin schema
/// being single-endpoint), `country`, `city`, `active`, `weight`, `name`,
/// the fleet name the exit is shown by (`null` for an unnamed node), `stale`,
/// the list's mark that the API stopped hearing the exit, and
/// `read_at_unix`, when the list was read from the API. The dial judges the
/// stale marks on the last two (`crate::exit_pin`), at its own time.
pub(crate) fn project_relays(relays: &[WarrenRelay], read_at_unix: u64) -> Vec<serde_json::Value> {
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
            })
        })
        .collect()
}

/// What `listRelaysOutsideTunnel` answers: whether the API answered with a
/// verified list, and the rows served (`relays_json`, a `listRelays` array).
/// Rows that are not an array read as none.
pub(crate) fn read_envelope(answered: bool, relays_json: &str) -> String {
    let relays = serde_json::from_str::<Vec<serde_json::Value>>(relays_json).unwrap_or_default();
    serde_json::json!({ "answered": answered, "relays": relays }).to_string()
}

/// The fleet a newly read list is judged over: the exit keys of the signed
/// multihop directory when one is held, otherwise those of the last list
/// served (its `exit_pubkey_hex` rows).
pub(crate) fn reference_fleet(
    directory_keys: Option<Vec<[u8; 32]>>,
    last_good: Option<&str>,
) -> Vec<[u8; 32]> {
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
/// case.
pub(crate) fn keeps_held_list(fresh: &[WarrenRelay], reference: &[[u8; 32]]) -> bool {
    let listed: std::collections::HashSet<[u8; 32]> = fresh
        .iter()
        .map(|relay| *relay.endpoint_id().as_bytes())
        .collect();
    let judge = ListJudge::new(
        reference.iter().copied(),
        fresh
            .iter()
            .map(|relay| (*relay.endpoint_id().as_bytes(), relay.marks())),
        0,
        false,
    );
    reference
        .iter()
        .any(|key| !listed.contains(key) && judge.candidacy(key) == Candidacy::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use warren_discovery_core::warren_types::{ExitId, SigningKey, WarrenPubkey};
    use warren_discovery_core::{
        JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode, sign_relay_list_v2,
        verify_signed_relay_list,
    };

    fn node(seed: u8, name: Option<&str>) -> JsonNode {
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

        let rows = project_relays(verified.relays.relays(), 1_700_000_100);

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

        let rows = project_relays(verified.relays.relays(), 1_700_000_100);

        assert_eq!(rows[0]["stale"], false);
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
            &fleet(&[1, 2, 3, 4])
        ));
        // Exactly half the fleet fresh is still the ordinary case.
        assert!(!keeps_held_list(
            &listed(&[1, 2], &[]),
            &fleet(&[1, 2, 3, 4])
        ));
    }

    #[test]
    fn a_list_that_loses_most_of_the_fleet_at_once_keeps_the_held_one_serving() {
        // The API stopped recording heartbeats: most of the fleet left, or is
        // marked stale, in one read.
        assert!(keeps_held_list(&listed(&[1], &[]), &fleet(&[1, 2, 3, 4])));
        assert!(keeps_held_list(
            &listed(&[1, 2, 3], &[2, 3]),
            &fleet(&[1, 2, 3, 4])
        ));
        // Its limit case: a list with no exit at all.
        assert!(keeps_held_list(&[], &fleet(&[1, 2])));
    }

    #[test]
    fn a_list_that_drops_nothing_or_has_nothing_to_be_judged_over_is_served() {
        assert!(!keeps_held_list(&listed(&[1, 2], &[1, 2]), &fleet(&[1, 2])));
        assert!(!keeps_held_list(&[], &[]));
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

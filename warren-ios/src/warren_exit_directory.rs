//! Signed Warren exit directory for the iOS relay-list path.
//!
//! `GET /v3/exits` returns the list in an envelope signed under the server
//! anchor followed (`warren_product_env::followed`); on a 404 alone, the
//! legacy `GET /v2/exits` returns a server-signed `SignedRelayList`. The shared
//! `warren-discovery-core` verifier is the single place that parses and
//! signature-checks it (same crate as the desktop daemon updater and
//! warren-jni), so no parsing or verification logic is duplicated here. This
//! module adds only the iOS-specific step: projecting the verified list into
//! the Mullvad `ServerRelaysResponse` wire JSON the Swift REST stack already
//! decodes (snake_case keys, base64 `public_key`, `"cc-city"` location
//! identifiers), which keeps the Swift relay cache, selector and UI untouched.
//!
//! Freshness: an expired list is rejected (freeze/replay defense, mirroring
//! the desktop updater) and the caller keeps its cached list. The
//! anti-rollback generation gate is NOT enforced here: it needs a persisted
//! high-water mark and iOS has no daemon to hold one on this path; the
//! security-critical connect path gets its anti-rollback from the multi-hop
//! directory store (`warren_multihop_generation`). The relay list only feeds
//! the location picker UI.

use std::future::Future;
use std::net::SocketAddr;

use base64::Engine as _;
use warren_discovery_core::warren_types::WarrenPubkey;
use warren_discovery_core::{
    RELAY_LIST_PATH_V3, SignedError, VerifiedRelayList, WarrenRelay, verify_relay_list_v3,
    verify_signed_relay_list_any,
};
use warren_product_env::UnprovisionedAnchor;
use warren_product_env::followed::{AnchorFollower, Answer, DocumentRead, read_document};

/// Failure to accept a fetched exit directory. The caller keeps its
/// previously cached relay list on any of these.
#[derive(Debug, thiserror::Error)]
pub enum ExitDirectoryError {
    /// Signature, pin or format verification failed. `SignedError`'s
    /// Display is redacted, so surfacing it leaks no key material.
    #[error("exit directory verification failed: {0}")]
    Verify(#[from] SignedError),
    /// The signed `expires_at` is at or before `now` (freeze/replay
    /// defense, mirroring the desktop updater's freshness gate).
    #[error("exit directory is expired")]
    Expired,
    /// The build pins no server key, so no exit list can be trusted.
    #[error("no server key is pinned for this build")]
    Unpinned,
    /// `/v3/exits` answered and its answer is refused; the legacy route is
    /// not read on it. The reason is logged where the read is refused.
    #[error("the /v3 exit directory is refused")]
    V3Refused,
    /// `/v3/exits` gave no HTTP answer.
    #[error("the /v3 exit directory request got no answer")]
    V3Unanswered,
}

/// The `/v3` exit list, verified under the server anchor `follower` holds
/// and projected as [`verify_and_project`] projects a legacy one; `None` when
/// `/v3` answered `404`, no verified list having ever been taken from it, and
/// the caller reads the legacy route.
///
/// # Errors
/// [`ExitDirectoryError::V3Refused`] for any other answer that does not
/// verify, a verified list past its expiry and a `404` after a verified list,
/// [`ExitDirectoryError::V3Unanswered`] for no answer.
pub async fn read_v3<G, F>(
    follower: Option<&AnchorFollower>,
    get: &G,
    now_unix: u64,
) -> Option<Result<String, ExitDirectoryError>>
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    let lapsed = |list: &VerifiedRelayList| list.is_expired(now_unix);
    // A list below the floor of its route is refused by the read itself.
    match read_document(
        follower,
        get,
        RELAY_LIST_PATH_V3,
        verify_relay_list_v3,
        lapsed,
        |list: &VerifiedRelayList| list.generation,
    )
    .await
    {
        DocumentRead::Verified(verified) => Some(fresh_projection(&verified, now_unix)),
        DocumentRead::Refused { .. } => Some(Err(ExitDirectoryError::V3Refused)),
        DocumentRead::Unanswered => Some(Err(ExitDirectoryError::V3Unanswered)),
        DocumentRead::Legacy => None,
    }
}

/// The seal rotation statements of the `/v3` exit list, verified under the
/// server anchor `follower` holds, for the tunnel process, which reads no
/// list for the location picker: the statements of a fresh verified list, an
/// empty set when the server serves no `/v3` list (a legacy list carries
/// none), `None` when no list was taken and the statements held stay.
#[cfg(any(feature = "tunnel", test))]
pub async fn read_v3_seal_rotations<G, F>(
    follower: Option<&AnchorFollower>,
    get: &G,
    now_unix: u64,
) -> Option<Vec<Vec<u8>>>
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    let lapsed = |list: &VerifiedRelayList| list.is_expired(now_unix);
    match read_document(
        follower,
        get,
        RELAY_LIST_PATH_V3,
        verify_relay_list_v3,
        lapsed,
        |list: &VerifiedRelayList| list.generation,
    )
    .await
    {
        DocumentRead::Verified(list) if !list.is_expired(now_unix) => Some(list.seal_rotations),
        DocumentRead::Legacy => Some(Vec::new()),
        DocumentRead::Verified(_) | DocumentRead::Refused { .. } | DocumentRead::Unanswered => None,
    }
}

fn fresh_projection(
    verified: &VerifiedRelayList,
    now_unix: u64,
) -> Result<String, ExitDirectoryError> {
    if verified.is_expired(now_unix) {
        return Err(ExitDirectoryError::Expired);
    }
    Ok(project(verified.relays.relays(), &verified.evicted))
}

/// Verifies the raw signed `/v1/exits` body against the pinned server
/// keys and projects it into the Mullvad `ServerRelaysResponse` wire
/// JSON consumed by the Swift REST decoder.
///
/// # Errors
/// [`ExitDirectoryError::Unpinned`] when the build pins no server key (an
/// unprovisioned environment, or an empty set, which the contract verifier
/// would read as trust-on-first-use); [`ExitDirectoryError::Verify`] when
/// the body does not verify against `server_pins`;
/// [`ExitDirectoryError::Expired`] when the signed expiry is at or before
/// `now_unix`.
pub fn verify_and_project(
    raw: &str,
    server_pins: Result<&[&str], UnprovisionedAnchor>,
    now_unix: u64,
) -> Result<String, ExitDirectoryError> {
    let server_pins = server_pins
        .ok()
        .filter(|pins| !pins.is_empty())
        .ok_or(ExitDirectoryError::Unpinned)?;
    let verified = verify_signed_relay_list_any(raw, server_pins)?;
    fresh_projection(&verified, now_unix)
}

fn project(relays: &[WarrenRelay], evicted: &[WarrenPubkey]) -> String {
    // The Swift selector reads `active` alone, so it carries the contract's
    // candidacy rule. The Swift relay cache keeps this projection for an hour
    // and across launches, with no time of the read beside it, so the read
    // time is passed as unknown: a stale mark withdraws nothing, while a
    // drain or a zero weight does.
    // The list is judged over itself: the Swift side holds no directory to
    // judge it over, and an exit the list dropped is not exported at all. An
    // exit the list names as evicted is exported inactive.
    let judge = warren_discovery_core::ListJudge::new(
        relays.iter().map(|relay| *relay.endpoint_id().as_bytes()),
        relays
            .iter()
            .map(|relay| (*relay.endpoint_id().as_bytes(), relay.marks())),
        u64::MAX,
        false,
    )
    .with_evicted(evicted);
    let mut locations = serde_json::Map::new();
    let mut wg_relays: Vec<serde_json::Value> = Vec::with_capacity(relays.len());

    for relay in relays {
        let country_code = relay.location().country_code().to_ascii_lowercase();
        let location_id = format!("{}-{}", country_code, city_code(relay.location().city()));
        let (latitude, longitude) = country_centroid(&country_code);
        locations.entry(location_id.clone()).or_insert_with(|| {
            serde_json::json!({
                "country": country_display_name(&country_code),
                "city": relay.location().city(),
                "latitude": latitude,
                "longitude": longitude,
            })
        });

        // The Warren Ed25519 pubkey fills the WireGuard `public_key` slot
        // purely as a unique identifier for the Swift selector; the tunnel
        // never consumes it (config comes from the verified multi-hop
        // directory). Same convention as the desktop relay-list view.
        let pubkey_bytes: [u8; 32] = *relay.endpoint_id().as_bytes();
        let ipv4 = relay
            .endpoint_addr()
            .ip_addrs()
            .find_map(|addr| match addr {
                SocketAddr::V4(v4) => Some(v4.ip().to_string()),
                SocketAddr::V6(_) => None,
            })
            .unwrap_or_else(|| "0.0.0.0".to_owned());
        // `ipv6_addr_in` is non-optional in the Swift Codable; the
        // unspecified address mirrors the prebundled asset when the exit
        // has no v6 entry endpoint.
        let ipv6 = relay
            .endpoint_addr()
            .ip_addrs()
            .find_map(|addr| match addr {
                SocketAddr::V4(_) => None,
                SocketAddr::V6(v6) => Some(v6.ip().to_string()),
            })
            .unwrap_or_else(|| "::".to_owned());

        wg_relays.push(serde_json::json!({
            // The fleet name the v11 list carries (`fi-hel-bveh1`), or for an
            // unnamed node the key-based label the desktop shows too.
            "hostname": relay
                .fleet_name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("warren-{}", &hex::encode(pubkey_bytes)[..16])),
            "active": judge.candidacy(relay.endpoint_id().as_bytes()).may_dial(),
            "owned": true,
            "provider": "warren",
            "weight": relay.weight(),
            "ipv4_addr_in": ipv4,
            "ipv6_addr_in": ipv6,
            "public_key": base64::engine::general_purpose::STANDARD.encode(pubkey_bytes),
            "location": location_id,
            "include_in_country": true,
            // Every Warren exit runs DAITA (fleet-wide since 2026-07-13)
            // and the Swift relay selector FILTERS relays on this flag
            // when the DAITA setting is on: advertising false makes every
            // DAITA-enabled install fail with noRelaysSatisfyingConstraints.
            // Derive from the signed directory if a per-exit capability
            // field ever lands there.
            "daita": true,
            "shadowsocks_extra_addr_in": [],
            "features": null,
        }));
    }

    // Gateways are decoder placeholders mirroring the prebundled
    // `relays.json`: the Warren datapath takes its addressing from the
    // tunnel config, never from these fields. The port ranges however MUST
    // be non-empty: the Swift relay selector draws a random port from them
    // and rejects every relay when they are empty (fresh installs would
    // never connect), so advertise the real unified Warren port.
    serde_json::json!({
        "locations": locations,
        "wireguard": {
            "ipv4_gateway": "10.64.0.1",
            "ipv6_gateway": "fd00::1",
            "port_ranges": [[443, 443]],
            "shadowsocks_port_ranges": [],
            "relays": wg_relays,
        },
        "bridge": {
            "shadowsocks": [],
            "relays": [],
        },
    })
    .to_string()
}

/// City part of the Swift `LocationIdentifier`. Must never contain a
/// hyphen: the Swift side splits `"cc-city"` on `-` and rejects anything
/// but exactly two components, which would fail the whole relay-list
/// decode.
fn city_code(city: &str) -> String {
    city.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Display name of a country from its ISO-3166 alpha-2 code. Kept in
/// lockstep with `mullvad-daemon::warren_relay_list_view` (warren-ios
/// cannot link the daemon crate). Falls back to the uppercased code.
fn country_display_name(code: &str) -> String {
    match code {
        "fr" => "France",
        "de" => "Germany",
        "se" => "Sweden",
        "us" => "USA",
        "uk" | "gb" => "United Kingdom",
        "ca" => "Canada",
        "nl" => "Netherlands",
        "ch" => "Switzerland",
        "no" => "Norway",
        "fi" => "Finland",
        "es" => "Spain",
        "it" => "Italy",
        "pl" => "Poland",
        "ro" => "Romania",
        "jp" => "Japan",
        "sg" => "Singapore",
        "au" => "Australia",
        _ => return code.to_ascii_uppercase(),
    }
    .to_string()
}

/// Approximate country centroid (latitude, longitude), same table as
/// `mullvad-daemon::warren_relay_list_view` (kept in lockstep). The
/// `(0.0, 0.0)` fallback is deliberately visible on the map so a missing
/// entry gets noticed rather than silently misplaced.
fn country_centroid(code: &str) -> (f64, f64) {
    match code {
        "fr" => (46.2, 2.2),
        "de" => (51.2, 10.5),
        "se" => (60.1, 18.6),
        "us" => (39.8, -98.6),
        "uk" | "gb" => (54.8, -2.7),
        "ca" => (56.1, -106.3),
        "nl" => (52.1, 5.3),
        "ch" => (46.8, 8.2),
        "no" => (64.6, 17.6),
        "fi" => (64.0, 26.0),
        "es" => (40.2, -3.7),
        "it" => (41.9, 12.6),
        "pl" => (51.9, 19.1),
        "ro" => (45.9, 24.9),
        "jp" => (36.2, 138.3),
        "sg" => (1.4, 103.8),
        "au" => (-25.3, 133.8),
        _ => (0.0, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use warren_discovery_core::warren_types::{ExitId, SigningKey, WarrenPubkey};
    use warren_discovery_core::{
        JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode, sign_relay_list,
        sign_relay_list_v2,
    };

    const FAR_FUTURE: u64 = 4_000_000_000;
    const NOW: u64 = 1_700_000_500;

    fn node(seed: u8, country: &str, city: &str, addr: &str, family: &str) -> JsonNode {
        JsonNode {
            id: hex::encode(WarrenPubkey::from_bytes([seed; 32]).as_bytes()),
            exit_id: ExitId::from_bytes([seed; 16]),
            location: JsonLocation {
                country: country.to_owned(),
                city: city.to_owned(),
            },
            weight: 100,
            active: true,
            egress: JsonEgress {
                ipv4: family == "ipv4",
                ipv6: family == "ipv6",
            },
            endpoints: vec![JsonEndpoint {
                addr: addr.to_owned(),
                family: family.to_owned(),
                listeners: vec![JsonListener {
                    port: 51820,
                    transport: "quic".to_owned(),
                    alpn: "h3".to_owned(),
                }],
            }],
            cover_domain: None,
            port_forward: None,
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
        }
    }

    fn signed_body(key: &SigningKey, nodes: Vec<JsonNode>, expires_at: u64) -> String {
        let signed = sign_relay_list(nodes, key, 1, 1_700_000_000, expires_at);
        serde_json::to_string(&signed).expect("serialize signed v10")
    }

    fn pubkey_hex(key: &SigningKey) -> String {
        hex::encode(key.verifying_key().to_bytes())
    }

    /// The location list and the connected exit show an exit by the fleet
    /// name the v11 list carries; an unnamed one keeps its key-based label.
    #[test]
    fn a_v11_exit_is_named_by_its_fleet_name() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let named = JsonNode {
            name: Some("fi-hel-bveh1".to_owned()),
            ..node(5, "fi", "Helsinki", "198.51.100.1", "ipv4")
        };
        let unnamed = node(6, "fi", "Helsinki", "198.51.100.2", "ipv4");
        let signed = sign_relay_list_v2(vec![named, unnamed], &key, 1, 1_700_000_000, FAR_FUTURE);
        let body = serde_json::to_string(&signed).expect("serialize signed v11");

        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");
        let relays = json["wireguard"]["relays"]
            .as_array()
            .expect("relays array");
        assert_eq!(relays[0]["hostname"], "fi-hel-bveh1");
        assert_eq!(
            relays[1]["hostname"],
            format!("warren-{}", &hex::encode([6u8; 32])[..16])
        );
    }

    fn projected_active(nodes: Vec<JsonNode>) -> Vec<(String, bool)> {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(&key, nodes, FAR_FUTURE);
        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");
        json["wireguard"]["relays"]
            .as_array()
            .expect("relays")
            .iter()
            .map(|relay| {
                (
                    relay["location"].as_str().unwrap().to_owned(),
                    relay["active"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_stale_mark_is_not_baked_into_a_projection_the_swift_cache_keeps() {
        // The contract believes a stale mark only for a while after the read,
        // and the Swift cache cannot age the projection: an exit marked stale
        // stays exported active, as one of a list whose read time is unknown.
        let mut dead = node(6, "de", "Berlin", "198.51.100.6", "ipv4");
        dead.stale = Some(true);
        let active = projected_active(vec![
            node(5, "se", "Stockholm", "198.51.100.1", "ipv4"),
            dead,
        ]);
        assert!(
            active.contains(&("se-stockholm".to_owned(), true)),
            "{active:?}"
        );
        assert!(
            active.contains(&("de-berlin".to_owned(), true)),
            "{active:?}"
        );
    }

    #[test]
    fn a_drained_exit_is_exported_inactive() {
        let mut drained = node(6, "de", "Berlin", "198.51.100.6", "ipv4");
        drained.active = false;
        let active = projected_active(vec![
            node(5, "se", "Stockholm", "198.51.100.1", "ipv4"),
            drained,
        ]);
        assert!(
            active.contains(&("de-berlin".to_owned(), false)),
            "{active:?}"
        );
    }

    #[test]
    fn a_list_where_every_exit_is_stale_exports_them_all_active() {
        let mut dead = node(6, "de", "Berlin", "198.51.100.6", "ipv4");
        dead.stale = Some(true);
        assert_eq!(
            projected_active(vec![dead]),
            vec![("de-berlin".to_owned(), true)]
        );
    }

    #[test]
    fn projects_verified_list_to_mullvad_wire_shape() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![node(5, "se", "Stockholm", "198.51.100.1", "ipv4")],
            FAR_FUTURE,
        );

        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");

        let loc = &json["locations"]["se-stockholm"];
        assert_eq!(loc["country"], "Sweden");
        assert_eq!(loc["city"], "Stockholm");
        assert_eq!(loc["latitude"], 60.1);
        assert_eq!(loc["longitude"], 18.6);

        let wg = &json["wireguard"];
        assert_eq!(wg["ipv4_gateway"], "10.64.0.1");
        assert_eq!(wg["ipv6_gateway"], "fd00::1");
        // Non-empty on purpose: the Swift relay selector draws a random port
        // from these ranges and fails the whole selection when they are
        // empty, so the projection must advertise the real Warren port.
        assert_eq!(wg["port_ranges"], serde_json::json!([[443, 443]]));
        assert!(
            wg["shadowsocks_port_ranges"]
                .as_array()
                .expect("array")
                .is_empty()
        );

        let relays = wg["relays"].as_array().expect("relays array");
        assert_eq!(relays.len(), 1);
        let relay = &relays[0];
        let expected_hex = hex::encode([5u8; 32]);
        assert_eq!(relay["hostname"], format!("warren-{}", &expected_hex[..16]));
        assert_eq!(relay["active"], true);
        assert_eq!(relay["owned"], true);
        assert_eq!(relay["provider"], "warren");
        assert_eq!(relay["weight"], 100);
        assert_eq!(relay["ipv4_addr_in"], "198.51.100.1");
        assert_eq!(relay["ipv6_addr_in"], "::");
        assert_eq!(
            relay["public_key"],
            base64::engine::general_purpose::STANDARD.encode([5u8; 32])
        );
        assert_eq!(relay["location"], "se-stockholm");
        assert_eq!(relay["include_in_country"], true);
        // The Swift relay selector filters on this flag when the DAITA
        // setting is enabled; advertising false would leave a DAITA user
        // with zero selectable relays (blocked connection).
        assert_eq!(relay["daita"], true);
        assert!(
            relay["shadowsocks_extra_addr_in"]
                .as_array()
                .expect("array")
                .is_empty()
        );
        assert!(relay["features"].is_null());

        assert!(
            json["bridge"]["relays"]
                .as_array()
                .expect("array")
                .is_empty()
        );
        assert!(
            json["bridge"]["shadowsocks"]
                .as_array()
                .expect("array")
                .is_empty()
        );
    }

    #[test]
    fn rejects_tampered_body() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![node(5, "se", "Stockholm", "198.51.100.1", "ipv4")],
            FAR_FUTURE,
        )
        .replace("51820", "59999");

        let err = verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW)
            .expect_err("tampered body must be rejected");
        assert!(matches!(err, ExitDirectoryError::Verify(_)));
    }

    #[test]
    fn rejects_wrong_pinned_server_key() {
        let attacker = SigningKey::from_bytes(&[0x11; 32]);
        let legit = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &attacker,
            vec![node(5, "se", "Stockholm", "198.51.100.1", "ipv4")],
            FAR_FUTURE,
        );

        let err = verify_and_project(&body, Ok(&[pubkey_hex(&legit).as_str()]), NOW)
            .expect_err("attacker-signed list must be rejected under the legit pin");
        assert!(matches!(err, ExitDirectoryError::Verify(_)));
    }

    #[test]
    fn rejects_expired_list() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![node(5, "se", "Stockholm", "198.51.100.1", "ipv4")],
            NOW - 100,
        );

        let err = verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW)
            .expect_err("expired list must be rejected");
        assert!(matches!(err, ExitDirectoryError::Expired));
    }

    #[test]
    fn city_code_never_contains_a_hyphen() {
        // Swift's LocationIdentifier splits on "-" and requires exactly two
        // components; a hyphenated city code would fail the whole decode.
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![node(7, "us", "New York", "198.51.100.2", "ipv4")],
            FAR_FUTURE,
        );

        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");

        assert!(json["locations"]["us-newyork"].is_object());
        assert_eq!(json["wireguard"]["relays"][0]["location"], "us-newyork");
    }

    #[test]
    fn ipv6_only_relay_keeps_required_ipv4_field() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![node(9, "de", "Frankfurt", "2001:db8::9", "ipv6")],
            FAR_FUTURE,
        );

        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");

        let relay = &json["wireguard"]["relays"][0];
        assert_eq!(relay["ipv4_addr_in"], "0.0.0.0");
        assert_eq!(relay["ipv6_addr_in"], "2001:db8::9");
    }

    #[test]
    fn a_build_with_no_server_key_refuses_a_self_signed_list() {
        let stranger = SigningKey::from_bytes(&[0x11; 32]);
        let body = signed_body(
            &stranger,
            vec![node(1, "se", "Stockholm", "198.51.100.1", "ipv4")],
            FAR_FUTURE,
        );
        let unprovisioned = Err(UnprovisionedAnchor {
            environment: warren_product_env::Environment::Prod,
            anchor: warren_product_env::Anchor::ServerKey,
        });

        for pins in [unprovisioned, Ok(&[][..])] {
            let refused = verify_and_project(&body, pins, NOW);

            assert!(
                matches!(refused, Err(ExitDirectoryError::Unpinned)),
                "an empty set must never verify as trust-on-first-use, got {refused:?}"
            );
        }
    }

    #[test]
    fn groups_relays_of_the_same_city_under_one_location() {
        let key = SigningKey::from_bytes(&[0xab; 32]);
        let body = signed_body(
            &key,
            vec![
                node(1, "se", "Stockholm", "198.51.100.1", "ipv4"),
                node(2, "se", "Stockholm", "198.51.100.2", "ipv4"),
            ],
            FAR_FUTURE,
        );

        let projected =
            verify_and_project(&body, Ok(&[pubkey_hex(&key).as_str()]), NOW).expect("must verify");
        let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");

        assert_eq!(
            json["locations"].as_object().expect("locations map").len(),
            1
        );
        assert_eq!(
            json["wireguard"]["relays"]
                .as_array()
                .expect("relays array")
                .len(),
            2
        );
    }

    mod v3 {
        use std::collections::HashMap;

        use warren_discovery_core::suite_types::SigningKey as AnchorKey;
        use warren_discovery_core::{NoticesV3, RelayListV3, sign_notices_v3, sign_relay_list_v3};
        use warren_product_env::followed::test_helpers::{
            MemoryStore, composite, floor_at, follower, follower_kept,
        };

        use super::*;

        fn list_v3(key: &AnchorKey, expires_at: u64) -> String {
            list_v3_evicting(key, expires_at, Vec::new())
        }

        /// [`list_v3`] naming the exits of `evicted` (SS58 ids) as evicted.
        fn list_v3_evicting(key: &AnchorKey, expires_at: u64, evicted: Vec<String>) -> String {
            list_v3_carrying(key, expires_at, evicted, Vec::new())
        }

        /// [`list_v3`] carrying the seal rotation statements `seal_rotations`
        /// (hex).
        fn list_v3_rotating(
            key: &AnchorKey,
            expires_at: u64,
            seal_rotations: Vec<String>,
        ) -> String {
            list_v3_carrying(key, expires_at, Vec::new(), seal_rotations)
        }

        fn list_v3_carrying(
            key: &AnchorKey,
            expires_at: u64,
            evicted: Vec<String>,
            seal_rotations: Vec<String>,
        ) -> String {
            let signed = sign_relay_list_v3(
                &RelayListV3 {
                    nodes: vec![node(5, "fi", "Helsinki", "198.51.100.1", "ipv4")],
                    generation: 12,
                    signed_at: 1_700_000_000,
                    expires_at,
                    evicted,
                    seal_rotations,
                },
                &[key],
            )
            .expect("signed list");
            serde_json::to_string(&signed).expect("an envelope")
        }

        /// The seal rotations one `/v3` read takes over an API answering
        /// `status` and `body` on `/v3/exits`.
        async fn read_rotations(
            key: &AnchorKey,
            status: u16,
            body: String,
        ) -> Option<Vec<Vec<u8>>> {
            let answers =
                HashMap::from([(RELAY_LIST_PATH_V3.to_owned(), Answer::Http { status, body })]);
            let get = |path: String| {
                let answer = answers.get(&path).cloned().unwrap_or(Answer::Http {
                    status: 404,
                    body: String::new(),
                });
                async move { answer }
            };
            read_v3_seal_rotations(Some(follower(key, None)), &get, NOW).await
        }

        #[tokio::test]
        async fn the_tunnel_takes_the_seal_rotations_a_verified_v3_list_carries() {
            let key = composite(1);

            let rotations = read_rotations(
                &key,
                200,
                list_v3_rotating(&key, FAR_FUTURE, vec!["0a0b".to_owned()]),
            )
            .await;

            assert_eq!(rotations, Some(vec![vec![0x0a, 0x0b]]));
        }

        #[tokio::test]
        async fn a_v3_list_past_its_expiry_leaves_the_seal_rotations_held() {
            let key = composite(1);

            let rotations = read_rotations(
                &key,
                200,
                list_v3_rotating(&key, NOW - 1, vec!["0a0b".to_owned()]),
            )
            .await;

            assert_eq!(rotations, None);
        }

        #[tokio::test]
        async fn a_server_without_the_v3_list_certifies_no_seal_rotation() {
            let key = composite(1);

            let rotations = read_rotations(&key, 404, String::new()).await;

            assert_eq!(rotations, Some(Vec::new()));
        }

        /// One `/v3` read over an API answering `status` and `body` on
        /// `/v3/exits`, `404` on any other path.
        async fn read(
            key: &AnchorKey,
            status: u16,
            body: String,
        ) -> Option<Result<String, ExitDirectoryError>> {
            read_under(follower(key, None), status, body).await
        }

        /// [`read`] under `follower`, which a test reuses across reads.
        async fn read_under(
            follower: &AnchorFollower,
            status: u16,
            body: String,
        ) -> Option<Result<String, ExitDirectoryError>> {
            let answers =
                HashMap::from([(RELAY_LIST_PATH_V3.to_owned(), Answer::Http { status, body })]);
            let get = |path: String| {
                let answer = answers.get(&path).cloned().unwrap_or(Answer::Http {
                    status: 404,
                    body: String::new(),
                });
                async move { answer }
            };
            read_v3(Some(follower), &get, NOW).await
        }

        #[tokio::test]
        async fn a_v3_list_below_the_floor_of_its_route_is_refused_and_sets_no_mark() {
            // A run of this process took generation 13 from the route; the
            // list served is 12.
            let key = composite(1);
            let seen = MemoryStore::default();
            // Under the shipped test anchor, generation 1.
            let floors = floor_at(RELAY_LIST_PATH_V3, &[1], 13);
            let follower = follower_kept(&key, Box::new(seen.clone()), Box::new(floors.clone()));

            let read = read_under(follower, 200, list_v3(&key, FAR_FUTURE)).await;

            assert!(
                matches!(read, Some(Err(ExitDirectoryError::V3Refused))),
                "a rolled-back list is refused, never a fallback: {read:?}"
            );
            assert_eq!(seen.routes(), None, "a rolled-back list marks nothing");
            assert_eq!(
                floors
                    .floors()
                    .and_then(|floors| floors.get(RELAY_LIST_PATH_V3).copied()),
                Some(13)
            );
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_list_is_refused_and_never_a_fallback() {
            let key = composite(1);
            let follower = follower(&key, None);
            let served = read_under(follower, 200, list_v3(&key, FAR_FUTURE)).await;
            assert!(matches!(served, Some(Ok(_))));

            let read = read_under(follower, 404, String::new()).await;

            assert!(
                matches!(read, Some(Err(ExitDirectoryError::V3Refused))),
                "a refusal, never None (the legacy route): {read:?}"
            );
        }

        #[tokio::test]
        async fn the_v3_exit_list_is_projected_for_the_swift_cache() {
            let key = composite(1);

            let read = read(&key, 200, list_v3(&key, FAR_FUTURE)).await;

            let projected = read.expect("not a fallback").expect("verified");
            let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");
            assert_eq!(
                json["wireguard"]["relays"]
                    .as_array()
                    .expect("relays")
                    .len(),
                1
            );
        }

        #[tokio::test]
        async fn an_exit_the_v3_list_names_as_evicted_is_exported_inactive() {
            let key = composite(1);
            let evicted = vec![warren_contract::ss58::encode(&[5; 32])];

            let read = read(&key, 200, list_v3_evicting(&key, FAR_FUTURE, evicted)).await;

            let projected = read.expect("not a fallback").expect("verified");
            let json: serde_json::Value = serde_json::from_str(&projected).expect("valid JSON");
            assert_eq!(json["wireguard"]["relays"][0]["active"], false);
        }

        #[tokio::test]
        async fn a_404_on_v3_leaves_the_legacy_route_to_read() {
            let key = composite(1);

            assert!(read(&key, 404, String::new()).await.is_none());
        }

        #[tokio::test]
        async fn a_lapsed_v3_exit_list_is_refused() {
            let key = composite(1);

            let read = read(&key, 200, list_v3(&key, NOW)).await;

            assert!(matches!(read, Some(Err(ExitDirectoryError::V3Refused))));
        }

        #[tokio::test]
        async fn a_refused_v3_exit_list_is_an_error_and_never_a_fallback() {
            let key = composite(1);
            let other_schema = serde_json::to_string(
                &sign_notices_v3(
                    &NoticesV3 {
                        notices: Vec::new(),
                        generation: 12,
                        signed_at: 1_700_000_000,
                        expires_at: FAR_FUTURE,
                    },
                    &[&key],
                )
                .expect("signed notices"),
            )
            .expect("an envelope");
            let cases = [
                ("a 500", 500, String::new()),
                (
                    "a changed body",
                    200,
                    list_v3(&key, FAR_FUTURE).replace("Helsinki", "Tampere"),
                ),
                ("a foreign signer", 200, list_v3(&composite(9), FAR_FUTURE)),
                ("another schema", 200, other_schema),
            ];
            for (case, status, body) in cases {
                let read = read(&key, status, body).await;

                assert!(
                    matches!(read, Some(Err(ExitDirectoryError::V3Refused))),
                    "{case}: {read:?}"
                );
            }
        }
    }
}

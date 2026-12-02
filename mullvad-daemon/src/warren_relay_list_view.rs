//! Mullvad-format view of a `WarrenRelayList`.
//!
//! Converts the flat warren-relays list (`Vec<WarrenRelay>`) into a
//! hierarchical [`RelayList`] countries -> cities -> relays. Allows the
//! Electron GUI - which historically consumes the Mullvad list - to display
//! the available Warren exits in its country/city selector without
//! a major frontend refactor.
//!
//! Limitations:
//! - Produced `WireguardRelay` values carry a `wireguard::PublicKey`
//!   built from the 32 bytes of the Warren Ed25519 pubkey. It is a
//!   fake x25519 key, never used to set up an actual WG tunnel in
//!   Warren mode (the tunnel goes through `warren-tunnel` via
//!   `talpid-warren-tunnel`); it only acts as a unique identifier for
//!   the GUI.
//! - `hostname` = first 16 hex chars of the pubkey (enough to
//!   visually distinguish exits in the list).
//! - `latitude`/`longitude` = 0/0 (warren-api `/v1/exits` does not
//!   carry the coordinates). The map will stack all exits on (0,0)
//!   until we enrich with a country->coord table or a server-side
//!   geocoder.
//! - `port_ranges`/`shadowsocks_port_ranges`/`udp2tcp_ports` are
//!   empty (not used on the Warren path).

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};

use mullvad_types::location::Location;
use mullvad_types::relay_list::{
    EndpointData, Relay, RelayList, RelayListCity, RelayListCountry, WireguardRelay,
    WireguardRelayEndpointData,
};
use talpid_types::net::wireguard;
use warren_discovery_core::{ListRead, WarrenRelay, WarrenRelayList};

/// Builds the view of `list`, read from the API at `read`, again once its
/// stale marks stop being believed, and hands it to `publish`, unless a newer
/// list is published first (`published` moves): a view built while a mark
/// was believed shows that exit withdrawn, and the next list may be an hour
/// away.
pub fn rebuild_when_stale_marks_lapse(
    list: WarrenRelayList,
    read: ListRead,
    published: tokio::sync::watch::Receiver<u64>,
    publish: impl FnOnce(RelayList) + Send + 'static,
) {
    fn believed(list: &WarrenRelayList, read: &ListRead) -> bool {
        crate::warren_relay_selector::list_stale_marks(list, Some(read))
            == warren_discovery_core::StaleMarks::Believed
    }
    if !believed(&list, &read) || !list.relays().iter().any(WarrenRelay::is_stale) {
        return;
    }
    let at = *published.borrow();
    tokio::spawn(async move {
        // The contract judges the belief; the wait only aims at its end, and
        // a timer that slept with the host is checked again.
        while believed(&list, &read) {
            let left = warren_discovery_core::STALE_MARK_MAX_AGE_SECS
                .saturating_sub(read.age_secs())
                .max(1);
            tokio::time::sleep(std::time::Duration::from_secs(left)).await;
            if *published.borrow() != at {
                return;
            }
        }
        publish(to_mullvad_relay_list(&list, Some(&read)));
    });
}

/// Publishes a rebuilt view to the shared slot the pull RPC reads, then to
/// the clients.
pub fn publish_view(
    view: std::sync::Arc<std::sync::Mutex<Option<RelayList>>>,
    notifier: crate::management_interface::ManagementInterfaceEventBroadcaster,
) -> impl FnOnce(RelayList) + Send + 'static {
    move |rebuilt| {
        *view
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rebuilt.clone());
        notifier.notify_relay_list(rebuilt);
    }
}

/// Builds a [`RelayList`] (upstream Mullvad format) from a
/// [`WarrenRelayList`].
///
/// Deterministic grouping by `country_code` then `city` (alphabetical
/// order via `BTreeMap`) to produce stable output
/// (useful for GUI regression tests).
///
/// `read` is when the list was read from the API (`None` when unknown): a
/// stale mark withdraws an exit from the view only while the contract
/// believes it, judged as the view is built. The daemon builds the view
/// again when that belief lapses.
#[must_use]
pub fn to_mullvad_relay_list(warren: &WarrenRelayList, read: Option<&ListRead>) -> RelayList {
    let stale_marks = crate::warren_relay_selector::list_stale_marks(warren, read);
    // country_code -> (display_name, city -> (display_name, Vec<&WarrenRelay>))
    let mut by_country: BTreeMap<String, BTreeMap<String, Vec<&WarrenRelay>>> = BTreeMap::new();
    for relay in warren.relays() {
        by_country
            .entry(relay.location().country_code().to_ascii_lowercase())
            .or_default()
            .entry(relay.location().city().to_string())
            .or_default()
            .push(relay);
    }

    let mut countries: Vec<RelayListCountry> = Vec::with_capacity(by_country.len());
    for (country_code, cities_map) in by_country {
        let (lat, lng) = country_centroid(&country_code);
        let mut cities: Vec<RelayListCity> = Vec::with_capacity(cities_map.len());
        for (city_name, relays) in cities_map {
            let city_code = slugify(&city_name);
            let mut wg_relays: Vec<WireguardRelay> = Vec::with_capacity(relays.len());
            for r in relays {
                wg_relays.push(make_wireguard_relay(
                    r,
                    stale_marks,
                    &country_code,
                    &city_name,
                    &city_code,
                    lat,
                    lng,
                ));
            }
            // City-level coordinates: today every Warren
            // country hosts at most one relay, so the country centroid
            // doubles as the city centroid. When a country grows
            // multiple cities we can move to a city-level table (or
            // ship the coordinates from the signed `warren-relays.json`
            // directly - preferable long-term, drops the static table).
            cities.push(RelayListCity {
                name: city_name,
                code: city_code,
                latitude: lat,
                longitude: lng,
                relays: wg_relays,
            });
        }
        countries.push(RelayListCountry {
            name: country_display_name(&country_code),
            code: country_code,
            cities,
        });
    }

    RelayList {
        countries,
        wireguard: EndpointData::default(),
    }
}

fn make_wireguard_relay(
    relay: &WarrenRelay,
    stale_marks: warren_discovery_core::StaleMarks,
    country_code: &str,
    city_name: &str,
    city_code: &str,
    latitude: f64,
    longitude: f64,
) -> WireguardRelay {
    // Warren pubkey = 32 bytes Ed25519, re-interpreted as a
    // `wireguard::PublicKey` to satisfy the GUI type. This key is
    // never consumed by the tunnel: `produce_warren_tunnel_params`
    // pulls the pubkey directly from the `WarrenRelaySelector`, not
    // from the `RelayList` view.
    let endpoint_bytes: [u8; 32] = *relay.endpoint_id().as_bytes();
    let public_key = wireguard::PublicKey::from(endpoint_bytes);

    let hostname = relay_hostname(relay);

    let ipv4 = relay
        .endpoint_addr()
        .ip_addrs()
        .find_map(|addr| match addr {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
        .unwrap_or(Ipv4Addr::UNSPECIFIED);
    let ipv6 = relay
        .endpoint_addr()
        .ip_addrs()
        .find_map(|addr| match addr {
            SocketAddr::V4(_) => None,
            SocketAddr::V6(v6) => Some(*v6.ip()),
        });

    let inner = Relay {
        hostname,
        ipv4_addr_in: ipv4,
        ipv6_addr_in: ipv6,
        // A node the contract's candidacy rule withdraws stays listed, so it
        // can be told from a retired one, and is never offered; a stale mark
        // the list cannot be believed on withdraws nothing.
        active: relay.marks().candidacy(stale_marks).may_dial(),
        weight: relay.weight(),
        location: Location {
            country: country_display_name(country_code),
            country_code: country_code.to_string(),
            city: city_name.to_string(),
            city_code: city_code.to_string(),
            latitude,
            longitude,
        },
    };

    WireguardRelay::new(
        false,                // overridden_ipv4
        false,                // overridden_ipv6
        true,                 // include_in_country
        true,                 // owned (= shown as Warren-owned)
        "warren".to_string(), // provider
        WireguardRelayEndpointData::new(public_key),
        inner,
    )
}

/// The hostname a relay carries in the GUI list: its fleet name. The network
/// stats join reuses it, so the two can never disagree on which row is which
/// exit. Saved locations never key on it: a single-server pick is reduced to
/// its country and city (`warren_query_from_settings`).
pub(crate) fn relay_hostname(relay: &WarrenRelay) -> String {
    exit_label(
        relay.fleet_name(),
        &hex::encode(relay.endpoint_id().as_bytes()),
    )
}

/// How an exit is named on screen: the fleet name the operator knows it by
/// (`fi-hel-bveh1`), or, for a node that has not reported every naming
/// component and on a v10 roster, `warren-` and the first 16 hex characters
/// of its key.
pub(crate) fn exit_label(fleet_name: Option<&str>, pubkey_hex: &str) -> String {
    match fleet_name {
        Some(name) => name.to_owned(),
        None => format!("warren-{}", &pubkey_hex[..16]),
    }
}

/// Rough slug of a city name to produce a `CityCode`
/// (`ascii_lower`, `-` instead of space, removes non
/// `[a-z0-9-]` characters). No uniqueness guarantee - `(country_code,
/// city_code)` must remain unique on the warren-api producer side.
pub(crate) fn slugify(s: &str) -> String {
    let lowered = s.to_lowercase().replace([' ', '_'], "-");
    lowered
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// Display name of a country from its ISO-3166 alpha-2 code.
/// Minimal table, falls back to the code in uppercase if
/// the entry is unknown (the GUI will display "FR", "SE", "US" rather
/// than "France", "Sweden", "United States"). To enrich or replace
/// with an `isocountry`/`celes` crate if needed.
fn country_display_name(code: &str) -> String {
    match code.to_ascii_lowercase().as_str() {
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

/// Geographic centroid (latitude, longitude) of a country from its
/// ISO-3166 alpha-2 code. Values are approximate population/area
/// centers (CIA World Factbook style - accurate to a few degrees,
/// which is the right resolution for a globe-scale VPN map marker).
///
/// Fallback `(0.0, 0.0)` lands at Null Island (Gulf of Guinea); the
/// caller is free to keep the previous coordinate when this is hit,
/// but the renderer side currently overwrites unconditionally, so the
/// fallback IS visible as a marker dot off the West African coast.
/// That visible failure mode is intentional: it cues the operator
/// that a relay's country code is missing from the table here. To
/// fix, either add the entry below or bump the signed
/// `warren-relays.json` schema to carry lat/lng on every relay
/// (preferred long-term; this table is a stopgap).
///
/// MUST keep ISO-3166 alpha-2 codes in sync with
/// [`country_display_name`] - any country listed there should also
/// appear here so the relay list view never silently degrades to
/// Null Island for a supported country.
fn country_centroid(code: &str) -> (f64, f64) {
    // Approximate population centroids (degrees), good enough at
    // the resolution of a 320 × 493 globe canvas. Sources:
    // CIA World Factbook, OECD country profiles.
    match code.to_ascii_lowercase().as_str() {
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

/// Exposes [`country_centroid`] to other modules in the daemon
/// (specifically `tunnel.rs`, which uses the same lookup to populate
/// `GeoIpLocation` on the connecting path). Pub(crate) keeps the API
/// surface internal to the daemon - the table is not a stable
/// downstream contract.
#[must_use]
pub(crate) fn country_centroid_for(code: &str) -> (f64, f64) {
    country_centroid(code)
}

/// Exposes [`country_display_name`] to other modules so the
/// `GeoIpLocation` constructed at relay-selection time in
/// `tunnel.rs::produce_warren_tunnel_params` carries the same
/// human-readable country string the relay-list view ships to the
/// renderer (otherwise the map marker and the connection panel show
/// inconsistent labels - e.g. "Germany" in the panel vs "DE" in the
/// hover popup).
#[must_use]
pub(crate) fn country_display_name_pub(code: &str) -> String {
    country_display_name(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use warren_discovery_core::warren_types::WarrenPubkey;
    use warren_discovery_core::{Addr, Ingress, Listener, Location as WLocation, WarrenRelay};

    fn make_warren_relay(country: &str, city: &str, ipv4: &str, byte_seed: u8) -> WarrenRelay {
        let sk = SigningKey::from_bytes(&[byte_seed; 32]);
        let endpoint_id = WarrenPubkey::from_bytes(sk.verifying_key().to_bytes());
        WarrenRelay::from_public(
            endpoint_id,
            warren_discovery_core::warren_types::ExitId::from_bytes([byte_seed; 16]),
            WLocation::new(country, city),
            100,
            true,
            vec![Ingress::new(
                Addr::new(ipv4.parse().unwrap(), None),
                vec![Listener::new(51820, "quic", "h3")],
            )],
            true,
            false,
        )
    }

    #[test]
    fn empty_list_produces_empty_relay_list() {
        let list = WarrenRelayList::default();
        let out = to_mullvad_relay_list(&list, None);
        assert!(out.countries.is_empty());
    }

    /// Whether the DE exit, marked stale beside a live FR one, is shown
    /// active in the view of a list read at `read`.
    fn stale_de_shown_active(read: Option<&ListRead>) -> bool {
        let live = make_warren_relay("FR", "Paris", "10.0.0.1", 1);
        let stale = make_warren_relay("DE", "Berlin", "10.0.0.5", 5).with_stale(true);
        let out = to_mullvad_relay_list(&WarrenRelayList::new(vec![live, stale]), read);
        let de = out.countries.iter().find(|c| c.code == "de").unwrap();
        de.cities[0].relays[0].active
    }

    #[test]
    fn a_stale_exit_beside_a_live_one_is_shown_inactive_while_its_mark_is_believed() {
        assert!(
            !stale_de_shown_active(Some(&ListRead::now())),
            "a stale node is listed but never offered"
        );
    }

    #[test]
    fn a_stale_mark_of_a_list_read_long_ago_or_at_an_unknown_time_withdraws_nothing() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let long_ago = ListRead::from_saved_wall(
            now.saturating_sub(warren_discovery_core::STALE_MARK_MAX_AGE_SECS),
        );

        assert!(stale_de_shown_active(Some(&long_ago)));
        assert!(stale_de_shown_active(None));
    }

    fn stale_beside_live() -> WarrenRelayList {
        WarrenRelayList::new(vec![
            make_warren_relay("FR", "Paris", "10.0.0.1", 1),
            make_warren_relay("DE", "Berlin", "10.0.0.5", 5).with_stale(true),
        ])
    }

    fn de_active(view: &RelayList) -> bool {
        let de = view.countries.iter().find(|c| c.code == "de").unwrap();
        de.cities[0].relays[0].active
    }

    fn now_unix() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// A read one second short of the window the contract believes a mark.
    fn read_about_to_lapse() -> ListRead {
        ListRead::from_saved_wall(
            now_unix().saturating_sub(warren_discovery_core::STALE_MARK_MAX_AGE_SECS - 1),
        )
    }

    #[tokio::test]
    async fn the_view_is_built_again_once_a_stale_mark_stops_being_believed() {
        let read = read_about_to_lapse();
        assert!(!de_active(&to_mullvad_relay_list(
            &stale_beside_live(),
            Some(&read)
        )));
        let (_published, watched) = tokio::sync::watch::channel(0u64);
        let (tx, rx) = tokio::sync::oneshot::channel();

        rebuild_when_stale_marks_lapse(stale_beside_live(), read, watched, move |view| {
            let _ = tx.send(view);
        });

        let view = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await
            .expect("rebuilt once the mark lapsed")
            .unwrap();
        assert!(de_active(&view), "the lapsed mark withdraws nothing");
    }

    #[tokio::test]
    async fn a_newer_list_published_first_cancels_the_rebuild() {
        let (published, watched) = tokio::sync::watch::channel(0u64);
        let (tx, rx) = tokio::sync::oneshot::channel();

        rebuild_when_stale_marks_lapse(
            stale_beside_live(),
            read_about_to_lapse(),
            watched,
            move |view| {
                let _ = tx.send(view);
            },
        );
        published.send_modify(|n| *n += 1);

        let answer = tokio::time::timeout(std::time::Duration::from_secs(5), rx)
            .await
            .expect("the task ended");
        assert!(answer.is_err(), "nothing is published over the newer list");
    }

    #[test]
    fn a_list_where_every_exit_is_stale_shows_them_all() {
        // The API stopped hearing every heartbeat: that says nothing of the
        // exits, so none is shown withdrawn.
        let stale = make_warren_relay("DE", "Berlin", "10.0.0.5", 5).with_stale(true);
        let out = to_mullvad_relay_list(&WarrenRelayList::new(vec![stale]), Some(&ListRead::now()));
        assert!(out.countries[0].cities[0].relays[0].active);
    }

    #[test]
    fn groups_relays_by_country_and_city() {
        let list = WarrenRelayList::new(vec![
            make_warren_relay("FR", "Paris", "10.0.0.1", 1),
            make_warren_relay("fr", "Paris", "10.0.0.2", 2),
            make_warren_relay("FR", "Lyon", "10.0.0.3", 3),
            make_warren_relay("SE", "Stockholm", "10.0.0.4", 4),
        ]);
        let out = to_mullvad_relay_list(&list, None);
        assert_eq!(out.countries.len(), 2);
        let fr = out.countries.iter().find(|c| c.code == "fr").unwrap();
        assert_eq!(fr.cities.len(), 2);
        let paris = fr.cities.iter().find(|c| c.name == "Paris").unwrap();
        assert_eq!(paris.relays.len(), 2);
        let lyon = fr.cities.iter().find(|c| c.name == "Lyon").unwrap();
        assert_eq!(lyon.relays.len(), 1);
    }

    #[test]
    fn hostname_is_unique_per_relay() {
        let list = WarrenRelayList::new(vec![
            make_warren_relay("FR", "Paris", "10.0.0.1", 1),
            make_warren_relay("FR", "Paris", "10.0.0.2", 2),
        ]);
        let out = to_mullvad_relay_list(&list, None);
        let fr_paris = &out.countries[0].cities[0].relays;
        assert_ne!(fr_paris[0].hostname, fr_paris[1].hostname);
    }

    /// An exit is shown by the fleet name the operator knows it by, as the
    /// v11 roster carries it.
    #[test]
    fn a_named_exit_is_listed_under_its_fleet_name() {
        let named = make_warren_relay("FI", "Helsinki", "10.0.0.1", 1)
            .with_fleet_name(Some("fi-hel-bveh1".to_owned()));
        let out = to_mullvad_relay_list(&WarrenRelayList::new(vec![named]), None);
        assert_eq!(
            out.countries[0].cities[0].relays[0].hostname,
            "fi-hel-bveh1"
        );
    }

    /// Until a node reports every naming component (and on a v10 roster) it
    /// keeps the short key-based label rather than no label at all.
    #[test]
    fn an_unnamed_exit_keeps_its_key_based_label() {
        let unnamed = make_warren_relay("FI", "Helsinki", "10.0.0.1", 1);
        let out = to_mullvad_relay_list(&WarrenRelayList::new(vec![unnamed]), None);
        let hostname = &out.countries[0].cities[0].relays[0].hostname;
        assert!(
            hostname.starts_with("warren-") && hostname.len() == 23,
            "{hostname}"
        );
    }

    #[test]
    fn the_connected_exit_label_prefers_the_fleet_name() {
        assert_eq!(
            exit_label(Some("fi-hel-bveh1"), &"ab".repeat(32)),
            "fi-hel-bveh1"
        );
        assert_eq!(
            exit_label(None, &"ab".repeat(32)),
            "warren-abababababababab"
        );
    }
}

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
use warren_discovery_core::{ListJudge, WarrenRelay, WarrenRelayList};

use crate::warren_relay_selector::DaemonWarrenRelaySelector;

/// The location list the clients read, with the count of the lists published
/// into it: a rebuild of an older list never overwrites a newer one.
#[derive(Clone)]
pub struct SharedView {
    slot: std::sync::Arc<std::sync::Mutex<Option<RelayList>>>,
    published: std::sync::Arc<tokio::sync::watch::Sender<u64>>,
}

impl SharedView {
    /// Over `slot`, which holds the view of the list read at boot, if any.
    pub fn new(slot: std::sync::Arc<std::sync::Mutex<Option<RelayList>>>) -> Self {
        Self {
            slot,
            published: std::sync::Arc::new(tokio::sync::watch::Sender::new(0)),
        }
    }

    /// The version of the view in the slot.
    pub fn version(&self) -> u64 {
        *self.published.borrow()
    }

    /// Puts the view of a newly read list in the slot, and returns its
    /// version. The count moves under the slot's lock, so a rebuild that
    /// compares it under the same lock cannot land in between.
    pub fn publish(&self, view: RelayList) -> u64 {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.published.send_modify(|n| *n = n.wrapping_add(1));
        *slot = Some(view);
        *self.published.borrow()
    }

    /// Puts `rebuilt`, a rebuild of version `at`, in the slot unless a newer
    /// list was published since: whether it did.
    fn republish(&self, rebuilt: RelayList, at: u64) -> bool {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *self.published.borrow() != at {
            return false;
        }
        *slot = Some(rebuilt);
        true
    }
}

/// Longest sleep of a rebuild: tokio's clock does not count a host asleep, so
/// a sleep aimed at the end of the belief may end long after it.
const REBUILD_WAKE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a rebuild sleeps before it asks the contract again, with
/// `left_secs` of belief left on the clocks the read is aged on.
fn rebuild_sleep(left_secs: u64) -> std::time::Duration {
    std::time::Duration::from_secs(left_secs.max(1)).min(REBUILD_WAKE_EVERY)
}

/// Whether the view of `selector`'s list shows an exit withdrawn for a stale
/// mark now: what lapses with the mark's window.
fn withdraws_for_a_stale_mark(selector: &DaemonWarrenRelaySelector) -> bool {
    let judge = selector.judge_now();
    selector.list().relays().iter().any(|relay| {
        relay.is_stale() && !judge.candidacy(relay.endpoint_id().as_bytes()).may_dial()
    })
}

/// Builds the view of `selector`'s list, published in `view` as version `at`,
/// again once the contract's judge no longer withdraws an exit for its stale
/// mark, puts it in `view` and hands it to `notify`, unless a newer list is
/// published first, which ends the wait at once. A view built while a mark
/// was believed shows that exit withdrawn, and the next list may be an hour
/// away.
pub fn rebuild_when_stale_marks_lapse(
    selector: DaemonWarrenRelaySelector,
    at: u64,
    view: SharedView,
    notify: impl FnOnce(RelayList) + Send + 'static,
) {
    let Some(read) = selector.read().copied() else {
        return;
    };
    if !withdraws_for_a_stale_mark(&selector) {
        return;
    }
    let mut published = view.published.subscribe();
    tokio::spawn(async move {
        // The contract judges; the wait only aims at the end of the window.
        while withdraws_for_a_stale_mark(&selector) {
            if *published.borrow_and_update() != at {
                return;
            }
            let left =
                warren_discovery_core::STALE_MARK_MAX_AGE_SECS.saturating_sub(read.age_secs());
            tokio::select! {
                _ = tokio::time::sleep(rebuild_sleep(left)) => {}
                _ = published.changed() => return,
            }
        }
        let rebuilt = to_mullvad_relay_list(selector.list(), &selector.judge_now());
        if view.republish(rebuilt.clone(), at) {
            notify(rebuilt);
        }
    });
}

/// Builds a [`RelayList`] (upstream Mullvad format) from a
/// [`WarrenRelayList`].
///
/// Deterministic grouping by `country_code` then `city` (alphabetical
/// order via `BTreeMap`) to produce stable output
/// (useful for GUI regression tests).
///
/// An exit is shown active when `judge`, the contract's judge of the list
/// as the view is built, says a client with no session may dial it. The
/// daemon builds the view again when a stale mark's window lapses.
#[must_use]
pub fn to_mullvad_relay_list(warren: &WarrenRelayList, judge: &ListJudge) -> RelayList {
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
                    judge,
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
    judge: &ListJudge,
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
        // A node the contract's judge withdraws stays listed, so it can be
        // told from a retired one, and is never offered; one it knows nothing
        // of may be dialled.
        active: judge.candidacy(relay.endpoint_id().as_bytes()).may_dial(),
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
    use warren_discovery_core::{
        Addr, Ingress, ListRead, Listener, Location as WLocation, WarrenRelay,
    };

    /// `list` judged over itself, read at `read`.
    fn own(list: &WarrenRelayList, read: Option<&ListRead>) -> ListJudge {
        let selector = DaemonWarrenRelaySelector::new(list.clone());
        match read {
            Some(read) => selector.read_at(*read).judge(0),
            None => selector.judge(0),
        }
    }

    /// The view of `list` judged over itself, read at `read`.
    fn view_of(list: &WarrenRelayList, read: Option<&ListRead>) -> RelayList {
        to_mullvad_relay_list(list, &own(list, read))
    }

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
        let out = view_of(&list, None);
        assert!(out.countries.is_empty());
    }

    /// Whether the DE exit, marked stale beside a live FR one, is shown
    /// active in the view of a list read at `read`.
    fn stale_de_shown_active(read: Option<&ListRead>) -> bool {
        let list = WarrenRelayList::new(vec![
            make_warren_relay("FR", "Paris", "10.0.0.1", 1),
            make_warren_relay("DE", "Berlin", "10.0.0.5", 5).with_stale(true),
        ]);
        let out = to_mullvad_relay_list(&list, &own(&list, read));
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

    /// A read five seconds short of the window the contract believes a mark.
    fn read_about_to_lapse() -> ListRead {
        ListRead::from_saved_wall(
            now_unix().saturating_sub(warren_discovery_core::STALE_MARK_MAX_AGE_SECS - 5),
        )
    }

    fn shared_view() -> SharedView {
        SharedView::new(std::sync::Arc::default())
    }

    /// The stale DE exit beside a live FR one, read at `read`.
    fn selector_read(read: ListRead) -> DaemonWarrenRelaySelector {
        DaemonWarrenRelaySelector::new(stale_beside_live()).read_at(read)
    }

    #[tokio::test]
    async fn the_view_is_built_again_once_a_stale_mark_stops_being_believed() {
        let read = read_about_to_lapse();
        assert!(!de_active(&view_of(&stale_beside_live(), Some(&read))));
        let view = shared_view();
        let at = view.publish(view_of(&stale_beside_live(), Some(&read)));
        let (tx, rx) = tokio::sync::oneshot::channel();

        rebuild_when_stale_marks_lapse(selector_read(read), at, view.clone(), move |view| {
            let _ = tx.send(view);
        });

        let rebuilt = tokio::time::timeout(std::time::Duration::from_secs(20), rx)
            .await
            .expect("rebuilt once the mark lapsed")
            .unwrap();
        assert!(de_active(&rebuilt), "the lapsed mark withdraws nothing");
        assert!(de_active(view.slot.lock().unwrap().as_ref().unwrap()));
    }

    #[tokio::test]
    async fn a_newer_list_published_first_cancels_the_rebuild() {
        let view = shared_view();
        let read = read_about_to_lapse();
        let at = view.publish(view_of(&stale_beside_live(), Some(&read)));
        let (tx, rx) = tokio::sync::oneshot::channel();

        rebuild_when_stale_marks_lapse(selector_read(read), at, view.clone(), move |view| {
            let _ = tx.send(view);
        });
        // The rebuild is asleep, waiting for the mark to lapse.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let newer = view.publish(RelayList::empty());

        // Ended at once, well before the mark lapses.
        let answer = tokio::time::timeout(std::time::Duration::from_secs(1), rx)
            .await
            .expect("the task ended at once");
        assert!(answer.is_err(), "nothing is published over the newer list");
        assert_eq!(view.version(), newer);
        assert!(
            view.slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .countries
                .is_empty()
        );
    }

    #[test]
    fn a_rebuild_of_an_older_list_never_overwrites_a_newer_one() {
        let view = shared_view();
        let at = view.publish(view_of(&stale_beside_live(), None));
        view.publish(RelayList::empty());

        assert!(!view.republish(view_of(&stale_beside_live(), None), at));
        assert!(
            view.slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .countries
                .is_empty()
        );
    }

    #[test]
    fn a_rebuild_wakes_at_least_every_30_s() {
        assert_eq!(rebuild_sleep(599), std::time::Duration::from_secs(30));
        assert_eq!(rebuild_sleep(12), std::time::Duration::from_secs(12));
        assert_eq!(rebuild_sleep(0), std::time::Duration::from_secs(1));
    }

    #[test]
    fn a_list_where_every_exit_is_stale_shows_them_all() {
        // The API stopped hearing every heartbeat: that says nothing of the
        // exits, so none is shown withdrawn.
        let stale = make_warren_relay("DE", "Berlin", "10.0.0.5", 5).with_stale(true);
        let out = view_of(&WarrenRelayList::new(vec![stale]), Some(&ListRead::now()));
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
        let out = view_of(&list, None);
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
        let out = view_of(&list, None);
        let fr_paris = &out.countries[0].cities[0].relays;
        assert_ne!(fr_paris[0].hostname, fr_paris[1].hostname);
    }

    /// An exit is shown by the fleet name the operator knows it by, as the
    /// v11 roster carries it.
    #[test]
    fn a_named_exit_is_listed_under_its_fleet_name() {
        let named = make_warren_relay("FI", "Helsinki", "10.0.0.1", 1)
            .with_fleet_name(Some("fi-hel-bveh1".to_owned()));
        let out = view_of(&WarrenRelayList::new(vec![named]), None);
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
        let out = view_of(&WarrenRelayList::new(vec![unnamed]), None);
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

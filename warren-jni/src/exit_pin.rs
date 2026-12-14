//! The exit an Android dial goes to: the one node a location pin (country,
//! city or a single exit) resolves to over the relay list `listRelays`
//! verified, and the alternative a drop retry moves to. Pure JSON in, JSON
//! out, so the JNI export is a thin shell and the host tests exercise the
//! exact bytes Kotlin sends and reads.
//!
//! Scoping (active rows inside the pin, the failover's same-country
//! preference) is spelled here; the pick among the survivors is the shared
//! `warren_discovery_core::pick_exit` (highest weight, ties broken by the
//! smallest exit id), the rule the desktop daemon dials by, so two equal
//! weight exits in one country land on the same node on every platform.
//! The Kotlin copy this replaced broke ties on the LARGEST id.

use serde::Deserialize;
use warren_discovery_core::{ExitCandidate, ListJudge, ListRead, NodeMarks, pick_exit};
use warrenguard_wire::{PUBKEY_LEN, WarrenPubkey};

/// What the user pinned in the location picker, as Kotlin's `ExitPin`
/// crosses the boundary: `{"kind":"automatic"}`,
/// `{"kind":"country","country":..}`, `{"kind":"city","country":..,"city":..}`
/// or `{"kind":"exit","exit_id":..}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum ExitPinSpec {
    /// Nothing pinned: the connect path applies its own fallback chain.
    Automatic,
    /// Any active exit in `country` (ISO alpha-2, matched case-insensitively).
    Country { country: String },
    /// Any active exit in `city` of `country`, both matched case-insensitively.
    City { country: String, city: String },
    /// One specific exit, by its 16-byte exit id (lowercase hex).
    Exit { exit_id: String },
}

/// One row of the relay list in the schema `listRelays` projects (the
/// Kotlin `WarrenRelaySummary`); only the fields the choice reads are
/// decoded, the rest are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct RelayRow {
    pub exit_id: String,
    #[serde(default)]
    pub exit_pubkey_hex: String,
    pub country: String,
    #[serde(default)]
    pub city: String,
    pub active: bool,
    pub weight: u64,
    /// The signed list marks the exit stale: the API stopped hearing it.
    #[serde(default)]
    pub stale: bool,
    /// When the list this row came from was read from the API (unix
    /// seconds), `None` for a row cached before rows carried it.
    #[serde(default)]
    pub read_at_unix: Option<u64>,
    /// The signed expiry of the list this row came from (unix seconds),
    /// `None` for a row cached before rows carried it: past it, the list
    /// withdraws nothing it lists.
    #[serde(default)]
    pub expires_at_unix: Option<u64>,
    /// The keys (hex) of the exits the list this row came from names as
    /// evicted, listed or not: withdrawn whatever the list's age or expiry.
    #[serde(default)]
    pub evicted: Vec<String>,
}

/// What a judged row's `active` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Judgement {
    /// Whether a client with no session may dial the exit
    /// ([`warren_discovery_core::Candidacy::may_dial`]): a candidate, or an
    /// exit the list cannot say anything of.
    Dial,
    /// Whether the exit may draw a session back from a working fallback
    /// ([`warren_discovery_core::Candidacy::serves_a_return`]): a candidate
    /// only, since leaving a tunnel that works for an exit of unknown standing
    /// risks the outage the fallback avoided.
    Return,
}

/// The age of the list `rows` came from at `now_unix` (`u64::MAX` when its
/// read time is unknown), and whether it is past its signed expiry.
fn list_age_and_expiry(rows: &[RelayRow], now_unix: u64) -> (u64, bool) {
    let age = rows
        .iter()
        .find_map(|row| row.read_at_unix)
        .map_or(u64::MAX, |read_at| {
            ListRead::from_saved_wall(read_at).age_secs_at(ListRead::from_saved_wall(now_unix))
        });
    let expired = rows
        .iter()
        .find_map(|row| row.expires_at_unix)
        .is_some_and(|expires_at| now_unix >= expires_at);
    (age, expired)
}

/// The exits the list `rows` came from names as evicted; a key Rust cannot
/// read names nothing.
fn list_evicted(rows: &[RelayRow]) -> Vec<WarrenPubkey> {
    rows.iter()
        .find(|row| !row.evicted.is_empty())
        .map(|row| {
            row.evicted
                .iter()
                .filter_map(|key| WarrenPubkey::from_hex(key).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `relays` with each row's `active` replaced by what the contract's judge of
/// the list says at `now_unix`, as `judgement` asks it. A stale mark
/// withdraws an exit only while the list is young and most of it is fresh,
/// and a list past its signed expiry withdraws nothing it lists, judged here
/// at the dial: the catalogue Kotlin holds can be an hour old, so the
/// judgement cannot be made when it is fetched. Android dials only exits the
/// list carries, so the list is judged over itself.
fn judged(mut relays: Vec<RelayRow>, now_unix: u64, judgement: Judgement) -> Vec<RelayRow> {
    let (age, expired) = list_age_and_expiry(&relays, now_unix);
    // The rows' positions are their keys: the judge needs one per row, and
    // the list is judged over its own rows only.
    let key = |i: usize| {
        let mut key = [0u8; 32];
        key[..8].copy_from_slice(&(i as u64).to_be_bytes());
        key
    };
    let evicted = list_evicted(&relays);
    let evicted_rows: Vec<WarrenPubkey> = relays
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            WarrenPubkey::from_hex(&row.exit_pubkey_hex).is_ok_and(|key| evicted.contains(&key))
        })
        .map(|(i, _)| WarrenPubkey::from_bytes(key(i)))
        .collect();
    let judge = ListJudge::new(
        (0..relays.len()).map(key),
        relays.iter().enumerate().map(|(i, row)| {
            (
                key(i),
                NodeMarks {
                    active: row.active,
                    // A zero weight is the operator's withdrawal, the same
                    // authority as a drain: never dialled.
                    weight: row.weight,
                    stale: row.stale,
                },
            )
        }),
        age,
        expired,
    )
    .with_evicted(&evicted_rows);
    for (i, row) in relays.iter_mut().enumerate() {
        let candidacy = judge.candidacy(&key(i));
        row.active = match judgement {
            Judgement::Dial => candidacy.may_dial(),
            Judgement::Return => candidacy.serves_a_return(),
        };
    }
    relays
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// `relays` with the rows of `below_floor` (exit ids) made inactive: the
/// session refuses to dial an exit offering no seal at its floor, so an
/// automatic choice never lands on one.
fn without_exits_below_floor(mut relays: Vec<RelayRow>, below_floor: &[[u8; 16]]) -> Vec<RelayRow> {
    for row in &mut relays {
        if exit_id16(&row.exit_id).is_some_and(|id| below_floor.contains(&id)) {
            row.active = false;
        }
    }
    relays
}

/// The relay rows Kotlin handed over, judged now for a dial.
fn decode_relays(relays_json: &str) -> Option<Vec<RelayRow>> {
    decode::<Vec<RelayRow>>("relay list", relays_json)
        .map(|rows| judged(rows, now_unix(), Judgement::Dial))
}

/// Index into `relays` of the exit `pin` dials, or `None` when the pin
/// names nothing usable (an empty scope, an inactive exit, or
/// [`ExitPinSpec::Automatic`], which pins nothing on purpose so the
/// caller's own fallback chain still runs).
#[must_use]
pub(crate) fn resolve_exit_pin(pin: &ExitPinSpec, relays: &[RelayRow]) -> Option<usize> {
    if *pin == ExitPinSpec::Automatic {
        return None;
    }
    let scope: Vec<usize> = relays
        .iter()
        .enumerate()
        .filter(|(_, r)| r.active && admits(pin, None, r))
        .map(|(i, _)| i)
        .collect();
    pick_among(relays, &scope)
}

/// Index into `relays` of the exit an unpinned dial goes to: the shared
/// pick among the active rows of the preferred `exit_country`, and among
/// every active row when that country has none.
///
/// An [`ExitPinSpec::Automatic`] pin names no scope, so the choice belongs
/// to the connect path rather than to [`resolve_exit_pin`]. It lives here
/// so it is the shared `warren_discovery_core::pick_exit` too: the Kotlin
/// chain this replaced took the first active row of the list, which
/// ignored the fleet's weights on the configuration most users run while
/// the daemon and iOS applied the shared rule to the same directory.
///
/// The country is a preference, not a pin: when nothing in it is active the
/// dial takes the heaviest exit anywhere rather than refusing to connect.
#[must_use]
pub(crate) fn resolve_automatic_exit(
    exit_country: Option<&str>,
    relays: &[RelayRow],
) -> Option<usize> {
    let preferred: Vec<usize> = relays
        .iter()
        .enumerate()
        .filter(|(_, r)| r.active && admits(&ExitPinSpec::Automatic, exit_country, r))
        .map(|(i, _)| i)
        .collect();
    pick_among(relays, &preferred).or_else(|| {
        let anywhere: Vec<usize> = relays
            .iter()
            .enumerate()
            .filter(|(_, r)| r.active)
            .map(|(i, _)| i)
            .collect();
        pick_among(relays, &anywhere)
    })
}

/// Index into `relays` of the exit an automatic retry dials once the exit
/// with `failed_exit_pubkey_hex` dropped, or `None` when the pin leaves no
/// alternative (the retry then redials the same exit).
///
/// The desktop selector's failover policy
/// (`WarrenRelaySelector::select_failover_alternative`): an active
/// alternative inside the pinned scope, in the failed exit's own country
/// first, then in any country the scope allows, never the failed exit
/// itself. An automatic pin is scoped by `exit_country` when one is
/// preferred. The pick among the candidates is [`resolve_exit_pin`]'s, so
/// the same drop lands on the same alternative every time.
#[must_use]
pub(crate) fn resolve_failover_exit(
    pin: &ExitPinSpec,
    exit_country: Option<&str>,
    relays: &[RelayRow],
    failed_exit_pubkey_hex: &str,
) -> Option<usize> {
    let in_scope: Vec<usize> = relays
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.active && r.exit_pubkey_hex != failed_exit_pubkey_hex && admits(pin, exit_country, r)
        })
        .map(|(i, _)| i)
        .collect();
    let failed_country = relays
        .iter()
        .find(|r| r.exit_pubkey_hex == failed_exit_pubkey_hex)
        .map(|r| r.country.as_str());
    let same_country: Vec<usize> = failed_country
        .map(|c| {
            in_scope
                .iter()
                .copied()
                .filter(|&i| relays[i].country.eq_ignore_ascii_case(c))
                .collect()
        })
        .unwrap_or_default();
    pick_among(
        relays,
        if same_country.is_empty() {
            &in_scope
        } else {
            &same_country
        },
    )
}

/// Whether `relay` is inside the pin's scope. `exit_country` only matters
/// to an automatic pin, which the failover narrows to the preferred exit
/// country when one is set.
fn admits(pin: &ExitPinSpec, exit_country: Option<&str>, relay: &RelayRow) -> bool {
    match pin {
        ExitPinSpec::Automatic => exit_country
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .is_none_or(|c| relay.country.eq_ignore_ascii_case(c)),
        ExitPinSpec::Exit { exit_id } => relay.exit_id == *exit_id,
        ExitPinSpec::City { country, city } => {
            relay.country.eq_ignore_ascii_case(country) && relay.city.eq_ignore_ascii_case(city)
        }
        ExitPinSpec::Country { country } => relay.country.eq_ignore_ascii_case(country),
    }
}

/// The shared pick over the rows `scope` indexes. A row whose exit id is
/// not 16 bytes cannot be named in a setup frame, so it is never dialed
/// (the list is Rust's own projection, so this is a defence, not a path).
fn pick_among(relays: &[RelayRow], scope: &[usize]) -> Option<usize> {
    let dialable: Vec<(usize, ExitCandidate)> = scope
        .iter()
        .filter_map(|&i| {
            exit_id16(&relays[i].exit_id).map(|exit_id| {
                (
                    i,
                    ExitCandidate {
                        weight: relays[i].weight,
                        exit_id,
                    },
                )
            })
        })
        .collect();
    let candidates: Vec<ExitCandidate> = dialable.iter().map(|(_, c)| *c).collect();
    pick_exit(&candidates).map(|k| dialable[k].0)
}

fn exit_id16(hex_id: &str) -> Option<[u8; 16]> {
    hex::decode(hex_id).ok()?.try_into().ok()
}

/// The JNI answer: `{"index":<n>}` when a row was chosen, `{"index":null}`
/// otherwise (nothing usable, or an input Rust could not read).
fn index_json(index: Option<usize>) -> String {
    serde_json::json!({ "index": index }).to_string()
}

fn decode<T: for<'de> Deserialize<'de>>(what: &str, json: &str) -> Option<T> {
    match serde_json::from_str(json) {
        Ok(v) => Some(v),
        Err(_) => {
            // The class only: the payload names exits and cities the user chose.
            log::warn!("exit pin: could not decode the {what} handed over JNI");
            None
        }
    }
}

/// [`resolve_exit_pin`] over the JSON Kotlin hands the JNI export:
/// `pin_json` an `ExitPin`, `relays_json` the `listRelays` array.
/// `below_floor` is [`resolve_automatic_exit_json`]'s: a country or city pin
/// leaves those exits out like any other choice, and a pinned exit is never
/// replaced. Returns [`index_json`].
#[must_use]
pub(crate) fn resolve_exit_pin_json(
    pin_json: &str,
    relays_json: &str,
    below_floor: &[[u8; 16]],
) -> String {
    let picked = match (
        decode::<ExitPinSpec>("pin", pin_json),
        decode_relays(relays_json),
    ) {
        (Some(pin), Some(relays)) => {
            let relays = at_floor_unless_one_exit(&pin, relays, below_floor);
            resolve_exit_pin(&pin, &relays)
        }
        _ => None,
    };
    index_json(picked)
}

/// `relays` for `pin`'s choice: without the exits of `below_floor`, except
/// under a pin naming one exit, which is never replaced.
fn at_floor_unless_one_exit(
    pin: &ExitPinSpec,
    relays: Vec<RelayRow>,
    below_floor: &[[u8; 16]],
) -> Vec<RelayRow> {
    if matches!(pin, ExitPinSpec::Exit { .. }) {
        relays
    } else {
        without_exits_below_floor(relays, below_floor)
    }
}

/// [`resolve_exit_pin_json`] for the return to a pin a withdrawal moved the
/// session off: only an exit the list shows as a candidate counts, never one
/// it can say nothing of (`Candidacy::serves_a_return`).
#[must_use]
pub(crate) fn resolve_exit_pin_for_return_json(
    pin_json: &str,
    relays_json: &str,
    below_floor: &[[u8; 16]],
) -> String {
    let picked = match (
        decode::<ExitPinSpec>("pin", pin_json),
        decode::<Vec<RelayRow>>("relay list", relays_json)
            .map(|rows| judged(rows, now_unix(), Judgement::Return)),
    ) {
        (Some(pin), Some(relays)) => {
            let relays = at_floor_unless_one_exit(&pin, relays, below_floor);
            resolve_exit_pin(&pin, &relays)
        }
        _ => None,
    };
    index_json(picked)
}

/// [`resolve_automatic_exit`] over the JSON Kotlin hands the JNI export; an
/// empty `exit_country` is "none preferred". `below_floor` names, by exit id,
/// the exits whose signed descriptor offers no seal at the session's floor,
/// which the choice leaves out. Returns [`index_json`].
#[must_use]
pub(crate) fn resolve_automatic_exit_json(
    exit_country: &str,
    relays_json: &str,
    below_floor: &[[u8; 16]],
) -> String {
    let picked = decode_relays(relays_json).and_then(|relays| {
        resolve_automatic_exit(
            Some(exit_country).filter(|c| !c.trim().is_empty()),
            &without_exits_below_floor(relays, below_floor),
        )
    });
    index_json(picked)
}

/// [`resolve_failover_exit`] over the JSON Kotlin hands the JNI export; an
/// empty `exit_country` is "none preferred", and `below_floor` is
/// [`resolve_automatic_exit_json`]'s. Returns [`index_json`].
#[must_use]
pub(crate) fn resolve_failover_exit_json(
    pin_json: &str,
    exit_country: &str,
    relays_json: &str,
    failed_exit_pubkey_hex: &str,
    below_floor: &[[u8; 16]],
) -> String {
    let picked = match (
        decode::<ExitPinSpec>("pin", pin_json),
        decode_relays(relays_json),
    ) {
        (Some(pin), Some(relays)) => resolve_failover_exit(
            &pin,
            Some(exit_country).filter(|c| !c.trim().is_empty()),
            &without_exits_below_floor(relays, below_floor),
            failed_exit_pubkey_hex,
        ),
        _ => None,
    };
    index_json(picked)
}

/// Which nodes of a multihop directory the signed list withdraws, by the
/// directory's exit keys (`directory_keys`, the nodes in directory order), over
/// the `listRelays` rows Kotlin dialled with (`relays_json`), judged at
/// `now_unix` with the contract's [`ListJudge`] over the directory's fleet: a
/// node drained or parked, marked stale while the list is believed, or dropped
/// from the list while most of the fleet is fresh. No list, or one Rust cannot
/// read, withdraws nothing: there is no evidence.
#[must_use]
pub(crate) fn withdrawn_nodes(
    directory_keys: &[[u8; PUBKEY_LEN]],
    relays_json: Option<&str>,
    now_unix: u64,
) -> Vec<bool> {
    let Some(rows) = relays_json.and_then(|json| decode::<Vec<RelayRow>>("relay list", json))
    else {
        return vec![false; directory_keys.len()];
    };
    let judge = directory_judge(directory_keys.iter().copied(), &rows, now_unix);
    directory_keys
        .iter()
        .map(|key| !judge.candidacy(key).may_dial())
        .collect()
}

/// Whether the pinned entry `country` has a node a session moved off that
/// country may go back to, by the rule the dial picks its entry with
/// (`crate::circuit_select::entry_pool`): distinct from the exit the return
/// goes to (`exit`, when the return knows it), shown by the list as a
/// candidate (`Candidacy::serves_a_return`, judged like [`withdrawn_nodes`]),
/// and routed by this network (`reachable` keeps, in order, the indices into
/// `nodes` it can route). `nodes` are the directory's exit key and country, in
/// directory order. No list, or one Rust cannot read, withdraws nothing.
#[must_use]
pub(crate) fn entry_country_serves_a_return(
    nodes: &[([u8; PUBKEY_LEN], String)],
    relays_json: Option<&str>,
    country: &str,
    exit: Option<&[u8; PUBKEY_LEN]>,
    reachable: impl FnOnce(&[usize]) -> Vec<usize>,
    now_unix: u64,
) -> bool {
    let in_country = |c: &str| c.eq_ignore_ascii_case(country.trim());
    let fronts = |key: &[u8; PUBKEY_LEN], c: &str| in_country(c) && Some(key) != exit;
    let candidates: Vec<usize> =
        match relays_json.and_then(|json| decode::<Vec<RelayRow>>("relay list", json)) {
            None => (0..nodes.len())
                .filter(|&i| fronts(&nodes[i].0, &nodes[i].1))
                .collect(),
            Some(rows) => {
                let judge = directory_judge(nodes.iter().map(|(key, _)| *key), &rows, now_unix);
                (0..nodes.len())
                    .filter(|&i| {
                        fronts(&nodes[i].0, &nodes[i].1)
                            && judge.candidacy(&nodes[i].0).serves_a_return()
                    })
                    .collect()
            }
        };
    !candidates.is_empty() && !reachable(&candidates).is_empty()
}

/// The judge of `rows` over the directory's exit keys, as of `now_unix`.
fn directory_judge(
    directory_keys: impl IntoIterator<Item = [u8; PUBKEY_LEN]>,
    rows: &[RelayRow],
    now_unix: u64,
) -> ListJudge {
    let (age, expired) = list_age_and_expiry(rows, now_unix);
    let listed = rows.iter().filter_map(|row| {
        let key: [u8; PUBKEY_LEN] = hex::decode(&row.exit_pubkey_hex).ok()?.try_into().ok()?;
        Some((
            key,
            NodeMarks {
                active: row.active,
                weight: row.weight,
                stale: row.stale,
            },
        ))
    });
    ListJudge::new(directory_keys, listed, age, expired).with_evicted(&list_evicted(rows))
}

/// Whether the exit of `exit_pubkey_hex` may still be dialled over the relay
/// list Kotlin holds, judged now: listed and not withdrawn. A read of the list
/// that withdraws the exit a session keeps redialling (a drain, a stale mark,
/// an exit the list dropped) is what moves that session elsewhere; one that
/// does not withdraw it moves nothing. `false` for an input Rust cannot read.
#[must_use]
pub(crate) fn exit_dialable_json(relays_json: &str, exit_pubkey_hex: &str) -> bool {
    decode_relays(relays_json).is_some_and(|relays| {
        relays
            .iter()
            .any(|row| row.active && row.exit_pubkey_hex.eq_ignore_ascii_case(exit_pubkey_hex))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of exit key `[n; 32]`, read `ago` seconds before now.
    fn keyed_row(n: u8, active: bool, weight: u64, stale: bool, ago: u64) -> serde_json::Value {
        serde_json::json!({
            "exit_id": id(n), "exit_pubkey_hex": hex::encode([n; 32]), "endpoint": "10.0.0.1:443",
            "country": "DE", "city": "Berlin", "active": active, "weight": weight,
            "stale": stale, "read_at_unix": now_unix() - ago,
        })
    }

    #[test]
    fn the_directory_nodes_the_list_withdraws_are_named() {
        // Four nodes: 1 fresh, 2 drained, 3 marked stale, 4 dropped, 5 and 6
        // fresh, so most of the fleet is fresh and the marks are believed.
        let directory: Vec<[u8; 32]> = (1..=6).map(|n| [n; 32]).collect();
        let rows = serde_json::Value::Array(vec![
            keyed_row(1, true, 100, false, 10),
            keyed_row(2, false, 100, false, 10),
            keyed_row(3, true, 100, true, 10),
            keyed_row(5, true, 100, false, 10),
            keyed_row(6, true, 0, false, 10),
        ])
        .to_string();

        let withdrawn = withdrawn_nodes(&directory, Some(&rows), now_unix());

        assert_eq!(withdrawn, vec![false, true, true, true, false, true]);
    }

    /// The pinned entry country serves a return only through a node the list
    /// shows as a candidate: a drained one, one it dropped, or one marked
    /// stale while the list is believed does not.
    #[test]
    fn an_entry_country_serves_a_return_only_through_a_candidate() {
        let nodes: Vec<([u8; 32], String)> = (1..=6)
            .map(|n| ([n; 32], if n <= 3 { "SE" } else { "FI" }.to_owned()))
            .collect();
        let rows = |se: Vec<serde_json::Value>| {
            let mut all = se;
            all.extend((4..=6).map(|n| keyed_row(n, true, 100, false, 10)));
            serde_json::Value::Array(all).to_string()
        };
        let withdrawn = rows(vec![
            keyed_row(1, false, 100, false, 10),
            keyed_row(2, true, 100, true, 10),
        ]);
        let back = rows(vec![keyed_row(1, true, 100, false, 10)]);

        let all = |c: &[usize]| c.to_vec();
        assert!(!entry_country_serves_a_return(
            &nodes,
            Some(&withdrawn),
            "se",
            None,
            all,
            now_unix()
        ));
        assert!(entry_country_serves_a_return(
            &nodes,
            Some(&back),
            "SE",
            None,
            all,
            now_unix()
        ));
        assert!(
            entry_country_serves_a_return(&nodes, None, "SE", None, all, now_unix()),
            "no list"
        );
        assert!(
            !entry_country_serves_a_return(&nodes, None, "DE", None, all, now_unix()),
            "no node there"
        );
    }

    /// The return asks of the entry country what the dial asks of an entry:
    /// one that is not the exit the return goes to, and that this network
    /// routes. Otherwise the session goes back only to fail its dial.
    #[test]
    fn an_entry_country_serves_a_return_only_through_an_entry_the_dial_would_take() {
        let nodes: Vec<([u8; 32], String)> =
            vec![([1; 32], "SE".to_owned()), ([2; 32], "FI".to_owned())];
        let all = |c: &[usize]| c.to_vec();

        assert!(
            !entry_country_serves_a_return(&nodes, None, "SE", Some(&[1; 32]), all, now_unix()),
            "the only SE node is the exit the return goes to"
        );
        assert!(entry_country_serves_a_return(
            &nodes,
            None,
            "SE",
            Some(&[2; 32]),
            all,
            now_unix()
        ));
        assert!(
            !entry_country_serves_a_return(
                &nodes,
                None,
                "SE",
                None,
                |_: &[usize]| Vec::new(),
                now_unix()
            ),
            "this network routes no SE node"
        );
    }

    #[test]
    fn a_list_that_lost_most_of_the_fleet_or_no_list_withdraws_no_node() {
        let directory: Vec<[u8; 32]> = (1..=4).map(|n| [n; 32]).collect();
        let stalled =
            serde_json::Value::Array(vec![keyed_row(1, true, 100, false, 10)]).to_string();

        assert_eq!(
            withdrawn_nodes(&directory, Some(&stalled), now_unix()),
            vec![false; 4]
        );
        assert_eq!(
            withdrawn_nodes(&directory, None, now_unix()),
            vec![false; 4]
        );
        assert_eq!(
            withdrawn_nodes(&directory, Some("{"), now_unix()),
            vec![false; 4]
        );
    }

    #[test]
    fn an_exit_is_dialable_only_while_the_list_carries_it_and_withdraws_nothing_of_it() {
        let rows = stale_heavier_german(Some(10));
        assert!(exit_dialable_json(&rows, "aa"));
        assert!(
            !exit_dialable_json(&rows, "bb"),
            "marked stale in a young list"
        );
        assert!(!exit_dialable_json(&rows, "dd"), "not in the list");
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        assert!(exit_dialable_json(
            &stale_heavier_german(Some(window)),
            "BB"
        ));
        assert!(!exit_dialable_json("{", "aa"));
    }

    /// A 16-byte exit id whose last byte is `n`, as lowercase hex.
    fn id(n: u8) -> String {
        format!("{n:032x}")
    }

    #[test]
    fn automatic_selection_leaves_out_an_exit_without_a_suite_at_or_above_the_floor() {
        // Row 1 is the heaviest German exit and offers the classical seal
        // alone; the Android session dials at the post-quantum floor.
        let rows = serde_json::to_string(&[
            serde_json::json!({"exit_id": id(1), "exit_pubkey_hex": "k-1", "country": "DE", "active": true, "weight": 100}),
            serde_json::json!({"exit_id": id(2), "exit_pubkey_hex": "k-2", "country": "DE", "active": true, "weight": 10}),
            serde_json::json!({"exit_id": id(3), "exit_pubkey_hex": "k-3", "country": "FR", "active": true, "weight": 10}),
        ])
        .expect("rows");
        let below_floor = [exit_id16(&id(1)).expect("16 bytes")];

        assert_eq!(
            resolve_automatic_exit_json("DE", &rows, &below_floor),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_failover_exit_json(r#"{"kind":"automatic"}"#, "", &rows, "k-3", &below_floor),
            r#"{"index":1}"#,
            "a failover from FR lands on the sealed German exit"
        );
    }

    #[test]
    fn a_pinned_country_leaves_out_its_exit_below_the_floor_and_a_pinned_exit_is_kept() {
        // Row 0 is the heavier German exit and offers the classical seal alone.
        let rows = serde_json::to_string(&[
            serde_json::json!({"exit_id": id(1), "exit_pubkey_hex": "k-1", "country": "DE", "active": true, "weight": 100}),
            serde_json::json!({"exit_id": id(2), "exit_pubkey_hex": "k-2", "country": "DE", "active": true, "weight": 10}),
        ])
        .expect("rows");
        let below_floor = [exit_id16(&id(1)).expect("16 bytes")];
        let pinned_exit = format!(r#"{{"kind":"exit","exit_id":"{}"}}"#, id(1));

        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &below_floor),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_exit_pin_for_return_json(PIN_COUNTRY_DE, &rows, &below_floor),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_exit_pin_json(&pinned_exit, &rows, &below_floor),
            r#"{"index":0}"#,
            "a pinned exit is never replaced"
        );
    }

    fn relay(n: u8, country: &str, city: &str, active: bool, weight: u64) -> RelayRow {
        RelayRow {
            exit_id: id(n),
            exit_pubkey_hex: format!("k-{n}"),
            country: country.to_owned(),
            city: city.to_owned(),
            active,
            weight,
            stale: false,
            read_at_unix: None,
            expires_at_unix: None,
            evicted: Vec::new(),
        }
    }

    /// Two German rows, the heavier one marked stale, read `ago` seconds ago
    /// (`None`: a row cached before rows carried the read time), and a French
    /// one.
    fn stale_heavier_german(ago: Option<u64>) -> String {
        let read_at = ago.map(|ago| now_unix() - ago);
        serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Frankfurt", "active": true, "weight": 10, "read_at_unix": read_at},
            {"exit_id": id(2), "exit_pubkey_hex": "bb", "endpoint": "10.0.0.2:443", "country": "DE",
             "city": "Berlin", "active": true, "weight": 30, "stale": true, "read_at_unix": read_at},
            {"exit_id": id(3), "exit_pubkey_hex": "cc", "endpoint": "10.0.0.3:443", "country": "FR",
             "city": "Paris", "active": true, "weight": 50, "read_at_unix": read_at},
        ])
        .to_string()
    }

    #[test]
    fn a_dial_never_goes_to_an_exit_a_young_list_marks_stale() {
        // A dead exit stays active and weighted in the list, which marks it
        // stale once it is silent past its heartbeat window.
        let rows = stale_heavier_german(Some(10));
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":0}"#
        );
        assert_eq!(
            resolve_failover_exit_json(PIN_COUNTRY_DE, "", &rows, "aa", &[]),
            r#"{"index":null}"#,
            "Germany has no spare: its other exit is dead"
        );
    }

    #[test]
    fn a_stale_mark_past_the_window_or_of_unknown_age_withdraws_nothing() {
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        for rows in [
            stale_heavier_german(Some(window)),
            stale_heavier_german(None),
        ] {
            assert_eq!(
                resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
                r#"{"index":1}"#
            );
        }
    }

    #[test]
    fn a_list_where_most_of_the_fleet_is_stale_withdraws_nothing() {
        // The API stopped hearing every heartbeat (2026-08-29): that says
        // nothing of the exits.
        let rows = serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Frankfurt", "active": true, "weight": 10, "stale": true, "read_at_unix": now_unix()},
            {"exit_id": id(2), "exit_pubkey_hex": "bb", "endpoint": "10.0.0.2:443", "country": "DE",
             "city": "Berlin", "active": true, "weight": 30, "stale": true, "read_at_unix": now_unix()},
        ])
        .to_string();
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":1}"#
        );
    }

    /// The pin's exit is marked stale in a list too old for the mark to be
    /// believed: a dial may go to it, nothing may draw a working fallback back
    /// to it.
    #[test]
    fn an_exit_of_unknown_standing_is_dialled_but_never_returned_to() {
        let window = warren_discovery_core::STALE_MARK_MAX_AGE_SECS;
        let read_at = now_unix() - window;
        let rows = serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Berlin", "active": true, "weight": 10, "stale": true, "read_at_unix": read_at},
            {"exit_id": id(2), "exit_pubkey_hex": "bb", "endpoint": "10.0.0.2:443", "country": "FR",
             "city": "Paris", "active": true, "weight": 30, "read_at_unix": read_at},
        ])
        .to_string();

        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":0}"#
        );
        assert_eq!(
            resolve_exit_pin_for_return_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_exit_pin_for_return_json(r#"{"kind":"country","country":"FR"}"#, &rows, &[]),
            r#"{"index":1}"#,
            "a candidate serves a return"
        );
    }

    /// Past its signed expiry a list withdraws nothing it lists, the
    /// contract's rule: the pin wins over a list nobody can refresh.
    #[test]
    fn a_list_past_its_expiry_withdraws_nothing_it_lists() {
        let mut rows: Vec<serde_json::Value> =
            serde_json::from_str(&stale_heavier_german(Some(10))).expect("rows");
        for row in &mut rows {
            row["expires_at_unix"] = serde_json::json!(now_unix() - 1);
        }
        let expired = serde_json::Value::Array(rows.clone()).to_string();
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &expired, &[]),
            r#"{"index":1}"#
        );
        assert!(exit_dialable_json(&expired, "bb"));

        for row in &mut rows {
            row["expires_at_unix"] = serde_json::json!(now_unix() + 3_600);
        }
        let valid = serde_json::Value::Array(rows).to_string();
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &valid, &[]),
            r#"{"index":0}"#
        );
    }

    /// `row` as a row of a list that names the exits of `evicted` as evicted.
    fn evicting(mut row: serde_json::Value, evicted: &[u8]) -> serde_json::Value {
        row["evicted"] = evicted.iter().map(|n| hex::encode([*n; 32])).collect();
        row
    }

    #[test]
    fn a_dial_never_goes_to_an_exit_the_signed_list_names_as_evicted() {
        // Past its expiry the list withdraws nothing it lists, except what it
        // names as evicted.
        let rows: Vec<serde_json::Value> = [
            keyed_row(1, true, 10, false, 10),
            keyed_row(2, true, 30, false, 10),
        ]
        .into_iter()
        .map(|mut row| {
            row["expires_at_unix"] = serde_json::json!(now_unix() - 1);
            evicting(row, &[2])
        })
        .collect();

        let picked = resolve_exit_pin_json(
            PIN_COUNTRY_DE,
            &serde_json::Value::Array(rows).to_string(),
            &[],
        );

        assert_eq!(picked, r#"{"index":0}"#);
    }

    #[test]
    fn a_directory_node_the_signed_list_names_as_evicted_is_withdrawn_in_the_stall_shape() {
        // One node of four listed: the stall shape, in which a node the list
        // does not carry is unknown, unless the list names it as evicted.
        let directory: Vec<[u8; 32]> = (1..=4).map(|n| [n; 32]).collect();
        let rows =
            serde_json::Value::Array(vec![evicting(keyed_row(1, true, 100, false, 10), &[2])])
                .to_string();

        let withdrawn = withdrawn_nodes(&directory, Some(&rows), now_unix());

        assert_eq!(withdrawn, vec![false, true, false, false]);
    }

    /// A fresh connect to a pinned country whose only exit the list drains:
    /// the pin answers nothing and the unpinned rule, which Kotlin runs next,
    /// names the exit elsewhere.
    #[test]
    fn a_pin_the_list_withdraws_answers_nothing_and_the_unpinned_rule_goes_elsewhere() {
        let rows = serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Berlin", "active": false, "weight": 100, "read_at_unix": now_unix()},
            {"exit_id": id(2), "exit_pubkey_hex": "bb", "endpoint": "10.0.0.2:443", "country": "FR",
             "city": "Paris", "active": true, "weight": 10, "read_at_unix": now_unix()},
        ])
        .to_string();

        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_automatic_exit_json("DE", &rows, &[]),
            r#"{"index":1}"#
        );
    }

    #[test]
    fn a_lone_parked_exit_is_never_dialled() {
        // Weight 0 in the signed list is the operator's withdrawal.
        let rows = serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Frankfurt", "active": true, "weight": 0},
        ])
        .to_string();
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_automatic_exit_json("", &rows, &[]),
            r#"{"index":null}"#
        );
        assert!(!exit_dialable_json(&rows, "aa"));
    }

    #[test]
    fn a_drained_exit_is_never_dialled_whatever_the_read_time() {
        let rows = serde_json::json!([
            {"exit_id": id(1), "exit_pubkey_hex": "aa", "endpoint": "10.0.0.1:443", "country": "DE",
             "city": "Frankfurt", "active": true, "weight": 10},
            {"exit_id": id(2), "exit_pubkey_hex": "bb", "endpoint": "10.0.0.2:443", "country": "DE",
             "city": "Berlin", "active": false, "weight": 30},
        ])
        .to_string();
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, &rows, &[]),
            r#"{"index":0}"#
        );
    }

    fn country(c: &str) -> ExitPinSpec {
        ExitPinSpec::Country {
            country: c.to_owned(),
        }
    }

    fn city(c: &str, city: &str) -> ExitPinSpec {
        ExitPinSpec::City {
            country: c.to_owned(),
            city: city.to_owned(),
        }
    }

    fn exit(n: u8) -> ExitPinSpec {
        ExitPinSpec::Exit { exit_id: id(n) }
    }

    // de1 = 1, de2 = 2, de3 = 3, fr1 = 4, fr2 = 5 (inactive), nl1 = 6.
    fn catalogue() -> Vec<RelayRow> {
        vec![
            relay(1, "DE", "Frankfurt", true, 10),
            relay(2, "DE", "Frankfurt", true, 30),
            relay(3, "DE", "Berlin", true, 50),
            relay(4, "FR", "Paris", true, 90),
            relay(5, "FR", "Paris", false, 99),
        ]
    }

    #[test]
    fn automatic_pins_nothing_so_the_caller_keeps_its_own_fallback() {
        assert_eq!(
            resolve_exit_pin(&ExitPinSpec::Automatic, &catalogue()),
            None
        );
    }

    #[test]
    fn an_automatic_dial_picks_the_heaviest_active_exit_not_the_first_row() {
        // The Kotlin chain this replaced took `relays.firstOrNull { active }`,
        // so an unpinned Android dial ignored the fleet's weights while the
        // daemon and iOS applied `pick_exit` to the same directory.
        assert_eq!(resolve_automatic_exit(None, &catalogue()), Some(3));
    }

    #[test]
    fn an_automatic_dial_stays_in_the_preferred_country_when_it_has_an_active_exit() {
        assert_eq!(resolve_automatic_exit(Some("DE"), &catalogue()), Some(2));
        assert_eq!(
            resolve_automatic_exit(Some("de"), &catalogue()),
            Some(2),
            "the preference matches the catalogue case-insensitively"
        );
    }

    #[test]
    fn an_automatic_dial_leaves_a_country_with_nothing_active_rather_than_refusing() {
        // Every French row is down: an unpinned dial is a preference, not a
        // pin, so it takes the heaviest exit anywhere instead of stranding
        // the user with no circuit at all.
        let france_down: Vec<RelayRow> = catalogue()
            .into_iter()
            .map(|r| {
                let down = r.country == "FR";
                RelayRow { active: !down, ..r }
            })
            .collect();
        assert_eq!(resolve_automatic_exit(Some("FR"), &france_down), Some(2));
    }

    #[test]
    fn an_automatic_dial_with_a_blank_preference_is_no_preference() {
        assert_eq!(resolve_automatic_exit(Some("  "), &catalogue()), Some(3));
    }

    #[test]
    fn an_automatic_dial_with_no_active_exit_at_all_resolves_to_nothing() {
        let down = vec![relay(7, "SE", "Stockholm", false, 1)];
        assert_eq!(resolve_automatic_exit(None, &down), None);
        assert_eq!(resolve_automatic_exit(Some("SE"), &down), None);
    }

    #[test]
    fn an_exit_pin_resolves_to_that_exit() {
        assert_eq!(resolve_exit_pin(&exit(1), &catalogue()), Some(0));
    }

    #[test]
    fn an_exit_pin_on_an_inactive_or_unknown_exit_resolves_to_nothing() {
        assert_eq!(resolve_exit_pin(&exit(5), &catalogue()), None);
        assert_eq!(resolve_exit_pin(&exit(99), &catalogue()), None);
    }

    #[test]
    fn a_country_pin_resolves_to_the_heaviest_active_exit_in_that_country() {
        assert_eq!(resolve_exit_pin(&country("DE"), &catalogue()), Some(2));
        // fr2 is heavier and inactive.
        assert_eq!(resolve_exit_pin(&country("FR"), &catalogue()), Some(3));
    }

    #[test]
    fn a_country_pin_matches_the_catalogue_case_insensitively() {
        assert_eq!(resolve_exit_pin(&country("de"), &catalogue()), Some(2));
    }

    #[test]
    fn a_country_pin_with_no_active_exit_resolves_to_nothing() {
        let down = vec![relay(7, "SE", "Stockholm", false, 1)];
        assert_eq!(resolve_exit_pin(&country("SE"), &down), None);
    }

    #[test]
    fn a_city_pin_resolves_inside_that_city_only() {
        assert_eq!(
            resolve_exit_pin(&city("DE", "Frankfurt"), &catalogue()),
            Some(1)
        );
        assert_eq!(
            resolve_exit_pin(&city("de", "frankfurt"), &catalogue()),
            Some(1),
            "city and country match case-insensitively"
        );
        assert_eq!(
            resolve_exit_pin(&city("FR", "Paris"), &catalogue()[4..]),
            None,
            "an inactive exit is not a candidate"
        );
    }

    #[test]
    fn equal_weights_resolve_to_the_smallest_exit_id_on_every_dial() {
        // The daemon's rule, promoted to warren-discovery-core: the Kotlin
        // copy this replaced landed on the LARGEST id, so two equal-weight
        // exits in one country dialed different nodes on desktop and Android.
        let tied = vec![
            relay(2, "NL", "Amsterdam", true, 7),
            relay(1, "NL", "Amsterdam", true, 7),
        ];
        assert_eq!(resolve_exit_pin(&country("NL"), &tied), Some(1));
        let reversed: Vec<RelayRow> = tied.iter().rev().cloned().collect();
        assert_eq!(resolve_exit_pin(&country("NL"), &reversed), Some(0));
    }

    #[test]
    fn a_row_whose_exit_id_is_not_sixteen_bytes_is_never_dialed() {
        let mut rows = catalogue();
        rows[2].exit_id = "not-hex".to_owned();
        assert_eq!(
            resolve_exit_pin(&country("DE"), &rows),
            Some(1),
            "the heaviest German row cannot be named in a setup frame"
        );
        assert_eq!(
            resolve_exit_pin(
                &ExitPinSpec::Exit {
                    exit_id: "not-hex".to_owned()
                },
                &rows
            ),
            None
        );
    }

    // Failover: the exit an automatic retry dials once the one it was on
    // dropped (same country first, then any country in scope, never the
    // failed exit itself, nothing outside the pin).

    fn keyed() -> Vec<RelayRow> {
        vec![
            relay(1, "DE", "Frankfurt", true, 10),
            relay(2, "DE", "Frankfurt", true, 30),
            relay(3, "DE", "Berlin", true, 50),
            relay(4, "FR", "Paris", true, 90),
            relay(6, "NL", "Amsterdam", true, 20),
        ]
    }

    fn failover(pin: &ExitPinSpec, failed: u8, rows: &[RelayRow]) -> Option<usize> {
        resolve_failover_exit(pin, None, rows, &format!("k-{failed}"))
    }

    #[test]
    fn a_failover_prefers_an_alternative_in_the_failed_exits_country() {
        // fr1 is heavier, but the failed exit was German and Germany has spares.
        assert_eq!(failover(&ExitPinSpec::Automatic, 3, &keyed()), Some(1));
    }

    #[test]
    fn a_failover_never_returns_the_exit_that_failed() {
        let only = vec![relay(4, "FR", "Paris", true, 90)];
        assert_eq!(failover(&ExitPinSpec::Automatic, 4, &only), None);
    }

    #[test]
    fn a_failover_falls_back_to_any_country_when_the_failed_country_has_no_spare() {
        assert_eq!(failover(&ExitPinSpec::Automatic, 4, &keyed()), Some(2));
    }

    #[test]
    fn a_failover_stays_inside_a_country_pin() {
        let germany_down: Vec<RelayRow> = keyed()
            .into_iter()
            .map(|r| {
                let down = r.country == "DE" && r.exit_id != id(1);
                RelayRow { active: !down, ..r }
            })
            .collect();
        assert_eq!(failover(&country("DE"), 3, &germany_down), Some(0));
        assert_eq!(failover(&country("DE"), 1, &germany_down), None);
        assert_eq!(
            failover(&country("FR"), 4, &keyed()),
            None,
            "the only French exit failed"
        );
    }

    #[test]
    fn a_failover_stays_inside_a_city_pin() {
        assert_eq!(failover(&city("DE", "Frankfurt"), 2, &keyed()), Some(0));
        assert_eq!(failover(&city("DE", "Berlin"), 3, &keyed()), None);
    }

    #[test]
    fn a_single_exit_pin_leaves_no_failover_alternative() {
        assert_eq!(failover(&exit(3), 3, &keyed()), None);
    }

    #[test]
    fn an_automatic_pin_with_a_preferred_country_fails_over_inside_that_country() {
        assert_eq!(
            resolve_failover_exit(&ExitPinSpec::Automatic, Some("DE"), &keyed(), "k-3"),
            Some(1)
        );
        assert_eq!(
            resolve_failover_exit(&ExitPinSpec::Automatic, Some("FR"), &keyed(), "k-4"),
            None
        );
        assert_eq!(
            resolve_failover_exit(&ExitPinSpec::Automatic, Some("  "), &keyed(), "k-4"),
            Some(2),
            "a blank preferred country is no preference"
        );
    }

    #[test]
    fn a_failover_from_an_exit_the_catalogue_no_longer_lists_still_picks_in_scope() {
        assert_eq!(failover(&ExitPinSpec::Automatic, 99, &keyed()), Some(3));
    }

    #[test]
    fn a_failover_skips_inactive_exits() {
        // fr2 is heavier than fr1 and inactive: France has no spare.
        assert_eq!(failover(&country("FR"), 4, &catalogue()), None);
    }

    // The JNI contract: the exact bytes Kotlin sends and reads. The Kotlin
    // twin (`JniExitPinResolverTest`) pins the same request and answer.

    const PIN_COUNTRY_DE: &str = r#"{"kind":"country","country":"DE"}"#;
    const TWO_GERMAN_ROWS: &str = concat!(
        r#"[{"exit_id":"00000000000000000000000000000001","exit_pubkey_hex":"aa","endpoint":"10.0.0.1:443","country":"DE","city":"Frankfurt","active":true,"weight":10},"#,
        r#"{"exit_id":"00000000000000000000000000000002","exit_pubkey_hex":"bb","endpoint":"10.0.0.2:443","country":"DE","city":"Berlin","active":true,"weight":30}]"#
    );

    #[test]
    fn the_json_contract_answers_the_index_of_the_chosen_row() {
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, TWO_GERMAN_ROWS, &[]),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_exit_pin_json(r#"{"kind":"automatic"}"#, TWO_GERMAN_ROWS, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_exit_pin_json(
                r#"{"kind":"city","country":"de","city":"frankfurt"}"#,
                TWO_GERMAN_ROWS,
                &[]
            ),
            r#"{"index":0}"#
        );
        assert_eq!(
            resolve_exit_pin_json(
                r#"{"kind":"exit","exit_id":"00000000000000000000000000000002"}"#,
                TWO_GERMAN_ROWS,
                &[]
            ),
            r#"{"index":1}"#
        );
    }

    #[test]
    fn the_failover_json_contract_answers_the_alternative() {
        assert_eq!(
            resolve_failover_exit_json(r#"{"kind":"automatic"}"#, "", TWO_GERMAN_ROWS, "bb", &[]),
            r#"{"index":0}"#
        );
        assert_eq!(
            resolve_failover_exit_json(PIN_COUNTRY_DE, "", TWO_GERMAN_ROWS, "aa", &[]),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_failover_exit_json(r#"{"kind":"automatic"}"#, "FR", TWO_GERMAN_ROWS, "aa", &[]),
            r#"{"index":null}"#,
            "a preferred exit country scopes an automatic pin"
        );
    }

    #[test]
    fn the_automatic_json_contract_answers_the_shared_pick() {
        assert_eq!(
            resolve_automatic_exit_json("", TWO_GERMAN_ROWS, &[]),
            r#"{"index":1}"#,
            "the heaviest row, not the first one"
        );
        assert_eq!(
            resolve_automatic_exit_json("DE", TWO_GERMAN_ROWS, &[]),
            r#"{"index":1}"#
        );
        assert_eq!(
            resolve_automatic_exit_json("FR", TWO_GERMAN_ROWS, &[]),
            r#"{"index":1}"#,
            "a preference no active row satisfies still dials the fleet's heaviest"
        );
        assert_eq!(
            resolve_automatic_exit_json("", "[]", &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_automatic_exit_json("", "{not json", &[]),
            r#"{"index":null}"#
        );
    }

    #[test]
    fn an_unreadable_input_answers_no_index() {
        assert_eq!(
            resolve_exit_pin_json("{not json", TWO_GERMAN_ROWS, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_exit_pin_json(r#"{"kind":"planet"}"#, TWO_GERMAN_ROWS, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_exit_pin_json(PIN_COUNTRY_DE, r#"[{"exit_id":1}]"#, &[]),
            r#"{"index":null}"#
        );
        assert_eq!(
            resolve_failover_exit_json("{", "", TWO_GERMAN_ROWS, "aa", &[]),
            r#"{"index":null}"#
        );
    }

    /// The shared crate's `exit_pick.json` vector, replayed through the JSON
    /// contract itself: each candidate becomes an active row of one country,
    /// the pin is that country, and the answer must name the vector's index.
    #[test]
    fn exit_vectors_replay_through_the_jni_contract() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../warren-contract/warren-discovery/tests/fixtures/exit_pick.json"
        ))
        .expect("exit_pick.json must parse");
        let cases = fixture["exit"].as_array().expect("exit section");
        assert!(cases.len() >= 8, "the exit section must keep its cases");
        for case in cases {
            let name = case["name"].as_str().expect("case name");
            // A weight of zero parks an exit: the dial withdraws it before the
            // pick runs (`a_lone_parked_exit_is_never_dialled`), so the cases
            // that hand the pick a parked candidate are the pick's own.
            if case["candidates"]
                .as_array()
                .expect("candidates")
                .iter()
                .any(|c| c["weight"] == 0)
            {
                continue;
            }
            let rows: Vec<serde_json::Value> = case["candidates"]
                .as_array()
                .expect("candidates")
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    serde_json::json!({
                        "exit_id": c["exit_id"],
                        "exit_pubkey_hex": format!("{i:064x}"),
                        "endpoint": "198.51.100.1:443",
                        "country": "XX",
                        "city": "City",
                        "active": true,
                        "weight": c["weight"],
                    })
                })
                .collect();
            let relays_json = serde_json::Value::Array(rows).to_string();
            assert_eq!(
                resolve_exit_pin_json(r#"{"kind":"country","country":"xx"}"#, &relays_json, &[]),
                serde_json::json!({ "index": case["expected"] }).to_string(),
                "exit vector `{name}` diverged through the JNI contract"
            );
            assert_eq!(
                resolve_automatic_exit_json("XX", &relays_json, &[]),
                serde_json::json!({ "index": case["expected"] }).to_string(),
                "exit vector `{name}` diverged through the automatic JNI contract"
            );
        }
    }
}

//! The Android entry choice against the live fleet, on whatever network the
//! test runs on (forum topic 210). Ignored by default: it needs the signed
//! directory of a live stack, a subscribed wallet and a network. It drives
//! the production selection (`circuit_retarget::select_dial_circuit`) and the
//! production refusal hook through the engine's real supervisor, so the only
//! thing it does not run of the Android path is the VpnService TUN.
//!
//! Run from an IPv6-only network namespace, with the directory fetched
//! beforehand from `GET /v2/multihop/directory`, the route the app reads
//! first (the frozen `/v1` route carries no IPv6 endpoint, so every entry
//! reads v4-only there):
//!
//! ```text
//! WARREN_DIRECTORY_FILE=directory.json WARREN_MNEMONIC=... \
//!   warren_jni-<hash> live_entry_choice --ignored --nocapture
//! ```
//!
//! Output names countries and address families only, never an address or a
//! key.

use std::sync::Arc;
use std::time::Duration;

use warren_app_routes::node_identity::{NodeIdentities, verify_directory_body};
use warren_discovery_core::VerifiedMultiHopDirectory;
use warrenguard_transport::IpAssignChannel;
use warrenguard_transport::supervisor::{MultiHopSupervisor, SupervisorConfig};

use crate::circuit_retarget::{EntryRetarget, refusal_hook, select_dial_circuit};
use crate::entry_families::families_of;

/// How long a session may take to come up through the live fleet.
const SESSION_UP: Duration = Duration::from_secs(30);

fn families(dir: &VerifiedMultiHopDirectory, i: usize) -> &'static str {
    let relay = &dir.nodes[i].relay;
    crate::dial_facts::families_word(families_of([(&relay.endpoint, relay.endpoint_v6.as_ref())]))
}

/// Dials `exit` through `entry` with the production refusal hook, and
/// returns the entry the session came up through, `None` when it did not
/// come up within [`SESSION_UP`].
async fn dial(
    dir: &Arc<VerifiedMultiHopDirectory>,
    identities: &NodeIdentities,
    signing: &ed25519_dalek::SigningKey,
    entry: usize,
    exit: usize,
) -> Option<usize> {
    let bind = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0));
    let retarget = Arc::new(parking_lot::Mutex::new(EntryRetarget::new(
        entry, exit, None,
    )));
    let migrate = Arc::new(std::sync::OnceLock::new());
    let assigns = IpAssignChannel::new();
    let exit_node = &dir.nodes[exit];
    // The Android session's seal: the signed key and the floor it dials under.
    let seal_key =
        warren_app_routes::signed_exit_seal_key(&dir.operational_pubkey, &exit_node.exit);
    let config = SupervisorConfig {
        relay: Arc::new(dir.nodes[entry].relay.clone()),
        exit_id: exit_node.exit.exit_id,
        exit_x25519_multihop_pubkey: exit_node.exit.exit_x25519_multihop_pubkey,
        exit_mlkem768_pubkey: seal_key.clone(),
        operational_pubkey: dir.operational_pubkey,
        client_signing: signing.clone(),
        bind_addr: bind,
        enable_gso: false,
        use_warren_obfuscation: true,
        socket_bypass: None,
        enable_daita: false,
        idle_cover: false,
        backoff: warrenguard_backoff::Backoff {
            base: Duration::from_millis(300),
            max: Duration::from_secs(2),
        },
        on_reconnect: None,
        ip_assign_channel: Some(assigns.clone()),
        wants_ipv6: false,
        n_connections: 1,
        pre_swap_check: None,
        on_overlap_swapped: None,
        on_dial_refused: Some(refusal_hook(
            Arc::clone(dir),
            Arc::new(Vec::new()),
            Arc::clone(&retarget),
            Arc::clone(&migrate),
            exit,
            seal_key,
            bind,
        )),
        on_path_rtt: None,
        session_token_provider: None,
        setup_clock: None,
        min_suite: warrenguard_transport::KemSuite::DEFAULT_FLOOR,
        min_tls_kx: warrenguard_transport::KxFloor::Classical,
        signed_floors: None,
    };
    let (supervisor, mut sessions) = MultiHopSupervisor::new(config);
    let supervisor = supervisor
        .with_session_admission(warrenguard_transport::supervisor::SessionAdmission::TokensOrWallet)
        .with_node_identities(identities.clone());
    let _ = migrate.set(supervisor.migrate_handle());
    let run = tokio::spawn(async move {
        if let Err(e) = supervisor.run().await {
            println!("    supervisor ended: {e}");
        }
    });
    let up = tokio::time::timeout(SESSION_UP, async {
        loop {
            if sessions.borrow_and_update().is_some() {
                return true;
            }
            if sessions.changed().await.is_err() {
                return false;
            }
        }
    })
    .await
    .unwrap_or(false);
    drop(sessions);
    run.abort();
    up.then(|| retarget.lock().entry())
}

/// The live directory named by `WARREN_DIRECTORY_FILE`, verified, with the
/// node identities it names.
fn live_directory() -> (Arc<VerifiedMultiHopDirectory>, NodeIdentities) {
    let raw = std::fs::read_to_string(
        std::env::var("WARREN_DIRECTORY_FILE").expect("WARREN_DIRECTORY_FILE"),
    )
    .expect("the directory file reads");
    // The live fleet is beta's, whatever environment this test binary is
    // compiled for.
    let beta = warren_product_env::ProductEnv::Beta;
    let (dir, identities) = verify_directory_body(
        &raw,
        beta.server_keys().expect("beta has a server key").keys(),
        beta.multihop_root_keys().expect("beta has a root").keys(),
        warren_discovery_core::DirectoryTrustV3::shipped(beta.contract_environment())
            .ok()
            .as_ref(),
    )
    .expect("the live directory verifies");
    (Arc::new(dir), identities)
}

/// The Android session refuses an exit without a signed post-quantum key
/// (`KemSuite::DEFAULT_FLOOR`), so every exit of the live directory must carry one
/// its operator signed.
#[test]
#[ignore = "needs a live directory (WARREN_DIRECTORY_FILE)"]
fn every_live_exit_publishes_a_signed_post_quantum_key() {
    let (dir, _) = live_directory();
    for node in &dir.nodes {
        let key = warren_app_routes::signed_exit_seal_key(&dir.operational_pubkey, &node.exit);
        println!(
            "exit {}: signed post-quantum key {}",
            node.country,
            if key.is_some() { "present" } else { "ABSENT" }
        );
        assert!(
            crate::seal::seals_post_quantum(key.as_deref()),
            "exit {} publishes no signed post-quantum key, so the Android session refuses it",
            node.country
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a live directory (WARREN_DIRECTORY_FILE), a subscribed wallet (WARREN_MNEMONIC) and a network"]
async fn every_exit_is_reached_through_an_entry_this_network_routes() {
    let (dir, identities) = live_directory();
    let signing = crate::wallet::signing_key_from_mnemonic(
        &std::env::var("WARREN_MNEMONIC").expect("WARREN_MNEMONIC"),
    )
    .expect("the mnemonic derives a key");
    let bind = std::net::SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0));
    println!(
        "network families: {}",
        crate::entry_families::measure_network_families()
            .map_or("unknown", crate::dial_facts::families_word)
    );
    println!(
        "directory order: {}",
        (0..dir.nodes.len())
            .map(|i| format!("{} ({})", dir.nodes[i].country, families(&dir, i)))
            .collect::<Vec<_>>()
            .join(", ")
    );

    let mut previously_unroutable = None;
    for exit in 0..dir.nodes.len() {
        let exit_relay = dir.nodes[exit].relay.relay_id;
        // What the selection did before this change: the first node that is
        // not the exit, whatever its families.
        let first_distinct = (0..dir.nodes.len())
            .find(|&i| dir.nodes[i].relay.relay_id != exit_relay)
            .expect("a distinct node");
        let want_exit = dir.nodes[exit].exit.exit_ed25519_pubkey;
        let chosen = select_dial_circuit(&dir, &[], &want_exit, true, None, None, bind)
            .expect("an entry this network routes");
        println!(
            "exit {}: first distinct entry {} ({}), chosen entry {} ({})",
            dir.nodes[exit].country,
            dir.nodes[first_distinct].country,
            families(&dir, first_distinct),
            dir.nodes[chosen.0].country,
            families(&dir, chosen.0),
        );
        let up = dial(&dir, &identities, &signing, chosen.0, exit).await;
        println!(
            "  session through the chosen entry: {}",
            up.map_or_else(
                || "DOWN".to_owned(),
                |e| format!("up via {}", dir.nodes[e].country)
            )
        );
        assert_eq!(up, Some(chosen.0), "the chosen entry carries a session");
        if first_distinct != chosen.0 {
            previously_unroutable = Some((first_distinct, exit));
        }
    }

    // The retarget path: a session started on the entry the old selection
    // took moves, through the production refusal hook, to one it routes.
    let (entry, exit) =
        previously_unroutable.expect("this network cannot route an entry the old selection took");
    let up = dial(&dir, &identities, &signing, entry, exit).await;
    println!(
        "retarget from {} ({}) to reach exit {}: {}",
        dir.nodes[entry].country,
        families(&dir, entry),
        dir.nodes[exit].country,
        up.map_or_else(
            || "DOWN".to_owned(),
            |e| format!("up via {} ({})", dir.nodes[e].country, families(&dir, e))
        )
    );
    let moved_to = up.expect("the session comes up through another entry");
    assert_ne!(moved_to, entry);
}

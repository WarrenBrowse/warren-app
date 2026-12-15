//! Which seal the session's dial uses, as the connect screen's
//! quantum-resistance chip shows it.
//!
//! Single-homed here so the rule is host-tested; the Android-only session code
//! in `tunnel.rs` publishes it once the exit's key has been negotiated.
//!
//! The session's dial applies the engine's default floor,
//! `KemSuite::DEFAULT_FLOOR`, the post-quantum hybrid. Every exit publishes an
//! ML-KEM key, so an exit without one is refused rather than sealed with
//! X25519 alone, which a recorded session would not survive.

/// Whether a dial handed this exit ML-KEM key seals with X-Wing. The engine
/// takes empty key material as absent and seals with X25519 alone, so an empty
/// key must not light the chip either.
#[must_use]
pub(crate) fn seals_post_quantum(exit_mlkem768_pubkey: Option<&[u8]>) -> bool {
    exit_mlkem768_pubkey.is_some_and(|key| !key.is_empty())
}

/// The keys the session dials the exit of `exit_node`, a node of `dir`, with:
/// those the relay list held certifies for it, else its descriptor's
/// (`warren_app_routes::seal_rotation`). A build without the post-quantum
/// seal dials the classical key alone.
#[must_use]
pub(crate) fn session_seal_keys(
    dir: &warren_discovery_core::VerifiedMultiHopDirectory,
    exit_node: &warren_discovery_core::NodeEntry,
) -> warren_app_routes::SealKeys {
    let seal = warren_app_routes::exit_seal_keys(&dir.operational_pubkey, &exit_node.exit);
    warren_app_routes::SealKeys {
        encapsulation_key: seal.encapsulation_key.filter(|_| cfg!(feature = "pq-hpke")),
        ..seal
    }
}

/// The seal key source of the session's supervisor: every dial of an exit
/// [`session_seal_keys`] sealed to reads the keys the relay list held at that
/// dial certifies (`warren_app_routes::SealRotations::source`), the
/// classical key alone in a build without the post-quantum seal.
#[cfg(feature = "tunnel")]
#[must_use]
pub(crate) fn session_seal_key_source() -> warrenguard_transport::supervisor::SealKeySource {
    let source = warren_app_routes::SealRotations::process().source();
    std::sync::Arc::new(move |target| {
        source(target).map(|keys| warrenguard_transport::supervisor::SealKeys {
            encapsulation_key: keys.encapsulation_key.filter(|_| cfg!(feature = "pq-hpke")),
            ..keys
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_seals_to_the_key_the_relay_list_held_certifies_for_its_exit() {
        use warren_app_routes::plan::fixture::{directory, test_node};
        use warren_app_routes::seal_rotation::fixture::{
            current_classical_statement, exit, node_key,
        };
        // The only test of this crate that writes the process holder: the exit
        // it certifies is named by no other directory here.
        let rotated = [0x7b; 32];
        warren_app_routes::SealRotations::process().adopt(&[current_classical_statement(
            &node_key(0x7a),
            0x7a,
            rotated,
        )]);
        let mut rotating = test_node(0x7a, "nl", "Amsterdam", 10);
        rotating.exit = exit(0x7a);
        let mut unnamed = test_node(0x7c, "de", "Berlin", 10);
        unnamed.exit = exit(0x7c);
        let dir = directory(vec![rotating, unnamed]);

        let sealed = session_seal_keys(&dir, &dir.nodes[0]);
        let directory_keys = session_seal_keys(&dir, &dir.nodes[1]);

        assert_eq!(sealed.classical, rotated);
        assert_eq!(directory_keys.classical, [0x7c; 32]);
    }

    #[test]
    fn the_session_source_hands_a_dial_the_keys_held_for_an_exit_the_session_sealed_to() {
        use warren_app_routes::plan::fixture::{directory, test_node};
        use warren_app_routes::seal_rotation::fixture::exit;
        use warrenguard_transport::supervisor::CircuitTarget;

        let mut node = test_node(0x7d, "fr", "Paris", 10);
        node.exit = exit(0x7d);
        let dir = directory(vec![node]);
        let target = CircuitTarget {
            relay: std::sync::Arc::new(dir.nodes[0].relay.clone()),
            exit_id: dir.nodes[0].exit.exit_id,
            exit_x25519_multihop_pubkey: [0x01; 32],
            exit_mlkem768_pubkey: None,
        };
        let source = session_seal_key_source();
        assert_eq!(
            source(&target),
            None,
            "an exit the session never sealed to keeps its target keys"
        );

        let _ = session_seal_keys(&dir, &dir.nodes[0]);

        assert_eq!(
            source(&target).map(|keys| keys.classical),
            Some([0x7d; 32]),
            "a redial seals to the keys the process holds for the exit at that dial"
        );
    }

    #[test]
    fn a_negotiated_ml_kem_key_is_the_post_quantum_seal() {
        assert!(seals_post_quantum(Some(&[7u8; 1184])));
    }

    #[test]
    fn an_exit_without_a_signed_ml_kem_key_is_sealed_classically() {
        assert!(!seals_post_quantum(None));
    }

    #[test]
    fn empty_key_material_is_the_classical_seal_as_the_engine_reads_it() {
        assert!(!seals_post_quantum(Some(&[])));
    }

    /// The loopback exit publishes no ML-KEM key: under the session's floor
    /// the supervisor never opens a connection to it and stops on the
    /// refusal, so nothing is sealed classically and no session reaches the
    /// tunnel.
    ///
    /// The supervisor admits by wallet or tokens here: under the engine's
    /// default tokens-only admission a session with no token stops before any
    /// dial on its own refusal, which would leave the seal floor untested.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_session_floor_never_dials_an_exit_without_a_post_quantum_key() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        use ed25519_dalek::SigningKey;
        use warrenguard_multihop::ExitId;
        use warrenguard_transport::IpAssignChannel;
        use warrenguard_transport::multihop::MultiHopError;
        use warrenguard_transport::supervisor::{MultiHopSupervisor, SessionAdmission};

        use crate::loopback_exit::{LoopbackExit, config_for};

        let operational = SigningKey::from_bytes(&[0x43; 32]);
        let exit = LoopbackExit::spawn(&operational, ExitId::from_bytes([0x52; 16]));
        let assigns = IpAssignChannel::new();
        let mut config = config_for(&exit, &operational, &assigns, None);
        config.min_suite = warrenguard_transport::KemSuite::DEFAULT_FLOOR;
        let (supervisor, mut sessions) = MultiHopSupervisor::new(config);
        let supervisor = supervisor.with_session_admission(SessionAdmission::TokensOrWallet);
        let task = tokio::spawn(supervisor.run());

        let published = tokio::time::timeout(Duration::from_millis(1500), sessions.changed()).await;
        let ended = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("the supervisor stops on the refusal")
            .expect("the supervisor task does not panic");

        assert!(
            !matches!(published, Ok(Ok(()))),
            "a session was published to an exit that offers no ML-KEM key"
        );
        assert!(
            matches!(ended, Err(MultiHopError::PostQuantumUnavailable)),
            "the refusal must name the missing post-quantum key, got {ended:?}"
        );
        assert_eq!(
            exit.accepted.load(Ordering::Relaxed),
            0,
            "the exit was dialled although it offers no ML-KEM key"
        );
    }

    /// The stop the floor refusal leaves reaches Kotlin as a status of its
    /// own: a plain teardown would send it through the drop policy, which
    /// redials the same exit and reports it down to the operator.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_android_bridge_reports_a_floor_refusal_with_a_reason_of_its_own() {
        use std::time::Duration;

        use ed25519_dalek::SigningKey;
        use warrenguard_multihop::ExitId;
        use warrenguard_transport::IpAssignChannel;
        use warrenguard_transport::supervisor::MultiHopSupervisor;

        use crate::loopback_exit::{LoopbackExit, config_for};
        use crate::redial::SessionStatus;
        use crate::supervised_session::supervisor_stop_status;

        let operational = SigningKey::from_bytes(&[0x44; 32]);
        let exit = LoopbackExit::spawn(&operational, ExitId::from_bytes([0x53; 16]));
        let assigns = IpAssignChannel::new();
        let mut config = config_for(&exit, &operational, &assigns, None);
        config.min_suite = warrenguard_transport::KemSuite::DEFAULT_FLOOR;
        let (supervisor, _sessions) = MultiHopSupervisor::new(config);
        // No token source behind the loopback exit: the wallet admission lets
        // the dial reach the floor, as in the test above.
        let supervisor = supervisor.with_session_admission(
            warrenguard_transport::supervisor::SessionAdmission::TokensOrWallet,
        );

        let ended = tokio::time::timeout(Duration::from_secs(5), supervisor.run())
            .await
            .expect("the supervisor stops on the refusal");
        let Err(stop) = ended else {
            panic!("the supervisor ended without the refusal");
        };

        assert_eq!(
            supervisor_stop_status(&stop),
            Some(SessionStatus::ExitBelowFloor),
            "the stop on {stop:?} names the exit below the floor"
        );
        assert_eq!(
            SessionStatus::ExitBelowFloor as i32,
            12,
            "WarrenQuinnAdapter.STATUS_EXIT_BELOW_FLOOR mirrors this code"
        );
    }
}

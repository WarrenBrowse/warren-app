//! The seal keys an exit draws at random and certifies with its node key
//! (warrenguard doc 92), held for every dial of this process.
//!
//! The signed `/v3` relay list carries the statements; the verified
//! multi-hop directory names the node key each one must verify against. The
//! desktop daemon, the Android engine and the iOS tunnel each verify the list
//! in one place and seal from many: the main session, a migration, a retarget,
//! every route session. They share one holder, [`SealRotations::process`]:
//! each verified list replaces the statements it holds
//! ([`SealRotations::adopt`]), and every dial takes its seal keys from
//! [`exit_seal_keys`], so a session started after a list landed seals to the
//! keys it certifies. An exit no valid statement names is sealed to with the
//! keys its directory descriptor carries, as before.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use ed25519_dalek::VerifyingKey;
use warren_discovery_core::{VerifiedExit, apply_seal_rotations};
use warrenguard_multihop::{ExitDescriptorSigned, KemSuite};

const CLASSICAL_KEY_LEN: usize = KemSuite::FROZEN_CLASSICAL.public_key_len();

/// The keys a session seals its setups to an exit with.
#[derive(Clone, PartialEq, Eq)]
pub struct SealKeys {
    /// The classical recipient key.
    pub classical: [u8; CLASSICAL_KEY_LEN],
    /// The post-quantum encapsulation key, or `None` for the classical seal.
    pub encapsulation_key: Option<Vec<u8>>,
}

impl std::fmt::Debug for SealKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealKeys")
            .field("classical", &"<redacted>")
            .field("post_quantum", &self.encapsulation_key.is_some())
            .finish()
    }
}

/// The seal rotation statements of the last verified relay list.
#[derive(Default)]
pub struct SealRotations {
    statements: RwLock<Arc<[Vec<u8>]>>,
}

impl SealRotations {
    /// The holder every dial of this process reads.
    pub fn process() -> &'static Self {
        static PROCESS: OnceLock<SealRotations> = OnceLock::new();
        PROCESS.get_or_init(Self::default)
    }

    /// Hold the statements a newly verified relay list carries
    /// (`VerifiedRelayList::seal_rotations`), in place of the previous
    /// list's: a list that drops an exit's statement returns it to its
    /// directory keys.
    pub fn adopt(&self, statements: &[Vec<u8>]) {
        *self
            .statements
            .write()
            .unwrap_or_else(PoisonError::into_inner) = statements.into();
    }

    /// The keys to seal to `exit`, a descriptor of the directory
    /// `operational_pubkey` vouches for, at `now_unix_secs`: those a held
    /// statement certifies for it under the node key the descriptor names,
    /// else the descriptor's own, its post-quantum key only under the
    /// operational signature ([`crate::signed_exit_seal_key`]).
    #[must_use]
    pub fn seal_keys(
        &self,
        operational_pubkey: &VerifyingKey,
        exit: &ExitDescriptorSigned,
        now_unix_secs: u64,
    ) -> SealKeys {
        let statements = Arc::clone(
            &self
                .statements
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut view = [seal_view(operational_pubkey, exit)];
        apply_seal_rotations(&mut view, &statements, now_unix_secs);
        let [sealed] = view;
        SealKeys {
            classical: sealed.exit_x25519_multihop_pubkey,
            encapsulation_key: sealed.exit_mlkem768_pubkey,
        }
    }
}

/// [`SealRotations::seal_keys`] of this process's holder, now.
#[must_use]
pub fn exit_seal_keys(operational_pubkey: &VerifyingKey, exit: &ExitDescriptorSigned) -> SealKeys {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    SealRotations::process().seal_keys(operational_pubkey, exit, now)
}

/// `exit` as the exit a verified directory projects
/// (`VerifiedMultiHopDirectory::exits`), for the shared rule. The rule reads
/// the id, the node key and the seal keys alone: the dial fields are left
/// empty.
fn seal_view(operational_pubkey: &VerifyingKey, exit: &ExitDescriptorSigned) -> VerifiedExit {
    VerifiedExit {
        exit_id: *exit.exit_id.as_bytes(),
        exit_ed25519_pubkey: exit.exit_ed25519_pubkey,
        exit_x25519_multihop_pubkey: exit.exit_x25519_multihop_pubkey,
        endpoint: SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        endpoint_v6: None,
        country: String::new(),
        asn: 0,
        city: String::new(),
        weight: 0,
        dns_disabled: exit.dns_disabled,
        cover_domain: None,
        tcp_fallback: false,
        edge_cert_sha256: None,
        exit_mlkem768_pubkey: crate::signed_exit_seal_key(operational_pubkey, exit),
    }
}

/// Exits whose node keys certify rotating seal keys, for the tests of every
/// client that seals with this crate.
#[cfg(any(test, feature = "test-helpers"))]
pub mod fixture {
    use ed25519_dalek::SigningKey;
    use warrenguard_multihop::directory_chain_v3::TypedKey;
    use warrenguard_multihop::seal_rotation::{SealRotationStatement, SignedSealRotation};
    use warrenguard_multihop::{ExitDescriptorSigned, ExitId, KemSuite};

    use super::CLASSICAL_KEY_LEN;

    /// The instant the fixture statements are valid at.
    pub const NOW: u64 = 1_800_000_000;

    /// The node key of exit `n`.
    #[must_use]
    pub fn node_key(n: u8) -> SigningKey {
        SigningKey::from_bytes(&[n; CLASSICAL_KEY_LEN])
    }

    /// The classically sealed descriptor of exit `n`, named by its node key,
    /// its directory seal key filled with `n`.
    #[must_use]
    pub fn exit(n: u8) -> ExitDescriptorSigned {
        ExitDescriptorSigned {
            exit_id: ExitId::from_bytes([n; 16]),
            exit_ed25519_pubkey: node_key(n).verifying_key().to_bytes(),
            exit_x25519_multihop_pubkey: [n; CLASSICAL_KEY_LEN],
            exit_mlkem768_pubkey: None,
            endpoint: None,
            signature: [0; ed25519_dalek::SIGNATURE_LENGTH],
            dns_disabled: false,
            cover_domain: None,
        }
    }

    /// The statement `signer` makes for exit `n`, certifying the classical
    /// key `rotated` around [`NOW`].
    #[must_use]
    pub fn classical_statement(
        signer: &SigningKey,
        n: u8,
        rotated: [u8; CLASSICAL_KEY_LEN],
    ) -> Vec<u8> {
        classical_statement_at(signer, n, rotated, NOW)
    }

    /// [`classical_statement`] around the present, for a dial that reads
    /// the clock.
    #[must_use]
    pub fn current_classical_statement(
        signer: &SigningKey,
        n: u8,
        rotated: [u8; CLASSICAL_KEY_LEN],
    ) -> Vec<u8> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        classical_statement_at(signer, n, rotated, now)
    }

    fn classical_statement_at(
        signer: &SigningKey,
        n: u8,
        rotated: [u8; CLASSICAL_KEY_LEN],
        at: u64,
    ) -> Vec<u8> {
        statement_at(
            signer,
            n,
            vec![TypedKey {
                id: KemSuite::FROZEN_CLASSICAL.id(),
                public_key: rotated.to_vec(),
            }],
            at,
        )
    }

    /// The statement `signer` makes for exit `n`, certifying `seal_keys`
    /// around [`NOW`].
    #[must_use]
    pub fn statement(signer: &SigningKey, n: u8, seal_keys: Vec<TypedKey>) -> Vec<u8> {
        statement_at(signer, n, seal_keys, NOW)
    }

    fn statement_at(signer: &SigningKey, n: u8, seal_keys: Vec<TypedKey>, at: u64) -> Vec<u8> {
        SignedSealRotation::sign(
            SealRotationStatement {
                node_id: [n; 16],
                seal_keys,
                not_before: at - 60,
                not_after: at + 3600,
            },
            signer,
        )
        .to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use warrenguard_multihop::directory_chain_v3::TypedKey;
    use warrenguard_multihop::{
        KemSuite, MLKEM768_ENCAPS_KEY_LEN, exit_descriptor_signing_payload_pq,
    };

    use super::fixture::{NOW, classical_statement, exit, node_key, statement};
    use super::*;

    const ROTATED: [u8; CLASSICAL_KEY_LEN] = [0x71; CLASSICAL_KEY_LEN];

    fn operational() -> SigningKey {
        SigningKey::from_bytes(&[0x42; 32])
    }

    #[test]
    fn an_exit_seals_to_the_key_a_held_statement_certifies_with_its_node_key() {
        let rotations = SealRotations::default();
        rotations.adopt(&[classical_statement(&node_key(3), 3, ROTATED)]);

        let keys = rotations.seal_keys(&operational().verifying_key(), &exit(3), NOW);

        assert_eq!(keys.classical, ROTATED);
        assert!(keys.encapsulation_key.is_none());
    }

    #[test]
    fn an_exit_no_held_statement_certifies_seals_to_its_directory_key() {
        let rotations = SealRotations::default();
        rotations.adopt(&[
            classical_statement(&node_key(4), 4, ROTATED),
            classical_statement(&node_key(9), 3, ROTATED),
        ]);

        let keys = rotations.seal_keys(&operational().verifying_key(), &exit(3), NOW);

        assert_eq!(
            keys.classical, [3; CLASSICAL_KEY_LEN],
            "another exit's statement, or one another key signed, moves nothing"
        );
    }

    #[test]
    fn a_newer_list_without_the_statement_returns_the_exit_to_its_directory_key() {
        let rotations = SealRotations::default();
        rotations.adopt(&[classical_statement(&node_key(3), 3, ROTATED)]);

        rotations.adopt(&[]);

        let keys = rotations.seal_keys(&operational().verifying_key(), &exit(3), NOW);
        assert_eq!(keys.classical, [3; CLASSICAL_KEY_LEN]);
    }

    #[test]
    fn a_post_quantum_exit_seals_to_the_certified_hybrid_key_and_keeps_it_without_one() {
        let operational = operational();
        let mut descriptor = exit(5);
        let signed_key = vec![0x0e; MLKEM768_ENCAPS_KEY_LEN];
        descriptor.signature = operational
            .sign(&exit_descriptor_signing_payload_pq(
                descriptor.exit_id,
                &descriptor.exit_x25519_multihop_pubkey,
                descriptor.dns_disabled,
                &signed_key,
            ))
            .to_bytes();
        descriptor.exit_mlkem768_pubkey = Some(signed_key.clone());
        let mut hybrid = vec![0x72; MLKEM768_ENCAPS_KEY_LEN];
        hybrid.extend_from_slice(&ROTATED);
        let rotations = SealRotations::default();

        let directory = rotations.seal_keys(&operational.verifying_key(), &descriptor, NOW);
        rotations.adopt(&[statement(
            &node_key(5),
            5,
            vec![
                TypedKey {
                    id: KemSuite::FROZEN_HYBRID.id(),
                    public_key: hybrid,
                },
                TypedKey {
                    id: KemSuite::FROZEN_CLASSICAL.id(),
                    public_key: ROTATED.to_vec(),
                },
            ],
        )]);
        let rotated = rotations.seal_keys(&operational.verifying_key(), &descriptor, NOW);

        assert_eq!(directory.encapsulation_key, Some(signed_key));
        assert_eq!(rotated.classical, ROTATED);
        assert_eq!(
            rotated.encapsulation_key,
            Some(vec![0x72; MLKEM768_ENCAPS_KEY_LEN])
        );
    }
}

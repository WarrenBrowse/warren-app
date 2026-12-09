//! The identity a verified `/v3` directory names for each node, which every
//! dial of a client then requires the node to prove in band, with the node
//! proof `/v2` (the engine's `node-proof` feature).
//!
//! A node the directory names with an identity key beyond the Ed25519 key its
//! TLS presents enters the book under the relay id of its descriptor, with the
//! policy row of a node login ([`KeyHolder::Node`]). The supervisor then asks
//! that node for its proof on the very connection it dialed, the main session,
//! a migration and every route session alike, and refuses it without one. A
//! node named by its TLS key alone, and every node of a directory read under
//! `/v1` or `/v2`, which name no other key, is dialed as before. The rule is
//! the SDK's (`warren-discovery`, `NodeIdentityKeys`), so every client holds
//! the same node to the same proof.

use warren_contract::account_keys::KeyHolder;
use warren_discovery_core::suite_types::{
    AnchorKey, KeyPurpose, NodeDescriptorV3, PublicKey, SigAlg,
};
use warren_discovery_core::{
    DirectoryBodyError, DirectoryTrustV3, VerifiedMultiHopDirectory, VerifiedMultiHopDirectoryV3,
    verify_multihop_directory_body, verify_multihop_directory_v3,
};
pub use warrenguard_transport::{NodeIdentities, NodeIdentity};

/// The book of every node `verified` names with a composite identity, by the
/// relay id of its descriptor. Each node of the directory is matched to its
/// `/v3` descriptor by the key its TLS presents.
#[must_use]
pub fn node_identities_of(verified: &VerifiedMultiHopDirectoryV3) -> NodeIdentities {
    let row = KeyHolder::Node.login_row();
    let mut book = NodeIdentities::new();
    for node in &verified.directory.nodes {
        let tls_key = node.relay.relay_ed25519_pubkey;
        let Some(descriptor) = verified
            .descriptors
            .iter()
            .find(|descriptor| descriptor.legacy_identity().is_ok_and(|key| key == tls_key))
        else {
            continue;
        };
        if is_composite(descriptor) {
            book.insert(
                node.relay.relay_id,
                NodeIdentity::new(identity_keys(descriptor), row.clone()),
            );
        }
    }
    book
}

/// Whether `descriptor` names a key beyond the one its TLS presents, known to
/// this build or not: a node whose composite key this build cannot read is
/// then refused rather than trusted on its TLS key alone.
fn is_composite(descriptor: &NodeDescriptorV3) -> bool {
    let tls_suite = SigAlg::FROZEN_FORMATS.id();
    descriptor
        .identity_keys
        .iter()
        .any(|key| key.id != tls_suite)
}

/// The identity keys of `descriptor` this build can read, each signing
/// objects. A key of a suite this build does not know could verify nothing.
fn identity_keys(descriptor: &NodeDescriptorV3) -> Vec<AnchorKey> {
    descriptor
        .identity_keys
        .iter()
        .filter_map(|typed| {
            let suite = SigAlg::try_from(typed.id).ok()?;
            let key = PublicKey::decode(suite, &typed.public_key).ok()?;
            Some(AnchorKey {
                key,
                purpose: KeyPurpose::Objects,
            })
        })
        .collect()
}

/// A directory body of either form, verified as
/// [`verify_multihop_directory_body`] verifies it, with the book of the node
/// identities a `/v3` copy names. A `/v1` or `/v2` copy names none, and gets
/// an empty book.
///
/// # Errors
///
/// [`DirectoryBodyError`], the verdict of [`verify_multihop_directory_body`].
pub fn verify_directory_body(
    raw: &str,
    expected_server_pubkeys: &[&str],
    expected_root_pubkeys: &[&str],
    trust_v3: Option<&DirectoryTrustV3>,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), DirectoryBodyError> {
    // A `/v3` envelope verifies here or nowhere: the body verifier below
    // holds it to the same anchors and gives the same verdict.
    if let Some(trust) = trust_v3
        && let Ok(verified) = verify_multihop_directory_v3(raw, trust)
    {
        let book = node_identities_of(&verified);
        return Ok((verified.directory, book));
    }
    let directory = verify_multihop_directory_body(
        raw,
        expected_server_pubkeys,
        expected_root_pubkeys,
        trust_v3,
    )?;
    Ok((directory, NodeIdentities::new()))
}

/// A `/v3` directory of two nodes that names a composite identity for one of
/// them, and the trust that verifies it, for the tests of every client that
/// dials through this book.
#[cfg(any(test, feature = "test-helpers"))]
pub mod fixture {
    use ed25519_dalek::{Signer, SigningKey as LegacyKey};
    use warren_discovery_core::suite_types::{
        AnchorKey, HolderSeed, KeyClass, KeyPurpose, PolicyRow, SigAlg, SigPolicy, SigningKey,
        TrustAnchor,
    };
    use warren_discovery_core::{
        DirectoryTrustV3, EnvelopeTrust, JsonTypedKey, MultiHopDirectoryDraft, NodeEntry,
        NodeExtrasV3, mint_chain_v3, sign_directory_v3, sign_multihop_directory,
    };
    use warrenguard_multihop::directory_chain_v3::typed_public_key;
    use warrenguard_multihop::{
        ExitDescriptorSigned, ExitId, RelayDescriptorSigned, exit_descriptor_signing_payload,
        relay_descriptor_signing_payload, sign_node_attestation, sign_operational_cert,
    };

    /// The tag of the node the `/v3` copy names a composite identity for: its
    /// relay id is sixteen bytes of it.
    pub const COMPOSITE_NODE: u8 = 10;
    /// The tag of the node the `/v3` copy names by its TLS key alone.
    pub const TLS_ONLY_NODE: u8 = 20;

    /// A composite key of `class`, derived from `seed`.
    #[must_use]
    pub fn composite(class: &'static str, seed: u8, suite: SigAlg) -> SigningKey {
        SigningKey::derive(
            &HolderSeed::from_bytes([seed; 32]),
            KeyClass::new(class).expect("a key class"),
            suite,
            KeyPurpose::Objects,
        )
        .expect("a composite key")
    }

    /// A node's login key, as `KeyHolder::Node` derives it: the wallet suite.
    #[must_use]
    pub fn node_key(seed: u8) -> SigningKey {
        composite("node", seed, SigAlg::WALLET)
    }

    /// The signers of the fixture fleet, legacy and composite.
    pub struct Fleet {
        root_legacy: LegacyKey,
        operational_legacy: LegacyKey,
        server_legacy: LegacyKey,
        root: SigningKey,
        operational: SigningKey,
        server: SigningKey,
    }

    impl Default for Fleet {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Fleet {
        #[must_use]
        pub fn new() -> Self {
            Self {
                root_legacy: LegacyKey::from_bytes(&[0x01; 32]),
                operational_legacy: LegacyKey::from_bytes(&[0x02; 32]),
                server_legacy: LegacyKey::from_bytes(&[0x03; 32]),
                root: composite("root", 4, SigAlg::ANCHOR),
                operational: composite("operational", 5, SigAlg::ANCHOR),
                server: composite("server", 6, SigAlg::ANCHOR),
            }
        }

        /// The composite anchors a build holds for this fleet.
        #[must_use]
        pub fn trust(&self) -> DirectoryTrustV3 {
            DirectoryTrustV3 {
                server: envelope_trust(&self.server),
                root: envelope_trust(&self.root),
            }
        }

        /// The Ed25519 server pin of this fleet's `/v2` copy, hex.
        #[must_use]
        pub fn server_pin(&self) -> String {
            hex::encode(self.server_legacy.verifying_key().as_bytes())
        }

        /// The Ed25519 root pin of this fleet's `/v2` copy, hex.
        #[must_use]
        pub fn root_pin(&self) -> String {
            hex::encode(self.root_legacy.verifying_key().as_bytes())
        }

        /// The fleet's two nodes, tagged [`COMPOSITE_NODE`] and
        /// [`TLS_ONLY_NODE`].
        #[must_use]
        pub fn nodes(&self) -> Vec<NodeEntry> {
            vec![
                self.node(COMPOSITE_NODE, "RO", 100),
                self.node(TLS_ONLY_NODE, "NL", 200),
            ]
        }

        fn node(&self, tag: u8, country: &str, asn: u32) -> NodeEntry {
            let op = &self.operational_legacy;
            let endpoint = std::net::SocketAddr::from(([198, 51, 100, tag], 443));
            let relay_id = [tag; 16];
            let tls_key = [tag.wrapping_add(1); 32];
            let exit_id = ExitId::from_bytes(relay_id);
            let exit_x = [tag.wrapping_add(2); 32];
            NodeEntry {
                relay: RelayDescriptorSigned {
                    relay_id,
                    relay_ed25519_pubkey: tls_key,
                    endpoint,
                    endpoint_v6: None,
                    cover_domain: None,
                    tcp_fallback: false,
                    signature: op
                        .sign(&relay_descriptor_signing_payload(&relay_id, &tls_key))
                        .to_bytes(),
                },
                exit: ExitDescriptorSigned {
                    exit_id,
                    exit_ed25519_pubkey: tls_key,
                    exit_x25519_multihop_pubkey: exit_x,
                    endpoint: Some(endpoint),
                    cover_domain: None,
                    signature: op
                        .sign(&exit_descriptor_signing_payload(exit_id, &exit_x))
                        .to_bytes(),
                    dns_disabled: false,
                    exit_mlkem768_pubkey: None,
                },
                country: country.to_owned(),
                city: "City".to_owned(),
                asn,
                weight: 100,
                attestation_hex: hex::encode(sign_node_attestation(
                    op, &relay_id, &tls_key, asn, country,
                )),
                edge_cert_sha256: None,
            }
        }

        /// The `/v3` copy of the fleet, naming `identity` as the identity key
        /// of [`COMPOSITE_NODE`] beyond its TLS key, or no such key.
        #[must_use]
        pub fn v3(&self, identity: Option<&SigningKey>, signed_at: u64, expires_at: u64) -> String {
            let nodes = self.nodes();
            let extras = identity
                .map(|key| NodeExtrasV3 {
                    node_id_hex: hex::encode([COMPOSITE_NODE; 16]),
                    identity_keys: vec![JsonTypedKey::from(&typed_public_key(key))],
                    seal_keys: Vec::new(),
                })
                .into_iter()
                .collect();
            let chain = mint_chain_v3(
                &nodes,
                extras,
                &self.operational_legacy.verifying_key(),
                &[(&self.root, [0x01; 32])],
                &[(&self.operational, [0x02; 32])],
            )
            .expect("the chain mints");
            let draft = MultiHopDirectoryDraft {
                nodes: nodes.clone(),
                operational_pubkey_hex: hex::encode(
                    self.operational_legacy.verifying_key().as_bytes(),
                ),
                operational_cert_hex: String::new(),
                generation: 9,
                chain_v3: Some(chain),
            };
            let signed = sign_directory_v3(&draft, nodes, &[&self.server], signed_at, expires_at)
                .expect("the directory signs");
            serde_json::to_string(&signed).expect("the directory serializes")
        }

        /// The `/v2` copy of the fleet, which names no identity key.
        #[must_use]
        pub fn v2(&self, signed_at: u64, expires_at: u64) -> String {
            let cert =
                sign_operational_cert(&self.root_legacy, &self.operational_legacy.verifying_key());
            let signed = sign_multihop_directory(
                self.nodes(),
                &self.server_legacy,
                &self.operational_legacy.verifying_key(),
                &cert,
                7,
                signed_at,
                expires_at,
            )
            .expect("the directory signs");
            serde_json::to_string(&signed).expect("the directory serializes")
        }
    }

    fn envelope_trust(key: &SigningKey) -> EnvelopeTrust {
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
}

#[cfg(test)]
mod tests {
    use super::fixture::{COMPOSITE_NODE, Fleet, TLS_ONLY_NODE, node_key};
    use super::*;

    fn read(fleet: &Fleet, body: &str) -> (VerifiedMultiHopDirectory, NodeIdentities) {
        let server = fleet.server_pin();
        let root = fleet.root_pin();
        verify_directory_body(body, &[&server], &[&root], Some(&fleet.trust()))
            .expect("the directory verifies")
    }

    #[test]
    fn a_v3_directory_naming_a_composite_identity_books_that_node_by_its_relay_id() {
        let fleet = Fleet::new();
        let (dir, book) = read(&fleet, &fleet.v3(Some(&node_key(0x31)), 1_000, u64::MAX));

        assert_eq!(dir.generation, 9);
        assert!(
            book.get(&[COMPOSITE_NODE; 16]).is_some(),
            "the dial to that node must ask it for the node proof /v2"
        );
        assert!(
            book.get(&[TLS_ONLY_NODE; 16]).is_none(),
            "a node named by its TLS key alone is dialed as before"
        );
    }

    #[test]
    fn a_v3_directory_naming_no_composite_identity_books_nothing() {
        let fleet = Fleet::new();
        let (_, book) = read(&fleet, &fleet.v3(None, 1_000, u64::MAX));

        assert!(book.is_empty());
    }

    #[test]
    fn a_directory_read_under_v2_books_nothing() {
        let fleet = Fleet::new();
        let (dir, book) = read(&fleet, &fleet.v2(1_000, u64::MAX));

        assert_eq!(dir.generation, 7);
        assert!(book.is_empty(), "a /v2 directory names no identity");
    }

    #[test]
    fn a_v3_directory_outside_the_anchors_is_refused_as_before() {
        let fleet = Fleet::new();
        let body = fleet.v3(Some(&node_key(0x31)), 1_000, u64::MAX);
        let server = fleet.server_pin();
        let root = fleet.root_pin();

        assert!(verify_directory_body(&body, &[&server], &[&root], None).is_err());
    }
}

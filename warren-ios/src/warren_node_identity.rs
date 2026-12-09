//! The identity a verified `/v3` multi-hop directory names for each node,
//! which the tunnel's supervisor then requires the node to prove in band on
//! every dial (the node proof `/v2`, `warren_multihop_directory`).
//!
//! A node the directory names with an identity key beyond the Ed25519 key its
//! TLS presents is required to prove it, under the policy row of a node login
//! ([`KeyHolder::Node`]). A node named by its TLS key alone, and every node of
//! a directory read under `/v1` or `/v2`, which name no other key, is dialed
//! as before. The rule of the desktop and Android tunnels
//! (`warren_app_routes::node_identity`) and of the SDK, which this crate does
//! not build on. Kept apart from the tunnel feature so it is tested on the
//! host.

use warren_contract::account_keys::KeyHolder;
use warren_discovery_core::VerifiedMultiHopDirectory;
use warren_discovery_core::suite_types::{
    AnchorKey, KeyPurpose, NodeDescriptorV3, PolicyRow, PublicKey, SigAlg,
};

/// One node the directory names with a composite identity.
pub(crate) struct NamedNode {
    /// The relay id of the node's descriptor, which the dial is keyed by.
    pub relay_id: [u8; 16],
    /// The identity keys this build can read, each signing objects. Empty
    /// when it reads none of them: the node is then refused rather than
    /// trusted on its TLS key alone.
    pub keys: Vec<AnchorKey>,
}

/// Each node of `dir` its `/v3` `descriptors` name with a composite identity,
/// matched to its descriptor by the key its TLS presents.
pub(crate) fn named_nodes(
    dir: &VerifiedMultiHopDirectory,
    descriptors: &[NodeDescriptorV3],
) -> Vec<NamedNode> {
    let tls_suite = SigAlg::FROZEN_FORMATS.id();
    dir.nodes
        .iter()
        .filter_map(|node| {
            let tls_key = node.relay.relay_ed25519_pubkey;
            let descriptor = descriptors
                .iter()
                .find(|descriptor| descriptor.legacy_identity().is_ok_and(|key| key == tls_key))?;
            descriptor
                .identity_keys
                .iter()
                .any(|key| key.id != tls_suite)
                .then(|| NamedNode {
                    relay_id: node.relay.relay_id,
                    keys: identity_keys(descriptor),
                })
        })
        .collect()
}

/// The policy row a node's proof must cover: a node login's.
#[cfg_attr(
    not(feature = "tunnel"),
    expect(dead_code, reason = "the tunnel's dial is its one reader")
)]
pub(crate) fn node_row() -> PolicyRow {
    KeyHolder::Node.login_row()
}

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

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use ed25519_dalek::{Signer, SigningKey};
    use warren_discovery_core::NodeEntry;
    use warren_discovery_core::suite_types::{HolderSeed, KeyClass, SigningKey as NodeKey};
    use warrenguard_multihop::directory_chain_v3::typed_public_key;
    use warrenguard_multihop::{
        ExitDescriptorSigned, ExitId, RelayDescriptorSigned, exit_descriptor_signing_payload,
        relay_descriptor_signing_payload,
    };

    use super::*;

    fn op_key() -> SigningKey {
        SigningKey::from_bytes(&[0x42; 32])
    }

    fn node(tag: u8, country: &str) -> NodeEntry {
        let op = op_key();
        let endpoint = SocketAddr::from(([198, 51, 100, tag], 443));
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
                signature: op
                    .sign(&relay_descriptor_signing_payload(&relay_id, &tls_key))
                    .to_bytes(),
                cover_domain: None,
                tcp_fallback: false,
            },
            exit: ExitDescriptorSigned {
                exit_id,
                exit_ed25519_pubkey: tls_key,
                exit_x25519_multihop_pubkey: exit_x,
                exit_mlkem768_pubkey: None,
                endpoint: Some(endpoint),
                signature: op
                    .sign(&exit_descriptor_signing_payload(exit_id, &exit_x))
                    .to_bytes(),
                dns_disabled: false,
                cover_domain: None,
            },
            country: country.to_owned(),
            city: "City".to_owned(),
            asn: u32::from(tag),
            weight: 100,
            attestation_hex: String::new(),
            edge_cert_sha256: None,
        }
    }

    fn descriptor(node: &NodeEntry) -> NodeDescriptorV3 {
        NodeDescriptorV3::from_v2(&node.relay, &node.exit, node.asn, &node.country)
            .expect("a consistent node")
    }

    /// A node the `/v3` directory names with an identity key beyond its TLS
    /// one is asked for its proof on every dial of the tunnel; a node named by
    /// its TLS key alone, and every node of a `/v2` directory, are not.
    #[test]
    fn a_v3_directory_naming_a_composite_identity_names_that_node_for_the_dial() {
        let composite = node(10, "RO");
        let tls_only = node(20, "NL");
        let node_key = NodeKey::derive(
            &HolderSeed::from_bytes([0x31; 32]),
            KeyClass::new("node").expect("a key class"),
            SigAlg::WALLET,
            KeyPurpose::Objects,
        )
        .expect("a node key");
        let mut named = descriptor(&composite);
        named.identity_keys.push(typed_public_key(&node_key));
        let dir = VerifiedMultiHopDirectory {
            operational_pubkey: op_key().verifying_key(),
            nodes: vec![composite.clone(), tls_only],
            generation: 1,
            signed_at: 0,
            expires_at: u64::MAX,
            dropped: 0,
            client_floor: None,
        };
        let tls_only_descriptor = descriptor(&dir.nodes[1]);

        let nodes = named_nodes(&dir, &[named, tls_only_descriptor]);

        assert_eq!(
            nodes.iter().map(|node| node.relay_id).collect::<Vec<_>>(),
            vec![composite.relay.relay_id],
            "the dial to that node, and to no other, must ask for the node proof /v2"
        );
        assert_eq!(
            nodes[0].keys.len(),
            2,
            "the TLS key and the identity key the directory names, both readable"
        );
        assert!(
            named_nodes(&dir, &[]).is_empty(),
            "a directory read under /v2 names no identity"
        );
    }
}

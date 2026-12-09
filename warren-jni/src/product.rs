//! Warren product/deployment constants for the Android client.
//!
//! Host-compiled (unlike `android_jni`) so the drift gate below runs in the
//! routine `cargo test` scope. The Android build has no runtime API
//! switching, so the compiled product environment is the mechanism that
//! points a beta APK at the beta backend: the Gradle `beta` flavor exports
//! `WARREN_PRODUCT_ENV=beta` to the cargo build.

use warren_app_routes::node_identity::{NodeIdentities, verify_directory_body};
use warren_discovery_core::{
    DirectoryBodyError, DirectoryTrustV3, SignedError, VerifiedMultiHopDirectory, VerifiedRelayList,
};
use warren_product_env::{PinnedKeys, ProductEnv, UnprovisionedAnchor};

/// warren-api base URL of the compiled product environment
/// (`WARREN_PRODUCT_ENV`: prod | staging | beta, prod when unset).
pub const PRODUCT_API_URL: &str = warren_product_env::API_URL;

/// The server signing keys of the compiled environment (64 lowercase hex
/// each): every signed artifact the API serves (exit list, multi-hop
/// directory envelope, notices, announcements, forum digest, route KEM key)
/// must carry one of them. Each environment is its own stack with its own
/// key, read from the contract's table; a rotation is a set of two.
///
/// # Errors
///
/// [`UnprovisionedAnchor`] when the compiled environment has no server key
/// (prod, until its key is provisioned): the caller refuses what it fetched.
/// Never replace it with an empty set, which every contract verifier reads as
/// trust-on-first-use.
pub fn server_pins() -> Result<&'static [&'static str], UnprovisionedAnchor> {
    warren_product_env::CURRENT
        .server_keys()
        .map(PinnedKeys::keys)
}

/// Why a signed artifact was refused by the pinned verifiers below.
#[derive(Debug, thiserror::Error)]
pub enum PinnedVerifyError {
    /// The compiled environment pins no key for this anchor.
    #[error(transparent)]
    Unprovisioned(#[from] UnprovisionedAnchor),
    /// The multi-hop directory did not verify against the pins, or a `/v3`
    /// copy against the composite anchors.
    #[error(transparent)]
    Directory(#[from] DirectoryBodyError),
    /// The exit list did not verify against the pins.
    #[error(transparent)]
    RelayList(#[from] SignedError),
}

impl PinnedVerifyError {
    /// A stable, secret-free category for logs, greppable across releases.
    #[must_use]
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::Unprovisioned(_) => "unprovisioned-anchor",
            Self::Directory(_) => "directory",
            Self::RelayList(e) => e.reason_code(),
        }
    }
}

/// Verifies a multi-hop directory against the compiled environment's server
/// keys and roots.
///
/// # Errors
///
/// [`PinnedVerifyError::Unprovisioned`] when the environment has no server
/// key or no root, [`PinnedVerifyError::Directory`] when it does not verify.
pub fn verify_multihop_directory(
    raw: &str,
) -> Result<VerifiedMultiHopDirectory, PinnedVerifyError> {
    verify_multihop_directory_naming_nodes(raw).map(|(directory, _)| directory)
}

/// [`verify_multihop_directory`], with the node identities a `/v3` copy
/// names: every dial through the directory asks a node they name for its
/// proof (`warren_app_routes::node_identity`).
///
/// # Errors
///
/// As [`verify_multihop_directory`].
pub fn verify_multihop_directory_naming_nodes(
    raw: &str,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), PinnedVerifyError> {
    verify_multihop_directory_for(
        raw,
        warren_product_env::CURRENT,
        warren_product_env::followed::directory_trust(),
    )
}

/// `trust_v3` stands in for the environment's composite anchors, for a test
/// of a fleet signed under its own.
fn verify_multihop_directory_for(
    raw: &str,
    env: ProductEnv,
    trust_v3: Option<DirectoryTrustV3>,
) -> Result<(VerifiedMultiHopDirectory, NodeIdentities), PinnedVerifyError> {
    let servers = env.server_keys()?;
    let roots = env.multihop_root_keys()?;
    // A `/v3` body is held to the composite anchors of the same environment.
    let trust_v3 = trust_v3.or_else(|| directory_trust_v3_for(env));
    Ok(verify_directory_body(
        raw,
        servers.keys(),
        roots.keys(),
        trust_v3.as_ref(),
    )?)
}

/// The followers of the server and multi-hop root anchors the `/v3`
/// directory is read under, `None` while the compiled environment's table
/// holds no composite key for either.
#[must_use]
pub fn directory_followers() -> Option<(
    &'static warren_product_env::followed::AnchorFollower,
    &'static warren_product_env::followed::AnchorFollower,
)> {
    Some((
        warren_product_env::followed::follower(warren_product_env::Anchor::ServerKey)?,
        warren_product_env::followed::follower(warren_product_env::Anchor::MultihopRoot)?,
    ))
}

fn directory_trust_v3_for(env: ProductEnv) -> Option<DirectoryTrustV3> {
    DirectoryTrustV3::shipped(env.contract_environment()).ok()
}

/// Verifies a signed exit list against the compiled environment's server
/// keys.
///
/// # Errors
///
/// [`PinnedVerifyError::Unprovisioned`] when the environment has no server
/// key, [`PinnedVerifyError::RelayList`] when it does not verify.
pub fn verify_relay_list(raw: &str) -> Result<VerifiedRelayList, PinnedVerifyError> {
    verify_relay_list_for(raw, warren_product_env::CURRENT)
}

fn verify_relay_list_for(
    raw: &str,
    env: ProductEnv,
) -> Result<VerifiedRelayList, PinnedVerifyError> {
    let servers = env.server_keys()?;
    Ok(warren_discovery_core::verify_signed_relay_list_any(
        raw,
        servers.keys(),
    )?)
}

/// The compiled environment's anchor table as the JSON `productAnchorsJson`
/// hands Kotlin: one object whose keys are the columns of
/// `fixtures/client-rules/product_env.json`. The Gradle flavor spells the
/// scheme and the application id again because the manifest needs them
/// before any native code runs; Kotlin holds those copies to this table.
#[must_use]
pub fn product_anchors_json() -> String {
    warren_product_env::CURRENT.anchors_json()
}

#[cfg(test)]
mod product_env_drift_gate {
    use warren_product_env::ProductEnv;

    #[test]
    fn api_url_matches_the_compiled_environment() {
        assert_eq!(super::PRODUCT_API_URL, warren_product_env::API_URL);
        if warren_product_env::CURRENT == ProductEnv::Prod {
            assert_eq!(
                super::PRODUCT_API_URL,
                warren_contract::product::API_URL,
                "a prod build's API URL drifted from the canonical contract anchor"
            );
        }
    }

    /// The table Kotlin decodes is the compiled environment's row, so a
    /// `.so` built for one environment inside an APK flavored for another is
    /// caught by the on-device comparison against `BuildConfig`.
    #[test]
    fn product_anchors_json_is_the_compiled_environments_row() {
        let table: serde_json::Value =
            serde_json::from_str(&super::product_anchors_json()).expect("the table is JSON");
        assert_eq!(table["name"], warren_product_env::ENV_NAME);
        assert_eq!(table["api_url"], super::PRODUCT_API_URL);
        assert_eq!(
            table["deep_link_scheme"],
            warren_product_env::DEEP_LINK_SCHEME
        );
        assert_eq!(table["connect_host"], warren_forum::connect_host());
    }

    #[test]
    fn the_server_pins_are_the_compiled_environments_row() {
        assert_eq!(
            super::server_pins().map_err(|_| ()),
            warren_product_env::CURRENT
                .contract_environment()
                .server_pubkeys_hex()
                .map_err(|_| ()),
        );
    }
}

#[cfg(test)]
mod pinned_verify {
    use ed25519_dalek::SigningKey;
    use warren_product_env::ProductEnv;

    use super::{PinnedVerifyError, verify_multihop_directory_for, verify_relay_list_for};

    /// A directory whose envelope, operational certificate and root are all
    /// fixture keys: with empty pin sets it would verify on first use.
    fn self_consistent_directory() -> String {
        warren_discovery_core::test_helpers::mint_directory_json(
            &SigningKey::from_bytes(&[0x01; 32]),
            &SigningKey::from_bytes(&[0x02; 32]),
            &SigningKey::from_bytes(&[0x03; 32]),
            7,
            1_000,
            4_000_000_000,
        )
    }

    #[test]
    fn a_prod_build_refuses_a_self_consistent_directory() {
        let verified =
            verify_multihop_directory_for(&self_consistent_directory(), ProductEnv::Prod, None);

        assert!(
            matches!(verified, Err(PinnedVerifyError::Unprovisioned(_))),
            "got {verified:?}"
        );
    }

    #[test]
    fn a_beta_build_refuses_a_directory_signed_by_a_stranger() {
        let verified =
            verify_multihop_directory_for(&self_consistent_directory(), ProductEnv::Beta, None);

        assert!(
            matches!(verified, Err(PinnedVerifyError::Directory(_))),
            "got {verified:?}"
        );
    }

    #[test]
    fn a_beta_build_refuses_a_v3_directory_signed_outside_its_composite_anchors() {
        use warren_discovery_core::suite_types::{HolderSeed, KeyClass, KeyPurpose, SigAlg};
        let composite = |class, seed| {
            warren_discovery_core::suite_types::SigningKey::derive(
                &HolderSeed::from_bytes([seed; 32]),
                KeyClass::new(class).unwrap(),
                SigAlg::ANCHOR,
                KeyPurpose::Objects,
            )
            .unwrap()
        };
        let (root, operational, server) = (
            composite("root", 4),
            composite("operational", 5),
            composite("server", 6),
        );
        let v3 = warren_discovery_core::test_helpers::mint_directory_v3_json(
            &warren_discovery_core::test_helpers::DirectoryV3Signers {
                root: &root,
                operational: &operational,
                operational_legacy: &SigningKey::from_bytes(&[0x02; 32]),
                server: &server,
            },
            7,
            1_000,
            4_000_000_000,
        );

        let verified = verify_multihop_directory_for(&v3, ProductEnv::Beta, None);

        assert!(
            matches!(
                verified,
                Err(PinnedVerifyError::Directory(
                    warren_discovery_core::DirectoryBodyError::V3(_)
                ))
            ),
            "an envelope is held to the composite anchors, got {verified:?}"
        );
        assert!(super::directory_trust_v3_for(ProductEnv::Beta).is_some());
        assert!(super::directory_trust_v3_for(ProductEnv::Prod).is_none());
    }

    #[test]
    fn a_v3_directory_naming_a_composite_identity_hands_it_to_the_tunnel_dial() {
        use warren_app_routes::node_identity::fixture::{
            COMPOSITE_NODE, Fleet, TLS_ONLY_NODE, node_key,
        };
        let fleet = Fleet::new();
        let v3 = fleet.v3(Some(&node_key(0x31)), 1_000, 4_000_000_000);

        let (_, identities) =
            verify_multihop_directory_for(&v3, ProductEnv::Beta, Some(fleet.trust()))
                .expect("the /v3 copy verifies under its anchors");

        assert!(
            identities.get(&[COMPOSITE_NODE; 16]).is_some(),
            "the dial to that node must ask it for the node proof /v2"
        );
        assert!(identities.get(&[TLS_ONLY_NODE; 16]).is_none());
    }

    #[test]
    fn a_prod_build_refuses_a_self_signed_exit_list() {
        let signed = warren_discovery_core::sign_relay_list(
            Vec::new(),
            &SigningKey::from_bytes(&[0x11; 32]),
            1,
            1_700_000_000,
            4_000_000_000,
        );
        let raw = serde_json::to_string(&signed).expect("serialize");

        let verified = verify_relay_list_for(&raw, ProductEnv::Prod);

        assert!(
            matches!(verified, Err(PinnedVerifyError::Unprovisioned(_))),
            "got {verified:?}"
        );
    }
}

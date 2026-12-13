//! The keys a build trusts, per environment, read from the contract's table.
//!
//! Each environment is its own stack with its own server signing key, so a
//! build pins the set of ITS environment and never another one's. An
//! environment whose anchor is not provisioned resolves to
//! [`UnprovisionedAnchor`], and the caller refuses every signed
//! artifact it would have verified. The contract's verifiers read an empty
//! pin set as trust-on-first-use, which is why [`PinnedKeys`] can never be
//! empty: a missing anchor is an error to handle, never an empty list to
//! pass on.

pub use warren_contract::product::{Anchor, Environment, UnprovisionedAnchor};

use crate::ProductEnv;

/// A non-empty set of Ed25519 public keys (64-char lowercase hex), any of
/// which a build accepts for one anchor. A key rotation is a set of two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedKeys(&'static [&'static str]);

impl PinnedKeys {
    fn of(
        table_entry: Result<&'static [&'static str], UnprovisionedAnchor>,
        environment: Environment,
        anchor: Anchor,
    ) -> Result<Self, UnprovisionedAnchor> {
        match table_entry? {
            [] => Err(UnprovisionedAnchor {
                environment,
                anchor,
            }),
            keys => Ok(Self(keys)),
        }
    }

    /// The keys, never empty.
    #[must_use]
    pub const fn keys(self) -> &'static [&'static str] {
        self.0
    }

    /// The keys as owned strings, for the pin lists the verifiers take.
    #[must_use]
    pub fn to_vec(self) -> Vec<String> {
        self.0.iter().map(|key| (*key).to_owned()).collect()
    }
}

impl ProductEnv {
    /// The contract's row for this environment.
    #[must_use]
    pub const fn contract_environment(self) -> Environment {
        match self {
            ProductEnv::Prod => Environment::Prod,
            ProductEnv::Staging => Environment::Staging,
            ProductEnv::Beta => Environment::Beta,
        }
    }

    /// The server signing keys a build for this environment accepts on the
    /// exit list, the multi-hop directory envelope, the notices, the
    /// announcements, the forum digest and the route KEM key.
    ///
    /// # Errors
    ///
    /// [`UnprovisionedAnchor`] when the environment has no server key: the
    /// build trusts no signed artifact at all.
    pub fn server_keys(self) -> Result<PinnedKeys, UnprovisionedAnchor> {
        let environment = self.contract_environment();
        PinnedKeys::of(
            environment.server_pubkeys_hex(),
            environment,
            Anchor::ServerKey,
        )
    }

    /// The multi-hop directory root keys a build for this environment
    /// accepts.
    ///
    /// # Errors
    ///
    /// [`UnprovisionedAnchor`] when the environment has no root: the build
    /// refuses every multi-hop directory.
    pub fn multihop_root_keys(self) -> Result<PinnedKeys, UnprovisionedAnchor> {
        let environment = self.contract_environment();
        PinnedKeys::of(
            environment.multihop_root_pubkeys_hex(),
            environment,
            Anchor::MultihopRoot,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ALL;

    #[test]
    fn each_environment_maps_to_the_contract_row_of_the_same_name() {
        for env in ALL {
            assert_eq!(
                Some(env.contract_environment()),
                Environment::from_name(env.name()),
                "{} must read its own row of the contract table",
                env.name()
            );
        }
    }

    #[test]
    fn a_prod_build_pins_its_own_server_key_and_root_and_none_of_another_environment() {
        let server = ProductEnv::Prod.server_keys().expect("prod has a key");
        let root = ProductEnv::Prod
            .multihop_root_keys()
            .expect("prod has a root");

        assert_eq!(
            server.keys(),
            Environment::Prod.server_pubkeys_hex().expect("table row")
        );
        assert_eq!(
            root.keys(),
            Environment::Prod
                .multihop_root_pubkeys_hex()
                .expect("table row")
        );
        for other in [ProductEnv::Beta, ProductEnv::Staging] {
            let other_server = other.server_keys().expect("provisioned");
            let other_root = other.multihop_root_keys().expect("provisioned");
            assert!(
                server
                    .keys()
                    .iter()
                    .all(|key| !other_server.keys().contains(key)),
                "a prod build must not trust a key that signs for {}",
                other.name()
            );
            assert!(
                root.keys()
                    .iter()
                    .all(|key| !other_root.keys().contains(key))
            );
        }
    }

    #[test]
    fn an_unprovisioned_table_row_is_passed_on_as_the_refusal() {
        let missing = UnprovisionedAnchor {
            environment: Environment::Prod,
            anchor: Anchor::MultihopRoot,
        };

        assert_eq!(
            PinnedKeys::of(Err(missing), Environment::Prod, Anchor::MultihopRoot),
            Err(missing)
        );
    }

    #[test]
    fn beta_and_staging_each_pin_their_own_server_key() {
        let beta = ProductEnv::Beta.server_keys().expect("beta has a key");
        let staging = ProductEnv::Staging
            .server_keys()
            .expect("staging has a key");

        assert_eq!(
            beta.keys(),
            Environment::Beta.server_pubkeys_hex().expect("table row")
        );
        assert_eq!(
            staging.keys(),
            Environment::Staging
                .server_pubkeys_hex()
                .expect("table row")
        );
        assert!(
            staging.keys().iter().all(|key| !beta.keys().contains(key)),
            "a staging build must not trust a key that signs for beta"
        );
    }

    #[test]
    fn beta_and_staging_pin_the_table_roots() {
        for (env, row) in [
            (ProductEnv::Beta, Environment::Beta),
            (ProductEnv::Staging, Environment::Staging),
        ] {
            assert_eq!(
                env.multihop_root_keys().map(PinnedKeys::keys),
                row.multihop_root_pubkeys_hex(),
            );
        }
    }

    #[test]
    fn an_empty_table_entry_is_refused_as_unprovisioned_rather_than_passed_on() {
        let empty: &'static [&'static str] = &[];

        let keys = PinnedKeys::of(Ok(empty), Environment::Beta, Anchor::ServerKey);

        assert_eq!(
            keys,
            Err(UnprovisionedAnchor {
                environment: Environment::Beta,
                anchor: Anchor::ServerKey,
            }),
            "an empty set reads as trust-on-first-use in every verifier"
        );
    }

    #[test]
    fn to_vec_keeps_every_key_of_a_rotation_set() {
        let rotation: &'static [&'static str] = &["aa", "bb"];

        let keys =
            PinnedKeys::of(Ok(rotation), Environment::Beta, Anchor::ServerKey).expect("non-empty");

        assert_eq!(keys.to_vec(), vec!["aa".to_owned(), "bb".to_owned()]);
    }
}

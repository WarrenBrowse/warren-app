//! Warren PRODUCT/deployment constants owned by the app.
//!
//! The app (not the backend) is the Warren product, so it owns its own
//! deployment constants: the API URL of the compiled product environment,
//! and the server keys that environment's stack signs with, read from the
//! contract's per-environment table through `warren-product-env` (the same
//! place `warren-ios` and `warren-jni` read them from).
//!
//! The generic (non-product) `unix_now` helper lives in the neutral engine
//! crate `warrenguard_config` and is consumed directly from there.

use warren_product_env::{ProductEnv, UnprovisionedAnchor};

/// URL of the Warren HTTP API for the compiled product environment
/// (`WARREN_PRODUCT_ENV`: prod | staging | beta, prod when unset).
pub const WARREN_API_URL: &str = warren_product_env::API_URL;

/// The development override of the server key set (`WARREN_SERVER_PUBKEY`,
/// comma-separated for a rotation). Release builds ignore it.
const SERVER_PUBKEY_OVERRIDE: &str = "WARREN_SERVER_PUBKEY";

/// The server signing keys this build pins on every signed artifact the API
/// serves (exit list, multi-hop directory, notices, announcements, forum
/// digest, route KEM key), comma-separated as the artifact updaters take
/// them: the development override when one is honoured, else the compiled
/// environment's set.
///
/// # Errors
///
/// [`UnprovisionedAnchor`] when the compiled environment has no server key.
/// The caller then pins nothing, and
/// every updater refuses what it fetches.
pub(crate) fn server_pins() -> Result<String, UnprovisionedAnchor> {
    server_pins_from(
        anchor_override(SERVER_PUBKEY_OVERRIDE),
        warren_product_env::CURRENT,
    )
}

fn server_pins_from(
    honoured_override: Option<String>,
    env: ProductEnv,
) -> Result<String, UnprovisionedAnchor> {
    match honoured_override {
        Some(pins) => Ok(pins),
        None => env.server_keys().map(|keys| keys.keys().join(",")),
    }
}

/// The follower of the server anchor the `/v3` documents (relay list,
/// notices, announcements, forum digest) are read under, kept in the cache
/// directory once [`keep_anchors_in`] ran. `None` while an override replaces
/// the server key, whose stack signs with no anchor of this build, and while
/// the environment holds no composite key: every document is then read from
/// its legacy route alone, as the multi-hop directory is.
pub(crate) fn server_follower() -> Option<&'static warren_product_env::followed::AnchorFollower> {
    if anchor_override(SERVER_PUBKEY_OVERRIDE).is_some() {
        return None;
    }
    warren_product_env::followed::follower(warren_product_env::Anchor::ServerKey)
}

/// Keep the anchors this daemon follows in `cache_dir`, so the generation
/// reached survives a restart, with the `/v3` marks and floors of the API at
/// `api_url` beside them, apart from those of any other API. Called at start,
/// before the first `/v3` read; the API of a daemon changes with a restart
/// alone.
pub(crate) fn keep_anchors_in(cache_dir: &std::path::Path, api_url: &str) {
    warren_product_env::followed::install_followers(Some(cache_dir), api_url);
}

/// The development override of the multi-hop root set.
pub(crate) const MULTIHOP_ROOT_OVERRIDE: &str = "WARREN_MULTIHOP_ROOT_PUBKEY";

/// The followers of the server and multi-hop root anchors, which the `/v3`
/// multi-hop directory is read under. `None` while an override replaces the
/// server key or the root (that stack signs with no anchor of this build),
/// and while the environment's table holds no composite key for either; the
/// directory is then read from `/v2` alone.
pub(crate) fn directory_followers() -> Option<DirectoryFollowers> {
    directory_followers_from(
        anchor_override(SERVER_PUBKEY_OVERRIDE).is_some()
            || anchor_override(MULTIHOP_ROOT_OVERRIDE).is_some(),
        warren_product_env::followed::follower(warren_product_env::Anchor::ServerKey),
        warren_product_env::followed::follower(warren_product_env::Anchor::MultihopRoot),
    )
}

/// The server anchor's follower and the multi-hop root's.
pub(crate) type DirectoryFollowers = (
    &'static warren_product_env::followed::AnchorFollower,
    &'static warren_product_env::followed::AnchorFollower,
);

fn directory_followers_from<'a>(
    overridden: bool,
    server: Option<&'a warren_product_env::followed::AnchorFollower>,
    root: Option<&'a warren_product_env::followed::AnchorFollower>,
) -> Option<(
    &'a warren_product_env::followed::AnchorFollower,
    &'a warren_product_env::followed::AnchorFollower,
)> {
    if overridden {
        return None;
    }
    Some((server?, root?))
}

/// The composite anchors a `/v3` multi-hop directory is verified under, as
/// [`directory_followers`] hold them now: the cached copy is verified under
/// the same anchors as the live one.
pub(crate) fn directory_trust_v3() -> Option<warren_discovery_core::DirectoryTrustV3> {
    directory_followers().map(|(server, root)| warren_discovery_core::DirectoryTrustV3 {
        server: server.trust(),
        root: root.trust(),
    })
}

/// The value of the environment variable `name` when it replaces a compiled trust anchor (the
/// server key, the multi-hop root). Only development builds (the `api-override` feature) honour
/// one: in a release build, a leftover development variable in the service environment must not
/// swap the key the binary pins.
pub(crate) fn anchor_override(name: &str) -> Option<String> {
    honoured_anchor_override(name, std::env::var(name).ok())
}

fn honoured_anchor_override(name: &str, value: Option<String>) -> Option<String> {
    let value = value.filter(|v| !v.trim().is_empty())?;
    if cfg!(feature = "api-override") {
        Some(value)
    } else {
        log::warn!("{name} is set and ignored: only development builds honour it");
        None
    }
}

#[cfg(test)]
mod anchor_override_tests {
    use super::honoured_anchor_override;

    #[cfg(not(feature = "api-override"))]
    #[test]
    fn a_release_build_keeps_its_compiled_anchor() {
        let value = honoured_anchor_override("WARREN_SERVER_PUBKEY", Some("00".repeat(32)));

        assert_eq!(value, None);
    }

    #[cfg(feature = "api-override")]
    #[test]
    fn a_development_build_takes_the_override() {
        let value = honoured_anchor_override("WARREN_SERVER_PUBKEY", Some("00".repeat(32)));

        assert_eq!(value, Some("00".repeat(32)));
    }
}

#[cfg(test)]
mod product_env_drift_gate {
    //! Lockstep gates for the compiled product environment. The canonical
    //! anchor for PROD stays `warren_contract::product` (owned by the
    //! contract repo); non-prod environments are app-local and anchored in
    //! `warren-product-env`, so this gate pins the prod case against the
    //! contract and every case against the environment table.

    use warren_product_env::ProductEnv;

    #[test]
    fn api_url_matches_the_compiled_environment() {
        assert_eq!(
            super::WARREN_API_URL,
            warren_product_env::API_URL,
            "the daemon API URL must come from the compiled product environment"
        );
        if warren_product_env::CURRENT == ProductEnv::Prod {
            assert_eq!(
                super::WARREN_API_URL,
                warren_contract::product::API_URL,
                "a prod build's API URL drifted from the canonical contract anchor"
            );
        }
    }

    #[test]
    fn each_environment_pins_its_own_server_keys() {
        for env in warren_product_env::ALL {
            let expected = env
                .contract_environment()
                .server_pubkeys_hex()
                .map(|keys| keys.join(","));

            assert_eq!(
                super::server_pins_from(None, env).map_err(|_| ()),
                expected.map_err(|_| ()),
                "{} must pin its own row of the contract table",
                env.name()
            );
        }
    }

    #[test]
    fn the_v3_directory_is_read_under_the_followed_anchors_of_the_compiled_table() {
        use warren_product_env::Anchor;
        use warren_product_env::followed::AnchorFollower;
        let followers = |env| {
            (
                AnchorFollower::shipped(env, Anchor::ServerKey, None),
                AnchorFollower::shipped(env, Anchor::MultihopRoot, None),
            )
        };
        for env in warren_product_env::ALL {
            let (server, root) = followers(env);
            assert!(
                super::directory_followers_from(false, server.as_ref(), root.as_ref()).is_some(),
                "{} ships composite anchors",
                env.name()
            );
            assert!(
                super::directory_followers_from(true, server.as_ref(), root.as_ref()).is_none(),
                "an overridden stack signs with no anchor of this build"
            );
        }
        assert!(super::directory_followers_from(false, None, None).is_none());
    }

    #[test]
    fn a_prod_build_pins_the_prod_key_and_never_another_environments() {
        let prod = super::server_pins_from(None, ProductEnv::Prod).expect("prod key");

        assert_eq!(
            prod,
            warren_contract::product::Environment::Prod
                .server_pubkeys_hex()
                .expect("table row")
                .join(",")
        );
        for other in [ProductEnv::Beta, ProductEnv::Staging] {
            assert_ne!(
                Ok(prod.clone()),
                super::server_pins_from(None, other),
                "{}",
                other.name()
            );
        }
    }

    #[test]
    fn a_staging_build_pins_the_staging_key_and_not_betas() {
        let staging = super::server_pins_from(None, ProductEnv::Staging).expect("staging key");
        let beta = super::server_pins_from(None, ProductEnv::Beta).expect("beta key");

        assert_ne!(staging, beta);
        assert_eq!(beta, warren_contract::product::SERVER_PUBKEY_HEX);
    }

    #[test]
    fn an_honoured_override_replaces_the_compiled_set_even_where_none_is_provisioned() {
        let pins = super::server_pins_from(Some("ab,cd".to_owned()), ProductEnv::Prod);

        assert_eq!(pins, Ok("ab,cd".to_owned()));
    }
}

#[cfg(test)]
mod ios_endpoint_drift_gate {
    //! The iOS API endpoint config is a hand-maintained pair of xcconfig files,
    //! not generated: `ios/Configurations/Api.xcconfig.template` takes the API
    //! host from `ios/Configurations/ProductEnv.xcconfig`, whose per-environment
    //! table is selected by `WARREN_PRODUCT_ENV` (prod by default). The single
    //! source of truth for product anchors is `warren_contract::product`. This
    //! gate runs in the routine Warren test scope and fails the moment the
    //! shipped iOS API host drifts from that anchor, so a shipped iOS build
    //! pointing back at Mullvad's upstream endpoint cannot silently return.
    //! (`warren-product-env`'s lockstep suite holds the whole table to the
    //! environment crate; this gate holds the Release build's resolved host to
    //! the contract.)

    /// The iOS API xcconfig template, resolved relative to this crate.
    const API_XCCONFIG_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ios/Configurations/Api.xcconfig.template"
    );

    /// The iOS product-environment xcconfig (tracked, no template).
    const PRODUCT_ENV_XCCONFIG_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../ios/Configurations/ProductEnv.xcconfig"
    );

    /// Host component of an `https://host[:port]/...` URL.
    fn url_host(url: &str) -> &str {
        url.trim_start_matches("https://")
            .trim_start_matches("http://")
            .split(['/', ':'])
            .next()
            .unwrap_or("")
    }

    /// Value of a `KEY = ...` line in the xcconfig (the exact key, no
    /// `[config=...]` condition), trimmed.
    fn value<'a>(xcconfig: &'a str, key: &str) -> Option<&'a str> {
        xcconfig.lines().find_map(|line| {
            let rest = line.trim().strip_prefix(key)?.trim_start();
            Some(rest.strip_prefix('=')?.trim())
        })
    }

    /// True iff some line sets `key` under a `[config=Release]` condition.
    fn has_release_override(xcconfig: &str, key: &str) -> bool {
        let needle = format!("{key}[config=Release]");
        xcconfig
            .lines()
            .any(|line| line.trim().starts_with(&needle))
    }

    #[test]
    fn ios_release_api_host_matches_the_product_anchor() {
        let api = std::fs::read_to_string(API_XCCONFIG_PATH)
            .expect("iOS Api.xcconfig.template must exist at the expected path");
        let product_env = std::fs::read_to_string(PRODUCT_ENV_XCCONFIG_PATH)
            .expect("iOS ProductEnv.xcconfig must exist at the expected path");

        // The API host follows the product environment, never a build
        // configuration of its own.
        assert_eq!(
            value(&api, "API_HOST_NAME"),
            Some("$(WARREN_API_HOST)"),
            "API_HOST_NAME must resolve through WARREN_API_HOST in Api.xcconfig.template"
        );
        assert!(
            !has_release_override(&api, "API_HOST_NAME"),
            "API_HOST_NAME must not be overridden per build configuration"
        );
        // The address-cache seed follows the same environment as the host it
        // is a seed FOR. Left keyed on the build configuration, a beta build
        // resolved api.beta and dialed the production box, which no test could
        // see for as long as both names answered alike.
        assert_eq!(
            value(&api, "API_ENDPOINT"),
            Some("$(WARREN_API_ENDPOINT)"),
            "API_ENDPOINT must resolve through WARREN_API_ENDPOINT in Api.xcconfig.template"
        );
        assert!(
            !has_release_override(&api, "API_ENDPOINT"),
            "API_ENDPOINT must not be overridden per build configuration"
        );
        // The Release configuration resolves the default environment.
        let default_env = value(&product_env, "WARREN_PRODUCT_ENV")
            .expect("WARREN_PRODUCT_ENV must have an unconditional default in ProductEnv.xcconfig");
        assert!(
            !has_release_override(&product_env, "WARREN_PRODUCT_ENV"),
            "the Release configuration must build the default product environment"
        );
        let resolved_api_host = value(&product_env, &format!("WARREN_API_HOST_{default_env}"))
            .unwrap_or_else(|| {
                panic!("WARREN_API_HOST_{default_env} must be present in ProductEnv.xcconfig")
            });
        let resolved_seed = value(&product_env, &format!("WARREN_API_ENDPOINT_{default_env}"))
            .unwrap_or_else(|| {
                panic!("WARREN_API_ENDPOINT_{default_env} must be present in ProductEnv.xcconfig")
            });
        assert!(
            resolved_seed.ends_with(":443"),
            "the iOS address-cache seed dials the API on 443, got {resolved_seed}"
        );

        let anchor_host = url_host(warren_contract::product::API_URL);

        assert_eq!(
            resolved_api_host, anchor_host,
            "iOS Release API host ({resolved_api_host}) drifted from the product anchor \
             warren_contract::product::API_URL host ({anchor_host}); update ProductEnv.xcconfig \
             (or the anchor) so they match"
        );
    }

    #[test]
    fn ios_xcconfig_ships_no_mullvad_infrastructure() {
        for path in [API_XCCONFIG_PATH, PRODUCT_ENV_XCCONFIG_PATH] {
            let xcconfig = std::fs::read_to_string(path)
                .expect("the iOS xcconfig must exist at the expected path");
            assert!(
                !xcconfig.to_ascii_lowercase().contains("mullvad"),
                "{path}: the iOS xcconfig must not reference Mullvad infrastructure: every \
                 endpoint derives from the Warren product anchors, never mullvad.net / a \
                 Mullvad-pinned host"
            );
        }
    }
}

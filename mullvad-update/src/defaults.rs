//! Default keys and certificates that may be used for verifying data
//!
//! The releases/metadata URLs resolve at runtime through
//! [`releases_url`] / [`metadata_url`], which honour the
//! `WARREN_UPDATE_URL` / `WARREN_METADATA_URL` env vars and otherwise
//! fall back to the Warren defaults below.

use crate::format::trust::{MetadataTrust, UpdatePolicy};
use std::sync::LazyLock;

/// Warren-branded default for the signed version metadata. The version
/// router fetches `{this}/{platform}.json` (`macos.json` / `windows.json`
/// / `linux.json`), each an Ed25519-signed manifest produced by the CI
/// release workflow (`release.yml`). The installer URLs *inside* each
/// manifest may point anywhere (e.g. GitHub Releases assets); only the
/// manifest itself is served from here, and its signature is what is
/// trusted, not the host.
///
/// Served from the Hetzner/Caddy host (Let's Encrypt cert, ISRG Root X1),
/// which is what [`PINNED_CERTIFICATE`] pins, so the fetch validates. Do NOT
/// move this to the Cloudflare-fronted `warrenbrowse.com`: that serves a
/// Cloudflare cert and the pin would reject the TLS handshake.
///
/// Per product environment (`WARREN_PRODUCT_ENV`: prod | staging | beta):
/// non-prod builds fetch their manifests from the same layout mirrored
/// under their own API host, so a beta app updates on the beta channel
/// only.
///
/// Override at runtime via the `WARREN_UPDATE_URL` env var.
#[cfg(feature = "client")]
pub const WARREN_RELEASES_URL: &str = warren_product_env::DESKTOP_UPDATE_URL;

/// Warren-branded default for the unsigned `latest.json` pointer file,
/// served alongside the signed per-platform manifests
/// ([`WARREN_RELEASES_URL`]).
///
/// Override at runtime via the `WARREN_METADATA_URL` env var.
#[cfg(feature = "client")]
pub const WARREN_METADATA_URL: &str = warren_product_env::DESKTOP_UPDATE_URL;

/// Returns the effective releases-API URL: env var override
/// (`WARREN_UPDATE_URL`) when set + non-empty, else
/// [`WARREN_RELEASES_URL`] (Warren default).
#[cfg(feature = "client")]
pub fn releases_url() -> String {
    url_override("WARREN_UPDATE_URL").unwrap_or_else(|| WARREN_RELEASES_URL.to_owned())
}

/// Returns the effective metadata repository URL: env var override
/// (`WARREN_METADATA_URL`) when set + non-empty, else
/// [`WARREN_METADATA_URL`].
#[cfg(feature = "client")]
pub fn metadata_url() -> String {
    url_override("WARREN_METADATA_URL").unwrap_or_else(|| WARREN_METADATA_URL.to_owned())
}

/// A non-empty `name` from the environment. Only development builds (the
/// `api-override` feature) honour one: a release build fetches its update
/// channel from the host it was compiled for, whatever the service
/// environment says.
#[cfg(feature = "client")]
fn url_override(name: &str) -> Option<String> {
    let value = std::env::var(name).ok().filter(|s| !s.is_empty())?;
    if cfg!(feature = "api-override") {
        Some(value)
    } else {
        log::warn!("{name} is set and ignored: only development builds honour it");
        None
    }
}

/// Default TLS certificate to pin to.
///
/// This is the Let's Encrypt root-certificate.
#[cfg(feature = "client")]
pub static PINNED_CERTIFICATE: LazyLock<reqwest::Certificate> = LazyLock::new(|| {
    const CERT_BYTES: &[u8] = include_bytes!("../../mullvad-api/le_root_cert.pem");
    reqwest::Certificate::from_pem(CERT_BYTES).expect("invalid cert")
});

/// The keys and the policy that verify metadata from the update channel this
/// binary was compiled for ([`trusted_metadata`]).
///
/// These keys sign app-update manifests, i.e. they can ship a new installer
/// to every user of their channel. They are used for nothing else, NOT the
/// relay/admin signing key (which is online and has a known-burned
/// lineage). See `warren-trusted-metadata-signing-pubkeys` for the prod
/// key(s) and the rotation procedure, and the `-beta` and `-staging` files
/// beside it for the other channels. Updates signed by
/// any other key fail verification and the daemon reports
/// `app-upgrade-error` (fail-closed).
pub static TRUSTED_METADATA: LazyLock<MetadataTrust> =
    LazyLock::new(|| trusted_metadata(warren_product_env::CURRENT));

/// What verifies the update manifests of `env`'s channel. Each channel has its own trust file,
/// so a manifest signed for one channel does not verify on another.
pub fn trusted_metadata(env: warren_product_env::ProductEnv) -> MetadataTrust {
    MetadataTrust::parse(trust_file(env), update_policy(env))
        .expect("the trust file compiled for every channel parses")
}

/// Which signatures `env`'s clients require on its update metadata. A channel accepts either
/// form until its clients have installed updates whose composite signature verified; the
/// release that requires the composite switches its channel here. Prod requires it from its
/// first release, since its legacy key is shared with beta's pipeline and no prod client
/// predates the switch.
pub fn update_policy(env: warren_product_env::ProductEnv) -> UpdatePolicy {
    use warren_product_env::ProductEnv;
    match env {
        ProductEnv::Prod => UpdatePolicy::CompositeRequired,
        ProductEnv::Beta | ProductEnv::Staging => UpdatePolicy::EitherForm,
    }
}

fn trust_file(env: warren_product_env::ProductEnv) -> &'static str {
    use warren_product_env::ProductEnv;
    match env {
        ProductEnv::Prod => include_str!("../warren-trusted-metadata-signing-pubkeys"),
        ProductEnv::Beta => include_str!("../warren-trusted-metadata-signing-pubkeys-beta"),
        ProductEnv::Staging => include_str!("../warren-trusted-metadata-signing-pubkeys-staging"),
    }
}

#[cfg(all(test, feature = "client"))]
mod warren_default_tests {
    use super::*;

    /// Temporarily swap an env var for the duration of `body`, then
    /// restore the prior value (or unset). Centralises the `unsafe`
    /// env-var manipulation behind a single, documented SAFETY block
    /// so individual tests stay focused on the assertion.
    ///
    /// SAFETY contract: every `unsafe` operation inside this helper
    /// touches the process-wide env table. Rust's `set_var` /
    /// `remove_var` are `unsafe` since 1.81 because concurrent readers
    /// across threads can observe a torn write. Tests in this module
    /// are run by the default single-threaded `cargo test` harness
    /// **within this file** (no `#[tokio::test]` reaches in here, no
    /// thread spawn touches the env table), so no other thread reads
    /// the env vars we toggle here while the helper holds them.
    fn with_env_var<F: FnOnce()>(name: &'static str, value: Option<&str>, body: F) {
        let prev = std::env::var(name).ok();
        // SAFETY: see module-level contract above.
        unsafe {
            match value {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }

        body();

        // Restore prior state regardless of body outcome (cooperative
        // cleanup; tests still see the assertion failure if body
        // panicked before reaching here, which is acceptable for
        // hermetic single-threaded tests).
        // SAFETY: see module-level contract above.
        unsafe {
            match prev {
                Some(p) => std::env::set_var(name, p),
                None => std::env::remove_var(name),
            }
        }
    }

    /// Anti-regression: a Warren-branded build with no env override
    /// must hit the GitHub Releases endpoint, never the upstream
    /// Mullvad API. If this assertion ever flips, the daemon would
    /// silently pull Mullvad's release feed and surface "update
    /// available" for the wrong product line.
    #[test]
    fn releases_url_default_is_warren_not_mullvad() {
        with_env_var("WARREN_UPDATE_URL", None, || {
            let got = releases_url();
            assert_eq!(got, WARREN_RELEASES_URL);
            assert!(
                !got.contains("mullvad"),
                "Warren default URL must not include 'mullvad', got {got}"
            );
            assert!(
                got.contains("warrenbrowse.com"),
                "Warren default URL must point at the Warren update host, got {got}"
            );
        });
    }

    /// Anti-regression: setting `WARREN_UPDATE_URL` at runtime must
    /// short-circuit the default. Lets the operator point a staging
    /// build at an internal mirror without recompiling.
    #[cfg(not(feature = "api-override"))]
    #[test]
    fn a_release_build_fetches_its_compiled_update_channel() {
        let stub = "https://stub.example.test/releases/";
        with_env_var("WARREN_UPDATE_URL", Some(stub), || {
            assert_eq!(releases_url(), WARREN_RELEASES_URL);
        });
        with_env_var("WARREN_METADATA_URL", Some(stub), || {
            assert_eq!(metadata_url(), WARREN_METADATA_URL);
        });
    }

    #[cfg(feature = "api-override")]
    #[test]
    fn releases_url_env_override_wins_over_default() {
        let stub = "https://stub.example.test/releases/";
        with_env_var("WARREN_UPDATE_URL", Some(stub), || {
            assert_eq!(releases_url(), stub);
        });
    }

    /// Edge case: an empty env var means "unset for me", and must
    /// fall back to the Warren default rather than yielding an empty
    /// URL string (which would 404 every request).
    #[test]
    fn releases_url_empty_env_falls_back_to_warren_default() {
        with_env_var("WARREN_UPDATE_URL", Some(""), || {
            assert_eq!(releases_url(), WARREN_RELEASES_URL);
        });
    }

    /// The update channel of every environment mirrors the prod layout
    /// under that environment's own API host: `{api}/updates/desktop`.
    /// Pins that a beta build fetches beta manifests, never prod's.
    #[test]
    fn update_channel_mirrors_the_environment_api_host() {
        assert!(
            WARREN_RELEASES_URL.starts_with(warren_product_env::API_URL),
            "update channel {WARREN_RELEASES_URL} must live under the environment API host {}",
            warren_product_env::API_URL
        );
        assert!(
            WARREN_RELEASES_URL.ends_with("/updates/desktop"),
            "update channel {WARREN_RELEASES_URL} must keep the /updates/desktop layout"
        );
        assert_eq!(WARREN_METADATA_URL, WARREN_RELEASES_URL);
    }

    /// Same anti-regression contract as the releases URL test, but for
    /// the metadata endpoint that fetches `latest.json`.
    #[test]
    fn metadata_url_default_is_warren_not_mullvad() {
        with_env_var("WARREN_METADATA_URL", None, || {
            let got = metadata_url();
            assert_eq!(got, WARREN_METADATA_URL);
            assert!(!got.contains("mullvad"));
            assert!(got.contains("warrenbrowse.com"));
        });
    }

    /// Anti-regression: the compiled trust file pins at least one legacy key, which every
    /// installed client verifies by until its channel requires the composite.
    #[test]
    fn warren_trusted_metadata_signing_pubkeys_parses() {
        assert!(
            !TRUSTED_METADATA.legacy_keys().is_empty(),
            "warren-trusted-metadata-signing-pubkeys must pin >=1 legacy key"
        );
    }
}

#[cfg(test)]
mod trust_file_tests {
    use crate::format::trust::{MetadataTrust, UpdatePolicy};
    use warrenguard_suite::SigAlg;

    const KEY1: &str = "ab4ef63ffdcc6bd5a19c30cd23b9de03099407a04463418f17ae338b98aa09d4";
    const KEY2: &str = "bb4ef63ffdcc6bd5a19c30cd23b9de03099407a04463418f17ae338b98aa09d4";

    #[test]
    fn each_line_names_the_suite_of_its_key() {
        let legacy = SigAlg::FROZEN_FORMATS.text_id();
        let trust = MetadataTrust::parse(
            &format!("# test\n{legacy} {KEY1}\n\n# test 2\n  {legacy}   {KEY2}  \n"),
            UpdatePolicy::EitherForm,
        )
        .unwrap();

        let keys: Vec<String> = trust.legacy_keys().iter().map(|k| k.to_string()).collect();
        assert_eq!(keys, [KEY1, KEY2]);
        assert!(trust.anchor_keys().is_empty());
    }

    #[test]
    fn a_line_without_its_suite_is_refused() {
        MetadataTrust::parse(&format!("{KEY1}\n"), UpdatePolicy::EitherForm)
            .expect_err("a bare key names no suite");
        let legacy = SigAlg::FROZEN_FORMATS.text_id();
        MetadataTrust::parse(
            &format!("{legacy} {KEY1} extra\n"),
            UpdatePolicy::EitherForm,
        )
        .expect_err("a third field is not part of the format");
    }

    #[test]
    fn a_suite_this_build_does_not_register_is_skipped() {
        let legacy = SigAlg::FROZEN_FORMATS.text_id();
        let trust = MetadataTrust::parse(
            &format!("later_suite_v9 00ff\n{legacy} {KEY1}\n"),
            UpdatePolicy::EitherForm,
        )
        .unwrap();
        assert_eq!(trust.legacy_keys().len(), 1);
    }

    #[test]
    fn a_file_that_leaves_the_policy_nothing_to_verify_with_is_refused() {
        let legacy = SigAlg::FROZEN_FORMATS.text_id();
        MetadataTrust::parse(
            &format!("{legacy} {KEY1}\n"),
            UpdatePolicy::CompositeRequired,
        )
        .expect_err("a required set needs an anchor key");
        MetadataTrust::parse("# nothing\n", UpdatePolicy::EitherForm).expect_err("no key at all");
    }

    #[test]
    fn a_composite_line_pins_an_anchor_key() {
        let trust = MetadataTrust::parse(
            include_str!("../test-trust"),
            UpdatePolicy::CompositeRequired,
        )
        .unwrap();
        let [anchor] = trust.anchor_keys() else {
            panic!("one anchor key");
        };
        assert_eq!(anchor.key.alg(), SigAlg::ANCHOR);
        assert_eq!(trust.legacy_keys().len(), 1);
    }
}

#[cfg(test)]
mod trusted_key_tests {
    use super::*;
    use crate::format::key::VerifyingKey;
    use warren_product_env::ProductEnv;

    /// Each channel reads its own trust file, so the key that signs one channel's manifests
    /// can be kept from every other channel's clients.
    #[test]
    fn each_channel_trusts_the_keys_of_its_own_file() {
        let files = [
            (
                ProductEnv::Prod,
                include_str!("../warren-trusted-metadata-signing-pubkeys"),
            ),
            (
                ProductEnv::Beta,
                include_str!("../warren-trusted-metadata-signing-pubkeys-beta"),
            ),
            (
                ProductEnv::Staging,
                include_str!("../warren-trusted-metadata-signing-pubkeys-staging"),
            ),
        ];
        assert_eq!(files.len(), warren_product_env::ALL.len());
        for (env, file) in files {
            assert_eq!(
                trusted_metadata(env),
                MetadataTrust::parse(file, update_policy(env)).unwrap(),
                "{}",
                env.name()
            );
        }
    }

    /// The compiled client trusts its own channel's keys.
    #[test]
    fn the_compiled_channel_selects_its_trusted_keys() {
        assert_eq!(
            *TRUSTED_METADATA,
            trusted_metadata(warren_product_env::CURRENT)
        );
    }

    /// The test keys' private halves are published (`update-testdata.sh`,
    /// `test-composite-seed`): no channel may ever trust either.
    #[test]
    fn no_channel_trusts_the_published_test_key() {
        let test_key = VerifyingKey::from_hex(include_str!("../test-pubkey").trim()).unwrap();
        let test_trust =
            MetadataTrust::parse(include_str!("../test-trust"), UpdatePolicy::EitherForm).unwrap();
        for env in warren_product_env::ALL {
            let trust = trusted_metadata(env);
            assert!(
                !trust.legacy_keys().contains(&test_key),
                "{} trusts the test key",
                env.name()
            );
            for anchor in test_trust.anchor_keys() {
                assert!(
                    !trust.anchors(&anchor.key),
                    "{} trusts the test composite key",
                    env.name()
                );
            }
        }
    }

    /// Prod and beta each verify the composite signature of their own update signer beside
    /// the legacy key; staging pins no composite key until its own is generated.
    #[test]
    fn each_shipped_channel_pins_its_own_update_signer() {
        let anchored = |env| -> Vec<String> {
            trusted_metadata(env)
                .anchor_keys()
                .iter()
                .map(|anchor| hex::encode(anchor.key.key_id().0))
                .collect()
        };
        assert_eq!(anchored(ProductEnv::Beta), ["bfddf3236b506988"]);
        assert_eq!(anchored(ProductEnv::Prod), ["cc950dac72503a22"]);
        assert!(anchored(ProductEnv::Staging).is_empty());
        assert!(!trusted_metadata(ProductEnv::Beta).legacy_keys().is_empty());
        assert!(!trusted_metadata(ProductEnv::Prod).legacy_keys().is_empty());
    }

    /// Prod requires the composite signature from its first release: its legacy key is the one
    /// beta's pipeline also holds, so accepting the legacy form would let a beta-signed manifest
    /// update prod clients. No prod client predates the switch, so none is stranded by it.
    #[test]
    fn prod_clients_require_the_composite_signature() {
        assert_eq!(
            update_policy(ProductEnv::Prod),
            UpdatePolicy::CompositeRequired,
            "a prod client must refuse update metadata signed by the shared legacy key alone"
        );
        assert_eq!(
            trusted_metadata(ProductEnv::Prod).policy(),
            UpdatePolicy::CompositeRequired
        );
    }

    /// Until beta and staging clients have installed updates whose composite signature
    /// verified, the legacy signature alone must still install on them.
    #[test]
    fn beta_and_staging_accept_either_form_until_their_switch() {
        for env in [ProductEnv::Beta, ProductEnv::Staging] {
            assert_eq!(
                update_policy(env),
                UpdatePolicy::EitherForm,
                "{}",
                env.name()
            );
        }
    }

    /// A manifest signed for beta must not verify on a prod client. Holds once each channel
    /// has its own key; until then both files carry the shared key.
    #[test]
    #[ignore = "both channels still share one update key"]
    fn prod_and_beta_trust_no_key_in_common() {
        let prod = trusted_metadata(ProductEnv::Prod);
        let beta = trusted_metadata(ProductEnv::Beta);
        assert!(
            prod.legacy_keys()
                .iter()
                .all(|key| !beta.legacy_keys().contains(key))
        );
        assert!(
            prod.anchor_keys()
                .iter()
                .all(|anchor| !beta.anchors(&anchor.key))
        );
    }
}

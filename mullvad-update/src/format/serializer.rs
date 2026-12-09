//! Serializer for signed version response data
//!
//! Signing attaches a signature, and leaves the original JSON data in the "signed" key:
//!
//! ```ignore
//! {
//!     "signature": {
//!         "keyid": "...",
//!         "sig": "..."
//!     }
//!     "signed": {
//!         ...
//!     }
//! }
//! ```

use std::path::Path;

use anyhow::{Context, anyhow, bail};
use rand::Rng;
use serde::Serialize;
use warrenguard_suite::SigAlg;
use warrenguard_suite::signature::{Hedge, KeyClass, KeyError, KeyPurpose, SignatureSet};
/// The seed and the key of the update signer, named here so the signing tools need no
/// dependency of their own on the suite.
pub use warrenguard_suite::signature::{HolderSeed, SigningKey};
use zeroize::Zeroize;

use super::key::SecretKey;
use super::response::{PartialSignedResponse, Response, ResponseSignature, SignedResponse};
use super::trust::{MetadataTrust, UPDATE_METADATA_DOMAIN};

/// The key class the update signer derives its composite key under (plan rule R7), the one
/// `update_metadata_hybrid.json` pins.
pub const UPDATE_SIGNER_CLASS: &str = "update_signer";

/// The composite key the update signer holds, derived from its seed under the anchor suite.
pub fn update_signing_key(seed: &HolderSeed) -> Result<SigningKey, KeyError> {
    SigningKey::derive(
        seed,
        KeyClass::new(UPDATE_SIGNER_CLASS)?,
        SigAlg::ANCHOR,
        KeyPurpose::Objects,
    )
}

/// The composite key `trust` requires the signer to hold: none where the channel pins no
/// composite key, the key `seed` derives where it pins one. A seed missing where the channel pins
/// a key, a seed given to a channel that pins none, and a seed whose key the channel does not pin
/// are refused, so a mis-wired secret stops the signing instead of publishing metadata the
/// channel's clients would not check. `source` names where the seed came from; no error carries
/// any part of the seed.
pub fn composite_signer(
    seed: Option<&HolderSeed>,
    trust: &MetadataTrust,
    source: &str,
) -> anyhow::Result<Option<SigningKey>> {
    match (seed, trust.anchor_keys().is_empty()) {
        (None, true) => Ok(None),
        (None, false) => bail!("{source} is not set and the channel pins a composite key"),
        (Some(_), true) => bail!("{source} is set and the channel pins no composite key"),
        (Some(seed), false) => {
            let key = update_signing_key(seed)
                .map_err(|_| anyhow!("the update signer's key did not derive"))?;
            if !trust.anchors(key.public_key()) {
                bail!("the key {source} derives is not one the channel pins");
            }
            Ok(Some(key))
        }
    }
}

/// The update signer's seed, read as 64 hex digits from the file at `path`. A file other accounts
/// can read is refused, since the seed signs what every client of the channel installs. The
/// errors name the path, never any part of its content.
pub fn read_seed_file(path: &Path) -> anyhow::Result<HolderSeed> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("read {}", path.display()))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            bail!("{} is readable by other accounts", path.display());
        }
    }
    let mut text =
        std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let seed = HolderSeed::from_hex(&text);
    text.zeroize();
    seed.map_err(|_| anyhow!("{} does not hold a hexadecimal seed", path.display()))
}

impl SignedResponse {
    /// Signs `response` with the legacy key alone.
    pub fn sign(key: SecretKey, response: Response) -> anyhow::Result<SignedResponse> {
        Self::sign_with(&key, None, response)
    }

    /// Signs `response` with the legacy key, which every installed client checks, and adds a
    /// signature set entry by `composite` over the same canonical bytes behind the domain label.
    pub fn sign_hybrid(
        key: SecretKey,
        composite: &SigningKey,
        response: Response,
    ) -> anyhow::Result<SignedResponse> {
        Self::sign_with(&key, Some(composite), response)
    }

    fn sign_with(
        key: &SecretKey,
        composite: Option<&SigningKey>,
        response: Response,
    ) -> anyhow::Result<SignedResponse> {
        // Refuse to sign expired data
        if response.metadata_expiry < chrono::Utc::now() {
            anyhow::bail!("Signing failed since the data has expired");
        }

        // Sign it
        let mut partial_signed = sign(key, &response)?;
        if let Some(composite) = composite {
            let hedge: Hedge = rand::rng().random();
            partial_signed
                .signatures
                .extend(sign_set(composite, &partial_signed.signed, &hedge)?);
        }

        // Attempt to deserialize signed part as response
        // Probably unnecessary; mostly in case canonical JSON lost something
        let response: Response = serde_json::from_value(partial_signed.signed)?;

        Ok(SignedResponse {
            signatures: partial_signed.signatures,
            signed: response,
        })
    }
}

/// Serialize JSON to bytes, with a signature attached, signed using `key`
fn sign<T: Serialize>(
    key: &SecretKey,
    unsigned_value: &T,
) -> anyhow::Result<PartialSignedResponse> {
    // Serialize unsigned data to canonical JSON
    let unsigned_canon =
        json_canon::to_vec(&unsigned_value).context("Failed to canonicalize JSON")?;

    // Generate signature for the canonical JSON
    let sig = key.sign(&unsigned_canon);

    // Deserialize in case something was lost during serialization
    let signed =
        serde_json::from_slice(&unsigned_canon).context("Failed to deserialize canonical JSON")?;

    // Attach signature
    Ok(PartialSignedResponse {
        signatures: vec![ResponseSignature::Ed25519 {
            keyid: key.pubkey(),
            sig,
        }],
        // Attach now-signed data
        signed,
    })
}

/// The signature set entries `composite` makes over the domain label then the canonical form of
/// `signed`, as metadata signature entries.
fn sign_set(
    composite: &SigningKey,
    signed: &serde_json::Value,
    hedge: &Hedge,
) -> anyhow::Result<Vec<ResponseSignature>> {
    let mut body = UPDATE_METADATA_DOMAIN.to_vec();
    body.extend(json_canon::to_vec(signed).context("Failed to canonicalize JSON")?);
    let mut set = SignatureSet::default();
    set.sign(composite, &body, hedge)
        .context("The composite key did not sign")?;
    Ok(set
        .to_json_entries()
        .into_iter()
        .map(|entry| ResponseSignature::Other {
            keytype: entry.alg,
            keyid: entry.key_id_hex,
            sig: entry.sig_hex,
        })
        .collect())
}

#[cfg(test)]
mod test {
    use super::*;

    use serde_json::json;
    use vec1::{Vec1, vec1};

    use crate::format::key::VerifyingKey;
    use crate::format::trust::{MetadataTrust, UpdatePolicy};

    /// Verifies by the legacy path alone, against `keys`.
    fn deserialize_and_verify(keys: &Vec1<VerifyingKey>, bytes: &[u8]) -> anyhow::Result<()> {
        let trust = MetadataTrust::new(keys.to_vec(), Vec::new(), UpdatePolicy::EitherForm);
        crate::format::deserializer::deserialize_and_verify(&trust, bytes).map(|_| ())
    }

    fn test_composite_seed() -> HolderSeed {
        HolderSeed::from_hex(include_str!("../../test-composite-seed")).unwrap()
    }

    fn unsigned_response() -> Response {
        Response {
            metadata_version: 3,
            metadata_expiry: chrono::Utc::now() + chrono::Days::new(30),
            minimum_supported_version: None,
            releases: vec![],
        }
    }

    #[test]
    fn a_hybrid_signature_carries_the_legacy_entry_and_a_set_entry_by_the_composite_key()
    -> anyhow::Result<()> {
        let legacy = SecretKey::generate();
        let legacy_pub = legacy.pubkey();
        let composite = update_signing_key(&test_composite_seed())?;
        let anchor = warrenguard_suite::signature::AnchorKey {
            key: composite.public_key().clone(),
            purpose: KeyPurpose::Objects,
        };

        let signed = SignedResponse::sign_hybrid(legacy, &composite, unsigned_response())?;
        let bytes = serde_json::to_vec(&signed)?;

        let either = MetadataTrust::new(
            vec![legacy_pub.clone()],
            vec![anchor.clone()],
            UpdatePolicy::EitherForm,
        );
        let required = MetadataTrust::new(
            vec![legacy_pub.clone()],
            vec![anchor],
            UpdatePolicy::CompositeRequired,
        );
        let legacy_only =
            MetadataTrust::new(vec![legacy_pub], Vec::new(), UpdatePolicy::EitherForm);
        for trust in [&either, &required, &legacy_only] {
            crate::format::deserializer::deserialize_and_verify(trust, &bytes)?;
        }

        let legacy_signed = SignedResponse::sign(SecretKey::generate(), unsigned_response())?;
        crate::format::deserializer::deserialize_and_verify(
            &required,
            &serde_json::to_vec(&legacy_signed)?,
        )
        .expect_err("a legacy signature alone does not pass where the set is required");
        Ok(())
    }

    /// The derivation the signer runs is the one the shared vectors pin.
    #[test]
    fn the_update_signer_derives_the_key_the_vectors_pin() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vectors/update_metadata_hybrid.json"
        );
        let raw = std::fs::read_to_string(path).unwrap_or_else(|err| {
            panic!("read {path}: {err} (run `git submodule update --init vectors`)")
        });
        let vector: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let signer = &vector["signer"];
        assert_eq!(signer["class"], UPDATE_SIGNER_CLASS);

        let seed = HolderSeed::from_hex(signer["seed_hex"].as_str().unwrap()).unwrap();
        let key = update_signing_key(&seed).unwrap();

        assert_eq!(key.public_key().alg().text_id(), signer["alg"]);
        assert_eq!(
            hex::encode(key.public_key().as_bytes()),
            signer["public_key_hex"].as_str().unwrap()
        );

        // Same canonical bytes, same domain, same hedge: the same signature.
        assert_eq!(
            hex::encode(json_canon::to_vec(&vector["signed"]).unwrap()),
            vector["canonical_hex"].as_str().unwrap()
        );
        let mut hedge = Hedge::default();
        hex::decode_to_slice(signer["rnd_hex"].as_str().unwrap(), &mut hedge).unwrap();
        let entries = sign_set(&key, &vector["signed"], &hedge).unwrap();
        let [
            ResponseSignature::Other {
                keytype,
                keyid,
                sig,
            },
        ] = entries.as_slice()
        else {
            panic!("one set entry: {entries:?}");
        };
        assert_eq!(keytype.as_deref(), signer["alg"].as_str());
        assert_eq!(keyid, signer["key_id_hex"].as_str().unwrap());
        assert_eq!(sig, vector["signature_hex"].as_str().unwrap());
    }

    #[test]
    fn test_sign() -> anyhow::Result<()> {
        // Generate key and data
        let key = SecretKey::generate();
        let pubkey = key.pubkey();

        let data = json!({
            "stuff": "I can prove that I wrote this"
        });

        // Verify that we can deserialize and verify the data
        let partial = sign(&key, &data).context("Signing failed")?;

        assert!(
            matches!(&partial.signatures[0], ResponseSignature::Ed25519 {
            keyid,
            ..
        } if keyid == &pubkey)
        );

        let bytes = serde_json::to_vec(&partial)?;

        deserialize_and_verify(&vec1![pubkey.clone()], &bytes)?;

        // Verify that an irrelevant key is ignored
        let invalid_key = SecretKey::generate();
        let invalid_pubkey = invalid_key.pubkey();

        deserialize_and_verify(&vec1![pubkey.clone(), invalid_pubkey.clone()], &bytes)?;

        // Wrong public key only fails
        deserialize_and_verify(&vec1![invalid_pubkey], &bytes).unwrap_err();

        Ok(())
    }

    #[test]
    fn test_sign_multiple() -> anyhow::Result<()> {
        // Generate keys and data
        let key = SecretKey::generate();
        let pubkey = key.pubkey();

        let key2 = SecretKey::generate();
        let pubkey2 = key2.pubkey();

        let invalid_key = SecretKey::generate();
        let invalid_pubkey = invalid_key.pubkey();

        let data = json!({
            "stuff": "I can prove that I wrote this"
        });

        // Sign with two keys
        let mut partial = sign(&key, &data).context("Signing failed")?;
        let partial2 = sign(&key2, &data).context("Signing failed")?;
        partial.signatures.extend(partial2.signatures);

        let bytes = serde_json::to_vec(&partial)?;

        // Accept either (or both) keys
        deserialize_and_verify(&vec1![pubkey.clone(), pubkey2.clone()], &bytes)?;
        deserialize_and_verify(&vec1![pubkey2.clone()], &bytes)?;
        deserialize_and_verify(&vec1![pubkey.clone()], &bytes)?;

        // Ignore irrelevant key
        deserialize_and_verify(
            &vec1![pubkey.clone(), pubkey2.clone(), invalid_pubkey.clone()],
            &bytes,
        )?;
        deserialize_and_verify(&vec1![pubkey2, invalid_pubkey.clone()], &bytes)?;
        deserialize_and_verify(&vec1![invalid_pubkey.clone(), pubkey], &bytes)?;

        // Using wrong public key fails
        deserialize_and_verify(&vec1![invalid_pubkey], &bytes).unwrap_err();

        Ok(())
    }

    #[cfg(unix)]
    fn seed_file(content: &str, mode: u32) -> tempfile::NamedTempFile {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        file
    }

    #[cfg(unix)]
    #[test]
    fn the_seed_file_derives_the_key_the_test_trust_pins() {
        let trust =
            MetadataTrust::parse(include_str!("../../test-trust"), UpdatePolicy::EitherForm)
                .unwrap();
        let file = seed_file(include_str!("../../test-composite-seed"), 0o600);

        let seed = read_seed_file(file.path()).unwrap();
        let key = composite_signer(Some(&seed), &trust, "--seed-file")
            .unwrap()
            .expect("the test trust pins the test seed's key");

        assert_eq!(
            key.public_key(),
            update_signing_key(&test_composite_seed())
                .unwrap()
                .public_key()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_seed_file_other_accounts_can_read_is_refused() {
        let file = seed_file(include_str!("../../test-composite-seed"), 0o644);

        let Err(error) = read_seed_file(file.path()) else {
            panic!("a readable seed file is refused");
        };

        assert!(format!("{error:#}").contains("readable by other accounts"));
    }

    #[cfg(unix)]
    #[test]
    fn a_malformed_seed_file_is_refused_without_repeating_it() {
        let content = format!("{}zz", "11".repeat(31));
        let file = seed_file(&content, 0o600);

        let Err(error) = read_seed_file(file.path()) else {
            panic!("a malformed seed is refused");
        };

        assert!(!format!("{error:#}").contains(&content[..16]));
    }
}

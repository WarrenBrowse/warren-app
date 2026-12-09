//! Deserializer and verifier of version metadata

use anyhow::Context;
use warrenguard_suite::signature::{JsonSetEntry, SignatureSet, Verification, evaluate};

use super::response::{PartialSignedResponse, Response, ResponseSignature, SignedResponse};
use super::trust::{MetadataTrust, UPDATE_METADATA_DOMAIN, UpdatePolicy, metadata_policy_row};

impl SignedResponse {
    /// Deserialize some bytes to JSON, and verify them, including signature and expiry.
    /// If successful, the deserialized data is returned.
    ///
    /// This uses the trust file of the channel this binary was compiled for.
    pub fn deserialize_and_verify(
        bytes: &[u8],
        min_metadata_version: usize,
    ) -> Result<Self, anyhow::Error> {
        Self::deserialize_and_verify_with_trust(
            &crate::defaults::TRUSTED_METADATA,
            bytes,
            min_metadata_version,
        )
    }

    /// Deserialize some bytes to JSON, and verify them, including signature and expiry.
    /// If successful, the deserialized data is returned.
    ///
    /// This is typically only used for testing. Prefer [deserialize_and_verify].
    pub(crate) fn deserialize_and_verify_with_trust(
        trust: &MetadataTrust,
        bytes: &[u8],
        min_metadata_version: usize,
    ) -> Result<Self, anyhow::Error> {
        Self::deserialize_and_verify_at_time(trust, bytes, chrono::Utc::now(), min_metadata_version)
    }

    /// Checks that `bytes` carry a valid signature by a trusted key, and nothing else: neither the
    /// expiry nor the version counter. For the release tooling, which carries a published
    /// manifest's history into the next one it signs and must accept a manifest that has lapsed.
    pub fn verify_signature(bytes: &[u8]) -> Result<(), anyhow::Error> {
        Self::verify_signature_with_trust(&crate::defaults::TRUSTED_METADATA, bytes)
    }

    pub fn verify_signature_with_trust(
        trust: &MetadataTrust,
        bytes: &[u8],
    ) -> Result<(), anyhow::Error> {
        deserialize_and_verify(trust, bytes).map(|_| ())
    }

    /// This method is used mostly for testing, and skips all verification.
    /// Own method to prevent accidental misuse.
    pub fn deserialize_insecure(bytes: &[u8]) -> Result<Self, anyhow::Error> {
        let partial_data: PartialSignedResponse =
            serde_json::from_slice(bytes).context("Invalid version JSON")?;
        let signed = serde_json::from_value(partial_data.signed)
            .context("Failed to deserialize response")?;
        Ok(Self {
            signatures: partial_data.signatures,
            signed,
        })
    }

    /// Deserialize some bytes to JSON, and verify them, including signature and expiry.
    /// If successful, the deserialized data is returned.
    ///
    /// This is typically only used for testing. Prefer [deserialize_and_verify].
    pub(crate) fn deserialize_and_verify_at_time(
        trust: &MetadataTrust,
        bytes: &[u8],
        current_time: chrono::DateTime<chrono::Utc>,
        min_metadata_version: usize,
    ) -> Result<Self, anyhow::Error> {
        // Deserialize and verify signature
        let partial_data = deserialize_and_verify(trust, bytes)?;

        // Deserialize the canonical JSON to structured representation
        let signed_response: Response = serde_json::from_value(partial_data.signed)
            .context("Failed to deserialize response")?;

        // Reject time if the data has expired
        if current_time >= signed_response.metadata_expiry {
            anyhow::bail!(
                "Version metadata has expired: valid until {}",
                signed_response.metadata_expiry
            );
        }

        // Reject data if the version counter is below `min_metadata_version`
        if signed_response.metadata_version < min_metadata_version {
            anyhow::bail!(
                "Version metadata is too old: {}, must be at least {}",
                signed_response.metadata_version,
                min_metadata_version,
            );
        }

        Ok(SignedResponse {
            signatures: partial_data.signatures,
            signed: signed_response,
        })
    }
}

/// Deserialize arbitrary JSON object with a signature attached.
/// WARNING: This only verifies the signature, not expiration.
///
/// On success, this returns verified data and signature
pub(super) fn deserialize_and_verify(
    trust: &MetadataTrust,
    bytes: &[u8],
) -> anyhow::Result<PartialSignedResponse> {
    let partial_data: PartialSignedResponse =
        serde_json::from_slice(bytes).context("Invalid version JSON")?;

    // Serialize to canonical json format
    let canon_data = json_canon::to_vec(&partial_data.signed)
        .context("Failed to serialize to canonical JSON")?;

    let legacy_holds = trust.policy() == UpdatePolicy::EitherForm
        && legacy_signature_holds(trust, &partial_data.signatures, &canon_data);
    if !legacy_holds {
        signature_set_holds(trust, &partial_data.signatures, &canon_data)?;
    }

    Ok(PartialSignedResponse {
        signatures: partial_data.signatures,
        // Deserialize again from canonicalized JSON in case something was lost
        signed: serde_json::from_slice(&canon_data)
            .context("Failed to deserialize canonical JSON")?,
    })
}

/// Whether a legacy entry by a pinned key verifies over the canonical bytes. Every such entry is
/// tried, so a stale entry listed first does not hide a valid one.
fn legacy_signature_holds(
    trust: &MetadataTrust,
    signatures: &[ResponseSignature],
    canon_data: &[u8],
) -> bool {
    signatures.iter().any(|entry| match entry {
        ResponseSignature::Ed25519 { keyid, sig } => {
            trust.legacy_keys().contains(keyid) && keyid.0.verify_strict(canon_data, &sig.0).is_ok()
        }
        ResponseSignature::Other { .. } => false,
    })
}

/// Reads every entry but the legacy ones as a signature set over the domain label then the
/// canonical bytes, and checks it meets the metadata row against the channel's anchor. A set
/// with an entry that does not parse is refused whole, as the vectors' reference refuses it.
fn signature_set_holds(
    trust: &MetadataTrust,
    signatures: &[ResponseSignature],
    canon_data: &[u8],
) -> anyhow::Result<()> {
    let entries: Vec<JsonSetEntry> = signatures.iter().filter_map(set_member).collect();
    let set = SignatureSet::from_json_entries(&entries)
        .map_err(|_| anyhow::anyhow!("The metadata's signature set is malformed"))?;
    let mut body = UPDATE_METADATA_DOMAIN.to_vec();
    body.extend_from_slice(canon_data);
    evaluate(
        trust.anchor_keys(),
        &metadata_policy_row(),
        &body,
        &set,
        Verification::Object,
    )
    .map_err(|refusal| anyhow::anyhow!("No signature by a trusted key ({refusal})"))
}

/// The key type of the legacy entries, the tag of [`ResponseSignature::Ed25519`].
const LEGACY_KEYTYPE: &str = "ed25519";

/// `entry` as a member of the signature set, or nothing for an entry of the legacy form. An entry
/// tagged with the legacy key type whose key or signature does not parse is deserialized as
/// [`ResponseSignature::Other`], yet it is still a legacy entry, one that cannot verify: it is
/// ignored like any legacy entry that fails, and never makes the set malformed.
fn set_member(entry: &ResponseSignature) -> Option<JsonSetEntry> {
    match entry {
        ResponseSignature::Other { keytype, .. } if keytype.as_deref() == Some(LEGACY_KEYTYPE) => {
            None
        }
        ResponseSignature::Other {
            keytype,
            keyid,
            sig,
        } => Some(JsonSetEntry {
            alg: keytype.clone(),
            key_id_hex: keyid.clone(),
            sig_hex: sig.clone(),
        }),
        ResponseSignature::Ed25519 { .. } => None,
    }
}

#[cfg(test)]
mod test {
    use std::str::FromStr;

    use warrenguard_suite::SigAlg;
    use warrenguard_suite::signature::{AnchorKey, KeyPurpose, PublicKey};

    use super::*;
    use crate::format::key::{Signature, VerifyingKey};

    fn legacy_test_key() -> VerifyingKey {
        VerifyingKey::from_hex(include_str!("../../test-pubkey").trim()).unwrap()
    }

    /// The legacy test key alone, as every client before the signature set pinned it.
    fn test_key() -> MetadataTrust {
        MetadataTrust::new(
            vec![legacy_test_key()],
            Vec::new(),
            UpdatePolicy::EitherForm,
        )
    }

    /// The test trust file: the legacy test key and the composite key of `test-composite-seed`.
    fn test_trust(policy: UpdatePolicy) -> MetadataTrust {
        MetadataTrust::parse(include_str!("../../test-trust"), policy).unwrap()
    }

    /// Signed by `update-testdata.sh` with both test keys.
    const HYBRID: &[u8] = include_bytes!("../../test-version-response-hybrid.json");

    fn without_legacy_entries(bytes: &[u8]) -> Vec<u8> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        value["signatures"].as_array_mut().unwrap().retain(|entry| {
            matches!(
                serde_json::from_value(entry.clone()),
                Ok(ResponseSignature::Other { .. })
            )
        });
        serde_json::to_vec(&value).unwrap()
    }

    fn verify_at_epoch(trust: &MetadataTrust, bytes: &[u8]) -> anyhow::Result<SignedResponse> {
        SignedResponse::deserialize_and_verify_at_time(
            trust,
            bytes,
            chrono::DateTime::UNIX_EPOCH,
            0,
        )
    }

    #[test]
    fn metadata_signed_by_the_legacy_key_alone_is_refused() {
        let legacy_only = include_bytes!("../../test-version-response.json");

        verify_at_epoch(&test_trust(UpdatePolicy::CompositeRequired), legacy_only)
            .expect_err("a channel that requires the composite refuses the legacy signature alone");
        verify_at_epoch(&test_trust(UpdatePolicy::EitherForm), legacy_only)
            .expect("the same metadata passes while either form is accepted");
    }

    #[test]
    fn metadata_with_the_composite_signature_verifies() {
        let required = test_trust(UpdatePolicy::CompositeRequired);

        verify_at_epoch(&required, HYBRID).expect("the hybrid metadata carries a valid set");
        verify_at_epoch(&required, &without_legacy_entries(HYBRID))
            .expect("the set alone is enough where it is required");
        let anchor_alone = MetadataTrust::new(
            Vec::new(),
            required.anchor_keys().to_vec(),
            UpdatePolicy::CompositeRequired,
        );
        verify_at_epoch(&anchor_alone, HYBRID).expect("no legacy pin is needed for the set");
    }

    /// What an installed client does: it pins the legacy key alone and ignores the set entry.
    #[test]
    fn a_client_pinning_only_the_legacy_key_accepts_hybrid_metadata() {
        verify_at_epoch(&test_key(), HYBRID).expect("the legacy entry of hybrid metadata verifies");
    }

    #[test]
    fn a_composite_signature_by_a_key_outside_the_anchor_is_refused() {
        let stranger_seed = warrenguard_suite::signature::HolderSeed::from_bytes([7; 32]);
        let stranger = warrenguard_suite::signature::SigningKey::derive(
            &stranger_seed,
            warrenguard_suite::signature::KeyClass::new("update_signer").unwrap(),
            SigAlg::ANCHOR,
            KeyPurpose::Objects,
        )
        .unwrap();
        let trust = MetadataTrust::new(
            Vec::new(),
            vec![AnchorKey {
                key: stranger.public_key().clone(),
                purpose: KeyPurpose::Objects,
            }],
            UpdatePolicy::CompositeRequired,
        );

        verify_at_epoch(&trust, HYBRID).expect_err("the set is by a key this anchor does not pin");
    }

    /// An entry tagged with the legacy key type whose key or signature does not parse can never
    /// verify, so it is ignored like any legacy entry that fails: it is never read as a member of
    /// the signature set, where it would make the whole set malformed and refuse metadata whose
    /// composite signature holds.
    #[test]
    fn a_malformed_legacy_entry_is_ignored_and_never_read_as_a_set_member() {
        let legacy_entry =
            &serde_json::from_slice::<serde_json::Value>(HYBRID).unwrap()["signatures"][0];
        assert!(matches!(
            serde_json::from_value(legacy_entry.clone()),
            Ok(ResponseSignature::Ed25519 { .. })
        ));
        assert_eq!(
            legacy_entry["keytype"], LEGACY_KEYTYPE,
            "the constant names the tag of the legacy variant"
        );

        for malformed in [
            serde_json::json!({ "keytype": "ed25519", "keyid": "not a key", "sig": "00" }),
            serde_json::json!({
                "keytype": "ed25519",
                "keyid": include_str!("../../test-pubkey").trim(),
                "sig": "not a signature",
            }),
        ] {
            let mut value: serde_json::Value = serde_json::from_slice(HYBRID).unwrap();
            value["signatures"]
                .as_array_mut()
                .unwrap()
                .insert(0, malformed.clone());
            let with_malformed = serde_json::to_vec(&value).unwrap();

            for policy in [UpdatePolicy::CompositeRequired, UpdatePolicy::EitherForm] {
                verify_at_epoch(&test_trust(policy), &with_malformed).unwrap_or_else(|error| {
                    panic!("{malformed} beside a valid set is ignored under {policy:?}: {error:#}")
                });
            }

            let mut alone: serde_json::Value = serde_json::from_slice(HYBRID).unwrap();
            alone["signatures"] = serde_json::json!([malformed]);
            verify_at_epoch(
                &test_trust(UpdatePolicy::EitherForm),
                &serde_json::to_vec(&alone).unwrap(),
            )
            .expect_err("an entry that cannot verify signs nothing");
        }
    }

    #[test]
    fn a_hybrid_entry_keeps_its_key_type_through_a_rewrite() {
        let parsed = SignedResponse::deserialize_insecure(HYBRID).unwrap();
        let rewritten = serde_json::to_vec(&parsed).unwrap();

        verify_at_epoch(&test_trust(UpdatePolicy::CompositeRequired), &rewritten)
            .expect("a re-serialized set still verifies");
    }

    /// Replays `vectors/update_metadata_hybrid.json`: each case's verdict under both policies.
    #[test]
    fn update_metadata_hybrid_vectors_replay() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vectors/update_metadata_hybrid.json"
        );
        let raw = std::fs::read_to_string(path).unwrap_or_else(|err| {
            panic!("read {path}: {err} (run `git submodule update --init vectors`)")
        });
        let vector: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(vector["schema"], "update_metadata_hybrid/v1");
        assert_eq!(
            hex::encode(UPDATE_METADATA_DOMAIN),
            vector["domain_hex"].as_str().unwrap()
        );

        let legacy: Vec<VerifyingKey> = vector["legacy_pins_hex"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pin| VerifyingKey::from_hex(pin.as_str().unwrap()).unwrap())
            .collect();
        let anchor: Vec<AnchorKey> = vector["anchor"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| {
                assert_eq!(key["purpose"], "objects");
                let alg = SigAlg::from_text_id(key["alg"].as_str().unwrap()).unwrap();
                let bytes = hex::decode(key["public_key_hex"].as_str().unwrap()).unwrap();
                AnchorKey {
                    key: PublicKey::decode(alg, &bytes).unwrap(),
                    purpose: KeyPurpose::Objects,
                }
            })
            .collect();

        let cases = vector["cases"].as_array().unwrap();
        assert!(cases.len() >= 9, "the corpus shrank to {}", cases.len());
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let bytes = case["metadata_json"].as_str().unwrap().as_bytes();
            for (policy, field) in [
                (UpdatePolicy::EitherForm, "either"),
                (UpdatePolicy::CompositeRequired, "composite_required"),
            ] {
                let trust = MetadataTrust::new(legacy.clone(), anchor.clone(), policy);
                let verdict = match SignedResponse::verify_signature_with_trust(&trust, bytes) {
                    Ok(()) => "accept",
                    Err(_) => "refuse",
                };
                assert_eq!(
                    verdict,
                    case[field].as_str().unwrap(),
                    "{name} under {field}"
                );
            }
        }
    }

    #[test]
    fn a_lapsed_manifest_still_has_a_valid_signature() {
        let lapsed = include_bytes!("../../test-version-response.json");

        SignedResponse::verify_signature_with_trust(&test_key(), lapsed)
            .expect("the signature holds whatever the expiry");
    }

    #[test]
    fn a_manifest_edited_after_signing_is_refused() {
        let signed =
            std::str::from_utf8(include_bytes!("../../test-version-response.json")).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(signed).unwrap();
        value["signed"]["metadata_version"] = serde_json::json!(999_999);
        let tampered = serde_json::to_vec(&value).unwrap();

        SignedResponse::verify_signature_with_trust(&test_key(), &tampered)
            .expect_err("an edited manifest is refused");
    }

    #[test]
    fn a_manifest_signed_by_an_untrusted_key_is_refused() {
        SignedResponse::verify_signature(include_bytes!("../../test-version-response.json"))
            .expect_err("only the trusted keys sign a manifest the release tooling accepts");
    }

    /// Test that a valid signed version response is successfully deserialized and verified
    #[test]
    fn test_response_deserialization_and_verification() {
        SignedResponse::deserialize_and_verify_at_time(
            &test_key(),
            include_bytes!("../../test-version-response.json"),
            // It's 1970 again
            chrono::DateTime::UNIX_EPOCH,
            // Accept any version
            0,
        )
        .expect("expected valid signed version metadata");

        // Reject expired data
        SignedResponse::deserialize_and_verify_at_time(
            &test_key(),
            include_bytes!("../../test-version-response.json"),
            // In the year 3000
            chrono::DateTime::from_str("3000-01-01T00:00:00Z").unwrap(),
            // Accept any version
            0,
        )
        .expect_err("expected expired version metadata");

        // Reject expired version number
        SignedResponse::deserialize_and_verify_at_time(
            &test_key(),
            include_bytes!("../../test-version-response.json"),
            chrono::DateTime::UNIX_EPOCH,
            usize::MAX,
        )
        .expect_err("expected rejected version number");
    }

    /// Test that invalid key types deserialized to "other"
    #[test]
    fn test_response_unknown_keytypes() {
        //let secret = "F6631A59EBBF8AADEAC64CC30A08A83FC7283F39DE53B7F1BFBA6BE52663DC94";
        let pubkey = "8F735E412015D8976079E5FA0E090100A43A34937CCFC3A2341219E30291DD39";
        let fakesig = "08954286A9284718B83CAADA5DF8A9A9DF0CE569F8EFF669D8C2A2E5945C809C465C38168E2F6018461DD8801DBFC74126A2ED9102F99A49F6DD54722C9B3605";
        let value = serde_json::json!({
            "signatures": [
                {
                    "keytype": "ed25519",
                    "keyid": pubkey,
                    "sig": fakesig,
                },
                {
                    "keytype": "new shiny key",
                    "keyid": "test 1",
                    "sig": "test 2",
                }
            ],
            "signed": {
                "metadata_expiry": "3000-01-01T00:00:00Z",
                "metadata_version": 0,
                "releases": []
            }
        });

        let bytes = serde_json::to_vec(&value).expect("serialize should succeed");

        let response =
            SignedResponse::deserialize_insecure(&bytes).expect("deserialization failed");

        let expected_key = VerifyingKey::from_hex(pubkey).unwrap();
        let expected_sig = Signature::from_hex(fakesig).unwrap();

        // Ed25519 key
        assert!(
            matches!(&response.signatures[0], ResponseSignature::Ed25519 { keyid, sig } if keyid == &expected_key && sig == &expected_sig),
            "unexpected response sig: {:?}",
            response.signatures[0]
        );

        // Unrecognized key type
        assert!(
            matches!(&response.signatures[1], ResponseSignature::Other { keytype, keyid, sig } if keytype.as_deref() == Some("new shiny key") && keyid == "test 1" && sig == "test 2"),
            "expected unrecognized key: {:?}",
            response.signatures[1]
        );
    }
}

//! The keys and the rule a channel's clients verify update metadata with.
//!
//! Metadata carries the frozen legacy signature, which every installed client
//! checks, and a signature set over the same canonical bytes behind a domain
//! label. A channel's trust file pins keys of both kinds, one per line as
//! `<suite text id> <public key hex>`, and its [`UpdatePolicy`] says which of
//! the two a client of that channel requires.

use anyhow::{Context, bail};
use warrenguard_suite::signature::{AnchorKey, KeyPurpose, PublicKey};
use warrenguard_suite::{PolicyRow, SigAlg, SigPolicy};

use super::key::VerifyingKey;

/// Put before the canonical `signed` bytes when the signature set signs
/// them, so a set over update metadata never verifies as another document.
pub const UPDATE_METADATA_DOMAIN: &[u8] = b"warren/app-update-metadata/v1\n";

/// The signatures a client of a channel requires on its update metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePolicy {
    /// A valid legacy signature by a pinned key, or a signature set the
    /// channel's anchor covers. A release that verifies both ships before the
    /// pipeline signs with the composite key, so metadata signed either way
    /// installs on it.
    EitherForm,
    /// The signature set alone. Switched on only once the channel's clients
    /// have installed updates whose composite signature verified, since a
    /// client that requires it can no longer be rolled back by metadata.
    CompositeRequired,
}

/// What a channel's clients verify its update metadata with.
#[derive(Debug, Clone, PartialEq)]
pub struct MetadataTrust {
    legacy: Vec<VerifyingKey>,
    anchor: Vec<AnchorKey>,
    policy: UpdatePolicy,
}

impl MetadataTrust {
    pub fn new(legacy: Vec<VerifyingKey>, anchor: Vec<AnchorKey>, policy: UpdatePolicy) -> Self {
        Self {
            legacy,
            anchor,
            policy,
        }
    }

    /// Reads a trust file: `#` comments, blank lines, and one key per line as
    /// `<suite text id> <public key hex>`. A line of the frozen formats' suite
    /// pins a legacy key; a line of another registered suite pins an anchor
    /// key; a suite this build does not register is skipped, since it can
    /// verify nothing with it. A file that leaves `policy` with no key to
    /// verify by is refused.
    pub fn parse(text: &str, policy: UpdatePolicy) -> anyhow::Result<Self> {
        let mut legacy = Vec::new();
        let mut anchor = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_whitespace();
            let (Some(suite), Some(key_hex), None) = (fields.next(), fields.next(), fields.next())
            else {
                bail!("trust file line {number} is not `<suite> <public key hex>`");
            };
            let Ok(alg) = SigAlg::from_text_id(suite) else {
                continue;
            };
            if alg == SigAlg::FROZEN_FORMATS {
                legacy.push(
                    VerifyingKey::from_hex(key_hex)
                        .with_context(|| format!("trust file line {number}"))?,
                );
            } else {
                let bytes = hex::decode(key_hex)
                    .with_context(|| format!("trust file line {number} is not hex"))?;
                let key = PublicKey::decode(alg, &bytes).with_context(|| {
                    format!("trust file line {number} holds a key its suite refuses")
                })?;
                anchor.push(AnchorKey {
                    key,
                    purpose: KeyPurpose::Objects,
                });
            }
        }
        let trust = Self::new(legacy, anchor, policy);
        if !trust.can_verify() {
            bail!("the trust file pins no key its policy verifies with");
        }
        Ok(trust)
    }

    /// Whether some metadata could pass: a set needs an anchor key, and the
    /// legacy path a pinned key under [`UpdatePolicy::EitherForm`].
    fn can_verify(&self) -> bool {
        !self.anchor.is_empty()
            || (self.policy == UpdatePolicy::EitherForm && !self.legacy.is_empty())
    }

    /// The pinned legacy keys.
    pub fn legacy_keys(&self) -> &[VerifyingKey] {
        &self.legacy
    }

    /// The anchor keys a signature set is checked against.
    pub fn anchor_keys(&self) -> &[AnchorKey] {
        &self.anchor
    }

    pub fn policy(&self) -> UpdatePolicy {
        self.policy
    }

    /// Whether the anchor pins `key`.
    pub fn anchors(&self, key: &PublicKey) -> bool {
        self.anchor.iter().any(|pinned| &pinned.key == key)
    }
}

/// The row a metadata signature set is verified under: the hybrid policy, the
/// anchor suite offered and accepted.
pub fn metadata_policy_row() -> PolicyRow {
    PolicyRow::new(
        SigPolicy::Hybrid,
        vec![SigAlg::ANCHOR],
        vec![SigAlg::ANCHOR],
        Vec::new(),
    )
    .expect("a hybrid row that offers what it accepts is valid")
}

//! Port-forwarding entitlements for the Android
//! tunnel. The mint itself is `warren_standing::entitlements`, shared with the
//! desktop daemon and iOS; this module only wires it to the Android wallet,
//! transport and standing.
//!
//! Android runs the single preferred-port model, so its one rule draws slot 0.

pub(crate) use warren_standing::entitlements::{RuleCredential, await_first_credential};

#[cfg(all(target_os = "android", feature = "tunnel"))]
pub(crate) use android::provider_for;

#[cfg(all(target_os = "android", feature = "tunnel"))]
mod android {
    use std::sync::{Arc, OnceLock};

    use warren_api::{BlindingKey, WarrenApiClient};
    use warren_identity::WarrenIdentity;
    use warren_standing::entitlements::EntitlementMint;

    use super::RuleCredential;
    use crate::protected_transport::ProtectedTransport;

    /// Android runs the single preferred-port model (one rule, one forwarded
    /// port), so every session draws the first slot of the batch. The desktop
    /// multi-rule editor is what makes slot assignment dynamic there.
    const ANDROID_RULE_SLOT: usize = 0;

    /// Process-lived mint registry: survives connect/disconnect cycles so the
    /// refresh cadence stays decoupled from session timing, and so a redial
    /// re-presents the credential the exit already spent for this port. The
    /// transport is the VpnService-protected one, for the same reason as the
    /// token mint: an unprotected socket loses the tunnel bring-up race.
    static MINT: OnceLock<EntitlementMint<ProtectedTransport>> = OnceLock::new();

    fn now_unix_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// The entitlement of the Android rule for the wallet of `wallet_seed`
    /// against the compiled product API, minting the batches `blinding` (the
    /// wallet's [`BlindingKey::port_entitlement`] key) derives. The minting
    /// identity is built from the SAME seed the tunnel handshake key derives
    /// from, so the minting wallet is bit-for-bit the subscribed wallet and
    /// logs in under authentication `/v2` ([`crate::api_auth`]).
    pub(crate) fn provider_for(
        wallet_seed: &warren_standing::api_auth::WalletSeed,
        blinding: BlindingKey,
    ) -> RuleCredential {
        let mint = MINT.get_or_init(|| {
            let mint = EntitlementMint::new(Arc::new(now_unix_secs))
                .with_ban_sink(Arc::new(|wallet, error| {
                    crate::standing::store().on_refresh_error(wallet, error, now_unix_secs())
                }))
                .with_revocation_sink(Arc::new(|_, id, verified| {
                    crate::devices::registry().on_revoked_device(id, verified);
                }));
            match crate::devices::registry().device() {
                Some(device) => mint.with_device(device.clone()),
                None => mint,
            }
        });
        let wallet_pubkey = warren_identity::derive_node_key(wallet_seed)
            .verifying_key()
            .to_bytes();
        mint.rule_credential(wallet_pubkey, ANDROID_RULE_SLOT, blinding, move || {
            crate::api_auth::authenticated(WarrenApiClient::new(
                crate::product::PRODUCT_API_URL.to_owned(),
                WarrenIdentity::from_seed(wallet_seed),
                ProtectedTransport::new(),
            ))
        })
    }
}

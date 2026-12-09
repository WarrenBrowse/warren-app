//! Long-lived v7 anonymous-token minting for the iOS tunnel (Privacy Pass),
//! the Network-Extension twin of the desktop/Android daemon's
//! `warren_token_provider`.
//!
//! Holds one [`warren_api::TokenManager`] per wallet (process-lived, keyed by
//! the wallet public key), spawns a background refresh task the first time a
//! wallet is seen (mint the current epoch + prefetch horizon on a coarse timer,
//! never at connect), and hands the supervisor a provider closure.
//!
//! The identity is built from the SAME wallet seed the tunnel derives its
//! handshake key from ([`WarrenIdentity::from_seed`]), so the minting wallet
//! is bit-for-bit the subscribed wallet and holds the account keys its
//! authentication `/v2` login signs with, and the batch is blinded from that
//! seed, so every client of the wallet holds the same tokens. An exit leases each serial to one live session in the whole fleet:
//! every dial is handed the whole current-epoch batch and the engine walks it,
//! redialling with the next token when the exit refuses one. Nothing is
//! consumed. v7 is the only admission; with no token this epoch the provider
//! returns an empty stack and the tokens-only main session does not come up.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use warren_api::reqwest_transport::ReqwestTransport;
use warren_api::{BlindingKey, TokenManager, WarrenApiClient};
use warren_identity::WarrenIdentity;
use warrenguard_transport::supervisor::SessionTokenProvider;
use warrenguard_wire::SessionToken;

/// warren-api base, matching `warren_account_ffi`'s subscription/issuance host.
const WARREN_API_URL: &str = warren_product_env::API_URL;

type Manager = TokenManager<ReqwestTransport>;

/// A wallet's public key, and the device its manager asks as.
type WalletKey = ([u8; 32], Option<warren_api::DeviceId>);

/// One manager per wallet and device, reused across reconnects so its RAM
/// token store and once-per-epoch issuance bookkeeping survive between
/// sessions. A wallet logged in again after its device was revoked asks as a
/// new device, with a new manager.
static MANAGERS: OnceLock<Mutex<HashMap<WalletKey, Arc<Manager>>>> = OnceLock::new();

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn spawn_refresh(
    manager: Arc<Manager>,
    device_id: Option<warren_api::DeviceId>,
    wallet_pubkey: [u8; 32],
) {
    // On the process runtime: `provider_for` runs on a tunnel's own runtime,
    // which `warren_tunnel_stop` shuts down, and the manager outlives it in
    // `MANAGERS`, so a refresh spawned there would die with the first tunnel
    // and never be started again. The next session in the same extension
    // process would then learn of no ban and top up no token.
    let refresh = async move {
        // First tick fires immediately (top up before the first connect), then
        // every 10 min. The manager mints only epochs it has not minted yet.
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            let now = now_unix_secs();
            let refreshed = manager.refresh(now).await;
            let devices = crate::warren_devices_ffi::registry();
            if warren_standing::device::settle_round(&manager, devices.device()) {
                // The registry revoked this device: the manager is never
                // served again, and a running tunnel ends on the news when it
                // is the device the install asks as now.
                tracing::info!(
                    "Warren: a device of this install was revoked; its token refresh stops"
                );
                if let Some(id) = device_id {
                    devices.on_revoked_device(id, manager.device_revocation_verified());
                }
                return;
            }
            if let Err(warren_api::TokenClientError::Api(
                error @ warren_api::ClientError::AccountClosed,
            )) = &refreshed
            {
                // Terminal: the record stops every later client of the wallet.
                warren_standing::api_auth::closed_accounts().note(&wallet_pubkey, error);
                tracing::info!(
                    "Warren v7 token refresh stopped: the account moved to another phrase"
                );
                return;
            }
            if let Err(e) = refreshed {
                // The issuer refuses a banned wallet:
                // that goes to the standing, which blocks the tunnel before an
                // exit is dialed. A v7 client never presents its wallet to an
                // exit, so this is how it learns of the ban at all.
                if crate::warren_standing_ffi::tunnel_store().on_refresh_error(
                    &wallet_pubkey,
                    &e,
                    now,
                ) {
                    tracing::warn!("Warren v7 token refresh refused: the account is banned");
                } else {
                    tracing::warn!(error = %e, "Warren v7 token refresh failed (keeping existing tokens)");
                }
            }
        }
    };
    match crate::warren_ios_runtime() {
        Ok(runtime) => {
            runtime.spawn(refresh);
        }
        Err(_) => {
            tokio::spawn(refresh);
        }
    }
}

/// The v7 token provider for the wallet of `wallet_seed`, whose session
/// blinding key is `blinding`. Builds (and starts refreshing) a manager the
/// first time a wallet is seen; reuses it after. The returned closure hands
/// each dial the current batch, at most what one setup request may carry, and
/// never mints.
///
/// The manager's identity is built from the seed, so it carries the
/// account keys authentication `/v2` signs its login with: a wallet that
/// registered its key set is refused its wallet signature alone.
///
/// `rotation_dir` keeps where this install's sessions start in each batch
/// across extension processes ([`warren_standing::token_rotation`]): without
/// it a new process leads with another serial and the exit takes it for a
/// stranger, which costs it its inner address and its forwarded ports.
pub(crate) fn provider_for(
    wallet_seed: &warren_standing::api_auth::WalletSeed,
    blinding: BlindingKey,
    rotation_dir: Option<&std::path::Path>,
) -> SessionTokenProvider {
    let pubkey = warren_standing::api_auth::wallet_of(wallet_seed);
    // A record that names another wallet is erased: the user signed in with
    // another phrase.
    let closed = warren_standing::api_auth::closed_accounts();
    closed.signed_in(&pubkey);
    if closed.is_closed(&pubkey) {
        // The account moved to another phrase: no client logs in again, and
        // the tokens-only session does not come up.
        tracing::info!("Warren v7 tokens: the account moved to another phrase, none asked");
        return Arc::new(Vec::new);
    }
    let device = crate::warren_devices_ffi::registry().device();
    let device_id = device.map(|device| device.identity().device_id);

    let map = MANAGERS.get_or_init(|| Mutex::new(HashMap::new()));
    let manager = {
        let mut guard = map.lock().expect("token manager map poisoned");
        guard
            .entry((pubkey, device_id))
            .or_insert_with(|| {
                let client = crate::warren_api_auth::authenticated(WarrenApiClient::new(
                    WARREN_API_URL.to_owned(),
                    WarrenIdentity::from_seed(wallet_seed),
                    ReqwestTransport::new(),
                ));
                let manager = Arc::new(warren_standing::device::with_install_device(
                    warren_standing::token_rotation::with_install_rotation(
                        TokenManager::new(Arc::new(client), blinding),
                        rotation_dir,
                    ),
                    device,
                ));
                spawn_refresh(manager.clone(), device_id, pubkey);
                manager
            })
            .clone()
    };

    Arc::new(move || {
        manager
            .session_stack(now_unix_secs())
            .into_iter()
            .take(warrenguard_wire::MAX_SESSION_TOKENS)
            .map(SessionToken)
            .collect()
    })
}

//! Long-lived v7 anonymous-token minting for the iOS tunnel (Privacy Pass),
//! the Network-Extension twin of the desktop/Android daemon's
//! `warren_token_provider`.
//!
//! Holds one [`warren_api::TokenManager`] per wallet (process-lived, keyed by
//! the wallet public key), spawns a background refresh task the first time a
//! wallet is seen (mint the current epoch + prefetch horizon on a coarse timer,
//! a failed round retried sooner), and hands the supervisor a provider closure.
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

use std::sync::Arc;

use tokio::sync::watch;
use tokio::task::AbortHandle;
use warren_api::reqwest_transport::ReqwestTransport;
use warren_api::{BlindingKey, TokenManager, WarrenApiClient};
use warren_app_routes::Credentials;
use warren_app_routes::tokens::{announce_refresh, refresh_announcing_mints};
use warren_identity::WarrenIdentity;
use warren_standing::refresh::{CurrentWallet, Round, refresh_forever};
use warrenguard_transport::supervisor::SessionTokenProvider;
use warrenguard_wire::SessionToken;

/// warren-api base, matching `warren_account_ffi`'s subscription/issuance host.
const WARREN_API_URL: &str = warren_product_env::API_URL;

type Manager = TokenManager<ReqwestTransport>;

/// The public key a wallet is known by.
type WalletPubkey = [u8; warren_contract::pf_attribution::ACCOUNT_PUBKEY_LEN];

/// A wallet's public key, and the device its manager asks as.
type WalletKey = (WalletPubkey, Option<warren_api::DeviceId>);

/// A wallet's manager, and the announcement of each of its refresh rounds.
#[derive(Clone)]
struct Wallet {
    manager: Arc<Manager>,
    credentials: watch::Sender<Credentials>,
}

/// The manager of the wallet and device in use, reused across reconnects so
/// its RAM token store and once-per-epoch issuance bookkeeping survive between
/// sessions. A wallet logged in again after its device was revoked asks as a
/// new device, with a new manager.
static CURRENT: CurrentWallet<WalletKey, Wallet> = CurrentWallet::new();

/// What a tunnel's main session is admitted with.
pub(crate) struct SessionTokens {
    /// Hands each dial the current batch and never mints.
    pub(crate) provider: SessionTokenProvider,
    /// Whether this epoch's tokens are at hand. The first tunnel of an
    /// extension process waits a moment for them before it dials
    /// ([`warren_app_routes::main_anchor::first_refresh`]), as the desktop and
    /// Android tunnels do: a dial with no token fails and costs a redial.
    pub(crate) credentials: watch::Receiver<Credentials>,
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn spawn_refresh(
    wallet: Wallet,
    device_id: Option<warren_api::DeviceId>,
    wallet_pubkey: WalletPubkey,
) -> AbortHandle {
    let Wallet {
        manager,
        credentials,
    } = wallet;
    let refresh = refresh_forever(
        move || {
            let manager = Arc::clone(&manager);
            let credentials = credentials.clone();
            async move {
                // The manager mints only epochs it has not minted yet.
                let refreshed =
                    refresh_announcing_mints(&manager, &credentials, &now_unix_secs).await;
                let round = settle(&manager, &refreshed, device_id, &wallet_pubkey);
                announce_refresh(&credentials, &manager, now_unix_secs());
                round
            }
        },
        // No offline-to-online edge reaches this loop, and the extension's
        // own sockets never ride its tunnel, so no route change of its own
        // gives a lost round another chance.
        None,
    );
    // On the process runtime: `provider_for` runs on a tunnel's own runtime,
    // which `warren_tunnel_stop` shuts down, and the manager outlives it in
    // `CURRENT`, so a refresh spawned there would die with the first tunnel
    // and never be started again. The next session in the same extension
    // process would then learn of no ban and top up no token.
    match crate::warren_ios_runtime() {
        Ok(runtime) => runtime.spawn(refresh),
        Err(_) => tokio::spawn(refresh),
    }
    .abort_handle()
}

/// Sends what a refresh round learned where it belongs, and says how the round
/// ended.
fn settle(
    manager: &Manager,
    refreshed: &Result<(), warren_api::TokenClientError>,
    device_id: Option<warren_api::DeviceId>,
    wallet_pubkey: &WalletPubkey,
) -> Round {
    let devices = crate::warren_devices_ffi::registry();
    if warren_standing::device::settle_round(manager, devices.device()) {
        // The registry revoked this device: the manager is never served again,
        // and a running tunnel ends on the news when it is the device the
        // install asks as now.
        tracing::info!("Warren: a device of this install was revoked; its token refresh stops");
        if let Some(id) = device_id {
            devices.on_revoked_device(id, manager.device_revocation_verified());
        }
        return Round::Over;
    }
    let Err(error) = refreshed else {
        return Round::Answered;
    };
    if let warren_api::TokenClientError::Api(closed @ warren_api::ClientError::AccountClosed) =
        error
    {
        // Terminal: the record stops every later client of the wallet.
        warren_standing::api_auth::closed_accounts().note(wallet_pubkey, closed);
        tracing::info!("Warren v7 token refresh stopped: the account moved to another phrase");
        return Round::Over;
    }
    // The issuer refuses a banned wallet: that goes to the standing, which
    // blocks the tunnel before an exit is dialed. A v7 client never presents
    // its wallet to an exit, so this is how it learns of the ban at all.
    if crate::warren_standing_ffi::tunnel_store().on_refresh_error(
        wallet_pubkey,
        error,
        now_unix_secs(),
    ) {
        tracing::warn!("Warren v7 token refresh refused: the account is banned");
        return Round::Answered;
    }
    tracing::warn!(%error, "Warren v7 token refresh failed (keeping existing tokens)");
    Round::lost_to(error)
}

/// The v7 tokens for the wallet of `wallet_seed`, whose session blinding key
/// is `blinding`. Builds (and starts refreshing) a manager the first time a
/// wallet is seen; reuses it after. The provider hands each dial the current
/// batch, at most what one setup request may carry, and never mints.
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
) -> SessionTokens {
    let pubkey = warren_standing::api_auth::wallet_of(wallet_seed);
    // A record that names another wallet is erased: the user signed in with
    // another phrase.
    let closed = warren_standing::api_auth::closed_accounts();
    closed.signed_in(&pubkey);
    if closed.is_closed(&pubkey) {
        // The account moved to another phrase: no client logs in again, and
        // the tokens-only session does not come up. The announcement's sender
        // is already gone, so the tunnel does not wait for tokens either.
        tracing::info!("Warren v7 tokens: the account moved to another phrase, none asked");
        return SessionTokens {
            provider: Arc::new(Vec::new),
            credentials: watch::channel(Credentials::default()).1,
        };
    }
    let device = crate::warren_devices_ffi::registry().device();
    let device_id = device.map(|device| device.identity().device_id);

    let Wallet {
        manager,
        credentials,
    } = CURRENT.get_or_start((pubkey, device_id), || {
        let client = crate::warren_api_auth::authenticated(WarrenApiClient::new(
            WARREN_API_URL.to_owned(),
            WarrenIdentity::from_seed(wallet_seed),
            ReqwestTransport::new(),
        ));
        let wallet = Wallet {
            manager: Arc::new(warren_standing::device::with_install_device(
                warren_standing::token_rotation::with_install_rotation(
                    TokenManager::new(Arc::new(client), blinding),
                    rotation_dir,
                ),
                device,
            )),
            credentials: watch::Sender::new(Credentials::default()),
        };
        let refresh = spawn_refresh(wallet.clone(), device_id, pubkey);
        (wallet, refresh)
    });

    SessionTokens {
        provider: Arc::new(move || {
            manager
                .session_stack(now_unix_secs())
                .into_iter()
                .take(warrenguard_wire::MAX_SESSION_TOKENS)
                .map(SessionToken)
                .collect()
        }),
        credentials: credentials.subscribe(),
    }
}

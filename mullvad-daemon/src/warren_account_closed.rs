//! The API's word that the account moved to another recovery phrase (HTTP
//! 401 `{"error":"account_closed"}`). The record of closed wallets is the
//! process's one ([`warren_standing::api_auth::closed_accounts`]), shared
//! with the mobile clients; this module notes the daemon's answers in it and
//! tells the daemon, which disconnects, logs the wallet out of this device
//! and has the login screen say why.

use tokio::sync::watch;
use warren_api::ClientError;
use warren_standing::api_auth::{WalletKey, closed_accounts};

use crate::warren_sdk_client::{SharedWarrenSeed, sentinel_seed};

/// Told of every `account_closed` answer.
pub(crate) fn subscribe() -> watch::Receiver<u64> {
    closed_accounts().subscribe()
}

/// The public key of the wallet `seed` holds, `None` while the logged-out
/// sentinel stands in for one.
#[must_use]
pub(crate) fn wallet_of(seed: &SharedWarrenSeed) -> Option<WalletKey> {
    let guard = seed.read().expect("warren seed RwLock poisoned");
    (**guard != *sentinel_seed()).then(|| warren_standing::api_auth::wallet_of(&guard))
}

/// Whether the wallet `seed` holds is recorded closed.
#[must_use]
pub(crate) fn is_closed(seed: &SharedWarrenSeed) -> bool {
    wallet_of(seed).is_some_and(|wallet| closed_accounts().is_closed(&wallet))
}

/// `result` of an authenticated call made as `wallet`, noted like
/// [`crate::warren_update_required::noted`], and the wallet recorded closed
/// when the API answered `account_closed`. The logged-out sentinel (`None`)
/// is never recorded.
pub(crate) fn noted_as<T>(
    wallet: Option<WalletKey>,
    result: Result<T, ClientError>,
) -> Result<T, ClientError> {
    match wallet {
        Some(wallet) => warren_standing::api_auth::noted_for(&wallet, result),
        None => crate::warren_update_required::noted(result),
    }
}

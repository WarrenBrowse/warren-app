//! How every iOS client of a wallet authenticates to warren-api: the
//! process's one server clock, authentication `/v2` as this install (its
//! version and device, once [`crate::warren_devices_ffi`] is configured),
//! and one kept client per wallet for the calls the app makes one at a time
//! (`warren_standing::api_auth`). A client built per call would derive the
//! account keys and log in again on every call.

use std::sync::Arc;

use warren_api::reqwest_transport::ReqwestTransport;
use warren_api::{HttpTransport, WarrenApiClient};
use warren_standing::api_auth::{WalletClients, for_install};

/// `client`, stamped with the process's server clock and authenticating
/// under `/v2` as this install.
pub(crate) fn authenticated<T: HttpTransport>(client: WarrenApiClient<T>) -> WarrenApiClient<T> {
    for_install(
        warren_standing::server_clock::attach(client),
        crate::warren_devices_ffi::registry().device(),
        "",
    )
}

/// The kept client of `seed`'s wallet against warren-api.
pub(crate) fn wallet_client(
    seed: &warren_standing::api_auth::WalletSeed,
) -> Arc<WarrenApiClient<ReqwestTransport>> {
    static CLIENTS: WalletClients<ReqwestTransport> = WalletClients::new();
    CLIENTS.get(warren_product_env::API_URL, seed, |identity| {
        authenticated(WarrenApiClient::new(
            warren_product_env::API_URL.to_owned(),
            identity,
            ReqwestTransport::new(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wallet_keeps_one_client() {
        let first = wallet_client(&[0x21; 32]);

        assert!(Arc::ptr_eq(&first, &wallet_client(&[0x21; 32])));
        assert!(!Arc::ptr_eq(&first, &wallet_client(&[0x22; 32])));
    }
}

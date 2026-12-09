//! How every Android client of a wallet authenticates to warren-api: the
//! process's one server clock, and authentication `/v2` as this install,
//! its version and its device (`warren_standing::api_auth`). The calls the
//! app makes one at a time take the kept client of their wallet
//! ([`WalletClients`], [`wallet_client`]), so the account keys are derived
//! and the session granted once, not on every call.

use std::sync::Arc;

use warren_api::{HttpTransport, WarrenApiClient};
pub(crate) use warren_standing::api_auth::WalletClients;
use warren_standing::api_auth::for_install;

/// `client`, stamped with the process's server clock and authenticating
/// under `/v2` as this install.
pub(crate) fn authenticated<T: HttpTransport>(client: WarrenApiClient<T>) -> WarrenApiClient<T> {
    #[cfg(any(test, feature = "tunnel"))]
    let device = crate::devices::registry().device();
    #[cfg(not(any(test, feature = "tunnel")))]
    let device = None;
    for_install(
        warren_standing::server_clock::attach(client),
        device,
        mullvad_version::VERSION,
    )
}

/// The kept client of the wallet of `mnemonic` at `api_base` in `clients`,
/// built [`authenticated`] over `transport` the first time the wallet is
/// seen. The seed lives only for the call.
pub(crate) fn wallet_client<T: HttpTransport>(
    clients: &WalletClients<T>,
    api_base: &str,
    mnemonic: &str,
    transport: impl FnOnce() -> T,
) -> Result<Arc<WarrenApiClient<T>>, warren_identity::MnemonicError> {
    let seed = warren_identity::seed_from_mnemonic(mnemonic)?;
    Ok(seed_client(clients, api_base, &seed, transport))
}

/// [`wallet_client`] for a caller that already holds the wallet seed.
pub(crate) fn seed_client<T: HttpTransport>(
    clients: &WalletClients<T>,
    api_base: &str,
    seed: &warren_standing::api_auth::WalletSeed,
    transport: impl FnOnce() -> T,
) -> Arc<WarrenApiClient<T>> {
    clients.get(api_base, seed, |identity| {
        authenticated(WarrenApiClient::new(
            api_base.to_owned(),
            identity,
            transport(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use warren_api::transport::{HttpRequest, HttpResponse, TransportError};
    use warren_identity::WarrenIdentity;

    use super::*;

    /// The URL and body of every request one fake API was sent.
    type Sent = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

    /// Records the login body and answers no `/v2`, like an older API.
    #[derive(Clone, Default)]
    struct OlderApi(Sent);

    impl HttpTransport for OlderApi {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.0.lock().unwrap().push((request.url, request.body));
            Ok(HttpResponse::new(404, Vec::new()))
        }
    }

    /// The public all-zero test phrase of the identity crate's vectors.
    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    #[tokio::test]
    async fn a_client_logs_in_as_this_build_before_its_first_signed_call() {
        let api = OlderApi::default();
        let client = authenticated(WarrenApiClient::new(
            "https://api.example.test".to_owned(),
            WarrenIdentity::from_seed(&[0x31; 32]),
            api.clone(),
        ));

        let _ = client.subscription().await;

        let seen = api.0.lock().unwrap().clone();
        assert_eq!(seen[0].0, "https://api.example.test/v2/auth/login");
        let login: serde_json::Value = serde_json::from_slice(&seen[0].1).expect("a login");
        assert_eq!(
            login["client"],
            format!("warren-app/{}", mullvad_version::VERSION.trim())
        );
        assert_eq!(seen[1].0, "https://api.example.test/v1/subscription");
    }

    #[tokio::test]
    async fn the_calls_of_one_wallet_share_one_kept_client_and_one_login() {
        let clients = WalletClients::new();
        let api = OlderApi::default();

        let first = wallet_client(&clients, "https://api.example.test", PHRASE, || api.clone())
            .expect("a valid phrase");
        let _ = first.subscription().await;
        let second = wallet_client(&clients, "https://api.example.test", PHRASE, || api.clone())
            .expect("a valid phrase");
        let _ = second.subscription().await;

        assert!(Arc::ptr_eq(&first, &second));
        let logins = api
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(url, _)| url.ends_with("/v2/auth/login"))
            .count();
        assert_eq!(logins, 1, "a wallet logs in once, not on every call");
    }

    #[test]
    fn a_phrase_that_is_not_a_wallet_builds_no_client() {
        let clients: WalletClients<OlderApi> = WalletClients::new();
        assert!(
            wallet_client(&clients, "https://api.example.test", "not a phrase", || {
                OlderApi::default()
            })
            .is_err()
        );
    }
}

//! Thin app-side wrapper around the SDK's `warren_api::WarrenApiClient`.
//!
//! `WarrenApiClient<T>` owns a `warren_identity::WarrenIdentity`, which only
//! builds from a pre-HKDF BIP39 seed (`WarrenIdentity::from_seed` /
//! `from_mnemonic`) - there is no constructor from an already-derived
//! `ed25519_dalek::SigningKey`. The daemon's shared identity handle
//! (`WalletKey::shared`, used by the tunnel and the forum requests) holds
//! exactly that: an already-derived `SigningKey`. Re-deriving
//! a `WarrenIdentity` from its bytes via `from_seed` would run the HKDF step
//! a second time and silently mint a *different* identity.
//!
//! So this module keeps its own shared, hot-swappable BIP39 seed (the
//! pre-derivation input), always in sync with the daemon-wide identity
//! because both are re-derived from the same on-disk mnemonic at the same
//! hot-swap events (boot, create / restore via `on_set_warren_mnemonic`,
//! clear via `on_logout_account`; see `WarrenIdentityManager`).
//!
//! Every client of a real wallet authenticates under `/v2`
//! ([`authenticated`]): the first signed call registers the account's key
//! set and logs in, silently, and from then on the account is hybrid-only.
//! The client is kept for the wallet ([`wallet_clients`]) rather than
//! rebuilt per call, so the account keys are derived and the session
//! granted once, not on every call.

use std::sync::{Arc, RwLock};

use warren_api::{
    AccountStandingResponse, ClientError, HttpTransport, IncidentExitDownRequest,
    IncidentPubkeyMismatchRequest, RegisterAccountRequest, RegisterAccountResponse,
    SubscriptionResponse, WarrenApiClient, dto::WithdrawalAck,
};
use warren_identity::{WarrenIdentity, derive_node_key};
use warren_standing::api_auth::{WalletClients, WalletKey, under_auth_v2};
use zeroize::Zeroizing;

use crate::warren_account_closed::noted_as;
use crate::warren_api_transport::WarrenApiTransport;

/// `client` as every daemon client of a wallet runs: stamped with the
/// daemon's one server clock, authenticating under `/v2` as this build
/// (`warren-app/<version>`) and this install's device.
pub(crate) fn authenticated<T: HttpTransport>(client: WarrenApiClient<T>) -> WarrenApiClient<T> {
    let device =
        crate::warren_token_provider::install_device().map(|device| device.identity().device_id);
    under_auth_v2(
        crate::warren_api_clock::shared().attach(client),
        mullvad_version::VERSION,
        device,
    )
}

/// The daemon's one client of the current wallet.
pub(crate) fn wallet_clients() -> &'static WalletClients<WarrenApiTransport> {
    static CLIENTS: WalletClients<WarrenApiTransport> = WalletClients::new();
    &CLIENTS
}

/// The address of the wallet `seed` derives, without deriving the account
/// keys a full identity carries.
fn address_of(seed: &warren_standing::api_auth::WalletSeed) -> String {
    WarrenIdentity::from_signing_key(derive_node_key(seed)).address()
}

/// Shared, hot-swappable BIP39 seed backing a Warren identity used only by
/// the SDK-facing clients in this module. `None` at the `Option` level (the
/// call sites carry `Option<SharedWarrenSeed>`) means "no mnemonic
/// bootstrapped yet"; [`sentinel_seed`] is the in-place "logged out"
/// value that `WarrenIdentityManager::clear` swaps BOTH identity views
/// to: a fixed, publicly known identity that must never hold a real
/// subscription (warren-api rejects it outright), so a request that
/// fires after logout fails safely server-side instead of
/// authenticating as the just-erased account.
pub(crate) type SharedWarrenSeed = Arc<RwLock<Zeroizing<[u8; 32]>>>;

/// The "logged out" sentinel seed. See [`SharedWarrenSeed`].
#[must_use]
pub(crate) fn sentinel_seed() -> Zeroizing<[u8; 32]> {
    Zeroizing::new([0u8; 32])
}

/// The address of the wallet `seed` holds, `None` while the logged-out
/// sentinel stands in for one.
#[must_use]
pub(crate) fn wallet_of(seed: &SharedWarrenSeed) -> Option<String> {
    let guard = seed.read().expect("warren seed RwLock poisoned");
    (**guard != *sentinel_seed()).then(|| address_of(&guard))
}

/// Signed HTTP client for warren-api built around a shared, hot-swappable
/// seed. Every call takes the client of the current seed's wallet, so a
/// create/restore/logout that swaps the seed takes effect on the very next
/// call without rebuilding this wrapper - preserving the hot-swap contract
/// `WarrenRemoteAccountBackend` and the daemon's incident reporters rely on.
#[derive(Clone)]
pub(crate) struct SharedWarrenApiClient {
    api_base: String,
    seed: SharedWarrenSeed,
    /// Shared, so every `WarrenApiClient` rebuilt by this wrapper reuses the
    /// same connection pool instead of paying a fresh TLS warmup per call.
    transport: WarrenApiTransport,
    /// Where the client of each wallet is kept: the daemon's one table
    /// ([`wallet_clients`]), which a logout or a switch empties.
    clients: &'static WalletClients<WarrenApiTransport>,
}

impl SharedWarrenApiClient {
    #[must_use]
    pub fn new(api_base: String, seed: SharedWarrenSeed) -> Self {
        Self::with_transport(api_base, seed, WarrenApiTransport::new())
    }

    /// Warren SS58 address of the identity currently backing this client.
    #[must_use]
    pub fn address(&self) -> String {
        address_of(&self.seed.read().expect("warren seed RwLock poisoned"))
    }

    /// The address of the wallet backing this client, `None` while the
    /// logged-out sentinel stands in for one.
    #[must_use]
    pub fn wallet(&self) -> Option<String> {
        wallet_of(&self.seed)
    }

    /// Same as [`Self::new`], reusing a transport the caller already holds, so
    /// its connection pool is not thrown away with the wrapper.
    #[must_use]
    pub fn with_transport(
        api_base: String,
        seed: SharedWarrenSeed,
        transport: WarrenApiTransport,
    ) -> Self {
        Self {
            api_base,
            seed,
            transport,
            clients: wallet_clients(),
        }
    }

    /// The same client keeping its wallet clients in `clients`: a test's own
    /// table, which the tests running beside it never fill or empty.
    #[cfg(test)]
    #[must_use]
    pub fn keeping_clients_in(
        mut self,
        clients: &'static WalletClients<WarrenApiTransport>,
    ) -> Self {
        self.clients = clients;
        self
    }

    /// The client of the current seed's wallet. The logged-out sentinel gets
    /// a fresh `/v1` client of its own: it must never register a key set or
    /// hold a session.
    fn client(&self) -> Arc<WarrenApiClient<WarrenApiTransport>> {
        self.client_of_wallet().0
    }

    /// The client of the current seed's wallet, with the wallet's public key
    /// (`None` for the sentinel), read under one lock: an answer is noted
    /// against the wallet that asked, even when a sign-in swapped the seed
    /// while the call ran.
    fn client_of_wallet(&self) -> (Arc<WarrenApiClient<WarrenApiTransport>>, Option<WalletKey>) {
        let seed = self.seed.read().expect("warren seed RwLock poisoned");
        if **seed == *sentinel_seed() {
            let client = Arc::new(
                crate::warren_api_clock::shared().attach(WarrenApiClient::new(
                    self.api_base.clone(),
                    WarrenIdentity::from_signing_key(derive_node_key(&seed)),
                    self.transport.clone(),
                )),
            );
            return (client, None);
        }
        let client = self.clients.get(&self.api_base, &seed, |identity| {
            authenticated(WarrenApiClient::new(
                self.api_base.clone(),
                identity,
                self.transport.clone(),
            ))
        });
        (client, Some(warren_standing::api_auth::wallet_of(&seed)))
    }

    /// Signed `GET /v1/subscription`.
    pub async fn get_subscription(&self) -> Result<SubscriptionResponse, ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.subscription().await)
    }

    /// Signed `GET /v1/campaign/{campaign_id}/voucher`. `None` = this
    /// account is outside the campaign's cohort.
    pub async fn campaign_voucher(&self, campaign_id: &str) -> Result<Option<String>, ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.campaign_voucher(campaign_id).await)
    }

    /// Signed `GET /v1/account/standing`: the wallet's port-forward abuse
    /// strikes and ban.
    pub async fn account_standing(&self) -> Result<AccountStandingResponse, ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.account_standing().await)
    }

    /// Signed `POST /v1/account/refund/by-wpid`: the withdrawal of a purchase
    /// this wallet redeemed. Neither the wpid nor the address is logged.
    pub async fn declare_crypto_withdrawal(
        &self,
        wpid: &str,
        refund_address: Option<&str>,
    ) -> Result<WithdrawalAck, ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(
            wallet,
            client.declare_crypto_withdrawal(wpid, refund_address).await,
        )
    }

    /// Signed `GET /v1/devices`: the account's devices, `this` marked.
    pub async fn list_devices(
        &self,
        this: Option<warren_api::DeviceId>,
    ) -> Result<warren_api::DeviceListResponse, ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.list_devices(this).await)
    }

    /// Signed `PATCH /v1/devices/{id}`: renames a device of the account.
    pub async fn rename_device(
        &self,
        id: warren_api::DeviceId,
        name: &str,
    ) -> Result<(), ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.rename_device(id, name).await)
    }

    /// Signed `DELETE /v1/devices/{id}`: revokes a device of the account.
    pub async fn revoke_device(&self, id: warren_api::DeviceId) -> Result<(), ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.revoke_device(id).await)
    }

    /// Whether the account backing this client signed the revocation of
    /// `device`, given the statements the refusal carried
    /// ([`WarrenApiClient::verify_device_revocation`]).
    pub fn verify_device_revocation(
        &self,
        revocation: Option<&warren_api::DeviceRevocation>,
        revocation_v2: Option<&warren_api::DeviceRevocationV2>,
        device: warren_api::DeviceId,
    ) -> Result<(), warren_api::DeviceRevocationError> {
        self.client()
            .verify_device_revocation(revocation, revocation_v2, device)
    }

    /// Signed `DELETE /v1/account`.
    pub async fn delete_account(&self) -> Result<(), ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.delete_account().await)
    }

    /// Unsigned `POST /v1/checkout/{wpid}/voucher`, presenting the
    /// purchase's pull secret.
    pub async fn pull_pending_voucher(
        &self,
        wpid: &str,
        pull_secret_hex: &str,
    ) -> Result<Option<String>, ClientError> {
        self.client()
            .pull_pending_voucher(wpid, pull_secret_hex)
            .await
    }

    /// Unsigned `POST /v1/register`.
    pub async fn register_with_voucher(
        &self,
        req: &RegisterAccountRequest,
    ) -> Result<RegisterAccountResponse, ClientError> {
        self.client().register(req).await
    }

    /// Signed `POST /v1/incidents/exit-down`.
    pub async fn report_exit_down(&self, req: &IncidentExitDownRequest) -> Result<(), ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.report_exit_down(req).await)
    }

    /// Signed `POST /v1/incidents/pubkey-mismatch`.
    pub async fn report_pubkey_mismatch(
        &self,
        req: &IncidentPubkeyMismatchRequest,
    ) -> Result<(), ClientError> {
        let (client, wallet) = self.client_of_wallet();
        noted_as(wallet, client.report_pubkey_mismatch(req).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_handle(seed: [u8; 32]) -> SharedWarrenSeed {
        Arc::new(RwLock::new(Zeroizing::new(seed)))
    }

    #[test]
    fn address_matches_the_seed_derived_identity() {
        let seed = seed_handle([7u8; 32]);
        let client = SharedWarrenApiClient::new("https://api.example.test".to_owned(), seed);
        assert_eq!(
            client.address(),
            WarrenIdentity::from_seed(&[7u8; 32]).address(),
            "the reported address must be derived from the current seed"
        );
    }

    #[test]
    fn address_reflects_a_seed_hot_swap() {
        // Regression for the hot-swap contract: writing through the shared
        // seed handle must change what the NEXT call to `address()` (and
        // hence every subsequent signed request) reports, without
        // rebuilding `SharedWarrenApiClient`.
        let seed = seed_handle([1u8; 32]);
        let client =
            SharedWarrenApiClient::new("https://api.example.test".to_owned(), seed.clone());
        let before = client.address();

        *seed.write().unwrap() = Zeroizing::new([2u8; 32]);

        let after = client.address();
        assert_ne!(before, after, "address must change after a seed hot-swap");
        assert_eq!(after, WarrenIdentity::from_seed(&[2u8; 32]).address());
    }

    #[test]
    fn a_real_wallet_is_named_by_its_address() {
        let client = SharedWarrenApiClient::new(
            "https://api.example.test".to_owned(),
            seed_handle([7u8; 32]),
        );

        assert_eq!(
            client.wallet(),
            Some(WarrenIdentity::from_seed(&[7u8; 32]).address())
        );
    }

    #[test]
    fn the_logged_out_sentinel_is_no_wallet() {
        let client = SharedWarrenApiClient::new(
            "https://api.example.test".to_owned(),
            seed_handle(*sentinel_seed()),
        );

        assert_eq!(client.wallet(), None);
    }

    /// A client is rebuilt per call, so a clock of its own would start from
    /// the device clock every time and pay a refusal per call on a machine
    /// whose clock drifted (forum topic 219).
    #[test]
    fn every_client_it_builds_stamps_with_the_daemons_one_clock() {
        let client = SharedWarrenApiClient::new(
            "https://api.example.test".to_owned(),
            seed_handle([7u8; 32]),
        );

        let shared = crate::warren_api_clock::shared().server_clock();
        assert!(Arc::ptr_eq(client.client().server_clock(), shared));
        assert!(Arc::ptr_eq(client.client().server_clock(), shared));
    }

    fn grant_json() -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        serde_json::to_string(&warren_contract::auth_v2::grant_session(
            b"the fake api's secret",
            warren_contract::auth_v2::AUDIENCE_API,
            &[7; 16],
            now + 3600,
        ))
        .unwrap()
    }

    /// First launch after the update: the first signed call finds the
    /// account unregistered, registers its key set, logs in as this build,
    /// and every call from then on carries the session, not the wallet
    /// signature. No prompt, no second login.
    #[tokio::test]
    async fn a_wallet_registers_its_key_set_logs_in_once_and_calls_under_the_session() {
        let mut server = mockito::Server::new_async().await;
        let unregistered = server
            .mock("POST", "/v2/auth/login")
            .with_status(401)
            .with_body(r#"{"error":"not_registered"}"#)
            .expect(1)
            .create_async()
            .await;
        let register = server
            .mock("POST", "/v2/keys/register")
            .with_status(200)
            .with_body(r#"{"generation":1}"#)
            .expect(1)
            .create_async()
            .await;
        let login = server
            .mock("POST", "/v2/auth/login")
            .match_body(mockito::Matcher::PartialJson(serde_json::json!({
                "client": format!("warren-app/{}", mullvad_version::VERSION.trim()),
            })))
            .with_status(200)
            .with_body(grant_json())
            .expect(1)
            .create_async()
            .await;
        let subscription = server
            .mock("GET", "/v1/subscription")
            .match_header(
                warren_contract::auth_v2::HEADER_SESSION,
                "07070707070707070707070707070707",
            )
            .match_header(warren_identity::HEADER_SIGNATURE, mockito::Matcher::Missing)
            .with_status(200)
            .with_body(r#"{"expires_at":4000000000}"#)
            .expect(2)
            .create_async()
            .await;
        static CLIENTS: WalletClients<WarrenApiTransport> = WalletClients::new();
        let client = SharedWarrenApiClient::new(server.url(), seed_handle([0x61; 32]))
            .keeping_clients_in(&CLIENTS);

        client.get_subscription().await.expect("served");
        client.get_subscription().await.expect("served");

        unregistered.assert_async().await;
        register.assert_async().await;
        login.assert_async().await;
        subscription.assert_async().await;
    }

    /// An API without authentication `/v2` keeps the wallet signature, and
    /// the client does not ask again in this process.
    #[tokio::test]
    async fn an_api_without_v2_keeps_the_wallet_signature() {
        let mut server = mockito::Server::new_async().await;
        let login = server
            .mock("POST", "/v2/auth/login")
            .with_status(404)
            .expect(1)
            .create_async()
            .await;
        let subscription = server
            .mock("GET", "/v1/subscription")
            .match_header(
                warren_identity::HEADER_SIGNATURE,
                mockito::Matcher::Regex("^[0-9a-f]{128}$".to_owned()),
            )
            .match_header(
                warren_api::HEADER_CLIENT,
                mockito::Matcher::Regex("^warren-app/".to_owned()),
            )
            .with_status(200)
            .with_body(r#"{"expires_at":4000000000}"#)
            .expect(2)
            .create_async()
            .await;
        static CLIENTS: WalletClients<WarrenApiTransport> = WalletClients::new();
        let client = SharedWarrenApiClient::new(server.url(), seed_handle([0x62; 32]))
            .keeping_clients_in(&CLIENTS);

        client.get_subscription().await.expect("served under /v1");
        client.get_subscription().await.expect("served under /v1");

        login.assert_async().await;
        subscription.assert_async().await;
    }

    /// The API refusing this build's authentication reaches the GUI as the
    /// blocked update screen.
    #[tokio::test]
    async fn update_required_raises_the_blocked_update_flag() {
        let mut server = mockito::Server::new_async().await;
        let _refused = server
            .mock("POST", "/v2/auth/login")
            .with_status(401)
            .with_body(r#"{"error":"update_required"}"#)
            .create_async()
            .await;
        static CLIENTS: WalletClients<WarrenApiTransport> = WalletClients::new();
        let client = SharedWarrenApiClient::new(server.url(), seed_handle([0x63; 32]))
            .keeping_clients_in(&CLIENTS);

        let answer = client.get_subscription().await;

        assert!(
            matches!(answer, Err(ClientError::UpdateRequired)),
            "{answer:?}"
        );
        assert!(crate::warren_update_required::is_required());
    }

    /// The API answering that the account moved to another phrase records the
    /// wallet that asked and tells the daemon, which logs it out.
    #[tokio::test]
    async fn account_closed_records_the_wallet_and_tells_the_daemon() {
        let mut server = mockito::Server::new_async().await;
        let _closed = server
            .mock("POST", "/v2/auth/login")
            .with_status(401)
            .with_body(r#"{"error":"account_closed"}"#)
            .create_async()
            .await;
        static CLIENTS: WalletClients<WarrenApiTransport> = WalletClients::new();
        let seed = seed_handle([0x64; 32]);
        let client =
            SharedWarrenApiClient::new(server.url(), seed.clone()).keeping_clients_in(&CLIENTS);
        let mut told = crate::warren_account_closed::subscribe();
        told.borrow_and_update();

        let answer = client.get_subscription().await;

        assert!(
            matches!(answer, Err(ClientError::AccountClosed)),
            "{answer:?}"
        );
        assert!(crate::warren_account_closed::is_closed(&seed));
        assert!(!crate::warren_account_closed::is_closed(&seed_handle(
            [0x65; 32]
        )));
        assert!(told.has_changed().unwrap(), "the daemon is told");
    }

    /// The logged-out sentinel never registers a key set nor logs in.
    #[tokio::test]
    async fn the_logged_out_sentinel_stays_on_the_wallet_signature() {
        let mut server = mockito::Server::new_async().await;
        let login = server
            .mock("POST", "/v2/auth/login")
            .expect(0)
            .create_async()
            .await;
        let _subscription = server
            .mock("GET", "/v1/subscription")
            .with_status(401)
            .create_async()
            .await;
        let client = SharedWarrenApiClient::new(server.url(), seed_handle(*sentinel_seed()));

        let _ = client.get_subscription().await;

        login.assert_async().await;
    }

    #[test]
    fn sentinel_seed_is_all_zero() {
        assert_eq!(*sentinel_seed(), [0u8; 32]);
    }
}

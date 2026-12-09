//! How every Warren app authenticates its warren-api clients: under
//! authentication `/v2`, named `warren-app/<version>`, bound to the
//! install's device, and one client per wallet for the process.
//!
//! The SDK's client registers the account's key set at its first signed
//! call, logs in, and runs every later call under the session the login
//! granted. Once the key set is registered the account is hybrid-only: the
//! API refuses its `/v1` wallet signature with `update_required`. So every
//! client an app builds for a wallet goes through [`under_auth_v2`], or the
//! first one to register locks the others out.
//!
//! A session lives in the client that logged in, and deriving the account
//! keys from a seed costs tens of milliseconds, so a client rebuilt per call
//! would derive and log in again on every call. [`WalletClients`] keeps the
//! one client of the current wallet instead.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tokio::sync::watch;
use warren_api::{ClientError, DeviceId, HttpTransport, WarrenApiClient};
use warren_identity::ed25519_dalek::VerifyingKey;
use warren_identity::{WarrenIdentity, derive_node_key};
use warrenguard_suite::signature::HolderSeed;

use crate::device::InstallDevice;

/// The length of a wallet seed, read from the type that carries it: the
/// suite's holder seed, which the identity wraps the wallet seed in.
pub const WALLET_SEED_LEN: usize = core::mem::size_of::<HolderSeed>();

/// A wallet seed, the secret every key of the wallet derives from. Never
/// logged; a holder keeps it in a `Zeroizing` so it is wiped on drop.
pub type WalletSeed = [u8; WALLET_SEED_LEN];

/// The API's word that it no longer accepts this build's authentication for
/// the account (HTTP 401 `{"error":"update_required"}`), kept for the life of
/// the process: the account registered its key set from a newer client, or
/// the API refuses the wallet signature for everyone, and only an update
/// ends either. The SDK has retried whatever a retry could fix before the
/// error reaches here, so nothing ever lowers the flag.
pub(crate) fn update_required_flag() -> &'static watch::Sender<bool> {
    static FLAG: OnceLock<watch::Sender<bool>> = OnceLock::new();
    FLAG.get_or_init(|| watch::Sender::new(false))
}

/// Whether the API refused this build's authentication in this process.
#[must_use]
pub fn update_required() -> bool {
    *update_required_flag().borrow()
}

/// Told once when the API first refuses this build's authentication.
#[must_use]
pub fn subscribe_update_required() -> watch::Receiver<bool> {
    update_required_flag().subscribe()
}

/// Raises the update-required flag when `error` is the API's
/// `update_required`.
pub fn note(error: &ClientError) {
    note_on(update_required_flag(), error);
}

/// `result`, having raised the update-required flag when it is the API's
/// `update_required`.
pub fn noted<T>(result: Result<T, ClientError>) -> Result<T, ClientError> {
    if let Err(error) = &result {
        note(error);
    }
    result
}

pub(crate) fn note_on(flag: &watch::Sender<bool>, error: &ClientError) {
    if matches!(error, ClientError::UpdateRequired) {
        flag.send_if_modified(|required| {
            let raised = !*required;
            if raised {
                log::warn!("The API refuses this build's authentication: update required");
            }
            *required = true;
            raised
        });
    }
}

/// The name a Warren app gives itself in a login and in `X-Warren-Client`.
pub const CLIENT_NAME: &str = "warren-app";

/// `warren-app/<version>`, what a login of this build says it runs. The API
/// keeps only the numeric `major.minor.patch` of it, as a counter label.
#[must_use]
pub fn client_label(app_version: &str) -> String {
    format!("{CLIENT_NAME}/{}", app_version.trim())
}

/// `client`, authenticating under `/v2` as this build (`app_version`) and,
/// when known, this install's `device`, which the sessions are bound to so
/// that revoking the device ends them. A client whose identity holds no
/// account keys (built from a bare signing key) stays on `/v1`.
#[must_use]
pub fn under_auth_v2<T: HttpTransport>(
    client: WarrenApiClient<T>,
    app_version: &str,
    device: Option<DeviceId>,
) -> WarrenApiClient<T> {
    let client = client
        .with_auth_v2()
        .with_client_label(client_label(app_version));
    match device {
        Some(device) => client.with_login_device(device),
        None => client,
    }
}

/// [`under_auth_v2`] as the install `device` registers (its version and its
/// device id), or as `app_version` with no device while none is installed.
#[must_use]
pub fn for_install<T: HttpTransport>(
    client: WarrenApiClient<T>,
    device: Option<&InstallDevice>,
    app_version: &str,
) -> WarrenApiClient<T> {
    match device {
        Some(device) => under_auth_v2(
            client,
            device.app_version(),
            Some(device.identity().device_id),
        ),
        None => under_auth_v2(client, app_version, None),
    }
}

/// The client of each wallet against each API, built on first use and kept:
/// its session, and the account keys its identity derived, serve every call
/// after the first. An app holds one wallet at a time, so the few entries
/// [`MAX_KEPT_CLIENTS`] allows are only ever reached by wallet switches,
/// which start the table over.
pub struct WalletClients<T> {
    /// Keyed by the API base and the wallet's public key, never its seed.
    held: Mutex<Vec<Held<T>>>,
}

/// Clients kept at most before the table starts over.
pub const MAX_KEPT_CLIENTS: usize = 8;

struct Held<T> {
    api_base: String,
    wallet: VerifyingKey,
    client: Arc<WarrenApiClient<T>>,
}

impl<T> Default for WalletClients<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> WalletClients<T> {
    /// No client yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(Vec::new()),
        }
    }

    /// The client of `seed`'s wallet against `api_base`: the one kept for
    /// that wallet and that API, else the one `build` makes from the
    /// wallet's identity, kept from then on.
    pub fn get(
        &self,
        api_base: &str,
        seed: &WalletSeed,
        build: impl FnOnce(WarrenIdentity) -> WarrenApiClient<T>,
    ) -> Arc<WarrenApiClient<T>> {
        let wallet = derive_node_key(seed).verifying_key();
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = held
            .iter()
            .find(|kept| kept.wallet == wallet && kept.api_base == api_base)
        {
            return Arc::clone(&kept.client);
        }
        if held.len() >= MAX_KEPT_CLIENTS {
            held.clear();
        }
        let client = Arc::new(build(WarrenIdentity::from_seed(seed)));
        held.push(Held {
            api_base: api_base.to_owned(),
            wallet,
            client: Arc::clone(&client),
        });
        client
    }

    /// Forgets the clients of the wallet whose public key is `wallet`, so the
    /// next [`Self::get`] for it builds anew: after a logout or a switch, a
    /// session and the account keys must not outlive the wallet's use.
    pub fn forget(&self, wallet: &VerifyingKey) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|kept| kept.wallet != *wallet);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use warren_api::transport::{HttpRequest, HttpResponse, Method, TransportError};
    use warren_api::{DEVICE_ID_LEN, HEADER_CLIENT};
    use warren_contract::auth_v2::{AUDIENCE_API, HEADER_SESSION, LoginRequest, grant_session};

    use super::*;

    const BASE: &str = "https://api.example.test";
    const SEED: [u8; 32] = [0x42; 32];

    /// One request as the fake API saw it.
    #[derive(Debug, Clone)]
    struct Seen {
        path: String,
        session: Option<String>,
        client_header: Option<String>,
    }

    /// A fake API serving authentication `/v2` (or not), the registration,
    /// the login and `GET /v1/subscription`.
    #[derive(Default)]
    struct FakeApi {
        no_v2: bool,
        registered: StdMutex<bool>,
        seen: StdMutex<Vec<Seen>>,
        logins: StdMutex<Vec<LoginRequest>>,
    }

    impl FakeApi {
        fn answer(&self, request: &HttpRequest) -> HttpResponse {
            let path = request.url.strip_prefix(BASE).expect("the base").to_owned();
            let header = |name: &str| {
                request
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone())
            };
            self.seen.lock().unwrap().push(Seen {
                path: path.clone(),
                session: header(HEADER_SESSION),
                client_header: header(HEADER_CLIENT),
            });
            if path.starts_with("/v2/") && self.no_v2 {
                return HttpResponse::new(404, Vec::new());
            }
            match (request.method, path.as_str()) {
                (Method::Post, "/v2/keys/register") => {
                    *self.registered.lock().unwrap() = true;
                    HttpResponse::new(200, br#"{"generation":1}"#.to_vec())
                }
                (Method::Post, "/v2/auth/login") => {
                    let login: LoginRequest = serde_json::from_slice(&request.body).unwrap();
                    self.logins.lock().unwrap().push(login);
                    if !*self.registered.lock().unwrap() {
                        return HttpResponse::new(401, br#"{"error":"not_registered"}"#.to_vec());
                    }
                    let grant = grant_session(b"secret", AUDIENCE_API, &[7; 16], now() + 3600);
                    HttpResponse::new(200, serde_json::to_vec(&grant).unwrap())
                }
                (Method::Get, "/v1/subscription") => {
                    HttpResponse::new(200, br#"{"expires_at":4000000000}"#.to_vec())
                }
                _ => HttpResponse::new(404, Vec::new()),
            }
        }

        fn paths(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|s| s.path.clone())
                .collect()
        }
    }

    struct Api(Arc<FakeApi>);

    impl HttpTransport for Api {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            Ok(self.0.answer(&request))
        }
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn device() -> DeviceId {
        DeviceId::from_bytes([3; DEVICE_ID_LEN])
    }

    fn client(api: &Arc<FakeApi>, identity: WarrenIdentity) -> WarrenApiClient<Api> {
        under_auth_v2(
            WarrenApiClient::new(BASE.to_owned(), identity, Api(Arc::clone(api))),
            "1.4.0",
            Some(device()),
        )
    }

    #[test]
    fn only_update_required_raises_the_flag_and_tells_it_once() {
        let flag = watch::Sender::new(false);
        let mut changes = flag.subscribe();

        note_on(
            &flag,
            &ClientError::ServerStatus {
                status: 401,
                body: r#"{"error":"bad_signature"}"#.to_owned(),
            },
        );
        assert!(!*flag.borrow());

        note_on(&flag, &ClientError::UpdateRequired);
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        note_on(&flag, &ClientError::UpdateRequired);

        assert!(*flag.borrow());
        assert!(!changes.has_changed().unwrap(), "told once");
    }

    #[tokio::test]
    async fn a_refused_login_reaches_the_process_flag() {
        struct Refusing;
        impl HttpTransport for Refusing {
            async fn execute(&self, _: HttpRequest) -> Result<HttpResponse, TransportError> {
                Ok(HttpResponse::new(
                    401,
                    br#"{"error":"update_required"}"#.to_vec(),
                ))
            }
        }
        let client = under_auth_v2(
            WarrenApiClient::new(BASE.to_owned(), WarrenIdentity::from_seed(&SEED), Refusing),
            "1.4.0",
            None,
        );

        let answer = noted(client.subscription().await);

        assert!(
            matches!(answer, Err(ClientError::UpdateRequired)),
            "{answer:?}"
        );
        assert!(update_required());
    }

    #[test]
    fn the_label_names_the_app_and_its_version() {
        assert_eq!(client_label(" 1.4.0\n"), "warren-app/1.4.0");
    }

    #[tokio::test]
    async fn a_first_call_registers_and_logs_in_once_then_runs_under_the_session() {
        let api = Arc::new(FakeApi::default());
        let client = client(&api, WarrenIdentity::from_seed(&SEED));

        client.subscription().await.expect("served");
        client.subscription().await.expect("served");

        assert_eq!(
            api.paths(),
            [
                "/v2/auth/login",
                "/v2/keys/register",
                "/v2/auth/login",
                "/v1/subscription",
                "/v1/subscription",
            ]
        );
        let seen = api.seen.lock().unwrap().clone();
        assert!(
            seen[3..].iter().all(|s| s.session.is_some()),
            "every call after the login carries the session: {seen:?}"
        );
        let logins = api.logins.lock().unwrap().clone();
        assert!(logins.iter().all(|l| l.client == "warren-app/1.4.0"));
        assert!(logins.iter().all(|l| l.device_id == Some(device())));
    }

    #[tokio::test]
    async fn an_installed_device_logs_in_as_its_version_and_its_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        let device = InstallDevice::new(dir.path(), warren_api::DevicePlatform::Ios, "1.5.2");
        let api = Arc::new(FakeApi::default());
        let client = for_install(
            WarrenApiClient::new(
                BASE.to_owned(),
                WarrenIdentity::from_seed(&SEED),
                Api(Arc::clone(&api)),
            ),
            Some(&device),
            "0.0.0",
        );

        client.subscription().await.expect("served");

        let logins = api.logins.lock().unwrap().clone();
        assert!(!logins.is_empty());
        assert!(logins.iter().all(|l| l.client == "warren-app/1.5.2"));
        assert!(
            logins
                .iter()
                .all(|l| l.device_id == Some(device.identity().device_id))
        );
    }

    #[tokio::test]
    async fn an_api_without_v2_keeps_the_wallet_signature() {
        let api = Arc::new(FakeApi {
            no_v2: true,
            ..FakeApi::default()
        });
        let client = client(&api, WarrenIdentity::from_seed(&SEED));

        client.subscription().await.expect("served under /v1");
        client.subscription().await.expect("served under /v1");

        assert_eq!(
            api.paths(),
            ["/v2/auth/login", "/v1/subscription", "/v1/subscription"]
        );
        let seen = api.seen.lock().unwrap().clone();
        assert!(seen[1..].iter().all(|s| s.session.is_none()));
        assert_eq!(seen[1].client_header.as_deref(), Some("warren-app/1.4.0"));
    }

    #[tokio::test]
    async fn the_clients_of_one_wallet_share_one_login() {
        let api = Arc::new(FakeApi::default());
        let clients = WalletClients::new();
        let get = || clients.get(BASE, &SEED, |identity| client(&api, identity));

        get().subscription().await.expect("served");
        get().subscription().await.expect("served");

        let logins = api
            .paths()
            .iter()
            .filter(|p| *p == "/v2/auth/login")
            .count();
        assert_eq!(
            logins, 2,
            "one refused before the registration, one granted"
        );
        assert!(Arc::ptr_eq(&get(), &get()));
    }

    #[test]
    fn another_wallet_or_api_gets_a_client_of_its_own() {
        let api = Arc::new(FakeApi::default());
        let clients = WalletClients::new();
        let first = clients.get(BASE, &SEED, |identity| client(&api, identity));

        let other_wallet = clients.get(BASE, &[0x43; 32], |identity| client(&api, identity));
        let other_api = clients.get("https://other.example.test", &[0x43; 32], |identity| {
            client(&api, identity)
        });

        assert!(!Arc::ptr_eq(&first, &other_wallet));
        assert!(!Arc::ptr_eq(&other_wallet, &other_api));
        assert!(Arc::ptr_eq(
            &first,
            &clients.get(BASE, &SEED, |identity| client(&api, identity))
        ));
        assert_eq!(
            other_wallet.address(),
            WarrenIdentity::from_seed(&[0x43; 32]).address()
        );
    }

    #[test]
    fn a_forgotten_wallet_is_built_again_and_the_others_are_kept() {
        let api = Arc::new(FakeApi::default());
        let clients = WalletClients::new();
        let first = clients.get(BASE, &SEED, |identity| client(&api, identity));
        let other = clients.get(BASE, &[0x43; 32], |identity| client(&api, identity));

        clients.forget(&derive_node_key(&SEED).verifying_key());

        let second = clients.get(BASE, &SEED, |identity| client(&api, identity));
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(
            &other,
            &clients.get(BASE, &[0x43; 32], |identity| client(&api, identity))
        ));
    }
}

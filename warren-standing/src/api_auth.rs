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

use std::path::{Path, PathBuf};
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
/// the account (HTTP 401 `{"error":"update_required"}`): the account
/// registered its key set from a newer client, or the API refuses the wallet
/// signature for everyone, and only an update ends either. The SDK has
/// retried whatever a retry could fix before the error reaches here, so
/// nothing lowers the flag of a process.
///
/// A platform whose process dies and relaunches under the same build (iOS,
/// whose app and Network Extension are two processes) also keeps the refusal
/// on disk ([`persist_update_required_in`]): a relaunch of the refused build
/// still knows, the other process sees it, an update does not inherit it,
/// and the first call the API accepts again erases it.
pub struct UpdateRequired {
    flag: watch::Sender<bool>,
    kept: OnceLock<KeptRefusal>,
}

impl Default for UpdateRequired {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateRequired {
    /// No refusal, kept nowhere but in memory.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flag: watch::Sender::new(false),
            kept: OnceLock::new(),
        }
    }

    /// Keeps the refusal of the build `app_version` in `dir` from now on. The
    /// first call wins: a process runs one build from one directory.
    pub fn keep_in(&self, dir: &Path, app_version: &str) {
        let _ = self.kept.set(KeptRefusal::in_dir(dir, app_version));
    }

    /// Whether the API refused this build: in this process, or in another
    /// process of the same build that keeps its refusal where this one does.
    #[must_use]
    pub fn is_raised(&self) -> bool {
        *self.flag.borrow() || self.kept.get().is_some_and(KeptRefusal::holds)
    }

    /// Told once when this process learns of the refusal.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.flag.subscribe()
    }

    /// Raises the flag when `error` is the API's `update_required`, and keeps
    /// the refusal where this process keeps it.
    pub fn note(&self, error: &ClientError) {
        if !matches!(error, ClientError::UpdateRequired) {
            return;
        }
        self.flag.send_if_modified(|required| {
            let raised = !*required;
            if raised {
                log::warn!("The API refuses this build's authentication: update required");
            }
            *required = true;
            raised
        });
        if let Some(kept) = self.kept.get() {
            kept.record();
        }
    }

    /// The API accepted an authenticated call of this build: a refusal kept
    /// on disk no longer holds. The flag of this process stays as it is.
    pub fn accepted(&self) {
        if let Some(kept) = self.kept.get() {
            kept.clear();
        }
    }
}

/// The file in the state directory that keeps a refusal of the build: one
/// JSON object, `{"refused_version":"<the build's version>"}`.
pub const UPDATE_REQUIRED_FILE: &str = "warren-update-required.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct RefusalRecord {
    refused_version: String,
}

/// A refusal kept in a file, naming the build it refused.
struct KeptRefusal {
    path: PathBuf,
    app_version: String,
}

impl KeptRefusal {
    fn in_dir(dir: &Path, app_version: &str) -> Self {
        Self {
            path: dir.join(UPDATE_REQUIRED_FILE),
            app_version: app_version.trim().to_owned(),
        }
    }

    /// Read on every ask: the other process of the install may have kept or
    /// erased it since. An unreadable file holds nothing, so a damaged one
    /// never locks the app.
    fn holds(&self) -> bool {
        std::fs::read(&self.path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<RefusalRecord>(&raw).ok())
            .is_some_and(|record| record.refused_version == self.app_version)
    }

    /// Written whole beside its place and renamed over it, so the other
    /// process never reads half a file.
    fn record(&self) {
        let record = RefusalRecord {
            refused_version: self.app_version.clone(),
        };
        let Ok(bytes) = serde_json::to_vec(&record) else {
            return;
        };
        let staged = self.path.with_extension("json.tmp");
        let kept =
            std::fs::write(&staged, bytes).and_then(|()| std::fs::rename(&staged, &self.path));
        if let Err(error) = kept {
            log::warn!(
                "The refusal of this build could not be kept for the next launch: {}",
                error.kind()
            );
        }
    }

    fn clear(&self) {
        match std::fs::remove_file(&self.path) {
            Ok(()) => log::info!("The API accepts this build again: the kept refusal is erased"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => log::warn!("The kept refusal could not be erased: {}", error.kind()),
        }
    }
}

/// The process's refusal of its build.
pub(crate) fn process_update_required() -> &'static UpdateRequired {
    static PROCESS: OnceLock<UpdateRequired> = OnceLock::new();
    PROCESS.get_or_init(UpdateRequired::new)
}

/// Keeps the process's refusal of the build `app_version` in `dir`, the
/// directory every process of the install shares. The first call wins.
pub fn persist_update_required_in(dir: &Path, app_version: &str) {
    process_update_required().keep_in(dir, app_version);
}

/// Whether the API refused this build's authentication: in this process, or
/// kept from another process of the same build.
#[must_use]
pub fn update_required() -> bool {
    process_update_required().is_raised()
}

/// Told once when the API first refuses this build's authentication.
#[must_use]
pub fn subscribe_update_required() -> watch::Receiver<bool> {
    process_update_required().subscribe()
}

/// Raises the update-required flag when `error` is the API's
/// `update_required`.
pub fn note(error: &ClientError) {
    process_update_required().note(error);
}

/// `result`, having raised the update-required flag when it is the API's
/// `update_required`, or erased a kept refusal when the API accepted the
/// call. Every caller wraps an authenticated call, so an answer proves the
/// API accepts this build's authentication.
pub fn noted<T>(result: Result<T, ClientError>) -> Result<T, ClientError> {
    match &result {
        Ok(_) => process_update_required().accepted(),
        Err(error) => note(error),
    }
    result
}

/// The wallets whose account the API answered `account_closed` (HTTP 401
/// `{"error":"account_closed"}`): the account moved to another recovery
/// phrase, and no call made as the old wallet will ever be accepted again.
///
/// A kept client of the SDK fails every call at once after that answer, but a
/// client built fresh per use would log in again first. Every builder of such
/// a client asks [`Self::refuse`] before it builds one, so a recorded wallet
/// sends nothing. Kept in the same state directory as the update-required
/// refusal ([`persist_closed_accounts_in`]), so a relaunch and the other
/// process of the install keep refusing. The record names a wallet by the
/// SHA-256 of its public key, never by its address. Erased when the user signs
/// in with another phrase ([`Self::signed_in`]) or logs out ([`Self::forget`]).
pub struct ClosedAccounts {
    held: Mutex<Vec<WalletDigest>>,
    kept: OnceLock<PathBuf>,
    told: OnceLock<watch::Sender<u64>>,
}

/// SHA-256 of a wallet public key: what the record holds of a wallet.
type WalletDigest = sha2::digest::Output<sha2::Sha256>;

/// A wallet's Ed25519 public key, its SS58 account id.
pub type WalletKey = [u8; warren_identity::ss58::ACCOUNT_ID_LEN];

/// The file in the state directory that keeps the closed accounts: one JSON
/// object, `{"closed":["<hex SHA-256 of the wallet public key>", ...]}`.
pub const CLOSED_ACCOUNTS_FILE: &str = "warren-closed-accounts.json";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct ClosedRecord {
    closed: Vec<String>,
}

impl Default for ClosedAccounts {
    fn default() -> Self {
        Self::new()
    }
}

impl ClosedAccounts {
    /// No closed account, kept nowhere but in memory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(Vec::new()),
            kept: OnceLock::new(),
            told: OnceLock::new(),
        }
    }

    /// Keeps the record in `dir` from now on. The first call wins.
    pub fn keep_in(&self, dir: &Path) {
        let _ = self.kept.set(dir.join(CLOSED_ACCOUNTS_FILE));
    }

    /// Told of every `account_closed` answer, a repeated one included: the
    /// app logs the wallet out when it is the one signed in.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.told().subscribe()
    }

    fn told(&self) -> &watch::Sender<u64> {
        self.told.get_or_init(|| watch::Sender::new(0))
    }

    /// Whether the account of `wallet` (its Ed25519 public key) is recorded
    /// closed: in this process, or kept by another process of the install.
    #[must_use]
    pub fn is_closed(&self, wallet: &WalletKey) -> bool {
        let digest = digest_of(wallet);
        self.held().contains(&digest) || self.read_kept().contains(&digest)
    }

    /// [`Self::is_closed`] for the wallet at the SS58 `address`; an address
    /// that does not decode names no closed wallet.
    #[must_use]
    pub fn is_address_closed(&self, address: &str) -> bool {
        warren_identity::ss58::decode(address).is_ok_and(|wallet| self.is_closed(&wallet))
    }

    /// `Err(ClientError::AccountClosed)` when the account of `wallet` is
    /// recorded closed: the builder of a client for it stops there and sends
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`ClientError::AccountClosed`] for a recorded wallet.
    pub fn refuse(&self, wallet: &WalletKey) -> Result<(), ClientError> {
        if self.is_closed(wallet) {
            return Err(ClientError::AccountClosed);
        }
        Ok(())
    }

    /// Records `wallet` when `error` is the API's `account_closed`.
    pub fn note(&self, wallet: &WalletKey, error: &ClientError) {
        if !matches!(error, ClientError::AccountClosed) {
            return;
        }
        let digest = digest_of(wallet);
        let mut held = self.held();
        if !held.contains(&digest) {
            log::warn!("The API answers that this account moved to another recovery phrase");
            held.push(digest);
        }
        drop(held);
        let mut kept = self.read_kept();
        if !kept.contains(&digest) {
            kept.push(digest);
            self.write_kept(&kept);
        }
        self.told()
            .send_modify(|answers| *answers = answers.wrapping_add(1));
    }

    /// The user signed in as `wallet`: a record that does not name it is
    /// erased, and one that does is kept.
    pub fn signed_in(&self, wallet: &WalletKey) {
        if !self.is_closed(wallet) {
            self.forget();
        }
    }

    /// The user logged out: the record is erased.
    pub fn forget(&self) {
        self.held().clear();
        let Some(path) = self.kept.get() else {
            return;
        };
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => log::warn!("The closed accounts could not be erased: {}", error.kind()),
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Vec<WalletDigest>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read on every ask: the other process of the install may have kept or
    /// erased it since. An unreadable file holds nothing, so a damaged one
    /// never locks anybody out.
    fn read_kept(&self) -> Vec<WalletDigest> {
        let Some(path) = self.kept.get() else {
            return Vec::new();
        };
        std::fs::read(path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<ClosedRecord>(&raw).ok())
            .map(|record| {
                record
                    .closed
                    .iter()
                    .filter_map(|hex| WalletDigest::from_exact_iter(hex::decode(hex).ok()?))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Written whole beside its place and renamed over it, so the other
    /// process never reads half a file.
    fn write_kept(&self, digests: &[WalletDigest]) {
        let Some(path) = self.kept.get() else {
            return;
        };
        let record = ClosedRecord {
            closed: digests.iter().map(hex::encode).collect(),
        };
        let Ok(bytes) = serde_json::to_vec(&record) else {
            return;
        };
        let staged = path.with_extension("json.tmp");
        let kept = std::fs::write(&staged, bytes).and_then(|()| std::fs::rename(&staged, path));
        if let Err(error) = kept {
            log::warn!(
                "The closed account could not be kept for the next launch: {}",
                error.kind()
            );
        }
    }
}

/// What the record holds of `wallet`.
fn digest_of(wallet: &WalletKey) -> WalletDigest {
    use sha2::Digest as _;
    sha2::Sha256::digest(wallet)
}

/// The process's record of closed accounts.
#[must_use]
pub fn closed_accounts() -> &'static ClosedAccounts {
    static PROCESS: ClosedAccounts = ClosedAccounts::new();
    &PROCESS
}

/// Keeps the process's record of closed accounts in `dir`, the directory
/// every process of the install shares. The first call wins.
pub fn persist_closed_accounts_in(dir: &Path) {
    closed_accounts().keep_in(dir);
}

/// A client of `seed`'s wallet, built fresh by `build` from the wallet's
/// identity, for a caller that does not keep it. Every such builder goes
/// through here, so a wallet whose account is recorded closed gets no client
/// and sends nothing.
///
/// # Errors
///
/// [`ClientError::AccountClosed`] for a wallet recorded closed, before
/// `build` runs.
pub fn fresh_client<T: HttpTransport>(
    seed: &WalletSeed,
    build: impl FnOnce(WarrenIdentity) -> WarrenApiClient<T>,
) -> Result<WarrenApiClient<T>, ClientError> {
    closed_accounts().refuse(&wallet_of(seed))?;
    Ok(build(WarrenIdentity::from_seed(seed)))
}

/// The Ed25519 public key of `seed`'s wallet, which the record of closed
/// accounts is asked about.
#[must_use]
pub fn wallet_of(seed: &WalletSeed) -> WalletKey {
    derive_node_key(seed).verifying_key().to_bytes()
}

/// `result` of a call made as `wallet`, noted like [`noted`], and the wallet
/// recorded closed when the API answered `account_closed`.
pub fn noted_for<T>(wallet: &WalletKey, result: Result<T, ClientError>) -> Result<T, ClientError> {
    if let Err(error) = &result {
        closed_accounts().note(wallet, error);
    }
    noted(result)
}

/// The name a Warren app gives itself in a login and in `X-Warren-Client`:
/// the product's one user agent, single-homed in the contract.
pub const CLIENT_NAME: &str = warren_contract::product::USER_AGENT;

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
        let flag = UpdateRequired::new();
        let mut changes = flag.subscribe();

        flag.note(&ClientError::ServerStatus {
            status: 401,
            body: r#"{"error":"bad_signature"}"#.to_owned(),
        });
        assert!(!flag.is_raised());

        flag.note(&ClientError::UpdateRequired);
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        flag.note(&ClientError::UpdateRequired);

        assert!(flag.is_raised());
        assert!(!changes.has_changed().unwrap(), "told once");
    }

    const CLOSED: [u8; 32] = [0xC1; 32];
    const OTHER: [u8; 32] = [0xC2; 32];

    /// A process keeping its closed accounts in `dir`.
    fn closed_in(dir: &Path) -> ClosedAccounts {
        let process = ClosedAccounts::new();
        process.keep_in(dir);
        process
    }

    #[test]
    fn only_account_closed_records_the_wallet_and_a_recorded_one_is_refused() {
        let closed = ClosedAccounts::new();
        closed.note(&CLOSED, &ClientError::UpdateRequired);
        assert!(!closed.is_closed(&CLOSED));
        assert!(closed.refuse(&CLOSED).is_ok());

        closed.note(&CLOSED, &ClientError::AccountClosed);

        assert!(closed.is_closed(&CLOSED));
        assert!(matches!(
            closed.refuse(&CLOSED),
            Err(ClientError::AccountClosed)
        ));
        assert!(!closed.is_closed(&OTHER), "another wallet is not refused");
    }

    /// The app that holds the wallet learns of every `account_closed` answer,
    /// a repeated one included: the wallet may have been signed in again with
    /// its old phrase since the first.
    #[test]
    fn every_account_closed_answer_is_told_and_nothing_else() {
        let closed = ClosedAccounts::new();
        let mut told = closed.subscribe();

        closed.note(&CLOSED, &ClientError::UpdateRequired);
        assert!(!told.has_changed().unwrap(), "another refusal");

        closed.note(&CLOSED, &ClientError::AccountClosed);
        assert!(told.has_changed().unwrap(), "the first answer");
        told.borrow_and_update();

        closed.note(&CLOSED, &ClientError::AccountClosed);
        assert!(told.has_changed().unwrap(), "a repeated answer");
    }

    /// A mobile app knows the wallet on the device by its address alone, and
    /// asks the record with it, which costs no secret.
    #[test]
    fn a_closed_wallet_is_known_by_its_address_and_nothing_else_is() {
        let closed = ClosedAccounts::new();
        closed.note(&CLOSED, &ClientError::AccountClosed);

        assert!(closed.is_address_closed(&warren_identity::ss58::encode(&CLOSED)));
        assert!(!closed.is_address_closed(&warren_identity::ss58::encode(&OTHER)));
        assert!(!closed.is_address_closed("not an address"));
    }

    #[test]
    fn a_relaunch_and_the_other_process_still_refuse_a_closed_wallet() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = closed_in(dir.path());
        closed_in(dir.path()).note(&CLOSED, &ClientError::AccountClosed);

        assert!(closed_in(dir.path()).is_closed(&CLOSED), "a relaunch");
        assert!(app.is_closed(&CLOSED), "the other process");
    }

    #[test]
    fn the_kept_record_names_a_wallet_by_a_digest_never_by_its_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        closed_in(dir.path()).note(&CLOSED, &ClientError::AccountClosed);
        let kept = std::fs::read_to_string(dir.path().join(CLOSED_ACCOUNTS_FILE)).expect("kept");
        assert!(!kept.contains(&hex::encode(CLOSED)), "{kept}");
        let record: serde_json::Value = serde_json::from_str(&kept).expect("json");
        assert_eq!(record["closed"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn another_phrase_or_a_logout_erases_the_record_and_the_same_phrase_keeps_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let closed = closed_in(dir.path());
        closed.note(&CLOSED, &ClientError::AccountClosed);

        closed.signed_in(&CLOSED);
        assert!(closed_in(dir.path()).is_closed(&CLOSED), "the same phrase");

        closed.signed_in(&OTHER);
        assert!(!closed.is_closed(&CLOSED), "another phrase");
        assert!(!closed_in(dir.path()).is_closed(&CLOSED));

        closed.note(&CLOSED, &ClientError::AccountClosed);
        closed.forget();
        assert!(!closed.is_closed(&CLOSED), "a logout");
        assert!(!closed_in(dir.path()).is_closed(&CLOSED));
    }

    #[test]
    fn a_damaged_record_refuses_nobody() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(CLOSED_ACCOUNTS_FILE), b"{not json").expect("write");
        assert!(!closed_in(dir.path()).is_closed(&CLOSED));
    }

    /// A process of `version` keeping its refusal in `dir`, as the iOS app and
    /// its extension each configure theirs over the App Group container.
    fn process_in(dir: &Path, version: &str) -> UpdateRequired {
        let process = UpdateRequired::new();
        process.keep_in(dir, version);
        process
    }

    #[test]
    fn a_relaunch_of_the_refused_build_still_knows_the_api_refused_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        process_in(dir.path(), "1.5.2").note(&ClientError::UpdateRequired);

        let relaunched = process_in(dir.path(), "1.5.2");

        assert!(relaunched.is_raised());
    }

    #[test]
    fn the_app_sees_a_refusal_its_extension_met_after_the_app_started() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = process_in(dir.path(), "1.5.2");
        assert!(!app.is_raised());

        process_in(dir.path(), "1.5.2").note(&ClientError::UpdateRequired);

        assert!(app.is_raised());
    }

    #[test]
    fn an_updated_build_does_not_inherit_the_refusal_of_the_old_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        process_in(dir.path(), "1.5.2").note(&ClientError::UpdateRequired);

        assert!(!process_in(dir.path(), "1.5.3").is_raised());
    }

    #[test]
    fn a_call_the_api_accepts_again_erases_the_kept_refusal() {
        let dir = tempfile::tempdir().expect("tempdir");
        process_in(dir.path(), "1.5.2").note(&ClientError::UpdateRequired);

        process_in(dir.path(), "1.5.2").accepted();

        assert!(!process_in(dir.path(), "1.5.2").is_raised());
    }

    #[test]
    fn the_kept_refusal_is_the_refused_version_in_one_small_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        process_in(dir.path(), " 1.5.2\n").note(&ClientError::UpdateRequired);

        let kept = std::fs::read_to_string(dir.path().join(UPDATE_REQUIRED_FILE))
            .expect("the refusal is kept");

        assert_eq!(kept, r#"{"refused_version":"1.5.2"}"#);
    }

    #[test]
    fn another_refusal_than_update_required_keeps_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        process_in(dir.path(), "1.5.2").note(&ClientError::ServerStatus {
            status: 401,
            body: r#"{"error":"bad_signature"}"#.to_owned(),
        });

        assert!(!dir.path().join(UPDATE_REQUIRED_FILE).exists());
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
    async fn a_fresh_client_for_a_recorded_wallet_is_never_built_and_sends_nothing() {
        // A seed no other test uses: this one writes the process's record.
        const CLOSED_SEED: WalletSeed = [0xC3; 32];
        let api = Arc::new(FakeApi::default());
        closed_accounts().note(&wallet_of(&CLOSED_SEED), &ClientError::AccountClosed);
        let mut built = false;

        let refused = fresh_client(&CLOSED_SEED, |identity| {
            built = true;
            client(&api, identity)
        });

        assert!(matches!(refused, Err(ClientError::AccountClosed)));
        assert!(!built, "no client is built");
        assert!(api.paths().is_empty(), "nothing is sent");

        let other = fresh_client(&SEED, |identity| client(&api, identity)).expect("built");
        other
            .subscription()
            .await
            .expect("another wallet is served");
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

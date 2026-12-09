//! The account-level operations (subscription expiry, account deletion,
//! voucher redemption and collection) behind a trait, implemented by
//! [`WarrenRemoteAccountBackend`]: signed HTTP requests to the Warren API.
//!
//! `get_www_auth_token` still goes through the inherited `AccountsProxy` in
//! [`super::service::WarrenIdentityService`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::Utc;
use mullvad_api::rest;
use mullvad_types::account::{AccountData, AccountNumber, VoucherSubmission};
use zeroize::Zeroizing;

use crate::warren_sdk_client::SharedWarrenApiClient;

/// Type alias for the futures returned by the trait. `Pin<Box<dyn …>>`
/// is required by object-safety (`Arc<dyn WarrenAccountBackend>`).
/// `'static` is required by `retry_future` compatibility (which
/// requires the futures returned by the factory to be `'static`) -
/// each trait impl must clone its deps before `Box::pin(async move {…})`.
pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// The account-level operations the identity service drives.
///
/// All methods return `Result<_, rest::Error>` so they fit `retry_future`
/// and the error map (`map_rest_error`) of [`super::service`].
pub trait WarrenAccountBackend: Send + Sync {
    /// Fetches the account data (= mainly the expiry).
    fn get_data(&self, account: AccountNumber) -> BoxFut<Result<AccountData, rest::Error>>;

    /// Removes the account.
    ///
    /// No daemon command calls it: `WarrenIdentityService` exposes no
    /// account deletion on desktop. The signed request is kept, with its
    /// tests, for a desktop deletion flow.
    #[cfg_attr(not(test), expect(dead_code, reason = "only called by tests"))]
    fn delete_account(&self, account: AccountNumber) -> BoxFut<Result<(), rest::Error>>;

    /// Redeems a voucher to create or extend a subscription
    /// (`POST /v1/register`, unsigned).
    fn submit_voucher(
        &self,
        account: AccountNumber,
        voucher: String,
    ) -> BoxFut<Result<VoucherSubmission, rest::Error>>;

    /// Collects the voucher an app-initiated purchase paid for, without
    /// redeeming it: `claim` is the purchase's claim code (wpid then pull
    /// secret). `None` while the payment has not queued one.
    fn pull_purchase_voucher(
        &self,
        account: AccountNumber,
        claim: String,
    ) -> BoxFut<Result<Option<Zeroizing<String>>, rest::Error>>;
}

/// Implements [`WarrenAccountBackend`] with the signed HTTP client
/// ([`SharedWarrenApiClient`], wrapping the SDK's `warren_api::WarrenApiClient`)
/// that talks to the Warren API.
///
/// Mapping semantics:
/// - `get_data(account)`: signed `GET /v1/subscription` ->
///   [`AccountData`] with `id = account` and `expiry` reconstructed from
///   `expires_at` (unix seconds -> `chrono::DateTime<Utc>`).
/// - `delete_account(account)`: signed `DELETE /v1/account`.
#[derive(Clone)]
pub struct WarrenRemoteAccountBackend {
    client: Arc<SharedWarrenApiClient>,
    /// Secrets pulled from `POST /v1/checkout/{wpid}/voucher` and not
    /// redeemed yet. The pull consumes the server-side single-use mapping,
    /// so this is what a repeated pull or claim finds again for the life
    /// of the process: after a register that failed, or a GUI that died
    /// before sealing the voucher it was handed. The lasting copy is the
    /// one the GUI seals in its pending purchase store.
    pulled_unregistered: PulledVouchers,
    /// Where a ban a redemption refusal carries goes: the daemon's standing
    /// monitor, so the app shows why the voucher was not credited.
    ban_sink: Option<BanSink>,
}

/// Pulled voucher secrets not redeemed yet, keyed by wpid.
type PulledVouchers = Arc<std::sync::Mutex<std::collections::HashMap<String, PulledVoucher>>>;

/// A voucher this process pulled, with the pull secret that collected it:
/// the wpid names the purchase in URLs and proves nothing, so the copy is
/// handed back against the same secret the server asked for. Both are paid
/// bearer secrets, wiped when they leave.
#[derive(Clone)]
struct PulledVoucher {
    pull_secret: Zeroizing<String>,
    voucher: Zeroizing<String>,
}

/// Compares two secrets in time independent of where they first differ.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

/// Receives the ban an API refusal of `wallet` carries. The
/// wallet is its SS58 address, compared by the receiver and never
/// logged.
pub(crate) type BanSink = Arc<dyn Fn(String, warren_standing::Ban) + Send + Sync>;

impl WarrenRemoteAccountBackend {
    /// Builds a backend from a [`SharedWarrenApiClient`] configured at
    /// boot. The client carries the shared, hot-swappable Warren identity
    /// seed and the `warren-api` URL.
    #[must_use]
    pub fn new(client: SharedWarrenApiClient) -> Self {
        Self {
            client: Arc::new(client),
            pulled_unregistered: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ban_sink: None,
        }
    }

    /// Reports every ban a redemption refusal carries to `sink`.
    #[must_use]
    pub fn with_ban_sink(mut self, sink: BanSink) -> Self {
        self.ban_sink = Some(sink);
        self
    }
}

/// Whether a mapped register refusal is a verdict on the voucher itself
/// (unknown, spent, cancelled, expired), the only refusals after which a
/// pulled secret is worth nothing. Any other refusal (a ban, a throttle, a
/// server disagreement) leaves the voucher unredeemed and the user's.
fn voucher_is_dead(mapped: &rest::Error) -> bool {
    matches!(mapped, rest::Error::ApiError(_, code)
        if code == mullvad_api::INVALID_VOUCHER
            || code == mullvad_api::VOUCHER_USED
            || code == mullvad_api::VOUCHER_EXPIRED)
}

/// Refuses to act when the account the daemon designates differs from the
/// identity the SDK client signs with. Under a signer/device desync,
/// proceeding would credit a purchase to, serve the balance of, or delete
/// a wallet the user does not own; the conflict must surface instead.
/// No-log: only short prefixes of the two addresses are logged.
fn check_account_matches_identity(account: &str, identity: &str) -> Result<(), rest::Error> {
    if account == identity {
        return Ok(());
    }
    fn redact(s: &str) -> &str {
        s.get(..8).unwrap_or(s)
    }
    log::error!(
        "warren account backend: requested account {}... but the signing identity is {}...; \
         refusing (identity desync)",
        redact(account),
        redact(identity)
    );
    Err(rest::Error::ApiError(
        rest::StatusCode::CONFLICT,
        mullvad_api::WARREN_IDENTITY_DESYNC.to_owned(),
    ))
}

impl WarrenAccountBackend for WarrenRemoteAccountBackend {
    fn get_data(&self, account: AccountNumber) -> BoxFut<Result<AccountData, rest::Error>> {
        let client = self.client.clone();
        Box::pin(async move {
            check_account_matches_identity(&account, &client.address())?;
            let resp = client.get_subscription().await.map_err(map_client_error)?;
            let expiry = expiry_from_unix_secs(resp.expires_at)?;
            Ok(AccountData {
                id: account,
                expiry,
            })
        })
    }

    fn delete_account(&self, account: AccountNumber) -> BoxFut<Result<(), rest::Error>> {
        let client = self.client.clone();
        Box::pin(async move {
            check_account_matches_identity(&account, &client.address())?;
            client.delete_account().await.map_err(map_client_error)
        })
    }

    fn submit_voucher(
        &self,
        account: AccountNumber,
        voucher: String,
    ) -> BoxFut<Result<VoucherSubmission, rest::Error>> {
        let client = self.client.clone();
        let pubkey_ss58 = client.address();
        let pulled_unregistered = self.pulled_unregistered.clone();
        let ban_sink = self.ban_sink.clone();
        Box::pin(async move {
            // Checked BEFORE the wpid pull below: the pull consumes the
            // single-use server-side mapping, so running it under a
            // desynced identity would burn the PAID voucher into the
            // wrong wallet with no recovery.
            check_account_matches_identity(&account, &pubkey_ss58)?;
            // App-initiated purchase: the GUI polls this same
            // entry point with the claim code of the purchase it opened
            // (wpid + pull secret). The shape fully determines the path:
            // pull the queued secret from the API with the pull secret
            // first, then redeem it as usual.
            let claim = as_purchase_claim(&voucher);
            let voucher = match &claim {
                Some(claim) => match collect_pulled(&client, &pulled_unregistered, claim).await? {
                    // The request DTO owns a plain String; this copy leaves with it.
                    Some(secret) => (*secret).clone(),
                    // Webhook not landed yet (or id expired): the GUI
                    // keeps polling on this signal.
                    None => {
                        return Err(rest::Error::ApiError(
                            rest::StatusCode::NOT_FOUND,
                            mullvad_api::VOUCHER_NOT_READY.to_owned(),
                        ));
                    }
                },
                None => voucher,
            };
            let redeemed = Zeroizing::new(voucher.clone());

            // An EMPTY voucher asks the server to redeem its configured
            // auto-voucher (beta onboarding / "refresh access"):
            // `voucher_secret` is omitted on the wire, and the server
            // answers idempotently for a wallet already holding an
            // active auto-voucher subscription.
            let req = warren_api::RegisterAccountRequest {
                pubkey_ss58: warren_api::PubkeySs58::try_from(pubkey_ss58.as_str())
                    .map_err(|_| rest::Error::Aborted)?,
                voucher_secret: if voucher.is_empty() {
                    None
                } else {
                    Some(voucher)
                },
                referral_code: None,
            };
            // Pre-register expiry, so a 409 after a lost response can be
            // told apart from a genuinely spent voucher. `None` = fetch
            // failed, recovery disabled; `Some(0)` = no subscription yet.
            let baseline_expiry = match client.get_subscription().await {
                Ok(r) => Some(r.expires_at),
                Err(warren_api::ClientError::ServerStatus { status: 404, .. }) => Some(0),
                Err(_) => None,
            };

            // The pull above consumed the single-use mapping: a
            // transient register failure here would burn the paid
            // voucher. Retry transport failures and 5xx a few times
            // (4xx are final); on a pulled wpid the cache above lets
            // the NEXT GUI poll keep retrying the register even after
            // these retries fail. Only a verdict on the voucher itself
            // drops the cached secret.
            let mut resp = None;
            let mut last_err = None;
            let mut retried_after_failure = false;
            for attempt in 0u32..3 {
                if attempt > 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    retried_after_failure = true;
                }
                match client.register_with_voucher(&req).await {
                    Ok(r) => {
                        resp = Some(r);
                        break;
                    }
                    Err(e @ warren_api::ClientError::Banned { .. }) => {
                        // Refused before anything was consumed: the voucher
                        // stays unredeemed and the cached secret is kept for
                        // the redemption after the ban. Retrying cannot help.
                        log::warn!(
                            "Warren voucher redemption refused: the account is banned; \
                             the voucher is kept"
                        );
                        if let (Some(sink), Some(ban)) =
                            (&ban_sink, warren_standing::Ban::from_client_error(&e))
                        {
                            sink(pubkey_ss58.clone(), ban);
                        }
                        return Err(rest::Error::ApiError(
                            rest::StatusCode::FORBIDDEN,
                            mullvad_api::ACCOUNT_BANNED.to_owned(),
                        ));
                    }
                    Err(e @ warren_api::ClientError::ServerStatus { status, .. })
                        if status < 500 =>
                    {
                        let mapped = map_voucher_register_error(e);
                        if voucher_is_dead(&mapped) {
                            forget_pulled(&pulled_unregistered, &redeemed);
                        }
                        // An earlier attempt may have landed with its
                        // response lost: a replay then 409s although the
                        // account WAS credited. Verify against the
                        // baseline and report the success it is.
                        if retried_after_failure
                            && matches!(&mapped, rest::Error::ApiError(_, code)
                                        if code == mullvad_api::VOUCHER_USED)
                            && let Some(baseline) = baseline_expiry
                            && let Ok(sub) = client.get_subscription().await
                            && sub.expires_at > baseline
                        {
                            let now = chrono::Utc::now().timestamp().max(0) as u64;
                            return Ok(VoucherSubmission {
                                new_expiry: expiry_from_unix_secs(sub.expires_at)?,
                                time_added: sub.expires_at.saturating_sub(baseline.max(now)),
                            });
                        }
                        return Err(mapped);
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            let resp = match resp {
                Some(r) => r,
                None => {
                    // Transport still down: keep the cached secret (if
                    // any) so the next poll retries the register.
                    return Err(map_voucher_register_error(
                        last_err.expect("loop ran at least once without success"),
                    ));
                }
            };
            forget_pulled(&pulled_unregistered, &redeemed);
            let new_expiry = expiry_after_register(&client).await?;
            // The voucher's OWN granted duration, straight from the
            // server. Deriving it from `expires_at - now` would report
            // the account's total remaining time and over-report for a
            // user who still had a balance ("1 year added" when the
            // voucher only granted a month on top of 11 existing).
            let time_added = resp.added_secs;
            Ok(VoucherSubmission {
                new_expiry,
                time_added,
            })
        })
    }

    fn pull_purchase_voucher(
        &self,
        account: AccountNumber,
        claim: String,
    ) -> BoxFut<Result<Option<Zeroizing<String>>, rest::Error>> {
        let client = self.client.clone();
        let pulled_unregistered = self.pulled_unregistered.clone();
        let claim = as_purchase_claim(&Zeroizing::new(claim));
        Box::pin(async move {
            // Before the pull, which spends the server's single-use mapping.
            check_account_matches_identity(&account, &client.address())?;
            let Some(claim) = claim else {
                return Err(rest::Error::ApiError(
                    rest::StatusCode::BAD_REQUEST,
                    mullvad_api::INVALID_VOUCHER.to_owned(),
                ));
            };
            collect_pulled(&client, &pulled_unregistered, &claim).await
        })
    }
}

/// The voucher `claim` paid for: the copy this process already pulled, or a
/// fresh pull, kept until its redemption or a verdict on it. The server hands
/// a voucher out once, so a caller that loses the answer (a register that
/// failed, a GUI that died before sealing it) finds it here again. `None`
/// while the payment has queued nothing.
async fn collect_pulled(
    client: &SharedWarrenApiClient,
    pulled_unregistered: &PulledVouchers,
    claim: &PurchaseClaim,
) -> Result<Option<Zeroizing<String>>, rest::Error> {
    let cached = pulled_unregistered
        .lock()
        .expect("not poisoned")
        .get(&claim.wpid)
        .cloned();
    if let Some(cached) = cached {
        // A wrong secret gets what the server gives it: nothing to collect.
        return Ok(same_secret(&cached.pull_secret, &claim.pull_secret).then_some(cached.voucher));
    }
    let pulled = client
        .pull_pending_voucher(&claim.wpid, &claim.pull_secret)
        .await
        .map_err(map_client_error)?
        .map(Zeroizing::new);
    if let Some(voucher) = &pulled {
        pulled_unregistered.lock().expect("not poisoned").insert(
            claim.wpid.clone(),
            PulledVoucher {
                pull_secret: claim.pull_secret.clone(),
                voucher: voucher.clone(),
            },
        );
    }
    Ok(pulled)
}

/// The expiry a successful register produced, read from the signed
/// subscription. The register answer's own `expires_at` is not authoritative
/// (the server may answer 0), so it is never shown. A read that keeps failing
/// is an error the caller retries: a wrong date shown as the user's paid time
/// is worse than a retry.
async fn expiry_after_register(
    client: &SharedWarrenApiClient,
) -> Result<chrono::DateTime<Utc>, rest::Error> {
    let mut last_err = None;
    for attempt in 0u32..3 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        match client.get_subscription().await {
            Ok(sub) => return expiry_from_unix_secs(sub.expires_at),
            Err(e @ warren_api::ClientError::ServerStatus { status, .. }) if status < 500 => {
                return Err(map_client_error(e));
            }
            Err(e) => last_err = Some(e),
        }
    }
    log::warn!("Warren voucher redeemed but the subscription could not be read back");
    Err(map_client_error(
        last_err.expect("loop ran at least once without success"),
    ))
}

/// Drops this process's copy of a pulled voucher once it is redeemed or dead,
/// whether it was redeemed through its claim or, sealed by the GUI, as itself.
fn forget_pulled(pulled_unregistered: &PulledVouchers, voucher: &str) {
    pulled_unregistered
        .lock()
        .expect("not poisoned")
        .retain(|_, pulled| pulled.voucher.as_str() != voucher);
}

/// An app-initiated purchase the GUI asks the daemon to collect: the
/// wpid it opened the checkout with, and the pull secret warren-api hands
/// the voucher out against (the checkout only ever saw the secret's hash).
struct PurchaseClaim {
    wpid: String,
    /// Bearer material for a paid voucher: wiped on drop.
    pull_secret: zeroize::Zeroizing<String>,
}

/// Detect the purchase claim shape: exactly 96 ASCII hex chars (after
/// trimming), the 32-hex wpid followed by the 64-hex pull secret,
/// normalized to lowercase. A voucher (16 Crockford-32 chars after
/// normalization) can never take that shape, so anything else is treated
/// as a regular voucher secret.
fn as_purchase_claim(input: &str) -> Option<PurchaseClaim> {
    let trimmed = input.trim();
    if trimmed.len() != 96 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lower = zeroize::Zeroizing::new(trimmed.to_ascii_lowercase());
    let (wpid, pull_secret) = lower.split_at(32);
    Some(PurchaseClaim {
        wpid: wpid.to_owned(),
        pull_secret: zeroize::Zeroizing::new(pull_secret.to_owned()),
    })
}

/// Maps a warren-api error specifically for the voucher
/// redemption path (`POST /v1/register`).
///
/// The downstream Mullvad legacy pipeline (`device::service::map_rest_error`
/// → `device::Error::{InvalidVoucher,UsedVoucher}` → `Code::{NotFound,
/// ResourceExhausted}` → frontend `'invalid'` / `'already_used'`) only
/// recognises a handful of well-known error-code strings carried in the
/// `rest::Error::ApiError(_, code)` second field (constants
/// `mullvad_api::INVALID_VOUCHER`, `mullvad_api::VOUCHER_USED`, …).
///
/// The Warren backend instead returns structured `{"error": "<human
/// message>"}` JSON bodies (see `warren_api::handlers::subscription::
/// register`). The generic [`map_client_error`] flattens those into
/// opaque `"warren-api <status>"` strings, which match none of
/// the legacy codes and fall through to `OtherRestError` →
/// `Code::InvalidArgument` → the frontend's generic "An error occurred"
/// toast. Translating each known Warren body into the matching legacy
/// code keeps the existing downstream layers (and the i18n strings
/// already shipped) intact.
///
/// Substring matching (not strict equality) is intentional: the human
/// messages in `warren-api` are part of an internal contract but are
/// not versioned, so a future edit (`"voucher unknown or invalid" →
/// "Voucher is invalid."`) should still route correctly. Should a
/// rewrite ever break the substring, the user gets the generic toast
/// rather than a silent failure; the body itself never leaves this
/// function (see [`refusal_message`]).
fn map_voucher_register_error(err: warren_api::ClientError) -> rest::Error {
    use warren_api::ClientError;
    match err {
        ClientError::ServerStatus { status, ref body } => {
            let code = rest::StatusCode::from_u16(status)
                .unwrap_or(rest::StatusCode::INTERNAL_SERVER_ERROR);
            // Map to the legacy Mullvad code constants so
            // `device::service::map_rest_error` picks the right
            // `Error::InvalidVoucher` / `Error::UsedVoucher` variant.
            let mullvad_code: Option<&'static str> = if body.contains("voucher unknown or invalid")
            {
                Some(mullvad_api::INVALID_VOUCHER)
            } else if body.contains("voucher was cancelled") || body.contains("voucher expired") {
                // The user typed a real code that is past its deadline or
                // revoked; "invalid" would send them into retype loops.
                Some(mullvad_api::VOUCHER_EXPIRED)
            } else if body.contains("voucher already redeemed")
                || body.contains("voucher redemption limit reached")
            {
                // Single-use already redeemed, or a multi-account voucher
                // at its quota: in both cases the code is spent and can
                // no longer be redeemed ("already used").
                Some(mullvad_api::VOUCHER_USED)
            } else {
                None
            };
            if let Some(code_str) = mullvad_code {
                return rest::Error::ApiError(code, code_str.to_owned());
            }
            // "pubkey already registered" and any other 4xx fall through
            // to the generic path, which the user sees as a generic error.
            rest::Error::ApiError(code, refusal_message(status))
        }
        // Transport / serde / clock -> infra down. Same convention
        // as the generic `map_client_error`.
        _ => rest::Error::Aborted,
    }
}

/// The message of a refusal no code names: its status alone. The body stays
/// out, since it may echo identity material (an address, a pubkey) and this
/// message reaches the daemon log and the GUI.
fn refusal_message(status: u16) -> String {
    format!("warren-api {status}")
}

/// Reconstructs `expiry: DateTime<Utc>` from `expires_at: u64` (unix
/// seconds). The warren-api server provides the expiry in seconds
/// (JSON-consistent), Mullvad uses `chrono::DateTime`. Only possible
/// error: `expires_at` overflows `i64` (= year > 9 billion) ->
/// returns `Aborted` rather than panic.
fn expiry_from_unix_secs(secs: u64) -> Result<chrono::DateTime<Utc>, rest::Error> {
    let secs_i64 = i64::try_from(secs).map_err(|_| rest::Error::Aborted)?;
    chrono::DateTime::from_timestamp(secs_i64, 0).ok_or(rest::Error::Aborted)
}

/// Maps a [`warren_api::ClientError`] to a Mullvad
/// [`rest::Error`] to preserve the contract of the
/// [`WarrenAccountBackend`] trait.
///
/// Convention: a non-2xx HTTP status -> `ApiError(StatusCode, msg)`
/// (mappable on the caller side via `map_rest_error`). Everything
/// else (transport down, serde, clock) -> `Aborted` - consistent with
/// the Mullvad pattern for infrastructure failures.
pub(super) fn map_client_error(err: warren_api::ClientError) -> rest::Error {
    use warren_api::ClientError;
    match err {
        ClientError::ServerStatus { status, .. } => {
            let code = rest::StatusCode::from_u16(status)
                .unwrap_or(rest::StatusCode::INTERNAL_SERVER_ERROR);
            rest::Error::ApiError(code, refusal_message(status))
        }
        // Transport / serde / clock -> infra down.
        _ => rest::Error::Aborted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warren_sdk_client::SharedWarrenApiClient;

    // WarrenRemoteAccountBackend adapter tests: the app-side DTO <->
    // mullvad_types / ClientError <-> rest::Error mapping and the stateful
    // voucher orchestration. Only the HTTP peer is mocked; that the client's
    // routes/methods/headers match a real server is proven in warren-core
    // (`warren-api/tests/sdk_client_wire_compat.rs`), so this repo keeps no
    // warren-core dependency.

    use std::sync::{Arc as TestArc, RwLock};
    use warren_identity::WarrenIdentity;
    use zeroize::Zeroizing;

    fn now_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_secs()
    }

    /// Builds a `SharedWarrenApiClient` around a fixed seed (no hot-swap
    /// needed in these tests: the identity never changes mid-test).
    /// `server` is an API without `/v2` (its login answers 404), so the
    /// signed calls these tests pin stay wallet-signed `/v1`.
    fn client_with_seed(
        server: &mut mockito::ServerGuard,
        seed: [u8; 32],
    ) -> SharedWarrenApiClient {
        // A dropped mock keeps answering: mockito removes none on drop.
        let _no_v2 = server
            .mock("POST", "/v2/auth/login")
            .with_status(404)
            .create();
        SharedWarrenApiClient::new(
            server.url(),
            TestArc::new(RwLock::new(Zeroizing::new(seed))),
        )
    }

    fn address_for_seed(seed: [u8; 32]) -> String {
        WarrenIdentity::from_seed(&seed).address()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_account_get_data_reads_subscription_expiry() {
        // Nominal case: a 200 subscription body -> backend.get_data()
        // returns AccountData with expiry reconstructed from expires_at.
        let mut server = mockito::Server::new_async().await;
        let sub = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"expires_at":1700000000}"#)
            .create_async()
            .await;
        let seed = [61u8; 32];
        let pubkey_ss58 = address_for_seed(seed);

        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));
        let data = backend
            .get_data(pubkey_ss58.clone())
            .await
            .expect("get_data OK");

        assert_eq!(data.id, pubkey_ss58, "id == account passed as arg");
        assert_eq!(
            data.expiry.timestamp(),
            1_700_000_000_i64,
            "expiry must reflect server expires_at"
        );
        sub.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_account_get_data_returns_apierror_404_when_no_sub() {
        // Critical regression: if the ClientError -> rest::Error mapping
        // loses the 404 status, the caller (`handle_account_data_result`)
        // interprets a generic error instead of "non-existent account"
        // -> degraded UX + inconsistent device.json state.
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("GET", "/v1/subscription")
            .with_status(404)
            .create_async()
            .await;
        let seed = [62u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .get_data(address_for_seed(seed))
            .await
            .expect_err("must fail with 404 mapping");
        match err {
            rest::Error::ApiError(code, _) => {
                assert_eq!(code.as_u16(), 404, "404 must transit intact");
            }
            other => panic!("expected ApiError(404, _), got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_account_delete_issues_signed_delete() {
        // Nominal case: delete_account issues the signed DELETE /v1/account
        // and reports success on the server's 204. The mock assertion is
        // what proves the request went out (the server-side effect itself
        // is covered by warren-core's own tests).
        let mut server = mockito::Server::new_async().await;
        let del = server
            .mock("DELETE", "/v1/account")
            .with_status(204)
            .create_async()
            .await;
        let seed = [63u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        backend
            .delete_account(address_for_seed(seed))
            .await
            .expect("delete OK");

        del.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_account_delete_returns_apierror_404_when_no_sub() {
        // Regression: if we try to delete a non-existent sub, the
        // backend must propagate 404 -> caller can decide to ignore it
        // or log it cleanly (vs generic error).
        let mut server = mockito::Server::new_async().await;
        let _m = server
            .mock("DELETE", "/v1/account")
            .with_status(404)
            .create_async()
            .await;
        let seed = [64u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .delete_account(address_for_seed(seed))
            .await
            .expect_err("must fail 404");
        match err {
            rest::Error::ApiError(code, _) => {
                assert_eq!(code.as_u16(), 404);
            }
            other => panic!("expected ApiError(404, _), got {other:?}"),
        }
    }

    // ===================================================================
    // App-initiated purchase path: submit_voucher with a claim
    // code (wpid + pull secret) pulls the queued secret from
    // POST /v1/checkout/{wpid}/voucher, presenting the pull secret, before
    // redeeming it through POST /v1/register.
    // ===================================================================

    /// The pull secret of every claim in these tests.
    const PULL_SECRET: &str = "abababababababababababababababababababababababababababababababab";

    fn claim_code(wpid: &str) -> String {
        format!("{wpid}{PULL_SECRET}")
    }

    /// The pull request the daemon must send: the secret in the body.
    fn pull_body() -> mockito::Matcher {
        mockito::Matcher::Json(serde_json::json!({ "pull_secret": PULL_SECRET }))
    }

    #[test]
    fn as_purchase_claim_accepts_only_96_hex_chars() {
        let claim = super::as_purchase_claim(&format!(
            "  0123456789ABCDEF0123456789abcdef{}\n",
            PULL_SECRET.to_uppercase()
        ))
        .expect("96 hex chars (any case, trimmed) are a claim");
        assert_eq!(claim.wpid, "0123456789abcdef0123456789abcdef");
        assert_eq!(claim.pull_secret.as_str(), PULL_SECRET, "lowercased");
        // A bare wpid carries no pull secret, so it collects nothing: it is
        // not a claim.
        assert!(super::as_purchase_claim("0123456789abcdef0123456789abcdef").is_none());
        // Voucher display and raw forms must NOT be mistaken for claims.
        assert!(super::as_purchase_claim("ABCD-EFGH-JKMN-PQRS").is_none());
        assert!(super::as_purchase_claim("ABCDEFGHJKMNPQRS").is_none());
        assert!(super::as_purchase_claim("").is_none());
        assert!(
            super::as_purchase_claim(&format!("{}g", &claim_code(&"0".repeat(32))[1..])).is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_submit_empty_voucher_registers_without_voucher_secret() {
        // Beta auto-redeem: an empty voucher must produce a register
        // body WITHOUT the voucher_secret key (the server then redeems
        // its configured auto-voucher). Exact-body match: the request
        // serializer skips absent optional fields, so the body is the
        // pubkey alone.
        let mut server = mockito::Server::new_async().await;
        let seed = [66u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let expires_at = now_secs() + 90 * 86_400;
        let _subscription = subscription_before_and_after_register(&mut server, expires_at).await;
        let register = server
            .mock("POST", "/v1/register")
            .match_body(mockito::Matcher::Json(serde_json::json!({
                "pubkey_ss58": pubkey_ss58,
            })))
            .with_status(201)
            .with_body(format!(
                r#"{{"expires_at":{expires_at},"added_secs":7776000}}"#
            ))
            .create_async()
            .await;
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let submission = backend
            .submit_voucher(pubkey_ss58, String::new())
            .await
            .expect("auto-redeem register must succeed");
        assert_eq!(submission.time_added, 7_776_000);
        register.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_submit_voucher_with_claim_pulls_and_redeems() {
        // The pull mapping is single-use: `expect(1)` on the 200 mock
        // hands the second poll over to the 404 mock, reproducing the
        // server-side consumption without a real server.
        let mut server = mockito::Server::new_async().await;
        let wpid = "00112233445566778899aabbccddeeff";
        let checkout = format!("/v1/checkout/{wpid}/voucher");
        // Returning user: the account already had ~11 months, so the new
        // expiry is ~1 year out while THIS voucher granted only 30 days.
        // The two numbers must not be conflated (that was the bug).
        let voucher_added = 30 * 86_400;
        let expires_at = now_secs() + 365 * 86_400;
        let _subscription = subscription_before_and_after_register(&mut server, expires_at).await;
        let pull_ok = server
            .mock("POST", checkout.as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let pull_gone = server
            .mock("POST", checkout.as_str())
            .with_status(404)
            .create_async()
            .await;
        let register = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(format!(
                r#"{{"expires_at":{expires_at},"added_secs":{voucher_added}}}"#
            ))
            .create_async()
            .await;
        let seed = [65u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let submission = backend
            .submit_voucher(pubkey_ss58.clone(), claim_code(wpid))
            .await
            .expect("claim pull + redeem must succeed");
        assert_eq!(
            submission.time_added, voucher_added,
            "time_added must be the voucher's granted duration, NOT the \
             account's total remaining time (expires_at - now)"
        );
        pull_ok.assert_async().await;
        register.assert_async().await;

        // The mapping is single-use: a replay poll on the same claim
        // reports not-ready (the GUI stops polling on success).
        let err = backend
            .submit_voucher(pubkey_ss58, claim_code(wpid))
            .await
            .expect_err("second pull must fail");
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 404);
                assert_eq!(msg, mullvad_api::VOUCHER_NOT_READY);
            }
            other => panic!("expected ApiError(404, VOUCHER_NOT_READY), got {other:?}"),
        }
        pull_gone.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_wpid_cache_drops_on_final_server_verdict() {
        // The pulled-secret cache must not replay a secret the server
        // has definitively rejected: a ServerStatus outcome clears the
        // entry, and the next poll goes back to the pull path (404 ->
        // INVALID_VOUCHER), not an infinite replay of the dead secret.
        let mut server = mockito::Server::new_async().await;
        let wpid = "aaaabbbbccccdddd0000111122223333";
        let checkout = format!("/v1/checkout/{wpid}/voucher");
        // Pull succeeds (secret cached), then register 400s (final).
        let _pull_ok = server
            .mock("POST", checkout.as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let _pull_gone = server
            .mock("POST", checkout.as_str())
            .with_status(404)
            .create_async()
            .await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(400)
            .with_body(r#"{"error":"voucher unknown or invalid"}"#)
            .create_async()
            .await;
        let seed = [67u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .submit_voucher(pubkey_ss58.clone(), claim_code(wpid))
            .await
            .expect_err("register of an unknown voucher must fail");
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 400);
                assert_eq!(msg, mullvad_api::INVALID_VOUCHER);
            }
            other => panic!("expected ApiError(400, INVALID_VOUCHER), got {other:?}"),
        }
        assert!(
            backend
                .pulled_unregistered
                .lock()
                .expect("not poisoned")
                .is_empty(),
            "final server verdict must clear the cached secret"
        );

        // Next poll: pull path again, mapping already consumed -> 404.
        let err = backend
            .submit_voucher(pubkey_ss58, claim_code(wpid))
            .await
            .expect_err("consumed mapping must 404");
        match err {
            rest::Error::ApiError(code, _) => assert_eq!(code.as_u16(), 404),
            other => panic!("expected ApiError(404, _), got {other:?}"),
        }
    }

    /// The bans the backend reported, with the wallet each was about.
    type Reported = TestArc<std::sync::Mutex<Vec<(String, warren_standing::Ban)>>>;

    fn reporting_backend(
        server: &mut mockito::ServerGuard,
        seed: [u8; 32],
    ) -> (WarrenRemoteAccountBackend, Reported) {
        let reported = Reported::default();
        let sink = reported.clone();
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(server, seed))
            .with_ban_sink(TestArc::new(move |wallet, ban| {
                sink.lock().unwrap().push((wallet, ban));
            }));
        (backend, reported)
    }

    fn cached_secrets(backend: &WarrenRemoteAccountBackend) -> Vec<String> {
        backend
            .pulled_unregistered
            .lock()
            .expect("not poisoned")
            .values()
            .map(|pulled| pulled.voucher.as_str().to_owned())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_banned_wallet_keeps_its_paid_voucher_and_the_ban_reaches_the_standing() {
        // The refusal consumed nothing, so the
        // pulled secret is the only copy of a voucher the user paid for and
        // still owns. It is kept for the redemption after the ban, the
        // register is not retried (the answer will not change in seconds),
        // and the ban is reported so the app shows the suspension.
        let mut server = mockito::Server::new_async().await;
        let wpid = "0000111122223333aaaabbbbccccdddd";
        let pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let register = server
            .mock("POST", "/v1/register")
            .with_status(403)
            .with_body(r#"{"error":"banned","reason_code":"port_forwarding_abuse"}"#)
            .expect(2)
            .create_async()
            .await;
        let seed = [68u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let (backend, reported) = reporting_backend(&mut server, seed);

        let err = backend
            .submit_voucher(pubkey_ss58.clone(), claim_code(wpid))
            .await
            .expect_err("a banned wallet redeems nothing");

        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 403);
                assert_eq!(msg, mullvad_api::ACCOUNT_BANNED);
            }
            other => panic!("expected ApiError(403, ACCOUNT_BANNED), got {other:?}"),
        }
        assert_eq!(cached_secrets(&backend), vec!["XXXX-YYYY-ZZZZ-WWWW"]);
        assert_eq!(
            *reported.lock().unwrap(),
            vec![(
                pubkey_ss58.clone(),
                warren_standing::Ban {
                    reason: warren_standing::BanReasonCode::PortForwardingAbuse,
                    banned_at_unix_secs: None,
                    lapses_at_unix_secs: None,
                }
            )]
        );

        // The next poll redeems the kept secret again, without a pull.
        let _ = backend
            .submit_voucher(pubkey_ss58, claim_code(wpid))
            .await
            .expect_err("still banned");
        pull.assert_async().await;
        register.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refusal_that_does_not_spend_the_voucher_keeps_the_pulled_secret() {
        // Only a verdict on the voucher itself (unknown, spent, cancelled,
        // expired) ends the claim. A throttle says nothing about the voucher,
        // and dropping the cache on it would burn a paid secret.
        let mut server = mockito::Server::new_async().await;
        let wpid = "4444555566667777888899990000aaaa";
        let _pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(429)
            .create_async()
            .await;
        let seed = [69u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let (backend, reported) = reporting_backend(&mut server, seed);

        let _ = backend
            .submit_voucher(pubkey_ss58, claim_code(wpid))
            .await
            .expect_err("a throttled register fails");

        assert_eq!(cached_secrets(&backend), vec!["XXXX-YYYY-ZZZZ-WWWW"]);
        assert!(reported.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_submit_voucher_with_unready_wpid_maps_not_ready() {
        // The webhook has not landed yet, so the pull 404s. The GUI
        // keeps polling on the dedicated not-ready signal and the
        // daemon logs it at debug, not error.
        let mut server = mockito::Server::new_async().await;
        let wpid = "ffeeddccbbaa99887766554433221100";
        let _pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .with_status(404)
            .create_async()
            .await;
        let seed = [66u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .submit_voucher(address_for_seed(seed), claim_code(wpid))
            .await
            .expect_err("unready wpid must fail");
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 404);
                assert_eq!(msg, mullvad_api::VOUCHER_NOT_READY);
            }
            other => panic!("expected ApiError(404, VOUCHER_NOT_READY), got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn register_retries_5xx_then_succeeds() {
        let mut server = mockito::Server::new_async().await;
        let expires_at = now_secs() + 30 * 86_400;
        let _sub = subscription_before_and_after_register(&mut server, expires_at).await;
        let _r503 = server
            .mock("POST", "/v1/register")
            .with_status(503)
            .expect(1)
            .create_async()
            .await;
        let r_ok = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(format!(
                r#"{{"expires_at":{expires_at},"added_secs":2592000}}"#
            ))
            .create_async()
            .await;
        let seed = [70u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let submission = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect("a transient 5xx must be retried, not surfaced as final");
        assert_eq!(submission.time_added, 2_592_000);
        r_ok.assert_async().await;
    }

    /// A subscription read that answers 404 for the pre-register baseline,
    /// then the expiry the register produced.
    async fn subscription_before_and_after_register(
        server: &mut mockito::ServerGuard,
        expires_at: u64,
    ) -> (mockito::Mock, mockito::Mock) {
        let baseline = server
            .mock("GET", "/v1/subscription")
            .with_status(404)
            .expect(1)
            .create_async()
            .await;
        let after = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(format!(r#"{{"expires_at":{expires_at}}}"#))
            .create_async()
            .await;
        (baseline, after)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_register_answering_no_expiry_reports_the_subscriptions_date() {
        // The register answer's `expires_at` is not authoritative and may be
        // 0: the date the user sees comes from the signed subscription read.
        let mut server = mockito::Server::new_async().await;
        let expires_at = now_secs() + 30 * 86_400;
        let (_baseline, after) =
            subscription_before_and_after_register(&mut server, expires_at).await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(r#"{"expires_at":0,"added_secs":2592000}"#)
            .create_async()
            .await;
        let seed = [74u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let submission = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect("a register answering no expiry is still a success");

        assert_eq!(submission.new_expiry.timestamp() as u64, expires_at);
        assert_eq!(submission.time_added, 2_592_000);
        after.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_register_whose_subscription_cannot_be_read_is_an_error_not_a_date() {
        let mut server = mockito::Server::new_async().await;
        let _subscription = server
            .mock("GET", "/v1/subscription")
            .with_status(503)
            .create_async()
            .await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(201)
            .with_body(format!(
                r#"{{"expires_at":{},"added_secs":2592000}}"#,
                now_secs() + 30 * 86_400
            ))
            .create_async()
            .await;
        let seed = [75u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect_err("no date is reported when the subscription cannot be read");

        assert!(
            matches!(&err, rest::Error::ApiError(code, _) if code.as_u16() == 503),
            "got {err:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn conflict_after_lost_response_reports_success_when_expiry_advanced() {
        // Attempt 1 landed but its response was lost; the replay 409s
        // although the account WAS credited.
        let mut server = mockito::Server::new_async().await;
        let expires_at = now_secs() + 30 * 86_400;
        let _sub_baseline = server
            .mock("GET", "/v1/subscription")
            .with_status(404)
            .expect(1)
            .create_async()
            .await;
        let _sub_after = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(format!(r#"{{"expires_at":{expires_at}}}"#))
            .create_async()
            .await;
        let _r503 = server
            .mock("POST", "/v1/register")
            .with_status(503)
            .expect(1)
            .create_async()
            .await;
        let _r409 = server
            .mock("POST", "/v1/register")
            .with_status(409)
            .with_body(r#"{"error":"voucher already redeemed"}"#)
            .create_async()
            .await;
        let seed = [71u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let submission = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect("409 after a lost response with advanced expiry is a success");
        assert_eq!(submission.new_expiry.timestamp() as u64, expires_at);
        let now = now_secs();
        assert!(
            submission.time_added >= expires_at - now - 5
                && submission.time_added <= expires_at - now + 5,
            "time_added must approximate the credited duration, got {}",
            submission.time_added
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn conflict_without_prior_retry_propagates_voucher_used() {
        let mut server = mockito::Server::new_async().await;
        let _sub = server
            .mock("GET", "/v1/subscription")
            .with_status(404)
            .create_async()
            .await;
        let _r409 = server
            .mock("POST", "/v1/register")
            .with_status(409)
            .with_body(r#"{"error":"voucher already redeemed"}"#)
            .create_async()
            .await;
        let seed = [72u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect_err("a first-attempt 409 is a genuine already-used");
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409);
                assert_eq!(msg, mullvad_api::VOUCHER_USED);
            }
            other => panic!("expected ApiError(409, VOUCHER_USED), got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn conflict_after_retry_without_expiry_advance_propagates_voucher_used() {
        let mut server = mockito::Server::new_async().await;
        let expires_at = now_secs() + 10 * 86_400;
        let _sub = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(format!(r#"{{"expires_at":{expires_at}}}"#))
            .create_async()
            .await;
        let _r503 = server
            .mock("POST", "/v1/register")
            .with_status(503)
            .expect(1)
            .create_async()
            .await;
        let _r409 = server
            .mock("POST", "/v1/register")
            .with_status(409)
            .with_body(r#"{"error":"voucher already redeemed"}"#)
            .create_async()
            .await;
        let seed = [73u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .submit_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect_err("unchanged expiry means the voucher was spent elsewhere");
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409);
                assert_eq!(msg, mullvad_api::VOUCHER_USED);
            }
            other => panic!("expected ApiError(409, VOUCHER_USED), got {other:?}"),
        }
    }

    // ===================================================================
    // Voucher error mapping - locks down the substring matching against
    // the human-readable bodies emitted by
    // `warren_api::handlers::subscription::register`. Should the upstream
    // strings be edited, these tests fail loudly and prompt a sync of
    // the substrings in `map_voucher_register_error`.
    // ===================================================================

    fn server_status(status: u16, body: &str) -> warren_api::ClientError {
        warren_api::ClientError::ServerStatus {
            status,
            body: body.to_owned(),
        }
    }

    #[test]
    fn map_voucher_register_error_unknown_voucher_400_maps_invalid_voucher() {
        let err = super::map_voucher_register_error(server_status(
            400,
            r#"{"error":"voucher unknown or invalid"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 400);
                assert_eq!(msg, mullvad_api::INVALID_VOUCHER);
            }
            other => panic!("expected ApiError(400, INVALID_VOUCHER), got {other:?}"),
        }
    }

    #[test]
    fn map_voucher_register_error_cancelled_410_maps_voucher_expired() {
        // A revoked voucher is "no longer valid", not "wrong code": the
        // user typed it correctly and must not be sent into retype loops.
        let err = super::map_voucher_register_error(server_status(
            410,
            r#"{"error":"voucher was cancelled by the admin"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 410);
                assert_eq!(msg, mullvad_api::VOUCHER_EXPIRED);
            }
            other => panic!("expected ApiError(410, VOUCHER_EXPIRED), got {other:?}"),
        }
    }

    #[test]
    fn map_voucher_register_error_already_redeemed_409_maps_voucher_used() {
        let err = super::map_voucher_register_error(server_status(
            409,
            r#"{"error":"voucher already redeemed"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409);
                assert_eq!(msg, mullvad_api::VOUCHER_USED);
            }
            other => panic!("expected ApiError(409, VOUCHER_USED), got {other:?}"),
        }
    }

    #[test]
    fn map_voucher_register_error_exhausted_409_maps_voucher_used() {
        // A multi-account voucher whose redemption quota is reached can
        // no longer be redeemed: the user must see "already used", not a
        // generic "an error occurred".
        let err = super::map_voucher_register_error(server_status(
            409,
            r#"{"error":"voucher redemption limit reached"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409);
                assert_eq!(msg, mullvad_api::VOUCHER_USED);
            }
            other => panic!("expected ApiError(409, VOUCHER_USED), got {other:?}"),
        }
    }

    #[test]
    fn map_voucher_register_error_expired_410_maps_voucher_expired() {
        let err =
            super::map_voucher_register_error(server_status(410, r#"{"error":"voucher expired"}"#));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 410);
                assert_eq!(msg, mullvad_api::VOUCHER_EXPIRED);
            }
            other => panic!("expected ApiError(410, VOUCHER_EXPIRED), got {other:?}"),
        }
    }

    #[test]
    fn a_register_refusal_it_cannot_name_carries_the_status_and_no_server_body() {
        // A server body may echo identity material, and this message reaches
        // the daemon log and the GUI: only the status survives. Nor may it
        // pass for a legacy voucher code.
        let err = super::map_voucher_register_error(server_status(
            409,
            r#"{"error":"pubkey already registered","pubkey":"wbSECRETADDRESS"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409);
                assert_eq!(msg, "warren-api 409");
            }
            other => panic!("expected ApiError(409, status only), got {other:?}"),
        }
    }

    #[test]
    fn an_account_call_refusal_carries_the_status_and_no_server_body() {
        let err = super::map_client_error(server_status(
            403,
            r#"{"error":"forbidden","ip":"198.51.100.7"}"#,
        ));
        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 403);
                assert_eq!(msg, "warren-api 403");
            }
            other => panic!("expected ApiError(403, status only), got {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_get_data_refuses_a_mismatched_account() {
        // Defense in depth for the identity-desync class of bug: serving
        // the signing identity's balance labeled with a DIFFERENT
        // requested account silently masks a signer/device divergence
        // (the GUI shows another wallet's subscription as the user's).
        // The backend must refuse loudly and send NO request.
        let mut server = mockito::Server::new_async().await;
        let sub = server
            .mock("GET", "/v1/subscription")
            .with_status(200)
            .with_body(r#"{"expires_at":1700000000}"#)
            .expect(0)
            .create_async()
            .await;
        let seed = [73u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .get_data(address_for_seed([74u8; 32]))
            .await
            .expect_err("a mismatched account must be refused");

        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409, "desync surfaces as a conflict");
                assert_eq!(msg, mullvad_api::WARREN_IDENTITY_DESYNC);
            }
            other => panic!("expected ApiError(409, WARREN_IDENTITY_DESYNC), got {other:?}"),
        }
        sub.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_submit_voucher_refuses_a_mismatched_account_before_pulling() {
        // If the identity check ran AFTER the wpid pull, the single-use
        // server-side mapping would be consumed and the PAID voucher
        // registered under the signing identity instead of the account
        // the user sees. No HTTP traffic may happen for a mismatched
        // account.
        let mut server = mockito::Server::new_async().await;
        let pull = server
            .mock(
                "GET",
                mockito::Matcher::Regex("^/v1/checkout/.*".to_owned()),
            )
            .expect(0)
            .create_async()
            .await;
        let register = server
            .mock("POST", "/v1/register")
            .expect(0)
            .create_async()
            .await;
        let seed = [75u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));
        let wpid = "aaaabbbbccccddddeeeeffff00001111".to_owned();

        let err = backend
            .submit_voucher(address_for_seed([76u8; 32]), wpid)
            .await
            .expect_err("a mismatched account must be refused");

        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409, "desync surfaces as a conflict");
                assert_eq!(msg, mullvad_api::WARREN_IDENTITY_DESYNC);
            }
            other => panic!("expected ApiError(409, WARREN_IDENTITY_DESYNC), got {other:?}"),
        }
        pull.assert_async().await;
        register.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warren_remote_delete_account_refuses_a_mismatched_account() {
        // Deleting under a desync would erase the signing identity's
        // account server-side while the user believes they are deleting
        // the displayed one: destructive, so the guard applies here too.
        let mut server = mockito::Server::new_async().await;
        let del = server
            .mock("DELETE", "/v1/account")
            .expect(0)
            .create_async()
            .await;
        let seed = [77u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let err = backend
            .delete_account(address_for_seed([78u8; 32]))
            .await
            .expect_err("a mismatched account must be refused");

        match err {
            rest::Error::ApiError(code, msg) => {
                assert_eq!(code.as_u16(), 409, "desync surfaces as a conflict");
                assert_eq!(msg, mullvad_api::WARREN_IDENTITY_DESYNC);
            }
            other => panic!("expected ApiError(409, WARREN_IDENTITY_DESYNC), got {other:?}"),
        }
        del.assert_async().await;
    }

    #[test]
    fn map_voucher_register_error_bad_clock_maps_aborted() {
        // Any non-`ServerStatus` warren-api error (transport, serde,
        // system clock pre-epoch, …) is infra down - must map to
        // `Aborted` to align with the convention of [`map_client_error`].
        // `BadClock` is a convenient no-arg variant for unit testing the
        // catch-all arm.
        let err = super::map_voucher_register_error(warren_api::ClientError::BadClock);
        match err {
            rest::Error::Aborted => {}
            other => panic!("expected Aborted, got {other:?}"),
        }
    }

    // ===================================================================
    // The GUI collects a purchase in two steps: it asks for the pulled
    // voucher, seals it in its own store, and only then redeems it, so the
    // only copy of a paid secret never lives in this process alone.
    // ===================================================================

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pulled_voucher_is_handed_back_again_without_a_second_pull() {
        // The pull is single-use on the server: a GUI that lost the first
        // answer (it crashed before sealing it) must still get the voucher.
        let mut server = mockito::Server::new_async().await;
        let wpid = "1111222233334444555566667777aaaa";
        let pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let seed = [80u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        for _ in 0..2 {
            let pulled = backend
                .pull_purchase_voucher(pubkey_ss58.clone(), claim_code(wpid))
                .await
                .expect("the pull succeeds");
            assert_eq!(
                pulled.as_deref().map(String::as_str),
                Some("XXXX-YYYY-ZZZZ-WWWW")
            );
        }
        pull.assert_async().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_kept_copy_answers_only_the_purchase_s_own_pull_secret() {
        // The wpid travels in URLs and proves nothing: the copy
        // kept after the pull is handed back against the same secret as the
        // server's pull, and a wrong one reads like the server's single 404.
        let mut server = mockito::Server::new_async().await;
        let wpid = "5555666677778888999900001111eeee";
        let _pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .match_body(pull_body())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .expect(1)
            .create_async()
            .await;
        let seed = [85u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));
        backend
            .pull_purchase_voucher(pubkey_ss58.clone(), claim_code(wpid))
            .await
            .expect("the pull succeeds");

        let guessed = backend
            .pull_purchase_voucher(pubkey_ss58, format!("{wpid}{}", "cd".repeat(32)))
            .await
            .expect("a wrong secret is an answer, not a failure");

        assert!(guessed.is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_purchase_not_settled_yet_has_no_voucher_to_hand_back() {
        let mut server = mockito::Server::new_async().await;
        let wpid = "2222333344445555666677778888bbbb";
        let _pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .with_status(404)
            .create_async()
            .await;
        let seed = [81u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let pulled = backend
            .pull_purchase_voucher(address_for_seed(seed), claim_code(wpid))
            .await
            .expect("a 404 is an answer, not a failure");

        assert!(pulled.is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pull_for_another_wallet_or_of_a_non_claim_sends_nothing() {
        let mut server = mockito::Server::new_async().await;
        let pull = server
            .mock(
                "POST",
                mockito::Matcher::Regex("^/v1/checkout/.*".to_owned()),
            )
            .expect(0)
            .create_async()
            .await;
        let seed = [82u8; 32];
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));

        let desync = backend
            .pull_purchase_voucher(
                address_for_seed([83u8; 32]),
                claim_code("3333444455556666777788889999cccc"),
            )
            .await
            .expect_err("a mismatched account is refused");
        let not_a_claim = backend
            .pull_purchase_voucher(address_for_seed(seed), "AAAA-BBBB-CCCC-DDDD".to_owned())
            .await
            .expect_err("a voucher is not a purchase to collect");

        assert!(
            matches!(&desync, rest::Error::ApiError(_, msg) if msg == mullvad_api::WARREN_IDENTITY_DESYNC),
            "{desync:?}"
        );
        assert!(
            matches!(&not_a_claim, rest::Error::ApiError(_, msg) if msg == mullvad_api::INVALID_VOUCHER),
            "{not_a_claim:?}"
        );
        pull.assert_async().await;
    }

    async fn pulled_then_redeemed(register_status: usize, register_body: &str) -> Vec<String> {
        let mut server = mockito::Server::new_async().await;
        let wpid = "4444555566667777888899990000dddd";
        let _pull = server
            .mock("POST", format!("/v1/checkout/{wpid}/voucher").as_str())
            .with_status(200)
            .with_body(r#"{"voucher_secret":"XXXX-YYYY-ZZZZ-WWWW"}"#)
            .create_async()
            .await;
        let _sub = server
            .mock("GET", "/v1/subscription")
            .with_status(404)
            .create_async()
            .await;
        let _register = server
            .mock("POST", "/v1/register")
            .with_status(register_status)
            .with_body(register_body)
            .create_async()
            .await;
        let seed = [84u8; 32];
        let pubkey_ss58 = address_for_seed(seed);
        let backend = WarrenRemoteAccountBackend::new(client_with_seed(&mut server, seed));
        backend
            .pull_purchase_voucher(pubkey_ss58.clone(), claim_code(wpid))
            .await
            .expect("the pull succeeds");

        let _ = backend
            .submit_voucher(pubkey_ss58, "XXXX-YYYY-ZZZZ-WWWW".to_owned())
            .await;
        cached_secrets(&backend)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_copy_of_a_pulled_voucher_goes_with_its_redemption() {
        let now = now_secs();
        let left = pulled_then_redeemed(
            201,
            &format!(
                r#"{{"expires_at":{},"added_secs":2592000}}"#,
                now + 2_592_000
            ),
        )
        .await;

        assert!(left.is_empty(), "{left:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_copy_of_a_pulled_voucher_goes_with_a_verdict_on_it() {
        let left = pulled_then_redeemed(400, r#"{"error":"voucher unknown or invalid"}"#).await;

        assert!(left.is_empty(), "{left:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_copy_of_a_pulled_voucher_outlives_a_ban() {
        let left = pulled_then_redeemed(
            403,
            r#"{"error":"banned","reason_code":"port_forwarding_abuse"}"#,
        )
        .await;

        assert_eq!(left, vec!["XXXX-YYYY-ZZZZ-WWWW"]);
    }
}

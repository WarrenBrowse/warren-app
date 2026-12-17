//! Warren account / subscription FFI for iOS.
//!
//! Real implementations over the SDK's `warren_api::WarrenApiClient`
//! (warren-sdk-rs), the same signed warren-api client Android drives via
//! `warren-jni` and the desktop daemon drives via
//! `WarrenRemoteAccountBackend`. These replace the legacy Mullvad
//! account-number REST flows under `src/api_client/`: the Warren identity
//! is the wallet, not a Mullvad account number.
//!
//! Identity model: every call hands in the 32-byte wallet seed at the FFI
//! boundary, mirroring the seed-centric shape of `warren_wallet_ffi`. The
//! seed never escapes Rust and its stack copy is wrapped in `Zeroizing`.
//! Each call takes the kept client of that seed's wallet
//! (`crate::warren_api_auth`), which authenticates under `/v2`: its
//! session, granted at the first signed call, serves the calls after it.
//!
//! Wire model (lockstep with Android `warren-jni` + daemon backend):
//! - subscription: signed `GET /v1/subscription`  -> `{ expires_at }`
//! - voucher:      unsigned `POST /v1/register`, then the signed
//!   subscription read -> `{ expires_at }`
//! - delete:       signed `DELETE /v1/account`
//! - campaign:     signed `GET /v1/campaign/{id}/voucher` -> `{ code }`
//! - standing:     signed `GET /v1/account/standing` -> the envelope of
//!   `warren_standing::StandingStore::on_poll`
//!
//! Memory ownership: each call returns a heap `CString` holding a JSON
//! envelope. The caller MUST free it via `warren_wallet_free_mnemonic`
//! (documented type-agnostic: it reclaims any `CString` this crate
//! produces). Envelope shapes:
//! - `{"ok":true,"expires_at":<u64>}`            (subscription / voucher)
//! - `{"ok":true}`                               (delete, a 404 included)
//! - `{"ok":true,"code":"<code>"|null}`          (campaign lookup)
//! - `{"ok":false,"error":"<msg>"}`              (input / transport error)
//! - `{"ok":false,"error":"<msg>","status":<u16>}` (server non-2xx; the
//!   Swift side maps `status` to a localized message; the response body
//!   is deliberately NOT surfaced because a 4xx body can echo request
//!   context).
//! - `{"ok":false,"error":"banned","ban":{"reason":..,"lapses_at_unix_secs":N|null}}`
//!   (the wallet is banned: `warren_standing::ban_refusal_envelope`).
//!
//! Blocking: each call `block_on`s the shared iOS tokio runtime. The
//! Swift facade (`WarrenAccountClient`) invokes them off the main thread.

#![cfg(target_os = "ios")]

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use serde_json::json;
use warren_api::reqwest_transport::ReqwestTransport;
use warren_api::{ClientError, PubkeySs58, WarrenApiClient};
use warren_identity::WarrenIdentity;
use zeroize::Zeroizing;

const SEED_LEN: usize = 32;

/// Reads a 32-byte seed into a zeroizing buffer. Returns `None` when
/// `seed` is null.
///
/// # Safety
/// `seed`, when non-null, must point to at least `SEED_LEN` readable
/// bytes.
unsafe fn read_seed(seed: *const u8) -> Option<Zeroizing<[u8; SEED_LEN]>> {
    if seed.is_null() {
        return None;
    }
    let mut buf = Zeroizing::new([0u8; SEED_LEN]);
    // SAFETY: `seed` points to at least SEED_LEN readable bytes (precondition).
    unsafe {
        std::ptr::copy_nonoverlapping(seed, buf.as_mut_ptr(), SEED_LEN);
    }
    Some(buf)
}

/// Allocates a heap `CString` from `s`, returning null when `s` contains
/// an interior NUL (never the case for our JSON envelopes).
fn into_cstring(s: String) -> *mut c_char {
    match CString::new(s) {
        Ok(c) => c.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// `{"ok":true,"expires_at":<u64>}` envelope.
fn ok_expiry_json(expires_at: u64) -> *mut c_char {
    into_cstring(json!({ "ok": true, "expires_at": expires_at }).to_string())
}

/// `{"ok":false,"error":"<msg>"}` envelope for input / runtime errors.
fn err_input_json(msg: &str) -> *mut c_char {
    into_cstring(json!({ "ok": false, "error": msg }).to_string())
}

/// `{"ok":false,...}` envelope for a [`ClientError`]. The server status
/// is surfaced (when present) so Swift can map it to a localized message;
/// the raw response body is never surfaced. A ban refusal (warren-core doc
/// 105 §5.3) gets its typed envelope, the one Android reads too: Swift
/// shows the suspension, keeps the voucher and leaves a StoreKit transaction
/// unfinished for after the ban.
fn err_client_json(err: &ClientError) -> *mut c_char {
    warren_standing::api_auth::note(err);
    if let Some(ban) = warren_standing::Ban::from_client_error(err) {
        return into_cstring(warren_standing::ban_refusal_envelope(&ban).to_string());
    }
    let value = match err {
        ClientError::ServerStatus { status, .. } => {
            json!({ "ok": false, "error": err.to_string(), "status": status })
        }
        // The blocked update screen takes over (`warren_account_update_required`).
        ClientError::UpdateRequired => {
            json!({ "ok": false, "error": "update_required", "update_required": true })
        }
        _ => json!({ "ok": false, "error": err.to_string() }),
    };
    into_cstring(value.to_string())
}

/// The kept client of the seed's wallet, under authentication `/v2`
/// (`crate::warren_api_auth`): the caller hands in the current seed on
/// every call, and a call with another wallet's seed gets that wallet's.
fn client_for_seed(seed: &[u8; SEED_LEN]) -> std::sync::Arc<WarrenApiClient<ReqwestTransport>> {
    crate::warren_api_auth::wallet_client(seed)
}

/// Whether the API refused this build's authentication for the account
/// (HTTP 401 `update_required`): in this process, or kept in the App Group
/// container by an earlier launch of this build or by the extension
/// (`warren_device_configure`). The app then shows the blocked update screen
/// with the `account_update_required` wording. An update of the app, or a
/// call the API accepts again, lowers it.
#[unsafe(no_mangle)]
pub extern "C" fn warren_account_update_required() -> bool {
    warren_standing::api_auth::update_required()
}

/// Whether the API answered `account_closed` for the wallet at the SS58
/// `address`: its account moved to another recovery phrase. In this process,
/// or kept in the App Group container by the extension or an earlier launch
/// (`warren_device_configure`). Reads the record and sends nothing; the app
/// then logs the wallet out and the login screen says why. A null or
/// undecodable address names no closed wallet.
///
/// # Safety
/// `address`, when non-null, must point to a NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_closed(address: *const c_char) -> bool {
    if address.is_null() {
        return false;
    }
    // SAFETY: non-null, and the caller guarantees a NUL-terminated string.
    let address = unsafe { CStr::from_ptr(address) };
    crate::ffi_guard(false, || {
        address.to_str().is_ok_and(|address| {
            warren_standing::api_auth::closed_accounts().is_address_closed(address)
        })
    })
}

/// Signed `GET /v1/subscription`. Returns the wallet's subscription
/// expiry as `{"ok":true,"expires_at":<unix secs>}` or an error envelope.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes. The
/// returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_get_subscription(seed: *const u8) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        match handle.block_on(client.subscription()) {
            Ok(resp) => ok_expiry_json(resp.expires_at),
            Err(error) => err_client_json(&error),
        }
    })
}

/// Signed `POST /v1/payments/apple/init`. Mints an ephemeral payment
/// session bound to the wallet pubkey and returns the session UUID the
/// app must pass to StoreKit as the `appAccountToken`. Returns
/// `{"ok":true,"app_account_token":"<uuid>"}` or an error envelope.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes. The
/// returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_storekit_init(seed: *const u8) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        match handle.block_on(client.init_apple_payment()) {
            Ok(resp) => into_cstring(
                json!({ "ok": true, "app_account_token": resp.app_account_token }).to_string(),
            ),
            Err(error) => err_client_json(&error),
        }
    })
}

/// Signed `POST /v1/payments/apple/check`. Uploads the StoreKit 2
/// signed transaction JWS so the backend can verify it against Apple's
/// root CA and credit the wallet's subscription. Returns
/// `{"ok":true,"expires_at":<unix secs>}` or an error envelope. The JWS
/// is never logged.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes;
/// `jws`, when non-null, must be a valid null-terminated C string. The
/// returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_storekit_check(
    seed: *const u8,
    jws: *const c_char,
) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        if jws.is_null() {
            return err_input_json("null jws");
        }
        // SAFETY: `jws` is a valid null-terminated C string (precondition).
        let jws_transaction = match unsafe { CStr::from_ptr(jws) }.to_str() {
            Ok(s) => s.to_owned(),
            Err(_) => return err_input_json("jws is not valid UTF-8"),
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        match handle.block_on(client.check_apple_payment(&jws_transaction)) {
            Ok(resp) => ok_expiry_json(resp.expires_at),
            Err(error) => err_client_json(&error),
        }
    })
}

/// Unsigned `POST /v1/register`. Binds the wallet pubkey to a new
/// subscription via a voucher secret, then reads the expiry back from the
/// signed `GET /v1/subscription` (the register answer's own is not
/// authoritative). Returns `{"ok":true,"expires_at":<unix secs>}` or an
/// error envelope, also when the voucher was redeemed but the read-back kept
/// failing. An empty `voucher` asks for the server's beta auto-voucher. The
/// voucher secret is never logged.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes;
/// `voucher`, when non-null, must be a valid null-terminated C string.
/// The returned pointer must be freed once via
/// `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_redeem_voucher(
    seed: *const u8,
    voucher: *const c_char,
) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        if voucher.is_null() {
            return err_input_json("null voucher");
        }
        // SAFETY: `voucher` is a valid null-terminated C string (precondition).
        let voucher_secret = match unsafe { CStr::from_ptr(voucher) }.to_str() {
            Ok(s) => s.to_owned(),
            Err(_) => return err_input_json("voucher is not valid UTF-8"),
        };
        let identity = WarrenIdentity::from_signing_key(warren_identity::derive_node_key(&seed));
        let pubkey_ss58 = match PubkeySs58::try_from(identity.address().as_str()) {
            Ok(pubkey) => pubkey,
            Err(error) => return err_input_json(&format!("invalid pubkey: {error}")),
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        // `register` is unsigned (the pubkey travels in the body); the
        // client identity is only used by SIGNED methods, so building it
        // from the real seed here is harmless and avoids a separate
        // unsigned-only client type.
        let client = client_for_seed(&seed);
        let req = crate::warren_register::register_request(pubkey_ss58, voucher_secret);
        match handle.block_on(crate::warren_register::register_then_read_expiry(
            &*client,
            &req,
            std::time::Duration::from_secs(2),
        )) {
            Ok(redeemed) => ok_expiry_json(redeemed.expires_at),
            Err(error) => err_client_json(&error),
        }
    })
}

/// Signed `GET /v1/campaign/{campaign_id}/voucher`. Returns the production
/// voucher code this account was pre-assigned when the campaign was
/// published, as `{"ok":true,"code":"<code>"}`; `{"ok":true,"code":null}`
/// when the account is outside the cohort (the server's `404`, a normal and
/// quiet outcome); an error envelope when the lookup failed, which the caller
/// retries rather than reading as "you were never eligible".
///
/// The offer itself rides `GET /v1/announcements`, a document byte-identical
/// for every caller, which is what keeps the server from learning who asks
/// about what. A per-account value cannot ride that document, so it comes from
/// here, behind the same wallet signature that guards `/v1/subscription`. The
/// call is a pure server-side lookup that never mints and never assigns, so
/// repeating it is always safe and can never drain the pool.
///
/// The code is a bearer token worth a month of service: it goes to the
/// account's own screen and nowhere else, never to a log, an error or a
/// problem report.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes;
/// `campaign_id`, when non-null, must be a valid null-terminated C string.
/// The returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_campaign_voucher(
    seed: *const u8,
    campaign_id: *const c_char,
) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        if campaign_id.is_null() {
            return err_input_json("null campaign id");
        }
        // SAFETY: `campaign_id` is a valid null-terminated C string (precondition).
        let campaign = match unsafe { CStr::from_ptr(campaign_id) }.to_str() {
            Ok(s) => s.to_owned(),
            Err(_) => return err_input_json("campaign id is not valid UTF-8"),
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        match handle.block_on(client.campaign_voucher(&campaign)) {
            // `code` is serialized by serde_json, never spliced into the
            // envelope by hand, and nothing on this path logs it.
            Ok(code) => into_cstring(json!({ "ok": true, "code": code }).to_string()),
            Err(error) => err_client_json(&error),
        }
    })
}

/// Signed `DELETE /v1/account`. Permanently deletes the wallet's
/// subscription server-side. Returns `{"ok":true}` or an error envelope.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes. The
/// returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_delete(seed: *const u8) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        deletion_envelope(&handle.block_on(client.delete_account()))
    })
}

/// `{"ok":true}` once the server holds nothing of the account, a 404
/// included (the rule Android reads too,
/// [`warren_standing::account_deletion::deleted`]); the error envelope of the
/// refusal otherwise, on which the app keeps the wallet.
fn deletion_envelope(answer: &Result<(), ClientError>) -> *mut c_char {
    match answer {
        Err(error) if !warren_standing::account_deletion::deleted(answer) => err_client_json(error),
        _ => into_cstring(json!({ "ok": true }).to_string()),
    }
}

/// Reads the ledger directory argument of the standing calls.
///
/// # Safety
/// `dir`, when non-null, must be a valid null-terminated C string.
unsafe fn read_dir(dir: *const c_char) -> Option<std::path::PathBuf> {
    if dir.is_null() {
        return None;
    }
    // SAFETY: `dir` is a valid null-terminated C string (precondition).
    let dir = unsafe { CStr::from_ptr(dir) }.to_str().ok()?;
    (!dir.is_empty()).then(|| std::path::PathBuf::from(dir))
}

/// Signed `GET /v1/account/standing`: the wallet's
/// live port-forward strikes with their case references, the ban with its
/// lapse, and the strikes this device has not warned about yet, each exactly
/// once. Which strikes were announced is remembered in a ledger of digests in
/// `ledger_dir`, the app's own container.
///
/// Returns the envelope `warren_standing::StandingStore::on_poll` documents,
/// `{"ok":..,"reported":..,"standing":..,"new_strikes":[..]}`: `reported` is
/// false on an API that does not serve the standing yet, which is quiet. The
/// case references and ports go to the account's own screens and nowhere
/// else, never to a log.
///
/// # Safety
/// `seed`, when non-null, must point to at least 32 readable bytes;
/// `ledger_dir`, when non-null, must be a valid null-terminated C string. The
/// returned pointer must be freed once via `warren_wallet_free_mnemonic`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_standing(
    seed: *const u8,
    ledger_dir: *const c_char,
) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        // SAFETY: `seed` upholds the documented precondition.
        let Some(seed) = (unsafe { read_seed(seed) }) else {
            return err_input_json("null seed");
        };
        // SAFETY: `ledger_dir` upholds the documented precondition.
        let Some(dir) = (unsafe { read_dir(ledger_dir) }) else {
            return err_input_json("null ledger directory");
        };
        let handle = match crate::warren_ios_runtime() {
            Ok(handle) => handle,
            Err(error) => return err_input_json(&format!("runtime unavailable: {error}")),
        };
        let client = client_for_seed(&seed);
        let wallet_pubkey = warren_identity::derive_node_key(&seed)
            .verifying_key()
            .to_bytes();
        let result = warren_standing::api_auth::noted(handle.block_on(client.account_standing()));
        if let Err(ClientError::ServerStatus { status, .. }) = &result
            && *status != 404
        {
            // The status only: the body may echo identity material.
            tracing::warn!(status, "account standing refused by the server");
        }
        into_cstring(crate::warren_standing_ffi::app_store(&dir).on_poll(
            &wallet_pubkey,
            result,
            now_unix_secs(),
        ))
    })
}

/// The wallet left this device: forgets its standing and which of its strikes
/// were announced, the ledger in `ledger_dir` included.
///
/// # Safety
/// `ledger_dir`, when non-null, must be a valid null-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_account_standing_forget(ledger_dir: *const c_char) {
    crate::ffi_guard((), || {
        // SAFETY: `ledger_dir` upholds the documented precondition.
        if let Some(dir) = unsafe { read_dir(ledger_dir) } {
            crate::warren_standing_ffi::app_store(&dir).forget();
        }
    })
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(answer: &Result<(), ClientError>) -> serde_json::Value {
        let raw = deletion_envelope(answer);
        assert!(!raw.is_null());
        // SAFETY: `raw` was produced by `into_cstring` and is reclaimed once.
        let text = unsafe { CString::from_raw(raw) };
        serde_json::from_str(text.to_str().expect("utf-8")).expect("json")
    }

    fn status(status: u16) -> Result<(), ClientError> {
        Err(ClientError::ServerStatus {
            status,
            body: String::new(),
        })
    }

    #[test]
    fn an_account_the_server_held_no_subscription_for_reads_as_deleted() {
        assert_eq!(envelope(&status(404)), json!({ "ok": true }));
    }

    #[test]
    fn a_refused_deletion_carries_the_server_status_and_nothing_reads_it_as_deleted() {
        let refused = envelope(&status(503));

        assert_eq!(refused["ok"], json!(false));
        assert_eq!(refused["status"], json!(503));
    }
}

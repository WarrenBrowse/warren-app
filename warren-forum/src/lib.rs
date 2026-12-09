//! Community-forum wallet login (`POST /v1/forum/login`),
//! in-app bug report (`POST /v1/forum/report`) and the forum page's
//! attach-logs upload (`POST /v1/forum/attach-logs`), the shared, host-tested
//! logic behind both mobile FFI crates.
//!
//! A `warren://forum-login?sid=..&host=..` deep link asks the app to prove wallet
//! ownership to the connect provider. On both Android (`warren-jni`) and iOS
//! (`warren-ios`) the request is signed AND sent inside Rust (like every other
//! signed call), so only the opaque `sid` and the connect `host` cross the FFI
//! boundary and the wallet signature never surfaces to Kotlin / Swift. This
//! crate owns everything that decides the wire bytes, validates the deep-link
//! inputs, and maps the outcome, single-sourced so the two platforms cannot
//! drift; each FFI crate supplies the tokio runtime + transport that executes
//! the POST, and the `SigningKey` derived from its own secret store.

#![forbid(unsafe_code)]

pub mod digest;
pub mod session;

pub use session::{
    AUDIENCE_FORUM, ForumAuth, ForumCaller, ForumSessions, ForumSigner, SendError,
    SessionCredential, build_session_login_request, send_authenticated,
};
use warren_identity::signing::sign_request;

/// True iff `host` is the allowlisted connect host: the one the product table
/// names for the compiled environment. A hard allowlist: a hostile link must
/// not be able to point the wallet-signed request at an attacker-controlled
/// server (mirrors the desktop `ALLOWED_CONNECT_HOSTS`).
#[must_use]
pub fn is_allowed_connect_host(host: &str) -> bool {
    host == connect_host()
}

/// The allowlisted connect host, for the flows that carry no deep link (the
/// in-app report, the sign-in code typed by hand).
#[must_use]
pub fn connect_host() -> &'static str {
    warren_product_env::CONNECT_HOST
}

/// True iff `sid` is exactly 32 lowercase hex chars (the forum SSO session id
/// shape; mirrors the desktop `parseForumLoginUrl` guard).
#[must_use]
pub fn is_valid_sid(sid: &str) -> bool {
    sid.len() == 32
        && sid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A sign-in code as a person types it: the 32 hex characters of the session
/// id, in any case, with any spaces or dashes a display may have grouped them
/// with. Returns the canonical sid, or `None` for anything else.
#[must_use]
pub fn normalize_sign_in_code(typed: &str) -> Option<String> {
    let cleaned: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    is_valid_sid(&cleaned).then_some(cleaned)
}

/// Build the best-effort cancel URL `POST /v1/session/<sid>/cancel`, or `None`
/// if `host`/`sid` are invalid. Tells the connect provider the user declined so
/// the waiting browser page unblocks instead of polling to timeout (mirrors the
/// desktop `cancelForumLogin`). Unsigned: it carries no wallet material.
#[must_use]
pub fn build_cancel_url(sid: &str, host: &str) -> Option<String> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) {
        return None;
    }
    Some(format!("https://{host}/v1/session/{sid}/cancel"))
}

/// The unsigned status URL `GET /v1/session/<sid>/status` the browser polls.
/// The app reads it once before signing: a `Date` header from the connect
/// host is a trusted clock to correct its own against, and a session already
/// gone is told apart from a refused signature before a signature is spent.
#[must_use]
pub fn build_status_url(sid: &str, host: &str) -> Option<String> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) {
        return None;
    }
    Some(format!("https://{host}/v1/session/{sid}/status"))
}

/// A signed request, transport-agnostic so the byte construction (host-tested)
/// and the network execution (per-platform, FFI-only) stay separable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedForumRequest {
    /// Absolute request URL.
    pub url: String,
    /// Header name/value pairs: `Content-Type` plus the four `X-Warren-*` auth
    /// headers, ready to attach verbatim.
    pub headers: Vec<(String, String)>,
    /// The canonical request body bytes: what was signed is what is sent.
    pub body: Vec<u8>,
}

/// Largest gzipped report a signed request carries. The broker caps the
/// base64 FIELD, not the gzip (warren-connect `MAX_LOG_GZ_B64_CHARS`,
/// 16,000,000 characters, 413 over it), and base64 spends 4 characters per 3
/// bytes, so this is that cap translated: 12,000,000 bytes fill the field
/// exactly and one more byte overflows it. `12 * 1024 * 1024` was the earlier
/// reading and sat 777,216 characters over, so an at-cap report was signed,
/// uploaded whole and then refused. The desktop `MAX_LOG_GZ_BYTES`, the
/// daemon's `sign_forum_attach_logs` gate and the Android
/// `WarrenSupportReporterImpl` carry the same derivation.
pub const MAX_LOG_GZ_BYTES: usize = 16_000_000 / 4 * 3;

/// Failure building a signed request. Deliberately coarse: the caller maps it
/// to an outcome, and no cause with identity material is ever surfaced or
/// logged, so the messages name the class and never the value.
///
/// It is a `std::error::Error` so a consumer can attach it as a `#[source]`
/// and walk the chain (shared rule 20). The two impls are written by hand
/// rather than derived: this crate is the one every mobile FFI links, and its
/// dependency list is kept to what the wire format actually needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ForumRequestError {
    /// The host was not allowlisted, the sid was malformed, the report was
    /// not a JSON object, or the RNG / clock was unusable.
    Invalid,
    /// The gzipped report is over [`MAX_LOG_GZ_BYTES`]: the broker would
    /// refuse it (413), so the caller reports `TooLarge` without a round trip.
    LogTooLarge,
}

impl core::fmt::Display for ForumRequestError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "the request could not be built from what was given",
            Self::LogTooLarge => "the gzipped report is over the size the broker accepts",
        })
    }
}

impl std::error::Error for ForumRequestError {}

/// Build the signed forum-login request for `sid` against `host`, signing with
/// `signing_key` (each platform derives it from its own secret store: Android
/// from the mnemonic, iOS from the wallet seed), stamped with the device clock.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the host is not allowlisted, the `sid` is
/// malformed, or the OS RNG / clock is unavailable.
pub fn build_signed_request(
    auth: &impl ForumSigner,
    sid: &str,
    host: &str,
) -> Result<SignedForumRequest, ForumRequestError> {
    let timestamp = unix_secs_now().ok_or(ForumRequestError::Invalid)?;
    build_signed_request_at(auth, sid, host, timestamp)
}

/// [`build_signed_request`] with an explicit timestamp, for a caller that has
/// corrected the device clock against the server's (see
/// [`clock_offset_secs`]): the provider refuses a signature more than a minute
/// off its own clock, and a device that has never synchronised time is
/// otherwise refused on every attempt whatever the user does.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the host is not allowlisted, the `sid` is
/// malformed, or the OS RNG is unavailable.
pub fn build_signed_request_at(
    auth: &impl ForumSigner,
    sid: &str,
    host: &str,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    let nonce = nonce_16().ok_or(ForumRequestError::Invalid)?;
    build_signed_request_with_nonce(auth, sid, host, timestamp, nonce)
}

/// [`build_signed_request_at`] with the nonce supplied by the caller, so the
/// exact signature can be pinned by a golden vector (`forum_login_v1.json`).
/// The broker refuses a nonce it has already seen, so a production caller
/// goes through the minting twin and never reuses one.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the host is not allowlisted or the `sid`
/// is malformed.
pub(crate) fn build_signed_request_with_nonce(
    auth: &impl ForumSigner,
    sid: &str,
    host: &str,
    timestamp: u64,
    nonce: [u8; 16],
) -> Result<SignedForumRequest, ForumRequestError> {
    if !is_allowed_connect_host(host) {
        return Err(ForumRequestError::Invalid);
    }
    signed_post_with_nonce(
        auth,
        host,
        FORUM_LOGIN_PATH,
        login_body(sid)?,
        timestamp,
        nonce,
    )
}

/// The path the forum login approval is signed for and posted to.
pub const FORUM_LOGIN_PATH: &str = "/v1/forum/login";

/// The login form every client signs: the bound approval, whose answer carries
/// the one-time completion code (warren-connect `docs/FORUM-LOGIN-V2.md`). It
/// sits inside the signed bytes, so nobody relaying the request can strip it
/// and fall back to the form a relayed approval completes without the code.
pub const LOGIN_VERSION: u32 = 2;

/// The canonical body of a forum login approval for `sid`, compact with the
/// keys in ascending order: `{"login_version":2,"sid":"<sid>"}`. The one
/// serialisation every platform signs: the FFI crates through
/// [`build_signed_request`], the desktop daemon with its own signer over
/// [`FORUM_LOGIN_PATH`]. The sid is checked to its 32 lowercase hex shape,
/// so it needs no JSON escaping.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if `sid` is malformed.
pub fn login_body(sid: &str) -> Result<Vec<u8>, ForumRequestError> {
    if !is_valid_sid(sid) {
        return Err(ForumRequestError::Invalid);
    }
    Ok(format!("{{\"login_version\":{LOGIN_VERSION},\"sid\":\"{sid}\"}}").into_bytes())
}

/// Build the signed in-app report request. `report_json` is the report's
/// fields as one JSON object (the FFI caller assembles it from the form: the
/// field names are the connect contract's); `log_gz` is the gzipped redacted
/// problem report, attached as the `log_gz_b64` field when present. The body
/// is serialised exactly once here, so the signed bytes are the sent bytes.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if `report_json` is not a JSON object, if it
/// already carries a `log_gz_b64` field, or if the OS RNG is unavailable;
/// [`ForumRequestError::LogTooLarge`] if `log_gz` is over [`MAX_LOG_GZ_BYTES`].
pub fn build_signed_report_request(
    auth: &impl ForumSigner,
    report_json: &str,
    log_gz: Option<&[u8]>,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    let nonce = nonce_16().ok_or(ForumRequestError::Invalid)?;
    build_signed_report_request_with_nonce(auth, report_json, log_gz, timestamp, nonce)
}

/// The signed `POST` of new logs for one of the reporter's own topics
/// ([`FORUM_REPORT_LOGS_PATH`], body [`report_logs_body`]) to the product's
/// connect host, under `auth` and stamped `timestamp`.
///
/// # Errors
///
/// As [`report_logs_body`], and [`ForumRequestError::Invalid`] if the OS RNG
/// is unavailable.
pub fn build_signed_report_logs_request(
    auth: &impl ForumSigner,
    topic_id: u64,
    log_gz: &[u8],
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    let body = report_logs_body(topic_id, log_gz)?;
    signed_post(
        auth,
        warren_product_env::CONNECT_HOST,
        FORUM_REPORT_LOGS_PATH,
        body,
        timestamp,
    )
}

/// [`build_signed_report_request`] with the nonce supplied by the caller, for
/// the golden-vector replay; production callers mint one through the twin.
///
/// # Errors
///
/// As [`build_signed_report_request`], minus the RNG.
pub(crate) fn build_signed_report_request_with_nonce(
    auth: &impl ForumSigner,
    report_json: &str,
    log_gz: Option<&[u8]>,
    timestamp: u64,
    nonce: [u8; 16],
) -> Result<SignedForumRequest, ForumRequestError> {
    let body = report_body(report_json, log_gz)?;
    signed_post_with_nonce(
        auth,
        warren_product_env::CONNECT_HOST,
        FORUM_REPORT_PATH,
        body,
        timestamp,
        nonce,
    )
}

/// The path the in-app report is signed for and posted to.
pub const FORUM_REPORT_PATH: &str = "/v1/forum/report";

/// The canonical body of the in-app report: `report_json`'s fields plus
/// `log_gz` as the `log_gz_b64` field when present, serialised compact with
/// the keys in ascending order. The one serialisation every platform signs:
/// the FFI crates through [`build_signed_report_request`], the desktop daemon
/// with its own signer over [`FORUM_REPORT_PATH`].
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if `report_json` is not a JSON object or
/// already carries a `log_gz_b64` field; [`ForumRequestError::LogTooLarge`]
/// if `log_gz` is over [`MAX_LOG_GZ_BYTES`].
pub fn report_body(report_json: &str, log_gz: Option<&[u8]>) -> Result<Vec<u8>, ForumRequestError> {
    let mut report: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(report_json).map_err(|_| ForumRequestError::Invalid)?;
    if report.contains_key("log_gz_b64") {
        return Err(ForumRequestError::Invalid);
    }
    if let Some(gz) = log_gz {
        if gz.len() > MAX_LOG_GZ_BYTES {
            return Err(ForumRequestError::LogTooLarge);
        }
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, gz);
        report.insert("log_gz_b64".to_owned(), serde_json::Value::String(b64));
    }
    serde_json::to_vec(&serde_json::Value::Object(report)).map_err(|_| ForumRequestError::Invalid)
}

fn signed_post(
    auth: &impl ForumSigner,
    host: &str,
    path: &str,
    body: Vec<u8>,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    let nonce = nonce_16().ok_or(ForumRequestError::Invalid)?;
    signed_post_with_nonce(auth, host, path, body, timestamp, nonce)
}

/// The raw signed POST of `body` to `path` on `host`, with the caller's nonce:
/// the wallet signature of `/v1` or the session tag of authentication `/v2`
/// ([`ForumAuth`]), over the same method, path, stamp, nonce and body.
///
/// Crate-private on purpose: it signs for ANY host, so nothing outside this
/// module may reach it. Every wallet-signed flow the crate exposes puts
/// [`is_allowed_connect_host`] in front of it, which is what stops a hostile
/// deep link from steering a wallet signature at an attacker's server. The
/// golden-vector replay, which signs against the vector's synthetic host,
/// lives in `forum_login_vector_tests` inside the crate for the same reason.
///
/// # Errors
///
/// Never today; the `Result` keeps the signature of the minting twin, whose
/// one failure is the OS RNG.
pub(crate) fn signed_post_with_nonce(
    auth: &impl ForumSigner,
    host: &str,
    path: &str,
    body: Vec<u8>,
    timestamp: u64,
    nonce: [u8; 16],
) -> Result<SignedForumRequest, ForumRequestError> {
    let mut headers: Vec<(String, String)> = match auth.forum_auth() {
        ForumAuth::Wallet(signing_key) => {
            sign_request(signing_key, "POST", path, &body, timestamp, nonce)
                .headers()
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect()
        }
        ForumAuth::Session(session) => session
            .sign_request("POST", path, &body, timestamp, nonce)
            .headers()
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    };
    headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
    Ok(SignedForumRequest {
        url: format!("https://{host}{path}"),
        headers,
        body,
    })
}

/// The device clock's offset from the server's, in seconds, from the `Date`
/// header of a TLS-authenticated response of the connect host: positive when
/// the device is behind. Add it to the device time to stamp a request the
/// server's 60 s window accepts. `None` when the header does not parse.
#[must_use]
pub fn clock_offset_secs(date_header: &str, device_now: u64) -> Option<i64> {
    let server = httpdate::parse_http_date(date_header.trim()).ok()?;
    let server_secs = server.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(i64::try_from(server_secs).ok()? - i64::try_from(device_now).ok()?)
}

/// The device clock now, corrected by `offset_secs` (the value of
/// [`clock_offset_secs`], or zero when none was measured) under the SDK's
/// rule: only a device the server would refuse is corrected, and never more
/// than a quarter of an hour forward, so an answer dated in the future cannot
/// mint signatures that become valid later. `None` if the clock is before the
/// epoch.
#[must_use]
pub fn timestamp_with_offset(offset_secs: i64) -> Option<u64> {
    Some(warren_api::clock::corrected_timestamp(
        unix_secs_now()?,
        offset_secs,
    ))
}

/// What one unsigned read of the session's status (`GET /v1/session/{sid}/status`)
/// told the client before it signs. Shared by every mobile FFI so Android and
/// iOS make the same call from the same answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPreflight {
    /// The session still waits. `offset_secs` is the correction of
    /// [`clock_offset_secs`] read off the answer's `Date` header, zero when
    /// the answer carried no usable one.
    Pending {
        /// Server clock minus device clock, in seconds.
        offset_secs: i64,
    },
    /// The session is gone (404): expired, cancelled or already consumed.
    /// Signing would only spend a nonce.
    Gone,
    /// The read answered something else. The caller signs with the device
    /// clock and lets the provider decide, as before the preflight existed.
    Unknown,
}

/// Classes a status answer for the login preflight: `status` and the `Date`
/// header of the TLS-authenticated response, `device_now` the device clock at
/// the same moment. A transport failure never reaches this function; the
/// caller reports it as [`SessionPreflight::Unknown`] itself.
#[must_use]
pub fn classify_status_preflight(
    status: u16,
    date_header: Option<&str>,
    device_now: u64,
) -> SessionPreflight {
    match status {
        404 => SessionPreflight::Gone,
        200..=299 => SessionPreflight::Pending {
            offset_secs: date_header
                .and_then(|date| clock_offset_secs(date, device_now))
                .unwrap_or(0),
        },
        _ => SessionPreflight::Unknown,
    }
}

/// The forum identity an approved login carries back: the pairwise handle
/// (keyed derivation, so the client can learn it nowhere else) and the digest
/// slot the badge indexes. Mirrors the desktop `ForumIdentity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumIdentity {
    /// Proquint handle, `lusab-babad-dovok`.
    pub handle: String,
    /// Position in the broadcast activity digest; absent when the allocator
    /// had no room.
    pub notify_slot: Option<u32>,
}

/// True iff `handle` has the proquint shape the derivation produces (three
/// lowercase five-letter groups). Anything else is not ours and is dropped.
#[must_use]
pub fn is_forum_handle(handle: &str) -> bool {
    let groups: Vec<&str> = handle.split('-').collect();
    groups.len() == 3
        && groups
            .iter()
            .all(|g| g.len() == 5 && g.bytes().all(|b| b.is_ascii_lowercase()))
}

/// The identity out of an approved body, `None` when the body carries no
/// usable handle (an older provider): the login is still approved, the
/// identity is simply unknown, which is what the desktop does.
#[must_use]
pub fn parse_login_identity(body: &[u8]) -> Option<ForumIdentity> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let handle = value.get("handle")?.as_str()?;
    if !is_forum_handle(handle) {
        return None;
    }
    let notify_slot = value
        .get("notify_slot")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    Some(ForumIdentity {
        handle: handle.to_owned(),
        notify_slot,
    })
}

/// Why an attempt failed before or below the provider's verdict. Coarse by
/// design: it names a class for the log and the report, never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    /// The FFI runtime was not initialised.
    Runtime,
    /// The signed request could not be built (input or RNG).
    Build,
    /// The request never got an HTTP answer (DNS, connect, TLS, timeout, or a
    /// tunnel that swallowed it).
    Transport,
    /// A report carrying logs ran past its body-sized upload deadline: the
    /// uplink is too slow for this body, so the caller offers a resend
    /// without the logs (or the share sheet) instead of a generic failure.
    UploadTimeout,
    /// The provider answered with a status the outcome table does not name.
    Http(u16),
}

impl FailReason {
    /// The stable token the FFI envelope carries, e.g. `transport`, `http-502`.
    #[must_use]
    pub fn token(self) -> String {
        match self {
            FailReason::Runtime => "runtime".to_owned(),
            FailReason::Build => "build".to_owned(),
            FailReason::Transport => "transport".to_owned(),
            FailReason::UploadTimeout => "upload-timeout".to_owned(),
            FailReason::Http(status) => format!("http-{status}"),
        }
    }
}

/// What a bound approval hands back for the browser to finish the sign-in:
/// the one-time code, and on a same-device approval the handoff URL that
/// carries it to this device's default browser. Both are live credentials
/// for the rest of the session (five minutes at most): the crate's own copy
/// is zeroized on drop, nothing logs them, and `Debug` prints neither.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginCompletion {
    code: zeroize::Zeroizing<String>,
    handoff_url: Option<zeroize::Zeroizing<String>>,
}

impl LoginCompletion {
    /// The six-digit code the browser that opened the sign-in must present.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// `https://<connect host>/handoff#sid=<sid>&code=<code>`, validated
    /// against the allowlisted connect host, the sid of the approved login
    /// and the code; `None` on a cross-device approval or when the provider's
    /// URL failed validation.
    #[must_use]
    pub fn handoff_url(&self) -> Option<&str> {
        self.handoff_url.as_deref().map(String::as_str)
    }
}

impl core::fmt::Debug for LoginCompletion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LoginCompletion")
            .field("code", &"<redacted>")
            .field(
                "handoff_url",
                &self.handoff_url.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// The completion out of the approved body of the login of `sid`, validated
/// against the allowlisted connect host: `None` when the body carries none (a
/// provider that predates the bound approval) or a code that is not six ASCII
/// digits. A handoff URL that fails validation, one naming another session
/// included, is dropped and the code kept, so the person can still type it.
#[must_use]
pub fn parse_login_completion(body: &[u8], sid: &str) -> Option<LoginCompletion> {
    parse_login_completion_on_host(body, connect_host(), sid)
}

/// [`parse_login_completion`] against `host`, for the golden-vector replay,
/// whose answers name a synthetic connect host.
pub(crate) fn parse_login_completion_on_host(
    body: &[u8],
    host: &str,
    sid: &str,
) -> Option<LoginCompletion> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let completion = value.get("completion")?;
    let code = completion.get("code")?.as_str()?;
    if !is_completion_code(code) {
        return None;
    }
    let handoff_url = completion
        .get("handoff_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| is_handoff_url(url, host, sid, code))
        .map(|url| zeroize::Zeroizing::new(url.to_owned()));
    Some(LoginCompletion {
        code: zeroize::Zeroizing::new(code.to_owned()),
        handoff_url,
    })
}

fn is_completion_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

/// True iff `url` is exactly `https://<host>/handoff#sid=<sid>&code=<code>`,
/// `sid` being the session this login approved. The sid and the code ride in
/// the fragment, which no browser sends to a server; anything around them (a
/// query string, a userinfo, a parameter after the code) is a URL the provider
/// does not build, and another session's handoff would finish somebody else's
/// sign-in in this device's browser.
fn is_handoff_url(url: &str, host: &str, sid: &str, code: &str) -> bool {
    is_valid_sid(sid) && url == format!("https://{host}/handoff#sid={sid}&code={code}")
}

/// Coarse outcome of a forum-login attempt. Kotlin / Swift map
/// [`Self::SubscriptionRequired`] and [`Self::ClockSkew`] to their own messages
/// and everything else to a generic failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForumLoginOutcome {
    /// The provider accepted the signature, with the identity it handed back
    /// when the body carried one, and the completion the browser needs when
    /// the provider binds the login to the code (`None` from a provider that
    /// predates it: the browser then completes on its own).
    Approved {
        /// The forum identity, when the body carried a usable one.
        identity: Option<ForumIdentity>,
        /// The one-time code and the handoff URL of a bound approval.
        completion: Option<LoginCompletion>,
    },
    /// The wallet has never subscribed to Warren; forum access is refused (403).
    SubscriptionRequired,
    /// The device clock is outside the provider's accepted window, so the
    /// signature was refused (401 + connect's `clock_skew` token). The one
    /// failure the user can repair themselves.
    ClockSkew,
    /// The session is gone: expired, cancelled or already consumed (404).
    Expired,
    /// Any other failure, with its class.
    Failed(FailReason),
}

/// Connect's machine-readable 401 body for a clock outside the window. Frozen
/// wire detail: warren-connect's sso_flow test asserts the exact response bytes
/// `{"error":"clock_skew"}`, which is what this substring rides on.
const CLOCK_SKEW_BODY_TOKEN: &[u8] = br#""error":"clock_skew""#;

fn has_clock_skew_token(body: &[u8]) -> bool {
    body_carries(body, CLOCK_SKEW_BODY_TOKEN)
}

/// True iff `body` carries `token` as a substring: the frozen machine tokens
/// connect answers with are short enough that no JSON parse is needed.
fn body_carries(body: &[u8], token: &[u8]) -> bool {
    body.windows(token.len()).any(|w| w == token)
}

/// Map the HTTP response to the login of `sid` to the outcome: 2xx approved
/// (with the identity and the completion the body carries), 403
/// subscription-required, 401 carrying connect's `clock_skew` token a clock
/// skew, 404 a dead session, anything else failed with its status.
#[must_use]
pub fn outcome_for_response(status: u16, body: &[u8], sid: &str) -> ForumLoginOutcome {
    outcome_for_response_on_host(status, body, connect_host(), sid)
}

/// [`outcome_for_response`] with the completion validated against `host`,
/// for the golden-vector replay.
pub(crate) fn outcome_for_response_on_host(
    status: u16,
    body: &[u8],
    host: &str,
    sid: &str,
) -> ForumLoginOutcome {
    match status {
        200..=299 => ForumLoginOutcome::Approved {
            identity: parse_login_identity(body),
            completion: parse_login_completion_on_host(body, host, sid),
        },
        403 => ForumLoginOutcome::SubscriptionRequired,
        401 if has_clock_skew_token(body) => ForumLoginOutcome::ClockSkew,
        404 => ForumLoginOutcome::Expired,
        other => ForumLoginOutcome::Failed(FailReason::Http(other)),
    }
}

/// The JSON envelope returned across the FFI for `outcome`. Hand-built (no
/// derive) so both platforms decode the same shapes; the `ok`/`error` pair is
/// the frozen contract, `handle`, `notify_slot` and `reason` are additive.
/// Never carries any request context.
#[must_use]
pub fn envelope(outcome: &ForumLoginOutcome) -> String {
    match outcome {
        ForumLoginOutcome::Approved {
            identity,
            completion,
        } => {
            // Every value interpolated here was validated to a shape with
            // nothing to escape: a proquint, digits, and a handoff URL made of
            // the allowlisted host, hex and digits.
            let mut json = String::from(r#"{"ok":true"#);
            if let Some(identity) = identity {
                json.push_str(&format!(r#","handle":"{}""#, identity.handle));
                if let Some(slot) = identity.notify_slot {
                    json.push_str(&format!(r#","notify_slot":{slot}"#));
                }
            }
            if let Some(completion) = completion {
                json.push_str(&format!(
                    r#","completion":{{"code":"{}""#,
                    completion.code()
                ));
                if let Some(url) = completion.handoff_url() {
                    json.push_str(&format!(r#","handoff_url":"{url}""#));
                }
                json.push('}');
            }
            json.push('}');
            json
        }
        ForumLoginOutcome::SubscriptionRequired => {
            r#"{"ok":false,"error":"subscription-required"}"#.to_owned()
        }
        ForumLoginOutcome::ClockSkew => r#"{"ok":false,"error":"clock-skew"}"#.to_owned(),
        ForumLoginOutcome::Expired => r#"{"ok":false,"error":"expired"}"#.to_owned(),
        ForumLoginOutcome::Failed(reason) => {
            format!(
                r#"{{"ok":false,"error":"error","reason":"{}"}}"#,
                reason.token()
            )
        }
    }
}

/// What the provider made of an in-app report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportOutcome {
    /// The topic exists; `logs` says whether the staff delivery completed
    /// (`attached`), partially failed after the topic was created
    /// (`partial`), or was not requested (`none`).
    Created {
        /// The forum topic id.
        topic_id: u64,
        /// The public topic URL the broker returned. The crate names no forum
        /// host of its own, so a body without one leaves this empty and the
        /// UI shows the topic without a link.
        topic_url: Option<String>,
        /// The forum identity, when the body carried one.
        identity: Option<ForumIdentity>,
        /// `attached`, `partial` or `none`.
        logs: String,
    },
    /// Never paid and not staff (403): the guest help form is the channel.
    SubscriptionRequired,
    /// Device clock outside the window (401 + token).
    ClockSkew,
    /// Over the per-wallet or global budget (429).
    RateLimited,
    /// The gzipped report is over a size cap (413).
    TooLarge,
    /// A field is outside its caps (422): fix the form.
    Invalid,
    /// The provider failed on its own side (5xx): nothing the reporter can do.
    ServerError,
    /// Any other failure, with its class.
    Failed(FailReason),
}

/// Host of the forum origin the product table names for the compiled
/// environment (`warren_product_env::FORUM_PUBLIC_URL` is a bare https
/// origin, which that crate's tests pin).
fn forum_host() -> &'static str {
    warren_product_env::FORUM_PUBLIC_URL
        .strip_prefix("https://")
        .unwrap_or(warren_product_env::FORUM_PUBLIC_URL)
}

/// True iff `url` is an https URL whose authority is exactly the forum host:
/// no userinfo (`host@evil`), no port, no look-alike suffix, no sibling host
/// under the same domain. The UI opens the topic URL with one tap as a link
/// the app vouched for, so a broker answer steered anywhere else must not
/// become that link.
fn is_trusted_topic_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    authority.eq_ignore_ascii_case(forum_host())
}

/// Map the provider's answer to the report outcome.
#[must_use]
pub fn report_outcome_for_response(status: u16, body: &[u8]) -> ReportOutcome {
    match status {
        200..=299 => {
            let value: Option<serde_json::Value> = serde_json::from_slice(body).ok();
            let topic_id = value
                .as_ref()
                .and_then(|v| v.get("topic_id"))
                .and_then(serde_json::Value::as_u64);
            match topic_id {
                Some(topic_id) => {
                    let topic_url = value
                        .as_ref()
                        .and_then(|v| v.get("topic_url"))
                        .and_then(serde_json::Value::as_str)
                        .filter(|url| is_trusted_topic_url(url))
                        .map(str::to_owned);
                    let logs = value
                        .as_ref()
                        .and_then(|v| v.get("logs"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("none")
                        .to_owned();
                    ReportOutcome::Created {
                        topic_id,
                        topic_url,
                        identity: parse_login_identity(body),
                        logs,
                    }
                }
                None => ReportOutcome::Failed(FailReason::Http(status)),
            }
        }
        403 => ReportOutcome::SubscriptionRequired,
        401 if has_clock_skew_token(body) => ReportOutcome::ClockSkew,
        429 => ReportOutcome::RateLimited,
        413 => ReportOutcome::TooLarge,
        422 => ReportOutcome::Invalid,
        500..=599 => ReportOutcome::ServerError,
        other => ReportOutcome::Failed(FailReason::Http(other)),
    }
}

/// The FFI envelope for a report outcome. `ok` plus `error` is the contract;
/// on success `topic_id`, `topic_url`, `logs` and the identity ride along.
#[must_use]
pub fn report_envelope(outcome: &ReportOutcome) -> String {
    match outcome {
        ReportOutcome::Created {
            topic_id,
            topic_url,
            identity,
            logs,
        } => {
            let mut map = serde_json::Map::new();
            map.insert("ok".into(), serde_json::Value::Bool(true));
            map.insert("topic_id".into(), serde_json::Value::from(*topic_id));
            if let Some(topic_url) = topic_url {
                map.insert(
                    "topic_url".into(),
                    serde_json::Value::String(topic_url.clone()),
                );
            }
            map.insert("logs".into(), serde_json::Value::String(logs.clone()));
            if let Some(identity) = identity {
                map.insert(
                    "handle".into(),
                    serde_json::Value::String(identity.handle.clone()),
                );
                if let Some(slot) = identity.notify_slot {
                    map.insert("notify_slot".into(), serde_json::Value::from(slot));
                }
            }
            serde_json::Value::Object(map).to_string()
        }
        ReportOutcome::SubscriptionRequired => {
            r#"{"ok":false,"error":"subscription-required"}"#.to_owned()
        }
        ReportOutcome::ClockSkew => r#"{"ok":false,"error":"clock-skew"}"#.to_owned(),
        ReportOutcome::RateLimited => r#"{"ok":false,"error":"rate-limited"}"#.to_owned(),
        ReportOutcome::TooLarge => r#"{"ok":false,"error":"too-large"}"#.to_owned(),
        ReportOutcome::Invalid => r#"{"ok":false,"error":"invalid"}"#.to_owned(),
        ReportOutcome::ServerError => r#"{"ok":false,"error":"server-error"}"#.to_owned(),
        ReportOutcome::Failed(reason) => {
            format!(
                r#"{{"ok":false,"error":"error","reason":"{}"}}"#,
                reason.token()
            )
        }
    }
}

/// The path the attach-logs upload (`POST /v1/forum/attach-logs`, the
/// forum's "attach your logs" page) is signed for and posted to.
pub const FORUM_ATTACH_PATH: &str = "/v1/forum/attach-logs";

/// The topic id of a report still being composed: the forum binds the logs
/// to the topic after creation, so the app parks them under the session.
pub const PRE_TOPIC_ID: u64 = 0;

/// The largest topic id every platform accepts: a JavaScript safe integer,
/// because the desktop carries the value through a `number` and the rule is
/// the same on every client (`fixtures/client-rules/forum_link.json`).
pub const MAX_FORUM_TOPIC_ID: u64 = (1 << 53) - 1;

/// A topic id as a deep link, or the consent prompt's field, spells it:
/// decimal digits only (so no sign), within [`MAX_FORUM_TOPIC_ID`]; `None`
/// otherwise. [`PRE_TOPIC_ID`] is the pre-topic variant.
#[must_use]
pub fn parse_topic_id(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u64 = text.parse().ok()?;
    (value <= MAX_FORUM_TOPIC_ID).then_some(value)
}

/// The canonical body of the attach-logs upload: the session id, the topic
/// ([`PRE_TOPIC_ID`] for a pre-topic session) and the gzipped redacted report
/// as `log_gz_b64`. Serialised by the shared report-body builder, so the size
/// cap and the base64 alphabet are the ones every other upload uses. The
/// provider reads the object with serde; its own tests send this key order.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] for a malformed `sid`, an empty log or a
/// topic over [`MAX_FORUM_TOPIC_ID`] (the provider refuses all three, so
/// nothing is signed for them); [`ForumRequestError::LogTooLarge`] over
/// [`MAX_LOG_GZ_BYTES`].
pub fn attach_body(sid: &str, topic_id: u64, log_gz: &[u8]) -> Result<Vec<u8>, ForumRequestError> {
    // The topic rule every client applies to a link applies to the wire too:
    // a builder must not sign a topic past the safe integer.
    if !is_valid_sid(sid) || log_gz.is_empty() || topic_id > MAX_FORUM_TOPIC_ID {
        return Err(ForumRequestError::Invalid);
    }
    report_body(
        &format!(r#"{{"sid":"{sid}","topic_id":{topic_id}}}"#),
        Some(log_gz),
    )
}

/// The path a reporter's new logs for one of their own topics are signed for
/// and posted to: the app's "Send new logs" on a report it filed, with no
/// browser and no attach session.
pub const FORUM_REPORT_LOGS_PATH: &str = "/v1/forum/report/logs";

/// The canonical body of [`FORUM_REPORT_LOGS_PATH`]: the topic and the
/// gzipped redacted report as `log_gz_b64`, through the shared report-body
/// builder so the cap and the alphabet are every other upload's.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] for [`PRE_TOPIC_ID`], a topic over
/// [`MAX_FORUM_TOPIC_ID`] or an empty log; [`ForumRequestError::LogTooLarge`]
/// over [`MAX_LOG_GZ_BYTES`].
pub fn report_logs_body(topic_id: u64, log_gz: &[u8]) -> Result<Vec<u8>, ForumRequestError> {
    if topic_id == PRE_TOPIC_ID || topic_id > MAX_FORUM_TOPIC_ID || log_gz.is_empty() {
        return Err(ForumRequestError::Invalid);
    }
    report_body(&format!(r#"{{"topic_id":{topic_id}}}"#), Some(log_gz))
}

/// Build the signed attach-logs upload for `sid` and `topic_id` against
/// `host` with `signing_key`, stamped with the corrected `timestamp`. The
/// mirror of the desktop daemon's `sign_forum_attach_logs`: the body is
/// serialised once here, so the signed bytes are the sent bytes.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the host is not allowlisted, the `sid`
/// is malformed, the log is empty or the RNG is unusable;
/// [`ForumRequestError::LogTooLarge`] over [`MAX_LOG_GZ_BYTES`].
pub fn build_signed_attach_request(
    auth: &impl ForumSigner,
    sid: &str,
    host: &str,
    topic_id: u64,
    log_gz: &[u8],
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    let nonce = nonce_16().ok_or(ForumRequestError::Invalid)?;
    build_signed_attach_request_with_nonce(auth, sid, host, topic_id, log_gz, timestamp, nonce)
}

/// [`build_signed_attach_request`] with the nonce supplied by the caller, for
/// the golden-vector replay; production callers mint one through the twin.
///
/// # Errors
///
/// As [`build_signed_attach_request`], minus the RNG.
pub(crate) fn build_signed_attach_request_with_nonce(
    auth: &impl ForumSigner,
    sid: &str,
    host: &str,
    topic_id: u64,
    log_gz: &[u8],
    timestamp: u64,
    nonce: [u8; 16],
) -> Result<SignedForumRequest, ForumRequestError> {
    // The allowlist gate comes first, as for the login: a hostile link must
    // never reach a signature, whatever else it carries.
    if !is_allowed_connect_host(host) {
        return Err(ForumRequestError::Invalid);
    }
    let body = attach_body(sid, topic_id, log_gz)?;
    signed_post_with_nonce(auth, host, FORUM_ATTACH_PATH, body, timestamp, nonce)
}

/// The refusals of an attach upload that cost no round trip, applied before
/// the status preflight: the connect allowlist and the sid shape (a hostile
/// link must never reach the network), an empty report, and the first leg of
/// the report-size chain (a gzip the broker would refuse at its base64 cap).
/// `None` lets the upload proceed to the preflight. Both mobile FFIs apply it
/// so the two cannot drift.
#[must_use]
pub fn refuse_before_transport(sid: &str, host: &str, log_gz: &[u8]) -> Option<ForumAttachOutcome> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) || log_gz.is_empty() {
        return Some(ForumAttachOutcome::Failed(FailReason::Build));
    }
    if log_gz.len() > MAX_LOG_GZ_BYTES {
        return Some(ForumAttachOutcome::TooLarge);
    }
    None
}

/// The unsigned status URL `GET /v1/attach/<sid>/status` the forum page
/// polls. Read once before signing, for the same two reasons as the login's:
/// the answer's `Date` is a trusted clock, and a session already gone is
/// told apart from a refused signature before one is spent.
#[must_use]
pub fn build_attach_status_url(sid: &str, host: &str) -> Option<String> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) {
        return None;
    }
    Some(format!("https://{host}/v1/attach/{sid}/status"))
}

/// The best-effort cancel URL `POST /v1/attach/<sid>/cancel`, so the waiting
/// forum page shows "cancelled" instead of polling to its timeout. Unsigned.
#[must_use]
pub fn build_attach_cancel_url(sid: &str, host: &str) -> Option<String> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) {
        return None;
    }
    Some(format!("https://{host}/v1/attach/{sid}/cancel"))
}

/// The unsigned meta URL `GET /v1/attach/<sid>/meta`, whose answer names the
/// topic a live session is bound to (`null` for a pre-topic session): what a
/// phone that typed the session id by hand cannot know otherwise.
#[must_use]
pub fn build_attach_meta_url(sid: &str, host: &str) -> Option<String> {
    if !is_allowed_connect_host(host) || !is_valid_sid(sid) {
        return None;
    }
    Some(format!("https://{host}/v1/attach/{sid}/meta"))
}

/// The total deadline of a report upload, from the body it sends: 20 s for
/// the exchange itself plus 10 s per MiB of body. A transport's default of
/// 15 s is sized for a few hundred bytes, and a report with a few MiB of
/// logs on a slow mobile uplink (the network a report is filed from) died in
/// it as a generic transport failure after the data was spent. 10 s per MiB
/// is a floor of about 0.8 Mbit/s; a no-log report keeps roughly the mint's
/// own bound, a report at the log cap gets three minutes.
#[must_use]
pub fn upload_deadline(body_len: usize) -> std::time::Duration {
    const MIB: usize = 1024 * 1024;
    let mib = u64::try_from(body_len.div_ceil(MIB)).unwrap_or(u64::MAX);
    std::time::Duration::from_secs(20u64.saturating_add(10u64.saturating_mul(mib)))
}

/// What the provider made of an attach-logs upload: the desktop
/// `ForumAttachResult` table, plus the clock-skew refusal the mobile login
/// already tells apart (its own message names the fix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForumAttachOutcome {
    /// Attached to the topic, or parked for a pre-topic session.
    Attached,
    /// The wallet is not the author of the topic (403).
    NotAuthor,
    /// The session is gone: expired, cancelled, consumed, or bound to another
    /// topic than the one sent (404).
    Expired,
    /// The provider refused the payload size (413).
    TooLarge,
    /// The signature was refused for a device clock outside the window.
    ClockSkew,
    /// The provider failed on its own side (5xx); nothing to fix here.
    ServerError,
    /// Any other failure, with its class.
    Failed(FailReason),
}

/// Map the provider's answer to the attach outcome.
#[must_use]
pub fn attach_outcome_for_response(status: u16, body: &[u8]) -> ForumAttachOutcome {
    match status {
        200..=299 => ForumAttachOutcome::Attached,
        403 => ForumAttachOutcome::NotAuthor,
        404 => ForumAttachOutcome::Expired,
        413 => ForumAttachOutcome::TooLarge,
        401 if has_clock_skew_token(body) => ForumAttachOutcome::ClockSkew,
        500..=599 => ForumAttachOutcome::ServerError,
        other => ForumAttachOutcome::Failed(FailReason::Http(other)),
    }
}

/// The JSON envelope returned across the FFI for an attach outcome, in the
/// shape of [`envelope`] so the platform decoders are the login's. Never
/// carries any request context.
#[must_use]
pub fn attach_envelope(outcome: &ForumAttachOutcome) -> String {
    match outcome {
        ForumAttachOutcome::Attached => r#"{"ok":true}"#.to_owned(),
        ForumAttachOutcome::NotAuthor => r#"{"ok":false,"error":"not-author"}"#.to_owned(),
        ForumAttachOutcome::Expired => r#"{"ok":false,"error":"expired"}"#.to_owned(),
        ForumAttachOutcome::TooLarge => r#"{"ok":false,"error":"too-large"}"#.to_owned(),
        ForumAttachOutcome::ClockSkew => r#"{"ok":false,"error":"clock-skew"}"#.to_owned(),
        ForumAttachOutcome::ServerError => r#"{"ok":false,"error":"server-error"}"#.to_owned(),
        ForumAttachOutcome::Failed(reason) => failed_envelope(*reason),
    }
}

/// What a session id typed by hand stands for. The forum's attach page
/// prints its session id in the same shape as the sign-in page's code, and a
/// reader whose "Open the app" button did nothing types whichever they see
/// into the one screen that takes a code; the app places it by reading the
/// two unsigned status endpoints before any prompt is raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeKind {
    /// A pending sign-in session: the login consent applies.
    Login,
    /// A pending attach-logs session: the attach consent applies.
    Attach,
    /// Neither answers, or the attach session is already received, done or
    /// cancelled: the code is spent, whatever it was.
    Gone,
    /// The reads did not settle it (a transport failure, an unexpected
    /// status): the caller falls back to the login flow, which preflights
    /// again before signing.
    Unknown,
}

/// Connect's status word for an attach session the app has not answered yet.
const ATTACH_PENDING_TOKEN: &[u8] = br#""status":"pending""#;

/// Places a typed code from the login status read (`GET
/// /v1/session/<sid>/status`) and, when that one answered 404, the attach
/// status read (`GET /v1/attach/<sid>/status`) with its body. `None` for a
/// read that got no HTTP answer.
#[must_use]
pub fn classify_code_probe(login_status: Option<u16>, attach: Option<(u16, &[u8])>) -> CodeKind {
    match login_status {
        Some(200..=299) => CodeKind::Login,
        Some(404) => match attach {
            Some((200..=299, body)) if body_carries(body, ATTACH_PENDING_TOKEN) => CodeKind::Attach,
            Some((200..=299, _)) | Some((404, _)) => CodeKind::Gone,
            _ => CodeKind::Unknown,
        },
        _ => CodeKind::Unknown,
    }
}

/// The JSON envelope of a code probe, `{"kind":"login"|"attach"|"gone"|"unknown"}`.
#[must_use]
pub fn code_probe_envelope(kind: CodeKind) -> String {
    let word = match kind {
        CodeKind::Login => "login",
        CodeKind::Attach => "attach",
        CodeKind::Gone => "gone",
        CodeKind::Unknown => "unknown",
    };
    format!(r#"{{"kind":"{word}"}}"#)
}

/// The topic a live attach session is bound to, as `GET /v1/attach/<sid>/meta`
/// names it since warren-connect v0.15.8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachTopic {
    /// A report still being composed (`topic_id` is `null`): the upload
    /// carries [`PRE_TOPIC_ID`] and the forum binds the logs after creation.
    PreTopic,
    /// The existing topic the logs join.
    Topic(u64),
}

impl AttachTopic {
    /// The topic id the upload carries.
    #[must_use]
    pub fn id(self) -> u64 {
        match self {
            AttachTopic::PreTopic => PRE_TOPIC_ID,
            AttachTopic::Topic(id) => id,
        }
    }
}

/// Reads the topic off a `GET /v1/attach/<sid>/meta` body: `null` is the
/// pre-topic session, a number within [`MAX_FORUM_TOPIC_ID`] the topic.
/// `None` for a body without the field (a provider older than v0.15.8) or
/// with a value no topic can have: never a guess, because a wrong topic is
/// refused by the provider as a dead session, the very dead end the field
/// exists to remove.
#[must_use]
pub fn parse_attach_meta_topic(body: &[u8]) -> Option<AttachTopic> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    match value.get("topic_id")? {
        serde_json::Value::Null => Some(AttachTopic::PreTopic),
        serde_json::Value::Number(number) => {
            let id = number.as_u64()?;
            if id == PRE_TOPIC_ID {
                Some(AttachTopic::PreTopic)
            } else {
                (id <= MAX_FORUM_TOPIC_ID).then_some(AttachTopic::Topic(id))
            }
        }
        _ => None,
    }
}

/// Where a session id typed by hand belongs, with what the attach consent
/// needs to be raised: [`CodeKind`] plus the topic the meta names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePlacement {
    /// A pending sign-in session: the login consent applies.
    Login,
    /// A pending attach-logs session and its topic: the attach consent
    /// applies, and needs no field.
    Attach(AttachTopic),
    /// The code is spent, whatever it was.
    Gone,
    /// Not settled: the reads failed, or the attach session's meta names no
    /// topic. The caller falls back to the login flow, which preflights
    /// again before signing.
    Unknown,
}

/// Places a typed code from the three unsigned reads: the login status, the
/// attach status when the login one answered 404 ([`classify_code_probe`]),
/// and the attach meta when the attach status is pending. `None` for a read
/// that got no HTTP answer or was not needed.
#[must_use]
pub fn place_code(
    login_status: Option<u16>,
    attach_status: Option<(u16, &[u8])>,
    meta: Option<(u16, &[u8])>,
) -> CodePlacement {
    match classify_code_probe(login_status, attach_status) {
        CodeKind::Login => CodePlacement::Login,
        CodeKind::Gone => CodePlacement::Gone,
        CodeKind::Unknown => CodePlacement::Unknown,
        CodeKind::Attach => match meta {
            Some((200..=299, body)) => {
                parse_attach_meta_topic(body).map_or(CodePlacement::Unknown, CodePlacement::Attach)
            }
            _ => CodePlacement::Unknown,
        },
    }
}

/// The floor of a read worth starting in a bounded probe: under one second a
/// TLS handshake alone can overrun it.
const PROBE_READ_FLOOR: std::time::Duration = std::time::Duration::from_secs(1);

/// What is left of a bounded probe's `budget` after `elapsed`, for its next
/// read, or `None` when too little is left for one more exchange. A caller
/// cannot interrupt a blocking read from outside (a Kotlin timeout over a
/// JNI call returns without stopping it), so the reads bound themselves,
/// each taking what the budget still holds; a budget too thin for one more
/// read ends the probe as unplaced instead of starting a read that could
/// only overrun it.
#[must_use]
pub fn probe_time_left(
    budget: std::time::Duration,
    elapsed: std::time::Duration,
) -> Option<std::time::Duration> {
    let left = budget.checked_sub(elapsed)?;
    (left >= PROBE_READ_FLOOR).then_some(left)
}

/// The JSON envelope of a placement: `{"kind":"login"|"gone"|"unknown"}`, or
/// `{"kind":"attach","topic_id":N}` with [`PRE_TOPIC_ID`] for a pre-topic
/// session.
#[must_use]
pub fn code_placement_envelope(placement: CodePlacement) -> String {
    match placement {
        CodePlacement::Login => r#"{"kind":"login"}"#.to_owned(),
        CodePlacement::Attach(topic) => {
            format!(r#"{{"kind":"attach","topic_id":{}}}"#, topic.id())
        }
        CodePlacement::Gone => r#"{"kind":"gone"}"#.to_owned(),
        CodePlacement::Unknown => r#"{"kind":"unknown"}"#.to_owned(),
    }
}

/// The frozen body of the panel read and of the mark-seen: empty by design.
/// The account is derived from the signature, so a field here could only
/// ever be one a caller might point at somebody else. The desktop daemon
/// signs the same two bytes (`forum_notifications_body`).
const NOTIFICATIONS_BODY: &[u8] = b"{}";

/// Build the signed panel read `POST /v1/forum/notifications`: the caller's
/// own forum notifications, for the activity panel. Called when the user opens
/// the panel, never on a timer: the badge comes from the broadcast digest,
/// which asks the server nothing about anybody, so this is the only request
/// tied to an account.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the OS RNG is unavailable.
pub fn build_signed_notifications_request(
    auth: &impl ForumSigner,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    signed_post(
        auth,
        warren_product_env::CONNECT_HOST,
        "/v1/forum/notifications",
        NOTIFICATIONS_BODY.to_vec(),
        timestamp,
    )
}

/// Build the signed mark-seen `POST /v1/forum/notifications/seen`, what
/// opening the forum bell does there. Signed over its own path, so a signature
/// minted for the read can never be replayed as this write.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the OS RNG is unavailable.
pub fn build_signed_notifications_seen_request(
    auth: &impl ForumSigner,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    signed_post(
        auth,
        warren_product_env::CONNECT_HOST,
        "/v1/forum/notifications/seen",
        NOTIFICATIONS_BODY.to_vec(),
        timestamp,
    )
}

/// The wallet's own GDPR unlink (`POST /v1/forum/unlink`), sent at account
/// deletion so the link between the wallet and its forum pseudonym does not
/// outlive the account. Signed over its own path and an empty body: the
/// account is the signer's. Its answer is read with
/// [`seen_outcome_for_response`] (any 2xx, including a wallet that had no
/// link).
pub fn build_signed_unlink_request(
    auth: &impl ForumSigner,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    signed_post(
        auth,
        warren_product_env::CONNECT_HOST,
        "/v1/forum/unlink",
        NOTIFICATIONS_BODY.to_vec(),
        timestamp,
    )
}

/// What happened, as far as the panel needs to distinguish it. Mirrors the
/// desktop `ForumNotificationKind`; the tokens are warren-connect's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForumNotificationKind {
    Mentioned,
    Replied,
    Quoted,
    Liked,
    PrivateMessage,
    Posted,
    Linked,
    GrantedBadge,
    WatchingFirstPost,
    Announcement,
    /// A kind this version has no wording of its own for. A Discourse
    /// upgrade adding a type must not make a notification vanish.
    Other,
}

impl ForumNotificationKind {
    const ALL: [ForumNotificationKind; 11] = [
        ForumNotificationKind::Mentioned,
        ForumNotificationKind::Replied,
        ForumNotificationKind::Quoted,
        ForumNotificationKind::Liked,
        ForumNotificationKind::PrivateMessage,
        ForumNotificationKind::Posted,
        ForumNotificationKind::Linked,
        ForumNotificationKind::GrantedBadge,
        ForumNotificationKind::WatchingFirstPost,
        ForumNotificationKind::Announcement,
        ForumNotificationKind::Other,
    ];

    /// The stable token, as the provider spells it and as the FFI envelope
    /// carries it.
    #[must_use]
    pub fn token(self) -> &'static str {
        match self {
            ForumNotificationKind::Mentioned => "mentioned",
            ForumNotificationKind::Replied => "replied",
            ForumNotificationKind::Quoted => "quoted",
            ForumNotificationKind::Liked => "liked",
            ForumNotificationKind::PrivateMessage => "private_message",
            ForumNotificationKind::Posted => "posted",
            ForumNotificationKind::Linked => "linked",
            ForumNotificationKind::GrantedBadge => "granted_badge",
            ForumNotificationKind::WatchingFirstPost => "watching_first_post",
            ForumNotificationKind::Announcement => "announcement",
            ForumNotificationKind::Other => "other",
        }
    }

    /// The kind for a provider token; anything unknown is [`Self::Other`].
    #[must_use]
    pub fn from_token(token: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.token() == token)
            .unwrap_or(ForumNotificationKind::Other)
    }
}

/// One row of the forum activity panel. Every field was validated rather than
/// cast: the provider is ours, but a compromised or confused one must not be
/// able to put arbitrary markup, or a link to somewhere else entirely, in
/// front of the user. Mirrors the desktop `ForumNotification`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumNotification {
    /// Discourse's notification id.
    pub id: i64,
    /// What happened.
    pub kind: ForumNotificationKind,
    /// Unread by Discourse's own rule, so an unread row is one the header
    /// badge counted.
    pub unread: bool,
    /// Unix epoch seconds.
    pub created_at: i64,
    /// Topic title, at most [`MAX_NOTIFICATION_LABEL_CHARS`].
    pub title: Option<String>,
    /// The member's public name, at most [`MAX_NOTIFICATION_LABEL_CHARS`].
    pub actor: Option<String>,
    /// Post excerpt, at most [`MAX_NOTIFICATION_EXCERPT_CHARS`].
    pub excerpt: Option<String>,
    /// Forum-relative path the row opens (`/t/86/4`, or a group inbox),
    /// pinned to the shapes the forum produces. Absent when the notification
    /// points at nothing openable.
    pub path: Option<String>,
}

/// Longest title or actor kept, so one row cannot flood the panel.
pub const MAX_NOTIFICATION_LABEL_CHARS: usize = 200;

/// Longest excerpt kept. The provider already caps it; this is the guard.
pub const MAX_NOTIFICATION_EXCERPT_CHARS: usize = 400;

/// True iff `path` is one of the two shapes the forum produces: a post
/// (`/t/<id>` or `/t/<id>/<n>`) or a group's message list
/// (`/u/<handle>/messages/group/<name>`). Anchored at both ends with no
/// slash inside a segment, so neither can climb out of the forum.
fn is_forum_path(path: &str) -> bool {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }
    fn word(s: &str) -> bool {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '-')
    }
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        ["t", id] => digits(id),
        ["t", id, n] => digits(id) && digits(n),
        ["u", handle, "messages", "group", name] => word(handle) && word(name),
        _ => false,
    }
}

/// Reads the provider's answer into rows, dropping anything malformed rather
/// than rendering it. A body that is not a list at all yields an empty panel,
/// which reads as "nothing here" and never as an error the user can act on.
#[must_use]
pub fn parse_forum_notifications(body: &[u8]) -> Vec<ForumNotification> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(list) = value
        .get("notifications")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    list.iter().filter_map(parse_one).collect()
}

fn parse_one(raw: &serde_json::Value) -> Option<ForumNotification> {
    let row = raw.as_object()?;
    let id = row.get("id")?.as_i64()?;
    let created_at = row.get("created_at")?.as_i64()?;
    let kind = row.get("kind").and_then(serde_json::Value::as_str).map_or(
        ForumNotificationKind::Other,
        ForumNotificationKind::from_token,
    );
    let path = row
        .get("path")
        .and_then(serde_json::Value::as_str)
        .filter(|p| is_forum_path(p))
        .map(str::to_owned);
    Some(ForumNotification {
        id,
        kind,
        unread: row.get("unread").and_then(serde_json::Value::as_bool) == Some(true),
        created_at,
        title: text(row.get("title"), MAX_NOTIFICATION_LABEL_CHARS),
        actor: text(row.get("actor"), MAX_NOTIFICATION_LABEL_CHARS),
        excerpt: text(row.get("excerpt"), MAX_NOTIFICATION_EXCERPT_CHARS),
        path,
    })
}

/// A trimmed, bounded string, or nothing for a blank or non-string value.
fn text(value: Option<&serde_json::Value>, max_chars: usize) -> Option<String> {
    let trimmed = value?.as_str()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(max_chars).collect())
}

/// Outcome of one panel read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForumNotificationsOutcome {
    /// The provider answered; the rows it carried, malformed ones dropped.
    Ok(Vec<ForumNotification>),
    /// Any failure, with its class.
    Failed(FailReason),
}

/// Map the provider's answer to the panel outcome: any 2xx is the list it
/// carries (an empty or unreadable one is an empty panel), anything else a
/// failure with its status.
#[must_use]
pub fn notifications_outcome_for_response(status: u16, body: &[u8]) -> ForumNotificationsOutcome {
    match status {
        200..=299 => ForumNotificationsOutcome::Ok(parse_forum_notifications(body)),
        other => ForumNotificationsOutcome::Failed(FailReason::Http(other)),
    }
}

/// The FFI envelope of a panel read: `{"ok":true,"notifications":[..]}` with
/// one object per validated row (the optional fields absent when empty), or
/// the `ok`/`error`/`reason` shape of the other flows. The rows have already
/// been validated here, so Kotlin and Swift only map tokens to strings.
#[must_use]
pub fn notifications_envelope(outcome: &ForumNotificationsOutcome) -> String {
    match outcome {
        ForumNotificationsOutcome::Ok(rows) => {
            let list: Vec<serde_json::Value> = rows
                .iter()
                .map(|row| {
                    let mut map = serde_json::Map::new();
                    map.insert("id".into(), serde_json::Value::from(row.id));
                    map.insert("kind".into(), serde_json::Value::from(row.kind.token()));
                    map.insert("unread".into(), serde_json::Value::Bool(row.unread));
                    map.insert("created_at".into(), serde_json::Value::from(row.created_at));
                    for (key, value) in [
                        ("title", &row.title),
                        ("actor", &row.actor),
                        ("excerpt", &row.excerpt),
                        ("path", &row.path),
                    ] {
                        if let Some(value) = value {
                            map.insert(key.into(), serde_json::Value::String(value.clone()));
                        }
                    }
                    serde_json::Value::Object(map)
                })
                .collect();
            let mut envelope = serde_json::Map::new();
            envelope.insert("ok".into(), serde_json::Value::Bool(true));
            envelope.insert("notifications".into(), serde_json::Value::Array(list));
            serde_json::Value::Object(envelope).to_string()
        }
        ForumNotificationsOutcome::Failed(reason) => failed_envelope(*reason),
    }
}

/// Map the provider's answer to the mark-seen: any 2xx is done, anything else
/// a failure with its status. Nothing is read back: the write is idempotent and
/// monotonic on the server, so a failure only means the next open will mark
/// again.
///
/// # Errors
///
/// [`FailReason::Http`] with the status for anything but a 2xx.
pub fn seen_outcome_for_response(status: u16) -> Result<(), FailReason> {
    match status {
        200..=299 => Ok(()),
        other => Err(FailReason::Http(other)),
    }
}

/// The FFI envelope of a mark-seen: `{"ok":true}` or the classed failure.
#[must_use]
pub fn seen_envelope(outcome: &Result<(), FailReason>) -> String {
    match outcome {
        Ok(()) => r#"{"ok":true}"#.to_owned(),
        Err(reason) => failed_envelope(*reason),
    }
}

/// The classed failure envelope every forum flow shares.
fn failed_envelope(reason: FailReason) -> String {
    format!(
        r#"{{"ok":false,"error":"error","reason":"{}"}}"#,
        reason.token()
    )
}

/// 16 bytes of OS entropy for the request nonce. `None` only if the OS RNG is
/// unavailable.
fn nonce_16() -> Option<[u8; 16]> {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).ok()?;
    Some(buf)
}

/// Current Unix time in seconds, or `None` if the clock is before the epoch.
fn unix_secs_now() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// The golden-vector replay, inside the crate so the deterministic signers it
/// drives stay `pub(crate)`.
#[cfg(test)]
mod forum_login_vector_tests;

#[cfg(test)]
mod forum_login_v2_vector_tests;

#[cfg(test)]
mod forum_login_v3_vector_tests;

#[cfg(test)]
mod tests {

    #[test]
    fn the_request_error_is_a_std_error_naming_its_class_and_nothing_else() {
        // Shared rule 20: a library error enum is a `std::error::Error`, so a
        // consumer can attach it as a `#[source]` and walk the chain. It is
        // also rendered into a user-facing status, so the message names the
        // class and never the host, the report or the key.
        fn assert_is_std_error<E: std::error::Error>(_: &E) {}
        for error in [
            super::ForumRequestError::Invalid,
            super::ForumRequestError::LogTooLarge,
        ] {
            assert_is_std_error(&error);
            let rendered = error.to_string();
            assert!(!rendered.is_empty());
            assert!(
                !rendered.contains("http") && !rendered.contains("log_gz_b64"),
                "{rendered}"
            );
        }
    }
    use super::*;
    use std::time::Duration;
    use warren_identity::ed25519_dalek::SigningKey;

    const SID: &str = "0123456789abcdef0123456789abcdef";

    fn signing_key() -> SigningKey {
        // A fixed non-zero secret: the request must build and sign every time.
        SigningKey::from_bytes(&[0x11u8; 32])
    }

    fn approved(identity: Option<ForumIdentity>) -> ForumLoginOutcome {
        ForumLoginOutcome::Approved {
            identity,
            completion: None,
        }
    }

    const CODE: &str = "042917";

    fn handoff(host: &str, sid: &str, code: &str) -> String {
        format!("https://{host}/handoff#sid={sid}&code={code}")
    }

    fn completion_body(code: &str, handoff_url: Option<&str>) -> Vec<u8> {
        let mut completion = serde_json::json!({ "code": code });
        if let Some(url) = handoff_url {
            completion["handoff_url"] = url.into();
        }
        serde_json::to_vec(&serde_json::json!({
            "completion": completion,
            "handle": "lusab-babad-dovok",
            "status": "approved",
        }))
        .expect("serialises")
    }

    #[test]
    fn the_login_body_is_the_bound_form_with_its_version_first() {
        assert_eq!(
            login_body(SID).expect("a valid sid"),
            format!(r#"{{"login_version":2,"sid":"{SID}"}}"#).into_bytes()
        );
        assert_eq!(login_body("not-a-sid"), Err(ForumRequestError::Invalid));
        assert_eq!(
            login_body(&SID.to_uppercase()),
            Err(ForumRequestError::Invalid)
        );
    }

    #[test]
    fn a_bound_answer_yields_its_code_and_its_handoff() {
        let url = handoff("connect.warrenbrowse.com", SID, CODE);
        let completion = parse_login_completion(&completion_body(CODE, Some(&url)), SID)
            .expect("a six-digit code is a completion");
        assert_eq!(completion.code(), CODE);
        assert_eq!(completion.handoff_url(), Some(url.as_str()));

        let cross = parse_login_completion(&completion_body(CODE, None), SID)
            .expect("the code alone is a completion");
        assert_eq!(cross.code(), CODE);
        assert_eq!(cross.handoff_url(), None);
    }

    #[test]
    fn an_answer_without_a_usable_code_has_no_completion() {
        assert_eq!(
            parse_login_completion(
                br#"{"handle":"lusab-babad-dovok","status":"approved"}"#,
                SID
            ),
            None
        );
        for code in [
            "04291",
            "0429170",
            "04a917",
            "",
            " 42917",
            "\u{660}\u{664}\u{662}\u{669}\u{661}\u{667}",
        ] {
            let body = format!(r#"{{"completion":{{"code":"{code}"}},"status":"approved"}}"#);
            assert_eq!(
                parse_login_completion(body.as_bytes(), SID),
                None,
                "{code:?}"
            );
        }
        assert_eq!(
            parse_login_completion(br#"{"completion":{"code":42917},"status":"approved"}"#, SID),
            None
        );
        assert_eq!(
            parse_login_completion(br#"{"completion":"042917","status":"approved"}"#, SID),
            None
        );
        assert_eq!(parse_login_completion(b"not json", SID), None);
    }

    #[test]
    fn a_handoff_that_is_not_the_connect_hosts_own_is_dropped_and_the_code_kept() {
        let host = "connect.warrenbrowse.com";
        for url in [
            handoff("connect.example.test", SID, CODE),
            handoff("connect.warrenbrowse.com.evil.example", SID, CODE),
            format!("https://{host}@evil.example/handoff#sid={SID}&code={CODE}"),
            format!("http://{host}/handoff#sid={SID}&code={CODE}"),
            format!("https://{host}/handoff?sid={SID}&code={CODE}"),
            format!("https://{host}/other#sid={SID}&code={CODE}"),
            handoff(host, SID, "111111"),
            handoff(host, &SID.to_uppercase(), CODE),
            handoff(host, &SID[..31], CODE),
            format!("{}&next=https://evil.example", handoff(host, SID, CODE)),
            format!("https://{host}/handoff#code={CODE}&sid={SID}"),
        ] {
            let completion = parse_login_completion(&completion_body(CODE, Some(&url)), SID)
                .unwrap_or_else(|| panic!("the code stands whatever the handoff: {url}"));
            assert_eq!(completion.code(), CODE, "{url}");
            assert_eq!(completion.handoff_url(), None, "{url}");
        }
    }

    #[test]
    fn a_handoff_for_another_session_is_dropped_and_the_code_kept() {
        let url = handoff("connect.warrenbrowse.com", &"f".repeat(32), CODE);

        let completion = parse_login_completion(&completion_body(CODE, Some(&url)), SID)
            .expect("the code stands whatever the handoff");

        assert_eq!(completion.code(), CODE);
        assert_eq!(completion.handoff_url(), None);
    }

    #[test]
    fn a_2xx_login_answer_carries_the_completion() {
        let url = handoff("connect.warrenbrowse.com", SID, CODE);
        match outcome_for_response(200, &completion_body(CODE, Some(&url)), SID) {
            ForumLoginOutcome::Approved {
                identity: Some(identity),
                completion: Some(completion),
            } => {
                assert_eq!(identity.handle, "lusab-babad-dovok");
                assert_eq!(completion.code(), CODE);
                assert_eq!(completion.handoff_url(), Some(url.as_str()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_envelope_carries_the_completion_after_the_identity() {
        let url = handoff("connect.warrenbrowse.com", SID, CODE);
        let bound = outcome_for_response(200, &completion_body(CODE, Some(&url)), SID);
        assert_eq!(
            envelope(&bound),
            format!(
                r#"{{"ok":true,"handle":"lusab-babad-dovok","completion":{{"code":"{CODE}","handoff_url":"{url}"}}}}"#
            )
        );
        let cross = outcome_for_response(
            200,
            &serde_json::to_vec(&serde_json::json!({
                "completion": { "code": CODE },
                "status": "approved",
            }))
            .expect("serialises"),
            SID,
        );
        assert_eq!(
            envelope(&cross),
            format!(r#"{{"ok":true,"completion":{{"code":"{CODE}"}}}}"#)
        );
    }

    #[test]
    fn a_completion_debug_print_carries_neither_the_code_nor_the_handoff() {
        let url = handoff("connect.warrenbrowse.com", SID, CODE);
        let completion =
            parse_login_completion(&completion_body(CODE, Some(&url)), SID).expect("completion");
        let outcome = ForumLoginOutcome::Approved {
            identity: None,
            completion: Some(completion),
        };
        let printed = format!("{outcome:?}");
        assert!(!printed.contains(CODE), "{printed}");
        assert!(!printed.contains(SID), "{printed}");
        assert!(printed.contains("redacted"), "{printed}");
    }

    #[test]
    fn only_the_connect_host_is_allowlisted() {
        assert!(is_allowed_connect_host("connect.warrenbrowse.com"));
        assert!(!is_allowed_connect_host("evil.example.com"));
        assert!(!is_allowed_connect_host(
            "connect.warrenbrowse.com.evil.com"
        ));
        assert!(!is_allowed_connect_host("api.warrenbrowse.com"));
        assert!(!is_allowed_connect_host(""));
        assert_eq!(connect_host(), "connect.warrenbrowse.com");
    }

    #[test]
    fn sid_shape_is_enforced() {
        assert!(is_valid_sid(SID));
        assert!(!is_valid_sid("0123456789ABCDEF0123456789abcdef")); // uppercase
        assert!(!is_valid_sid("0123456789abcdef")); // too short
        assert!(!is_valid_sid("0123456789abcdef0123456789abcdeg")); // non-hex
    }

    #[test]
    fn a_typed_sign_in_code_is_normalized_to_the_sid() {
        // The approval page shows the id in one run; a person may type it in
        // groups, in capitals, or paste it with a stray space.
        assert_eq!(normalize_sign_in_code(SID).as_deref(), Some(SID));
        assert_eq!(
            normalize_sign_in_code(" 0123 4567-89AB cdef\n0123456789abcdef ").as_deref(),
            Some(SID)
        );
        assert_eq!(normalize_sign_in_code("0123456789abcdef"), None);
        assert_eq!(
            normalize_sign_in_code("not a code at all, thirty-two chars!"),
            None
        );
    }

    #[test]
    fn cancel_and_status_urls_are_built_only_for_a_valid_host_and_sid() {
        assert_eq!(
            build_cancel_url(SID, "connect.warrenbrowse.com").as_deref(),
            Some(
                "https://connect.warrenbrowse.com/v1/session/0123456789abcdef0123456789abcdef/cancel"
            )
        );
        assert_eq!(build_cancel_url(SID, "evil.example.com"), None);
        assert_eq!(build_cancel_url("NOTHEX", "connect.warrenbrowse.com"), None);
        assert_eq!(
            build_status_url(SID, "connect.warrenbrowse.com").as_deref(),
            Some(
                "https://connect.warrenbrowse.com/v1/session/0123456789abcdef0123456789abcdef/status"
            )
        );
        assert_eq!(build_status_url(SID, "evil.example.com"), None);
    }

    #[test]
    fn build_signed_request_refuses_a_non_allowlisted_host_or_bad_sid() {
        assert_eq!(
            build_signed_request(&signing_key(), SID, "evil.example.com"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_request(
                &signing_key(),
                "0123456789ABCDEF0123456789abcdef",
                "connect.warrenbrowse.com"
            ),
            Err(ForumRequestError::Invalid)
        );
    }

    fn header(req: &SignedForumRequest, name: &str) -> String {
        req.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("missing header {name}"))
    }

    fn assert_wire_parity(req: &SignedForumRequest, path: &str) {
        use sha2::{Digest as _, Sha256};
        use warren_identity::ed25519_dalek::{Signature, Verifier};

        assert_eq!(header(req, "Content-Type"), "application/json");
        // The signature verifies against the canonical POST message the server
        // reconstructs (proves wire parity, not just header presence). The nonce
        // + timestamp are read back from the headers since they are random.
        let timestamp: u64 = header(req, "X-Warren-Timestamp").parse().unwrap();
        let nonce_hex = header(req, "X-Warren-Nonce");
        let body_hash_hex = hex::encode(Sha256::digest(&req.body));
        let expected =
            warren_identity::canonical_message("POST", path, timestamp, &nonce_hex, &body_hash_hex);
        let sig_bytes: [u8; 64] = hex::decode(header(req, "X-Warren-Sig"))
            .unwrap()
            .try_into()
            .unwrap();
        signing_key()
            .verifying_key()
            .verify(expected.as_bytes(), &Signature::from_bytes(&sig_bytes))
            .expect("signature must verify against the canonical POST message");
    }

    #[test]
    fn build_signed_request_produces_a_wire_parity_signature() {
        let req = build_signed_request(&signing_key(), SID, "connect.warrenbrowse.com")
            .expect("a valid host + sid must build a request");
        assert_eq!(req.url, "https://connect.warrenbrowse.com/v1/forum/login");
        assert_eq!(
            req.body,
            format!("{{\"login_version\":2,\"sid\":\"{SID}\"}}").into_bytes()
        );
        assert_wire_parity(&req, "/v1/forum/login");
    }

    #[test]
    fn an_explicit_timestamp_is_the_one_signed() {
        // A device whose clock is off signs with the server-corrected time;
        // the header must carry exactly that value or the correction is moot.
        let req = build_signed_request_at(
            &signing_key(),
            SID,
            "connect.warrenbrowse.com",
            1_800_000_000,
        )
        .expect("builds");
        assert_eq!(header(&req, "X-Warren-Timestamp"), "1800000000");
        assert_wire_parity(&req, "/v1/forum/login");
    }

    #[test]
    fn clock_offset_is_read_from_an_http_date() {
        // Wed, 02 Sep 2026 17:50:28 GMT is 1788371428; a device 90 s behind
        // reads +90, one 3 s ahead reads -3, and garbage reads nothing.
        assert_eq!(
            clock_offset_secs("Wed, 02 Sep 2026 17:50:28 GMT", 1_788_371_428 - 90),
            Some(90)
        );
        assert_eq!(
            clock_offset_secs(" Wed, 02 Sep 2026 17:50:28 GMT ", 1_788_371_428 + 3),
            Some(-3)
        );
        assert_eq!(clock_offset_secs("yesterday", 1), None);
        assert!(timestamp_with_offset(0).is_some());
    }

    #[test]
    fn a_connect_host_answering_from_the_future_does_not_move_the_stamp() {
        // A `Date` a year ahead would mint signatures the host could hold and
        // present when they become current.
        let a_year = 365 * 24 * 60 * 60;
        let device_now = unix_secs_now().expect("clock after the epoch");

        let stamp = timestamp_with_offset(a_year).expect("a stamp");

        assert!(stamp.abs_diff(device_now) <= 5, "stamp moved to {stamp}");
    }

    #[test]
    fn a_device_behind_the_connect_host_signs_at_its_clock() {
        let device_now = unix_secs_now().expect("clock after the epoch");

        let stamp = timestamp_with_offset(90).expect("a stamp");

        assert!(stamp.abs_diff(device_now + 90) <= 5, "stamp at {stamp}");
    }

    #[test]
    fn a_pending_session_carries_the_clock_offset_of_the_dated_answer() {
        // The device is 90 s behind the connect host: the correction is what
        // makes the signed request land inside the 60 s window.
        assert_eq!(
            classify_status_preflight(
                200,
                Some("Wed, 02 Sep 2026 17:50:28 GMT"),
                1_788_371_428 - 90
            ),
            SessionPreflight::Pending { offset_secs: 90 }
        );
    }

    #[test]
    fn a_pending_session_without_a_usable_date_corrects_nothing() {
        assert_eq!(
            classify_status_preflight(200, None, 1_788_371_428),
            SessionPreflight::Pending { offset_secs: 0 }
        );
        assert_eq!(
            classify_status_preflight(200, Some("yesterday"), 1_788_371_428),
            SessionPreflight::Pending { offset_secs: 0 }
        );
    }

    #[test]
    fn a_gone_session_is_told_apart_before_a_signature_is_spent() {
        assert_eq!(
            classify_status_preflight(404, Some("Wed, 02 Sep 2026 17:50:28 GMT"), 1),
            SessionPreflight::Gone
        );
    }

    #[test]
    fn any_other_status_answer_leaves_the_device_clock_in_charge() {
        for status in [304u16, 403, 429, 500, 503] {
            assert_eq!(
                classify_status_preflight(status, Some("Wed, 02 Sep 2026 17:50:28 GMT"), 1),
                SessionPreflight::Unknown,
                "status {status}"
            );
        }
    }

    #[test]
    fn report_request_signs_the_body_it_sends_with_the_log_attached() {
        let req = build_signed_report_request(
            &signing_key(),
            r#"{"platform":"android","area":"other","frequency":"always","what_happened":"The sign-in button does nothing at all, twice."}"#,
            Some(b"\x1f\x8b\x08\x00fake"),
            1_800_000_000,
        )
        .expect("a JSON object report builds");
        assert_eq!(req.url, "https://connect.warrenbrowse.com/v1/forum/report");
        let body: serde_json::Value = serde_json::from_slice(&req.body).expect("json body");
        assert_eq!(body["platform"], "android");
        assert_eq!(
            body["what_happened"],
            "The sign-in button does nothing at all, twice."
        );
        assert_eq!(body["log_gz_b64"], "H4sIAGZha2U=");
        assert_wire_parity(&req, "/v1/forum/report");

        let without = build_signed_report_request(
            &signing_key(),
            r#"{"platform":"android"}"#,
            None,
            1_800_000_000,
        )
        .expect("builds");
        let body: serde_json::Value = serde_json::from_slice(&without.body).expect("json body");
        assert!(body.get("log_gz_b64").is_none());
    }

    #[test]
    fn report_body_is_the_fields_plus_the_log_field_serialised_once_in_key_order() {
        // The desktop daemon signs this body with its own signer and the FFI
        // crates sign it through the builder above: one serialisation, so
        // every platform sends the bytes the vector pins (compact, keys
        // ascending, the log field slotted in among them).
        let body = report_body(
            r#"{"what_happened":"The sign-in button does nothing at all, twice.","area":"other"}"#,
            Some(b"\x1f\x8b\x08\x00fake"),
        )
        .expect("a JSON object report builds");
        assert_eq!(
            body,
            br#"{"area":"other","log_gz_b64":"H4sIAGZha2U=","what_happened":"The sign-in button does nothing at all, twice."}"#
        );
        let without = report_body(r#"{"area":"other"}"#, None).expect("builds");
        assert_eq!(without, br#"{"area":"other"}"#);
    }

    #[test]
    fn report_body_refuses_what_the_signed_builder_refuses() {
        assert_eq!(report_body("[1,2]", None), Err(ForumRequestError::Invalid));
        assert_eq!(
            report_body(r#"{"log_gz_b64":"AAAA"}"#, Some(b"x")),
            Err(ForumRequestError::Invalid)
        );
        let over = vec![0u8; MAX_LOG_GZ_BYTES + 1];
        assert_eq!(
            report_body(r#"{"area":"other"}"#, Some(&over)),
            Err(ForumRequestError::LogTooLarge)
        );
    }

    #[test]
    fn report_request_refuses_a_non_object_or_a_smuggled_log_field() {
        assert_eq!(
            build_signed_report_request(&signing_key(), "[1,2]", None, 1),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_report_request(&signing_key(), "not json", None, 1),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_report_request(&signing_key(), r#"{"log_gz_b64":"AAAA"}"#, Some(b"x"), 1),
            Err(ForumRequestError::Invalid),
            "the log rides in exactly one field, the one this crate fills"
        );
    }

    #[test]
    fn report_request_refuses_a_log_over_the_size_cap_before_signing() {
        // The broker's 413 is a round trip away with 16 MB of body; the
        // Kotlin side guards too, and this is the leg every FFI shares.
        let over = vec![0u8; MAX_LOG_GZ_BYTES + 1];
        assert_eq!(
            build_signed_report_request(
                &signing_key(),
                r#"{"platform":"android"}"#,
                Some(&over),
                1
            ),
            Err(ForumRequestError::LogTooLarge)
        );
    }

    /// warren-connect's `attach::MAX_LOG_GZ_B64_CHARS`: the broker caps the
    /// base64 FIELD, and answers 413 one character over it.
    const BROKER_MAX_LOG_GZ_B64_CHARS: usize = 16_000_000;

    #[test]
    fn report_request_accepts_a_log_exactly_at_the_size_cap() {
        let at_cap = vec![0u8; MAX_LOG_GZ_BYTES];
        let req = build_signed_report_request(
            &signing_key(),
            r#"{"platform":"android"}"#,
            Some(&at_cap),
            1,
        )
        .expect("the cap is inclusive");
        assert!(req.body.len() > MAX_LOG_GZ_BYTES);
    }

    #[test]
    fn a_log_at_the_cap_encodes_within_the_brokers_field_and_one_byte_over_does_not() {
        // The cap is the broker's, translated from base64 characters to gzip
        // bytes: at the cap the field the broker measures is exactly full, so
        // an at-cap upload is accepted on the wire and not just here, and the
        // next byte is the one the broker would refuse after a full upload.
        let at_cap = vec![0u8; MAX_LOG_GZ_BYTES];
        let req = build_signed_report_request(
            &signing_key(),
            r#"{"platform":"android"}"#,
            Some(&at_cap),
            1,
        )
        .expect("the cap is inclusive");
        let body: serde_json::Value = serde_json::from_slice(&req.body).expect("json body");
        let field = body["log_gz_b64"].as_str().expect("the log field");
        assert!(
            field.len() <= BROKER_MAX_LOG_GZ_B64_CHARS,
            "{} base64 chars is over the broker's {BROKER_MAX_LOG_GZ_B64_CHARS}",
            field.len()
        );
        let one_over_encoded = (MAX_LOG_GZ_BYTES + 1).div_ceil(3) * 4;
        assert!(
            one_over_encoded > BROKER_MAX_LOG_GZ_B64_CHARS,
            "the cap is lower than the broker allows: {one_over_encoded} chars would still fit"
        );
    }

    #[test]
    fn status_maps_to_the_desktop_outcomes() {
        assert_eq!(outcome_for_response(200, b"", SID), approved(None));
        assert_eq!(outcome_for_response(204, b"", SID), approved(None));
        assert_eq!(
            outcome_for_response(403, b"", SID),
            ForumLoginOutcome::SubscriptionRequired
        );
        assert_eq!(
            outcome_for_response(401, b"", SID),
            ForumLoginOutcome::Failed(FailReason::Http(401))
        );
        assert_eq!(
            outcome_for_response(404, b"", SID),
            ForumLoginOutcome::Expired
        );
        assert_eq!(
            outcome_for_response(500, b"", SID),
            ForumLoginOutcome::Failed(FailReason::Http(500))
        );
    }

    #[test]
    fn an_approved_body_yields_the_identity_the_desktop_reads() {
        // Same rules as the desktop `parseForumIdentityResponse`: the proquint
        // shape decides, the slot is optional, and a body without a usable
        // handle still approves the login.
        assert_eq!(
            outcome_for_response(
                200,
                br#"{"status":"approved","handle":"lusab-babad-dovok","notify_slot":42}"#,
                SID
            ),
            approved(Some(ForumIdentity {
                handle: "lusab-babad-dovok".into(),
                notify_slot: Some(42),
            }))
        );
        assert_eq!(
            outcome_for_response(
                200,
                br#"{"status":"approved","handle":"lusab-babad-dovok"}"#,
                SID
            ),
            approved(Some(ForumIdentity {
                handle: "lusab-babad-dovok".into(),
                notify_slot: None,
            }))
        );
        assert_eq!(
            outcome_for_response(200, br#"{"status":"approved","handle":"Admin Bob"}"#, SID),
            approved(None)
        );
        assert!(is_forum_handle("lusab-babad-dovok"));
        assert!(!is_forum_handle("lusab-babad"));
        assert!(!is_forum_handle("LUSAB-babad-dovok"));
    }

    #[test]
    fn a_401_carrying_the_clock_token_is_a_clock_skew() {
        // The one 401 the user can repair themselves: connect names it with a
        // frozen JSON token (its sso_flow test pins the exact bytes) so the app
        // can say "fix your clock" instead of "try again in a moment", which
        // was the dead end every 2026-08-18 reporter hit.
        assert_eq!(
            outcome_for_response(401, br#"{"error":"clock_skew"}"#, SID),
            ForumLoginOutcome::ClockSkew
        );
        // The token decides, not the 401: any other body stays generic.
        assert_eq!(
            outcome_for_response(401, b"timestamp outside accepted window", SID),
            ForumLoginOutcome::Failed(FailReason::Http(401))
        );
        // And the 401 decides too: the token on another status means nothing.
        assert_eq!(
            outcome_for_response(500, br#"{"error":"clock_skew"}"#, SID),
            ForumLoginOutcome::Failed(FailReason::Http(500))
        );
        assert_eq!(
            outcome_for_response(200, br#"{"error":"clock_skew"}"#, SID),
            approved(None)
        );
    }

    #[test]
    fn envelope_json_matches_the_ffi_contract() {
        assert_eq!(envelope(&approved(None)), r#"{"ok":true}"#);
        assert_eq!(
            envelope(&approved(Some(ForumIdentity {
                handle: "lusab-babad-dovok".into(),
                notify_slot: Some(42),
            }))),
            r#"{"ok":true,"handle":"lusab-babad-dovok","notify_slot":42}"#
        );
        assert_eq!(
            envelope(&approved(Some(ForumIdentity {
                handle: "lusab-babad-dovok".into(),
                notify_slot: None,
            }))),
            r#"{"ok":true,"handle":"lusab-babad-dovok"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::SubscriptionRequired),
            r#"{"ok":false,"error":"subscription-required"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::ClockSkew),
            r#"{"ok":false,"error":"clock-skew"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::Expired),
            r#"{"ok":false,"error":"expired"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::Failed(FailReason::Transport)),
            r#"{"ok":false,"error":"error","reason":"transport"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::Failed(FailReason::Http(502))),
            r#"{"ok":false,"error":"error","reason":"http-502"}"#
        );
        assert_eq!(
            envelope(&ForumLoginOutcome::Failed(FailReason::Runtime)),
            r#"{"ok":false,"error":"error","reason":"runtime"}"#
        );
    }

    #[test]
    fn report_outcomes_follow_the_connect_status_table() {
        let created = report_outcome_for_response(
            201,
            br#"{"status":"created","topic_id":142,"topic_url":"https://forum.warrenbrowse.com/t/142","handle":"lusab-babad-dovok","notify_slot":7,"logs":"attached"}"#,
        );
        assert_eq!(
            created,
            ReportOutcome::Created {
                topic_id: 142,
                topic_url: Some("https://forum.warrenbrowse.com/t/142".into()),
                identity: Some(ForumIdentity {
                    handle: "lusab-babad-dovok".into(),
                    notify_slot: Some(7),
                }),
                logs: "attached".into(),
            }
        );
        assert_eq!(
            report_envelope(&created),
            r#"{"handle":"lusab-babad-dovok","logs":"attached","notify_slot":7,"ok":true,"topic_id":142,"topic_url":"https://forum.warrenbrowse.com/t/142"}"#
        );
        assert_eq!(
            report_outcome_for_response(201, b"{}"),
            ReportOutcome::Failed(FailReason::Http(201)),
            "a success without a topic id is not a created topic"
        );
        assert_eq!(
            report_outcome_for_response(403, b""),
            ReportOutcome::SubscriptionRequired
        );
        assert_eq!(
            report_outcome_for_response(401, br#"{"error":"clock_skew"}"#),
            ReportOutcome::ClockSkew
        );
        assert_eq!(
            report_outcome_for_response(401, b""),
            ReportOutcome::Failed(FailReason::Http(401))
        );
        assert_eq!(
            report_outcome_for_response(429, b""),
            ReportOutcome::RateLimited
        );
        assert_eq!(
            report_outcome_for_response(413, b""),
            ReportOutcome::TooLarge
        );
        assert_eq!(
            report_outcome_for_response(422, br#"{"error":"invalid_report"}"#),
            ReportOutcome::Invalid
        );
        assert_eq!(
            report_outcome_for_response(502, b""),
            ReportOutcome::ServerError
        );
        assert_eq!(
            report_envelope(&ReportOutcome::RateLimited),
            r#"{"ok":false,"error":"rate-limited"}"#
        );
        assert_eq!(
            report_envelope(&ReportOutcome::Failed(FailReason::Transport)),
            r#"{"ok":false,"error":"error","reason":"transport"}"#
        );
        assert_eq!(
            report_envelope(&ReportOutcome::Failed(FailReason::UploadTimeout)),
            r#"{"ok":false,"error":"error","reason":"upload-timeout"}"#,
            "the Kotlin side keys its resend-without-logs offer on this token"
        );
    }

    #[test]
    fn a_topic_url_off_the_forum_domain_is_not_a_link() {
        // The UI opens the URL with one tap as a link the app vouched for, so
        // a broker answer steered to a foreign origin must lose its link: the
        // topic id still shows, the button does not.
        let created = |url: &str| {
            report_outcome_for_response(
                201,
                format!(r#"{{"status":"created","topic_id":1,"topic_url":"{url}","logs":"none"}}"#)
                    .as_bytes(),
            )
        };
        let link_of = |outcome: ReportOutcome| match outcome {
            ReportOutcome::Created { topic_url, .. } => topic_url,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            link_of(created("https://forum.warrenbrowse.com/t/1")).as_deref(),
            Some("https://forum.warrenbrowse.com/t/1")
        );
        assert_eq!(
            link_of(created("https://Forum.WarrenBrowse.com/t/1?u=2#post_3")).as_deref(),
            Some("https://Forum.WarrenBrowse.com/t/1?u=2#post_3")
        );
        for foreign in [
            "https://evil.example/t/1",
            "https://forum.warrenbrowse.com@evil.example/t/1",
            "https://forum.warrenbrowse.com.evil.example/t/1",
            "https://evilwarrenbrowse.com/t/1",
            "https://forum.warrenbrowse.com:8443/t/1",
            "https:///t/1",
            "http://forum.warrenbrowse.com/t/1",
            // The product table names one forum origin; a sibling host under
            // the same domain (the API, the broker, the bare domain) is not it.
            "https://api.warrenbrowse.com/t/1",
            "https://connect.warrenbrowse.com/t/1",
            "https://warrenbrowse.com/t/1",
        ] {
            assert_eq!(link_of(created(foreign)), None, "{foreign}");
        }
    }

    #[test]
    fn a_created_body_without_a_topic_url_names_no_host_of_its_own() {
        let outcome = report_outcome_for_response(
            201,
            br#"{"status":"created","topic_id":142,"logs":"none"}"#,
        );
        match &outcome {
            ReportOutcome::Created {
                topic_id,
                topic_url,
                ..
            } => {
                assert_eq!(*topic_id, 142);
                assert_eq!(*topic_url, None);
            }
            other => panic!("{other:?}"),
        }
        let envelope = report_envelope(&outcome);
        assert!(!envelope.contains("topic_url"), "{envelope}");
        assert!(!envelope.contains("warrenbrowse"), "{envelope}");
        // A non-https value is not a link the UI may open.
        let odd = report_outcome_for_response(
            201,
            br#"{"status":"created","topic_id":1,"topic_url":"javascript:alert(1)","logs":"none"}"#,
        );
        assert!(
            matches!(
                odd,
                ReportOutcome::Created {
                    topic_url: None,
                    ..
                }
            ),
            "{odd:?}"
        );
    }

    #[test]
    fn the_panel_read_and_the_mark_seen_sign_their_own_paths_over_an_empty_body() {
        // The account read is derived from the signature: the body carries
        // nothing a caller could point at somebody else, and the two writes
        // sign different paths so one signature can never stand in for the
        // other (the daemon pins the same two bodies).
        let read =
            build_signed_notifications_request(&signing_key(), 1_800_000_000).expect("builds");
        assert_eq!(
            read.url,
            "https://connect.warrenbrowse.com/v1/forum/notifications"
        );
        assert_eq!(read.body, b"{}");
        assert_wire_parity(&read, "/v1/forum/notifications");

        let seen =
            build_signed_notifications_seen_request(&signing_key(), 1_800_000_000).expect("builds");
        assert_eq!(
            seen.url,
            "https://connect.warrenbrowse.com/v1/forum/notifications/seen"
        );
        assert_eq!(seen.body, b"{}");
        assert_wire_parity(&seen, "/v1/forum/notifications/seen");
        assert_eq!(header(&seen, "X-Warren-Timestamp"), "1800000000");
    }

    #[test]
    fn the_unlink_signs_its_own_path_over_an_empty_body() {
        // GDPR unlink at account deletion: the account is derived from the
        // signature, so the body names nobody, and its path keeps a
        // notification signature from standing in for it.
        let unlink = build_signed_unlink_request(&signing_key(), 1_800_000_000).expect("builds");
        assert_eq!(
            unlink.url,
            "https://connect.warrenbrowse.com/v1/forum/unlink"
        );
        assert_eq!(unlink.body, b"{}");
        assert_wire_parity(&unlink, "/v1/forum/unlink");
        assert_eq!(header(&unlink, "X-Warren-Timestamp"), "1800000000");
    }

    fn row() -> serde_json::Value {
        serde_json::json!({
            "id": 7,
            "kind": "replied",
            "unread": true,
            "created_at": 1_700_000_000,
            "title": "Port forwarding",
            "actor": "rudop-tijub-sozom",
            "excerpt": "Have you checked the firewall?",
            "path": "/t/86/4"
        })
    }

    fn rows(list: serde_json::Value) -> Vec<ForumNotification> {
        let body = serde_json::json!({ "notifications": list }).to_string();
        parse_forum_notifications(body.as_bytes())
    }

    fn row_with(field: &str, value: serde_json::Value) -> serde_json::Value {
        let mut r = row();
        r[field] = value;
        r
    }

    #[test]
    fn a_well_formed_row_is_read_whole() {
        assert_eq!(
            rows(serde_json::json!([row()])),
            vec![ForumNotification {
                id: 7,
                kind: ForumNotificationKind::Replied,
                unread: true,
                created_at: 1_700_000_000,
                title: Some("Port forwarding".into()),
                actor: Some("rudop-tijub-sozom".into()),
                excerpt: Some("Have you checked the firewall?".into()),
                path: Some("/t/86/4".into()),
            }]
        );
    }

    #[test]
    fn an_unknown_kind_becomes_a_row_rather_than_being_dropped() {
        // A Discourse upgrade adding a type must not make a notification
        // vanish from the panel.
        let parsed = rows(serde_json::json!([row_with("kind", "chat_mention".into())]));
        assert_eq!(parsed[0].kind, ForumNotificationKind::Other);
        assert_eq!(
            ForumNotificationKind::from_token("liked"),
            ForumNotificationKind::Liked
        );
        assert_eq!(ForumNotificationKind::Liked.token(), "liked");
        assert_eq!(ForumNotificationKind::from_token("nope").token(), "other");
    }

    #[test]
    fn a_path_that_is_not_a_forum_post_is_refused() {
        // The path is opened in the user's browser, so anything but the
        // shapes the forum produces would be a way to send them elsewhere.
        for path in [
            "https://evil.example/phish",
            "//evil.example",
            "/t/86/4/../../admin",
            "javascript:alert(1)",
            "/u/someone",
            "/u/someone/messages/group/staff/../../admin",
            "/u/someone/messages/group/staff/extra",
            "/u/someone/messages/group/",
            "/u/someone/messages",
            "//evil.example/messages/group/staff",
        ] {
            let parsed = rows(serde_json::json!([row_with("path", path.into())]));
            assert_eq!(parsed[0].path, None, "must refuse {path}");
        }
    }

    #[test]
    fn the_shapes_the_forum_does_produce_are_kept() {
        for path in [
            "/t/86",
            "/t/86/4",
            "/u/gunak-sibuf-havon/messages/group/staff",
        ] {
            let parsed = rows(serde_json::json!([row_with("path", path.into())]));
            assert_eq!(parsed[0].path.as_deref(), Some(path));
        }
    }

    #[test]
    fn a_row_with_no_usable_identity_or_timestamp_is_dropped() {
        assert!(rows(serde_json::json!([row_with("id", "seven".into())])).is_empty());
        assert!(
            rows(serde_json::json!([row_with(
                "created_at",
                serde_json::Value::Null
            )]))
            .is_empty()
        );
    }

    #[test]
    fn the_text_a_single_row_can_carry_is_bounded() {
        let flood = "x".repeat(5000);
        let parsed = rows(serde_json::json!([row_with("title", flood.clone().into())
            .as_object()
            .cloned()
            .map(|mut m| {
                m.insert("excerpt".into(), flood.clone().into());
                serde_json::Value::Object(m)
            })
            .unwrap()]));
        assert_eq!(parsed[0].title.as_ref().map(String::len), Some(200));
        assert_eq!(parsed[0].excerpt.as_ref().map(String::len), Some(400));
        // Blank text is no text; the panel falls back to its own wording.
        let blank = rows(serde_json::json!([row_with("actor", "   ".into())]));
        assert_eq!(blank[0].actor, None);
    }

    #[test]
    fn a_body_that_is_not_a_list_reads_as_an_empty_panel() {
        // "Nothing here" is the honest rendering of a malformed answer; an
        // error the user cannot act on is not.
        assert!(parse_forum_notifications(b"{}").is_empty());
        assert!(parse_forum_notifications(b"null").is_empty());
        assert!(parse_forum_notifications(b"not json").is_empty());
        assert!(parse_forum_notifications(br#"{"notifications":"nope"}"#).is_empty());
    }

    #[test]
    fn only_the_malformed_rows_of_an_otherwise_usable_answer_are_dropped() {
        let parsed = rows(serde_json::json!([
            row(),
            42,
            null,
            row_with("id", 9.into())
        ]));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].id, 9);
    }

    #[test]
    fn the_panel_read_follows_the_status_and_its_envelope_carries_the_rows() {
        let ok = notifications_outcome_for_response(
            200,
            serde_json::json!({ "notifications": [row_with("excerpt", serde_json::Value::Null)] })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(
            notifications_envelope(&ok),
            r#"{"notifications":[{"actor":"rudop-tijub-sozom","created_at":1700000000,"id":7,"kind":"replied","path":"/t/86/4","title":"Port forwarding","unread":true}],"ok":true}"#
        );
        assert_eq!(
            notifications_outcome_for_response(200, b"{}"),
            ForumNotificationsOutcome::Ok(Vec::new()),
            "an empty answer is an empty panel, never an error"
        );
        assert_eq!(
            notifications_outcome_for_response(502, b""),
            ForumNotificationsOutcome::Failed(FailReason::Http(502))
        );
        assert_eq!(
            notifications_envelope(&ForumNotificationsOutcome::Failed(FailReason::Transport)),
            r#"{"ok":false,"error":"error","reason":"transport"}"#
        );
    }

    #[test]
    fn marking_seen_is_a_yes_or_a_classed_no() {
        assert_eq!(seen_outcome_for_response(204), Ok(()));
        assert_eq!(seen_outcome_for_response(200), Ok(()));
        assert_eq!(seen_outcome_for_response(401), Err(FailReason::Http(401)));
        assert_eq!(seen_envelope(&Ok(())), r#"{"ok":true}"#);
        assert_eq!(
            seen_envelope(&Err(FailReason::Transport)),
            r#"{"ok":false,"error":"error","reason":"transport"}"#
        );
    }

    #[test]
    fn the_attach_body_pins_the_wire_contract() {
        // The three fields warren-connect's `AttachLogsBody` reads, in the
        // sorted order its own integration tests send (serde_json), with the
        // standard base64 alphabet and padding.
        assert_eq!(
            attach_body(SID, 42, b"hello").expect("builds"),
            format!(r#"{{"log_gz_b64":"aGVsbG8=","sid":"{SID}","topic_id":42}}"#).into_bytes()
        );
        assert_eq!(
            attach_body(SID, PRE_TOPIC_ID, b"hello").expect("pre-topic builds"),
            format!(r#"{{"log_gz_b64":"aGVsbG8=","sid":"{SID}","topic_id":0}}"#).into_bytes()
        );
    }

    #[test]
    fn the_report_logs_body_pins_the_wire_contract() {
        // warren-connect's `POST /v1/forum/report/logs` reads these two
        // fields; keys ascending, standard base64, like every other upload.
        assert_eq!(
            report_logs_body(42, b"hello").expect("builds"),
            br#"{"log_gz_b64":"aGVsbG8=","topic_id":42}"#.to_vec()
        );
        assert_eq!(FORUM_REPORT_LOGS_PATH, "/v1/forum/report/logs");
    }

    #[test]
    fn the_report_logs_body_refuses_no_topic_an_empty_log_and_the_caps() {
        // Topic 0 is the attach flow's pre-topic marker: a real topic only.
        assert_eq!(
            report_logs_body(PRE_TOPIC_ID, b"x"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            report_logs_body(MAX_FORUM_TOPIC_ID + 1, b"x"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(report_logs_body(42, b""), Err(ForumRequestError::Invalid));
        let over = vec![0u8; MAX_LOG_GZ_BYTES + 1];
        assert_eq!(
            report_logs_body(42, &over),
            Err(ForumRequestError::LogTooLarge)
        );
        assert!(report_logs_body(MAX_FORUM_TOPIC_ID, b"x").is_ok());
    }

    #[test]
    fn the_attach_body_refuses_a_bad_sid_an_empty_log_and_one_over_the_broker_cap() {
        assert_eq!(
            attach_body("NOTHEX", 42, b"x"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(attach_body(SID, 42, b""), Err(ForumRequestError::Invalid));
        let at_cap = vec![0u8; MAX_LOG_GZ_BYTES];
        assert!(
            attach_body(SID, 42, &at_cap).is_ok(),
            "the cap itself fits the field"
        );
        let over = vec![0u8; MAX_LOG_GZ_BYTES + 1];
        assert_eq!(
            attach_body(SID, 42, &over),
            Err(ForumRequestError::LogTooLarge)
        );
    }

    #[test]
    fn the_attach_body_and_the_builder_refuse_a_topic_no_forum_can_have() {
        // The rule every client applies to a link is the rule the wire
        // applies too: a builder must not sign a topic past the safe integer
        // (the desktop reads it as a JavaScript number), let alone `u64::MAX`.
        assert!(attach_body(SID, MAX_FORUM_TOPIC_ID, b"x").is_ok());
        assert_eq!(
            attach_body(SID, MAX_FORUM_TOPIC_ID + 1, b"x"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            attach_body(SID, u64::MAX, b"x"),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_attach_request(
                &signing_key(),
                SID,
                "connect.warrenbrowse.com",
                u64::MAX,
                b"gz",
                1
            ),
            Err(ForumRequestError::Invalid)
        );
    }

    #[test]
    fn build_signed_attach_request_targets_the_attach_route_at_the_given_stamp() {
        let req = build_signed_attach_request(
            &signing_key(),
            SID,
            "connect.warrenbrowse.com",
            42,
            b"gz",
            1_800_000_000,
        )
        .expect("a valid key + link must build a request");
        assert_eq!(
            req.url,
            "https://connect.warrenbrowse.com/v1/forum/attach-logs"
        );
        // The literal bytes, so a builder that stopped sorting or encoding
        // could not agree with itself here.
        assert_eq!(
            req.body,
            format!(r#"{{"log_gz_b64":"Z3o=","sid":"{SID}","topic_id":42}}"#).into_bytes()
        );
        assert_eq!(header(&req, "X-Warren-Timestamp"), "1800000000");
        assert_wire_parity(&req, FORUM_ATTACH_PATH);
    }

    #[test]
    fn build_signed_attach_request_refuses_what_the_login_builder_refuses() {
        assert_eq!(
            build_signed_attach_request(&signing_key(), SID, "evil.example.com", 42, b"gz", 1),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_attach_request(
                &signing_key(),
                "NOTHEX",
                "connect.warrenbrowse.com",
                42,
                b"gz",
                1
            ),
            Err(ForumRequestError::Invalid)
        );
        assert_eq!(
            build_signed_attach_request(
                &signing_key(),
                SID,
                "connect.warrenbrowse.com",
                42,
                &vec![0u8; MAX_LOG_GZ_BYTES + 1],
                1
            ),
            Err(ForumRequestError::LogTooLarge)
        );
    }

    #[test]
    fn the_pre_transport_gate_refuses_before_any_byte_leaves() {
        // The first leg of the report-size chain, and the allowlist, applied
        // before the status preflight: a refusal here costs no round trip and
        // no signature.
        const HOST: &str = "connect.warrenbrowse.com";
        assert_eq!(refuse_before_transport(SID, HOST, b"gz"), None);
        assert_eq!(
            refuse_before_transport(SID, HOST, &vec![0u8; MAX_LOG_GZ_BYTES]),
            None,
            "the cap itself is sent"
        );
        assert_eq!(
            refuse_before_transport(SID, HOST, &vec![0u8; MAX_LOG_GZ_BYTES + 1]),
            Some(ForumAttachOutcome::TooLarge)
        );
        assert_eq!(
            refuse_before_transport(SID, HOST, b""),
            Some(ForumAttachOutcome::Failed(FailReason::Build))
        );
        assert_eq!(
            refuse_before_transport(SID, "evil.example.com", b"gz"),
            Some(ForumAttachOutcome::Failed(FailReason::Build))
        );
        assert_eq!(
            refuse_before_transport("NOTHEX", HOST, b"gz"),
            Some(ForumAttachOutcome::Failed(FailReason::Build))
        );
    }

    #[test]
    fn the_attach_session_urls_follow_the_allowlist() {
        assert_eq!(
            build_attach_status_url(SID, "connect.warrenbrowse.com").as_deref(),
            Some(
                "https://connect.warrenbrowse.com/v1/attach/0123456789abcdef0123456789abcdef/status"
            )
        );
        assert_eq!(
            build_attach_cancel_url(SID, "connect.warrenbrowse.com").as_deref(),
            Some(
                "https://connect.warrenbrowse.com/v1/attach/0123456789abcdef0123456789abcdef/cancel"
            )
        );
        assert_eq!(build_attach_status_url(SID, "evil.example.com"), None);
        assert_eq!(
            build_attach_cancel_url("NOTHEX", "connect.warrenbrowse.com"),
            None
        );
    }

    #[test]
    fn the_provider_answers_map_like_the_desktop_attach_result() {
        // The table `desktop/.../main/forum-attach.ts` applies, plus the
        // clock-skew refusal the mobile login already tells apart.
        assert_eq!(
            attach_outcome_for_response(200, b"{\"status\":\"attached\"}"),
            ForumAttachOutcome::Attached
        );
        assert_eq!(
            attach_outcome_for_response(200, b"{\"status\":\"received\"}"),
            ForumAttachOutcome::Attached
        );
        assert_eq!(
            attach_outcome_for_response(403, b"{\"error\":\"not_author\"}"),
            ForumAttachOutcome::NotAuthor
        );
        assert_eq!(
            attach_outcome_for_response(404, b""),
            ForumAttachOutcome::Expired
        );
        assert_eq!(
            attach_outcome_for_response(413, b""),
            ForumAttachOutcome::TooLarge
        );
        assert_eq!(
            attach_outcome_for_response(401, b"{\"error\":\"clock_skew\"}"),
            ForumAttachOutcome::ClockSkew
        );
        assert_eq!(
            attach_outcome_for_response(401, b"{\"error\":\"unauthorized\"}"),
            ForumAttachOutcome::Failed(FailReason::Http(401))
        );
        assert_eq!(
            attach_outcome_for_response(500, b""),
            ForumAttachOutcome::ServerError
        );
        assert_eq!(
            attach_outcome_for_response(502, b""),
            ForumAttachOutcome::ServerError
        );
        assert_eq!(
            attach_outcome_for_response(429, b""),
            ForumAttachOutcome::Failed(FailReason::Http(429))
        );
    }

    #[test]
    fn the_attach_envelope_carries_the_class_and_never_a_value() {
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::Attached),
            r#"{"ok":true}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::NotAuthor),
            r#"{"ok":false,"error":"not-author"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::Expired),
            r#"{"ok":false,"error":"expired"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::TooLarge),
            r#"{"ok":false,"error":"too-large"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::ClockSkew),
            r#"{"ok":false,"error":"clock-skew"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::ServerError),
            r#"{"ok":false,"error":"server-error"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::Failed(FailReason::Transport)),
            r#"{"ok":false,"error":"error","reason":"transport"}"#
        );
        assert_eq!(
            attach_envelope(&ForumAttachOutcome::Failed(FailReason::Http(418))),
            r#"{"ok":false,"error":"error","reason":"http-418"}"#
        );
    }

    #[test]
    fn a_typed_code_is_placed_by_the_two_status_reads() {
        // The login status answers first; only a dead login session is asked
        // about as an attach session, and only a pending one is offered as
        // one: a received or cancelled attach session is as spent as a dead
        // login.
        assert_eq!(classify_code_probe(Some(200), None), CodeKind::Login);
        assert_eq!(
            classify_code_probe(Some(404), Some((200, br#"{"status":"pending"}"#))),
            CodeKind::Attach
        );
        assert_eq!(
            classify_code_probe(Some(404), Some((200, br#"{"status":"received"}"#))),
            CodeKind::Gone
        );
        assert_eq!(
            classify_code_probe(
                Some(404),
                Some((200, br#"{"status":"cancelled","reason":"user_cancelled"}"#))
            ),
            CodeKind::Gone
        );
        assert_eq!(
            classify_code_probe(Some(404), Some((404, b""))),
            CodeKind::Gone
        );
        assert_eq!(classify_code_probe(Some(404), None), CodeKind::Unknown);
        assert_eq!(classify_code_probe(Some(503), None), CodeKind::Unknown);
        assert_eq!(classify_code_probe(None, None), CodeKind::Unknown);
    }

    #[test]
    fn the_code_probe_envelope_names_the_kind() {
        assert_eq!(code_probe_envelope(CodeKind::Login), r#"{"kind":"login"}"#);
        assert_eq!(
            code_probe_envelope(CodeKind::Attach),
            r#"{"kind":"attach"}"#
        );
        assert_eq!(code_probe_envelope(CodeKind::Gone), r#"{"kind":"gone"}"#);
        assert_eq!(
            code_probe_envelope(CodeKind::Unknown),
            r#"{"kind":"unknown"}"#
        );
    }

    #[test]
    fn a_topic_id_is_decimal_digits_within_the_safe_integer() {
        // The fixture's rule: digits only (so no sign), at most 2^53 - 1
        // because the desktop carries it through a JavaScript number, and 0
        // is the pre-topic variant.
        assert_eq!(parse_topic_id("42"), Some(42));
        assert_eq!(parse_topic_id("0"), Some(PRE_TOPIC_ID));
        assert_eq!(parse_topic_id("9007199254740991"), Some(MAX_FORUM_TOPIC_ID));
        assert_eq!(parse_topic_id("9007199254740993"), None);
        assert_eq!(parse_topic_id("-1"), None);
        assert_eq!(parse_topic_id("abc"), None);
        assert_eq!(parse_topic_id(""), None);
        assert_eq!(parse_topic_id(" 42"), None);
    }

    #[test]
    fn the_upload_deadline_grows_with_the_body() {
        // A bodyless request keeps close to the mint's 15 s; every MiB, or
        // part of one, buys 10 s; the 16 MB body of a report at the log cap
        // gets three minutes rather than the 15 s that could never carry it.
        assert_eq!(upload_deadline(0), Duration::from_secs(20));
        assert_eq!(upload_deadline(1), Duration::from_secs(30));
        assert_eq!(upload_deadline(1024 * 1024), Duration::from_secs(30));
        assert_eq!(upload_deadline(1024 * 1024 + 1), Duration::from_secs(40));
        assert_eq!(upload_deadline(16 * 1024 * 1024), Duration::from_secs(180));
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn the_meta_answer_names_the_topic_or_the_pre_topic_variant() {
        // warren-connect's `GET /v1/attach/<sid>/meta` since v0.15.8: the
        // topic a live session is bound to, `null` for a pre-topic session.
        assert_eq!(
            parse_attach_meta_topic(br#"{"status":"pending","topic_id":4242}"#),
            Some(AttachTopic::Topic(4242))
        );
        assert_eq!(
            parse_attach_meta_topic(br#"{"status":"pending","topic_id":null}"#),
            Some(AttachTopic::PreTopic)
        );
        assert_eq!(
            parse_attach_meta_topic(
                br#"{"os":"Android 15","status":"received","topic_id":null,"version":"1.2.3"}"#
            ),
            Some(AttachTopic::PreTopic)
        );
        // An older provider, or a body that is not the meta at all: unknown,
        // never a guess at a topic.
        assert_eq!(parse_attach_meta_topic(br#"{"status":"pending"}"#), None);
        assert_eq!(
            parse_attach_meta_topic(br#"{"status":"pending","topic_id":-1}"#),
            None
        );
        assert_eq!(
            parse_attach_meta_topic(br#"{"status":"pending","topic_id":"42"}"#),
            None
        );
        assert_eq!(
            parse_attach_meta_topic(br#"{"status":"pending","topic_id":9007199254740993}"#),
            None
        );
        assert_eq!(parse_attach_meta_topic(b"not json"), None);
        assert_eq!(AttachTopic::PreTopic.id(), PRE_TOPIC_ID);
        assert_eq!(AttachTopic::Topic(4242).id(), 4242);
    }

    #[test]
    fn a_typed_code_is_placed_with_its_topic_by_the_three_reads() {
        // The login status first; a dead login session is asked about as an
        // attach session; a pending attach session is offered with the topic
        // its meta names, and without a readable meta it is not offered at
        // all: a wrong topic would only ever be refused by the provider as a
        // dead session, the very dead end the meta exists to remove.
        let pending = br#"{"status":"pending"}"#;
        assert_eq!(place_code(Some(200), None, None), CodePlacement::Login);
        assert_eq!(
            place_code(
                Some(404),
                Some((200, pending)),
                Some((200, br#"{"status":"pending","topic_id":4242}"#))
            ),
            CodePlacement::Attach(AttachTopic::Topic(4242))
        );
        assert_eq!(
            place_code(
                Some(404),
                Some((200, pending)),
                Some((200, br#"{"status":"pending","topic_id":null}"#))
            ),
            CodePlacement::Attach(AttachTopic::PreTopic)
        );
        assert_eq!(
            place_code(
                Some(404),
                Some((200, pending)),
                Some((200, br#"{"status":"pending"}"#))
            ),
            CodePlacement::Unknown
        );
        assert_eq!(
            place_code(Some(404), Some((200, pending)), Some((404, b""))),
            CodePlacement::Unknown
        );
        assert_eq!(
            place_code(Some(404), Some((200, pending)), None),
            CodePlacement::Unknown
        );
        assert_eq!(
            place_code(Some(404), Some((200, br#"{"status":"received"}"#)), None),
            CodePlacement::Gone
        );
        assert_eq!(
            place_code(Some(404), Some((404, b"")), None),
            CodePlacement::Gone
        );
        assert_eq!(place_code(Some(404), None, None), CodePlacement::Unknown);
        assert_eq!(place_code(None, None, None), CodePlacement::Unknown);
    }

    #[test]
    fn a_bounded_probe_hands_each_read_what_is_left_of_its_budget() {
        use std::time::Duration;
        // A caller cannot interrupt a blocking read from outside, so the
        // reads bound themselves: each takes what the budget still holds,
        // and a budget too thin for one more exchange ends the probe instead
        // of starting a read that could only overrun it.
        let budget = Duration::from_secs(20);
        assert_eq!(
            probe_time_left(budget, Duration::ZERO),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            probe_time_left(budget, Duration::from_secs(12)),
            Some(Duration::from_secs(8))
        );
        assert_eq!(
            probe_time_left(budget, Duration::from_secs(19)),
            Some(Duration::from_secs(1)),
            "one second is the floor of a read worth starting"
        );
        assert_eq!(probe_time_left(budget, Duration::from_millis(19_500)), None);
        assert_eq!(probe_time_left(budget, Duration::from_secs(25)), None);
        assert_eq!(probe_time_left(Duration::ZERO, Duration::ZERO), None);
    }

    #[test]
    fn the_placement_envelope_carries_the_kind_and_the_topic() {
        assert_eq!(
            code_placement_envelope(CodePlacement::Login),
            r#"{"kind":"login"}"#
        );
        assert_eq!(
            code_placement_envelope(CodePlacement::Attach(AttachTopic::Topic(4242))),
            r#"{"kind":"attach","topic_id":4242}"#
        );
        assert_eq!(
            code_placement_envelope(CodePlacement::Attach(AttachTopic::PreTopic)),
            r#"{"kind":"attach","topic_id":0}"#
        );
        assert_eq!(
            code_placement_envelope(CodePlacement::Gone),
            r#"{"kind":"gone"}"#
        );
        assert_eq!(
            code_placement_envelope(CodePlacement::Unknown),
            r#"{"kind":"unknown"}"#
        );
    }
}

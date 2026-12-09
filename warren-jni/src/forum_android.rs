//! The Android exports of the community-forum flows: the wallet-signed login
//! approval, its cancel, the in-app bug report and the problem-report
//! collection behind it, the broadcast activity digest, the panel read and
//! the mark-seen.
//!
//! Everything that decides bytes lives in [`crate::forum`] (shared with iOS)
//! and [`crate::report`]; this module only crosses the JNI boundary, picks
//! the transport, and classes the outcome. Two rules hold on every path:
//! only fixed phrases and coarse classes are ever logged (no sid, no
//! address, no nonce, no body), and the mnemonic lives in a `Zeroizing`
//! buffer for the duration of one call.

use std::time::Duration;

use jnix::{
    FromJava, JnixEnv,
    jni::{
        JNIEnv,
        objects::{JClass, JString},
        sys::{jboolean, jbyteArray, jlong, jstring},
    },
};
use warren_api::{HttpRequest, HttpResponse, HttpTransport, Method, TransportError};
use zeroize::Zeroizing;

use crate::forum::{
    self, CodeKind, CodePlacement, FailReason, ForumAttachOutcome, ForumLoginOutcome,
    ForumNotificationsOutcome, ForumRequestError, ReportOutcome, SessionPreflight,
};
use warren_forum::digest::{DigestState, Fetched, Refresh};

/// The transport the forum requests ride: the VpnService-protected one when
/// the crate carries it, so the request never black-holes into a TUN that is
/// still coming up, is blocking, or is wedged (the token mint learnt this the
/// hard way), and resolves the forum's host on the physical network like
/// every protected transport, never through the tunnel; the plain SDK
/// transport otherwise. Without a registered protector the protected
/// transport is a plain socket, so a device with no VPN service alive behaves
/// exactly as before.
#[cfg(feature = "tunnel")]
type ForumTransport = crate::protected_transport::ProtectedTransport;
#[cfg(not(feature = "tunnel"))]
type ForumTransport = warren_api::reqwest_transport::ReqwestTransport;

fn forum_transport() -> ForumTransport {
    ForumTransport::new()
}

/// The POST of a built forum request.
fn post(signed: forum::SignedForumRequest) -> HttpRequest {
    HttpRequest {
        method: Method::Post,
        url: signed.url,
        headers: signed.headers,
        body: signed.body,
        use_sni: true,
    }
}

/// A GET whose `Date` header is read back, for the clock preflight.
#[cfg(feature = "tunnel")]
async fn get_dated(
    transport: &ForumTransport,
    url: String,
) -> Result<(HttpResponse, Option<String>), TransportError> {
    transport
        .execute_dated(HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Vec::new(),
            use_sni: true,
        })
        .await
}

#[cfg(not(feature = "tunnel"))]
async fn get_dated(
    transport: &ForumTransport,
    url: String,
) -> Result<(HttpResponse, Option<String>), TransportError> {
    let response = transport
        .execute(HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Vec::new(),
            use_sni: true,
        })
        .await?;
    Ok((response, None))
}

/// A conditional GET, for the digest: `If-None-Match` when a validator is
/// held, the response's own validator read back.
#[cfg(feature = "tunnel")]
async fn get_conditional(
    transport: &ForumTransport,
    url: String,
    etag: Option<&str>,
) -> Result<(HttpResponse, Option<String>), TransportError> {
    transport
        .execute_conditional(
            HttpRequest {
                method: Method::Get,
                url,
                headers: Vec::new(),
                body: Vec::new(),
                use_sni: true,
            },
            etag,
        )
        .await
}

/// The SDK client reads no response header, so this arm always refetches;
/// it ships in no build.
#[cfg(not(feature = "tunnel"))]
async fn get_conditional(
    transport: &ForumTransport,
    url: String,
    _etag: Option<&str>,
) -> Result<(HttpResponse, Option<String>), TransportError> {
    let response = transport
        .execute(HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Vec::new(),
            use_sni: true,
        })
        .await?;
    Ok((response, None))
}

/// A POST under a total deadline sized by the caller: the report upload,
/// whose body can run to megabytes, must not die in the mint's 15 s.
#[cfg(feature = "tunnel")]
async fn post_within(
    transport: &ForumTransport,
    request: HttpRequest,
    total: Duration,
) -> Result<HttpResponse, TransportError> {
    transport
        .execute_dated_within(request, total)
        .await
        .map(|(response, _)| response)
}

/// The SDK client carries its own fixed 15 s; this arm ships in no build.
#[cfg(not(feature = "tunnel"))]
async fn post_within(
    transport: &ForumTransport,
    request: HttpRequest,
    _total: Duration,
) -> Result<HttpResponse, TransportError> {
    transport.execute(request).await
}

/// Reads the session's status (`url`, the login's or the attach session's)
/// once before signing. The `Date` header of that TLS-authenticated answer is
/// the trusted clock a device that never synchronised its own can be
/// corrected against, which turns the 2026-08-18 class (every attempt refused
/// by the 60 s window) into a login that works. The classing of the answer is
/// the shared crate's, the same one iOS applies. `flow` names the caller in
/// the log.
async fn preflight(
    transport: &ForumTransport,
    url: Option<String>,
    flow: &str,
) -> SessionPreflight {
    let Some(url) = url else {
        return SessionPreflight::Unknown;
    };
    match get_dated(transport, url).await {
        Ok((response, date)) => {
            let device_now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let verdict =
                forum::classify_status_preflight(response.status, date.as_deref(), device_now);
            match verdict {
                SessionPreflight::Pending { offset_secs } if offset_secs.abs() > 30 => {
                    log::warn!(
                        "{flow}: device clock is {offset_secs} s off the connect host, correcting"
                    );
                }
                SessionPreflight::Unknown => {
                    log::info!(
                        "{flow}: status preflight answered {}, signing with the device clock",
                        response.status
                    );
                }
                SessionPreflight::Pending { .. } | SessionPreflight::Gone => {}
            }
            verdict
        }
        Err(_) => {
            log::warn!("{flow}: status preflight failed (transport), signing anyway");
            SessionPreflight::Unknown
        }
    }
}

/// Sign and submit a forum-login challenge for `sid` to the connect `host`
/// (`POST /v1/forum/login`).
///
/// Mirrors the desktop daemon's SignForumLogin plus its POST: only the opaque
/// `sid` and the connect `host` cross the boundary. The mnemonic derives the
/// signing key for this call and is not retained; the wallet signature never
/// surfaces to Kotlin because the request is signed AND sent here (like every
/// other signed JNI call). `host` is checked against a hard allowlist so a
/// hostile deep link cannot redirect the signed request. Returns the envelope
/// of [`crate::forum::envelope`]: `{"ok":true,...}` with the handle, the slot
/// and the `completion` of a bound approval (the one-time code, and the
/// handoff URL of a same-device one) on acceptance,
/// `{"ok":false,"error":"subscription-required"}` when the wallet has never
/// subscribed (HTTP 403), `clock-skew` when the provider refused the
/// signature for a device clock outside its window, `expired` when the
/// session is gone, or `error` with a `reason` class. The mnemonic, sid,
/// signature, nonce, completion code and handoff URL are never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumLogin<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    sid: JString<'local>,
    host: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let sid = String::from_java(&jnix_env, sid);
    let host = String::from_java(&jnix_env, host);
    let outcome = forum_login(&phrase, &sid, &host);
    let json = forum::envelope(&outcome);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Drive the login: preflight the session (clock offset, dead session), build
/// the signed request at the corrected time, execute it on the shared runtime
/// through the forum transport, and map the answer. Every failure names its
/// class in the log and in the envelope, never a value.
fn forum_login(mnemonic: &str, sid: &str, host: &str) -> ForumLoginOutcome {
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("forumLogin: initLogger must run first");
        return ForumLoginOutcome::Failed(FailReason::Runtime);
    };
    if !forum::is_allowed_connect_host(host) || !forum::is_valid_sid(sid) {
        log::warn!("forumLogin: refused a link outside the allowlist or sid shape");
        return ForumLoginOutcome::Failed(FailReason::Build);
    }
    let transport = forum_transport();
    let offset_secs = match runtime.block_on(preflight(
        &transport,
        forum::build_status_url(sid, host),
        "forumLogin",
    )) {
        SessionPreflight::Pending { offset_secs } => offset_secs,
        SessionPreflight::Gone => {
            log::info!("forumLogin: session already gone before signing");
            return ForumLoginOutcome::Expired;
        }
        SessionPreflight::Unknown => 0,
    };
    let Some(timestamp) = forum::timestamp_with_offset(offset_secs) else {
        log::warn!("forumLogin: could not stamp the request");
        return ForumLoginOutcome::Failed(FailReason::Build);
    };
    let Ok(wallet) = forum::ForumWallet::of(mnemonic) else {
        // No values: the cause could otherwise echo sid/host/mnemonic state.
        log::warn!("forumLogin: could not build signed request");
        return ForumLoginOutcome::Failed(FailReason::Build);
    };
    let started = std::time::Instant::now();
    match runtime.block_on(warren_forum::send_authenticated(
        forum::ForumSessions::process(),
        &wallet.caller(),
        host,
        timestamp,
        |auth| warren_forum::build_signed_request_at(auth, sid, host, timestamp),
        |signed| transport.execute(post(signed)),
    )) {
        Err(forum::SendError::Build) => {
            log::warn!("forumLogin: could not build signed request");
            ForumLoginOutcome::Failed(FailReason::Build)
        }
        Ok(response) => {
            let outcome = forum::outcome_for_response(response.status, &response.body, sid);
            log::info!(
                "forumLogin: provider answered {} in {} ms ({})",
                response.status,
                started.elapsed().as_millis(),
                outcome_class(&outcome)
            );
            outcome
        }
        Err(forum::SendError::Transport(err)) => {
            log::warn!(
                "forumLogin: transport error ({}) after {} ms",
                transport_class(&err),
                started.elapsed().as_millis()
            );
            ForumLoginOutcome::Failed(FailReason::Transport)
        }
    }
}

fn outcome_class(outcome: &ForumLoginOutcome) -> &'static str {
    match outcome {
        ForumLoginOutcome::Approved {
            completion: Some(completion),
            ..
        } if completion.handoff_url().is_some() => "approved, bound, with handoff",
        ForumLoginOutcome::Approved {
            completion: Some(_),
            ..
        } => "approved, bound",
        ForumLoginOutcome::Approved {
            identity: Some(_), ..
        } => "approved with identity",
        ForumLoginOutcome::Approved { .. } => "approved",
        ForumLoginOutcome::SubscriptionRequired => "subscription required",
        ForumLoginOutcome::ClockSkew => "clock skew",
        ForumLoginOutcome::Expired => "expired",
        ForumLoginOutcome::Failed(_) => "failed",
    }
}

/// The transport failure class, the same table the report probes read, so
/// the log of a login and the probe block of the report it leads to name a
/// refused protect or a resolver failure in the same word. The transports'
/// phrases are address-free by construction.
fn transport_class(err: &TransportError) -> &'static str {
    crate::probes::class_of(err)
}

/// Best-effort: tell the connect provider the user declined the forum login
/// (`POST /v1/session/<sid>/cancel`) so the waiting browser page unblocks
/// instead of polling to timeout. Unsigned (no wallet material); mirrors the
/// desktop `cancelForumLogin`. Failures are ignored: the server session expires
/// on its own in 5 minutes.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumLoginCancel<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    sid: JString<'local>,
    host: JString<'local>,
) {
    let jnix_env = JnixEnv::from(env);
    let sid = String::from_java(&jnix_env, sid);
    let host = String::from_java(&jnix_env, host);
    forum_cancel(&sid, &host);
}

fn forum_cancel(sid: &str, host: &str) {
    post_best_effort(forum::build_cancel_url(sid, host));
}

/// An unsigned, bodyless POST whose answer nobody waits for: the two cancel
/// notifications. A failed one just means the browser page polls to its
/// timeout.
fn post_best_effort(url: Option<String>) {
    let Some(url) = url else {
        return;
    };
    let Some(runtime) = crate::android_jni::runtime() else {
        return;
    };
    let request = HttpRequest {
        method: Method::Post,
        url,
        headers: Vec::new(),
        body: Vec::new(),
        use_sni: true,
    };
    let _ = runtime.block_on(forum_transport().execute(request));
}

/// An unsigned GET whose status and body are read back: the two status
/// reads that place a typed code. Only the non-tunnel arm of
/// `get_plain_within` reaches it.
#[cfg(not(feature = "tunnel"))]
async fn get_plain(
    transport: &ForumTransport,
    url: String,
) -> Result<HttpResponse, TransportError> {
    transport
        .execute(HttpRequest {
            method: Method::Get,
            url,
            headers: Vec::new(),
            body: Vec::new(),
            use_sni: true,
        })
        .await
}

/// A GET under a total deadline sized by the caller, status and body read
/// back: the reads of the bounded code probe.
#[cfg(feature = "tunnel")]
async fn get_plain_within(
    transport: &ForumTransport,
    url: String,
    total: Duration,
) -> Result<HttpResponse, TransportError> {
    transport
        .execute_dated_within(
            HttpRequest {
                method: Method::Get,
                url,
                headers: Vec::new(),
                body: Vec::new(),
                use_sni: true,
            },
            total,
        )
        .await
        .map(|(response, _)| response)
}

/// The SDK client carries its own fixed 15 s; this arm ships in no build.
#[cfg(not(feature = "tunnel"))]
async fn get_plain_within(
    transport: &ForumTransport,
    url: String,
    _total: Duration,
) -> Result<HttpResponse, TransportError> {
    get_plain(transport, url).await
}

/// The envelope handed back to Kotlin, or null when the JVM string cannot
/// be allocated (the caller then sees an exception, never a forged answer).
fn envelope_or_null(env: &JnixEnv<'_>, json: String) -> jstring {
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Sign and submit the attach-logs upload (`POST /v1/forum/attach-logs`) for
/// the forum's "attach your logs" page: `sid` and `host` from the deep link,
/// `topic_id` the topic the logs join (0 for a pre-topic session, where the
/// report is still being composed), `log_gz` the gzipped redacted problem
/// report. The mirror of the desktop `approveForumAttach` plus the daemon's
/// signer: preflight the session (clock offset, dead session), sign the body
/// at the corrected time, send it under the body-sized upload deadline, and
/// class the answer. Returns the envelope of [`crate::forum::attach_envelope`]:
/// `{"ok":true}` when attached or parked, `{"ok":false,"error":"not-author"}`
/// (403), `expired` (404, which also covers a topic the session is not bound
/// to), `too-large` (over the cap here, or 413), `clock-skew`, `server-error`
/// (5xx), or `error` with a `reason` class. The mnemonic, sid, signature and
/// report are never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumAttachLogs<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    sid: JString<'local>,
    topic_id: jlong,
    host: JString<'local>,
    log_gz: jbyteArray,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let sid = String::from_java(&jnix_env, sid);
    let host = String::from_java(&jnix_env, host);
    let log_gz = if log_gz.is_null() {
        None
    } else {
        jnix_env.convert_byte_array(log_gz).ok()
    };
    // A negative topic or an unreadable array is the caller's bug: nothing
    // is signed for it, and the class says so.
    let outcome = match (u64::try_from(topic_id), log_gz) {
        (Ok(topic_id), Some(log_gz)) => forum_attach_logs(&phrase, &sid, &host, topic_id, &log_gz),
        _ => ForumAttachOutcome::Failed(FailReason::Build),
    };
    envelope_or_null(&jnix_env, forum::attach_envelope(&outcome))
}

fn forum_attach_logs(
    mnemonic: &str,
    sid: &str,
    host: &str,
    topic_id: u64,
    log_gz: &[u8],
) -> ForumAttachOutcome {
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("forumAttachLogs: initLogger must run first");
        return ForumAttachOutcome::Failed(FailReason::Runtime);
    };
    if let Some(refused) = forum::refuse_before_transport(sid, host, log_gz) {
        log::warn!(
            "forumAttachLogs: refused before transport ({})",
            attach_class(&refused)
        );
        return refused;
    }
    let transport = forum_transport();
    let offset_secs = match runtime.block_on(preflight(
        &transport,
        forum::build_attach_status_url(sid, host),
        "forumAttachLogs",
    )) {
        SessionPreflight::Pending { offset_secs } => offset_secs,
        SessionPreflight::Gone => {
            log::info!("forumAttachLogs: session already gone before signing");
            return ForumAttachOutcome::Expired;
        }
        SessionPreflight::Unknown => 0,
    };
    let Some(timestamp) = forum::timestamp_with_offset(offset_secs) else {
        log::warn!("forumAttachLogs: could not stamp the request");
        return ForumAttachOutcome::Failed(FailReason::Build);
    };
    match forum::attach_body(sid, topic_id, log_gz) {
        Ok(_) => {}
        Err(ForumRequestError::LogTooLarge) => return ForumAttachOutcome::TooLarge,
        Err(_) => {
            log::warn!("forumAttachLogs: could not build signed request");
            return ForumAttachOutcome::Failed(FailReason::Build);
        }
    }
    let Ok(wallet) = forum::ForumWallet::of(mnemonic) else {
        log::warn!("forumAttachLogs: could not build signed request");
        return ForumAttachOutcome::Failed(FailReason::Build);
    };
    let bytes = log_gz.len();
    // Each request under its own body-sized deadline: the upload's runs to
    // megabytes, the login a session may need first is a few hundred bytes.
    let deadline = forum::upload_deadline(bytes);
    let started = std::time::Instant::now();
    match runtime.block_on(warren_forum::send_authenticated(
        forum::ForumSessions::process(),
        &wallet.caller(),
        host,
        timestamp,
        |auth| {
            warren_forum::build_signed_attach_request(auth, sid, host, topic_id, log_gz, timestamp)
        },
        |signed| {
            let within = forum::upload_deadline(signed.body.len());
            post_within(&transport, post(signed), within)
        },
    )) {
        Err(forum::SendError::Build) => {
            log::warn!("forumAttachLogs: could not build signed request");
            ForumAttachOutcome::Failed(FailReason::Build)
        }
        Ok(response) => {
            let outcome = forum::attach_outcome_for_response(response.status, &response.body);
            log::info!(
                "forumAttachLogs: provider answered {} in {} ms for a {} byte body ({})",
                response.status,
                started.elapsed().as_millis(),
                bytes,
                attach_class(&outcome)
            );
            outcome
        }
        Err(forum::SendError::Transport(err)) => {
            let class = transport_class(&err);
            log::warn!(
                "forumAttachLogs: transport error ({class}) after {} ms of a {} s deadline for a {bytes} byte log",
                started.elapsed().as_millis(),
                deadline.as_secs()
            );
            if class == "read-timeout" {
                ForumAttachOutcome::Failed(FailReason::UploadTimeout)
            } else {
                ForumAttachOutcome::Failed(FailReason::Transport)
            }
        }
    }
}

fn attach_class(outcome: &ForumAttachOutcome) -> &'static str {
    match outcome {
        ForumAttachOutcome::Attached => "attached",
        ForumAttachOutcome::NotAuthor => "not author",
        ForumAttachOutcome::Expired => "expired",
        ForumAttachOutcome::TooLarge => "too large",
        ForumAttachOutcome::ClockSkew => "clock skew",
        ForumAttachOutcome::ServerError => "server error",
        ForumAttachOutcome::Failed(_) => "failed",
    }
}

/// Best-effort: tell the connect provider the user declined the attach
/// (`POST /v1/attach/<sid>/cancel`) so the waiting forum page shows
/// "cancelled" instead of polling to its timeout. Unsigned; mirrors the
/// desktop `cancelForumAttach`. Failures are ignored: the session expires on
/// its own in 30 minutes.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumAttachCancel<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    sid: JString<'local>,
    host: JString<'local>,
) {
    let jnix_env = JnixEnv::from(env);
    let sid = String::from_java(&jnix_env, sid);
    let host = String::from_java(&jnix_env, host);
    post_best_effort(forum::build_attach_cancel_url(&sid, &host));
}

/// Places a session id typed by hand before any consent is raised: the
/// login status read first, the attach status read only when the login one
/// answers 404, the attach meta only when that one is pending (it names the
/// topic the code cannot carry). Returns `{"kind":"login"|"gone"|"unknown"}`
/// or `{"kind":"attach","topic_id":N}` with 0 for a pre-topic session
/// ([`crate::forum::code_placement_envelope`]). The three reads share
/// `budget_millis`: each takes what is left of it, and a budget too thin for
/// one more read ends the probe as `unknown`, because a Kotlin timeout over
/// this call returns without stopping it. Unsigned, no wallet material;
/// blocks for at most the budget, so invoke off the main thread. The sid is
/// never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumCodeProbe<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    sid: JString<'local>,
    host: JString<'local>,
    budget_millis: jlong,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let sid = String::from_java(&jnix_env, sid);
    let host = String::from_java(&jnix_env, host);
    let budget = Duration::from_millis(u64::try_from(budget_millis).unwrap_or(0));
    let placement = forum_code_probe(&sid, &host, budget);
    envelope_or_null(&jnix_env, forum::code_placement_envelope(placement))
}

/// The placement's kind for the log: never the topic, which pairs the
/// device with a public forum topic.
fn placement_kind(placement: CodePlacement) -> &'static str {
    match placement {
        CodePlacement::Login => "login",
        CodePlacement::Attach(_) => "attach",
        CodePlacement::Gone => "gone",
        CodePlacement::Unknown => "unknown",
    }
}

fn forum_code_probe(sid: &str, host: &str, budget: Duration) -> CodePlacement {
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("forumCodeProbe: initLogger must run first");
        return CodePlacement::Unknown;
    };
    let (Some(login_url), Some(attach_url), Some(meta_url)) = (
        forum::build_status_url(sid, host),
        forum::build_attach_status_url(sid, host),
        forum::build_attach_meta_url(sid, host),
    ) else {
        log::warn!("forumCodeProbe: refused a code outside the allowlist or sid shape");
        return CodePlacement::Unknown;
    };
    let transport = forum_transport();
    let started = std::time::Instant::now();
    let read = |url: String, what: &str| {
        let Some(left) = forum::probe_time_left(budget, started.elapsed()) else {
            log::warn!("forumCodeProbe: budget spent before the {what} read");
            return None;
        };
        match runtime.block_on(get_plain_within(&transport, url, left)) {
            Ok(response) => Some((response.status, response.body)),
            Err(err) => {
                log::warn!(
                    "forumCodeProbe: {what} read failed ({})",
                    transport_class(&err)
                );
                None
            }
        }
    };
    let login_status = read(login_url, "login status").map(|(status, _)| status);
    let attach = if login_status == Some(404) {
        read(attach_url, "attach status")
    } else {
        None
    };
    // The meta is read only for a pending attach session: it names the topic
    // a code typed by hand cannot carry, and nothing else needs it.
    let pending = matches!(
        forum::classify_code_probe(
            login_status,
            attach
                .as_ref()
                .map(|(status, body)| (*status, body.as_slice()))
        ),
        CodeKind::Attach
    );
    let meta = if pending {
        read(meta_url, "attach meta")
    } else {
        None
    };
    let placement = forum::place_code(
        login_status,
        attach
            .as_ref()
            .map(|(status, body)| (*status, body.as_slice())),
        meta.as_ref()
            .map(|(status, body)| (*status, body.as_slice())),
    );
    log::info!(
        "forumCodeProbe: login status {:?}, attach status {:?}, meta status {:?}: {} after {} ms",
        login_status,
        attach.as_ref().map(|(status, _)| *status),
        meta.as_ref().map(|(status, _)| *status),
        placement_kind(placement),
        started.elapsed().as_millis()
    );
    placement
}

/// Sign and submit an in-app bug report (`POST /v1/forum/report`).
///
/// `report_json` is the form as one JSON object (the connect contract's field
/// names); `log_gz` is the gzipped redacted problem report, or null to file
/// the report without logs. Signed AND sent here, like the login. Returns the
/// envelope of [`crate::forum::report_envelope`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumReport<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
    report_json: JString<'local>,
    log_gz: jbyteArray,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let report_json = String::from_java(&jnix_env, report_json);
    let log_gz = if log_gz.is_null() {
        None
    } else {
        match jnix_env.convert_byte_array(log_gz) {
            Ok(bytes) => Some(bytes),
            Err(_) => {
                let json = forum::report_envelope(&ReportOutcome::Failed(FailReason::Build));
                return match jnix_env.new_string(json) {
                    Ok(s) => s.into_inner() as jstring,
                    Err(_) => std::ptr::null_mut(),
                };
            }
        }
    };
    let outcome = forum_report(&phrase, &report_json, log_gz.as_deref());
    let json = forum::report_envelope(&outcome);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

/// Same shape as the login: a clock preflight against the connect host (its
/// health endpoint, since a report has no session), the signed request at the
/// corrected time, the forum transport, a classed outcome.
fn forum_report(mnemonic: &str, report_json: &str, log_gz: Option<&[u8]>) -> ReportOutcome {
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("forumReport: initLogger must run first");
        return ReportOutcome::Failed(FailReason::Runtime);
    };
    let transport = forum_transport();
    let offset_secs = connect_clock_offset(runtime, &transport, "forumReport");
    let Some(timestamp) = forum::timestamp_with_offset(offset_secs) else {
        return ReportOutcome::Failed(FailReason::Build);
    };
    let bytes = match warren_forum::report_body(report_json, log_gz) {
        Ok(body) => body.len(),
        Err(ForumRequestError::LogTooLarge) => {
            log::warn!("forumReport: log over the size cap, not sent");
            return ReportOutcome::TooLarge;
        }
        // `Invalid` and any refusal class added later: nothing was sent, so
        // the honest outcome is the build failure, never a retry.
        Err(_) => {
            log::warn!("forumReport: could not build signed request");
            return ReportOutcome::Failed(FailReason::Build);
        }
    };
    let Ok(wallet) = forum::ForumWallet::of(mnemonic) else {
        log::warn!("forumReport: could not build signed request");
        return ReportOutcome::Failed(FailReason::Build);
    };
    let deadline = forum::upload_deadline(bytes);
    let started = std::time::Instant::now();
    match runtime.block_on(warren_forum::send_authenticated(
        forum::ForumSessions::process(),
        &wallet.caller(),
        forum::connect_host(),
        timestamp,
        |auth| warren_forum::build_signed_report_request(auth, report_json, log_gz, timestamp),
        |signed| {
            let within = forum::upload_deadline(signed.body.len());
            post_within(&transport, post(signed), within)
        },
    )) {
        Err(forum::SendError::Build) => {
            log::warn!("forumReport: could not build signed request");
            ReportOutcome::Failed(FailReason::Build)
        }
        Ok(response) => {
            let outcome = forum::report_outcome_for_response(response.status, &response.body);
            log::info!(
                "forumReport: provider answered {} in {} ms for a {} byte body ({})",
                response.status,
                started.elapsed().as_millis(),
                bytes,
                report_class(&outcome)
            );
            outcome
        }
        Err(forum::SendError::Transport(err)) => {
            let class = transport_class(&err);
            log::warn!(
                "forumReport: transport error ({class}) after {} ms of a {} s deadline for a {bytes} byte body",
                started.elapsed().as_millis(),
                deadline.as_secs()
            );
            // A deadline run out WITH logs attached is the uplink, not the
            // network: the UI offers the resend without them.
            if log_gz.is_some() && class == "read-timeout" {
                ReportOutcome::Failed(FailReason::UploadTimeout)
            } else {
                ReportOutcome::Failed(FailReason::Transport)
            }
        }
    }
}

/// The device clock's offset from the connect host, from a dated GET of its
/// health endpoint: the flows with no session (the report, the panel read,
/// the mark-seen) have no status URL to read, and the health answer carries
/// the same trusted `Date`. Zero when the preflight itself fails: the request
/// is then signed with the device clock and the provider decides, as before
/// the preflight existed.
fn connect_clock_offset(
    runtime: &tokio::runtime::Runtime,
    transport: &ForumTransport,
    flow: &str,
) -> i64 {
    let device_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let health = format!("https://{}/healthz", forum::connect_host());
    match runtime.block_on(get_dated(transport, health)) {
        Ok((_, date)) => date
            .as_deref()
            .and_then(|d| forum::clock_offset_secs(d, device_now))
            .unwrap_or(0),
        Err(err) => {
            log::warn!(
                "{flow}: clock preflight failed ({}), signing anyway",
                transport_class(&err)
            );
            0
        }
    }
}

/// The verified digest held for this process, and the facts that guard it.
/// In memory only, like the daemon's: a badge is never read off a disk cache.
static DIGEST: parking_lot::Mutex<DigestState> = parking_lot::Mutex::new(DigestState::new());

/// One fetch of the broadcast forum activity digest (`GET /v3/forum/digest`
/// on the API host under the server anchor followed, and the conditional
/// `GET /v1/forum/digest` against the pinned server key when `/v3` answers
/// 404), with the anti-rollback and freshness rules of
/// [`warren_forum::digest`]. Returns `{"counts":"<hex>"|null,"fetch":"<class>"}`:
/// `counts` is the whole anonymous document while a fresh one is held (Kotlin
/// indexes its own slot into it), `fetch` is `ok`, `not-modified`, `rejected`
/// or `transport`, on which Kotlin sizes its next delay. Kotlin runs the
/// cadence (a minute in the foreground, a fetch on resume), so the request
/// carries no account and no cadence can be tied to one. Blocks on a network
/// GET: invoke off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumDigestFetch<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let json = forum_digest_fetch();
    match env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn forum_digest_fetch() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("forumDigest: initLogger must run first");
        return warren_forum::digest::envelope(None, Refresh::Transport);
    };
    let api_url = crate::product::PRODUCT_API_URL;
    let url = format!("{}/v1/forum/digest", api_url.trim_end_matches('/'));
    let etag = DIGEST.lock().etag();
    let transport = forum_transport();
    let legacy = || async {
        match get_conditional(&transport, url, etag.as_deref()).await {
            Ok((response, new_etag)) => match response.status {
                304 => Fetched::NotModified,
                200 => Fetched::Body {
                    body: String::from_utf8(response.body).unwrap_or_default(),
                    etag: new_etag,
                },
                other => Fetched::Status(other),
            },
            Err(err) => {
                log::debug!("forumDigest: fetch failed ({})", transport_class(&err));
                Fetched::Transport
            }
        }
    };
    // `/v3` under the server anchor followed, the conditional legacy read on
    // a 404 only. The `/v3` reads ride the shared API stack, like the notices
    // and the exit list: the succession chain a read may ask for first never
    // leaves outside the tunnel on the forum's protected socket.
    let api = crate::android_jni::api_transport();
    let fetched = runtime.block_on(warren_forum::digest::read(
        warren_product_env::followed::follower(warren_product_env::Anchor::ServerKey),
        &|path| crate::v3_reads::get(&api, api_url, path),
        legacy,
    ));
    let mut state = DIGEST.lock();
    let refresh = match (crate::product::server_pins(), fetched) {
        (Ok(pins), fetched) => state.accept(fetched, pins),
        (Err(unprovisioned), Fetched::Body { .. }) => {
            log::error!("forumDigest: refused, {unprovisioned}");
            Refresh::Rejected
        }
        // Not a legacy body, so no pin is read: a `/v3` document verified
        // under the anchor followed needs none.
        (Err(_), fetched) => state.accept(fetched, &[]),
    };
    let counts = state.counts(now);
    warren_forum::digest::envelope(counts.as_deref(), refresh)
}

/// The caller's own forum notifications (`POST /v1/forum/notifications`),
/// signed with the wallet and sent here like the login. Called when the user
/// opens the activity panel, never on a timer: this is the one request tied
/// to an account. Returns the envelope of [`crate::forum::notifications_envelope`]:
/// `{"ok":true,"notifications":[..]}` with rows already validated in the
/// shared crate, or `{"ok":false,"error":"error","reason":"<class>"}`. The
/// mnemonic, signature and body are never logged.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumNotifications<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let outcome = forum_notifications(&phrase);
    let json = forum::notifications_envelope(&outcome);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn forum_notifications(mnemonic: &str) -> ForumNotificationsOutcome {
    match signed_forum_post(mnemonic, "forumNotifications", |auth, timestamp| {
        warren_forum::build_signed_notifications_request(auth, timestamp)
    }) {
        Ok(response) => {
            let outcome =
                forum::notifications_outcome_for_response(response.status, &response.body);
            log::info!(
                "forumNotifications: provider answered {} ({})",
                response.status,
                match &outcome {
                    ForumNotificationsOutcome::Ok(rows) => format!("{} rows", rows.len()),
                    ForumNotificationsOutcome::Failed(_) => "failed".to_owned(),
                }
            );
            outcome
        }
        Err(reason) => ForumNotificationsOutcome::Failed(reason),
    }
}

/// Marks the caller's own forum notification list seen
/// (`POST /v1/forum/notifications/seen`), what opening the forum bell does
/// there. Signed over its own path, so the read's signature cannot be replayed
/// as this write. Returns `{"ok":true}` or the classed failure.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_forumNotificationsSeen<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    mnemonic: JString<'local>,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let phrase = Zeroizing::new(String::from_java(&jnix_env, mnemonic));
    let outcome = forum_notifications_seen(&phrase);
    let json = forum::seen_envelope(&outcome);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn forum_notifications_seen(mnemonic: &str) -> Result<(), FailReason> {
    let response = signed_forum_post(mnemonic, "forumNotificationsSeen", |auth, timestamp| {
        warren_forum::build_signed_notifications_seen_request(auth, timestamp)
    })?;
    let outcome = forum::seen_outcome_for_response(response.status);
    log::info!(
        "forumNotificationsSeen: provider answered {} ({})",
        response.status,
        if outcome.is_ok() { "seen" } else { "failed" }
    );
    outcome
}

/// The shape the two account-bound calls share: the clock preflight against
/// the connect host, the signed request at the corrected time, the forum
/// transport. `build` is the shared-crate builder for the route.
fn signed_forum_post(
    mnemonic: &str,
    flow: &str,
    build: fn(&forum::ForumAuth<'_>, u64) -> Result<forum::SignedForumRequest, ForumRequestError>,
) -> Result<HttpResponse, FailReason> {
    let Some(runtime) = crate::android_jni::runtime() else {
        log::warn!("{flow}: initLogger must run first");
        return Err(FailReason::Runtime);
    };
    let transport = forum_transport();
    let offset_secs = connect_clock_offset(runtime, &transport, flow);
    let timestamp = forum::timestamp_with_offset(offset_secs).ok_or(FailReason::Build)?;
    let wallet = forum::ForumWallet::of(mnemonic).map_err(|_| {
        log::warn!("{flow}: could not build signed request");
        FailReason::Build
    })?;
    let started = std::time::Instant::now();
    runtime
        .block_on(warren_forum::send_authenticated(
            forum::ForumSessions::process(),
            &wallet.caller(),
            forum::connect_host(),
            timestamp,
            |auth| build(auth, timestamp),
            |signed| transport.execute(post(signed)),
        ))
        .map_err(|error| match error {
            forum::SendError::Build => {
                log::warn!("{flow}: could not build signed request");
                FailReason::Build
            }
            forum::SendError::Transport(err) => {
                log::warn!(
                    "{flow}: transport error ({}) after {} ms",
                    transport_class(&err),
                    started.elapsed().as_millis()
                );
                FailReason::Transport
            }
        })
}

fn report_class(outcome: &ReportOutcome) -> &'static str {
    match outcome {
        ReportOutcome::Created { .. } => "created",
        ReportOutcome::SubscriptionRequired => "subscription required",
        ReportOutcome::ClockSkew => "clock skew",
        ReportOutcome::RateLimited => "rate limited",
        ReportOutcome::TooLarge => "too large",
        ReportOutcome::Invalid => "invalid",
        ReportOutcome::ServerError => "server error",
        ReportOutcome::Failed(_) => "failed",
    }
}

/// Collects the redacted problem report into `output_path`.
///
/// `metadata_json` is one JSON object of the platform facts Kotlin read;
/// `redact_json` a JSON array of strings to redact (the wallet address);
/// `app_log_dir` the Kotlin log directory. The Rust log directory is the one
/// `initLogger` writes. `for_send` says the report is about to be sent: only
/// then do the live network probes run, one of them on a socket that bypasses
/// the TUN; a report collected to be read ("View the logs") reaches no host
/// and records the probe keys as `not-run`. Returns `{"ok":true,"bytes":N}`
/// or `{"ok":false,"error":"<class>"}`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_warrenbrowse_vpn_jni_WarrenJni_collectProblemReport<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    metadata_json: JString<'local>,
    redact_json: JString<'local>,
    app_log_dir: JString<'local>,
    output_path: JString<'local>,
    for_send: jboolean,
) -> jstring {
    let jnix_env = JnixEnv::from(env);
    let metadata_json = String::from_java(&jnix_env, metadata_json);
    let redact_json = String::from_java(&jnix_env, redact_json);
    let app_log_dir = std::path::PathBuf::from(String::from_java(&jnix_env, app_log_dir));
    let output_path = std::path::PathBuf::from(String::from_java(&jnix_env, output_path));
    let result = collect(
        &metadata_json,
        &redact_json,
        &app_log_dir,
        &output_path,
        for_send != 0,
    );
    let json = crate::report::collect_envelope(&result);
    match jnix_env.new_string(json) {
        Ok(s) => s.into_inner() as jstring,
        Err(_) => std::ptr::null_mut(),
    }
}

fn collect(
    metadata_json: &str,
    redact_json: &str,
    app_log_dir: &std::path::Path,
    output_path: &std::path::Path,
    for_send: bool,
) -> Result<u64, String> {
    let mut metadata = crate::report::parse_metadata(metadata_json)?;
    let mut redact = crate::report::parse_redact_strings(redact_json);
    // Past Kotlin's cap on purpose: one per node, and none may stay in clear.
    redact.extend(crate::android_jni::cached_cover_domains());
    // Why the tunnel cannot come up on this network, without naming a node.
    #[cfg(feature = "tunnel")]
    let network_families = crate::entry_families::measure_network_families();
    #[cfg(not(feature = "tunnel"))]
    let network_families = None;
    metadata.extend(crate::dial_facts::header(network_families));
    let Some(rust_log_dir) = crate::android_jni::rust_log_dir() else {
        return Err("initLogger must run first".to_owned());
    };
    let Some(runtime) = crate::android_jni::runtime() else {
        return Err("initLogger must run first".to_owned());
    };
    let started = std::time::Instant::now();
    if for_send {
        // The live legs, measured at the send: the report describes the
        // network the POST that follows it will cross.
        let device_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // `try_new`, never `new`: this is an `extern "system"` frame, and a
        // panic here would unwind out of it and take the process down where
        // the collector already has an error channel.
        let default = warren_api::reqwest_transport::ReqwestTransport::try_new().ok();
        if default.is_none() {
            log::warn!("collectProblemReport: default client unavailable, its legs are skipped");
        }
        metadata.extend(runtime.block_on(crate::probes::run(
            &crate::probes::ProbeTargets::production(),
            &forum_transport(),
            default.as_ref(),
            device_now,
        )));
        log::info!(
            "collectProblemReport: probes done in {} ms",
            started.elapsed().as_millis()
        );
    } else {
        metadata.extend(crate::probes::not_run());
    }
    let result = crate::report::collect(metadata, redact, &rust_log_dir, app_log_dir, output_path);
    match &result {
        Ok(bytes) => log::info!(
            "collectProblemReport: {bytes} bytes in {} ms",
            started.elapsed().as_millis()
        ),
        Err(reason) => log::warn!("collectProblemReport: {reason}"),
    }
    result
}

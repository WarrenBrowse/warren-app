//! Forum login v3 (`vectors/forum_login_v3.json`): the app logs in to
//! warren-connect itself under authentication `/v2` (`POST /v2/auth/login`,
//! audience [`AUDIENCE_FORUM`]), and every forum request then carries the
//! session headers and tag in place of the `/v1` wallet signature, its body
//! and its answers unchanged. An account that registered its key set is
//! refused the wallet signature (`401 update_required`), so this is the only
//! way such an account reaches the forum.
//!
//! A warren-connect without `/v2` answers the login 404: the request then
//! goes out under the wallet signature of `forum_login_v2.json`, and that
//! answer is remembered for the process. An account with no key set yet
//! (`401 not_registered`) is signed for by its wallet too, without memory:
//! the app registers the key set at warren-api, and the next request logs in.
//!
//! [`send_authenticated`] is the whole flow, transport-agnostic: each FFI
//! crate hands it the request it builds and the function that sends one.

use std::future::Future;
use std::sync::{Mutex, PoisonError};

use warren_api::{DeviceId, HttpResponse};
use warren_contract::account_keys::{HEDGE_LEN, Hedge, KeyHolder};
use warren_contract::auth_v2::{self, LoginFields, SessionGrant};
pub use warren_contract::auth_v2::{AUDIENCE_FORUM, SessionCredential};
use warren_contract::dto::AuthRefusal;
use warren_identity::ed25519_dalek::{SigningKey, VerifyingKey};
use warren_identity::{AccountKeys, WarrenIdentity};

use crate::{ForumRequestError, SignedForumRequest, is_allowed_connect_host, nonce_16};

/// The path of the login to warren-connect.
pub const SESSION_LOGIN_PATH: &str = "/v2/auth/login";

/// How one forum request is authenticated.
#[derive(Clone, Copy)]
pub enum ForumAuth<'a> {
    /// The `/v1` wallet signature (`forum_login_v2.json`).
    Wallet(&'a SigningKey),
    /// The session warren-connect granted (`forum_login_v3.json`).
    Session(&'a SessionCredential),
}

/// What can sign a forum request: a wallet key (`/v1`), a session (`/v2`),
/// or either one as a [`ForumAuth`].
pub trait ForumSigner {
    /// How this signer authenticates a request.
    fn forum_auth(&self) -> ForumAuth<'_>;
}

impl ForumSigner for SigningKey {
    fn forum_auth(&self) -> ForumAuth<'_> {
        ForumAuth::Wallet(self)
    }
}

impl ForumSigner for SessionCredential {
    fn forum_auth(&self) -> ForumAuth<'_> {
        ForumAuth::Session(self)
    }
}

impl ForumSigner for ForumAuth<'_> {
    fn forum_auth(&self) -> ForumAuth<'_> {
        *self
    }
}

/// Who logs in: the wallet, the install's device when it has one, and the
/// `<name>/<semver>` label of the build (`warren-app/1.2.0`).
pub struct ForumCaller<'a> {
    /// The wallet identity, built from its seed so it holds the account keys.
    pub identity: &'a WarrenIdentity,
    /// The device the install registered, if any.
    pub device: Option<DeviceId>,
    /// The client label the login names.
    pub client: &'a str,
}

/// Build the login of `caller` to the connect `host`, stamped `timestamp`.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] if the host is not allowlisted, the
/// identity holds no account keys, the OS RNG is unusable or the label is
/// malformed.
pub fn build_session_login_request(
    caller: &ForumCaller<'_>,
    host: &str,
    timestamp: u64,
) -> Result<SignedForumRequest, ForumRequestError> {
    if !is_allowed_connect_host(host) {
        return Err(ForumRequestError::Invalid);
    }
    let keys = caller
        .identity
        .account_keys()
        .ok_or(ForumRequestError::Invalid)?;
    let nonce = nonce_16().ok_or(ForumRequestError::Invalid)?;
    let mut hedge: Hedge = [0u8; HEDGE_LEN];
    getrandom::getrandom(&mut hedge).map_err(|_| ForumRequestError::Invalid)?;
    // A label the broker would count as "other" (an install that does not
    // know its version yet) names the SDK instead, as warren-api logins do.
    let client = if auth_v2::client_label(caller.client) == "other" {
        warren_api::DEFAULT_CLIENT_LABEL
    } else {
        caller.client
    };
    build_session_login_request_with(
        keys,
        &caller.identity.address(),
        caller.device.as_ref(),
        client,
        host,
        timestamp,
        nonce,
        &hedge,
    )
}

/// [`build_session_login_request`] with every input supplied, for the
/// golden-vector replay, which logs in to a synthetic host. Crate-private
/// for the reason `signed_post_with_nonce` is: it builds for any host.
///
/// # Errors
///
/// [`ForumRequestError::Invalid`] for a malformed field or a key that
/// cannot sign.
#[expect(
    clippy::too_many_arguments,
    reason = "every field of the signed login, so the vector can pin each one"
)]
pub(crate) fn build_session_login_request_with(
    keys: &AccountKeys,
    subject: &str,
    device: Option<&DeviceId>,
    client: &str,
    host: &str,
    timestamp: u64,
    nonce: [u8; 16],
    hedge: &Hedge,
) -> Result<SignedForumRequest, ForumRequestError> {
    let fields = LoginFields {
        kind: KeyHolder::Account,
        subject,
        device,
        audience: AUDIENCE_FORUM,
        timestamp,
        nonce,
        client,
    };
    let login = auth_v2::sign_login(keys.holder_keys().login(), &fields, hedge)
        .map_err(|_| ForumRequestError::Invalid)?;
    let body = serde_json::to_vec(&login).map_err(|_| ForumRequestError::Invalid)?;
    Ok(SignedForumRequest {
        url: format!("https://{host}{SESSION_LOGIN_PATH}"),
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body,
    })
}

/// What warren-connect answered a login.
#[derive(Debug)]
pub enum SessionLogin {
    /// A session for the forum audience.
    Granted(SessionCredential),
    /// No session: the request goes under the wallet signature. `remember`
    /// when the broker has no `/v2` at all (404), so the process stops
    /// asking; not for an account with no key set yet (`not_registered`).
    WalletSignature {
        /// Whether the answer holds for the life of the process.
        remember: bool,
    },
    /// Any other answer (a clock out of the window, a server error): the
    /// request is not sent, and this answer is the caller's to class.
    Refused,
}

/// Classes warren-connect's answer to a login.
#[must_use]
pub fn session_login_outcome(status: u16, body: &[u8]) -> SessionLogin {
    match status {
        200..=299 => serde_json::from_slice::<SessionGrant>(body)
            .ok()
            .and_then(|grant| SessionCredential::from_grant(&grant, AUDIENCE_FORUM).ok())
            .map_or(SessionLogin::Refused, SessionLogin::Granted),
        404 => SessionLogin::WalletSignature { remember: true },
        401 if refusal(body) == Some(AuthRefusal::NotRegistered) => {
            SessionLogin::WalletSignature { remember: false }
        }
        _ => SessionLogin::Refused,
    }
}

fn refusal(body: &[u8]) -> Option<AuthRefusal> {
    serde_json::from_slice(body).ok()
}

/// What a wallet holds at one connect host.
#[derive(Clone)]
enum Held {
    Session(SessionCredential),
    /// The broker has no `/v2`: the wallet signature, for the process.
    Wallet,
    /// The account moved to another recovery phrase (`account_closed`):
    /// nothing more is sent for this wallet, the refusal is the answer.
    Closed,
}

/// The broker's `account_closed` refusal, answered again without asking.
fn account_closed() -> HttpResponse {
    let body = serde_json::to_vec(&AuthRefusal::AccountClosed).unwrap_or_default();
    HttpResponse::new(401, body)
}

fn closes_the_account(answer: &HttpResponse) -> bool {
    answer.status == 401 && refusal(&answer.body) == Some(AuthRefusal::AccountClosed)
}

struct Entry {
    host: String,
    wallet: VerifyingKey,
    held: Held,
}

/// The forum sessions of the process, per connect host and wallet. Small by
/// construction: one wallet at a time, one connect host per build.
pub struct ForumSessions {
    entries: Mutex<Vec<Entry>>,
}

/// More entries than a process ever holds legitimately: past it, the table
/// starts over, and the next request of each wallet logs in again.
const MAX_ENTRIES: usize = 8;

impl ForumSessions {
    /// An empty table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    /// The table every forum request of the process shares.
    #[must_use]
    pub fn process() -> &'static Self {
        static PROCESS: ForumSessions = ForumSessions::new();
        &PROCESS
    }

    fn held(&self, host: &str, wallet: &VerifyingKey, now: u64) -> Option<Held> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let held = entries
            .iter()
            .find(|e| e.host == host && &e.wallet == wallet)
            .map(|e| e.held.clone())?;
        match &held {
            Held::Session(session) if session.needs_renewal(now) => None,
            _ => Some(held),
        }
    }

    fn keep(&self, host: &str, wallet: VerifyingKey, held: Held) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|e| !(e.host == host && e.wallet == wallet));
        if entries.len() >= MAX_ENTRIES {
            entries.clear();
        }
        entries.push(Entry {
            host: host.to_owned(),
            wallet,
            held,
        });
    }

    fn forget(&self, host: &str, wallet: &VerifyingKey) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|e| !(e.host == host && &e.wallet == wallet));
    }
}

impl Default for ForumSessions {
    fn default() -> Self {
        Self::new()
    }
}

/// Why [`send_authenticated`] got no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum SendError<E> {
    /// The login or the request could not be built.
    Build,
    /// The transport failed.
    Transport(E),
}

/// Sends the forum request `build` makes for `caller` to the connect `host`,
/// stamped `timestamp`, and answers its response:
///
/// - under the session `sessions` holds for the wallet, logging in first
///   when there is none or it is about to end;
/// - under the wallet signature on a broker without `/v2`, for an account
///   with no key set yet, or for an identity without account keys;
/// - once more after a fresh login when the broker answers the session
///   `session_expired`, or the wallet signature `update_required` (the
///   broker serves `/v2` since, and the account registered its key set).
///
/// A login refused for any other reason is the answer, so the caller's
/// outcome table classes it as it would the request's (a `clock_skew` 401).
/// An `account_closed` 401, to the login or to the request, is terminal for
/// the wallet at that host: every later call answers it again without
/// sending anything, until another wallet asks.
///
/// # Errors
///
/// [`SendError::Build`] when a request cannot be built, and
/// [`SendError::Transport`] with `send`'s error when one went unanswered.
pub async fn send_authenticated<E, F, Fut>(
    sessions: &ForumSessions,
    caller: &ForumCaller<'_>,
    host: &str,
    timestamp: u64,
    build: impl Fn(&ForumAuth<'_>) -> Result<SignedForumRequest, ForumRequestError>,
    send: F,
) -> Result<HttpResponse, SendError<E>>
where
    F: Fn(SignedForumRequest) -> Fut,
    Fut: Future<Output = Result<HttpResponse, E>>,
{
    let wallet_key = caller.identity.signing_key();
    let wallet = wallet_key.verifying_key();
    let has_keys = caller.identity.account_keys().is_some();
    let mut asked_again = false;
    loop {
        let session = match sessions.held(host, &wallet, timestamp) {
            Some(Held::Closed) => return Ok(account_closed()),
            Some(Held::Session(session)) => Some(session),
            Some(Held::Wallet) => None,
            None if !has_keys => None,
            None => {
                let login = build_session_login_request(caller, host, timestamp)
                    .map_err(|_| SendError::Build)?;
                let answer = send(login).await.map_err(SendError::Transport)?;
                if closes_the_account(&answer) {
                    sessions.keep(host, wallet, Held::Closed);
                    return Ok(answer);
                }
                match session_login_outcome(answer.status, &answer.body) {
                    SessionLogin::Granted(session) => {
                        sessions.keep(host, wallet, Held::Session(session.clone()));
                        Some(session)
                    }
                    SessionLogin::WalletSignature { remember } => {
                        if remember {
                            sessions.keep(host, wallet, Held::Wallet);
                        }
                        None
                    }
                    SessionLogin::Refused => return Ok(answer),
                }
            }
        };
        let request = match &session {
            Some(session) => build(&ForumAuth::Session(session)),
            None => build(&ForumAuth::Wallet(&wallet_key)),
        }
        .map_err(|_| SendError::Build)?;
        let answer = send(request).await.map_err(SendError::Transport)?;
        if closes_the_account(&answer) {
            sessions.keep(host, wallet, Held::Closed);
            return Ok(answer);
        }
        let ask_again = answer.status == 401
            && match (&session, refusal(&answer.body)) {
                (Some(_), Some(AuthRefusal::SessionExpired)) => true,
                (None, Some(AuthRefusal::UpdateRequired)) => has_keys,
                _ => false,
            };
        if ask_again && !asked_again {
            sessions.forget(host, &wallet);
            asked_again = true;
            continue;
        }
        return Ok(answer);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use warren_contract::auth_v2::{AUDIENCE_API, grant_session};

    use super::*;
    use crate::build_signed_notifications_request;

    const HOST: &str = warren_product_env::CONNECT_HOST;
    const NOW: u64 = 1_800_000_000;

    /// A scripted warren-connect: the answers to the login and to the
    /// request, in order, and every request it was sent.
    struct Connect {
        login: Mutex<Vec<(u16, Vec<u8>)>>,
        request: Mutex<Vec<(u16, Vec<u8>)>>,
        seen: Mutex<Vec<SignedForumRequest>>,
    }

    impl Connect {
        fn new(login: &[(u16, &[u8])], request: &[(u16, &[u8])]) -> Self {
            let own = |answers: &[(u16, &[u8])]| {
                Mutex::new(
                    answers
                        .iter()
                        .rev()
                        .map(|(s, b)| (*s, b.to_vec()))
                        .collect(),
                )
            };
            Self {
                login: own(login),
                request: own(request),
                seen: Mutex::new(Vec::new()),
            }
        }

        fn send(
            &self,
            request: SignedForumRequest,
        ) -> std::future::Ready<Result<HttpResponse, ()>> {
            let script = if request.url.ends_with(SESSION_LOGIN_PATH) {
                &self.login
            } else {
                &self.request
            };
            self.seen.lock().unwrap().push(request);
            let (status, body) = script.lock().unwrap().pop().expect("a scripted answer");
            std::future::ready(Ok(HttpResponse::new(status, body)))
        }

        fn paths(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|r| {
                    r.url
                        .trim_start_matches(&format!("https://{HOST}"))
                        .to_owned()
                })
                .collect()
        }

        fn header(&self, index: usize, name: &str) -> Option<String> {
            self.seen.lock().unwrap()[index]
                .headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        }
    }

    fn grant(audience: &str) -> Vec<u8> {
        serde_json::to_vec(&grant_session(
            b"connect secret",
            audience,
            &[7; 16],
            NOW + 3600,
        ))
        .unwrap()
    }

    async fn notifications(
        sessions: &ForumSessions,
        identity: &WarrenIdentity,
        connect: &Connect,
    ) -> Result<HttpResponse, SendError<()>> {
        let caller = ForumCaller {
            identity,
            device: None,
            client: "warren-app/1.4.0",
        };
        send_authenticated(
            sessions,
            &caller,
            HOST,
            NOW,
            |auth| build_signed_notifications_request(auth, NOW),
            |request| connect.send(request),
        )
        .await
    }

    #[tokio::test]
    async fn a_wallet_logs_in_to_the_forum_once_and_its_requests_carry_the_session() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x41; 32]);
        let connect = Connect::new(
            &[(200, &grant(AUDIENCE_FORUM))],
            &[(200, b"[]"), (200, b"[]")],
        );

        notifications(&sessions, &identity, &connect).await.unwrap();
        notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(
            connect.paths(),
            [
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications",
                "/v1/forum/notifications"
            ]
        );
        let login: serde_json::Value =
            serde_json::from_slice(&connect.seen.lock().unwrap()[0].body).unwrap();
        assert_eq!(login["audience"], AUDIENCE_FORUM);
        assert_eq!(login["client"], "warren-app/1.4.0");
        for request in [1, 2] {
            assert_eq!(
                connect.header(request, "X-Warren-Session").as_deref(),
                Some("07070707070707070707070707070707")
            );
            assert_eq!(connect.header(request, "X-Warren-Sig"), None);
        }
    }

    const ACCOUNT_CLOSED: &[u8] = br#"{"error":"account_closed"}"#;

    #[tokio::test]
    async fn a_closed_account_logs_in_no_more_and_sends_nothing_more() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x43; 32]);
        let connect = Connect::new(&[(401, ACCOUNT_CLOSED)], &[]);

        let first = notifications(&sessions, &identity, &connect).await.unwrap();
        let again = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(connect.paths(), [SESSION_LOGIN_PATH]);
        for answer in [first, again] {
            assert_eq!(answer.status, 401);
            assert_eq!(answer.body, ACCOUNT_CLOSED);
        }
    }

    #[tokio::test]
    async fn an_account_closed_under_its_session_logs_in_no_more() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x44; 32]);
        let connect = Connect::new(&[(200, &grant(AUDIENCE_FORUM))], &[(401, ACCOUNT_CLOSED)]);

        notifications(&sessions, &identity, &connect).await.unwrap();
        let again = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(
            connect.paths(),
            [SESSION_LOGIN_PATH, "/v1/forum/notifications"]
        );
        assert_eq!((again.status, again.body.as_slice()), (401, ACCOUNT_CLOSED));
    }

    #[tokio::test]
    async fn the_new_wallet_of_a_closed_account_logs_in() {
        let sessions = ForumSessions::new();
        let closed = WarrenIdentity::from_seed(&[0x45; 32]);
        let moved_to = WarrenIdentity::from_seed(&[0x46; 32]);
        let connect = Connect::new(
            &[(401, ACCOUNT_CLOSED), (200, &grant(AUDIENCE_FORUM))],
            &[(200, b"[]")],
        );

        notifications(&sessions, &closed, &connect).await.unwrap();
        let answer = notifications(&sessions, &moved_to, &connect).await.unwrap();

        assert_eq!(answer.status, 200);
        assert_eq!(
            connect.paths(),
            [
                SESSION_LOGIN_PATH,
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications"
            ]
        );
    }

    #[tokio::test]
    async fn a_broker_without_v2_keeps_the_wallet_signature_for_the_process() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x42; 32]);
        let connect = Connect::new(&[(404, b"")], &[(200, b"[]"), (200, b"[]")]);

        notifications(&sessions, &identity, &connect).await.unwrap();
        notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(
            connect.paths(),
            [
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications",
                "/v1/forum/notifications"
            ]
        );
        assert!(connect.header(1, "X-Warren-Sig").is_some());
        assert!(connect.header(2, "X-Warren-Sig").is_some());
        assert_eq!(connect.header(2, "X-Warren-Session"), None);
    }

    #[tokio::test]
    async fn an_account_with_no_key_set_is_signed_for_and_asked_again_next_time() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x43; 32]);
        let connect = Connect::new(
            &[
                (401, br#"{"error":"not_registered"}"#),
                (200, &grant(AUDIENCE_FORUM)),
            ],
            &[(200, b"[]"), (200, b"[]")],
        );

        notifications(&sessions, &identity, &connect).await.unwrap();
        notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(
            connect.paths(),
            [
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications",
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications"
            ]
        );
        assert!(connect.header(1, "X-Warren-Sig").is_some());
        assert!(connect.header(3, "X-Warren-Session").is_some());
    }

    #[tokio::test]
    async fn an_expired_session_logs_in_again_and_sends_once_more() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x44; 32]);
        let connect = Connect::new(
            &[(200, &grant(AUDIENCE_FORUM)), (200, &grant(AUDIENCE_FORUM))],
            &[(401, br#"{"error":"session_expired"}"#), (200, b"[]")],
        );

        let answer = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(answer.status, 200);
        assert_eq!(
            connect.paths(),
            [
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications",
                SESSION_LOGIN_PATH,
                "/v1/forum/notifications"
            ]
        );
    }

    #[tokio::test]
    async fn a_wallet_signature_refused_for_the_key_set_logs_in_and_sends_once_more() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x45; 32]);
        let connect = Connect::new(
            &[(404, b""), (200, &grant(AUDIENCE_FORUM))],
            &[(401, br#"{"error":"update_required"}"#), (200, b"[]")],
        );

        let answer = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(answer.status, 200);
        assert!(connect.header(3, "X-Warren-Session").is_some());
    }

    #[tokio::test]
    async fn a_second_refusal_is_the_answer_not_a_loop() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x46; 32]);
        let expired: &[u8] = br#"{"error":"session_expired"}"#;
        let connect = Connect::new(
            &[(200, &grant(AUDIENCE_FORUM)), (200, &grant(AUDIENCE_FORUM))],
            &[(401, expired), (401, expired)],
        );

        let answer = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(answer.status, 401);
        assert_eq!(connect.paths().len(), 4);
    }

    #[tokio::test]
    async fn a_refused_login_is_the_answer_and_nothing_else_is_sent() {
        let sessions = ForumSessions::new();
        let identity = WarrenIdentity::from_seed(&[0x47; 32]);
        let connect = Connect::new(&[(401, br#"{"error":"clock_skew"}"#)], &[]);

        let answer = notifications(&sessions, &identity, &connect).await.unwrap();

        assert_eq!(answer.status, 401);
        assert_eq!(connect.paths(), [SESSION_LOGIN_PATH]);
    }

    #[test]
    fn a_session_granted_for_warren_api_is_not_a_forum_session() {
        assert!(matches!(
            session_login_outcome(200, &grant(AUDIENCE_API)),
            SessionLogin::Refused
        ));
        assert!(matches!(
            session_login_outcome(200, &grant(AUDIENCE_FORUM)),
            SessionLogin::Granted(_)
        ));
    }

    #[test]
    fn an_install_that_does_not_know_its_version_logs_in_under_the_sdk_label() {
        let identity = WarrenIdentity::from_seed(&[0x49; 32]);
        let client = |client: &str| -> serde_json::Value {
            let caller = ForumCaller {
                identity: &identity,
                device: None,
                client,
            };
            let login = build_session_login_request(&caller, HOST, NOW).unwrap();
            serde_json::from_slice::<serde_json::Value>(&login.body).unwrap()["client"].clone()
        };

        assert_eq!(client("warren-app/"), warren_api::DEFAULT_CLIENT_LABEL);
        assert_eq!(client("warren-app/1.4.0"), "warren-app/1.4.0");
    }

    #[test]
    fn an_identity_without_account_keys_builds_no_login() {
        let identity = WarrenIdentity::from_signing_key(SigningKey::from_bytes(&[0x48; 32]));
        let caller = ForumCaller {
            identity: &identity,
            device: None,
            client: "warren-app/1.4.0",
        };
        assert_eq!(
            build_session_login_request(&caller, HOST, NOW).err(),
            Some(ForumRequestError::Invalid)
        );
        let refused = ForumCaller {
            identity: &WarrenIdentity::from_seed(&[0x48; 32]),
            device: None,
            client: "warren-app/1.4.0",
        };
        assert_eq!(
            build_session_login_request(&refused, "evil.example.com", NOW).err(),
            Some(ForumRequestError::Invalid)
        );
    }
}

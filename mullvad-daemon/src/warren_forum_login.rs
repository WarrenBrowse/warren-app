//! The desktop's community-forum requests (the login approval, the
//! notifications, the attached logs, the report and its later logs), sent by
//! the daemon itself as the mobile clients send theirs (forum login v3,
//! `vectors/forum_login_v3.json`): it logs in to warren-connect under
//! authentication `/v2` at the forum audience and sends the request under
//! the session, or under the wallet signature when the broker answers the
//! login 404. Only the broker's answer goes back to the GUI, so neither the
//! session key nor a signature ever leaves the daemon.

use std::future::Future;

use warren_api::HttpResponse;
use warren_forum::{ForumCaller, ForumSessions, SendError, SignedForumRequest};

/// How long the daemon waits for the broker, per request.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The broker's answer to an approval, as the GUI maps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumLoginAnswer {
    /// The HTTP status.
    pub status: u16,
    /// The body, as text: the GUI reads the identity and the completion out
    /// of it, and never logs it.
    pub body: String,
}

impl ForumLoginAnswer {
    fn of(response: HttpResponse) -> Self {
        Self {
            status: response.status,
            body: String::from_utf8_lossy(&response.body).into_owned(),
        }
    }
}

/// Why the daemon sent no forum request, or got no answer to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ForumCallError {
    /// No Warren identity is bootstrapped, or it moved while the broker's
    /// clock was read: there is no wallet to send as.
    #[error("no Warren identity is bootstrapped")]
    NoIdentity,
    /// The request could not be built (its shape, or the log over the cap).
    #[error("the forum request could not be built")]
    Build(#[from] warren_forum::ForumRequestError),
    /// warren-connect went unanswered.
    #[error("warren-connect went unanswered")]
    Unanswered,
    /// warren-connect did not answer within the request's deadline, which
    /// for an upload is the uplink: the report form offers to resend without
    /// the logs.
    #[error("warren-connect did not answer in time")]
    TimedOut,
}

/// Sends `call` as the wallet `seed` holds, at the product's connect host,
/// under the wallet's forum session (or the `/v2` wallet signature when the
/// broker answers the session login 404), and answers the broker's response.
///
/// **No-log policy**: the request, the wallet and the session are never
/// logged, only `flow` and the class of a failure.
///
/// # Errors
///
/// [`ForumCallError::NoIdentity`] when the seed holds no wallet or the wallet
/// changed while the broker's clock was read, [`ForumCallError::Build`] when
/// the request cannot be built, and [`ForumCallError::Unanswered`] when the
/// broker went unanswered.
pub(crate) async fn call_as(
    seed: &crate::warren_sdk_client::SharedWarrenSeed,
    call: &ForumCall,
    flow: &'static str,
) -> Result<ForumLoginAnswer, ForumCallError> {
    call.check()?;
    let authorized_as =
        crate::warren_sdk_client::wallet_of(seed).ok_or(ForumCallError::NoIdentity)?;
    let identity = {
        let seed = seed.read().expect("warren seed RwLock poisoned");
        warren_identity::WarrenIdentity::from_seed(&seed)
    };
    let host = warren_forum::connect_host();
    let timestamp = crate::warren_api_clock::forum_signing_timestamp(host).await;
    // A logout or a switch while the clock was read: the request would go
    // out as a wallet this install no longer holds.
    if crate::warren_sdk_client::wallet_of(seed).as_deref() != Some(authorized_as.as_str()) {
        log::debug!("{flow}: not sent (the identity moved)");
        return Err(ForumCallError::NoIdentity);
    }
    let device =
        crate::warren_token_provider::install_device().map(|device| device.identity().device_id);
    let client = warren_standing::api_auth::client_label(mullvad_version::VERSION);
    let caller = ForumCaller {
        identity: &identity,
        device,
        client: &client,
    };
    let deadline = call.deadline();
    match send_call(
        ForumSessions::process(),
        &caller,
        call,
        host,
        timestamp,
        |signed| post_within(signed, deadline),
    )
    .await
    {
        Ok(response) => Ok(ForumLoginAnswer::of(response)),
        Err(SendError::Build) => {
            log::warn!("{flow}: the request could not be built");
            Err(ForumCallError::Build(
                warren_forum::ForumRequestError::Invalid,
            ))
        }
        Err(SendError::Transport(error)) => {
            log::warn!(
                "{flow}: warren-connect went unanswered ({})",
                transport_class(&error)
            );
            Err(if error.is_timeout() {
                ForumCallError::TimedOut
            } else {
                ForumCallError::Unanswered
            })
        }
    }
}

/// A forum request the daemon sends for the GUI, under the wallet's forum
/// session.
#[derive(Debug, Clone)]
pub(crate) enum ForumCall {
    /// Approves the forum login `sid` (forum login v3).
    Login { sid: String },
    /// The reader's notification list.
    Notifications,
    /// Marks the reader's notification list seen.
    NotificationsSeen,
    /// Logs for the topic a forum page asked for, under its `sid`.
    AttachLogs {
        sid: String,
        topic_id: u64,
        log_gz: Vec<u8>,
    },
    /// An in-app report, with its logs when the user attached them.
    Report {
        report_json: String,
        log_gz: Option<Vec<u8>>,
    },
    /// New logs for one of the reporter's own topics.
    ReportLogs { topic_id: u64, log_gz: Vec<u8> },
}

impl ForumCall {
    /// Refuses, before any login, a call whose body cannot be built, with
    /// the class the GUI maps (a malformed report, or a log over the cap).
    fn check(&self) -> Result<(), warren_forum::ForumRequestError> {
        match self {
            Self::Login { sid } | Self::AttachLogs { sid, .. }
                if !warren_forum::is_valid_sid(sid) =>
            {
                Err(warren_forum::ForumRequestError::Invalid)
            }
            Self::AttachLogs { log_gz, .. } if log_gz.len() > warren_forum::MAX_LOG_GZ_BYTES => {
                Err(warren_forum::ForumRequestError::LogTooLarge)
            }
            Self::Report {
                report_json,
                log_gz,
            } => warren_forum::report_body(report_json, log_gz.as_deref()).map(drop),
            Self::ReportLogs { topic_id, log_gz } => {
                warren_forum::report_logs_body(*topic_id, log_gz).map(drop)
            }
            _ => Ok(()),
        }
    }

    /// How long the broker gets to answer: an upload's deadline grows with
    /// its body.
    fn deadline(&self) -> std::time::Duration {
        let log_len = match self {
            Self::AttachLogs { log_gz, .. } | Self::ReportLogs { log_gz, .. } => log_gz.len(),
            Self::Report {
                log_gz: Some(log_gz),
                ..
            } => log_gz.len(),
            _ => return TOTAL_TIMEOUT,
        };
        // base64 spends 4 characters per 3 bytes.
        TOTAL_TIMEOUT.max(warren_forum::upload_deadline(log_len / 3 * 4 + 4))
    }

    /// The request of this call under `auth`, at `host`, stamped `timestamp`.
    fn build(
        &self,
        auth: &warren_forum::ForumAuth<'_>,
        host: &str,
        timestamp: u64,
    ) -> Result<SignedForumRequest, warren_forum::ForumRequestError> {
        match self {
            Self::Login { sid } => {
                warren_forum::build_signed_request_at(auth, sid, host, timestamp)
            }
            Self::Notifications => {
                warren_forum::build_signed_notifications_request(auth, timestamp)
            }
            Self::NotificationsSeen => {
                warren_forum::build_signed_notifications_seen_request(auth, timestamp)
            }
            Self::AttachLogs {
                sid,
                topic_id,
                log_gz,
            } => warren_forum::build_signed_attach_request(
                auth, sid, host, *topic_id, log_gz, timestamp,
            ),
            Self::Report {
                report_json,
                log_gz,
            } => warren_forum::build_signed_report_request(
                auth,
                report_json,
                log_gz.as_deref(),
                timestamp,
            ),
            Self::ReportLogs { topic_id, log_gz } => {
                warren_forum::build_signed_report_logs_request(auth, *topic_id, log_gz, timestamp)
            }
        }
    }
}

/// Sends `call` at the connect `host` as `caller`, stamped `timestamp`,
/// through `send`, and answers the broker's response.
///
/// # Errors
///
/// [`SendError::Build`] when a request cannot be built, and
/// [`SendError::Transport`] when one went unanswered.
pub(crate) async fn send_call<E, F, Fut>(
    sessions: &ForumSessions,
    caller: &ForumCaller<'_>,
    call: &ForumCall,
    host: &str,
    timestamp: u64,
    send: F,
) -> Result<HttpResponse, SendError<E>>
where
    F: Fn(SignedForumRequest) -> Fut,
    Fut: Future<Output = Result<HttpResponse, E>>,
{
    warren_forum::send_authenticated(
        sessions,
        caller,
        host,
        timestamp,
        |auth| call.build(auth, host, timestamp),
        send,
    )
    .await
}

/// The class of a transport failure, without the URL reqwest would print.
fn transport_class(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_body() || error.is_decode() {
        "body"
    } else {
        "request"
    }
}

/// Sends `signed` to the broker, which gets `deadline` to answer.
///
/// # Errors
///
/// The transport's error: no client, no answer, or an unreadable body.
async fn post_within(
    signed: SignedForumRequest,
    deadline: std::time::Duration,
) -> Result<HttpResponse, reqwest::Error> {
    let client = crate::warren_tls::configure(
        reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(deadline),
        true,
    )
    .build()?;
    let mut request = client.post(&signed.url).body(signed.body);
    for (name, value) in &signed.headers {
        request = request.header(name, value);
    }
    let response = request.send().await?;
    let status = response.status().as_u16();
    let body = response.bytes().await?.to_vec();
    Ok(HttpResponse::new(status, body))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use warren_api::DeviceId;
    use warren_contract::account_keys::{KeyHolder, KeySet, verify_registration};
    use warren_contract::auth_v2::{AUDIENCE_FORUM, HEADER_SESSION, LoginRequest};
    use warren_contract::ss58::AccountAddress;
    use warren_identity::WarrenIdentity;
    use warren_identity::signing::HEADER_PUBKEY;

    use super::*;

    const HOST: &str = warren_product_env::CONNECT_HOST;
    const SID: &str = "0123456789abcdef0123456789abcdef";

    fn read(name: &str) -> serde_json::Value {
        let path = format!("{}/../vectors/{name}", env!("CARGO_MANIFEST_DIR"));
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!("read {path}: {err} (run `git submodule update --init vectors`)")
        });
        serde_json::from_str(&raw).expect("the vector parses")
    }

    fn str_of<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
        value[key]
            .as_str()
            .unwrap_or_else(|| panic!("`{key}` is a string in {value}"))
    }

    /// The wallet of `forum_login_v3.json`: the public phrase of
    /// `account_keys_v1.json`.
    fn vector_wallet() -> WarrenIdentity {
        let keys = read("account_keys_v1.json");
        WarrenIdentity::from_mnemonic(str_of(&keys["phrases"], "twenty_four_words"))
            .expect("the public phrase")
    }

    /// The key set the vector's account registered.
    fn vector_key_set() -> KeySet {
        let keys = read("account_keys_v1.json");
        let registration = keys["registrations"]
            .as_array()
            .expect("registrations")
            .iter()
            .find(|r| r["verdict"] == "valid" && r["kind"] == "account")
            .expect("a valid account registration");
        let address = AccountAddress::decode(str_of(registration, "subject")).expect("address");
        let signed = hex::decode(str_of(registration, "signed_hex")).expect("hex");
        verify_registration(KeyHolder::Account, &address, &signed).expect("a key set")
    }

    /// A scripted warren-connect: the answer to the login and to the
    /// approval, and every request it was sent.
    struct Connect {
        login: (u16, Vec<u8>),
        approval: (u16, Vec<u8>),
        seen: Mutex<Vec<SignedForumRequest>>,
    }

    impl Connect {
        fn send(
            &self,
            request: SignedForumRequest,
        ) -> std::future::Ready<Result<HttpResponse, ()>> {
            let (status, body) = if request
                .url
                .ends_with(warren_forum::session::SESSION_LOGIN_PATH)
            {
                self.login.clone()
            } else {
                self.approval.clone()
            };
            self.seen.lock().unwrap().push(request);
            std::future::ready(Ok(HttpResponse::new(status, body)))
        }

        fn seen(&self) -> Vec<SignedForumRequest> {
            self.seen.lock().unwrap().clone()
        }
    }

    fn header<'a>(request: &'a SignedForumRequest, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn login() -> ForumCall {
        ForumCall::Login {
            sid: SID.to_owned(),
        }
    }

    #[tokio::test]
    async fn the_desktop_login_body_replays_forum_login_v3() {
        let vector = read("forum_login_v3.json");
        let pinned: LoginRequest =
            serde_json::from_str(str_of(&vector["login"], "request_json")).expect("parses");
        let device: DeviceId = pinned.device_id.expect("the vector names a device");
        let wallet = vector_wallet();
        let caller = ForumCaller {
            identity: &wallet,
            device: Some(device),
            client: &pinned.client,
        };
        let connect = Connect {
            login: (
                200,
                str_of(&vector["session"], "grant_json").as_bytes().to_vec(),
            ),
            approval: (200, b"{}".to_vec()),
            seen: Mutex::new(Vec::new()),
        };

        let answer = send_call(
            &ForumSessions::new(),
            &caller,
            &login(),
            HOST,
            pinned.timestamp,
            |request| connect.send(request),
        )
        .await
        .expect("answered");

        assert_eq!(answer.status, 200);
        let seen = connect.seen();
        assert_eq!(seen.len(), 2, "the login, then the approval");
        let login = &seen[0];
        assert_eq!(
            login.url,
            format!("https://{HOST}{}", str_of(&vector["login"], "path"))
        );
        let sent: LoginRequest = serde_json::from_slice(&login.body).expect("a v3 login");
        assert_eq!(sent.subject, pinned.subject);
        assert_eq!(sent.device_id, pinned.device_id);
        assert_eq!(sent.audience, pinned.audience);
        assert_eq!(sent.timestamp, pinned.timestamp);
        assert_eq!(sent.client, pinned.client);
        assert_eq!(sent.verify(AUDIENCE_FORUM, &vector_key_set()), Ok(()));

        let approval = &seen[1];
        let bound = &vector["requests"][0];
        assert_eq!(str_of(bound, "name"), "login_bound");
        assert_eq!(
            approval.url,
            format!("https://{HOST}{}", str_of(bound, "path"))
        );
        assert_eq!(approval.body, str_of(bound, "body_utf8").as_bytes());
        assert_eq!(
            header(approval, HEADER_SESSION),
            Some(str_of(&bound["headers"], "X-Warren-Session"))
        );
        assert_eq!(header(approval, HEADER_PUBKEY), None, "no wallet signature");
    }

    #[tokio::test]
    async fn a_broker_without_v2_gets_the_v2_wallet_approval() {
        let wallet = vector_wallet();
        let caller = ForumCaller {
            identity: &wallet,
            device: None,
            client: "warren-app/1.2.0",
        };
        let connect = Connect {
            login: (404, Vec::new()),
            approval: (200, b"{}".to_vec()),
            seen: Mutex::new(Vec::new()),
        };

        send_call(
            &ForumSessions::new(),
            &caller,
            &login(),
            HOST,
            1_800_000_000,
            |request| connect.send(request),
        )
        .await
        .expect("answered");

        let seen = connect.seen();
        let approval = seen.last().expect("the approval");
        assert!(approval.url.ends_with(warren_forum::FORUM_LOGIN_PATH));
        assert_eq!(
            approval.body,
            warren_forum::login_body(SID).expect("the v2 body")
        );
        assert_eq!(
            header(approval, HEADER_PUBKEY),
            Some(wallet.address().as_str())
        );
        assert_eq!(header(approval, HEADER_SESSION), None);
    }

    const NOW: u64 = 1_800_000_000;

    /// Sends `call` for a wallet the broker grants a forum session, and
    /// answers what went out: the login, then the call.
    async fn sent_under_a_session(call: ForumCall) -> Vec<SignedForumRequest> {
        let wallet = WarrenIdentity::from_seed(&[0x61; 32]);
        let caller = ForumCaller {
            identity: &wallet,
            device: None,
            client: "warren-app/1.4.0",
        };
        let grant = warren_contract::auth_v2::grant_session(
            b"connect secret",
            AUDIENCE_FORUM,
            &[7; 16],
            NOW + 3600,
        );
        let connect = Connect {
            login: (200, serde_json::to_vec(&grant).unwrap()),
            approval: (200, b"[]".to_vec()),
            seen: Mutex::new(Vec::new()),
        };
        send_call(&ForumSessions::new(), &caller, &call, HOST, NOW, |r| {
            connect.send(r)
        })
        .await
        .expect("answered");
        connect.seen()
    }

    /// The call went out after a forum login, under the session alone.
    fn assert_under_the_session(seen: &[SignedForumRequest], path: &str) {
        let paths: Vec<&str> = seen
            .iter()
            .map(|r| r.url.trim_start_matches(&format!("https://{HOST}")))
            .collect();
        assert_eq!(
            paths,
            [warren_forum::session::SESSION_LOGIN_PATH, path],
            "a forum login, then the call"
        );
        let call = &seen[1];
        assert_eq!(
            header(call, HEADER_SESSION),
            Some("07070707070707070707070707070707")
        );
        assert_eq!(header(call, "X-Warren-Sig"), None);
        assert_eq!(header(call, HEADER_PUBKEY), None);
    }

    #[tokio::test]
    async fn the_notification_read_and_seen_carry_the_forum_session() {
        let read = sent_under_a_session(ForumCall::Notifications).await;
        assert_under_the_session(&read, "/v1/forum/notifications");
        let seen = sent_under_a_session(ForumCall::NotificationsSeen).await;
        assert_under_the_session(&seen, "/v1/forum/notifications/seen");
    }

    #[tokio::test]
    async fn the_attached_logs_carry_the_forum_session() {
        let seen = sent_under_a_session(ForumCall::AttachLogs {
            sid: SID.to_owned(),
            topic_id: 42,
            log_gz: b"logs".to_vec(),
        })
        .await;
        assert_under_the_session(&seen, "/v1/forum/attach-logs");
    }

    #[tokio::test]
    async fn the_report_and_its_later_logs_carry_the_forum_session() {
        let report = sent_under_a_session(ForumCall::Report {
            report_json: r#"{"area":"other"}"#.to_owned(),
            log_gz: Some(b"logs".to_vec()),
        })
        .await;
        assert_under_the_session(&report, warren_forum::FORUM_REPORT_PATH);
        let logs = sent_under_a_session(ForumCall::ReportLogs {
            topic_id: 42,
            log_gz: b"logs".to_vec(),
        })
        .await;
        assert_under_the_session(&logs, warren_forum::FORUM_REPORT_LOGS_PATH);
    }

    #[test]
    fn an_unbuildable_call_is_refused_with_its_class_before_any_login() {
        use warren_forum::ForumRequestError::{Invalid, LogTooLarge};
        let report = |report_json: &str, log_gz: Option<Vec<u8>>| ForumCall::Report {
            report_json: report_json.to_owned(),
            log_gz,
        };
        assert_eq!(report("[1,2]", None).check(), Err(Invalid));
        assert_eq!(
            report(
                r#"{"area":"other"}"#,
                Some(vec![0; warren_forum::MAX_LOG_GZ_BYTES + 1])
            )
            .check(),
            Err(LogTooLarge)
        );
        let no_topic = ForumCall::ReportLogs {
            topic_id: 0,
            log_gz: b"x".to_vec(),
        };
        assert_eq!(no_topic.check(), Err(Invalid));
        let bad_sid = ForumCall::Login {
            sid: "not a sid".to_owned(),
        };
        assert_eq!(bad_sid.check(), Err(Invalid));
        assert_eq!(login().check(), Ok(()));
        assert_eq!(report(r#"{"area":"other"}"#, None).check(), Ok(()));
    }

    #[test]
    fn a_refusal_keeps_its_cause_and_renders_only_its_class() {
        use std::error::Error as _;
        use warren_forum::ForumRequestError;
        // Shared rule 20: the cause is attached, so a caller can walk the
        // chain instead of matching on a string.
        let refusal = ForumCallError::from(ForumRequestError::LogTooLarge);
        assert_eq!(
            refusal.source().map(ToString::to_string),
            Some(ForumRequestError::LogTooLarge.to_string())
        );
        assert!(ForumCallError::NoIdentity.source().is_none());
        // No-log discipline: these render into a gRPC status the GUI shows,
        // so they never quote the report, the host or the key.
        for refusal in [
            ForumCallError::NoIdentity,
            ForumCallError::Build(ForumRequestError::Invalid),
            ForumCallError::Build(ForumRequestError::LogTooLarge),
            ForumCallError::Unanswered,
            ForumCallError::TimedOut,
        ] {
            let rendered = refusal.to_string();
            assert!(!rendered.is_empty());
            assert!(
                !rendered.contains("log_gz_b64") && !rendered.contains("http"),
                "{rendered}"
            );
        }
    }

    #[test]
    fn an_upload_gets_longer_than_a_read_to_be_answered() {
        assert_eq!(ForumCall::Notifications.deadline(), TOTAL_TIMEOUT);
        let upload = ForumCall::ReportLogs {
            topic_id: 42,
            log_gz: vec![0; warren_forum::MAX_LOG_GZ_BYTES],
        };
        assert!(upload.deadline() > TOTAL_TIMEOUT);
    }
}

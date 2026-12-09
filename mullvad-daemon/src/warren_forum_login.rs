//! The desktop's approval of a community-forum login, sent by the daemon
//! itself as the mobile clients send theirs (forum login v3,
//! `vectors/forum_login_v3.json`): it logs in to warren-connect under
//! authentication `/v2` at the forum audience and sends the approval under
//! the session, or under the wallet signature of `forum_login_v2.json` when
//! the broker answers the login 404. Only the broker's answer goes back to
//! the GUI, so neither the session key nor a signature ever leaves the
//! daemon.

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

/// Approves the forum login `sid` as the wallet `seed` holds, at the
/// product's connect host, and answers the broker's response. `None` when
/// the seed holds no wallet, when the wallet changed while the broker's clock
/// was read, or when the broker went unanswered.
///
/// **No-log policy**: the `sid`, the wallet and the session are never logged,
/// only the class of a failure.
pub(crate) async fn approve_as(
    seed: &crate::warren_sdk_client::SharedWarrenSeed,
    sid: &str,
) -> Option<ForumLoginAnswer> {
    let authorized_as = crate::warren_sdk_client::wallet_of(seed)?;
    let identity = {
        let seed = seed.read().expect("warren seed RwLock poisoned");
        warren_identity::WarrenIdentity::from_seed(&seed)
    };
    let host = warren_forum::connect_host();
    let timestamp = crate::warren_api_clock::forum_signing_timestamp(host).await;
    // A logout or a switch while the clock was read: the approval would
    // log the browser in as a wallet this install no longer holds.
    if crate::warren_sdk_client::wallet_of(seed).as_deref() != Some(authorized_as.as_str()) {
        log::debug!("forum login: not approved (the identity moved)");
        return None;
    }
    let device =
        crate::warren_token_provider::install_device().map(|device| device.identity().device_id);
    let client = warren_standing::api_auth::client_label(mullvad_version::VERSION);
    let caller = ForumCaller {
        identity: &identity,
        device,
        client: &client,
    };
    match approve(
        ForumSessions::process(),
        &caller,
        sid,
        host,
        timestamp,
        post,
    )
    .await
    {
        Ok(response) => Some(ForumLoginAnswer::of(response)),
        Err(SendError::Build) => {
            log::warn!("forum login: the approval could not be built");
            None
        }
        Err(SendError::Transport(error)) => {
            log::warn!(
                "forum login: warren-connect went unanswered ({})",
                transport_class(&error)
            );
            None
        }
    }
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

/// Approves the forum login `sid` at the connect `host` as `caller`,
/// stamped `timestamp`, through `send`, and answers the broker's response.
///
/// # Errors
///
/// [`SendError::Build`] when a request cannot be built, and
/// [`SendError::Transport`] when one went unanswered.
pub(crate) async fn approve<E, F, Fut>(
    sessions: &ForumSessions,
    caller: &ForumCaller<'_>,
    sid: &str,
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
        |auth| warren_forum::build_signed_request_at(auth, sid, host, timestamp),
        send,
    )
    .await
}

/// Sends `signed` to the broker.
///
/// # Errors
///
/// The transport's error: no client, no answer, or an unreadable body.
pub(crate) async fn post(signed: SignedForumRequest) -> Result<HttpResponse, reqwest::Error> {
    let client = crate::warren_tls::configure(
        reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TOTAL_TIMEOUT),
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

        let answer = approve(
            &ForumSessions::new(),
            &caller,
            SID,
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

        approve(
            &ForumSessions::new(),
            &caller,
            SID,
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
}

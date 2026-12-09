//! The `/v3` reads of the Android library over its API transport.
//!
//! The read rule, the anchor follower and the store of the anchor reached
//! are `warren_product_env::followed`'s, shared with the desktop daemon and
//! iOS; this module only puts the request on the transport the caller already
//! holds, so a read that must leave outside the tunnel still does.

use std::fmt::Display;

use warren_api::transport::{HttpRequest, HttpTransport, Method};
use warren_discovery_core::{
    EnvelopeTrust, RELAY_LIST_PATH_V3, VerifiedRelayList, verify_relay_list_v3,
};
use warren_product_env::followed::{
    AnchorFollower, Answer, DocumentRead, read_document, read_multihop_directory_under,
};

use crate::product::PinnedVerifyError;

/// One unsigned `GET` of `path` on `api_url`, sent once more without SNI when
/// the connection could not be established, as the SDK client sends every
/// request on a client with no alternative host
/// (`warren_contract::fallback::fallback_candidates`): a network that filters
/// the API host by its SNI does not keep the `/v3` reads from it.
pub(crate) async fn get<T: HttpTransport>(transport: &T, api_url: &str, path: String) -> Answer {
    let url = format!("{}{path}", api_url.trim_end_matches('/'));
    for use_sni in [true, false] {
        let request = HttpRequest {
            method: Method::Get,
            url: url.clone(),
            headers: Vec::new(),
            body: Vec::new(),
            use_sni,
        };
        match transport.execute(request).await {
            Ok(response) => {
                return Answer::Http {
                    status: response.status,
                    body: String::from_utf8(response.body).unwrap_or_default(),
                };
            }
            Err(e) if e.is_connect() => {}
            Err(_) => return Answer::Unanswered,
        }
    }
    Answer::Unanswered
}

/// The `/v3` document at `path`, verified under the anchor `follower`
/// holds, and refused when the reader's rules `refused` it at this instant
/// (it lapsed, it is older than the one the reader holds) or when its
/// `generation` is below the floor of its route; see [`read_document`].
pub(crate) async fn read_v3<D, E, T>(
    follower: Option<&AnchorFollower>,
    transport: &T,
    api_url: &str,
    path: &str,
    verify: impl Fn(&str, &EnvelopeTrust) -> Result<D, E>,
    refused: impl Fn(&D, u64) -> bool,
    generation: impl Fn(&D) -> u64,
) -> DocumentRead<D>
where
    E: Display,
    T: HttpTransport,
{
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    read_document(
        follower,
        &|path| get(transport, api_url, path),
        path,
        verify,
        |document| refused(document, now),
        generation,
    )
    .await
}

/// The `/v3` multi-hop directory on `transport`, under the server and root
/// anchors `followers` hold, as its raw signed body for the directory cache;
/// see [`read_multihop_directory_under`]. A copy that would no longer be
/// valid by the dial it feeds at `now_unix`, or that the dial's own check
/// `dial_accepts` refuses, is refused like one that does not verify: the
/// check runs before the route is marked, and the cache takes the copy with
/// no second one.
pub(crate) async fn read_multihop_directory<T: HttpTransport>(
    (server, root): (&AnchorFollower, &AnchorFollower),
    transport: &T,
    api_url: &str,
    now_unix: u64,
    dial_accepts: impl Fn(&str) -> bool,
) -> DocumentRead<String> {
    let get = |path| get(transport, api_url, path);
    let read = read_multihop_directory_under(Some(server), Some(root), &get, |raw, verified| {
        !crate::directory_cache::fresh_until(now_unix, verified.directory.expires_at)
            || !dial_accepts(raw)
    });
    match read.await {
        DocumentRead::Verified((raw, _)) => DocumentRead::Verified(raw),
        DocumentRead::Legacy => DocumentRead::Legacy,
        DocumentRead::Refused { status } => DocumentRead::Refused { status },
        DocumentRead::Unanswered => DocumentRead::Unanswered,
    }
}

/// The exit list: `/v3` under `follower` on the transport of `client`, and the
/// legacy route through `client`, verified by `verify_legacy`, only when
/// `/v3` answered `404`. The error is a stable, secret-free reason for the
/// log; the caller keeps the list it holds.
pub(crate) async fn read_relay_list<T: HttpTransport>(
    client: &warren_api::WarrenApiClient<T>,
    api_url: &str,
    follower: Option<&AnchorFollower>,
    verify_legacy: impl FnOnce(&str) -> Result<VerifiedRelayList, PinnedVerifyError>,
) -> Result<VerifiedRelayList, &'static str> {
    let v3 = read_v3(
        follower,
        client.transport(),
        api_url,
        RELAY_LIST_PATH_V3,
        verify_relay_list_v3,
        VerifiedRelayList::is_expired,
        |list: &VerifiedRelayList| list.generation,
    );
    match v3.await {
        DocumentRead::Verified(list) => Ok(list),
        DocumentRead::Refused { .. } => Err("v3-refused"),
        DocumentRead::Unanswered => Err("v3-unanswered"),
        DocumentRead::Legacy => {
            let raw = client.list_exits().await.map_err(|_| "legacy-fetch")?;
            verify_legacy(&raw).map_err(|e| e.reason_code())
        }
    }
}

/// A transport that answers each path from a table, `404` for any other, and
/// records the paths asked, for the tests of the readers built on
/// [`read_v3`].
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use warren_api::transport::{HttpRequest, HttpResponse, HttpTransport, TransportError};

    pub(crate) struct Api {
        base: &'static str,
        answers: HashMap<String, (u16, String)>,
        asked: Mutex<Vec<String>>,
        sni_filtered: bool,
    }

    pub(crate) const BASE: &str = "https://api.example.test";

    impl Api {
        pub(crate) fn new() -> Self {
            Self {
                base: BASE,
                answers: HashMap::new(),
                asked: Mutex::new(Vec::new()),
                sni_filtered: false,
            }
        }

        pub(crate) fn answer(mut self, path: &str, status: u16, body: impl Into<String>) -> Self {
            self.answers.insert(path.to_owned(), (status, body.into()));
            self
        }

        /// A network that refuses every connection naming the API host in
        /// its SNI.
        pub(crate) fn filtering_sni(mut self) -> Self {
            self.sni_filtered = true;
            self
        }

        pub(crate) fn asked(&self, path: &str) -> bool {
            self.asked.lock().expect("asked").iter().any(|p| p == path)
        }
    }

    impl HttpTransport for Api {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            if self.sni_filtered && request.use_sni {
                return Err(TransportError::Connect("reset".to_owned()));
            }
            let path = request
                .url
                .strip_prefix(self.base)
                .unwrap_or(&request.url)
                .to_owned();
            self.asked.lock().expect("asked").push(path.clone());
            let (status, body) = self
                .answers
                .get(&path)
                .cloned()
                .unwrap_or((404, String::new()));
            Ok(HttpResponse::new(status, body.into_bytes()))
        }
    }
}

#[cfg(test)]
mod tests {
    use warren_discovery_core::suite_types::SigningKey as AnchorKey;
    use warren_discovery_core::warren_types::SigningKey;
    use warren_discovery_core::{
        NoticesV3, RelayListV3, sign_notices_v3, sign_relay_list_v2, sign_relay_list_v3,
        verify_signed_relay_list_any,
    };
    use warren_identity::WarrenIdentity;
    use warren_product_env::followed::test_helpers::{composite, follower};

    use super::fake::{Api, BASE};
    use super::*;
    use crate::relay_catalog::tests::node;

    const LEGACY_PATH: &str = "/v2/exits";
    const NOW: u64 = 1_800_000_000;

    fn legacy_key() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn list_v3(key: &AnchorKey, generation: u64) -> String {
        let signed = sign_relay_list_v3(
            &RelayListV3 {
                nodes: vec![node(7, Some("fi-hel-v3"))],
                generation,
                signed_at: NOW,
                expires_at: NOW + 3600,
            },
            &[key],
        )
        .expect("signed list");
        serde_json::to_string(&signed).expect("an envelope")
    }

    fn legacy_list() -> String {
        let signed = sign_relay_list_v2(vec![node(5, None)], &legacy_key(), 4, NOW, NOW + 3600);
        serde_json::to_string(&signed).expect("an envelope")
    }

    async fn read(
        api: Api,
        key: &AnchorKey,
    ) -> (
        Result<VerifiedRelayList, &'static str>,
        warren_api::WarrenApiClient<Api>,
    ) {
        read_under(api, follower(key, None)).await
    }

    /// [`read`] under `follower`, which a test reuses across reads.
    async fn read_under(
        api: Api,
        follower: &AnchorFollower,
    ) -> (
        Result<VerifiedRelayList, &'static str>,
        warren_api::WarrenApiClient<Api>,
    ) {
        let client =
            warren_api::WarrenApiClient::new(BASE, WarrenIdentity::from_seed(&[0; 32]), api);
        let pin = hex::encode(legacy_key().verifying_key().as_bytes());
        let read = read_relay_list(&client, BASE, Some(follower), |raw| {
            Ok(verify_signed_relay_list_any(raw, &[pin.as_str()])?)
        })
        .await;
        (read, client)
    }

    #[tokio::test]
    async fn a_404_after_a_verified_v3_list_is_refused_and_never_reads_the_legacy_route() {
        let key = composite(1);
        let follower = follower(&key, None);
        let served = Api::new().answer(RELAY_LIST_PATH_V3, 200, list_v3(&key, 12));
        let withdrawn =
            Api::new()
                .answer(RELAY_LIST_PATH_V3, 404, "")
                .answer(LEGACY_PATH, 200, legacy_list());
        let (first, _) = read_under(served, follower).await;
        assert_eq!(first.expect("the /v3 list").generation, 12);

        let (read, client) = read_under(withdrawn, follower).await;

        assert_eq!(read.expect_err("a refusal"), "v3-refused");
        assert!(!client.transport().asked(LEGACY_PATH));
    }

    #[tokio::test]
    async fn the_v3_exit_list_is_read_and_the_legacy_route_is_never_asked() {
        let key = composite(1);
        let api = Api::new()
            .answer(RELAY_LIST_PATH_V3, 200, list_v3(&key, 12))
            .answer(LEGACY_PATH, 200, legacy_list());

        let (read, client) = read(api, &key).await;

        assert_eq!(read.expect("the /v3 list").generation, 12);
        assert!(!client.transport().asked(LEGACY_PATH));
    }

    #[tokio::test]
    async fn a_network_filtering_the_api_sni_still_gets_the_v3_exit_list() {
        let key = composite(1);
        let api = Api::new()
            .answer(RELAY_LIST_PATH_V3, 200, list_v3(&key, 12))
            .filtering_sni();

        let (read, _) = read(api, &key).await;

        assert_eq!(
            read.expect("the /v3 list, asked without SNI").generation,
            12
        );
    }

    #[tokio::test]
    async fn a_404_on_v3_reads_the_legacy_exit_list() {
        let key = composite(1);
        let api =
            Api::new()
                .answer(RELAY_LIST_PATH_V3, 404, "")
                .answer(LEGACY_PATH, 200, legacy_list());

        let (read, _) = read(api, &key).await;

        assert_eq!(read.expect("the legacy list").generation, 4);
    }

    #[tokio::test]
    async fn a_refused_v3_exit_list_is_refused_and_never_reads_the_legacy_route() {
        let key = composite(1);
        let other_schema = serde_json::to_string(
            &sign_notices_v3(
                &NoticesV3 {
                    notices: Vec::new(),
                    generation: 12,
                    signed_at: NOW,
                    expires_at: NOW + 3600,
                },
                &[&key],
            )
            .expect("signed notices"),
        )
        .expect("an envelope");
        let cases = [
            ("a 500", 500, String::new()),
            (
                "a changed body",
                200,
                list_v3(&key, 12).replace("Helsinki", "Tampere"),
            ),
            ("a foreign signer", 200, list_v3(&composite(9), 12)),
            ("another schema", 200, other_schema),
        ];
        for (case, status, body) in cases {
            let api = Api::new().answer(RELAY_LIST_PATH_V3, status, body).answer(
                LEGACY_PATH,
                200,
                legacy_list(),
            );

            let (read, client) = read(api, &key).await;

            assert_eq!(read.err(), Some("v3-refused"), "{case}");
            assert!(
                !client.transport().asked(LEGACY_PATH),
                "{case}: the legacy route is not read"
            );
        }
    }
}

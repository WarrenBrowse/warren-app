//! Periodic refresher for the server-signed broadcast notices
//! (`GET /v3/notices` under the followed server anchor, `GET /v1/notices`
//! when `/v3` answers `404`).
//!
//! Third instance of the signed-artifact refresh pattern shared with the
//! relay-list and multi-hop-directory updaters (ETag conditional GET,
//! post-wake fast retry, verify before use), with two deliberate
//! differences that both come from what a notice IS:
//!
//! - **No on-disk cache.** A notice is a live statement by the operator,
//!   not state the client needs to boot with. Persisting one across
//!   restarts would only create a way for an erased message to come back
//!   on a client that cannot reach the API.
//! - **Nothing is displayed unless it verified just now.** The envelope
//!   carries a short signed expiry; once it lapses the banner drops. So a
//!   blocked or hostile network can suppress a notice (it could suppress
//!   the whole API anyway) but cannot freeze one on screen.
//!
//! The version filter and the per-notice TTL are applied here rather than
//! in the UI: the daemon knows the app version, and the renderer should
//! receive exactly what it must display.

use std::time::Duration;

use warren_discovery_core::{
    NOTICES_PATH_V3, NoticesError, VerifiedNotices, verify_notices_v3, verify_signed_notices_any,
};
use warren_product_env::followed::{AnchorFollower, DocumentRead, Floor};

use crate::warren_artifact_refresh::{
    FETCH_TIMEOUT, FetchResponse, TransportRetryBackoff, conditional_get, now_unix,
    read_v3_document_under, server_key_pins,
};

/// How often the notices are re-fetched. This is the delay an operator
/// waits for a publication or an erasure to reach a running client, so it
/// is much shorter than the relay-list cadence; the request is a
/// conditional GET, so an unchanged set costs one header round trip.
///
/// It is also a poll the API can see, which is why it is not shorter: the
/// request carries no account identity (the endpoint is public and
/// unauthenticated), but the cadence is still traffic, and erasing within
/// minutes is what the feature needs, not within seconds.
const CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Fast retry window after a transport failure. A client that just woke up
/// or just regained a network should not sit up to a full interval showing
/// nothing (or showing a notice whose envelope is about to lapse).
const RETRY_MIN: Duration = Duration::from_secs(20);
/// Ceiling for the fast retry, kept under [`CHECK_INTERVAL`] so a long
/// outage degrades into the normal cadence rather than into silence.
const RETRY_MAX: Duration = Duration::from_secs(240);

/// One notice as handed to the UI: already filtered for expiry and client
/// version, so the renderer displays the list verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayNotice {
    /// Server-assigned id, forwarded so the UI can keep per-notice state.
    pub id: String,
    /// Operator text, rendered as plain text (never as markup).
    pub message: String,
    /// Severity, driving the banner's indicator colour.
    pub level: NoticeLevel,
}

/// Severity of a [`DisplayNotice`], mirroring the wire enum without
/// leaking the contract type into the management interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    /// Informational.
    Info,
    /// Warning.
    Warning,
    /// Critical.
    Error,
}

impl From<warren_discovery_core::NoticeLevel> for NoticeLevel {
    fn from(level: warren_discovery_core::NoticeLevel) -> Self {
        use warren_discovery_core::NoticeLevel as Wire;
        match level {
            Wire::Info => Self::Info,
            Wire::Warning => Self::Warning,
            Wire::Error => Self::Error,
        }
    }
}

/// Build the HTTP client. Same posture as the relay-list fetcher: the API
/// host resolves from the daemon's address cache ([`crate::warren_api_dns`]),
/// and when an API IP is pinned and the URL targets the default host, resolve
/// without DNS and omit SNI.
fn build_http_client(api_url: &str) -> reqwest::Client {
    use mullvad_api_constants::{API_HOST_DEFAULT, API_PINNED_IP, API_PORT_DEFAULT};

    let mut builder =
        crate::warren_api_dns::with_api_resolver(reqwest::Client::builder().timeout(FETCH_TIMEOUT));
    let mut sni = true;
    if let Some(ip) = API_PINNED_IP
        && reqwest::Url::parse(api_url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| h.eq_ignore_ascii_case(API_HOST_DEFAULT))
            })
            .unwrap_or(false)
    {
        builder = builder.resolve(
            API_HOST_DEFAULT,
            std::net::SocketAddr::new(ip, API_PORT_DEFAULT),
        );
        sni = false;
    }
    crate::warren_tls::configure(builder, sni)
        .build()
        .expect("reqwest client build failed: invalid TLS backend configuration")
}

/// The periodic notices task.
pub struct WarrenNoticesUpdater {
    api_url: String,
    /// The server anchor the `/v3` envelope is verified under; `None` reads
    /// the legacy route alone.
    follower: Option<&'static AnchorFollower>,
    /// Pinned server pubkey set (comma-separated for rotation) of the legacy
    /// route. Empty means TOFU, which the daemon never configures in a real
    /// build.
    pinned_server_pubkey: Option<String>,
    /// This app's own version, used to honour a notice's declared version
    /// range. `None` withholds every range-restricted notice.
    client_version: Option<String>,
    etag: Option<String>,
    /// Highest generation ever accepted (anti-rollback high-water mark),
    /// under the server anchor generation it was accepted under, so the
    /// rotation of that anchor releases it ([`Floor::bound`]).
    high_water: Floor,
    /// Last verified envelope, kept in memory only. Re-published on a
    /// `304` so its own expiry rules keep being applied while the set is
    /// unchanged.
    last: Option<VerifiedNotices>,
    http: reqwest::Client,
    on_update: Box<dyn Fn(Vec<DisplayNotice>) + Send>,
}

impl WarrenNoticesUpdater {
    /// Spawn the updater. `on_update` receives the notices to display,
    /// including the empty vector when the last one is erased or lapses,
    /// so the UI clears its banner from the same signal that raised it.
    pub fn spawn(
        api_url: String,
        pinned_server_pubkey: Option<String>,
        client_version: Option<String>,
        on_update: impl Fn(Vec<DisplayNotice>) + Send + 'static,
    ) {
        let http = build_http_client(&api_url);
        let updater = Self {
            api_url,
            follower: crate::warren_product_config::server_follower(),
            pinned_server_pubkey,
            client_version,
            etag: None,
            high_water: Floor::new(Vec::new(), 0),
            last: None,
            http,
            on_update: Box::new(on_update),
        };
        tokio::spawn(updater.run());
    }

    async fn run(mut self) {
        let mut retry = TransportRetryBackoff::new(RETRY_MIN, RETRY_MAX);
        loop {
            match self.refresh_once().await {
                RefreshOutcome::Ok | RefreshOutcome::Rejected => retry.clear(),
                RefreshOutcome::TransportFailure => {
                    retry.on_transport_failure();
                }
            }
            let delay = retry.delay().unwrap_or(CHECK_INTERVAL);
            tokio::time::sleep(delay).await;
        }
    }

    /// One fetch plus verification and publication: the `/v3` envelope
    /// under the followed server anchor, and the legacy route only when
    /// `/v3` answered `404`.
    async fn refresh_once(&mut self) -> RefreshOutcome {
        // The rules of `accept` run inside the `/v3` verification, so a
        // document they refuse never marks its route.
        let (now, high_water) = (now_unix(), self.high_water.clone());
        match read_v3_document_under(
            self.follower,
            &self.http,
            &self.api_url,
            NOTICES_PATH_V3,
            verify_notices_v3,
            |notices: &VerifiedNotices, anchors| {
                notices.is_expired(now)
                    || is_rollback(notices.generation, high_water.under(anchors))
            },
            |notices: &VerifiedNotices| notices.generation,
        )
        .await
        {
            DocumentRead::Verified((verified, anchors)) => {
                return self.accept(verified, Some(anchors));
            }
            DocumentRead::Refused { .. } => return RefreshOutcome::Rejected,
            DocumentRead::Unanswered => return RefreshOutcome::TransportFailure,
            DocumentRead::Legacy => {}
        }
        self.refresh_legacy().await
    }

    /// Hold and publish a verified envelope, unless it would move the
    /// generation backwards: an older envelope, replayed, could hold a
    /// notice the operator erased. `anchors` are those a `/v3` envelope
    /// verified under, `None` for a legacy one ([`Floor::bound`]).
    fn accept(&mut self, verified: VerifiedNotices, anchors: Option<Vec<u64>>) -> RefreshOutcome {
        let held = self.high_water.bound(anchors.as_deref());
        if is_rollback(verified.generation, held) {
            log::warn!(
                "Warren notices generation went backwards ({} < {held}); ignoring",
                verified.generation,
            );
            return RefreshOutcome::Rejected;
        }
        let anchors =
            anchors.unwrap_or_else(|| vec![self.follower.map_or(0, AnchorFollower::generation)]);
        self.high_water = Floor::new(anchors, verified.generation);
        self.publish(&verified);
        self.last = Some(verified);
        RefreshOutcome::Ok
    }

    /// One conditional fetch of the legacy route.
    async fn refresh_legacy(&mut self) -> RefreshOutcome {
        let url = format!("{}/v1/notices", self.api_url.trim_end_matches('/'));
        let response = match conditional_get(&self.http, &url, self.etag.clone()).await {
            Ok(r) => r,
            Err(e) => {
                log::debug!("Warren notices fetch failed: {e}");
                return RefreshOutcome::TransportFailure;
            }
        };
        match response {
            // A 304 says the *set* has not changed, so the last publish
            // still stands. The envelope the client verified earlier is
            // what bounds how long it may be displayed, and it is
            // re-published below so the UI re-applies its expiry.
            FetchResponse::NotModified => {
                self.republish_last();
                RefreshOutcome::Ok
            }
            FetchResponse::Status(status) => {
                log::debug!("Warren notices endpoint returned {status}");
                RefreshOutcome::Rejected
            }
            FetchResponse::Oversized => {
                log::debug!("Warren notices endpoint answered past the size limit");
                RefreshOutcome::Rejected
            }
            FetchResponse::Body { body, etag } => {
                let Some(pins) = server_key_pins(self.pinned_server_pubkey.as_deref()) else {
                    log::error!("Warren notices refused: no server key is pinned for this build");
                    return RefreshOutcome::Rejected;
                };
                match verify_signed_notices_any(&body, &pins) {
                    Ok(verified) => {
                        let outcome = self.accept(verified, None);
                        if matches!(outcome, RefreshOutcome::Ok) {
                            self.etag = etag;
                        }
                        outcome
                    }
                    Err(e) => {
                        // Never fall back to the body: an unverified
                        // envelope is exactly the phishing case the
                        // signature exists to stop.
                        log::error!("Warren notices verification failed: {}", describe(&e));
                        RefreshOutcome::Rejected
                    }
                }
            }
        }
    }

    /// Re-applies the last verified envelope's own expiry rules. Called on
    /// `304`, so a set that stops being displayable while unchanged (a
    /// per-notice TTL elapses, or the envelope lapses) still clears.
    fn republish_last(&self) {
        if let Some(verified) = &self.last {
            self.publish(verified);
        }
    }

    fn publish(&self, verified: &VerifiedNotices) {
        let now = now_unix();
        let notices = verified
            .active_for(now, self.client_version.as_deref())
            .into_iter()
            .map(|n| DisplayNotice {
                id: n.id.clone(),
                message: n.message.clone(),
                level: n.level.into(),
            })
            .collect();
        (self.on_update)(notices);
    }
}

/// Outcome of one refresh, used only to drive the retry policy.
enum RefreshOutcome {
    /// Fetched (or confirmed unchanged) and published.
    Ok,
    /// Reached the server but did not accept the answer. A fast retry
    /// would not help, so this falls back to the normal cadence.
    Rejected,
    /// Never reached the server.
    TransportFailure,
}

/// True when an incoming envelope is older than the highest one already
/// trusted, i.e. a replay that could resurrect an erased notice. Equal
/// generations are accepted: the server re-signs the same set
/// periodically, and refusing that would freeze a client on a stale
/// envelope that is about to expire.
fn is_rollback(incoming: u64, highest: u64) -> bool {
    incoming < highest
}

/// Redacted one-line reason for a verification failure. The message must
/// never carry the pubkey or the body.
fn describe(e: &NoticesError) -> &'static str {
    match e {
        NoticesError::Json(_) => "malformed envelope",
        NoticesError::UnsupportedVersion { .. } => "unsupported envelope version",
        NoticesError::ServerPubkeyMismatch { .. } => "server pubkey is not the pinned one",
        NoticesError::InvalidHex | NoticesError::PubkeyNotOnCurve => "malformed key or signature",
        NoticesError::BadSignature => "bad signature",
        NoticesError::InputTooLarge => "envelope too large",
        _ => "verification failed",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use warren_discovery_core::{Notice, NoticeLevel as WireLevel, VerifiedNotices};

    use super::*;

    fn notice(id: &str, message: &str, level: WireLevel, expires_at: Option<u64>) -> Notice {
        Notice {
            id: id.to_owned(),
            message: message.to_owned(),
            level,
            min_client_version: None,
            max_client_version: None,
            expires_at,
        }
    }

    /// An updater whose `on_update` records what it published, with no
    /// HTTP client involvement.
    fn recording_updater(
        client_version: Option<&str>,
    ) -> (WarrenNoticesUpdater, Arc<Mutex<Vec<Vec<DisplayNotice>>>>) {
        let published = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&published);
        let updater = WarrenNoticesUpdater {
            api_url: "https://example.invalid".to_owned(),
            follower: None,
            pinned_server_pubkey: None,
            client_version: client_version.map(str::to_owned),
            etag: None,
            high_water: Floor::new(Vec::new(), 0),
            last: None,
            http: reqwest::Client::new(),
            on_update: Box::new(move |notices| {
                sink.lock().expect("test sink lock").push(notices);
            }),
        };
        (updater, published)
    }

    /// An envelope whose expiry is expressed relative to the real clock,
    /// because `publish` reads the real clock (that is the behaviour under
    /// test: a lapsed envelope must publish nothing).
    fn envelope(notices: Vec<Notice>, valid_for: i64) -> VerifiedNotices {
        let now = now_unix();
        VerifiedNotices {
            notices,
            generation: 1,
            signed_at: now,
            expires_at: now.saturating_add_signed(valid_for),
        }
    }

    #[test]
    fn publishes_the_operator_message_and_its_level() {
        let (updater, published) = recording_updater(None);
        let verified = envelope(
            vec![notice("a1", "exit outage in NL", WireLevel::Error, None)],
            3_600,
        );

        updater.publish(&verified);

        let batches = published.lock().expect("sink");
        assert_eq!(
            batches.as_slice(),
            &[vec![DisplayNotice {
                id: "a1".to_owned(),
                message: "exit outage in NL".to_owned(),
                level: NoticeLevel::Error,
            }]],
            "the UI must receive the message verbatim with its severity"
        );
    }

    #[test]
    fn publishes_an_empty_batch_once_the_envelope_has_lapsed() {
        // Anti-freeze: this is what clears the banner on a client whose
        // refresh is being blocked, without any renderer-side timer.
        let (updater, published) = recording_updater(None);
        let verified = envelope(vec![notice("a1", "stale", WireLevel::Info, None)], -1);

        updater.publish(&verified);

        assert_eq!(
            published.lock().expect("sink").as_slice(),
            &[Vec::<DisplayNotice>::new()],
            "an expired envelope must publish the empty set, not nothing at all"
        );
    }

    #[test]
    fn withholds_a_version_targeted_notice_from_an_out_of_range_client() {
        let (updater, published) = recording_updater(Some("1.9.0"));
        let mut targeted = notice("a1", "for 1.11 and up", WireLevel::Warning, None);
        targeted.min_client_version = Some("1.11.0".to_owned());
        let verified = envelope(vec![targeted], 3_600);

        updater.publish(&verified);

        assert_eq!(
            published.lock().expect("sink").as_slice(),
            &[Vec::<DisplayNotice>::new()],
            "the daemon applies the version range, so the UI never has to"
        );
    }

    #[test]
    fn a_lower_generation_is_a_rollback_and_an_equal_one_is_not() {
        assert!(
            is_rollback(4, 5),
            "an older envelope could carry an erased notice"
        );
        assert!(
            !is_rollback(5, 5),
            "the server re-signs the same set periodically; refusing that would \
             strand the client on an envelope that is about to expire"
        );
        assert!(!is_rollback(6, 5));
    }

    #[tokio::test]
    async fn a_self_signed_envelope_is_refused_when_the_build_pins_no_server_key() {
        let mut server = mockito::Server::new_async().await;
        let stranger = ed25519_dalek::SigningKey::from_bytes(&[0x11; 32]);
        let now = now_unix();
        let signed = warren_discovery_core::sign_notices(
            vec![notice("n1", "phish", WireLevel::Info, None)],
            &stranger,
            1,
            now,
            now + 3600,
        );
        let _served = server
            .mock("GET", "/v1/notices")
            .with_status(200)
            .with_body(serde_json::to_string(&signed).expect("serialize"))
            .create_async()
            .await;
        let (mut updater, published) = recording_updater(None);
        updater.api_url = server.url();

        let outcome = updater.refresh_once().await;

        assert!(matches!(outcome, RefreshOutcome::Rejected));
        assert!(
            published.lock().expect("sink").is_empty(),
            "nothing is shown"
        );
    }

    mod v3 {
        use warren_discovery_core::suite_types::SigningKey;
        use warren_discovery_core::{AnnouncementsV3, NoticesV3};
        use warren_product_env::followed::test_helpers::{
            MemoryStore, SUCCESSION_PATH, chain, composite, follower, follower_seen, statement,
        };

        use super::*;

        /// The `/v3` notices a stack signs with `key`, holding one notice.
        fn notices_v3(key: &SigningKey) -> String {
            let now = now_unix();
            let signed = warren_discovery_core::sign_notices_v3(
                &NoticesV3 {
                    notices: vec![notice("n3", "from v3", WireLevel::Info, None)],
                    generation: 2,
                    signed_at: now,
                    expires_at: now + 3600,
                },
                &[key],
            )
            .expect("signed notices");
            serde_json::to_string(&signed).expect("an envelope")
        }

        /// The legacy notices a stack signs with `key`, holding one notice.
        fn notices_v1(key: &ed25519_dalek::SigningKey) -> String {
            let now = now_unix();
            let signed = warren_discovery_core::sign_notices(
                vec![notice("n1", "from v1", WireLevel::Info, None)],
                key,
                1,
                now,
                now + 3600,
            );
            serde_json::to_string(&signed).expect("an envelope")
        }

        /// An updater over `server` that follows `key`'s test anchor and pins
        /// `legacy` on the legacy route.
        fn updater_over(
            server: &mockito::ServerGuard,
            key: &SigningKey,
            store: Option<MemoryStore>,
            legacy: &ed25519_dalek::SigningKey,
        ) -> (WarrenNoticesUpdater, Arc<Mutex<Vec<Vec<DisplayNotice>>>>) {
            let (mut updater, published) = recording_updater(None);
            updater.api_url = server.url();
            updater.follower = Some(follower(key, store.map(|store| Box::new(store) as Box<_>)));
            updater.pinned_server_pubkey = Some(hex::encode(legacy.verifying_key().as_bytes()));
            (updater, published)
        }

        fn shown(published: &Mutex<Vec<Vec<DisplayNotice>>>) -> Vec<String> {
            published
                .lock()
                .expect("sink")
                .iter()
                .flatten()
                .map(|notice| notice.id.clone())
                .collect()
        }

        #[tokio::test]
        async fn the_v3_notices_are_shown_and_the_legacy_route_is_never_asked() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", NOTICES_PATH_V3)
                .with_body(notices_v3(&key))
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/notices")
                .expect(0)
                .create_async()
                .await;
            let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert_eq!(shown(&published), ["n3"]);
            legacy.assert_async().await;
        }

        #[tokio::test]
        async fn a_404_after_verified_v3_notices_is_refused_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let mut server = mockito::Server::new_async().await;
            let served = server
                .mock("GET", NOTICES_PATH_V3)
                .with_body(notices_v3(&key))
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/notices")
                .with_body(notices_v1(&legacy_key))
                .expect(0)
                .create_async()
                .await;
            let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);
            assert!(matches!(updater.refresh_once().await, RefreshOutcome::Ok));
            served.remove_async().await;
            let _withdrawn = server
                .mock("GET", NOTICES_PATH_V3)
                .with_status(404)
                .create_async()
                .await;

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Rejected));
            assert_eq!(shown(&published), ["n3"]);
            legacy.assert_async().await;
        }

        /// The marks file in the daemon's cache directory, found damaged at
        /// start, heals to every route marked: the daemon starts, a `404` on
        /// the `/v3` notices is refused, and the legacy route is never asked.
        #[tokio::test]
        async fn a_damaged_marks_file_heals_and_a_404_on_v3_never_reads_the_legacy_route() {
            use warren_product_env::followed::AnchorStore as _;
            use warren_product_env::followed::test_helpers::{
                ALL_ROUTES_MARKED, Damage, capture_warnings, damaged_seen_store,
            };
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            for damage in Damage::ALL {
                let (_dir, store) = damaged_seen_store(damage);
                let mut server = mockito::Server::new_async().await;
                let _withdrawn = server
                    .mock("GET", NOTICES_PATH_V3)
                    .with_status(404)
                    .create_async()
                    .await;
                let legacy = server
                    .mock("GET", "/v1/notices")
                    .with_body(notices_v1(&legacy_key))
                    .expect(0)
                    .create_async()
                    .await;
                let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);
                let (follower, warnings) =
                    capture_warnings(|| follower_seen(&key, Box::new(store.clone())));
                updater.follower = Some(follower);

                let outcome = updater.refresh_once().await;

                assert!(matches!(outcome, RefreshOutcome::Rejected), "{damage:?}");
                assert!(shown(&published).is_empty(), "{damage:?}");
                legacy.assert_async().await;
                assert_eq!(warnings.len(), 1, "{damage:?}: {warnings:?}");
                assert_eq!(
                    store.load().as_deref(),
                    Some(ALL_ROUTES_MARKED),
                    "{damage:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_404_on_v3_reads_the_legacy_route() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", NOTICES_PATH_V3)
                .with_status(404)
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/notices")
                .with_body(notices_v1(&legacy_key))
                .expect(1)
                .create_async()
                .await;
            let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert_eq!(shown(&published), ["n1"]);
            legacy.assert_async().await;
        }

        #[tokio::test]
        async fn v3_notices_older_than_the_ones_held_are_refused_and_set_no_mark() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", NOTICES_PATH_V3)
                .with_body(notices_v3(&key))
                .create_async()
                .await;
            let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);
            let seen = MemoryStore::default();
            let follower = follower_seen(&key, Box::new(seen.clone()));
            updater.follower = Some(follower);
            // A legacy set of generation 3 is held, taken under the server
            // anchor at its shipped generation; the `/v3` copy is 2.
            updater.high_water = Floor::new(vec![1], 3);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Rejected));
            assert!(shown(&published).is_empty(), "nothing older is shown");
            assert!(
                !follower.has_seen(NOTICES_PATH_V3),
                "a rolled-back set is refused inside its verification, before any mark"
            );
            assert_eq!(seen.routes(), None);
        }

        #[tokio::test]
        async fn a_mark_set_under_an_older_server_anchor_binds_no_v3_set_after_the_rotation() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", NOTICES_PATH_V3)
                .with_body(notices_v3(&key))
                .create_async()
                .await;
            let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);
            let follower = follower_seen(&key, Box::new(MemoryStore::default()));
            updater.follower = Some(follower);
            // A set of generation 3 taken under a server anchor generation
            // older than the one followed now; the `/v3` copy is 2.
            updater.high_water = Floor::new(vec![0], 3);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert!(
                !shown(&published).is_empty(),
                "the rotation released the mark"
            );
            assert_eq!(updater.high_water, Floor::new(vec![1], 2));
        }

        #[tokio::test]
        async fn a_refused_v3_answer_shows_nothing_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let now = now_unix();
            let other_schema = serde_json::to_string(
                &warren_discovery_core::sign_announcements_v3(
                    &AnnouncementsV3 {
                        announcements: Vec::new(),
                        generation: 2,
                        signed_at: now,
                        expires_at: now + 3600,
                    },
                    &[&key],
                )
                .expect("signed announcements"),
            )
            .expect("an envelope");
            let changed = notices_v3(&key).replace("from v3", "phish v3");
            for (name, status, body) in [
                ("server error", 500, String::new()),
                ("changed body", 200, changed),
                ("foreign signer", 200, notices_v3(&composite(9))),
                ("other schema", 200, other_schema),
            ] {
                let mut server = mockito::Server::new_async().await;
                let _v3 = server
                    .mock("GET", NOTICES_PATH_V3)
                    .with_status(status)
                    .with_body(body)
                    .create_async()
                    .await;
                let legacy = server
                    .mock("GET", "/v1/notices")
                    .with_body(notices_v1(&legacy_key))
                    .expect(0)
                    .create_async()
                    .await;
                let (mut updater, published) = updater_over(&server, &key, None, &legacy_key);

                let outcome = updater.refresh_once().await;

                assert!(matches!(outcome, RefreshOutcome::Rejected), "{name}");
                assert!(shown(&published).is_empty(), "{name}");
                legacy.assert_async().await;
            }
        }

        #[tokio::test]
        async fn notices_signed_by_the_successor_are_shown_once_the_chain_is_followed() {
            let (first, second) = (composite(1), composite(2));
            let legacy_key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
            let rotation = statement(2, &second, &first);
            let mut server = mockito::Server::new_async().await;
            let _chain = server
                .mock("GET", SUCCESSION_PATH)
                .with_body(chain(std::slice::from_ref(&rotation)))
                .create_async()
                .await;
            let _v3 = server
                .mock("GET", NOTICES_PATH_V3)
                .with_body(notices_v3(&second))
                .create_async()
                .await;
            let store = MemoryStore::default();
            let (mut updater, published) =
                updater_over(&server, &first, Some(store.clone()), &legacy_key);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert_eq!(shown(&published), ["n3"]);
            assert_eq!(store.saved(), Some(vec![rotation]));
        }
    }
}

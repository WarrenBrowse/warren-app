//! Periodic refresher for the server-signed forum activity digest
//! (`GET /v3/forum/digest` under the followed server anchor,
//! `GET /v1/forum/digest` when `/v3` answers `404`).
//!
//! Fourth instance of the signed-artifact refresh pattern shared with the
//! relay-list, multi-hop-directory and notices updaters, and it inherits
//! the notices posture for the same reasons: no on-disk cache, and
//! nothing surfaced unless it verified against the pinned server key.
//!
//! What makes this one different is what it does NOT do. The document is
//! one anonymous array of unread counts, identical for every client, so
//! this fetch says nothing about the user: it carries no account, and its
//! cadence cannot be tied to one. The slot that turns the array into a
//! badge is known only to the renderer, which holds it beside the forum
//! handle in its own sealed store, so the counts are published here
//! verbatim and indexed there.
//!
//! Freshness is applied on every cycle, not only when the document
//! changes: a server that stops answering must let the badge lapse, and
//! an envelope whose expiry passes while nothing changes would otherwise
//! stay on screen until the next edit.
//!
//! The cadence follows what the frontend reports it shows
//! ([`ForumDigestDemand`]): nothing is fetched while no frontend is attached
//! or none reads the digest (no forum account, or the forum notifications
//! setting off), a slow cadence carries the tray dot and its banner while
//! the window is hidden, and the minute cadence runs only while the window
//! is on screen.

use std::time::{Duration, Instant};

use tokio::sync::watch;
use warren_discovery_core::{
    FORUM_DIGEST_PATH_V3, ForumDigestError, VerifiedForumDigest, verify_forum_digest_any,
    verify_forum_digest_v3,
};
use warren_product_env::followed::{AnchorFollower, DocumentRead, Floor};

use crate::warren_artifact_refresh::{
    FETCH_TIMEOUT, FetchResponse, TransportRetryBackoff, conditional_get, now_unix,
    read_v3_document_under, server_key_pins,
};

/// How often the digest is re-fetched while the window is on screen: how
/// long a reply takes to raise a badge, and how long a badge cleared
/// elsewhere takes to drop here.
///
/// The request is a conditional GET on a document identical for every
/// client, so a quiet forum answers it with a 304 and a few hundred bytes.
/// Anything the user does in the app itself corrects the count immediately
/// without waiting for this at all.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// Cadence while the window is hidden and the tray dot is the only reader:
/// how late a banner can announce a reply that arrived meanwhile. Showing
/// the window fetches at once once a minute has passed since the last fetch.
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// How often the held document's freshness is re-applied while no fetch is
/// due, so an envelope that expires between fetches still drops its badge.
const FRESHNESS_TICK: Duration = CHECK_INTERVAL;

/// Fast retry window after a transport failure, so a client that just
/// woke or just regained a network does not sit a full interval with a
/// badge it can no longer justify.
const RETRY_MIN: Duration = Duration::from_secs(20);
/// Ceiling for the fast retry, kept under [`CHECK_INTERVAL`].
const RETRY_MAX: Duration = Duration::from_secs(45);

/// What the attached frontend does with the digest right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForumDigestDemand {
    /// Nothing reads it: no frontend, no forum account, or the setting off.
    #[default]
    None,
    /// Only the tray dot and its banner read it: the window is hidden.
    Background,
    /// The window is on screen.
    Foreground,
}

/// What the loop does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    FetchNow,
    WaitFor(Duration),
    Idle,
}

/// The next step, from the demand, the armed fast retry, and how long ago
/// the last fetch ran (`None` before the first one).
fn plan(
    demand: ForumDigestDemand,
    retry: Option<Duration>,
    since_last_fetch: Option<Duration>,
) -> Plan {
    let interval = match demand {
        ForumDigestDemand::None => return Plan::Idle,
        ForumDigestDemand::Background => BACKGROUND_INTERVAL,
        ForumDigestDemand::Foreground => retry.unwrap_or(CHECK_INTERVAL),
    };
    match since_last_fetch {
        Some(elapsed) if elapsed < interval => Plan::WaitFor(interval - elapsed),
        _ => Plan::FetchNow,
    }
}

/// Where the updater reads its demand: the frontend's last word, and
/// whether a frontend is still attached to hear the result.
pub struct DemandSource {
    pub demand: watch::Receiver<ForumDigestDemand>,
    pub frontend_attached: Box<dyn Fn() -> bool + Send>,
}

impl DemandSource {
    pub(crate) fn current(&mut self) -> ForumDigestDemand {
        let demand = *self.demand.borrow_and_update();
        if (self.frontend_attached)() {
            demand
        } else {
            ForumDigestDemand::None
        }
    }
}

/// The periodic forum-digest task.
pub struct WarrenForumDigestUpdater {
    api_url: String,
    /// The server anchor the `/v3` digest is verified under; `None` reads
    /// the legacy route alone.
    follower: Option<&'static AnchorFollower>,
    /// Pinned server pubkey set (comma-separated for rotation) of the legacy
    /// route. Empty means TOFU, which the daemon never configures in a real
    /// build.
    pinned_server_pubkey: Option<String>,
    etag: Option<String>,
    /// Highest generation ever accepted (anti-rollback high-water mark),
    /// under the server anchor generation it was accepted under, so the
    /// rotation of that anchor releases it ([`Floor::bound`]).
    high_water: Floor,
    /// Last verified document, in memory only.
    last: Option<VerifiedForumDigest>,
    http: reqwest::Client,
    on_update: Box<dyn Fn(Option<String>) + Send>,
}

impl WarrenForumDigestUpdater {
    /// Spawn the updater. `on_update` receives the verified counts while
    /// a fresh document is held, and `None` the moment there is not one,
    /// so the UI clears its badge from the same signal that raised it.
    pub fn spawn(
        api_url: String,
        pinned_server_pubkey: Option<String>,
        demand: DemandSource,
        on_update: impl Fn(Option<String>) + Send + 'static,
    ) {
        let http = build_http_client(&api_url);
        let updater = Self {
            api_url,
            follower: crate::warren_product_config::server_follower(),
            pinned_server_pubkey,
            etag: None,
            high_water: Floor::new(Vec::new(), 0),
            last: None,
            http,
            on_update: Box::new(on_update),
        };
        tokio::spawn(updater.run(demand));
    }

    async fn run(mut self, mut source: DemandSource) {
        let mut retry = TransportRetryBackoff::new(RETRY_MIN, RETRY_MAX);
        let mut last_fetch: Option<Instant> = None;
        loop {
            let since_last_fetch = last_fetch.map(|at| at.elapsed());
            let wait = match plan(source.current(), retry.delay(), since_last_fetch) {
                Plan::FetchNow => {
                    last_fetch = Some(Instant::now());
                    match self.refresh_once().await {
                        RefreshOutcome::Ok | RefreshOutcome::Rejected => retry.clear(),
                        RefreshOutcome::TransportFailure => {
                            retry.on_transport_failure();
                        }
                    }
                    None
                }
                Plan::WaitFor(delay) => Some(delay.min(FRESHNESS_TICK)),
                Plan::Idle => Some(FRESHNESS_TICK),
            };
            // Re-apply freshness whatever happened. A server answering 503
            // (or nothing at all) must let the badge lapse on its own
            // expiry, and the publish is idempotent, so this costs nothing
            // when the document already stands.
            self.publish();
            let Some(wait) = wait else { continue };
            // A changed demand is planned again at once: showing the window
            // fetches without waiting out the background interval.
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                changed = source.demand.changed() => {
                    if changed.is_err() {
                        tokio::time::sleep(wait).await;
                    }
                }
            }
        }
    }

    /// One fetch plus verification: the `/v3` digest under the followed
    /// server anchor, and the legacy route only when `/v3` answered `404`.
    async fn refresh_once(&mut self) -> RefreshOutcome {
        // The rule of `accept` runs inside the `/v3` verification, so a
        // document it refuses never marks its route.
        let (now, high_water) = (now_unix(), self.high_water.clone());
        match read_v3_document_under(
            self.follower,
            &self.http,
            &self.api_url,
            FORUM_DIGEST_PATH_V3,
            verify_forum_digest_v3,
            |digest: &VerifiedForumDigest, anchors| {
                digest.is_expired(now) || digest.generation < high_water.under(anchors)
            },
            |digest: &VerifiedForumDigest| digest.generation,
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

    /// Hold a verified document, unless it would move the generation
    /// backwards: a replayed older document could put back a badge the
    /// reader has already cleared.
    /// `anchors` are those a `/v3` document verified under, `None` for a
    /// legacy one ([`Floor::bound`]).
    fn accept(
        &mut self,
        verified: VerifiedForumDigest,
        anchors: Option<Vec<u64>>,
    ) -> RefreshOutcome {
        let held = self.high_water.bound(anchors.as_deref());
        if verified.generation < held {
            log::warn!(
                "Warren forum digest generation went backwards ({} < {held}); ignoring",
                verified.generation,
            );
            return RefreshOutcome::Rejected;
        }
        let anchors =
            anchors.unwrap_or_else(|| vec![self.follower.map_or(0, AnchorFollower::generation)]);
        self.high_water = Floor::new(anchors, verified.generation);
        self.last = Some(verified);
        RefreshOutcome::Ok
    }

    /// One conditional fetch of the legacy route.
    async fn refresh_legacy(&mut self) -> RefreshOutcome {
        let url = format!("{}/v1/forum/digest", self.api_url.trim_end_matches('/'));
        let response = match conditional_get(&self.http, &url, self.etag.clone()).await {
            Ok(r) => r,
            Err(e) => {
                log::debug!("Warren forum digest fetch failed: {e}");
                return RefreshOutcome::TransportFailure;
            }
        };
        match response {
            FetchResponse::NotModified => RefreshOutcome::Ok,
            FetchResponse::Status(status) => {
                log::debug!("Warren forum digest endpoint returned {status}");
                RefreshOutcome::Rejected
            }
            FetchResponse::Oversized => {
                log::debug!("Warren forum digest endpoint answered past the size limit");
                RefreshOutcome::Rejected
            }
            FetchResponse::Body { body, etag } => {
                let Some(pins) = server_key_pins(self.pinned_server_pubkey.as_deref()) else {
                    log::error!(
                        "Warren forum digest refused: no server key is pinned for this build"
                    );
                    return RefreshOutcome::Rejected;
                };
                match verify_forum_digest_any(&body, &pins) {
                    Ok(verified) => {
                        let outcome = self.accept(verified, None);
                        if matches!(outcome, RefreshOutcome::Ok) {
                            self.etag = etag;
                        }
                        outcome
                    }
                    Err(e) => {
                        // Never fall back to the body: a badge is an
                        // invitation to click, which is exactly what the
                        // signature exists to stop anyone else raising.
                        log::error!("Warren forum digest verification failed: {}", describe(&e));
                        RefreshOutcome::Rejected
                    }
                }
            }
        }
    }

    /// Publishes the counts while the held document is fresh, `None`
    /// otherwise.
    fn publish(&self) {
        let counts = self
            .last
            .as_ref()
            .filter(|verified| !verified.is_expired(now_unix()))
            .map(|verified| verified.counts_hex().to_owned());
        (self.on_update)(counts);
    }
}

/// Build the HTTP client. Same posture as the notices fetcher: the API
/// host resolves from the daemon's address cache, and when an API IP is
/// pinned and the URL targets the default host, resolve without DNS and
/// omit SNI.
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

/// Outcome of one refresh, used only to drive the retry policy.
enum RefreshOutcome {
    /// Fetched (or confirmed unchanged).
    Ok,
    /// Reached the server but did not accept the answer.
    Rejected,
    /// Never reached the server.
    TransportFailure,
}

/// Redacted one-line reason for a verification failure. Never carries the
/// pubkey or the body.
fn describe(e: &ForumDigestError) -> &'static str {
    match e {
        ForumDigestError::Json(_) => "malformed document",
        ForumDigestError::UnsupportedVersion { .. } => "unsupported document version",
        ForumDigestError::ServerPubkeyMismatch { .. } => "server pubkey is not the pinned one",
        ForumDigestError::InvalidHex | ForumDigestError::PubkeyNotOnCurve => {
            "malformed key or signature"
        }
        ForumDigestError::BadSignature => "bad signature",
        ForumDigestError::InvalidCounts => "malformed counts",
        ForumDigestError::InputTooLarge => "document too large",
        _ => "verification failed",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    use ed25519_dalek::SigningKey;
    use warren_discovery_core::{pack_unread_counts, sign_forum_digest};

    use super::*;

    fn server_key() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn pin() -> String {
        hex::encode(server_key().verifying_key().as_bytes())
    }

    fn signed_json(counts: &[u32], generation: u64, expires_at: u64) -> String {
        let signed = sign_forum_digest(
            pack_unread_counts(counts),
            &server_key(),
            generation,
            now_unix(),
            expires_at,
        );
        serde_json::to_string(&signed).expect("serialize")
    }

    /// An updater with no network, driven by handing it documents the way
    /// `refresh_once` would after verification.
    fn updater(sink: Arc<Mutex<Vec<Option<String>>>>) -> WarrenForumDigestUpdater {
        WarrenForumDigestUpdater {
            api_url: "https://api.invalid".to_owned(),
            follower: None,
            pinned_server_pubkey: Some(pin()),
            etag: None,
            high_water: Floor::new(Vec::new(), 0),
            last: None,
            http: reqwest::Client::new(),
            on_update: Box::new(move |counts| {
                sink.lock().expect("sink lock").push(counts);
            }),
        }
    }

    #[test]
    fn nothing_is_fetched_while_no_frontend_reads_the_digest() {
        assert_eq!(plan(ForumDigestDemand::None, None, None), Plan::Idle);
        assert_eq!(
            plan(
                ForumDigestDemand::None,
                Some(RETRY_MIN),
                Some(BACKGROUND_INTERVAL * 6)
            ),
            Plan::Idle,
            "neither an armed retry nor a long silence may wake a digest nobody shows"
        );
    }

    #[test]
    fn the_first_demand_fetches_at_once() {
        assert_eq!(
            plan(ForumDigestDemand::Foreground, None, None),
            Plan::FetchNow
        );
        assert_eq!(
            plan(ForumDigestDemand::Background, None, None),
            Plan::FetchNow
        );
    }

    #[test]
    fn a_visible_window_polls_every_minute() {
        let ten = Duration::from_secs(10);
        assert_eq!(
            plan(ForumDigestDemand::Foreground, None, Some(ten)),
            Plan::WaitFor(CHECK_INTERVAL - ten)
        );
        assert_eq!(
            plan(ForumDigestDemand::Foreground, None, Some(CHECK_INTERVAL)),
            Plan::FetchNow
        );
    }

    #[test]
    fn a_hidden_window_polls_on_the_slow_cadence_and_ignores_the_fast_retry() {
        let two_minutes = Duration::from_secs(120);
        assert_eq!(
            plan(
                ForumDigestDemand::Background,
                Some(RETRY_MIN),
                Some(two_minutes)
            ),
            Plan::WaitFor(BACKGROUND_INTERVAL - two_minutes)
        );
    }

    #[test]
    fn showing_the_window_fetches_at_once_after_a_background_stretch() {
        let two_minutes = Duration::from_secs(120);
        assert_eq!(
            plan(ForumDigestDemand::Foreground, None, Some(two_minutes)),
            Plan::FetchNow
        );
    }

    #[test]
    fn a_transport_failure_retries_fast_while_the_window_is_visible() {
        assert_eq!(
            plan(
                ForumDigestDemand::Foreground,
                Some(RETRY_MIN),
                Some(RETRY_MIN)
            ),
            Plan::FetchNow
        );
    }

    #[test]
    fn a_detached_frontend_reads_as_no_demand() {
        let (tx, rx) = watch::channel(ForumDigestDemand::Foreground);
        let attached = Arc::new(AtomicBool::new(true));
        let probe = attached.clone();
        let mut source = DemandSource {
            demand: rx,
            frontend_attached: Box::new(move || probe.load(Ordering::SeqCst)),
        };
        assert_eq!(source.current(), ForumDigestDemand::Foreground);

        attached.store(false, Ordering::SeqCst);

        assert_eq!(
            source.current(),
            ForumDigestDemand::None,
            "a GUI that quit or crashed without a word must not leave the poll running"
        );
        drop(tx);
    }

    #[test]
    fn a_verified_document_is_published_verbatim_for_the_renderer_to_index() {
        let published = Arc::new(Mutex::new(Vec::new()));
        let mut u = updater(published.clone());
        let json = signed_json(&[0, 3, 15], 4, now_unix() + 3600);

        u.last = Some(
            verify_forum_digest_any(&json, &[pin().as_str()]).expect("must verify under the pin"),
        );
        u.publish();

        assert_eq!(
            published.lock().expect("sink").as_slice(),
            [Some("03f".to_owned())],
            "the daemon verifies, the renderer indexes its own slot"
        );
    }

    #[test]
    fn an_expired_document_publishes_nothing_so_the_badge_drops() {
        let published = Arc::new(Mutex::new(Vec::new()));
        let mut u = updater(published.clone());
        let json = signed_json(&[9], 1, now_unix());

        u.last = Some(verify_forum_digest_any(&json, &[pin().as_str()]).expect("must verify"));
        u.publish();

        assert_eq!(
            published.lock().expect("sink").as_slice(),
            [None],
            "a server that stops answering must let the badge lapse, never freeze it"
        );
    }

    #[test]
    fn nothing_is_published_before_a_document_has_ever_verified() {
        let published = Arc::new(Mutex::new(Vec::new()));
        let u = updater(published.clone());

        u.publish();

        assert_eq!(published.lock().expect("sink").as_slice(), [None]);
    }

    #[test]
    fn a_document_signed_by_another_key_never_becomes_a_badge() {
        let other = SigningKey::from_bytes(&[0x55; 32]);
        let forged = sign_forum_digest(
            pack_unread_counts(&[9]),
            &other,
            1,
            now_unix(),
            now_unix() + 3600,
        );
        let json = serde_json::to_string(&forged).expect("serialize");

        let verified = verify_forum_digest_any(&json, &[pin().as_str()]);

        assert!(
            verified.is_err(),
            "anything able to answer for the API host could otherwise raise a badge that lures a click"
        );
    }

    #[test]
    fn a_verification_failure_reason_never_carries_envelope_values() {
        // The reason reaches the log, so it must stay a fixed phrase.
        for e in [
            ForumDigestError::BadSignature,
            ForumDigestError::InvalidCounts,
            ForumDigestError::InputTooLarge,
            ForumDigestError::UnsupportedVersion { got: 9 },
        ] {
            let reason = describe(&e);
            assert!(
                !reason.is_empty() && !reason.contains(char::is_numeric),
                "a reason must not carry values from the envelope: {reason}"
            );
        }
    }

    #[tokio::test]
    async fn a_self_signed_digest_is_refused_when_the_build_pins_no_server_key() {
        let mut server = mockito::Server::new_async().await;
        let _served = server
            .mock("GET", "/v1/forum/digest")
            .with_status(200)
            .with_body(signed_json(&[3], 1, now_unix() + 3600))
            .create_async()
            .await;
        let sink = Arc::new(Mutex::new(Vec::new()));
        let mut updater = updater(Arc::clone(&sink));
        updater.api_url = server.url();
        updater.pinned_server_pubkey = None;

        let outcome = updater.refresh_once().await;

        assert!(matches!(outcome, RefreshOutcome::Rejected));
        assert!(updater.last.is_none(), "no badge count is taken");
    }

    mod v3 {
        use warren_discovery_core::suite_types::SigningKey as CompositeKey;
        use warren_discovery_core::{ForumDigestV3, NoticesV3};
        use warren_product_env::followed::test_helpers::{composite, follower};

        use super::*;

        /// The `/v3` digest a stack signs with `key`, counting `count` in its
        /// first slot.
        fn digest_v3(key: &CompositeKey, count: u32) -> String {
            let now = now_unix();
            let signed = warren_discovery_core::sign_forum_digest_v3(
                &ForumDigestV3 {
                    counts_hex: pack_unread_counts(&[count]),
                    generation: 2,
                    signed_at: now,
                    expires_at: now + 3600,
                },
                &[key],
            )
            .expect("a signed digest");
            serde_json::to_string(&signed).expect("an envelope")
        }

        fn updater_over(
            server: &mockito::ServerGuard,
            key: &CompositeKey,
        ) -> WarrenForumDigestUpdater {
            let mut updater = updater(Arc::new(Mutex::new(Vec::new())));
            updater.api_url = server.url();
            updater.follower = Some(follower(key, None));
            updater
        }

        fn held(updater: &WarrenForumDigestUpdater) -> Option<String> {
            updater
                .last
                .as_ref()
                .map(|verified| verified.counts_hex().to_owned())
        }

        #[tokio::test]
        async fn the_v3_digest_is_held_and_the_legacy_route_is_never_asked() {
            let key = composite(1);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", FORUM_DIGEST_PATH_V3)
                .with_body(digest_v3(&key, 5))
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/forum/digest")
                .expect(0)
                .create_async()
                .await;
            let mut updater = updater_over(&server, &key);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert_eq!(held(&updater), Some(pack_unread_counts(&[5])));
            legacy.assert_async().await;
        }

        #[tokio::test]
        async fn a_mark_binds_under_its_server_anchor_and_no_more_after_the_rotation() {
            let key = composite(1);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", FORUM_DIGEST_PATH_V3)
                .with_body(digest_v3(&key, 5))
                .create_async()
                .await;
            let mut updater = updater_over(&server, &key);
            // A digest of generation 3 taken under the anchor followed now;
            // the `/v3` copy is 2.
            updater.high_water = Floor::new(vec![1], 3);
            assert!(matches!(
                updater.refresh_once().await,
                RefreshOutcome::Rejected
            ));
            assert_eq!(held(&updater), None);

            // The same mark, taken under an older server anchor generation.
            updater.high_water = Floor::new(vec![0], 3);

            assert!(matches!(updater.refresh_once().await, RefreshOutcome::Ok));
            assert_eq!(held(&updater), Some(pack_unread_counts(&[5])));
            assert_eq!(updater.high_water, Floor::new(vec![1], 2));
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_digest_is_refused_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let mut server = mockito::Server::new_async().await;
            let served = server
                .mock("GET", FORUM_DIGEST_PATH_V3)
                .with_body(digest_v3(&key, 5))
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/forum/digest")
                .expect(0)
                .create_async()
                .await;
            let mut updater = updater_over(&server, &key);
            assert!(matches!(updater.refresh_once().await, RefreshOutcome::Ok));
            served.remove_async().await;
            let _withdrawn = server
                .mock("GET", FORUM_DIGEST_PATH_V3)
                .with_status(404)
                .create_async()
                .await;

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Rejected));
            assert_eq!(held(&updater), Some(pack_unread_counts(&[5])));
            legacy.assert_async().await;
        }

        #[tokio::test]
        async fn a_404_on_v3_reads_the_legacy_route() {
            let key = composite(1);
            let mut server = mockito::Server::new_async().await;
            let _v3 = server
                .mock("GET", FORUM_DIGEST_PATH_V3)
                .with_status(404)
                .create_async()
                .await;
            let legacy = server
                .mock("GET", "/v1/forum/digest")
                .with_body(signed_json(&[3], 1, now_unix() + 3600))
                .expect(1)
                .create_async()
                .await;
            let mut updater = updater_over(&server, &key);

            let outcome = updater.refresh_once().await;

            assert!(matches!(outcome, RefreshOutcome::Ok));
            assert_eq!(held(&updater), Some(pack_unread_counts(&[3])));
            legacy.assert_async().await;
        }

        #[tokio::test]
        async fn a_refused_v3_answer_takes_no_count_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let now = now_unix();
            let other_schema = serde_json::to_string(
                &warren_discovery_core::sign_notices_v3(
                    &NoticesV3 {
                        notices: Vec::new(),
                        generation: 2,
                        signed_at: now,
                        expires_at: now + 3600,
                    },
                    &[&key],
                )
                .expect("signed notices"),
            )
            .expect("an envelope");
            let changed = digest_v3(&key, 5).replace(
                &format!("\\\"counts_hex\\\":\\\"{}\\\"", pack_unread_counts(&[5])),
                &format!("\\\"counts_hex\\\":\\\"{}\\\"", pack_unread_counts(&[9])),
            );
            assert_ne!(changed, digest_v3(&key, 5), "the counts were changed");
            for (name, status, body) in [
                ("server error", 500, String::new()),
                ("no digest held", 503, String::new()),
                ("changed body", 200, changed),
                ("foreign signer", 200, digest_v3(&composite(9), 5)),
                ("other schema", 200, other_schema),
            ] {
                let mut server = mockito::Server::new_async().await;
                let _v3 = server
                    .mock("GET", FORUM_DIGEST_PATH_V3)
                    .with_status(status)
                    .with_body(body)
                    .create_async()
                    .await;
                let legacy = server
                    .mock("GET", "/v1/forum/digest")
                    .with_body(signed_json(&[3], 1, now + 3600))
                    .expect(0)
                    .create_async()
                    .await;
                let mut updater = updater_over(&server, &key);

                let outcome = updater.refresh_once().await;

                assert!(matches!(outcome, RefreshOutcome::Rejected), "{name}");
                assert_eq!(held(&updater), None, "{name}");
                legacy.assert_async().await;
            }
        }
    }
}

//! The signed multi-hop directory, fetched with the daemon's cadence instead
//! of once per dial.
//!
//! The desktop daemon refetches its signed lists only once they are an hour
//! old (`mullvad-daemon/src/warren_relay_list_updater.rs`, `UPDATE_INTERVAL`)
//! and serves the last good copy in between. The Android connect flow fetched
//! the directory on every dial, so an exit switch paid the round trip for a
//! blob the engine had verified seconds earlier. A fetched blob is verified
//! before it is remembered, as the daemon's `decide_outcome` verifies before
//! it hands a list to its cache: a blob the engine would reject at dial time
//! is never served back for an hour, and a rejected refetch falls back to
//! the last good copy the way a failed one does. The engine still verifies
//! the signature and the `expires_at` of every blob it dials with
//! (`tunnel::run_multi_hop_session`), so the cache decides only whether a
//! fetch is worth issuing.

use std::future::Future;

use parking_lot::Mutex;
use warren_api::{HttpTransport, WarrenApiClient};
use warren_product_env::followed::DocumentRead;

/// The daemon's `UPDATE_INTERVAL`: a copy older than this is refetched.
const STALE_AFTER_SECS: u64 = 60 * 60;

/// A copy is handed out only if it stays valid past the dial it feeds: the
/// engine rejects a directory once `now >= expires_at`, and the dial follows
/// the config build by at most a few seconds.
const EXPIRY_MARGIN_SECS: u64 = 60;

struct Entry {
    raw: String,
    expires_at: u64,
    fetched_at: u64,
}

/// Whether a copy expiring at `expires_at` stays valid past the dial it
/// feeds.
pub(crate) fn fresh_until(now_unix: u64, expires_at: u64) -> bool {
    now_unix.saturating_add(EXPIRY_MARGIN_SECS) < expires_at
}

impl Entry {
    fn valid_at(&self, now_unix: u64) -> bool {
        fresh_until(now_unix, self.expires_at)
    }

    /// Younger than the staleness bound. A clock that went backwards reads as
    /// stale, the daemon's own rule (`should_update` forces a refresh on a
    /// negative age), so a skewed device resyncs instead of trusting a copy
    /// whose age it cannot know.
    fn fresh_at(&self, now_unix: u64) -> bool {
        now_unix
            .checked_sub(self.fetched_at)
            .is_some_and(|age| age < STALE_AFTER_SECS)
            && self.valid_at(now_unix)
    }
}

/// Process-wide cache of the last good directory blob.
pub(crate) struct DirectoryCache {
    entry: Mutex<Option<Entry>>,
}

impl DirectoryCache {
    pub(crate) const fn new() -> Self {
        Self {
            entry: Mutex::new(None),
        }
    }

    /// The cached copy while it is younger than the staleness bound and
    /// stays valid past the dial it feeds.
    pub(crate) fn fresh(&self, now_unix: u64) -> Option<String> {
        self.entry
            .lock()
            .as_ref()
            .filter(|e| e.fresh_at(now_unix))
            .map(|e| e.raw.clone())
    }

    /// The cached copy as long as its signed validity holds, whatever its
    /// age: what a failed refetch falls back to, the way the daemon keeps
    /// serving its last good list through an outage.
    pub(crate) fn unexpired(&self, now_unix: u64) -> Option<String> {
        self.entry
            .lock()
            .as_ref()
            .filter(|e| e.valid_at(now_unix))
            .map(|e| e.raw.clone())
    }

    /// Records a fetched directory, keyed on the `expires_at` it carries.
    /// Returns false, and caches nothing, when that field cannot be read: the
    /// engine rejects such a blob at dial time, so remembering it would only
    /// repeat the rejection for an hour.
    pub(crate) fn store(&self, raw: &str, now_unix: u64) -> bool {
        let Some(expires_at) = expires_at_of(raw) else {
            return false;
        };
        *self.entry.lock() = Some(Entry {
            raw: raw.to_owned(),
            expires_at,
            fetched_at: now_unix,
        });
        true
    }

    /// The directory for a dial: the fresh copy, else one fetch that
    /// [`verify`] must accept, else the unexpired copy. `None` when nothing
    /// usable exists, which the caller turns into an empty blob (the connect
    /// flow fails closed on it).
    ///
    /// The verifier is a parameter so the cache stays host-testable without
    /// the pinned keys; the JNI passes the same verification the engine runs
    /// at dial time.
    pub(crate) async fn fetch_or_cached<T: HttpTransport>(
        &self,
        client: &WarrenApiClient<T>,
        now_unix: u64,
        verify: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if let Some(raw) = self.fresh(now_unix) {
            return Some(raw);
        }
        match client.fetch_multihop_directory().await {
            Ok(Some(raw)) => {
                if !verify(&raw) {
                    log::warn!(
                        "fetchMultihopDirectory: directory rejected; keeping the last good copy"
                    );
                    return self.unexpired(now_unix);
                }
                if !self.store(&raw, now_unix) {
                    log::warn!("multihop directory carries no readable expires_at; not cached");
                }
                Some(raw)
            }
            Ok(None) => {
                log::warn!("fetchMultihopDirectory: no directory published (404)");
                self.unexpired(now_unix)
            }
            Err(e) => {
                log::warn!("fetchMultihopDirectory: fetch failed: {e}");
                self.unexpired(now_unix)
            }
        }
    }

    /// [`Self::fetch_or_cached`], reading the `/v3` directory first with
    /// `read_v3`, the shared read under the followed server and root anchors
    /// (`crate::v3_reads::read_multihop_directory`): `/v2` is read only on a
    /// `404` from a route no verified `/v3` directory was taken from yet. Any
    /// other `/v3` outcome (a refused copy, a server error, a `404` on a route
    /// a copy was taken from, no answer) keeps the unexpired copy and never
    /// reads `/v2`. `read_v3` is awaited only when the fresh copy does not
    /// serve. A `/v3` copy it took already passed the dial's check inside its
    /// verification, before its route was marked, and is stored as it is;
    /// `verify` is the check of a `/v2` copy. `on_v3_read` runs when a `/v3`
    /// copy is taken: the stack signs under its composite server anchor.
    pub(crate) async fn fetch_or_cached_preferring_v3<T: HttpTransport>(
        &self,
        client: &WarrenApiClient<T>,
        now_unix: u64,
        verify: impl Fn(&str) -> bool,
        read_v3: impl Future<Output = DocumentRead<String>>,
        on_v3_read: impl FnOnce(),
    ) -> Option<String> {
        if let Some(raw) = self.fresh(now_unix) {
            return Some(raw);
        }
        match read_v3.await {
            DocumentRead::Verified(raw) => {
                self.store(&raw, now_unix);
                on_v3_read();
                Some(raw)
            }
            DocumentRead::Legacy => {
                log::info!("fetchMultihopDirectory: no v3 directory served; reading v2");
                self.fetch_or_cached(client, now_unix, verify).await
            }
            DocumentRead::Refused { .. } => {
                log::warn!(
                    "fetchMultihopDirectory: v3 directory refused; keeping the last good copy"
                );
                self.unexpired(now_unix)
            }
            DocumentRead::Unanswered => {
                log::warn!("fetchMultihopDirectory: v3 fetch failed; keeping the last good copy");
                self.unexpired(now_unix)
            }
        }
    }
}

/// The signed `expires_at` of a verified directory blob: the cache only
/// needs the validity window, and the caller's verifier has already checked
/// the signature that covers it. A `/v3` envelope carries the directory as
/// its signed `body` text.
fn expires_at_of(raw: &str) -> Option<u64> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let document = match value.get("body").and_then(serde_json::Value::as_str) {
        Some(body) => serde_json::from_str(body).ok()?,
        None => value,
    };
    document.get("expires_at")?.as_u64()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use parking_lot::Mutex;
    use warren_api::WarrenApiClient;
    use warren_api::transport::{HttpRequest, HttpResponse, HttpTransport, TransportError};
    use warren_discovery_core::DirectoryTrustV3;
    use warren_identity::WarrenIdentity;
    use warren_product_env::Anchor;
    use warren_product_env::followed::test_helpers::{
        MemoryStore, floor_text, follower_trusting, follower_trusting_kept,
    };
    use warren_product_env::followed::{AnchorFollower, AnchorStore};

    use super::DirectoryCache;

    const NOW: u64 = 1_700_000_000;

    enum Answer {
        Body(String),
        NotFound,
        Status(u16),
        Down,
    }

    struct State {
        calls: AtomicUsize,
        v3_calls: AtomicUsize,
        answer: Mutex<Answer>,
        v3_answer: Mutex<Answer>,
    }

    /// The HTTP boundary, counted: the cache is only right if the count is.
    #[derive(Clone)]
    struct CountingTransport(Arc<State>);

    impl CountingTransport {
        fn answering(body: String) -> Self {
            Self(Arc::new(State {
                calls: AtomicUsize::new(0),
                v3_calls: AtomicUsize::new(0),
                answer: Mutex::new(Answer::Body(body)),
                v3_answer: Mutex::new(Answer::NotFound),
            }))
        }

        /// The requests to the `/v1` or `/v2` routes.
        fn calls(&self) -> usize {
            self.0.calls.load(Ordering::SeqCst)
        }

        fn v3_calls(&self) -> usize {
            self.0.v3_calls.load(Ordering::SeqCst)
        }

        fn set(&self, answer: Answer) {
            *self.0.answer.lock() = answer;
        }

        fn set_v3(&self, answer: Answer) {
            *self.0.v3_answer.lock() = answer;
        }
    }

    impl HttpTransport for CountingTransport {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            // The anchors never rotated.
            if request.url.contains("/v3/anchors/") {
                return Ok(HttpResponse::new(404, Vec::new()));
            }
            let answer = if request.url.ends_with("/v3/multihop/directory") {
                self.0.v3_calls.fetch_add(1, Ordering::SeqCst);
                &self.0.v3_answer
            } else {
                // Either route: the SDK asks for the dual-stack one and falls
                // back to the frozen one, and this cache is indifferent to
                // which answered.
                assert!(
                    request.url.ends_with("/v1/multihop/directory")
                        || request.url.ends_with("/v2/multihop/directory"),
                    "{}",
                    request.url
                );
                self.0.calls.fetch_add(1, Ordering::SeqCst);
                &self.0.answer
            };
            match &*answer.lock() {
                Answer::Body(body) => Ok(HttpResponse::new(200, body.as_bytes().to_vec())),
                Answer::NotFound => Ok(HttpResponse::new(404, Vec::new())),
                Answer::Status(status) => Ok(HttpResponse::new(*status, Vec::new())),
                // An `Io` failure, the class a request dying in its timeout
                // reports; a `Connect` one would make the SDK retry the other
                // hosts and the no-SNI path, which is its own contract.
                Answer::Down => Err(TransportError::Io("request timed out".to_owned())),
            }
        }
    }

    fn directory(expires_at: u64) -> String {
        format!(
            r#"{{"version":2,"nodes":[],"generation":1,"signed_at":{NOW},"expires_at":{expires_at}}}"#
        )
    }

    /// The verifier of every test that is not about verification.
    fn accept(_raw: &str) -> bool {
        true
    }

    fn client(transport: &CountingTransport) -> WarrenApiClient<CountingTransport> {
        WarrenApiClient::new(
            "https://api.example.test",
            WarrenIdentity::from_seed(&[0x11; 32]),
            transport.clone(),
        )
    }

    #[tokio::test]
    async fn a_second_dial_within_the_hour_reuses_the_directory() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let first = cache.fetch_or_cached(&client, NOW, accept).await;
        let second = cache.fetch_or_cached(&client, NOW + 3599, accept).await;

        assert_eq!(
            transport.calls(),
            1,
            "one fetch per hour, as the daemon does"
        );
        assert_eq!(first, second);
        assert!(first.is_some());
    }

    #[tokio::test]
    async fn an_hour_old_directory_is_refetched() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        cache.fetch_or_cached(&client, NOW, accept).await;
        cache.fetch_or_cached(&client, NOW + 3600, accept).await;

        assert_eq!(
            transport.calls(),
            2,
            "the daemon's staleness bound is one hour"
        );
    }

    #[tokio::test]
    async fn a_directory_about_to_expire_is_refetched() {
        // Fresh by age, but the engine would reject it by the time the dial
        // happens: the signed validity is the key, not the fetch time.
        let transport = CountingTransport::answering(directory(NOW + 30));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        cache.fetch_or_cached(&client, NOW, accept).await;
        cache.fetch_or_cached(&client, NOW + 1, accept).await;

        assert_eq!(transport.calls(), 2);
    }

    #[tokio::test]
    async fn a_failed_refetch_falls_back_to_the_unexpired_copy() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();
        let first = cache.fetch_or_cached(&client, NOW, accept).await;

        transport.set(Answer::Down);
        let later = cache.fetch_or_cached(&client, NOW + 3600, accept).await;

        assert_eq!(transport.calls(), 2, "the refetch was attempted");
        assert_eq!(
            later, first,
            "the last good copy is served through the outage"
        );
    }

    #[tokio::test]
    async fn a_missing_directory_keeps_the_unexpired_copy() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();
        let first = cache.fetch_or_cached(&client, NOW, accept).await;

        transport.set(Answer::NotFound);
        let later = cache.fetch_or_cached(&client, NOW + 3600, accept).await;

        assert_eq!(later, first);
    }

    #[tokio::test]
    async fn a_failed_refetch_of_an_expired_copy_yields_nothing() {
        let transport = CountingTransport::answering(directory(NOW + 3700));
        let client = client(&transport);
        let cache = DirectoryCache::new();
        cache.fetch_or_cached(&client, NOW, accept).await;

        transport.set(Answer::Down);
        let later = cache.fetch_or_cached(&client, NOW + 3700, accept).await;

        assert_eq!(
            later, None,
            "an expired copy would only be rejected at dial time"
        );
    }

    #[tokio::test]
    async fn a_blob_without_expiry_is_handed_out_but_not_cached() {
        let transport = CountingTransport::answering("{}".to_owned());
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let first = cache.fetch_or_cached(&client, NOW, accept).await;
        cache.fetch_or_cached(&client, NOW + 1, accept).await;

        assert_eq!(
            first.as_deref(),
            Some("{}"),
            "the engine decides what to make of it"
        );
        assert_eq!(
            transport.calls(),
            2,
            "nothing without a validity window is remembered"
        );
    }

    #[tokio::test]
    async fn a_rejected_directory_is_not_cached_and_the_last_good_copy_is_served() {
        // The daemon's `decide_outcome`: a list that fails verification never
        // reaches the cache, and the updater keeps serving the last good one.
        // Caching the rejected blob would repeat the engine's dial-time
        // rejection for an hour after the server was fixed.
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();
        let good = cache.fetch_or_cached(&client, NOW, accept).await;

        transport.set(Answer::Body(
            r#"{"forged":true,"expires_at":9999999999}"#.to_owned(),
        ));
        let rejects = |raw: &str| !raw.contains("forged");
        let later = cache.fetch_or_cached(&client, NOW + 3600, rejects).await;
        cache.fetch_or_cached(&client, NOW + 3601, rejects).await;

        assert_eq!(
            later, good,
            "the last good copy is served, never the rejected one"
        );
        assert_eq!(
            transport.calls(),
            3,
            "the rejected blob is not remembered, so the next dial fetches again"
        );
    }

    #[tokio::test]
    async fn a_rejected_directory_with_no_good_copy_yields_nothing() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let first = cache.fetch_or_cached(&client, NOW, |_| false).await;

        assert_eq!(
            first, None,
            "a blob the engine would reject is not handed out"
        );
    }

    /// The `/v3` copy of the fixture fleet, signed under its composite
    /// anchors: the cache reads its validity from the signed body text.
    fn envelope(expires_at: u64) -> String {
        warren_app_routes::node_identity::fixture::Fleet::new().v3(None, NOW, expires_at)
    }

    /// Fresh followers of the fixture fleet's server and root anchors: no
    /// `/v3` route seen yet. With `forged`, they hold each other's anchor,
    /// so no copy of the fleet verifies under them.
    fn followers(forged: bool) -> (&'static AnchorFollower, &'static AnchorFollower) {
        let DirectoryTrustV3 { server, root } =
            warren_app_routes::node_identity::fixture::Fleet::new().trust();
        let (server, root) = if forged {
            (root, server)
        } else {
            (server, root)
        };
        (
            follower_trusting(Anchor::ServerKey, &server, None),
            follower_trusting(Anchor::MultihopRoot, &root, None),
        )
    }

    /// One dial's directory, `/v3` read under `followers` on `transport`.
    async fn dial(
        cache: &DirectoryCache,
        transport: &CountingTransport,
        followers: (&'static AnchorFollower, &'static AnchorFollower),
        now: u64,
        on_v3_read: impl FnOnce(),
    ) -> Option<String> {
        dial_checked(cache, transport, followers, now, accept, accept, on_v3_read).await
    }

    /// [`dial`], with `dial_accepts` the dial's check of a `/v3` copy and
    /// `verify` the check of a `/v2` one.
    async fn dial_checked(
        cache: &DirectoryCache,
        transport: &CountingTransport,
        followers: (&'static AnchorFollower, &'static AnchorFollower),
        now: u64,
        dial_accepts: impl Fn(&str) -> bool,
        verify: impl Fn(&str) -> bool,
        on_v3_read: impl FnOnce(),
    ) -> Option<String> {
        let read_v3 = crate::v3_reads::read_multihop_directory(
            followers,
            transport,
            "https://api.example.test",
            now,
            dial_accepts,
        );
        cache
            .fetch_or_cached_preferring_v3(&client(transport), now, verify, read_v3, on_v3_read)
            .await
    }

    #[tokio::test]
    async fn a_v3_copy_the_dial_check_refuses_is_refused_and_sets_no_mark() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let cache = DirectoryCache::new();
        let followers = followers(false);

        let read = dial_checked(&cache, &transport, followers, NOW, |_| false, accept, no_v3).await;

        assert_eq!(read, None, "a copy the dial would refuse is not handed out");
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
        assert!(
            !followers.0.has_seen("/v3/multihop/directory"),
            "the dial's check runs inside the read, before the route is marked"
        );
    }

    #[tokio::test]
    async fn a_v3_copy_the_read_took_is_stored_with_no_second_check() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let served = envelope(NOW + 6 * 3600);
        transport.set_v3(Answer::Body(served.clone()));
        let cache = DirectoryCache::new();

        let read = dial_checked(
            &cache,
            &transport,
            followers(false),
            NOW,
            accept,
            |_| panic!("a /v3 copy the read took is checked a second time"),
            || {},
        )
        .await;

        assert_eq!(read, Some(served));
    }

    #[tokio::test]
    async fn a_rolled_back_v3_directory_is_refused_and_sets_no_mark() {
        // The fixture fleet signs generation 9; this process already took
        // generation 10 from the route.
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let cache = DirectoryCache::new();
        let DirectoryTrustV3 { server, root } =
            warren_app_routes::node_identity::fixture::Fleet::new().trust();
        let (seen, floors) = (MemoryStore::default(), MemoryStore::default());
        let followers = (
            follower_trusting_kept(
                Anchor::ServerKey,
                &server,
                Some(Box::new(seen.clone())),
                Some(Box::new(floors.clone())),
            ),
            follower_trusting(Anchor::MultihopRoot, &root, None),
        );
        // Taken under the anchors the followers hold now.
        floors.save(&floor_text(
            "/v3/multihop/directory",
            &[followers.0.generation(), followers.1.generation()],
            10,
        ));

        let read = dial(&cache, &transport, followers, NOW, no_v3).await;

        assert_eq!(read, None, "an older directory than one taken is refused");
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
        assert_eq!(seen.routes(), None, "a rolled-back copy marks nothing");
        assert_eq!(
            floors
                .floors()
                .and_then(|f| f.get("/v3/multihop/directory").copied()),
            Some(10),
            "the floor stays where it was"
        );
    }

    #[tokio::test]
    async fn a_build_with_composite_anchors_reads_and_keeps_the_v3_directory() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let served = envelope(NOW + 6 * 3600);
        transport.set_v3(Answer::Body(served.clone()));
        let cache = DirectoryCache::new();
        let followers = followers(false);

        let learned = std::cell::Cell::new(0);
        let first = dial(&cache, &transport, followers, NOW, || {
            learned.set(learned.get() + 1);
        })
        .await;
        let second = dial(&cache, &transport, followers, NOW + 3599, || unreachable!()).await;

        assert_eq!(first, Some(served));
        assert_eq!(second, first, "the envelope's signed expiry keys the cache");
        assert_eq!((transport.v3_calls(), transport.calls()), (1, 0));
        assert_eq!(
            learned.get(),
            1,
            "the stack shows its composite anchor once"
        );
    }

    /// The callback of a fetch that must not take a `/v3` copy.
    fn no_v3() {
        panic!("no /v3 copy was taken");
    }

    #[tokio::test]
    async fn a_404_before_any_verified_v3_directory_falls_back_to_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let cache = DirectoryCache::new();

        let missing = dial(&cache, &transport, followers(false), NOW, no_v3).await;

        assert_eq!(missing, Some(directory(NOW + 6 * 3600)));
        assert_eq!((transport.v3_calls(), transport.calls()), (1, 1));
    }

    #[tokio::test]
    async fn a_forged_v3_directory_is_refused_and_never_reads_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let cache = DirectoryCache::new();

        let read = dial(&cache, &transport, followers(true), NOW, no_v3).await;

        assert_eq!(read, None, "no good copy is held, and /v2 is not read");
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn a_404_after_a_verified_v3_directory_is_refused_and_never_reads_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let cache = DirectoryCache::new();
        let followers = followers(false);
        let first = dial(&cache, &transport, followers, NOW, || {}).await;

        transport.set_v3(Answer::NotFound);
        let later = dial(&cache, &transport, followers, NOW + 3600, no_v3).await;

        assert_eq!(later, first, "the last good copy is kept");
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn a_server_error_on_v3_is_refused_and_never_reads_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Status(500));
        let cache = DirectoryCache::new();

        let read = dial(&cache, &transport, followers(false), NOW, no_v3).await;

        assert_eq!(read, None);
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
    }

    #[tokio::test]
    async fn an_expired_v3_directory_is_refused_and_never_reads_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 30)));
        let cache = DirectoryCache::new();
        let followers = followers(false);

        let read = dial(&cache, &transport, followers, NOW, no_v3).await;

        assert_eq!(read, None);
        assert_eq!(transport.calls(), 0, "/v2 is read on a 404 alone");
        assert!(
            !followers.0.has_seen("/v3/multihop/directory"),
            "a refused copy marks nothing"
        );
    }

    #[tokio::test]
    async fn an_unreachable_api_costs_one_request_and_serves_the_unexpired_copy() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let cache = DirectoryCache::new();
        let followers = followers(false);
        let first = dial(&cache, &transport, followers, NOW, || {}).await;

        transport.set_v3(Answer::Down);
        let later = dial(&cache, &transport, followers, NOW + 3600, no_v3).await;

        assert_eq!(
            later, first,
            "the last good copy is served through the outage"
        );
        assert_eq!(
            transport.calls(),
            0,
            "the /v2 route of the same host is not asked to time out again"
        );
    }

    #[tokio::test]
    async fn a_clock_that_went_backwards_refetches() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        cache.fetch_or_cached(&client, NOW, accept).await;
        cache.fetch_or_cached(&client, NOW - 10, accept).await;

        assert_eq!(
            transport.calls(),
            2,
            "an unknowable age is stale, as for the daemon"
        );
    }
}

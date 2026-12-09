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

use parking_lot::Mutex;
use warren_api::{ClientError, HttpTransport, WarrenApiClient};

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
fn fresh_until(now_unix: u64, expires_at: u64) -> bool {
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

    /// [`Self::fetch_or_cached`], reading the `/v3` directory first: the build
    /// holds composite anchors, so the copy signed under them is preferred.
    /// While both routes are served, a `/v3` that is missing, unreachable or
    /// refused by [`verify`] costs one request and the dial proceeds on the
    /// `/v2` copy, the same fallback the daemon and the exit apply.
    /// `on_v3_read` runs when a `/v3` copy is taken: the stack signs under
    /// its composite server anchor.
    pub(crate) async fn fetch_or_cached_preferring_v3<T: HttpTransport>(
        &self,
        client: &WarrenApiClient<T>,
        now_unix: u64,
        verify: impl Fn(&str) -> bool,
        on_v3_read: impl FnOnce(),
    ) -> Option<String> {
        if let Some(raw) = self.fresh(now_unix) {
            return Some(raw);
        }
        match client.fetch_multihop_directory_v3().await {
            // An expired copy would only be refused at dial time, so a stack
            // whose `/v3` signing stalled is read on `/v2` like a refused one.
            Ok(Some(raw))
                if verify(&raw)
                    && expires_at_of(&raw)
                        .is_some_and(|expires_at| fresh_until(now_unix, expires_at)) =>
            {
                self.store(&raw, now_unix);
                on_v3_read();
                return Some(raw);
            }
            Ok(Some(_)) => log::warn!("fetchMultihopDirectory: v3 directory rejected; reading v2"),
            Ok(None) => log::info!("fetchMultihopDirectory: no v3 directory served; reading v2"),
            // Both routes are on the same host: an unreachable one would cost
            // the connect a second timeout on `/v2`.
            Err(e @ (ClientError::Transport(_) | ClientError::AllHostsBlocked)) => {
                log::warn!("fetchMultihopDirectory: fetch failed: {e}");
                return self.unexpired(now_unix);
            }
            Err(e) => log::warn!("fetchMultihopDirectory: v3 fetch failed: {e}; reading v2"),
        }
        self.fetch_or_cached(client, now_unix, verify).await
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
    use warren_identity::WarrenIdentity;

    use super::DirectoryCache;

    const NOW: u64 = 1_700_000_000;

    enum Answer {
        Body(String),
        NotFound,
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

    /// A `/v3` envelope around a directory: the cache reads its validity
    /// from the signed body text.
    fn envelope(expires_at: u64) -> String {
        serde_json::json!({
            "schema": "warren/multihop-directory/v3",
            "body": directory(expires_at),
            "signatures": [],
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_build_with_composite_anchors_reads_and_keeps_the_v3_directory() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let learned = std::cell::Cell::new(0);
        let first = cache
            .fetch_or_cached_preferring_v3(&client, NOW, accept, || learned.set(learned.get() + 1))
            .await;
        let second = cache
            .fetch_or_cached_preferring_v3(&client, NOW + 3599, accept, || unreachable!())
            .await;

        assert_eq!(first, Some(envelope(NOW + 6 * 3600)));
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
    async fn a_missing_or_refused_v3_directory_falls_back_to_v2() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let missing = cache
            .fetch_or_cached_preferring_v3(&client, NOW, accept, no_v3)
            .await;
        assert_eq!(missing, Some(directory(NOW + 6 * 3600)));

        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let refuses_v3 = |raw: &str| !raw.contains("\"schema\"");
        let refused = cache
            .fetch_or_cached_preferring_v3(&client, NOW + 3600, refuses_v3, no_v3)
            .await;

        assert_eq!(refused, Some(directory(NOW + 6 * 3600)));
        assert_eq!((transport.v3_calls(), transport.calls()), (2, 2));
    }

    #[tokio::test]
    async fn an_expired_v3_directory_falls_back_to_a_fresh_v2_one() {
        // A stack whose `/v3` signing stalled still serves a valid `/v2`.
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 30)));
        let client = client(&transport);
        let cache = DirectoryCache::new();

        let read = cache
            .fetch_or_cached_preferring_v3(&client, NOW, accept, no_v3)
            .await;

        assert_eq!(read, Some(directory(NOW + 6 * 3600)));
        assert_eq!((transport.v3_calls(), transport.calls()), (1, 1));
    }

    #[tokio::test]
    async fn an_unreachable_api_costs_one_request_and_serves_the_unexpired_copy() {
        let transport = CountingTransport::answering(directory(NOW + 6 * 3600));
        transport.set_v3(Answer::Body(envelope(NOW + 6 * 3600)));
        let client = client(&transport);
        let cache = DirectoryCache::new();
        let first = cache
            .fetch_or_cached_preferring_v3(&client, NOW, accept, || {})
            .await;

        transport.set_v3(Answer::Down);
        let later = cache
            .fetch_or_cached_preferring_v3(&client, NOW + 3600, accept, no_v3)
            .await;

        assert_eq!(
            later, first,
            "the last good copy is served through the outage"
        );
        assert_eq!(
            (transport.v3_calls(), transport.calls()),
            (2, 0),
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

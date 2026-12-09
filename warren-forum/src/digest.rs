//! The broadcast forum activity digest (`GET /v3/forum/digest`, and
//! `GET /v1/forum/digest` when `/v3` answers 404): the daemon's
//! `warren_forum_digest_updater` with the loop left to the platform.
//!
//! The document is one anonymous array of unread counts, identical for every
//! client, so fetching it says nothing about the user: it carries no account,
//! and the cadence cannot be tied to one. The slot that turns the array into
//! a badge is known only to the platform layer, which holds it beside the forum
//! handle, so the counts are handed over verbatim and indexed there.
//!
//! What this module owns is everything that decides whether a fetched
//! document may become a badge: the signature against the pinned server key,
//! the anti-rollback high-water mark on `generation`, and the freshness that
//! is re-applied on every read so an envelope whose expiry passes while
//! nothing changes drops the badge by itself. No on-disk cache, and nothing
//! surfaced unless it verified.

use std::future::Future;

use warren_discovery_core::{
    FORUM_DIGEST_PATH_V3, ForumDigestError, VerifiedForumDigest, verify_forum_digest_any,
    verify_forum_digest_v3,
};
use warren_product_env::UnprovisionedAnchor;
use warren_product_env::followed::{AnchorFollower, Answer, DocumentRead, read_document};

/// What one read brought back.
pub enum Fetched {
    /// The `/v3` digest, verified under the server anchor followed.
    Verified(VerifiedForumDigest),
    /// A `/v3` answer that is refused: the legacy route is not read.
    Refused,
    /// `304`: the held document is current.
    NotModified,
    /// `200`: a fresh body; `etag` is the response validator when the server
    /// sent one.
    Body { body: String, etag: Option<String> },
    /// Any other status.
    Status(u16),
    /// The request never got an HTTP answer.
    Transport,
}

/// One read of the digest: `/v3` under `follower` through the platform's
/// `get`, and the platform's conditional GET of the legacy route, `legacy`,
/// only when `/v3` answered `404` and no verified digest was ever taken from
/// it. A `/v3` digest lapsed at `now_unix`, or older than the
/// `highest_generation` the caller's state holds
/// ([`DigestState::highest_generation`]), is refused inside its verification,
/// so it never marks its route and the state never refuses a `/v3` digest
/// this read took.
pub async fn read<G, F, L, LF>(
    follower: Option<&AnchorFollower>,
    get: &G,
    legacy: L,
    now_unix: u64,
    highest_generation: u64,
) -> Fetched
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
    L: FnOnce() -> LF,
    LF: Future<Output = Fetched>,
{
    let refused = |digest: &VerifiedForumDigest| {
        digest.is_expired(now_unix) || digest.generation < highest_generation
    };
    match read_document(
        follower,
        get,
        FORUM_DIGEST_PATH_V3,
        verify_forum_digest_v3,
        refused,
        |digest: &VerifiedForumDigest| digest.generation,
    )
    .await
    {
        DocumentRead::Verified(verified) => Fetched::Verified(verified),
        DocumentRead::Refused { .. } => Fetched::Refused,
        DocumentRead::Unanswered => Fetched::Transport,
        DocumentRead::Legacy => legacy().await,
    }
}

/// Outcome of one refresh; what the platform cadence reads. The tokens are the
/// FFI contract of [`envelope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// A fresh document verified and is held.
    Ok,
    /// The server confirmed the held document is current.
    NotModified,
    /// Reached the server but did not accept the answer.
    Rejected,
    /// Never reached the server: the caller retries early.
    Transport,
}

impl Refresh {
    fn token(self) -> &'static str {
        match self {
            Refresh::Ok => "ok",
            Refresh::NotModified => "not-modified",
            Refresh::Rejected => "rejected",
            Refresh::Transport => "transport",
        }
    }
}

/// The verified document held in memory, plus the two facts that guard it.
pub struct DigestState {
    etag: Option<String>,
    /// Highest generation ever accepted (anti-rollback high-water mark).
    highest_generation: u64,
    last: Option<VerifiedForumDigest>,
}

impl Default for DigestState {
    fn default() -> Self {
        Self::new()
    }
}

impl DigestState {
    /// `const` because both mobile FFI crates hold one in a `static`: the
    /// verified document is process state, never per-call.
    pub const fn new() -> Self {
        Self {
            etag: None,
            highest_generation: 0,
            last: None,
        }
    }

    /// The validator of the held document, for the next conditional GET.
    pub fn etag(&self) -> Option<String> {
        self.etag.clone()
    }

    /// The highest generation held, for the `/v3` read to refuse an older
    /// digest inside its verification ([`read`]).
    #[must_use]
    pub const fn highest_generation(&self) -> u64 {
        self.highest_generation
    }

    /// Applies one fetch: a body is verified against `pins` and refused when
    /// it would move the generation backwards (a replayed older document could
    /// put back a badge the reader has already cleared); a 304 or a failure
    /// leaves the held document as it is, freshness deciding whether it still
    /// shows.
    pub fn accept(&mut self, fetched: Fetched, pins: &[&str]) -> Refresh {
        match fetched {
            Fetched::NotModified => Refresh::NotModified,
            Fetched::Transport => Refresh::Transport,
            Fetched::Refused => Refresh::Rejected,
            Fetched::Status(status) => {
                log::debug!("forumDigest: endpoint returned {status}");
                Refresh::Rejected
            }
            Fetched::Verified(verified) => self.hold(verified, None),
            Fetched::Body { body, etag } => match verify_forum_digest_any(&body, pins) {
                Ok(verified) => self.hold(verified, etag),
                Err(e) => {
                    // Never fall back to the body: a badge is an invitation to
                    // click, which is exactly what the signature exists to stop
                    // anyone else raising.
                    log::error!("forumDigest: verification failed: {}", describe(&e));
                    Refresh::Rejected
                }
            },
        }
    }

    /// [`Self::accept`] under the server keys the build pins, or none: a
    /// `/v3` document verified under the anchor followed needs no pin, and a
    /// legacy body is refused when no key is pinned, never verified against an
    /// empty set, which would read as trust on first use.
    pub fn accept_pinned(
        &mut self,
        fetched: Fetched,
        pins: Result<&[&str], UnprovisionedAnchor>,
    ) -> Refresh {
        match (pins, fetched) {
            (Ok(pins), fetched) => self.accept(fetched, pins),
            (Err(unprovisioned), Fetched::Body { .. }) => {
                log::error!("forumDigest: refused, {unprovisioned}");
                Refresh::Rejected
            }
            (Err(_), fetched) => self.accept(fetched, &[]),
        }
    }

    /// Holds `verified`, with the validator it came with, unless it would move
    /// the generation backwards.
    fn hold(&mut self, verified: VerifiedForumDigest, etag: Option<String>) -> Refresh {
        if verified.generation < self.highest_generation {
            log::warn!(
                "forumDigest: generation went backwards ({} < {}); ignoring",
                verified.generation,
                self.highest_generation
            );
            return Refresh::Rejected;
        }
        self.highest_generation = verified.generation;
        // A server that stops sending a validator must not erase the last
        // known one.
        if etag.is_some() {
            self.etag = etag;
        }
        self.last = Some(verified);
        Refresh::Ok
    }

    /// The counts while the held document is fresh at `now`, `None`
    /// otherwise: a server that stops answering must let the badge lapse.
    pub fn counts(&self, now_unix: u64) -> Option<String> {
        self.last
            .as_ref()
            .filter(|verified| !verified.is_expired(now_unix))
            .map(|verified| verified.counts_hex().to_owned())
    }
}

/// The FFI envelope: `{"counts":"03f","fetch":"ok"}`, `counts` null while no
/// fresh document is held. The platform indexes its slot into `counts` and
/// sizes its next delay on `fetch`.
pub fn envelope(counts: Option<&str>, refresh: Refresh) -> String {
    let counts = counts.map_or("null".to_owned(), |c| format!("\"{c}\""));
    format!(r#"{{"counts":{counts},"fetch":"{}"}}"#, refresh.token())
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
    use warren_discovery_core::{pack_unread_counts, sign_forum_digest};
    use warren_identity::ed25519_dalek::SigningKey;

    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn server_key() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn pin() -> String {
        hex::encode(server_key().verifying_key().as_bytes())
    }

    fn signed_json(counts: &[u32], generation: u64, expires_at: u64) -> String {
        signed_by(&server_key(), counts, generation, expires_at)
    }

    fn signed_by(key: &SigningKey, counts: &[u32], generation: u64, expires_at: u64) -> String {
        let signed =
            sign_forum_digest(pack_unread_counts(counts), key, generation, NOW, expires_at);
        serde_json::to_string(&signed).expect("serialize")
    }

    fn body(json: String) -> Fetched {
        Fetched::Body {
            body: json,
            etag: Some("\"v1\"".to_owned()),
        }
    }

    #[test]
    fn a_verified_document_is_handed_over_verbatim_for_the_platform_to_index() {
        let mut state = DigestState::new();
        let pin = pin();

        let refresh = state.accept(body(signed_json(&[0, 3, 15], 4, NOW + 3600)), &[&pin]);

        assert_eq!(refresh, Refresh::Ok);
        assert_eq!(state.counts(NOW).as_deref(), Some("03f"));
        assert_eq!(state.etag().as_deref(), Some("\"v1\""));
    }

    #[test]
    fn an_expired_document_yields_nothing_so_the_badge_drops() {
        let mut state = DigestState::new();
        let pin = pin();
        state.accept(body(signed_json(&[9], 1, NOW + 60)), &[&pin]);
        assert_eq!(state.counts(NOW).as_deref(), Some("9"));

        // Nothing changed on the server and nothing was fetched: the expiry
        // alone must take the badge down.
        assert_eq!(state.counts(NOW + 60), None);
    }

    #[test]
    fn nothing_is_held_before_a_document_has_ever_verified() {
        let state = DigestState::new();
        assert_eq!(state.counts(NOW), None);
        assert_eq!(state.etag(), None);
    }

    #[test]
    fn a_document_signed_by_another_key_never_becomes_a_badge() {
        let mut state = DigestState::new();
        let pin = pin();
        let other = SigningKey::from_bytes(&[0x55; 32]);

        let refresh = state.accept(body(signed_by(&other, &[9], 1, NOW + 3600)), &[&pin]);

        assert_eq!(refresh, Refresh::Rejected);
        assert_eq!(
            state.counts(NOW),
            None,
            "anything able to answer for the API host could otherwise raise a badge that lures a click"
        );
    }

    #[test]
    fn an_older_generation_is_ignored_and_the_newer_document_kept() {
        let mut state = DigestState::new();
        let pin = pin();
        state.accept(body(signed_json(&[0], 7, NOW + 3600)), &[&pin]);

        let refresh = state.accept(body(signed_json(&[9], 6, NOW + 3600)), &[&pin]);

        assert_eq!(refresh, Refresh::Rejected);
        assert_eq!(
            state.counts(NOW).as_deref(),
            Some("0"),
            "a replayed older document could put back a badge the reader has already cleared"
        );
    }

    #[test]
    fn a_not_modified_and_a_failed_fetch_keep_the_held_document() {
        let mut state = DigestState::new();
        let pin = pin();
        state.accept(body(signed_json(&[2], 1, NOW + 3600)), &[&pin]);

        assert_eq!(
            state.accept(Fetched::NotModified, &[&pin]),
            Refresh::NotModified
        );
        assert_eq!(
            state.accept(Fetched::Transport, &[&pin]),
            Refresh::Transport
        );
        assert_eq!(
            state.accept(Fetched::Status(503), &[&pin]),
            Refresh::Rejected
        );
        assert_eq!(state.counts(NOW).as_deref(), Some("2"));
    }

    #[test]
    fn a_body_without_a_validator_keeps_the_last_known_one() {
        let mut state = DigestState::new();
        let pin = pin();
        state.accept(body(signed_json(&[1], 1, NOW + 3600)), &[&pin]);

        state.accept(
            Fetched::Body {
                body: signed_json(&[2], 2, NOW + 3600),
                etag: None,
            },
            &[&pin],
        );

        assert_eq!(state.etag().as_deref(), Some("\"v1\""));
        assert_eq!(state.counts(NOW).as_deref(), Some("2"));
    }

    #[test]
    fn the_envelope_carries_the_counts_or_null_and_the_fetch_class() {
        assert_eq!(
            envelope(Some("03f"), Refresh::Ok),
            r#"{"counts":"03f","fetch":"ok"}"#
        );
        assert_eq!(
            envelope(None, Refresh::Transport),
            r#"{"counts":null,"fetch":"transport"}"#
        );
        assert_eq!(
            envelope(Some("0"), Refresh::NotModified),
            r#"{"counts":"0","fetch":"not-modified"}"#
        );
        assert_eq!(
            envelope(None, Refresh::Rejected),
            r#"{"counts":null,"fetch":"rejected"}"#
        );
    }

    mod v3 {
        use std::cell::Cell;
        use std::collections::HashMap;

        use warren_discovery_core::suite_types::SigningKey as AnchorKey;
        use warren_discovery_core::{
            ForumDigestV3, NoticesV3, sign_forum_digest_v3, sign_notices_v3,
        };
        use warren_product_env::followed::test_helpers::{composite, follower};

        use super::*;

        fn digest_v3(key: &AnchorKey, counts_hex: &str) -> String {
            let signed = sign_forum_digest_v3(
                &ForumDigestV3 {
                    counts_hex: counts_hex.to_owned(),
                    generation: 3,
                    signed_at: NOW,
                    expires_at: NOW + 3600,
                },
                &[key],
            )
            .expect("signed digest");
            serde_json::to_string(&signed).expect("an envelope")
        }

        /// One read over an API answering `v3` on the `/v3` route, `404` on
        /// any other path, and the legacy digest when the legacy route is read;
        /// with whether it was.
        async fn read_with(key: &AnchorKey, v3: (u16, String)) -> (Fetched, bool) {
            read_under(follower(key, None), v3).await
        }

        /// [`read_with`] under `follower`, which a test reuses across reads.
        async fn read_under(follower: &AnchorFollower, v3: (u16, String)) -> (Fetched, bool) {
            read_holding(follower, v3, 0).await
        }

        /// [`read_under`] by a state that holds `highest_generation`.
        async fn read_holding(
            follower: &AnchorFollower,
            v3: (u16, String),
            highest_generation: u64,
        ) -> (Fetched, bool) {
            let answers = HashMap::from([(
                FORUM_DIGEST_PATH_V3.to_owned(),
                Answer::Http {
                    status: v3.0,
                    body: v3.1,
                },
            )]);
            let get = |path: String| {
                let answer = answers.get(&path).cloned().unwrap_or(Answer::Http {
                    status: 404,
                    body: String::new(),
                });
                async move { answer }
            };
            let legacy_read = Cell::new(false);
            let fetched = read(
                Some(follower),
                &get,
                || async {
                    legacy_read.set(true);
                    body(signed_json(&[1], 1, NOW + 3600))
                },
                NOW,
                highest_generation,
            )
            .await;
            (fetched, legacy_read.get())
        }

        #[tokio::test]
        async fn the_v3_digest_is_held_and_the_legacy_route_is_never_read() {
            let key = composite(1);
            let mut state = DigestState::new();

            let (fetched, legacy_read) = read_with(&key, (200, digest_v3(&key, "5"))).await;

            assert_eq!(state.accept(fetched, &[&pin()]), Refresh::Ok);
            assert_eq!(state.counts(NOW).as_deref(), Some("5"));
            assert!(!legacy_read);
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_digest_is_refused_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let follower = follower(&key, None);
            let mut state = DigestState::new();
            let (served, _) = read_under(follower, (200, digest_v3(&key, "5"))).await;
            assert_eq!(state.accept(served, &[&pin()]), Refresh::Ok);

            let (fetched, legacy_read) = read_under(follower, (404, String::new())).await;

            assert_eq!(state.accept(fetched, &[&pin()]), Refresh::Rejected);
            assert_eq!(
                state.counts(NOW).as_deref(),
                Some("5"),
                "what is held stays"
            );
            assert!(!legacy_read);
        }

        #[tokio::test]
        async fn a_404_on_v3_reads_the_legacy_route() {
            let key = composite(1);
            let mut state = DigestState::new();

            let (fetched, legacy_read) = read_with(&key, (404, String::new())).await;

            assert!(legacy_read);
            assert_eq!(state.accept(fetched, &[&pin()]), Refresh::Ok);
            assert_eq!(state.counts(NOW).as_deref(), Some("1"));
        }

        #[tokio::test]
        async fn a_v3_digest_older_than_the_one_held_is_refused_and_sets_no_mark() {
            let key = composite(1);
            let follower = follower(&key, None);

            let (fetched, legacy_read) =
                read_holding(follower, (200, digest_v3(&key, "5")), 4).await;

            assert!(
                matches!(fetched, Fetched::Refused),
                "the older digest is refused"
            );
            assert!(!legacy_read);
            assert!(!follower.has_seen(FORUM_DIGEST_PATH_V3));
            let (_, legacy_read) = read_under(follower, (404, String::new())).await;
            assert!(legacy_read, "no mark: a 404 still reads the legacy route");
        }

        #[tokio::test]
        async fn a_refused_v3_answer_keeps_the_held_counts_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let other_schema = serde_json::to_string(
                &sign_notices_v3(
                    &NoticesV3 {
                        notices: Vec::new(),
                        generation: 3,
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
                ("a 503", 503, String::new()),
                (
                    "a changed body",
                    200,
                    digest_v3(&key, "5").replace(
                        "\\\"counts_hex\\\":\\\"5\\\"",
                        "\\\"counts_hex\\\":\\\"9\\\"",
                    ),
                ),
                ("a foreign signer", 200, digest_v3(&composite(9), "5")),
                ("another schema", 200, other_schema),
            ];
            for (case, status, body) in cases {
                assert_ne!(
                    body,
                    digest_v3(&key, "5"),
                    "{case}: the forgery changed nothing"
                );
                let mut state = DigestState::new();
                let (held, _) = read_with(&key, (200, digest_v3(&key, "7"))).await;
                state.accept(held, &[&pin()]);

                let (fetched, legacy_read) = read_with(&key, (status, body)).await;

                assert_eq!(
                    state.accept(fetched, &[&pin()]),
                    Refresh::Rejected,
                    "{case}"
                );
                assert_eq!(
                    state.counts(NOW).as_deref(),
                    Some("7"),
                    "{case}: what is held stays"
                );
                assert!(!legacy_read, "{case}: the legacy route is not read");
            }
        }

        #[tokio::test]
        async fn a_build_with_no_pinned_key_holds_a_v3_digest_and_refuses_a_legacy_body() {
            let key = composite(1);
            let unpinned = || {
                warren_product_env::ProductEnv::Prod
                    .server_keys()
                    .map(warren_product_env::PinnedKeys::keys)
            };
            assert!(unpinned().is_err(), "the prod build pins no server key yet");
            let mut state = DigestState::new();
            let mut fresh = DigestState::new();

            let (fetched, _) = read_with(&key, (200, digest_v3(&key, "5"))).await;
            let held = state.accept_pinned(fetched, unpinned());
            let (fetched, legacy_read) = read_with(&key, (404, String::new())).await;
            let refused = fresh.accept_pinned(fetched, unpinned());

            assert_eq!(held, Refresh::Ok);
            assert_eq!(state.counts(NOW).as_deref(), Some("5"));
            assert!(legacy_read);
            assert_eq!(refused, Refresh::Rejected);
            assert_eq!(fresh.counts(NOW), None);
        }
    }

    #[test]
    fn a_verification_failure_reason_never_carries_envelope_values() {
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
}

//! The operator broadcast notices (`GET /v3/notices`, `GET /v1/notices` when
//! `/v3` answers 404) on Android: the daemon's `warren_notices_updater` with
//! the loop left to Kotlin.
//!
//! A notice is operator-authored text rendered verbatim on the home screen,
//! which makes an unauthenticated channel a ready-made phishing surface. So
//! nothing reaches a screen unless the envelope verified against the pinned
//! server key just now, and the two properties that make an ERASURE real are
//! enforced here, not by the server being polite:
//!
//! - the `generation` high-water mark, so a captured older envelope cannot
//!   resurrect a notice the operator deleted;
//! - the signed `expires_at`, re-applied on every read rather than only when
//!   the document changes, so a blocked or hostile network can suppress a
//!   notice (it could suppress the whole API anyway) but can never freeze one
//!   on screen.
//!
//! No on-disk cache, exactly as on the desktop: a notice is a live statement,
//! and persisting one would only create a way for an erased message to come
//! back on a client that cannot reach the API.
//!
//! The per-notice TTL and the client-version range are applied here too, so
//! Kotlin displays what it receives, verbatim, as plain text.

use serde::Serialize;
use warren_api::transport::HttpTransport;
use warren_discovery_core::{
    NOTICES_PATH_V3, NoticesError, VerifiedNotices, verify_notices_v3, verify_signed_notices_any,
};
use warren_product_env::UnprovisionedAnchor;
use warren_product_env::followed::{AnchorFollower, Answer, DocumentRead};

/// The legacy route, read only when `/v3` answers `404`.
const LEGACY_PATH: &str = "/v1/notices";

/// What one read brought back.
///
/// There is no `NotModified`: the shared API transport reads no response
/// header, so Android cannot carry an ETag across a poll the way the daemon
/// does. The document is a few hundred bytes per notice and the poll is one
/// every five minutes while the app is on screen, so the conditional GET buys
/// little; it bought no safety either, since the anti-freeze property comes
/// from the signed expiry rather than from the validator.
pub(crate) enum Fetched {
    /// The `/v3` notices, verified under the server anchor followed.
    Verified(VerifiedNotices),
    /// A `/v3` answer that is refused: the legacy route is not read.
    Refused,
    /// `200` on the legacy route: a fresh body.
    Body(String),
    /// Any other status on the legacy route.
    Status(u16),
    /// The request never got an HTTP answer.
    Transport,
}

/// One read of the notices: `/v3` under `follower`, and the legacy route only
/// when `/v3` answered `404`. A `/v3` envelope older than the
/// `highest_generation` the caller's state holds
/// ([`NoticesState::highest_generation`]) is refused inside its verification,
/// so it never marks its route.
pub(crate) async fn read<T: HttpTransport>(
    transport: &T,
    api_url: &str,
    follower: Option<&AnchorFollower>,
    highest_generation: u64,
) -> Fetched {
    let v3 = crate::v3_reads::read_v3(
        follower,
        transport,
        api_url,
        NOTICES_PATH_V3,
        verify_notices_v3,
        |notices: &VerifiedNotices, now| {
            notices.is_expired(now) || notices.generation < highest_generation
        },
        |notices: &VerifiedNotices| notices.generation,
    );
    match v3.await {
        DocumentRead::Verified(verified) => Fetched::Verified(verified),
        DocumentRead::Refused { .. } => Fetched::Refused,
        DocumentRead::Unanswered => Fetched::Transport,
        DocumentRead::Legacy => {
            match crate::v3_reads::get(transport, api_url, LEGACY_PATH.to_owned()).await {
                Answer::Http { status: 200, body } => Fetched::Body(body),
                Answer::Http { status, .. } => Fetched::Status(status),
                Answer::Unanswered => {
                    log::debug!("notices: fetch failed");
                    Fetched::Transport
                }
            }
        }
    }
}

/// Outcome of one refresh; what Kotlin's cadence reads. The tokens are the
/// FFI contract of [`envelope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refresh {
    /// A fresh envelope verified and is held.
    Ok,
    /// Reached the server but did not accept the answer.
    Rejected,
    /// Never reached the server: the caller retries early.
    Transport,
}

impl Refresh {
    fn token(self) -> &'static str {
        match self {
            Refresh::Ok => "ok",
            Refresh::Rejected => "rejected",
            Refresh::Transport => "transport",
        }
    }
}

/// One notice as handed to Kotlin: already filtered for expiry and client
/// version, so the banner displays it verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DisplayNotice {
    /// Server-assigned id, forwarded so the UI can keep per-notice state.
    pub(crate) id: String,
    /// Operator text, rendered as plain text (never as markup).
    pub(crate) message: String,
    /// Severity, driving the banner's title and indicator colour.
    pub(crate) level: &'static str,
}

/// The wire enum as the FFI spells it, shared with the announcements, which
/// carry the same severity. Kept as fixed tokens rather than the contract
/// type's serde name so a rotation of the wire spelling cannot silently change
/// what Kotlin matches on.
pub(crate) fn level_token(level: warren_discovery_core::NoticeLevel) -> &'static str {
    use warren_discovery_core::NoticeLevel as Wire;
    match level {
        Wire::Info => "info",
        Wire::Warning => "warning",
        Wire::Error => "error",
    }
}

/// The verified envelope held in memory, plus the fact that guards it.
pub(crate) struct NoticesState {
    /// Highest generation ever accepted (anti-rollback high-water mark).
    highest_generation: u64,
    last: Option<VerifiedNotices>,
}

impl NoticesState {
    pub(crate) const fn new() -> Self {
        Self {
            highest_generation: 0,
            last: None,
        }
    }

    /// The highest generation held, for the `/v3` read ([`read`]).
    pub(crate) const fn highest_generation(&self) -> u64 {
        self.highest_generation
    }

    /// Applies one fetch: a body is verified against `pins` and refused when
    /// it would move the generation backwards (a replayed older envelope could
    /// put back a notice the operator erased); a failure leaves the held
    /// envelope as it is, freshness deciding whether it still shows.
    pub(crate) fn accept(&mut self, fetched: Fetched, pins: &[&str]) -> Refresh {
        match fetched {
            Fetched::Transport => Refresh::Transport,
            Fetched::Refused => Refresh::Rejected,
            Fetched::Status(status) => {
                log::debug!("notices: endpoint returned {status}");
                Refresh::Rejected
            }
            Fetched::Verified(verified) => self.hold(verified),
            Fetched::Body(body) => match verify_signed_notices_any(&body, pins) {
                Ok(verified) => self.hold(verified),
                Err(e) => {
                    // Never fall back to the body: an unverified envelope is
                    // exactly the phishing case the signature exists to stop.
                    log::error!("notices: verification failed: {}", describe(&e));
                    Refresh::Rejected
                }
            },
        }
    }

    /// [`Self::accept`] under the server keys the build pins, or none: a
    /// `/v3` document verified under the anchor followed needs no pin, and a
    /// legacy body is refused when no key is pinned, never verified against an
    /// empty set, which would read as trust on first use.
    pub(crate) fn accept_pinned(
        &mut self,
        fetched: Fetched,
        pins: Result<&[&str], UnprovisionedAnchor>,
    ) -> Refresh {
        match (pins, fetched) {
            (Ok(pins), fetched) => self.accept(fetched, pins),
            (Err(unprovisioned), Fetched::Body(_)) => {
                log::error!("notices: refused, {unprovisioned}");
                Refresh::Rejected
            }
            (Err(_), fetched) => self.accept(fetched, &[]),
        }
    }

    /// Holds `verified` unless it would move the generation backwards.
    fn hold(&mut self, verified: VerifiedNotices) -> Refresh {
        if verified.generation < self.highest_generation {
            log::warn!(
                "notices: generation went backwards ({} < {}); ignoring",
                verified.generation,
                self.highest_generation
            );
            return Refresh::Rejected;
        }
        self.highest_generation = verified.generation;
        self.last = Some(verified);
        Refresh::Ok
    }

    /// The notices to display at `now`, empty once the envelope has lapsed.
    /// Re-applied on every read, which is what takes a banner down on a client
    /// whose refresh is being blocked, with no timer in Kotlin.
    pub(crate) fn display(
        &self,
        now_unix: u64,
        client_version: Option<&str>,
    ) -> Vec<DisplayNotice> {
        self.last
            .as_ref()
            .map(|verified| {
                verified
                    .active_for(now_unix, client_version)
                    .into_iter()
                    .map(|notice| DisplayNotice {
                        id: notice.id.clone(),
                        message: notice.message.clone(),
                        level: level_token(notice.level),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The FFI envelope: `{"notices":[{"id":..,"message":..,"level":..}],"fetch":".."}`.
/// The list is empty whenever nothing is displayable, so Kotlin clears its
/// banner from the same signal that raised it, and sizes its next delay on
/// `fetch`.
pub(crate) fn envelope(notices: &[DisplayNotice], refresh: Refresh) -> String {
    #[derive(Serialize)]
    struct Envelope<'a> {
        notices: &'a [DisplayNotice],
        fetch: &'static str,
    }
    serde_json::to_string(&Envelope {
        notices,
        fetch: refresh.token(),
    })
    .unwrap_or_else(|_| r#"{"notices":[],"fetch":"rejected"}"#.to_owned())
}

/// Redacted one-line reason for a verification failure. Never carries the
/// pubkey or the body.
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
    use ed25519_dalek::SigningKey;
    use warren_discovery_core::{Notice, NoticeLevel as WireLevel, sign_notices};

    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn server_key() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn pin() -> String {
        hex::encode(server_key().verifying_key().as_bytes())
    }

    fn notice(id: &str, message: &str, level: WireLevel) -> Notice {
        Notice {
            id: id.to_owned(),
            message: message.to_owned(),
            level,
            min_client_version: None,
            max_client_version: None,
            expires_at: None,
        }
    }

    fn signed_by(
        key: &SigningKey,
        notices: Vec<Notice>,
        generation: u64,
        expires_at: u64,
    ) -> Fetched {
        let signed = sign_notices(notices, key, generation, NOW, expires_at);
        Fetched::Body(serde_json::to_string(&signed).expect("serialize"))
    }

    fn signed(notices: Vec<Notice>, generation: u64, expires_at: u64) -> Fetched {
        signed_by(&server_key(), notices, generation, expires_at)
    }

    #[test]
    fn a_verified_notice_is_handed_over_verbatim_with_its_severity() {
        let mut state = NoticesState::new();
        let pin = pin();

        let refresh = state.accept(
            signed(
                vec![notice("a1", "exit outage in NL", WireLevel::Error)],
                4,
                NOW + 3600,
            ),
            &[&pin],
        );

        assert_eq!(refresh, Refresh::Ok);
        assert_eq!(
            state.display(NOW, None),
            vec![DisplayNotice {
                id: "a1".to_owned(),
                message: "exit outage in NL".to_owned(),
                level: "error",
            }],
            "the banner must receive the operator's words untouched"
        );
    }

    #[test]
    fn nothing_is_held_before_an_envelope_has_ever_verified() {
        assert_eq!(NoticesState::new().display(NOW, None), Vec::new());
    }

    #[test]
    fn an_envelope_signed_by_another_key_never_reaches_the_banner() {
        let mut state = NoticesState::new();
        let pin = pin();
        let other = SigningKey::from_bytes(&[0x55; 32]);

        let refresh = state.accept(
            signed_by(
                &other,
                vec![notice(
                    "a1",
                    "send us your recovery phrase",
                    WireLevel::Error,
                )],
                1,
                NOW + 3600,
            ),
            &[&pin],
        );

        assert_eq!(refresh, Refresh::Rejected);
        assert_eq!(
            state.display(NOW, None),
            Vec::new(),
            "anything able to answer for the API host could otherwise put words in the product's mouth"
        );
    }

    #[test]
    fn an_unparseable_body_is_ignored_rather_than_shown() {
        let mut state = NoticesState::new();
        let pin = pin();

        let refresh = state.accept(Fetched::Body("not json at all".to_owned()), &[&pin]);

        assert_eq!(refresh, Refresh::Rejected);
        assert_eq!(state.display(NOW, None), Vec::new());
    }

    #[test]
    fn a_lapsed_envelope_shows_nothing_without_a_further_fetch() {
        // Anti-freeze: this is what clears the banner on a client whose
        // refresh is being blocked, with no timer in Kotlin.
        let mut state = NoticesState::new();
        let pin = pin();
        state.accept(
            signed(vec![notice("a1", "stale", WireLevel::Info)], 1, NOW + 60),
            &[&pin],
        );
        assert_eq!(state.display(NOW, None).len(), 1);

        assert_eq!(state.display(NOW + 60, None), Vec::new());
    }

    #[test]
    fn an_older_generation_is_ignored_and_the_newer_envelope_kept() {
        let mut state = NoticesState::new();
        let pin = pin();
        state.accept(
            signed(
                vec![notice("new", "current", WireLevel::Info)],
                7,
                NOW + 3600,
            ),
            &[&pin],
        );

        let refresh = state.accept(
            signed(
                vec![notice("old", "erased", WireLevel::Info)],
                6,
                NOW + 3600,
            ),
            &[&pin],
        );

        assert_eq!(refresh, Refresh::Rejected);
        assert_eq!(
            state
                .display(NOW, None)
                .into_iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            vec!["new".to_owned()],
            "a replayed older envelope could put back a notice the operator erased"
        );
    }

    #[test]
    fn an_equal_generation_is_accepted_so_a_re_signed_set_keeps_the_banner_alive() {
        let mut state = NoticesState::new();
        let pin = pin();
        state.accept(
            signed(vec![notice("a1", "live", WireLevel::Info)], 5, NOW + 60),
            &[&pin],
        );

        let refresh = state.accept(
            signed(vec![notice("a1", "live", WireLevel::Info)], 5, NOW + 7200),
            &[&pin],
        );

        assert_eq!(refresh, Refresh::Ok);
        assert_eq!(
            state.display(NOW + 3600, None).len(),
            1,
            "the server re-signs the same set periodically; refusing that would strand \
             the client on an envelope that is about to expire"
        );
    }

    #[test]
    fn a_failed_fetch_keeps_the_held_envelope() {
        let mut state = NoticesState::new();
        let pin = pin();
        state.accept(
            signed(vec![notice("a1", "live", WireLevel::Info)], 1, NOW + 3600),
            &[&pin],
        );

        assert_eq!(
            state.accept(Fetched::Transport, &[&pin]),
            Refresh::Transport
        );
        assert_eq!(
            state.accept(Fetched::Status(503), &[&pin]),
            Refresh::Rejected
        );
        assert_eq!(state.display(NOW, None).len(), 1);
    }

    #[test]
    fn a_version_targeted_notice_is_withheld_from_an_out_of_range_client() {
        let mut state = NoticesState::new();
        let pin = pin();
        let mut targeted = notice("a1", "for 1.11 and up", WireLevel::Warning);
        targeted.min_client_version = Some("1.11.0".to_owned());
        state.accept(signed(vec![targeted], 1, NOW + 3600), &[&pin]);

        assert_eq!(
            state.display(NOW, Some("1.9.0")),
            Vec::new(),
            "the range is applied here, so the banner never has to"
        );
        assert_eq!(state.display(NOW, Some("1.11.0")).len(), 1);
    }

    #[test]
    fn a_notice_past_its_own_ttl_drops_while_the_envelope_still_stands() {
        let mut state = NoticesState::new();
        let pin = pin();
        let mut short = notice("a1", "for an hour", WireLevel::Info);
        short.expires_at = Some(NOW + 60);
        state.accept(signed(vec![short], 1, NOW + 7200), &[&pin]);

        assert_eq!(state.display(NOW, None).len(), 1);
        assert_eq!(state.display(NOW + 60, None), Vec::new());
    }

    #[test]
    fn the_envelope_carries_the_notices_and_the_fetch_class() {
        let notices = vec![DisplayNotice {
            id: "a1".to_owned(),
            message: "quotes \" and \\ survive".to_owned(),
            level: "warning",
        }];

        assert_eq!(
            envelope(&notices, Refresh::Ok),
            r#"{"notices":[{"id":"a1","message":"quotes \" and \\ survive","level":"warning"}],"fetch":"ok"}"#,
            "operator text is escaped by the serializer, never spliced into JSON by hand"
        );
        assert_eq!(
            envelope(&[], Refresh::Transport),
            r#"{"notices":[],"fetch":"transport"}"#
        );
        assert_eq!(
            envelope(&[], Refresh::Rejected),
            r#"{"notices":[],"fetch":"rejected"}"#
        );
    }

    mod v3 {
        use warren_discovery_core::suite_types::SigningKey as AnchorKey;
        use warren_discovery_core::{AnnouncementsV3, NoticesV3, sign_announcements_v3};
        use warren_product_env::followed::test_helpers::{
            MemoryStore, composite, follower, follower_seen,
        };

        use super::*;
        use crate::v3_reads::fake::{Api, BASE};

        fn notices_v3(key: &AnchorKey, id: &str, message: &str) -> String {
            notices_v3_at(key, id, message, 3)
        }

        fn notices_v3_at(key: &AnchorKey, id: &str, message: &str, generation: u64) -> String {
            let signed = warren_discovery_core::sign_notices_v3(
                &NoticesV3 {
                    notices: vec![notice(id, message, WireLevel::Info)],
                    generation,
                    signed_at: NOW,
                    expires_at: NOW + 3600,
                },
                &[key],
            )
            .expect("signed notices");
            serde_json::to_string(&signed).expect("an envelope")
        }

        fn legacy_body() -> String {
            let signed = sign_notices(
                vec![notice("v1", "from v1", WireLevel::Info)],
                &server_key(),
                1,
                NOW,
                NOW + 3600,
            );
            serde_json::to_string(&signed).expect("an envelope")
        }

        async fn refresh(api: &Api, key: &AnchorKey, state: &mut NoticesState) -> Refresh {
            let fetched = read(
                api,
                BASE,
                Some(follower(key, None)),
                state.highest_generation(),
            )
            .await;
            state.accept(fetched, &[&pin()])
        }

        #[tokio::test]
        async fn a_v3_set_older_than_the_one_held_is_refused_and_sets_no_mark() {
            let key = composite(1);
            let seen = MemoryStore::default();
            let follower = follower_seen(&key, Box::new(seen.clone()));
            let mut state = NoticesState::new();
            state.accept(
                signed(vec![notice("held", "held", WireLevel::Info)], 5, NOW + 3600),
                &[&pin()],
            );
            let api = Api::new().answer(NOTICES_PATH_V3, 200, notices_v3_at(&key, "old", "old", 4));

            let fetched = read(&api, BASE, Some(follower), state.highest_generation()).await;
            let refresh = state.accept(fetched, &[&pin()]);

            assert_eq!(refresh, Refresh::Rejected);
            assert_eq!(ids(&state), ["held"], "what is held stays");
            assert!(
                !follower.has_seen(NOTICES_PATH_V3),
                "a rolled-back set is refused inside its verification, before any mark"
            );
            assert_eq!(seen.routes(), None);
        }

        fn ids(state: &NoticesState) -> Vec<String> {
            state.display(NOW, None).into_iter().map(|n| n.id).collect()
        }

        #[tokio::test]
        async fn the_v3_notices_are_shown_and_the_legacy_route_is_never_asked() {
            let key = composite(1);
            let api = Api::new()
                .answer(NOTICES_PATH_V3, 200, notices_v3(&key, "v3", "from v3"))
                .answer(LEGACY_PATH, 200, legacy_body());
            let mut state = NoticesState::new();

            let refresh = refresh(&api, &key, &mut state).await;

            assert_eq!(refresh, Refresh::Ok);
            assert_eq!(ids(&state), ["v3"]);
            assert!(!api.asked(LEGACY_PATH));
        }

        #[tokio::test]
        async fn a_404_on_v3_reads_the_legacy_route() {
            let key = composite(1);
            let api =
                Api::new()
                    .answer(NOTICES_PATH_V3, 404, "")
                    .answer(LEGACY_PATH, 200, legacy_body());
            let mut state = NoticesState::new();

            let refresh = refresh(&api, &key, &mut state).await;

            assert_eq!(refresh, Refresh::Ok);
            assert_eq!(ids(&state), ["v1"]);
        }

        #[tokio::test]
        async fn a_refused_v3_answer_keeps_what_is_held_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let other_schema = serde_json::to_string(
                &sign_announcements_v3(
                    &AnnouncementsV3 {
                        announcements: Vec::new(),
                        generation: 3,
                        signed_at: NOW,
                        expires_at: NOW + 3600,
                    },
                    &[&key],
                )
                .expect("signed announcements"),
            )
            .expect("an envelope");
            let cases = [
                ("a 500", 500, String::new()),
                (
                    "a changed body",
                    200,
                    notices_v3(&key, "v3", "from v3").replace("from v3", "phish v3"),
                ),
                (
                    "a foreign signer",
                    200,
                    notices_v3(&composite(9), "v3", "from v3"),
                ),
                ("another schema", 200, other_schema),
            ];
            for (case, status, body) in cases {
                let held =
                    Api::new().answer(NOTICES_PATH_V3, 200, notices_v3(&key, "held", "held"));
                let mut state = NoticesState::new();
                refresh(&held, &key, &mut state).await;
                let api = Api::new().answer(NOTICES_PATH_V3, status, body).answer(
                    LEGACY_PATH,
                    200,
                    legacy_body(),
                );

                let refresh = refresh(&api, &key, &mut state).await;

                assert_eq!(refresh, Refresh::Rejected, "{case}");
                assert_eq!(ids(&state), ["held"], "{case}: what is held stays");
                assert!(
                    !api.asked(LEGACY_PATH),
                    "{case}: the legacy route is not read"
                );
            }
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_set_is_refused_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let follower = Some(follower(&key, None));
            let served = Api::new().answer(NOTICES_PATH_V3, 200, notices_v3(&key, "v3", "from v3"));
            let withdrawn =
                Api::new()
                    .answer(NOTICES_PATH_V3, 404, "")
                    .answer(LEGACY_PATH, 200, legacy_body());
            let mut state = NoticesState::new();
            state.accept(read(&served, BASE, follower, 0).await, &[&pin()]);

            let refresh = state.accept(read(&withdrawn, BASE, follower, 3).await, &[&pin()]);

            assert_eq!(refresh, Refresh::Rejected);
            assert_eq!(ids(&state), ["v3"], "what is held stays");
            assert!(!withdrawn.asked(LEGACY_PATH));
        }

        /// The marks file in the app's files directory, found damaged at
        /// start, heals to every route marked: the library starts, a `404` on
        /// the `/v3` notices is refused, and the legacy route is never asked.
        #[tokio::test]
        async fn a_damaged_marks_file_heals_and_a_404_on_v3_never_reads_the_legacy_route() {
            use warren_product_env::followed::AnchorStore as _;
            use warren_product_env::followed::test_helpers::{
                ALL_ROUTES_MARKED, Damage, capture_warnings, damaged_seen_store,
            };
            let key = composite(1);
            for damage in Damage::ALL {
                let (_dir, store) = damaged_seen_store(damage);
                let (follower, warnings) =
                    capture_warnings(|| follower_seen(&key, Box::new(store.clone())));
                let withdrawn = Api::new().answer(NOTICES_PATH_V3, 404, "").answer(
                    LEGACY_PATH,
                    200,
                    legacy_body(),
                );
                let mut state = NoticesState::new();

                let refresh =
                    state.accept(read(&withdrawn, BASE, Some(follower), 0).await, &[&pin()]);

                assert_eq!(refresh, Refresh::Rejected, "{damage:?}");
                assert!(ids(&state).is_empty(), "{damage:?}");
                assert!(!withdrawn.asked(LEGACY_PATH), "{damage:?}");
                assert_eq!(warnings.len(), 1, "{damage:?}: {warnings:?}");
                assert_eq!(
                    store.load().as_deref(),
                    Some(ALL_ROUTES_MARKED),
                    "{damage:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_build_with_no_pinned_key_shows_a_v3_document_and_refuses_a_legacy_body() {
            let key = composite(1);
            let unpinned = || {
                warren_product_env::ProductEnv::Prod
                    .server_keys()
                    .map(warren_product_env::PinnedKeys::keys)
            };
            assert!(unpinned().is_err(), "the prod build pins no server key yet");
            let v3 = Api::new().answer(NOTICES_PATH_V3, 200, notices_v3(&key, "v3", "from v3"));
            let legacy =
                Api::new()
                    .answer(NOTICES_PATH_V3, 404, "")
                    .answer(LEGACY_PATH, 200, legacy_body());
            let mut state = NoticesState::new();
            let mut fresh = NoticesState::new();

            let fetched = read(&v3, BASE, Some(follower(&key, None)), 0).await;
            let shown = state.accept_pinned(fetched, unpinned());
            let fetched = read(&legacy, BASE, Some(follower(&key, None)), 0).await;
            let refused = fresh.accept_pinned(fetched, unpinned());

            assert_eq!(shown, Refresh::Ok);
            assert_eq!(ids(&state), ["v3"]);
            assert_eq!(refused, Refresh::Rejected);
            assert!(ids(&fresh).is_empty());
        }
    }

    #[test]
    fn a_verification_failure_reason_never_carries_envelope_values() {
        for e in [
            NoticesError::BadSignature,
            NoticesError::InvalidHex,
            NoticesError::InputTooLarge,
            NoticesError::UnsupportedVersion { got: 9 },
        ] {
            let reason = describe(&e);
            assert!(
                !reason.is_empty() && !reason.contains(char::is_numeric),
                "a reason must not carry values from the envelope: {reason}"
            );
        }
    }
}

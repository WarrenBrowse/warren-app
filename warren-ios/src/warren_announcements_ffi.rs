//! The server-signed launch announcements on iOS: `GET /v3/announcements`
//! under the server anchor followed (`warren_product_env::followed`), and
//! `GET /v1/announcements` against the pinned server key when `/v3` answers
//! 404.
//!
//! The read happens on this side and Swift receives what to display.
//! Everything that decides whether a card may be shown at all happens here:
//! the signature, the anti-rollback generation, the signed envelope expiry,
//! each announcement's own TTL, the client-version range, and whether the call
//! to action is safe to render as a link.
//!
//! An announcement is operator-authored text rendered verbatim on the home
//! screen next to a clickable link, which is a ready-made phishing surface.
//! Hence the pinned key, and hence the two properties that make a WITHDRAWAL
//! real rather than a matter of the server being polite:
//!
//! - the `generation` high-water mark, so a captured older envelope cannot put
//!   back a card the operator withdrew;
//! - `active_until`, the signed envelope expiry handed to Swift, so a blocked
//!   or hostile network can suppress a card (it could suppress the whole API
//!   anyway) but can never freeze one on screen.
//!
//! No on-disk cache, like the desktop daemon and Android: a withdrawn
//! announcement must not come back off a disk the API can no longer correct,
//! and the voucher code the offer carries must not outlive the campaign there.
//!
//! The per-account voucher code cannot ride this document: it is
//! byte-identical for every caller, which is what keeps the server from
//! learning who asks about what. It comes from the second, wallet-signed call
//! in `warren_account_ffi`.

use std::ffi::{CString, c_char};
use std::future::Future;
use std::sync::Mutex;

use serde::Serialize;
use warren_discovery_core::{
    ANNOUNCEMENTS_PATH_V3, AnnouncementsError, VerifiedAnnouncements, verify_announcements_v3,
    verify_signed_announcements_any,
};
use warren_product_env::UnprovisionedAnchor;
use warren_product_env::followed::{AnchorFollower, Answer, DocumentRead, read_document};

/// A call to action Swift may turn into a button. Present only when the
/// contract's own URL check passed: withholding the button and never the
/// announcement is the deliberate split, so the operator's text still reaches
/// the reader while an unsafe link never becomes tappable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DisplayCta {
    /// Button caption, plain text.
    pub(crate) label: String,
    /// Destination opened through the app's external-link path, `https` only.
    pub(crate) url: String,
}

/// One announcement as handed to Swift: already filtered for expiry and client
/// version, with an unsafe call to action already withheld, so the card
/// displays it verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DisplayAnnouncement {
    /// Server-assigned id, forwarded so the app can persist a dismissal.
    pub(crate) id: String,
    /// One-line title, rendered as plain text (never as markup).
    pub(crate) headline: String,
    /// Body text, rendered as plain text (never as markup).
    pub(crate) body: String,
    /// Severity, driving the banner's indicator colour.
    pub(crate) level: &'static str,
    /// Call to action, `null` when there is none or its URL was refused.
    pub(crate) cta: Option<DisplayCta>,
    /// Campaign to ask for this account's code under, `null` when the
    /// announcement carries no offer. Its presence IS the offer, so Swift
    /// never has to reconcile a flag with an id.
    pub(crate) voucher_campaign_id: Option<String>,
}

/// What one accepted envelope hands to Swift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Verified {
    /// The announcements to display right now, in publication order.
    pub(crate) announcements: Vec<DisplayAnnouncement>,
    /// The signed envelope expiry, unix seconds. Swift stops displaying the
    /// held set at that instant without a further fetch, which is what takes a
    /// card down on a client whose refresh is being blocked. Each
    /// announcement's own TTL is applied here instead, and re-applied on the
    /// next fetch.
    pub(crate) active_until: u64,
}

/// The anti-rollback high-water mark this process has reached.
///
/// The only thing carried between calls. The verified envelope itself is not
/// held: Swift keeps what it was handed, so a re-read needs no second entry
/// point and a failed fetch leaves the card exactly as it was.
pub(crate) struct AnnouncementsVerifier {
    highest_generation: u64,
}

impl AnnouncementsVerifier {
    pub(crate) const fn new() -> Self {
        Self {
            highest_generation: 0,
        }
    }

    /// Verifies one fetched envelope and renders what is displayable at
    /// `now_unix`. `None` on any refusal, and a refusal is never a reason to
    /// take a card down: Swift keeps the set it holds until its `active_until`
    /// passes.
    pub(crate) fn accept(
        &mut self,
        body: &str,
        pins: &[&str],
        now_unix: u64,
        client_version: Option<&str>,
    ) -> Option<Verified> {
        let verified = match verify_signed_announcements_any(body, pins) {
            Ok(verified) => verified,
            Err(e) => {
                // Never fall back to the body: an unverified envelope is
                // exactly the phishing case the signature exists to stop.
                tracing::error!("announcements: verification failed: {}", describe(&e));
                return None;
            }
        };
        self.hold(verified, now_unix, client_version)
    }

    /// Renders `verified`, already verified, unless it would move the
    /// generation backwards; `None` then.
    fn hold(
        &mut self,
        verified: VerifiedAnnouncements,
        now_unix: u64,
        client_version: Option<&str>,
    ) -> Option<Verified> {
        if verified.generation < self.highest_generation {
            tracing::warn!(
                "announcements: generation went backwards ({} < {}); ignoring",
                verified.generation,
                self.highest_generation
            );
            return None;
        }
        self.highest_generation = verified.generation;
        let announcements = verified
            .active_for(now_unix, client_version)
            .into_iter()
            .map(|announcement| DisplayAnnouncement {
                id: announcement.id.clone(),
                headline: announcement.headline.clone(),
                body: announcement.body.clone(),
                level: level_token(announcement.level),
                // The contract's own check, not a second copy of its rules:
                // what is safe to render as a link is one decision, and it
                // lives beside the wire format.
                cta: announcement.displayable_cta().map(|safe| DisplayCta {
                    label: safe.label.clone(),
                    url: safe.url.clone(),
                }),
                voucher_campaign_id: announcement.voucher_campaign_id.clone(),
            })
            .collect();
        Some(Verified {
            announcements,
            active_until: verified.expires_at,
        })
    }
}

/// The token Swift maps to a banner style.
fn level_token(level: warren_discovery_core::NoticeLevel) -> &'static str {
    use warren_discovery_core::NoticeLevel as Wire;
    match level {
        Wire::Info => "info",
        Wire::Warning => "warning",
        Wire::Error => "error",
    }
}

/// Redacted one-line reason for a verification failure. Never carries the
/// pubkey or the body.
fn describe(e: &AnnouncementsError) -> &'static str {
    match e {
        AnnouncementsError::Json(_) => "malformed envelope",
        AnnouncementsError::UnsupportedVersion { .. } => "unsupported envelope version",
        AnnouncementsError::ServerPubkeyMismatch { .. } => "server pubkey is not the pinned one",
        AnnouncementsError::InvalidHex | AnnouncementsError::PubkeyNotOnCurve => {
            "malformed key or signature"
        }
        AnnouncementsError::BadSignature => "bad signature",
        AnnouncementsError::InputTooLarge => "envelope too large",
        _ => "verification failed",
    }
}

/// The high-water mark this process has reached. In memory only, exactly like
/// Android's: it must not survive a reinstall as a floor nothing can lower.
#[cfg(target_os = "ios")]
static VERIFIER: Mutex<AnnouncementsVerifier> = Mutex::new(AnnouncementsVerifier::new());

/// The legacy route, read only when `/v3` answers `404`.
const LEGACY_PATH: &str = "/v1/announcements";

/// What one read hands to Swift: `fetch` is `ok` with the set to display
/// beside it, `rejected` when an answer was refused (Swift keeps the set it
/// holds), or `transport` when no answer came (Swift retries early).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Read {
    fetch: &'static str,
    #[serde(flatten)]
    verified: Option<Verified>,
}

impl Read {
    const fn refused() -> Self {
        Self {
            fetch: "rejected",
            verified: None,
        }
    }

    const fn unanswered() -> Self {
        Self {
            fetch: "transport",
            verified: None,
        }
    }
}

/// One read of the announcements through `get`: `/v3` under `follower`, and
/// the legacy route verified against `pins` only when `/v3` answered `404`;
/// rendered at `now_unix` for `client_version` by `verifier`.
pub(crate) async fn read<G, F>(
    verifier: &Mutex<AnnouncementsVerifier>,
    follower: Option<&AnchorFollower>,
    get: &G,
    pins: Result<&[&str], UnprovisionedAnchor>,
    now_unix: u64,
    client_version: Option<&str>,
) -> Read
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    // The verifier's rollback rule runs inside the `/v3` verification, so a
    // set older than the one held never marks its route.
    let Ok(highest) = verifier.lock().map(|verifier| verifier.highest_generation) else {
        return Read::refused();
    };
    let v3 = read_document(
        follower,
        get,
        ANNOUNCEMENTS_PATH_V3,
        verify_announcements_v3,
        |set: &VerifiedAnnouncements| set.is_expired(now_unix) || set.generation < highest,
        |set: &VerifiedAnnouncements| set.generation,
    );
    /// What came back before the verifier is taken: a `/v3` set already
    /// verified, or a legacy body still to verify against the pins.
    enum Fetched {
        V3(VerifiedAnnouncements),
        Legacy(String),
    }
    let fetched = match v3.await {
        DocumentRead::Verified(verified) => Fetched::V3(verified),
        // A server error is retried early, as the legacy route's always was;
        // only a document that does not verify is a refusal.
        DocumentRead::Refused { status: Some(_) } | DocumentRead::Unanswered => {
            return Read::unanswered();
        }
        DocumentRead::Refused { status: None } => return Read::refused(),
        DocumentRead::Legacy => match get(LEGACY_PATH.to_owned()).await {
            Answer::Http { status: 200, body } => Fetched::Legacy(body),
            _ => {
                tracing::debug!("announcements: fetch failed");
                return Read::unanswered();
            }
        },
    };
    let Ok(mut verifier) = verifier.lock() else {
        return Read::refused();
    };
    let verified = match fetched {
        Fetched::V3(verified) => verifier.hold(verified, now_unix, client_version),
        Fetched::Legacy(body) => match pins {
            Ok(pins) => verifier.accept(&body, pins, now_unix, client_version),
            Err(unprovisioned) => {
                tracing::error!("announcements: refused, {unprovisioned}");
                None
            }
        },
    };
    match verified {
        Some(verified) => Read {
            fetch: "ok",
            verified: Some(verified),
        },
        None => Read::refused(),
    }
}

/// One read of the launch announcements (`GET /v3/announcements` under the
/// server anchor followed, `GET /v1/announcements` against the pinned server
/// key when `/v3` answers 404), rendered for what this build must display
/// right now.
///
/// `current_version`: null-terminated running app version string, used for the
/// per-announcement client-version range. An empty string withholds every
/// range-targeted announcement, because a targeted card shown to an untargeted
/// client is worse than one not shown.
///
/// Returns a heap-allocated JSON C string
/// `{"fetch":"ok","announcements":[{"id":..,"headline":..,"body":..,"level":..,
/// "cta":..,"voucher_campaign_id":..}],"active_until":<unix secs>}`, or
/// `{"fetch":"rejected"}` when an answer did not verify or moved the
/// generation backwards, or `{"fetch":"transport"}` when none came or the
/// server answered with an error status: the caller
/// then keeps what it already holds. Null only when the string could not be
/// built. Blocks on the network: call off the main thread.
///
/// # Safety
/// `current_version` must be a valid null-terminated C string. The returned
/// pointer must be passed to `warren_announcements_free` exactly once.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_announcements_fetch(current_version: *const c_char) -> *mut c_char {
    crate::ffi_guard(std::ptr::null_mut(), || {
        if current_version.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `current_version` is a valid null-terminated C string (fn precondition).
        let version = unsafe { std::ffi::CStr::from_ptr(current_version) }.to_string_lossy();
        let client_version = Some(version.as_ref()).filter(|v| !v.is_empty());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let read = match (
            crate::warren_ios_runtime(),
            crate::warren_v3_reads::client(),
        ) {
            (Ok(runtime), Some(client)) => {
                let get = |path| crate::warren_v3_reads::get(&client, path);
                runtime.block_on(read(
                    &VERIFIER,
                    warren_product_env::followed::follower(warren_product_env::Anchor::ServerKey),
                    &get,
                    crate::warren_product_config::server_pins(),
                    now,
                    client_version,
                ))
            }
            _ => Read::unanswered(),
        };
        serde_json::to_string(&read)
            .ok()
            .and_then(|json| CString::new(json).ok())
            .map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

/// Frees a string previously returned by `warren_announcements_fetch`. No-op
/// on null.
///
/// # Safety
/// `ptr` must have been returned by `warren_announcements_fetch` and must not
/// have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn warren_announcements_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` came from `CString::into_raw` and is not yet freed (fn precondition).
    drop(unsafe { CString::from_raw(ptr) });
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;
    use warren_discovery_core::{
        Announcement, AnnouncementCta, NoticeLevel as WireLevel, sign_announcements,
    };

    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn server_key() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn pin() -> String {
        hex::encode(server_key().verifying_key().as_bytes())
    }

    fn announcement(id: &str, headline: &str) -> Announcement {
        Announcement {
            id: id.to_owned(),
            headline: headline.to_owned(),
            body: "body".to_owned(),
            level: WireLevel::Info,
            cta: None,
            voucher_campaign_id: None,
            min_client_version: None,
            max_client_version: None,
            expires_at: None,
        }
    }

    fn signed_by(
        key: &SigningKey,
        announcements: Vec<Announcement>,
        generation: u64,
        expires_at: u64,
    ) -> String {
        let signed = sign_announcements(announcements, key, generation, NOW, expires_at);
        serde_json::to_string(&signed).expect("serialize")
    }

    fn signed(announcements: Vec<Announcement>, generation: u64, expires_at: u64) -> String {
        signed_by(&server_key(), announcements, generation, expires_at)
    }

    #[test]
    fn a_verified_announcement_is_handed_over_verbatim_with_its_offer() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        let mut launch = announcement("a1", "Production is open");
        launch.body = "Your beta account gets a free month.".to_owned();
        launch.level = WireLevel::Warning;
        launch.cta = Some(AnnouncementCta {
            label: "Get Warren".to_owned(),
            url: "https://warren.ro/download".to_owned(),
        });
        launch.voucher_campaign_id = Some("prod-launch".to_owned());

        let verified = verifier
            .accept(&signed(vec![launch], 4, NOW + 3600), &[&pin], NOW, None)
            .expect("a pinned-key envelope must verify");

        assert_eq!(
            verified.announcements,
            vec![DisplayAnnouncement {
                id: "a1".to_owned(),
                headline: "Production is open".to_owned(),
                body: "Your beta account gets a free month.".to_owned(),
                level: "warning",
                cta: Some(DisplayCta {
                    label: "Get Warren".to_owned(),
                    url: "https://warren.ro/download".to_owned(),
                }),
                voucher_campaign_id: Some("prod-launch".to_owned()),
            }],
            "the card must receive the operator's words untouched"
        );
        assert_eq!(
            verified.active_until,
            NOW + 3600,
            "Swift stops displaying the held set at the signed expiry"
        );
    }

    #[test]
    fn an_envelope_signed_by_another_key_never_reaches_the_card() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        let other = SigningKey::from_bytes(&[0x55; 32]);

        assert!(
            verifier
                .accept(
                    &signed_by(
                        &other,
                        vec![announcement("a1", "Claim your free month here")],
                        1,
                        NOW + 3600,
                    ),
                    &[&pin],
                    NOW,
                    None,
                )
                .is_none(),
            "anything able to answer for the API host could otherwise put a link on every home screen"
        );
    }

    #[test]
    fn an_unparseable_body_is_refused_rather_than_shown() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();

        assert!(
            verifier
                .accept("not json at all", &[&pin], NOW, None)
                .is_none()
        );
        assert!(verifier.accept("", &[&pin], NOW, None).is_none());
    }

    #[test]
    fn a_lapsed_envelope_yields_nothing_to_display() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();

        let verified = verifier
            .accept(
                &signed(vec![announcement("a1", "stale")], 1, NOW),
                &[&pin],
                NOW,
                None,
            )
            .expect("the signature still verifies, the content has simply lapsed");

        assert_eq!(verified.announcements, Vec::new());
    }

    #[test]
    fn an_older_generation_is_refused_so_a_withdrawn_card_cannot_come_back() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        verifier
            .accept(
                &signed(vec![announcement("new", "current")], 7, NOW + 3600),
                &[&pin],
                NOW,
                None,
            )
            .expect("the newer envelope verifies");

        assert!(
            verifier
                .accept(
                    &signed(vec![announcement("old", "withdrawn")], 6, NOW + 3600),
                    &[&pin],
                    NOW,
                    None,
                )
                .is_none(),
            "a replayed older envelope could put back a card the operator withdrew"
        );
    }

    #[test]
    fn an_equal_generation_is_accepted_so_a_re_signed_set_keeps_the_card_alive() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        verifier
            .accept(
                &signed(vec![announcement("a1", "live")], 5, NOW + 60),
                &[&pin],
                NOW,
                None,
            )
            .expect("the first envelope verifies");

        let verified = verifier
            .accept(
                &signed(vec![announcement("a1", "live")], 5, NOW + 7200),
                &[&pin],
                NOW,
                None,
            )
            .expect(
                "the server re-signs the same set periodically; refusing that would strand the \
                 client on an envelope that is about to expire",
            );

        assert_eq!(verified.active_until, NOW + 7200);
    }

    #[test]
    fn a_version_targeted_announcement_is_withheld_from_an_out_of_range_client() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        let mut targeted = announcement("a1", "for 1.11 and up");
        targeted.min_client_version = Some("1.11.0".to_owned());
        let envelope = signed(vec![targeted], 1, NOW + 3600);

        let withheld = verifier
            .accept(&envelope, &[&pin], NOW, Some("1.9.0"))
            .expect("the envelope verifies");
        assert_eq!(
            withheld.announcements,
            Vec::new(),
            "the range is applied here, so the card never has to"
        );

        let shown = verifier
            .accept(&envelope, &[&pin], NOW, Some("1.11.0"))
            .expect("the envelope verifies");
        assert_eq!(shown.announcements.len(), 1);
    }

    #[test]
    fn an_announcement_past_its_own_ttl_drops_while_the_envelope_still_stands() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        let mut short = announcement("a1", "for an hour");
        short.expires_at = Some(NOW + 60);
        let envelope = signed(vec![short], 1, NOW + 7200);

        assert_eq!(
            verifier
                .accept(&envelope, &[&pin], NOW, None)
                .expect("verifies")
                .announcements
                .len(),
            1
        );
        assert_eq!(
            verifier
                .accept(&envelope, &[&pin], NOW + 60, None)
                .expect("verifies")
                .announcements,
            Vec::new()
        );
    }

    #[test]
    fn an_unsafe_call_to_action_is_withheld_while_the_text_still_reaches_the_reader() {
        let mut verifier = AnnouncementsVerifier::new();
        let pin = pin();
        let mut phishy = announcement("a1", "Production is open");
        phishy.cta = Some(AnnouncementCta {
            label: "Claim it".to_owned(),
            url: "https://warren.ro@evil.example/claim".to_owned(),
        });

        let verified = verifier
            .accept(&signed(vec![phishy], 1, NOW + 3600), &[&pin], NOW, None)
            .expect("verifies");

        assert_eq!(
            verified.announcements.len(),
            1,
            "the operator's text is not the unsafe part"
        );
        assert_eq!(
            verified.announcements[0].cta, None,
            "a signature proves who wrote a URL, never that it is safe to click"
        );
    }

    #[test]
    fn the_rendered_table_escapes_operator_text_rather_than_splicing_it() {
        let verified = Verified {
            announcements: vec![DisplayAnnouncement {
                id: "a1".to_owned(),
                headline: "quotes \" and \\ survive".to_owned(),
                body: "body".to_owned(),
                level: "info",
                cta: None,
                voucher_campaign_id: None,
            }],
            active_until: 1_800_003_600,
        };

        assert_eq!(
            serde_json::to_string(&verified).expect("serialize"),
            r#"{"announcements":[{"id":"a1","headline":"quotes \" and \\ survive","body":"body","level":"info","cta":null,"voucher_campaign_id":null}],"active_until":1800003600}"#
        );
    }

    #[test]
    fn a_verification_failure_reason_never_carries_envelope_values() {
        for e in [
            AnnouncementsError::BadSignature,
            AnnouncementsError::InvalidHex,
            AnnouncementsError::InputTooLarge,
            AnnouncementsError::UnsupportedVersion { got: 9 },
        ] {
            let reason = describe(&e);
            assert!(
                !reason.is_empty() && !reason.contains(char::is_numeric),
                "a reason must not carry values from the envelope: {reason}"
            );
        }
    }

    #[test]
    fn freeing_a_null_table_is_a_no_op() {
        // SAFETY: null is the documented no-op input.
        unsafe { warren_announcements_free(std::ptr::null_mut()) };
    }

    mod v3 {
        use std::cell::RefCell;
        use std::collections::HashMap;

        use warren_discovery_core::suite_types::SigningKey as AnchorKey;
        use warren_discovery_core::{
            AnnouncementsV3, NoticesV3, sign_announcements_v3, sign_notices_v3,
        };
        use warren_product_env::followed::test_helpers::{
            MemoryStore, composite, follower, follower_seen,
        };

        use super::*;

        fn announcements_v3(key: &AnchorKey, headline: &str) -> String {
            let signed = sign_announcements_v3(
                &AnnouncementsV3 {
                    announcements: vec![announcement("v3", headline)],
                    generation: 3,
                    signed_at: NOW,
                    expires_at: NOW + 3600,
                },
                &[key],
            )
            .expect("signed announcements");
            serde_json::to_string(&signed).expect("an envelope")
        }

        /// One read over an API answering `v3` on the `/v3` route, the legacy
        /// envelope on the legacy route and `404` on any other path; with the
        /// paths it was asked.
        async fn read_with(key: &AnchorKey, v3: (u16, String)) -> (Read, Vec<String>) {
            let pin = pin();
            read_under(follower(key, None), v3, Ok(&[pin.as_str()])).await
        }

        /// [`read_with`] under `follower`, which a test reuses across reads,
        /// and `pins`.
        async fn read_under(
            follower: &AnchorFollower,
            v3: (u16, String),
            pins: Result<&[&str], UnprovisionedAnchor>,
        ) -> (Read, Vec<String>) {
            let answers = HashMap::from([
                (
                    ANNOUNCEMENTS_PATH_V3.to_owned(),
                    Answer::Http {
                        status: v3.0,
                        body: v3.1,
                    },
                ),
                (
                    LEGACY_PATH.to_owned(),
                    Answer::Http {
                        status: 200,
                        body: signed(vec![announcement("v1", "from v1")], 1, NOW + 3600),
                    },
                ),
            ]);
            let asked = RefCell::new(Vec::new());
            let get = |path: String| {
                asked.borrow_mut().push(path.clone());
                let answer = answers.get(&path).cloned().unwrap_or(Answer::Http {
                    status: 404,
                    body: String::new(),
                });
                async move { answer }
            };
            let verifier = Mutex::new(AnnouncementsVerifier::new());
            let read = read(&verifier, Some(follower), &get, pins, NOW, None).await;
            (read, asked.into_inner())
        }

        fn ids(read: &Read) -> Vec<String> {
            read.verified
                .iter()
                .flat_map(|verified| verified.announcements.iter().map(|a| a.id.clone()))
                .collect()
        }

        #[tokio::test]
        async fn the_v3_announcements_reach_swift_and_the_legacy_route_is_never_asked() {
            let key = composite(1);

            let (read, asked) = read_with(&key, (200, announcements_v3(&key, "from v3"))).await;

            assert_eq!(read.fetch, "ok");
            assert_eq!(ids(&read), ["v3"]);
            assert!(!asked.iter().any(|path| path == LEGACY_PATH));
            let json = serde_json::to_string(&read).expect("serialize");
            assert!(
                json.starts_with(r#"{"fetch":"ok","announcements":[{"id":"v3","#)
                    && json.ends_with(r#""active_until":1800003600}"#),
                "the table Swift decodes: {json}"
            );
        }

        #[tokio::test]
        async fn a_v3_set_older_than_the_one_held_is_refused_and_sets_no_mark() {
            let key = composite(1);
            let seen = MemoryStore::default();
            let follower = follower_seen(&key, Box::new(seen.clone()));
            let pin = pin();
            // A legacy set of generation 5 is held; the `/v3` copy is 3.
            let verifier = Mutex::new(AnnouncementsVerifier::new());
            assert!(
                verifier
                    .lock()
                    .expect("verifier")
                    .accept(
                        &signed(vec![announcement("held", "held")], 5, NOW + 3600),
                        &[pin.as_str()],
                        NOW,
                        None,
                    )
                    .is_some()
            );
            let v3 = announcements_v3(&key, "older");
            let get = |path: String| {
                let answer = if path == ANNOUNCEMENTS_PATH_V3 {
                    Answer::Http {
                        status: 200,
                        body: v3.clone(),
                    }
                } else {
                    Answer::Http {
                        status: 404,
                        body: String::new(),
                    }
                };
                async move { answer }
            };

            let read = read(
                &verifier,
                Some(follower),
                &get,
                Ok(&[pin.as_str()]),
                NOW,
                None,
            )
            .await;

            assert_eq!(read.fetch, "rejected");
            assert!(
                !follower.has_seen(ANNOUNCEMENTS_PATH_V3),
                "a rolled-back set is refused inside its verification, before any mark"
            );
            assert_eq!(seen.routes(), None);
        }

        #[tokio::test]
        async fn a_404_on_v3_reads_the_legacy_route() {
            let key = composite(1);

            let (read, _) = read_with(&key, (404, String::new())).await;

            assert_eq!(read.fetch, "ok");
            assert_eq!(ids(&read), ["v1"]);
        }

        /// The marks file in the App Group container, found damaged at start,
        /// heals to every route marked: the library starts, a `404` on the
        /// `/v3` announcements is refused, and the legacy route is never
        /// asked.
        #[tokio::test]
        async fn a_damaged_marks_file_heals_and_a_404_on_v3_never_reads_the_legacy_route() {
            use warren_product_env::followed::AnchorStore as _;
            use warren_product_env::followed::test_helpers::{
                ALL_ROUTES_MARKED, Damage, capture_warnings, damaged_seen_store,
            };
            let key = composite(1);
            let pin = pin();
            for damage in Damage::ALL {
                let (_dir, store) = damaged_seen_store(damage);
                let (follower, warnings) =
                    capture_warnings(|| follower_seen(&key, Box::new(store.clone())));

                let (read, asked) =
                    read_under(follower, (404, String::new()), Ok(&[pin.as_str()])).await;

                assert_eq!(read.fetch, "rejected", "{damage:?}");
                assert!(ids(&read).is_empty(), "{damage:?}");
                assert!(!asked.iter().any(|path| path == LEGACY_PATH), "{damage:?}");
                assert_eq!(warnings.len(), 1, "{damage:?}: {warnings:?}");
                assert_eq!(
                    store.load().as_deref(),
                    Some(ALL_ROUTES_MARKED),
                    "{damage:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_build_with_no_pinned_key_hands_swift_a_v3_set_and_refuses_a_legacy_body() {
            let key = composite(1);
            let unpinned = || {
                warren_product_env::ProductEnv::Prod
                    .server_keys()
                    .map(warren_product_env::PinnedKeys::keys)
            };
            assert!(unpinned().is_err(), "the prod build pins no server key yet");

            let (shown, _) = read_under(
                follower(&key, None),
                (200, announcements_v3(&key, "from v3")),
                unpinned(),
            )
            .await;
            let (refused, asked) =
                read_under(follower(&key, None), (404, String::new()), unpinned()).await;

            assert_eq!(shown.fetch, "ok");
            assert_eq!(ids(&shown), ["v3"]);
            assert!(asked.iter().any(|path| path == LEGACY_PATH));
            assert_eq!(refused, Read::refused());
        }

        #[tokio::test]
        async fn a_404_after_a_verified_v3_set_is_refused_and_never_reads_the_legacy_route() {
            let key = composite(1);
            let follower = follower(&key, None);
            let pin = pin();
            let (served, _) = read_under(
                follower,
                (200, announcements_v3(&key, "from v3")),
                Ok(&[pin.as_str()]),
            )
            .await;
            assert_eq!(ids(&served), ["v3"]);

            let (read, asked) =
                read_under(follower, (404, String::new()), Ok(&[pin.as_str()])).await;

            assert_eq!(read, Read::refused());
            assert!(!asked.iter().any(|path| path == LEGACY_PATH));
        }

        #[tokio::test]
        async fn a_refused_v3_answer_hands_swift_nothing_and_never_reads_the_legacy_route() {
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
                ("a 500", 500, String::new(), Read::unanswered()),
                ("a 503", 503, String::new(), Read::unanswered()),
                (
                    "a changed body",
                    200,
                    announcements_v3(&key, "from v3").replace("from v3", "phish v3"),
                    Read::refused(),
                ),
                (
                    "a foreign signer",
                    200,
                    announcements_v3(&composite(9), "from v3"),
                    Read::refused(),
                ),
                ("another schema", 200, other_schema, Read::refused()),
            ];
            for (case, status, body, expected) in cases {
                let (read, asked) = read_with(&key, (status, body)).await;

                assert_eq!(read, expected, "{case}");
                assert!(
                    !asked.iter().any(|path| path == LEGACY_PATH),
                    "{case}: the legacy route is not read"
                );
            }
        }

        #[test]
        fn the_read_swift_decodes_carries_its_class_beside_the_set() {
            let refused = serde_json::to_string(&Read::refused()).expect("serialize");
            let unanswered = serde_json::to_string(&Read::unanswered()).expect("serialize");

            assert_eq!(refused, r#"{"fetch":"rejected"}"#);
            assert_eq!(unanswered, r#"{"fetch":"transport"}"#);
        }
    }
}

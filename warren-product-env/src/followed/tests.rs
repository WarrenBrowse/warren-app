use std::collections::HashMap;
use std::sync::Mutex;

use futures::executor::block_on;
use warren_contract::envelope::EnvelopeError;
use warren_contract::product::Anchor;
use warren_contract::v3_read::{FollowError, Followed, V3Read, V3Refusal};
use warren_discovery_core::suite_types::SigningKey;
use warren_discovery_core::{
    AnnouncementsV3, NOTICES_PATH_V3, NoticesV3, VerifiedNotices, sign_announcements_v3,
    sign_notices_v3, verify_notices_v3,
};

use super::test_helpers::{MemoryStore, SUCCESSION_PATH, chain, composite, shipped, statement};
use super::{AnchorFollower, AnchorStore, Answer, FileStore, STORE_MAX_BYTES, Unanswered};

/// The text of a floors store holding the generation of each route of
/// `floors`, every one taken under the shipped test anchor (generation 1).
fn floors_under_shipped(floors: &[(&str, u64)]) -> String {
    super::floors_text(
        &floors
            .iter()
            .map(|&(route, generation)| {
                (
                    route.to_owned(),
                    super::Floor {
                        anchors: vec![1],
                        generation,
                    },
                )
            })
            .collect(),
    )
}

const NOW: u64 = 1_800_000_000;

fn notices(generation: u64, signer: &SigningKey) -> String {
    serde_json::to_string(
        &sign_notices_v3(
            &NoticesV3 {
                notices: Vec::new(),
                generation,
                signed_at: NOW,
                expires_at: NOW + 60,
            },
            &[signer],
        )
        .expect("signed notices"),
    )
    .expect("an envelope")
}

fn ok(body: String) -> Answer {
    Answer::Http { status: 200, body }
}

fn status(status: u16) -> Answer {
    Answer::Http {
        status,
        body: String::new(),
    }
}

/// An API whose answers a test sets by path, recording what it was asked.
#[derive(Default)]
struct Api {
    answers: Mutex<HashMap<String, Answer>>,
    asked: Mutex<Vec<String>>,
}

impl Api {
    fn serve(&self, path: &str, answer: Answer) {
        self.answers
            .lock()
            .expect("answers")
            .insert(path.to_owned(), answer);
    }

    fn answer(&self, path: String) -> Answer {
        let answer = self
            .answers
            .lock()
            .expect("answers")
            .get(&path)
            .cloned()
            .unwrap_or_else(|| status(404));
        self.asked.lock().expect("asked").push(path);
        answer
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }
}

fn get(api: &Api) -> impl Fn(String) -> futures::future::Ready<Answer> + '_ {
    move |path| futures::future::ready(api.answer(path))
}

fn unstored(key: &SigningKey) -> AnchorFollower {
    AnchorFollower::new(shipped(key), Anchor::ServerKey, None)
}

fn read_notices(
    follower: &AnchorFollower,
    api: &Api,
) -> Result<V3Read<VerifiedNotices, EnvelopeError>, Unanswered> {
    block_on(follower.read(&get(api), NOTICES_PATH_V3, verify_notices_v3))
}

#[test]
fn a_document_signed_under_the_anchor_held_verifies() {
    let key = composite(1);
    let follower = unstored(&key);
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

    let read = read_notices(&follower, &api);

    assert!(matches!(read, Ok(V3Read::Verified(n)) if n.generation == 4));
}

#[test]
fn a_404_falls_back_to_the_legacy_route() {
    let follower = unstored(&composite(1));
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, status(404));

    assert!(matches!(
        read_notices(&follower, &api),
        Ok(V3Read::FallBack)
    ));
}

#[test]
fn another_status_is_a_refusal_and_never_a_fallback() {
    let follower = unstored(&composite(1));
    let api = Api::default();
    for code in [500, 503, 403, 304] {
        api.serve(NOTICES_PATH_V3, status(code));

        let read = read_notices(&follower, &api);

        assert!(
            matches!(read, Ok(V3Read::Refused(V3Refusal::Status(s))) if s == code),
            "{code}"
        );
    }
}

#[test]
fn a_forged_document_is_refused_and_never_falls_back() {
    let key = composite(1);
    let follower = unstored(&key);
    let api = Api::default();
    let changed = notices(4, &key).replace("\\\"generation\\\":4", "\\\"generation\\\":5");
    assert_ne!(changed, notices(4, &key), "the body was changed");
    let foreign = notices(4, &composite(9));
    let other_schema = serde_json::to_string(
        &sign_announcements_v3(
            &AnnouncementsV3 {
                announcements: Vec::new(),
                generation: 4,
                signed_at: NOW,
                expires_at: NOW + 60,
            },
            &[&key],
        )
        .expect("signed announcements"),
    )
    .expect("an envelope");
    for (name, body) in [
        ("changed body", changed),
        ("foreign signer", foreign),
        ("other schema", other_schema),
        ("not an envelope", "{}".to_owned()),
    ] {
        api.serve(NOTICES_PATH_V3, ok(body));

        let read = read_notices(&follower, &api);

        assert!(
            matches!(read, Ok(V3Read::Refused(V3Refusal::Document(_)))),
            "{name}"
        );
    }
}

#[test]
fn a_read_with_no_http_answer_is_neither_a_fallback_nor_a_refusal() {
    let follower = unstored(&composite(1));
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, Answer::Unanswered);

    assert_eq!(read_notices(&follower, &api).err(), Some(Unanswered));
}

#[test]
fn the_chain_is_asked_for_once_at_start_before_the_first_read() {
    let key = composite(1);
    let follower = unstored(&key);
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

    let _ = read_notices(&follower, &api);
    let _ = read_notices(&follower, &api);

    assert_eq!(
        api.asked(),
        [SUCCESSION_PATH, NOTICES_PATH_V3, NOTICES_PATH_V3],
        "the chain first, once, then each read alone"
    );
}

#[test]
fn a_chain_unanswered_at_start_is_asked_for_again_at_the_next_read() {
    let key = composite(1);
    let follower = unstored(&key);
    let api = Api::default();
    api.serve(SUCCESSION_PATH, Answer::Unanswered);
    api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
    let _ = read_notices(&follower, &api);
    api.serve(SUCCESSION_PATH, status(404));

    let _ = read_notices(&follower, &api);

    assert_eq!(
        api.asked(),
        [
            SUCCESSION_PATH,
            NOTICES_PATH_V3,
            SUCCESSION_PATH,
            NOTICES_PATH_V3
        ]
    );
}

#[test]
fn a_document_of_the_successor_verifies_once_its_chain_is_followed_and_saved() {
    let (first, second) = (composite(1), composite(2));
    let store = MemoryStore::default();
    let follower = AnchorFollower::new(
        shipped(&first),
        Anchor::ServerKey,
        Some(Box::new(store.clone())),
    );
    let api = Api::default();
    // The chain is not served yet at start: the anchor stays at generation 1.
    api.serve(NOTICES_PATH_V3, ok(notices(4, &first)));
    let _ = read_notices(&follower, &api);
    let rotation = statement(2, &second, &first);
    api.serve(SUCCESSION_PATH, ok(chain(std::slice::from_ref(&rotation))));
    api.serve(NOTICES_PATH_V3, ok(notices(5, &second)));

    let read = read_notices(&follower, &api);

    assert!(
        matches!(read, Ok(V3Read::Verified(n)) if n.generation == 5),
        "verified once more under the anchor reached"
    );
    assert_eq!(follower.generation(), 2);
    assert_eq!(
        store.saved(),
        Some(vec![rotation]),
        "the statement that moved the anchor is saved"
    );
}

#[test]
fn a_document_refused_under_the_anchor_reached_stays_refused() {
    let follower = unstored(&composite(1));
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, ok(notices(5, &composite(9))));

    let read = read_notices(&follower, &api);

    assert!(matches!(read, Ok(V3Read::Refused(V3Refusal::Document(_)))));
    assert_eq!(follower.generation(), 1);
    assert_eq!(
        api.asked(),
        [SUCCESSION_PATH, NOTICES_PATH_V3, SUCCESSION_PATH],
        "the chain is asked for again after the refusal, and nothing moved"
    );
}

#[test]
fn the_anchor_reached_is_restored_from_the_store_at_start() {
    let (first, second) = (composite(1), composite(2));
    let store = MemoryStore::default();
    store.save(&chain(&[statement(2, &second, &first)]));

    let follower = AnchorFollower::new(shipped(&first), Anchor::ServerKey, Some(Box::new(store)));
    let api = Api::default();
    api.serve(NOTICES_PATH_V3, ok(notices(5, &second)));

    assert_eq!(follower.generation(), 2);
    assert!(
        matches!(read_notices(&follower, &api), Ok(V3Read::Verified(_))),
        "verified with no chain served"
    );
}

#[test]
fn a_later_shorter_chain_is_refused_and_the_anchor_and_store_keep_their_generation() {
    let (first, second, third) = (composite(1), composite(2), composite(3));
    let store = MemoryStore::default();
    let follower = AnchorFollower::new(
        shipped(&first),
        Anchor::ServerKey,
        Some(Box::new(store.clone())),
    );
    let api = Api::default();
    let full = [statement(2, &second, &first), statement(3, &third, &second)];
    api.serve(SUCCESSION_PATH, ok(chain(&full)));
    assert!(block_on(follower.follow(&get(&api))).advanced);
    assert_eq!(follower.generation(), 3);

    api.serve(SUCCESSION_PATH, ok(chain(&full[..1])));
    let followed = block_on(follower.follow(&get(&api)));

    assert_eq!(
        followed,
        Followed {
            advanced: false,
            refusal: Some(FollowError::Rollback { held: 3 }),
        }
    );
    assert_eq!(follower.generation(), 3);
    assert_eq!(
        store.saved().map(|saved| saved.len()),
        Some(2),
        "the store still holds the longer chain"
    );
}

#[test]
fn a_succession_route_answering_404_keeps_the_anchor_held() {
    let follower = unstored(&composite(1));
    let api = Api::default();

    assert_eq!(
        block_on(follower.follow(&get(&api))),
        Followed {
            advanced: false,
            refusal: None,
        }
    );
    assert_eq!(follower.generation(), 1);
}

#[test]
fn a_damaged_store_leaves_the_shipped_anchor() {
    let store = MemoryStore::default();
    store.save("not a chain");

    let follower = AnchorFollower::new(
        shipped(&composite(1)),
        Anchor::ServerKey,
        Some(Box::new(store)),
    );

    assert_eq!(follower.generation(), 1);
}

#[test]
fn the_beta_build_follows_its_server_anchor_from_the_shipped_generation() {
    let follower = AnchorFollower::shipped(crate::ProductEnv::Beta, Anchor::ServerKey, None)
        .expect("beta ships a current server key");

    assert_eq!(follower.generation(), 1);
    assert_eq!(follower.succession_path(), SUCCESSION_PATH);
}

#[test]
fn the_prod_build_follows_its_own_anchors_from_the_shipped_generation() {
    for anchor in [Anchor::ServerKey, Anchor::MultihopRoot] {
        let follower = AnchorFollower::shipped(crate::ProductEnv::Prod, anchor, None)
            .expect("prod ships a current key for each anchor");

        assert_eq!(follower.generation(), 1, "{anchor:?}");
    }
}

#[test]
fn a_file_store_reads_back_what_it_saved_and_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let store = FileStore::in_dir(dir.path(), Anchor::ServerKey);
    assert_eq!(store.load(), None);

    store.save("first");
    store.save("second");

    assert_eq!(store.load().as_deref(), Some("second"));
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["warren-anchor-server.json"]);
}

#[test]
fn a_file_store_ignores_a_file_larger_than_any_chain() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let store = FileStore::in_dir(dir.path(), Anchor::ServerKey);
    let too_large = usize::try_from(STORE_MAX_BYTES).expect("a size") + 1;
    std::fs::write(store.path(), vec![b'a'; too_large]).expect("a large file");

    assert_eq!(store.load(), None);
}

#[cfg(unix)]
#[test]
fn a_file_store_never_writes_through_a_link_planted_beside_it() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let elsewhere = tempfile::tempdir().expect("another directory");
    let target = elsewhere.path().join("target");
    std::fs::write(&target, "untouched").expect("a target");
    let store = FileStore::in_dir(dir.path(), Anchor::ServerKey);
    // Links planted in advance under the predictable temporary names
    // `<file>.json.tmp.<pid>`, for this process and for pid 1.
    for pid in [std::process::id(), 1] {
        let planted = store.path().with_extension(format!("json.tmp.{pid}"));
        std::os::unix::fs::symlink(&target, planted).expect("a planted link");
    }

    store.save("saved");

    assert_eq!(store.load().as_deref(), Some("saved"));
    assert_eq!(
        std::fs::read_to_string(&target).expect("the target"),
        "untouched"
    );
}

/// Two processes of one install (the iOS app and its tunnel extension)
/// merging one store file at the same instant: the second merge waits for
/// the first, and reads what it saved.
#[test]
fn two_merges_of_one_file_store_at_once_keep_both() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("warren-v3-floors-beta.json");
    let (first, second) = (FileStore::at(path.clone()), FileStore::at(path.clone()));
    let (entered, merging) = std::sync::mpsc::channel();
    let (finished, second_done) = std::sync::mpsc::channel::<()>();
    let first_merge = std::thread::spawn(move || {
        first.update(&mut |on_disk| {
            entered.send(()).expect("entered");
            // The second merge runs now, unless the lock holds it back.
            let _ = second_done.recv_timeout(std::time::Duration::from_millis(100));
            Some(format!("{}first,", on_disk.unwrap_or_default()))
        });
    });
    merging.recv().expect("the first merge started");

    second.update(&mut |on_disk| Some(format!("{}second,", on_disk.unwrap_or_default())));
    let _ = finished.send(());
    first_merge.join().expect("the first merge");

    assert_eq!(
        FileStore::at(path).load().as_deref(),
        Some("first,second,"),
        "neither merge drops what the other saved"
    );
}

/// The sticky `/v3` fallback: once a verified document was taken from a
/// route, a `404` there is a refusal.
mod sticky {
    use warren_discovery_core::ANNOUNCEMENTS_PATH_V3;

    use super::super::test_helpers::follower_seen;
    use super::super::{DocumentRead, read_document, state_scope};
    use super::*;
    use crate::ProductEnv;

    fn notices_expiring(expires_at: u64, signer: &SigningKey) -> String {
        serde_json::to_string(
            &sign_notices_v3(
                &NoticesV3 {
                    notices: Vec::new(),
                    generation: 4,
                    signed_at: NOW,
                    expires_at,
                },
                &[signer],
            )
            .expect("signed notices"),
        )
        .expect("an envelope")
    }

    fn document(follower: &AnchorFollower, api: &Api, path: &str) -> DocumentRead<VerifiedNotices> {
        block_on(read_document(
            Some(follower),
            &get(api),
            path,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW),
            |notices: &VerifiedNotices| notices.generation,
        ))
    }

    #[test]
    fn a_404_after_a_verified_document_is_refused_and_never_a_fallback() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
        assert!(matches!(
            read_notices(&follower, &api),
            Ok(V3Read::Verified(_))
        ));
        api.serve(NOTICES_PATH_V3, status(404));

        let read = read_notices(&follower, &api);
        let document = document(&follower, &api, NOTICES_PATH_V3);

        assert!(
            matches!(read, Ok(V3Read::Refused(V3Refusal::Withdrawn))),
            "{read:?}"
        );
        assert!(
            matches!(document, DocumentRead::Refused { status: None }),
            "{document:?}"
        );
    }

    #[test]
    fn a_refused_or_fallen_back_read_marks_nothing() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        for answer in [
            ok(notices(4, &composite(9))),
            status(500),
            status(404),
            ok(notices_expiring(NOW - 1, &key)),
        ] {
            api.serve(NOTICES_PATH_V3, answer);
            let _ = document(&follower, &api, NOTICES_PATH_V3);
        }

        assert!(!follower.has_seen(NOTICES_PATH_V3));
        api.serve(NOTICES_PATH_V3, status(404));
        assert!(matches!(
            document(&follower, &api, NOTICES_PATH_V3),
            DocumentRead::Legacy
        ));
    }

    #[test]
    fn a_lapsed_document_is_refused_and_marks_nothing() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices_expiring(NOW - 1, &key)));

        let read = document(&follower, &api, NOTICES_PATH_V3);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert!(!follower.has_seen(NOTICES_PATH_V3));
    }

    #[test]
    fn the_mark_of_one_route_leaves_another_falling_back() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
        let _ = document(&follower, &api, NOTICES_PATH_V3);

        api.serve(ANNOUNCEMENTS_PATH_V3, status(404));

        assert!(matches!(
            document(&follower, &api, ANNOUNCEMENTS_PATH_V3),
            DocumentRead::Legacy
        ));
        assert!(follower.has_seen(NOTICES_PATH_V3));
        assert!(!follower.has_seen(ANNOUNCEMENTS_PATH_V3));
    }

    #[test]
    fn the_mark_survives_a_restart_through_its_store() {
        let key = composite(1);
        let store = MemoryStore::default();
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
        let _ = document(
            follower_seen(&key, Box::new(store.clone())),
            &api,
            NOTICES_PATH_V3,
        );
        assert_eq!(store.routes(), Some(vec![NOTICES_PATH_V3.to_owned()]));

        let restarted = follower_seen(&key, Box::new(store.clone()));
        api.serve(NOTICES_PATH_V3, status(404));

        assert!(matches!(
            document(restarted, &api, NOTICES_PATH_V3),
            DocumentRead::Refused { status: None }
        ));
    }

    #[test]
    fn each_api_environment_keeps_its_marks_in_a_file_of_its_own() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let prod = FileStore::seen_in_dir(
            dir.path(),
            &state_scope(ProductEnv::Prod, ProductEnv::Prod.api_url()),
        );
        let beta = FileStore::seen_in_dir(
            dir.path(),
            &state_scope(ProductEnv::Beta, ProductEnv::Beta.api_url()),
        );
        let key = composite(1);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let _ = document(
            follower_seen(&key, Box::new(beta.clone())),
            &api,
            NOTICES_PATH_V3,
        );

        assert_ne!(prod.path(), beta.path());
        assert_eq!(beta.load().as_deref(), Some(r#"["/v3/notices"]"#));
        assert_eq!(prod.load(), None);
        assert!(
            follower_seen(&key, Box::new(beta.clone())).has_seen(NOTICES_PATH_V3),
            "a restart over the same file keeps the mark"
        );
    }

    #[test]
    fn the_installed_server_follower_restores_the_marks_kept_beside_its_anchor() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        FileStore::seen_in_dir(dir.path(), ProductEnv::Beta.name())
            .save(&format!(r#"["{NOTICES_PATH_V3}"]"#));

        let followers = super::super::followers_in(
            Some(dir.path()),
            ProductEnv::Beta,
            ProductEnv::Beta.api_url(),
        );

        let server = followers
            .server
            .as_ref()
            .expect("beta ships a composite server anchor");
        assert!(server.has_seen(NOTICES_PATH_V3));
        let root = followers
            .root
            .as_ref()
            .expect("beta ships a composite multi-hop root");
        assert!(
            !root.has_seen(NOTICES_PATH_V3),
            "the root follower lends its trust and keeps no mark"
        );
    }

    #[test]
    fn a_mark_another_process_overwrote_is_written_back_by_the_next_verified_read() {
        let key = composite(1);
        let store = MemoryStore::default();
        let follower = follower_seen(&key, Box::new(store.clone()));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
        let _ = document(follower, &api, NOTICES_PATH_V3);
        store.save(&format!(r#"["{ANNOUNCEMENTS_PATH_V3}"]"#));

        let _ = document(follower, &api, NOTICES_PATH_V3);

        let mut saved = store.routes().expect("the marks are saved");
        saved.sort();
        assert_eq!(
            saved,
            vec![ANNOUNCEMENTS_PATH_V3.to_owned(), NOTICES_PATH_V3.to_owned()]
        );
    }

    #[test]
    fn a_mark_another_process_saved_meanwhile_refuses_the_next_404() {
        let key = composite(1);
        let store = MemoryStore::default();
        let follower = follower_seen(&key, Box::new(store.clone()));
        store.save(&format!(r#"["{NOTICES_PATH_V3}"]"#));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, status(404));

        let read = document(follower, &api, NOTICES_PATH_V3);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
    }

    #[test]
    fn a_save_keeps_the_marks_another_process_saved_meanwhile() {
        let key = composite(1);
        let store = MemoryStore::default();
        let follower = follower_seen(&key, Box::new(store.clone()));
        store.save(&format!(r#"["{ANNOUNCEMENTS_PATH_V3}"]"#));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let _ = document(follower, &api, NOTICES_PATH_V3);

        let mut saved = store.routes().expect("the marks are saved");
        saved.sort();
        assert_eq!(
            saved,
            vec![ANNOUNCEMENTS_PATH_V3.to_owned(), NOTICES_PATH_V3.to_owned()]
        );
    }
}

/// A marks store that cannot be read heals to every `/v3` route marked: the
/// strictest state, rewritten whole, with one warning, and never a refusal of
/// the client.
mod heal {
    use warren_discovery_core::ANNOUNCEMENTS_PATH_V3;

    use super::super::test_helpers::{
        ALL_ROUTES_MARKED, DAMAGE_MARKER, DAMAGED_SCOPE, Damage, HEAL_WARNING, capture_warnings,
        damaged_seen_store, follower_seen,
    };
    use super::super::{DocumentRead, Stored, read_document};
    use super::*;

    fn document(follower: &AnchorFollower, api: &Api, path: &str) -> DocumentRead<VerifiedNotices> {
        block_on(read_document(
            Some(follower),
            &get(api),
            path,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW),
            |notices: &VerifiedNotices| notices.generation,
        ))
    }

    fn refused(read: &DocumentRead<VerifiedNotices>) -> bool {
        matches!(read, DocumentRead::Refused { status: None })
    }

    /// The warning of a heal names no file and quotes no stored byte.
    fn assert_redacted(warning: &str, dir: &std::path::Path) {
        for leak in [
            dir.to_string_lossy().as_ref(),
            "warren-v3-seen",
            DAMAGED_SCOPE,
            DAMAGE_MARKER,
            "damage-marker",
        ] {
            assert!(
                !warning.contains(leak),
                "the warning carries {leak:?}: {warning}"
            );
        }
    }

    /// The warnings of `warnings` that are heals.
    fn heals(warnings: &[String]) -> Vec<&String> {
        warnings
            .iter()
            .filter(|warning| *warning == HEAL_WARNING)
            .collect()
    }

    #[test]
    fn each_damaged_marks_store_heals_to_every_route_marked_and_the_client_starts() {
        let key = composite(1);
        for damage in Damage::ALL {
            let (dir, store) = damaged_seen_store(damage);

            let (follower, warnings) =
                capture_warnings(|| follower_seen(&key, Box::new(store.clone())));

            assert_eq!(warnings.len(), 1, "{damage:?}: {warnings:?}");
            assert_redacted(&warnings[0], dir.path());
            assert_eq!(
                store.load().as_deref(),
                Some(ALL_ROUTES_MARKED),
                "{damage:?}: rewritten whole"
            );
            let api = Api::default();
            for route in [NOTICES_PATH_V3, ANNOUNCEMENTS_PATH_V3, "/v3/exits"] {
                assert!(follower.has_seen(route), "{damage:?}: {route}");
                api.serve(route, status(404));
                let read = document(follower, &api, route);
                assert!(refused(&read), "{damage:?}: a 404 on {route}: {read:?}");
            }
            assert!(
                !follower.has_seen(SUCCESSION_PATH),
                "{damage:?}: a succession route is never marked"
            );
            api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
            assert!(
                matches!(
                    document(follower, &api, NOTICES_PATH_V3),
                    DocumentRead::Verified(_)
                ),
                "{damage:?}: the client reads on"
            );
            assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));

            let (restarted, warnings) =
                capture_warnings(|| follower_seen(&key, Box::new(store.clone())));
            assert!(warnings.is_empty(), "{damage:?}: a healed store is healthy");
            assert!(restarted.has_seen(ANNOUNCEMENTS_PATH_V3), "{damage:?}");
        }
    }

    #[test]
    fn a_file_larger_than_any_marks_store_heals_too() {
        let key = composite(1);
        let dir = tempfile::tempdir().expect("a temporary directory");
        let store = FileStore::seen_in_dir(dir.path(), DAMAGED_SCOPE);
        let routes = vec![NOTICES_PATH_V3; STORE_MAX_BYTES as usize / NOTICES_PATH_V3.len() + 1];
        std::fs::write(
            store.path(),
            serde_json::to_string(&routes).expect("a list"),
        )
        .expect("an oversized file");

        let (follower, warnings) =
            capture_warnings(|| follower_seen(&key, Box::new(store.clone())));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(follower.has_seen(ANNOUNCEMENTS_PATH_V3));
        assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));
    }

    #[test]
    fn only_the_exact_all_form_reads_as_every_route_marked() {
        let key = composite(1);
        for text in [
            r#"{"all_routes_marked":false}"#,
            r#"{"all_routes_marked":true,"routes":[]}"#,
            r#"{"all_routes_marked":1}"#,
            r#"["/v3/notices",3]"#,
            r#""/v3/notices""#,
        ] {
            let store = MemoryStore::default();
            store.save(text);

            let (follower, warnings) =
                capture_warnings(|| follower_seen(&key, Box::new(store.clone())));

            assert_eq!(warnings.len(), 1, "{text} is damage");
            assert!(follower.has_seen(ANNOUNCEMENTS_PATH_V3), "{text}");
            assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED), "{text}");
        }
    }

    #[test]
    fn a_healthy_store_is_left_as_it_is_and_warns_nothing() {
        let key = composite(1);
        for text in [
            format!(r#"["{NOTICES_PATH_V3}"]"#),
            ALL_ROUTES_MARKED.to_owned(),
        ] {
            let store = MemoryStore::default();
            store.save(&text);

            let (follower, warnings) =
                capture_warnings(|| follower_seen(&key, Box::new(store.clone())));
            let api = Api::default();
            api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
            let read = document(follower, &api, NOTICES_PATH_V3);

            assert!(warnings.is_empty(), "{text}: {warnings:?}");
            assert!(matches!(read, DocumentRead::Verified(_)), "{text}");
            assert_eq!(store.load(), Some(text.clone()), "{text}: unchanged");
            assert_eq!(
                follower.has_seen(ANNOUNCEMENTS_PATH_V3),
                text == ALL_ROUTES_MARKED,
                "{text}"
            );
        }
        let dir = tempfile::tempdir().expect("a temporary directory");
        let absent = FileStore::seen_in_dir(dir.path(), DAMAGED_SCOPE);
        let (follower, warnings) =
            capture_warnings(|| follower_seen(&key, Box::new(absent.clone())));
        assert!(warnings.is_empty(), "no file yet is no damage");
        assert!(!follower.has_seen(NOTICES_PATH_V3));
        assert!(!absent.path().exists(), "and nothing is written");
    }

    #[test]
    fn a_store_damaged_while_the_client_runs_heals_at_its_next_read() {
        let key = composite(1);
        let dir = tempfile::tempdir().expect("a temporary directory");
        let store = FileStore::seen_in_dir(dir.path(), DAMAGED_SCOPE);
        let follower = follower_seen(&key, Box::new(store.clone()));
        std::fs::write(store.path(), b"").expect("an emptied file");
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, status(404));

        let (read, warnings) = capture_warnings(|| document(follower, &api, NOTICES_PATH_V3));

        assert!(refused(&read), "{read:?}");
        // Beside the refusal of the `404`, which the read logs on its own.
        let heals = heals(&warnings);
        assert_eq!(heals.len(), 1, "{warnings:?}");
        assert_redacted(heals[0], dir.path());
        assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));
    }

    #[test]
    fn a_heal_never_drops_a_mark_this_process_holds() {
        let key = composite(1);
        let (dir, store) = damaged_seen_store(Damage::ZeroLength);
        std::fs::write(store.path(), format!(r#"["{ANNOUNCEMENTS_PATH_V3}"]"#))
            .expect("a healthy file");
        let follower = follower_seen(&key, Box::new(store.clone()));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));
        assert!(matches!(
            document(follower, &api, NOTICES_PATH_V3),
            DocumentRead::Verified(_)
        ));
        // Torn by a writer this build never was, after both marks were held.
        std::fs::write(store.path(), b"[\"/v3/noti").expect("a torn file");

        let (read, warnings) = capture_warnings(|| document(follower, &api, NOTICES_PATH_V3));

        assert!(matches!(read, DocumentRead::Verified(_)));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_redacted(&warnings[0], dir.path());
        assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));
        for route in [NOTICES_PATH_V3, ANNOUNCEMENTS_PATH_V3] {
            assert!(follower.has_seen(route), "{route}");
            assert!(
                follower_seen(&key, Box::new(store.clone())).has_seen(route),
                "{route}"
            );
        }
    }

    /// A store that reads healthy until the merge of a mark, where it cannot
    /// be read: damage met under the lock, by the write of a mark.
    struct DamagedAtTheMerge(MemoryStore);

    impl AnchorStore for DamagedAtTheMerge {
        fn load(&self) -> Option<String> {
            self.0.load()
        }

        fn save(&self, persisted: &str) {
            self.0.save(persisted);
        }

        fn update_stored(&self, merge: &mut dyn FnMut(Stored) -> Option<String>) {
            if let Some(text) = merge(Stored::Unreadable) {
                self.0.save(&text);
            }
        }
    }

    #[test]
    fn a_store_found_damaged_by_the_write_of_a_mark_heals() {
        let key = composite(1);
        let store = MemoryStore::default();
        store.save(&format!(r#"["{ANNOUNCEMENTS_PATH_V3}"]"#));
        let follower = follower_seen(&key, Box::new(DamagedAtTheMerge(store.clone())));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let (read, warnings) = capture_warnings(|| document(follower, &api, NOTICES_PATH_V3));

        assert!(matches!(read, DocumentRead::Verified(_)));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));
        assert!(follower.has_seen("/v3/exits"));
    }

    /// A store that can never be read nor written.
    struct Lost;

    impl AnchorStore for Lost {
        fn load(&self) -> Option<String> {
            None
        }

        fn stored(&self) -> Stored {
            Stored::Unreadable
        }

        fn save(&self, _persisted: &str) {}
    }

    #[test]
    fn a_store_that_cannot_be_rewritten_warns_once_and_holds_every_mark_for_the_process() {
        let key = composite(1);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let ((follower, reads), warnings) = capture_warnings(|| {
            let follower = follower_seen(&key, Box::new(Lost));
            let reads = [
                document(follower, &api, NOTICES_PATH_V3),
                document(follower, &api, NOTICES_PATH_V3),
            ];
            (follower, reads)
        });

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            reads
                .iter()
                .all(|read| matches!(read, DocumentRead::Verified(_)))
        );
        api.serve(ANNOUNCEMENTS_PATH_V3, status(404));
        assert!(refused(&document(follower, &api, ANNOUNCEMENTS_PATH_V3)));
    }

    /// A real file whose rewrite fails: a directory stands where the marks
    /// file goes, so no rename can replace it, root or not.
    #[test]
    fn a_file_store_whose_rewrite_fails_is_tried_once_and_warns_once_of_each() {
        let key = composite(1);
        let dir = tempfile::tempdir().expect("a temporary directory");
        let store = FileStore::seen_in_dir(dir.path(), DAMAGED_SCOPE);
        std::fs::create_dir(store.path()).expect("a directory in the file's place");
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let ((follower, reads), warnings) = capture_warnings(|| {
            let follower = follower_seen(&key, Box::new(store.clone()));
            let reads = [
                document(follower, &api, NOTICES_PATH_V3),
                document(follower, &api, NOTICES_PATH_V3),
                document(follower, &api, NOTICES_PATH_V3),
            ];
            (follower, reads)
        });

        assert!(
            reads
                .iter()
                .all(|read| matches!(read, DocumentRead::Verified(_)))
        );
        assert_eq!(heals(&warnings).len(), 1, "{warnings:?}");
        assert_eq!(
            warnings.len(),
            2,
            "the heal, and one failed save: {warnings:?}"
        );
        for warning in &warnings {
            assert_redacted(warning, dir.path());
        }
        assert!(store.path().is_dir());
        assert!(follower.has_seen(ANNOUNCEMENTS_PATH_V3));
    }

    /// A store that counts its writes.
    #[derive(Clone, Default)]
    struct Counted(MemoryStore, std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl AnchorStore for Counted {
        fn load(&self) -> Option<String> {
            self.0.load()
        }

        fn save(&self, persisted: &str) {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0.save(persisted);
        }
    }

    #[test]
    fn a_route_marked_on_a_healed_store_writes_nothing() {
        let key = composite(1);
        let store = Counted::default();
        store.0.save(ALL_ROUTES_MARKED);
        let follower = follower_seen(&key, Box::new(store.clone()));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let read = document(follower, &api, NOTICES_PATH_V3);

        assert!(matches!(read, DocumentRead::Verified(_)));
        assert_eq!(store.1.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(store.0.load().as_deref(), Some(ALL_ROUTES_MARKED));
    }

    /// A marks store another process writes too, which may only be written
    /// in a merge under the lock that process takes.
    struct MergedOnly(MemoryStore);

    impl AnchorStore for MergedOnly {
        fn load(&self) -> Option<String> {
            self.0.load()
        }

        fn save(&self, _persisted: &str) {
            panic!("a store another process writes too is written outside a merge");
        }

        fn update_stored(&self, merge: &mut dyn FnMut(Stored) -> Option<String>) {
            if let Some(text) = merge(self.0.stored()) {
                self.0.save(&text);
            }
        }
    }

    #[test]
    fn a_heal_is_written_in_a_merge() {
        let key = composite(1);
        let store = MemoryStore::default();
        store.save("[\"/v3/noti");

        let follower = follower_seen(&key, Box::new(MergedOnly(store.clone())));

        assert!(follower.has_seen(NOTICES_PATH_V3));
        assert_eq!(store.load().as_deref(), Some(ALL_ROUTES_MARKED));
    }
}

/// The generation floor of each `/v3` route: a document older than one
/// already taken from its route is refused inside the verification, and the
/// floor is kept beside the marks.
mod floors {
    use warren_discovery_core::ANNOUNCEMENTS_PATH_V3;

    use super::super::test_helpers::follower_kept;
    use super::super::{DocumentRead, read_document};
    use super::*;
    use crate::ProductEnv;

    fn document(follower: &AnchorFollower, api: &Api) -> DocumentRead<VerifiedNotices> {
        block_on(read_document(
            Some(follower),
            &get(api),
            NOTICES_PATH_V3,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW),
            |notices: &VerifiedNotices| notices.generation,
        ))
    }

    fn generation(read: &DocumentRead<VerifiedNotices>) -> Option<u64> {
        match read {
            DocumentRead::Verified(notices) => Some(notices.generation),
            _ => None,
        }
    }

    /// A store that answers its first load alone, as an iOS App Group file
    /// does once data protection locks it.
    #[derive(Debug, Default)]
    struct ReadOnce(Mutex<Option<String>>);

    impl AnchorStore for ReadOnce {
        fn load(&self) -> Option<String> {
            self.0.lock().expect("store").take()
        }

        fn save(&self, _persisted: &str) {}
    }

    /// A store whose loads answer `loads` in turn, the last one ever after,
    /// and which keeps what is saved apart: another process saving between
    /// two loads of this one.
    #[derive(Debug, Default)]
    struct Interleaved {
        loads: Mutex<Vec<String>>,
        saved: std::sync::Arc<Mutex<Option<String>>>,
    }

    impl AnchorStore for Interleaved {
        fn load(&self) -> Option<String> {
            let mut loads = self.loads.lock().expect("store");
            if loads.len() > 1 {
                Some(loads.remove(0))
            } else {
                loads.first().cloned()
            }
        }

        fn save(&self, persisted: &str) {
            *self.saved.lock().expect("store") = Some(persisted.to_owned());
        }
    }

    /// A store another process writes too, whose every write must be a
    /// merge under the lock that process takes
    /// ([`AnchorStore::update_stored`]).
    struct MergedOnly(MemoryStore);

    impl AnchorStore for MergedOnly {
        fn load(&self) -> Option<String> {
            self.0.load()
        }

        fn save(&self, _persisted: &str) {
            panic!("a store another process writes too is written outside a merge");
        }

        fn update_stored(&self, merge: &mut dyn FnMut(super::super::Stored) -> Option<String>) {
            if let Some(text) = merge(self.0.stored()) {
                self.0.save(&text);
            }
        }
    }

    #[test]
    fn the_marks_and_the_floors_are_written_in_a_merge() {
        let key = composite(1);
        let (seen, floors) = (MemoryStore::default(), MemoryStore::default());
        let follower = follower_kept(
            &key,
            Box::new(MergedOnly(seen.clone())),
            Box::new(MergedOnly(floors.clone())),
        );
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(9, &key)));

        assert_eq!(generation(&document(follower, &api)), Some(9));

        assert_eq!(seen.routes(), Some(vec![NOTICES_PATH_V3.to_owned()]));
        assert_eq!(
            floors.floors(),
            Some([(NOTICES_PATH_V3.to_owned(), 9)].into())
        );
    }

    #[test]
    fn a_floor_kept_by_a_reader_reads_back_and_rises_with_its_anchors() {
        let floor = super::super::Floor::new(vec![2, 1], 9);

        assert_eq!(
            super::super::Floor::parse(&floor.text()),
            Some(floor.clone())
        );
        assert_eq!(super::super::Floor::parse("9"), None);
        assert_eq!(floor.generation(), 9);
        let newer = super::super::Floor::new(vec![2, 2], 3);
        assert_eq!(floor.clone().raised(newer.clone()), newer);
        assert_eq!(newer.clone().raised(floor), newer);
    }

    #[test]
    fn a_reader_limit_binds_a_legacy_document_whatever_anchor_moved() {
        let mark = super::super::Floor::new(vec![1], 9);

        assert_eq!(mark.bound(Some(&[1])), 9, "a /v3 document under its anchor");
        assert_eq!(
            mark.bound(Some(&[2])),
            0,
            "a /v3 document past the rotation"
        );
        assert_eq!(
            mark.bound(None),
            9,
            "a legacy document, under pins no chain rotates"
        );
    }

    #[test]
    fn a_floor_another_process_saved_between_the_check_and_the_raise_is_kept() {
        let key = composite(1);
        let held = floors_under_shipped(&[(NOTICES_PATH_V3, 9)]);
        let meanwhile = floors_under_shipped(&[(ANNOUNCEMENTS_PATH_V3, 40), (NOTICES_PATH_V3, 9)]);
        // Loaded at start, by the floor check of the read, then by the raise.
        let floors = Interleaved {
            loads: Mutex::new(vec![held.clone(), held, meanwhile]),
            saved: std::sync::Arc::default(),
        };
        let saved_text = std::sync::Arc::clone(&floors.saved);
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(10, &key)));

        assert_eq!(generation(&document(follower, &api)), Some(10));

        let saved = MemoryStore::default();
        saved.save(
            saved_text
                .lock()
                .expect("store")
                .as_deref()
                .expect("a save"),
        );
        assert_eq!(
            saved.floors().expect("saved floors"),
            std::collections::BTreeMap::from([
                (ANNOUNCEMENTS_PATH_V3.to_owned(), 40),
                (NOTICES_PATH_V3.to_owned(), 10),
            ]),
            "the floor the other process saved is written back with the raise"
        );
    }

    #[test]
    fn a_document_older_than_one_taken_between_the_check_and_the_raise_is_refused() {
        let key = composite(1);
        let before = floors_under_shipped(&[(NOTICES_PATH_V3, 9)]);
        let meanwhile = floors_under_shipped(&[(NOTICES_PATH_V3, 11)]);
        // Loaded at start, by the floor check of the read, then by the raise.
        let floors = Interleaved {
            loads: Mutex::new(vec![before.clone(), before, meanwhile]),
            saved: std::sync::Arc::default(),
        };
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(10, &key)));

        let read = document(follower, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "generation 11 was taken meanwhile: {read:?}"
        );
        assert_eq!(follower.floor(NOTICES_PATH_V3), 11);
    }

    /// The recovery within one process: the floor the compromised key's
    /// document set is released by the chain a later document makes it
    /// follow.
    #[test]
    fn a_floor_taken_in_this_process_binds_no_more_once_the_anchor_moved_on() {
        let (first, second) = (composite(1), composite(2));
        let follower = follower_kept(
            &first,
            Box::new(MemoryStore::default()),
            Box::new(MemoryStore::default()),
        );
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(u64::MAX - 1, &first)));
        assert_eq!(generation(&document(follower, &api)), Some(u64::MAX - 1));
        // The operator rotates the anchor; the next document is the new key's.
        api.serve(SUCCESSION_PATH, ok(chain(&[statement(2, &second, &first)])));
        api.serve(NOTICES_PATH_V3, ok(notices(5, &second)));

        assert_eq!(generation(&document(follower, &api)), Some(5));
        assert_eq!(follower.generation(), 2);
    }

    /// A marks store that has the follower given follow its chain while the
    /// first route is marked: another read of the process moving the anchor
    /// on between the verification of a document and the raise of its floor.
    struct FollowsWhileMarking {
        marks: MemoryStore,
        follower: std::sync::Arc<std::sync::OnceLock<&'static AnchorFollower>>,
        api: &'static Api,
        chain: String,
        followed: std::sync::atomic::AtomicBool,
    }

    impl AnchorStore for FollowsWhileMarking {
        fn load(&self) -> Option<String> {
            self.marks.load()
        }

        fn save(&self, persisted: &str) {
            self.marks.save(persisted);
            if let Some(follower) = self.follower.get()
                && !self
                    .followed
                    .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                self.api.serve(SUCCESSION_PATH, ok(self.chain.clone()));
                let followed = futures::FutureExt::now_or_never(follower.follow(&get(self.api)));
                assert!(followed.is_some_and(|followed| followed.advanced));
            }
        }
    }

    /// The floor of a document is taken under the anchors it verified under:
    /// one verified under the retired key while another read followed the
    /// chain binds nothing under the new anchor.
    #[test]
    fn a_floor_is_taken_under_the_anchors_its_document_verified_under() {
        let (first, second) = (composite(1), composite(2));
        let api: &'static Api = Box::leak(Box::default());
        let floors = MemoryStore::default();
        let slot = std::sync::Arc::new(std::sync::OnceLock::new());
        let marks = FollowsWhileMarking {
            marks: MemoryStore::default(),
            follower: std::sync::Arc::clone(&slot),
            api,
            chain: chain(&[statement(2, &second, &first)]),
            followed: std::sync::atomic::AtomicBool::new(false),
        };
        let follower = follower_kept(&first, Box::new(marks), Box::new(floors));
        slot.set(follower).expect("one follower");
        // Asked for at start: the anchor has not rotated yet.
        api.serve(SUCCESSION_PATH, status(404));
        api.serve(NOTICES_PATH_V3, ok(notices(u64::MAX - 1, &first)));
        assert_eq!(generation(&document(follower, api)), Some(u64::MAX - 1));
        assert_eq!(follower.generation(), 2, "the chain was followed meanwhile");

        api.serve(NOTICES_PATH_V3, ok(notices(5, &second)));

        assert_eq!(
            generation(&document(follower, api)),
            Some(5),
            "the floor of the retired key binds nothing under the new anchor"
        );
    }

    /// The recovery from a compromised key: its holder signed a document of
    /// an inflated generation, the client took it, and the operator rotated
    /// the anchor. The floor that document set binds no more once the client
    /// followed the chain, and a process still on the old anchor cannot write
    /// it back over the new one.
    #[test]
    fn a_floor_set_before_the_anchor_moved_on_binds_no_more() {
        let (first, second) = (composite(1), composite(2));
        let floors = MemoryStore::default();
        floors.save(&floors_under_shipped(&[(NOTICES_PATH_V3, u64::MAX)]));
        let follower = follower_kept(
            &first,
            Box::new(MemoryStore::default()),
            Box::new(floors.clone()),
        );
        let api = Api::default();
        api.serve(SUCCESSION_PATH, ok(chain(&[statement(2, &second, &first)])));
        api.serve(NOTICES_PATH_V3, ok(notices(5, &second)));

        assert_eq!(
            generation(&document(follower, &api)),
            Some(5),
            "the floor set under the retired anchor is left behind"
        );
        assert_eq!(
            floors.floors(),
            Some([(NOTICES_PATH_V3.to_owned(), 5)].into())
        );

        // A process still on the old anchor saves its floor again.
        floors.save(&floors_under_shipped(&[(NOTICES_PATH_V3, u64::MAX)]));
        api.serve(NOTICES_PATH_V3, ok(notices(6, &second)));
        assert_eq!(generation(&document(follower, &api)), Some(6));
        api.serve(NOTICES_PATH_V3, ok(notices(4, &second)));
        assert!(
            matches!(
                document(follower, &api),
                DocumentRead::Refused { status: None }
            ),
            "the floor taken under the new anchor holds"
        );
    }

    #[test]
    fn a_floor_restored_at_start_holds_once_its_store_cannot_be_read() {
        let key = composite(1);
        let floors = ReadOnce(Mutex::new(Some(floors_under_shipped(&[(
            NOTICES_PATH_V3,
            9,
        )]))));
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(8, &key)));

        let read = document(follower, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
    }

    #[test]
    fn a_document_older_than_one_taken_from_its_route_is_refused() {
        let key = composite(1);
        let (seen, floors) = (MemoryStore::default(), MemoryStore::default());
        let follower = follower_kept(&key, Box::new(seen), Box::new(floors.clone()));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(9, &key)));
        assert_eq!(generation(&document(follower, &api)), Some(9));
        api.serve(NOTICES_PATH_V3, ok(notices(8, &key)));

        let read = document(follower, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert_eq!(follower.floor(NOTICES_PATH_V3), 9);
        assert_eq!(
            floors.floors(),
            Some([(NOTICES_PATH_V3.to_owned(), 9)].into())
        );
    }

    #[test]
    fn a_rolled_back_document_sets_no_mark() {
        let key = composite(1);
        let floors = MemoryStore::default();
        floors.save(&floors_under_shipped(&[(NOTICES_PATH_V3, 9)]));
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(8, &key)));

        let read = document(follower, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert!(!follower.has_seen(NOTICES_PATH_V3));
        api.serve(NOTICES_PATH_V3, status(404));
        assert!(matches!(document(follower, &api), DocumentRead::Legacy));
    }

    #[test]
    fn the_same_generation_served_again_is_taken() {
        let key = composite(1);
        let follower = follower_kept(
            &key,
            Box::new(MemoryStore::default()),
            Box::new(MemoryStore::default()),
        );
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(9, &key)));
        let _ = document(follower, &api);

        assert_eq!(generation(&document(follower, &api)), Some(9));
    }

    #[test]
    fn the_floor_survives_a_restart_through_its_store() {
        let key = composite(1);
        let (seen, floors) = (MemoryStore::default(), MemoryStore::default());
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(9, &key)));
        let _ = document(
            follower_kept(&key, Box::new(seen.clone()), Box::new(floors.clone())),
            &api,
        );

        let restarted = follower_kept(&key, Box::new(seen), Box::new(floors));
        api.serve(NOTICES_PATH_V3, ok(notices(8, &key)));

        assert!(matches!(
            document(restarted, &api),
            DocumentRead::Refused { status: None }
        ));
    }

    #[test]
    fn a_refused_document_raises_no_floor() {
        let key = composite(1);
        let floors = MemoryStore::default();
        let follower = follower_kept(
            &key,
            Box::new(MemoryStore::default()),
            Box::new(floors.clone()),
        );
        let api = Api::default();
        for refused in [notices(12, &composite(9)), {
            let expired = NoticesV3 {
                notices: Vec::new(),
                generation: 12,
                signed_at: NOW - 120,
                expires_at: NOW - 60,
            };
            serde_json::to_string(&sign_notices_v3(&expired, &[&key]).expect("signed"))
                .expect("an envelope")
        }] {
            api.serve(NOTICES_PATH_V3, ok(refused));
            let _ = document(follower, &api);
        }

        assert_eq!(follower.floor(NOTICES_PATH_V3), 0);
        assert_eq!(floors.load(), None);
        api.serve(NOTICES_PATH_V3, ok(notices(5, &key)));
        assert_eq!(generation(&document(follower, &api)), Some(5));
    }

    #[test]
    fn the_floor_of_one_route_leaves_another_free() {
        let key = composite(1);
        let floors = MemoryStore::default();
        floors.save(&floors_under_shipped(&[(ANNOUNCEMENTS_PATH_V3, 40)]));
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(5, &key)));

        assert_eq!(generation(&document(follower, &api)), Some(5));
        assert_eq!(follower.floor(ANNOUNCEMENTS_PATH_V3), 40);
    }

    #[test]
    fn a_save_keeps_the_floors_another_process_saved_meanwhile() {
        let key = composite(1);
        let floors = MemoryStore::default();
        let follower = follower_kept(
            &key,
            Box::new(MemoryStore::default()),
            Box::new(floors.clone()),
        );
        floors.save(&floors_under_shipped(&[
            (ANNOUNCEMENTS_PATH_V3, 40),
            (NOTICES_PATH_V3, 11),
        ]));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(9, &key)));

        let read = document(follower, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "a floor another process raised meanwhile holds: {read:?}"
        );
        api.serve(NOTICES_PATH_V3, ok(notices(12, &key)));
        assert_eq!(generation(&document(follower, &api)), Some(12));
        assert_eq!(
            floors.floors(),
            Some(
                [
                    (ANNOUNCEMENTS_PATH_V3.to_owned(), 40),
                    (NOTICES_PATH_V3.to_owned(), 12)
                ]
                .into()
            )
        );
    }

    #[test]
    fn a_damaged_floor_store_counts_as_no_floor() {
        let key = composite(1);
        let floors = MemoryStore::default();
        floors.save("not a map");
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(3, &key)));

        assert_eq!(generation(&document(follower, &api)), Some(3));
    }

    #[test]
    fn floors_of_another_version_count_as_no_floor() {
        let kept = super::super::parse_floors(&floors_under_shipped(&[(NOTICES_PATH_V3, 9)]))
            .expect("this build's floors");
        assert_eq!(kept.len(), 1);
        for version in [
            serde_json::json!(0),
            serde_json::json!(2),
            serde_json::json!("1"),
        ] {
            let text = serde_json::json!({
                "version": version,
                "floors": { NOTICES_PATH_V3: { "anchors": [1], "generation": 9 } },
            });

            assert_eq!(
                super::super::parse_floors(&text.to_string()),
                None,
                "{text}"
            );
        }
    }

    #[test]
    fn a_floor_entry_no_read_could_have_set_is_left_out() {
        let text = serde_json::json!({
            "version": 1,
            "floors": {
                NOTICES_PATH_V3: { "anchors": [1], "generation": 9 },
                "/v1/notices": { "anchors": [1], "generation": 9 },
                "/v3/notices?x=1": { "anchors": [1], "generation": 9 },
                "/v3/notices#x": { "anchors": [1], "generation": 9 },
                "/v3/a": { "anchors": [1, 1, 1, 1, 1], "generation": 9 },
                "/v3/b": { "anchors": [1], "generation": -1 },
                "/v3/c": { "anchors": [1], "generation": 9.5 },
                "/v3/d": { "anchors": [-1], "generation": 9 },
                "/v3/e": { "generation": 9 },
                "/v3/f": { "anchors": [1, 1, 1, 1], "generation": 9 },
            },
        });

        let floors = super::super::parse_floors(&text.to_string()).expect("the floors");

        assert_eq!(
            floors.keys().map(String::as_str).collect::<Vec<_>>(),
            ["/v3/f", NOTICES_PATH_V3]
        );
    }

    #[test]
    fn a_floor_binds_while_no_anchor_moved_past_it() {
        let floor = super::super::Floor {
            anchors: vec![2, 1],
            generation: 9,
        };

        assert_eq!(floor.under(&[2, 1]), 9);
        assert_eq!(
            floor.under(&[1, 1]),
            9,
            "a process behind on the server anchor"
        );
        assert_eq!(floor.under(&[1, 2]), 0, "the root moved past it");
        assert_eq!(floor.under(&[3, 1]), 0, "the server anchor moved past it");
        assert_eq!(floor.under(&[2]), 0, "taken under other anchors");
        assert_eq!(floor.under(&[2, 1, 1]), 0, "taken under other anchors");
    }

    #[test]
    fn the_installed_server_follower_restores_the_floors_kept_beside_its_anchor() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        FileStore::floors_in_dir(dir.path(), ProductEnv::Beta.name())
            .save(&floors_under_shipped(&[(NOTICES_PATH_V3, 9)]));

        let followers = super::super::followers_in(
            Some(dir.path()),
            ProductEnv::Beta,
            ProductEnv::Beta.api_url(),
        );

        let server = followers
            .server
            .as_ref()
            .expect("beta ships a composite server anchor");
        assert_eq!(server.floor(NOTICES_PATH_V3), 9);
    }
}

/// The marks and floors of one API never answer for another.
mod scope {
    use super::super::state_scope;
    use super::*;
    use crate::ProductEnv;

    #[test]
    fn the_compiled_api_is_kept_under_the_environment_name_and_any_other_apart() {
        let beta = ProductEnv::Beta;

        let compiled = state_scope(beta, beta.api_url());
        let slashed = state_scope(beta, &format!("{}/", beta.api_url()));
        let overridden = state_scope(beta, "https://api.dev.example");
        let other = state_scope(beta, "https://api.other.example");

        assert_eq!(compiled, "beta");
        assert_eq!(slashed, "beta", "a trailing slash names the same API");
        assert!(overridden.starts_with("beta-api-"), "{overridden}");
        assert_ne!(overridden, other);
        assert_eq!(
            overridden,
            state_scope(beta, "https://api.dev.example/"),
            "the same base keeps the same name"
        );
        assert!(
            !overridden.contains("dev.example"),
            "the file name does not spell the host"
        );
    }

    #[test]
    fn followers_installed_for_another_api_restore_none_of_the_compiled_apis_state() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let beta = ProductEnv::Beta;
        FileStore::seen_in_dir(dir.path(), beta.name()).save(&format!(r#"["{NOTICES_PATH_V3}"]"#));
        FileStore::floors_in_dir(dir.path(), beta.name())
            .save(&floors_under_shipped(&[(NOTICES_PATH_V3, 9)]));

        let overridden =
            super::super::followers_in(Some(dir.path()), beta, "https://api.dev.example");
        let compiled = super::super::followers_in(Some(dir.path()), beta, beta.api_url());

        let overridden = overridden.server.as_ref().expect("a server follower");
        assert!(!overridden.has_seen(NOTICES_PATH_V3));
        assert_eq!(overridden.floor(NOTICES_PATH_V3), 0);
        let compiled = compiled.server.as_ref().expect("a server follower");
        assert!(compiled.has_seen(NOTICES_PATH_V3));
        assert_eq!(compiled.floor(NOTICES_PATH_V3), 9);
    }
}

/// A document the reader's own rules refuse verified under the anchors held:
/// it asks for no succession chain.
mod succession {
    use super::super::test_helpers::follower_kept;
    use super::super::{DocumentRead, read_document};
    use super::*;

    fn chain_asks(api: &Api) -> usize {
        api.asked()
            .iter()
            .filter(|path| *path == SUCCESSION_PATH)
            .count()
    }

    #[test]
    fn an_expired_document_asks_for_no_succession_chain() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &key)));

        let read = block_on(read_document(
            Some(&follower),
            &get(&api),
            NOTICES_PATH_V3,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW + 3_600),
            |notices: &VerifiedNotices| notices.generation,
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert_eq!(chain_asks(&api), 1, "the chain is asked at start alone");
    }

    #[test]
    fn a_rolled_back_document_asks_for_no_succession_chain() {
        let key = composite(1);
        let floors = MemoryStore::default();
        floors.save(&floors_under_shipped(&[(NOTICES_PATH_V3, 9)]));
        let follower = follower_kept(&key, Box::new(MemoryStore::default()), Box::new(floors));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(8, &key)));

        let read = block_on(read_document(
            Some(follower),
            &get(&api),
            NOTICES_PATH_V3,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW),
            |notices: &VerifiedNotices| notices.generation,
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert_eq!(chain_asks(&api), 1, "the chain is asked at start alone");
    }

    #[test]
    fn a_document_that_does_not_verify_asks_for_the_chain_again() {
        let key = composite(1);
        let follower = unstored(&key);
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, ok(notices(4, &composite(9))));

        let read = block_on(read_document(
            Some(&follower),
            &get(&api),
            NOTICES_PATH_V3,
            verify_notices_v3,
            |notices: &VerifiedNotices| notices.is_expired(NOW),
            |notices: &VerifiedNotices| notices.generation,
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert_eq!(chain_asks(&api), 2, "at start, and after the refusal");
    }
}

mod directory {
    use warren_discovery_core::test_helpers::{DirectoryV3Signers, mint_directory_v3_json};
    use warren_discovery_core::warren_types::SigningKey as LegacyKey;
    use warren_discovery_core::{MULTIHOP_DIRECTORY_PATH_V3, VerifiedMultiHopDirectoryV3};

    use super::super::{DocumentRead, read_multihop_directory_under};
    use super::*;

    /// The server and root followers a test build ships, under `server`
    /// and `root`.
    fn followers(server: &SigningKey, root: &SigningKey) -> (AnchorFollower, AnchorFollower) {
        (
            AnchorFollower::new(shipped(server), Anchor::ServerKey, None),
            AnchorFollower::new(shipped(root), Anchor::MultihopRoot, None),
        )
    }

    /// A `/v3` directory of generation `generation` whose envelope `server`
    /// signs and whose operational certificate `root` signs.
    fn directory(server: &SigningKey, root: &SigningKey, generation: u64) -> String {
        mint_directory_v3_json(
            &DirectoryV3Signers {
                root,
                operational: &composite(5),
                operational_legacy: &LegacyKey::from_bytes(&[0x02; 32]),
                server,
            },
            generation,
            NOW - 10,
            NOW + 3_600,
        )
    }

    fn read(
        (server, root): &(AnchorFollower, AnchorFollower),
        api: &Api,
    ) -> DocumentRead<(String, VerifiedMultiHopDirectoryV3)> {
        block_on(read_multihop_directory_under(
            Some(server),
            Some(root),
            &get(api),
            |_, directory, _| directory.directory.is_expired(NOW),
        ))
        .map(|(taken, _)| taken)
    }

    #[test]
    fn a_directory_verifies_under_both_followed_anchors_and_marks_its_route() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        let body = directory(&server, &root, 9);
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(body.clone()));

        let read = read(&followers, &api);

        let DocumentRead::Verified((raw, verified)) = read else {
            panic!("{read:?}");
        };
        assert_eq!(raw, body, "the raw body comes with it, for the cache");
        assert_eq!(verified.directory.generation, 9);
        assert!(followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
        assert!(
            api.asked().contains(&followers.1.succession_path()),
            "the root's chain is asked for at start too"
        );
    }

    #[test]
    fn a_directory_signed_outside_either_anchor_is_refused_and_marks_nothing() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        for forged in [
            directory(&composite(9), &root, 9),
            directory(&server, &composite(9), 9),
        ] {
            api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(forged));

            let read = read(&followers, &api);

            assert!(
                matches!(read, DocumentRead::Refused { status: None }),
                "{read:?}"
            );
        }
        assert!(!followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
    }

    #[test]
    fn a_404_before_any_verified_directory_falls_back() {
        let followers = followers(&composite(1), &composite(3));
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, status(404));

        assert!(matches!(read(&followers, &api), DocumentRead::Legacy));
    }

    #[test]
    fn a_404_after_a_verified_directory_is_refused() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &root, 9)));
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, status(404));

        let read = read(&followers, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
    }

    #[test]
    fn a_server_error_is_refused_with_its_status() {
        let followers = followers(&composite(1), &composite(3));
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, status(500));

        let read = read(&followers, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: Some(500) }),
            "{read:?}"
        );
    }

    #[test]
    fn an_expired_directory_is_refused_and_marks_nothing() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &root, 9)));

        let read = block_on(read_multihop_directory_under(
            Some(&followers.0),
            Some(&followers.1),
            &get(&api),
            |_, directory, _| directory.directory.is_expired(NOW + 7_200),
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert!(!followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
    }

    #[test]
    fn a_directory_older_than_one_taken_is_refused() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &root, 9)));
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &root, 8)));

        let read = read(&followers, &api);

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert_eq!(followers.0.floor(MULTIHOP_DIRECTORY_PATH_V3), 9);
    }

    #[test]
    fn the_readers_check_of_the_raw_body_refuses_before_any_mark() {
        let (server, root) = (composite(1), composite(3));
        let followers = followers(&server, &root);
        let api = Api::default();
        let body = directory(&server, &root, 9);
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(body.clone()));

        let read = block_on(read_multihop_directory_under(
            Some(&followers.0),
            Some(&followers.1),
            &get(&api),
            |raw, _, _| raw == body,
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert!(!followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
        assert_eq!(followers.0.floor(MULTIHOP_DIRECTORY_PATH_V3), 0);
    }

    #[test]
    fn a_directory_under_the_roots_successor_verifies_once_its_chain_is_followed() {
        let (server, root, next) = (composite(1), composite(3), composite(4));
        let followers = followers(&server, &root);
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &root, 9)));
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        api.serve(
            &followers.1.succession_path(),
            ok(chain(&[statement(2, &next, &root)])),
        );
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&server, &next, 10)),
        );

        let read = read(&followers, &api);

        assert!(matches!(read, DocumentRead::Verified(_)), "{read:?}");
        assert_eq!(followers.1.generation(), 2);
    }

    /// The recovery from a compromised root: a directory of an inflated
    /// generation it certified binds nothing once the root alone moved on.
    #[test]
    fn a_directory_floor_binds_no_more_once_the_root_alone_moved_on() {
        let (server, root, next) = (composite(1), composite(3), composite(4));
        let followers = followers(&server, &root);
        let api = Api::default();
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&server, &root, u64::MAX - 1)),
        );
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        api.serve(
            &followers.1.succession_path(),
            ok(chain(&[statement(2, &next, &root)])),
        );
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, ok(directory(&server, &next, 5)));

        let read = read(&followers, &api);

        let DocumentRead::Verified((_, verified)) = read else {
            panic!("the floor of the retired root still binds: {read:?}");
        };
        assert_eq!(verified.directory.generation, 5);
        assert_eq!((followers.0.generation(), followers.1.generation()), (1, 2));
    }

    /// Two processes of one install that each followed a different chain:
    /// this one moved the root on, the other the server anchor. This one
    /// follows the server chain before it judges the floor the other
    /// recorded, which that floor alone would not stop (the root it holds is
    /// past the floor's): an older document of the retired server key no
    /// longer verifies here.
    #[test]
    fn a_process_behind_on_an_anchor_follows_it_before_it_judges_a_floor_recorded_past_it() {
        let (server, next_server) = (composite(1), composite(2));
        let (root, next_root) = (composite(3), composite(4));
        let floors = MemoryStore::default();
        let followers = (
            AnchorFollower::new(shipped(&server), Anchor::ServerKey, None)
                .with_floor_store(Some(Box::new(floors.clone()))),
            AnchorFollower::new(shipped(&root), Anchor::MultihopRoot, None),
        );
        let api = Api::default();
        // At start the root has rotated and the server anchor has not.
        api.serve(
            &followers.1.succession_path(),
            ok(chain(&[statement(2, &next_root, &root)])),
        );
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&server, &next_root, 3)),
        );
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        assert_eq!((followers.0.generation(), followers.1.generation()), (1, 2));
        // Then the server anchor rotates, and the other process, still on the
        // old root, follows it and takes generation 9.
        api.serve(
            &followers.0.succession_path(),
            ok(chain(&[statement(2, &next_server, &server)])),
        );
        floors.save(&super::super::test_helpers::floor_text(
            MULTIHOP_DIRECTORY_PATH_V3,
            &[2, 1],
            9,
        ));
        // A copy of generation 4 signed with the retired server key, which
        // this process has not seen retired yet.
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&server, &next_root, 4)),
        );

        let read_behind = read(&followers, &api);

        assert!(
            matches!(read_behind, DocumentRead::Refused { status: None }),
            "{read_behind:?}"
        );
        assert_eq!(
            followers.0.generation(),
            2,
            "the server chain is followed before the floor is judged"
        );
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&next_server, &next_root, 5)),
        );
        assert!(matches!(read(&followers, &api), DocumentRead::Verified(_)));
        api.serve(
            MULTIHOP_DIRECTORY_PATH_V3,
            ok(directory(&next_server, &next_root, 4)),
        );
        assert!(
            matches!(
                read(&followers, &api),
                DocumentRead::Refused { status: None }
            ),
            "the floor taken under the anchors reached binds"
        );
    }

    #[test]
    fn a_limit_recorded_past_an_anchor_follows_that_anchor_alone() {
        // A high-water mark another process recorded under the root it
        // followed to generation 2, the server anchor unmoved.
        let (server, root, next_root) = (composite(1), composite(3), composite(4));
        let followers = (
            AnchorFollower::new(shipped(&server), Anchor::ServerKey, None),
            AnchorFollower::new(shipped(&root), Anchor::MultihopRoot, None),
        );
        let api = Api::default();
        api.serve(
            &followers.1.succession_path(),
            ok(chain(&[statement(2, &next_root, &root)])),
        );

        block_on(super::super::follow_behind(
            &[&followers.0, &followers.1],
            &[1, 2],
            &get(&api),
        ));

        assert_eq!((followers.0.generation(), followers.1.generation()), (1, 2));
        assert_eq!(api.asked(), vec![followers.1.succession_path()]);

        block_on(super::super::follow_behind(
            &[&followers.0, &followers.1],
            &[1, 2],
            &get(&api),
        ));
        assert_eq!(
            api.asked().len(),
            1,
            "nothing is asked once no follower is behind"
        );
    }

    #[test]
    fn without_a_root_follower_the_directory_is_read_from_the_legacy_route() {
        let server = composite(1);
        let api = Api::default();
        api.serve(MULTIHOP_DIRECTORY_PATH_V3, status(500));

        let read = block_on(read_multihop_directory_under(
            Some(&AnchorFollower::new(
                shipped(&server),
                Anchor::ServerKey,
                None,
            )),
            None,
            &get(&api),
            |_, _, _| false,
        ));

        assert!(matches!(read, DocumentRead::Legacy), "{read:?}");
        assert!(api.asked().is_empty(), "nothing is asked of /v3");
    }
}

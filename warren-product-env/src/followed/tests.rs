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
fn a_prod_build_follows_no_anchor_until_one_is_provisioned() {
    assert!(AnchorFollower::shipped(crate::ProductEnv::Prod, Anchor::ServerKey, None).is_none());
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

/// The sticky `/v3` fallback: once a verified document was taken from a
/// route, a `404` there is a refusal.
mod sticky {
    use warren_discovery_core::ANNOUNCEMENTS_PATH_V3;

    use super::super::test_helpers::follower_seen;
    use super::super::{DocumentRead, read_document};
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
    fn a_damaged_mark_store_counts_as_no_mark() {
        let key = composite(1);
        let store = MemoryStore::default();
        store.save("not a list");
        let follower = follower_seen(&key, Box::new(store));
        let api = Api::default();
        api.serve(NOTICES_PATH_V3, status(404));

        assert!(matches!(
            document(follower, &api, NOTICES_PATH_V3),
            DocumentRead::Legacy
        ));
    }

    #[test]
    fn each_api_environment_keeps_its_marks_in_a_file_of_its_own() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let prod = FileStore::seen_in_dir(dir.path(), ProductEnv::Prod);
        let beta = FileStore::seen_in_dir(dir.path(), ProductEnv::Beta);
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
        FileStore::seen_in_dir(dir.path(), ProductEnv::Beta)
            .save(&format!(r#"["{NOTICES_PATH_V3}"]"#));

        let followers = super::super::followers_in(Some(dir.path()), ProductEnv::Beta);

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
            |directory| directory.directory.is_expired(NOW),
        ))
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
            |directory| directory.directory.is_expired(NOW + 7_200),
        ));

        assert!(
            matches!(read, DocumentRead::Refused { status: None }),
            "{read:?}"
        );
        assert!(!followers.0.has_seen(MULTIHOP_DIRECTORY_PATH_V3));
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
            |_| false,
        ));

        assert!(matches!(read, DocumentRead::Legacy), "{read:?}");
        assert!(api.asked().is_empty(), "nothing is asked of /v3");
    }
}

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

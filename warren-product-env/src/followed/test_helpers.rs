//! Fixtures for the tests of the `/v3` readers on every platform: a composite
//! key, the anchor a test build ships under it, the statements that move that
//! anchor, and a store kept in memory. Behind `test-helpers`, so none of it
//! reaches a production build.

use std::sync::{Arc, Mutex};

use warren_contract::envelope::EnvelopeTrust;
use warren_contract::product::{Anchor, AnchorSuccessionChain};
use warren_contract::v3_read::FollowedAnchor;
use warrenguard_suite::signature::{
    AnchorKey, HolderSeed, KeyClass, KeyPurpose, SignedSuccession, SigningKey, SuccessionStatement,
    TrustAnchor,
};
use warrenguard_suite::{PolicyRow, SigAlg, SigPolicy};

use super::{AnchorFollower, AnchorStore};

/// The subject of the test anchor.
pub const SUBJECT: &str = "warren/test/server";

/// The succession route of the server anchor.
pub const SUCCESSION_PATH: &str = "/v3/anchors/server/succession";

/// A composite key of the anchor suite, the same for the same `seed`.
///
/// # Panics
///
/// Never: the class and the suite are fixed.
#[must_use]
pub fn composite(seed: u8) -> SigningKey {
    SigningKey::derive(
        &HolderSeed::from_bytes([seed; 32]),
        KeyClass::new("server").expect("a key class"),
        SigAlg::ANCHOR,
        KeyPurpose::Objects,
    )
    .expect("a composite key")
}

fn anchor_key(key: &SigningKey) -> AnchorKey {
    AnchorKey {
        key: key.public_key().clone(),
        purpose: key.purpose(),
    }
}

/// The composite suite alone, for documents and statements both: a test
/// chain then needs no hash-based signature.
///
/// # Panics
///
/// Never: the row offers what it accepts.
#[must_use]
pub fn row() -> PolicyRow {
    PolicyRow::new(
        SigPolicy::Hybrid,
        vec![SigAlg::ANCHOR],
        vec![SigAlg::ANCHOR],
        Vec::new(),
    )
    .expect("a hybrid row")
}

/// The anchor a test build ships: generation 1, held by `key`.
#[must_use]
pub fn shipped(key: &SigningKey) -> FollowedAnchor {
    FollowedAnchor::new(
        TrustAnchor::new(SUBJECT.as_bytes().to_vec(), 1, vec![anchor_key(key)]),
        row(),
        row(),
    )
}

/// The server anchor's follower of a test build shipped with `key`, kept in
/// `store`, for the life of the test binary.
#[must_use]
pub fn follower(key: &SigningKey, store: Option<Box<dyn AnchorStore>>) -> &'static AnchorFollower {
    Box::leak(Box::new(AnchorFollower::new(
        shipped(key),
        Anchor::ServerKey,
        store,
    )))
}

/// [`follower`], with the `/v3` routes it took a document from kept in
/// `seen`: two calls over one `seen` store are a restart.
#[must_use]
pub fn follower_seen(key: &SigningKey, seen: Box<dyn AnchorStore>) -> &'static AnchorFollower {
    Box::leak(Box::new(
        AnchorFollower::new(shipped(key), Anchor::ServerKey, None).with_seen_store(Some(seen)),
    ))
}

/// [`follower`], with the `/v3` routes it took a document from kept in
/// `seen` and the floor of each route in `floors`: two calls over the same
/// stores are a restart.
#[must_use]
pub fn follower_kept(
    key: &SigningKey,
    seen: Box<dyn AnchorStore>,
    floors: Box<dyn AnchorStore>,
) -> &'static AnchorFollower {
    Box::leak(Box::new(
        AnchorFollower::new(shipped(key), Anchor::ServerKey, None)
            .with_seen_store(Some(seen))
            .with_floor_store(Some(floors)),
    ))
}

/// The follower of `anchor` a test build ships at `trust` (a directory test's
/// server or root anchor), with the `/v3` routes it took a document from
/// kept in `seen` when one is given, for the life of the test binary.
#[must_use]
pub fn follower_trusting(
    anchor: Anchor,
    trust: &EnvelopeTrust,
    seen: Option<Box<dyn AnchorStore>>,
) -> &'static AnchorFollower {
    follower_trusting_kept(anchor, trust, seen, None)
}

/// [`follower_trusting`], with the floor of each `/v3` route kept in
/// `floors` when one is given.
#[must_use]
pub fn follower_trusting_kept(
    anchor: Anchor,
    trust: &EnvelopeTrust,
    seen: Option<Box<dyn AnchorStore>>,
    floors: Option<Box<dyn AnchorStore>>,
) -> &'static AnchorFollower {
    let shipped = FollowedAnchor::new(trust.anchor.clone(), trust.row.clone(), trust.row.clone());
    Box::leak(Box::new(
        AnchorFollower::new(shipped, anchor, None)
            .with_seen_store(seen)
            .with_floor_store(floors),
    ))
}

/// The text of a floors store holding the floor `generation` for the `/v3`
/// route `path`, taken under the anchor generations `anchors` (the reading
/// follower's first, then those it read with).
#[must_use]
pub fn floor_text(path: &str, anchors: &[u64], generation: u64) -> String {
    super::floors_text(&std::collections::BTreeMap::from([(
        path.to_owned(),
        super::Floor {
            anchors: anchors.to_vec(),
            generation,
        },
    )]))
}

/// A store holding the floor `generation` for the `/v3` route `path`, taken
/// under the anchor generations `anchors`, as a process that took a document
/// of that generation from it left it.
#[must_use]
pub fn floor_at(path: &str, anchors: &[u64], generation: u64) -> MemoryStore {
    let store = MemoryStore::default();
    store.save(&floor_text(path, anchors, generation));
    store
}

/// The statement, in hex, that hands generation `generation` to `next`,
/// signed by `by`, the key set it replaces.
///
/// # Panics
///
/// Never for the keys of [`composite`].
#[must_use]
pub fn statement(generation: u64, next: &SigningKey, by: &SigningKey) -> String {
    let statement = SuccessionStatement {
        subject: SUBJECT.as_bytes().to_vec(),
        generation,
        keys: vec![anchor_key(next)],
    };
    hex::encode(
        SignedSuccession::sign(&statement, &[(by, [generation.to_le_bytes()[0]; 32])])
            .expect("a signed statement")
            .encode(),
    )
}

/// The body the succession route serves for `statements`.
///
/// # Panics
///
/// Never: the chain serializes.
#[must_use]
pub fn chain(statements: &[String]) -> String {
    serde_json::to_string(&AnchorSuccessionChain {
        subject: SUBJECT.to_owned(),
        statements_hex: statements.to_vec(),
    })
    .expect("a chain")
}

/// A store kept in memory and shared with the test.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore(Arc<Mutex<Option<String>>>);

impl AnchorStore for MemoryStore {
    fn load(&self) -> Option<String> {
        self.0.lock().expect("store").clone()
    }

    fn save(&self, persisted: &str) {
        *self.0.lock().expect("store") = Some(persisted.to_owned());
    }
}

impl MemoryStore {
    /// The statements saved, oldest first.
    ///
    /// # Panics
    ///
    /// When what is saved is not a chain.
    #[must_use]
    pub fn saved(&self) -> Option<Vec<String>> {
        self.load().map(|text| {
            serde_json::from_str::<AnchorSuccessionChain>(&text)
                .expect("a saved chain")
                .statements_hex
        })
    }

    /// The `/v3` routes saved, when this store keeps a follower's marks.
    ///
    /// # Panics
    ///
    /// When what is saved is not a list of routes.
    #[must_use]
    pub fn routes(&self) -> Option<Vec<String>> {
        self.load()
            .map(|text| serde_json::from_str(&text).expect("saved routes"))
    }

    /// The floor of each `/v3` route saved, its generation alone, when this
    /// store keeps a follower's floors.
    ///
    /// # Panics
    ///
    /// When what is saved is not a floors file.
    #[must_use]
    pub fn floors(&self) -> Option<std::collections::BTreeMap<String, u64>> {
        self.load().map(|text| {
            super::parse_floors(&text)
                .expect("saved floors")
                .into_iter()
                .map(|(route, floor)| (route, floor.generation))
                .collect()
        })
    }
}

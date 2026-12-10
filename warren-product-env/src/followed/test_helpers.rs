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

use super::{AnchorFollower, AnchorStore, FileStore};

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

/// The text of a marks store healed to every `/v3` route marked.
pub const ALL_ROUTES_MARKED: &str = r#"{"all_routes_marked":true}"#;

/// The text of the warning a marks store that heals logs, which a test
/// tells apart from the other warnings of a read.
pub const HEAL_WARNING: &str =
    "The saved /v3 routes could not be read: every /v3 route now counts as marked";

/// A route path no build reads, written into a damaged marks store so a test
/// can check that no warning quotes the stored bytes.
pub const DAMAGE_MARKER: &str = "/v3/damage-marker-7f3a";

/// The scope the damaged marks stores of [`damaged_seen_store`] are kept
/// under, so a test can check that no warning names the file.
pub const DAMAGED_SCOPE: &str = "beta";

/// The ways a marks store is found that cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Damage {
    /// A write torn half way.
    Torn,
    /// Well-formed JSON of neither healthy form.
    Unparsable,
    /// A file the process cannot read (bytes that are not text when the
    /// tests run as root, which reads any file).
    Unreadable,
    /// An empty file, as a crash between the create and the write leaves.
    ZeroLength,
}

impl Damage {
    /// Every way.
    pub const ALL: [Self; 4] = [
        Self::Torn,
        Self::Unparsable,
        Self::Unreadable,
        Self::ZeroLength,
    ];
}

/// A marks store in a new temporary directory, damaged as `damage` says.
/// The directory goes with the guard.
///
/// # Panics
///
/// When the temporary directory or the file cannot be made.
#[must_use]
pub fn damaged_seen_store(damage: Damage) -> (tempfile::TempDir, FileStore) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let store = FileStore::seen_in_dir(dir.path(), DAMAGED_SCOPE);
    let bytes = match damage {
        Damage::Torn => format!(r#"["/v3/notices","{DAMAGE_MARKER}"#).into_bytes(),
        Damage::Unparsable => format!(r#"{{"routes":["{DAMAGE_MARKER}"]}}"#).into_bytes(),
        Damage::Unreadable if can_be_refused_a_read() => {
            format!(r#"["{DAMAGE_MARKER}"]"#).into_bytes()
        }
        Damage::Unreadable => {
            [b"[\"".as_slice(), DAMAGE_MARKER.as_bytes(), b"\xff\xfe\"]"].concat()
        }
        Damage::ZeroLength => Vec::new(),
    };
    std::fs::write(store.path(), bytes).expect("a marks file");
    if damage == Damage::Unreadable && can_be_refused_a_read() {
        refuse_reads(store.path());
    }
    (dir, store)
}

/// Whether this process can be refused the read of a file it owns: not as
/// root, which reads any file, and only where permissions say so.
fn can_be_refused_a_read() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` reads the effective user id and cannot fail.
        unsafe { libc::geteuid() != 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn refuse_reads(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))
            .expect("a file made unreadable");
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Run `f`, answering with it the warnings and errors this thread logged
/// meanwhile. Installs a logger for the test binary on first use.
///
/// # Panics
///
/// When the test binary already has another logger.
pub fn capture_warnings<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    static INSTALLED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    INSTALLED.get_or_init(|| {
        log::set_logger(&Capture).expect("no other logger in this test binary");
        log::set_max_level(log::LevelFilter::Warn);
    });
    let thread = std::thread::current().id();
    captured().push((thread, Vec::new()));
    let result = f();
    let mut captured = captured();
    let warnings = captured
        .iter()
        .position(|(id, _)| *id == thread)
        .map(|at| captured.swap_remove(at).1)
        .unwrap_or_default();
    (result, warnings)
}

/// The warnings of each thread that captures them.
static CAPTURED: Mutex<Vec<(std::thread::ThreadId, Vec<String>)>> = Mutex::new(Vec::new());

fn captured() -> std::sync::MutexGuard<'static, Vec<(std::thread::ThreadId, Vec<String>)>> {
    CAPTURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The logger of [`capture_warnings`]: it keeps the warnings of the threads
/// that capture, and drops everything else.
struct Capture;

impl log::Log for Capture {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let thread = std::thread::current().id();
            if let Some((_, warnings)) = captured().iter_mut().find(|(id, _)| *id == thread) {
                warnings.push(record.args().to_string());
            }
        }
    }

    fn flush(&self) {}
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

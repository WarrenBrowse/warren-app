//! The anchors a running client verifies its `/v3` documents under, followed
//! along their succession chains and kept between runs: the one place the
//! desktop daemon, the Android library and the iOS library read a `/v3`
//! document through.
//!
//! The rules themselves are the contract's ([`warren_contract::v3_read`]): a
//! `404` alone falls back to the legacy route, until this client has taken a
//! verified document from that route, after which a `404` there is a refusal
//! too ([`read_v3_sticky`]); any other answer that does not verify is a
//! refusal, and the follower never moves to a lower generation. This module
//! adds what each platform would otherwise write three times: the
//! process-wide follower of each anchor, the store its statements are kept in,
//! the routes it has taken a document from and the store they are kept in,
//! the chain fetched once at start and again after a refused document, and the
//! document verified once more when the chain moved the anchor.
//!
//! The HTTP stays the platform's: every entry point takes a `get` that answers
//! one path of the API, so the daemon keeps its resolver, Android its
//! protected socket and iOS its REST stack.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use warren_contract::envelope::EnvelopeTrust;
use warren_contract::product::{ANCHOR_SUCCESSION_PATH_V3, Anchor, AnchorSuccessionChain};
use warren_contract::v3_read::{
    Followed, FollowedAnchor, V3Read, V3Refusal, V3Seen, read_v3_sticky,
};
use warren_discovery_core::{
    DirectoryTrustV3, MULTIHOP_DIRECTORY_PATH_V3, VerifiedMultiHopDirectoryV3,
    verify_multihop_directory_v3,
};
use warrenguard_suite::signature::KeyPurpose;

use crate::ProductEnv;

/// What one GET of the API brought back, as the platform transport saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// An HTTP answer: its status and its body (empty when the platform did
    /// not read it, such as a body past its size limit).
    Http {
        /// The status.
        status: u16,
        /// The body.
        body: String,
    },
    /// No HTTP answer: no route, a refused connection, a timeout.
    Unanswered,
}

/// A `/v3` read that got no HTTP answer. It is neither a fallback nor a
/// refusal: the platform retries on its own cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unanswered;

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the /v3 read got no HTTP answer")
    }
}

impl std::error::Error for Unanswered {}

/// Where a follower keeps the statements that took it past its shipped
/// generation, between runs. The statements are public: each one is verified
/// again when it is read back, so a store needs no secrecy and a damaged one
/// only fails its replay.
pub trait AnchorStore: Send + Sync {
    /// The text last saved, if any.
    fn load(&self) -> Option<String>;
    /// Replace what is saved. Best effort: the follower keeps the anchor for
    /// the life of the process whether or not the write lands.
    fn save(&self, persisted: &str);
    /// Replace what is saved with what `merge` makes of it: `merge` is given
    /// the text saved now (`None` when there is none or it cannot be read)
    /// and answers the text to save, `None` to leave it as it is. A store
    /// another process writes too ([`FileStore`]) runs the three steps under
    /// a lock that process takes as well, so neither drops what the other
    /// saved in between; this default, for a store of one process, runs
    /// them in turn. Every merge goes through [`Self::update_stored`], the
    /// one a store overrides; a store never overrides this one, which the
    /// marks bypass.
    fn update(&self, merge: &mut dyn FnMut(Option<String>) -> Option<String>) {
        self.update_stored(&mut |stored| merge(stored.into_text()));
    }
    /// What is saved, with nothing saved told apart from a store that
    /// cannot be read. This default, for a store that cannot fail a read,
    /// answers [`Stored::Absent`] when [`Self::load`] answers nothing.
    fn stored(&self) -> Stored {
        self.load().map_or(Stored::Absent, Stored::Text)
    }
    /// [`Self::update`], with `merge` given [`Self::stored`]: a merge that
    /// tells a store never written from one that cannot be read.
    fn update_stored(&self, merge: &mut dyn FnMut(Stored) -> Option<String>) {
        if let Some(text) = merge(self.stored()) {
            self.save(&text);
        }
    }
}

/// What a store holds, as one read of it found it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stored {
    /// Nothing was ever saved.
    Absent,
    /// The text saved.
    Text(String),
    /// Something is there and cannot be read: a read that fails, bytes that
    /// are not text, a file larger than any this client writes, or something
    /// other than a file.
    Unreadable,
}

impl Stored {
    /// The text, `None` when nothing could be read.
    #[must_use]
    pub fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::Absent | Self::Unreadable => None,
        }
    }
}

/// Largest store file read back: the size of the largest signed document the
/// contract parses. A chain is a handful of statements; a larger file is not
/// one this client wrote.
const STORE_MAX_BYTES: u64 = warren_contract::envelope::MAX_ENVELOPE_LEN as u64;

/// An [`AnchorStore`] in one file, replaced whole through a temporary file
/// and a rename, so a reader never sees half a write.
#[derive(Debug, Clone)]
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    /// The store of `anchor` in the directory `dir`.
    #[must_use]
    pub fn in_dir(dir: &Path, anchor: Anchor) -> Self {
        Self {
            path: dir.join(format!("warren-anchor-{}.json", anchor.name())),
        }
    }

    /// The store in the file at `path`.
    #[must_use]
    pub const fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The lock every process of the install takes around a merge of this
    /// store ([`AnchorStore::update`]): a file of its own beside it, since
    /// the store itself is replaced by a rename and a lock on it would be
    /// left on the file replaced. `None` when it cannot be opened or taken
    /// within [`STORE_LOCK_WAIT`]: the merge then runs without it, a load and
    /// a save another process may interleave with, rather than stall a read
    /// behind a process that holds it longer than a merge takes (one stopped
    /// in a debugger). A merge holds it for a load and a save, the two syncs
    /// of the save being the longest part, and the system releases it with
    /// the process that held it. On iOS the
    /// file is in the App Group container, where a process suspended while
    /// it holds a lock is terminated (`0xdead10cc`): the lock is dropped at
    /// the end of each merge, never held across an await.
    fn lock(&self) -> Option<std::fs::File> {
        let mut name = self.path.file_name()?.to_owned();
        name.push(".lock");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // A name planted in advance (a symlink) is never opened through.
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(self.path.with_file_name(name)).ok()?;
        let deadline = std::time::Instant::now() + STORE_LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => return Some(file),
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(STORE_LOCK_RETRY);
                }
                Err(_) => {
                    log::warn!("A followed /v3 state is merged without its lock");
                    return None;
                }
            }
        }
    }
}

/// The longest a merge waits for another process to release the lock of a
/// store file. The wait blocks the thread of the read (an async worker
/// included), so it stays short: a merge holds the lock for milliseconds.
const STORE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The pause between two attempts at the lock of a store file.
const STORE_LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(10);

impl FileStore {
    /// The store of the `/v3` routes a process reading the API of `scope`
    /// ([`state_scope`]) has taken a verified document from, in the directory
    /// `dir`: one per API, so a prod and a beta build sharing a directory, or
    /// a development build pointed at another API, never share their marks.
    #[must_use]
    pub fn seen_in_dir(dir: &Path, scope: &str) -> Self {
        Self {
            path: dir.join(format!("warren-v3-seen-{scope}.json")),
        }
    }

    /// The store of the generation floor of each `/v3` route, for the API of
    /// `scope`, in the directory `dir`, beside the marks.
    #[must_use]
    pub fn floors_in_dir(dir: &Path, scope: &str) -> Self {
        Self {
            path: dir.join(format!("warren-v3-floors-{scope}.json")),
        }
    }
}

/// The name the `/v3` state of a build for `env` reading the API at
/// `api_url` is kept under: the environment's name for its compiled API, and
/// that name with a digest of the base for any other (a development
/// override). The marks and floors of one API never answer for another: a
/// mark of one would refuse the `404` of the other, a floor of one would
/// refuse the other's lower generations.
#[must_use]
pub fn state_scope(env: ProductEnv, api_url: &str) -> String {
    let base = api_url.trim_end_matches('/');
    if base == env.api_url().trim_end_matches('/') {
        return env.name().to_owned();
    }
    format!("{}-api-{:016x}", env.name(), fnv1a_64(base.as_bytes()))
}

/// FNV-1a over 64 bits: the same digest in every build and on every
/// platform, so the file of an API keeps its name across upgrades. It names
/// a file and guards nothing; the host itself never reaches the file name.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl AnchorStore for FileStore {
    fn load(&self) -> Option<String> {
        self.stored().into_text()
    }

    fn stored(&self) -> Stored {
        let file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Stored::Absent,
            Err(_) => return Stored::Unreadable,
        };
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Stored::Unreadable;
        }
        let mut text = String::new();
        match file.take(STORE_MAX_BYTES + 1).read_to_string(&mut text) {
            Ok(_) if text.len() as u64 <= STORE_MAX_BYTES => Stored::Text(text),
            Ok(_) | Err(_) => Stored::Unreadable,
        }
    }

    fn save(&self, persisted: &str) {
        // A temporary file of an unpredictable name, created exclusively, so
        // two processes of one install (the iOS app and its extension, an old
        // and a new daemon) never share one, and a name planted in advance
        // (a symlink) is never written through. Its bytes reach the disk
        // before the rename makes them the file, and the rename reaches it
        // after: a crash leaves the old file or the new one, never a torn or
        // an empty one.
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let written = tempfile::NamedTempFile::new_in(dir)
            .and_then(|mut tmp| {
                std::io::Write::write_all(&mut tmp, persisted.as_bytes())?;
                tmp.as_file().sync_all()?;
                Ok(tmp)
            })
            .and_then(|tmp| tmp.persist(&self.path).map_err(|error| error.error));
        match written {
            Ok(_) => sync_dir(dir),
            Err(error) => log::warn!("A followed /v3 state could not be saved: {}", error.kind()),
        }
    }

    fn update_stored(&self, merge: &mut dyn FnMut(Stored) -> Option<String>) {
        // Released when dropped, after the save.
        let _lock = self.lock();
        if let Some(text) = merge(self.stored()) {
            self.save(&text);
        }
    }
}

/// Bring a rename in `dir` to the disk, where a directory can be synced. A
/// sync that fails leaves a whole file, old or new.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// The version of the floors file this build writes and reads.
const FLOORS_VERSION: u64 = 1;

/// The most anchors one floor names: a document is verified under the server
/// anchor and, for the directory, the multi-hop root too.
const FLOOR_ANCHORS_MAX: usize = 4;

/// The floor of one `/v3` route: the generation of the newest document taken
/// from it, and the generations of the anchors that document verified under
/// (the reading follower's first, then those it read with). The floor binds a
/// read under the same anchors or older ones alone: once a succession chain
/// moved an anchor on, the floor set before it is left behind. That is the
/// recovery from a compromised key, whose holder could otherwise sign one
/// document of an inflated generation and refuse every honest one after it.
///
/// A reader keeps its own limits as floors too (the generation of the
/// newest list it holds, seeded from its cache or raised on a connect), so
/// the rotation that releases a route's floor releases them with it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Floor {
    anchors: Vec<u64>,
    generation: u64,
}

impl Floor {
    /// The floor `generation`, taken under the anchor generations `anchors`
    /// (the reading follower's first, then those it read with).
    #[must_use]
    pub const fn new(anchors: Vec<u64>, generation: u64) -> Self {
        Self {
            anchors,
            generation,
        }
    }

    /// The generation of the floor, whatever the anchors.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The anchor generations the floor was taken under.
    #[must_use]
    pub fn anchors(&self) -> &[u64] {
        &self.anchors
    }

    /// The generation below which a document read under `anchors` is
    /// refused: this floor's own while no anchor moved past the generation it
    /// was set under, `0` once one did, or for a floor set under another set
    /// of anchors. A process behind on an anchor stays bound: it refuses the
    /// documents of the new key until it follows the chain, and is released
    /// then.
    #[must_use]
    pub fn under(&self, anchors: &[u64]) -> u64 {
        let bound = self.anchors.len() == anchors.len()
            && self
                .anchors
                .iter()
                .zip(anchors)
                .all(|(taken, held)| held <= taken);
        if bound { self.generation } else { 0 }
    }

    /// The generation below which a document is refused by a reader that
    /// keeps this floor as its own limit: [`Self::under`] the anchors a
    /// `/v3` document verified under, and the whole floor for a legacy one
    /// (`None`), verified under the pins the build compiles in, which no
    /// succession chain rotates.
    #[must_use]
    pub fn bound(&self, anchors: Option<&[u64]>) -> u64 {
        anchors.map_or(self.generation, |anchors| self.under(anchors))
    }

    /// Of this floor and `other`, the one set under the newest anchors, and
    /// of two set under the same anchors the higher, as the floors of a
    /// route merge. Two floors neither of which is set under newer anchors
    /// than the other (one ahead on the server anchor, the other on the
    /// root) are ordered server anchor first.
    #[must_use]
    pub fn raised(self, other: Self) -> Self {
        self.max(other)
    }

    /// The floor of a text [`Self::text`] wrote, `None` for any other.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        parse_floor(&serde_json::from_str::<serde_json::Value>(text).ok()?)
    }

    /// The text of the floor for a store of its own:
    /// `{"anchors":[...],"generation":n}`.
    #[must_use]
    pub fn text(&self) -> String {
        floor_value(self).to_string()
    }
}

/// One floor of a store, `None` when it does not parse or names more anchors
/// than a document is verified under.
fn parse_floor(floor: &serde_json::Value) -> Option<Floor> {
    let anchors = floor
        .get("anchors")?
        .as_array()?
        .iter()
        .map(serde_json::Value::as_u64)
        .collect::<Option<Vec<u64>>>()?;
    (anchors.len() <= FLOOR_ANCHORS_MAX).then_some(())?;
    let generation = floor.get("generation")?.as_u64()?;
    Some(Floor {
        anchors,
        generation,
    })
}

fn floor_value(floor: &Floor) -> serde_json::Value {
    serde_json::json!({ "anchors": floor.anchors, "generation": floor.generation })
}

/// The floors of a store's text:
/// `{"version":1,"floors":{"/v3/...":{"anchors":[...],"generation":n}}}`.
/// `None` for another version or a text that does not parse; an entry that
/// names no `/v3` route, or does not parse, is left out, as the contract
/// leaves out a mark no read could have set ([`V3Seen::restore`]).
fn parse_floors(text: &str) -> Option<BTreeMap<String, Floor>> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    if value.get("version")?.as_u64()? != FLOORS_VERSION {
        return None;
    }
    let floors = value
        .get("floors")?
        .as_object()?
        .iter()
        .filter(|(route, _)| route.starts_with("/v3/") && !route.contains(['?', '#']))
        .filter_map(|(route, floor)| Some((route.clone(), parse_floor(floor)?)))
        .collect();
    Some(floors)
}

/// The text of `floors` for their store.
fn floors_text(floors: &BTreeMap<String, Floor>) -> String {
    let floors = floors
        .iter()
        .map(|(route, floor)| (route.clone(), floor_value(floor)))
        .collect::<serde_json::Map<_, _>>();
    serde_json::json!({ "version": FLOORS_VERSION, "floors": floors }).to_string()
}

/// The one key of the form a marks store heals to,
/// `{"all_routes_marked":true}`: every `/v3` document route marked.
///
/// A healthy store holds a JSON array of route paths. One that cannot be read
/// (damaged, unparsable, unreadable, empty) cannot say which marks it lost,
/// so it reads as every route marked, the strictest state: no mark is lost,
/// and a later `404` on any `/v3` document route is refused. The client
/// recovers by itself, since no build reads `/v3` before its channel's API
/// serves it. The form is an object, never an entry of the array (`*`):
/// every list-only reader of the earlier builds (warren-sdk-rs db07d63,
/// sdk-ts 669a3f8, the extension 33ec201) refuses an object, and none can
/// take it for a harmless route of its own. This app's builds before it,
/// none of them released, read it as no mark and write their own list over
/// it once they mark a route, as they did with any damaged file. The form
/// is the one fixed for every Warren client's marks store (2026-12-10), so
/// the others heal to these same bytes.
const ALL_ROUTES_MARKED_KEY: &str = "all_routes_marked";

/// The prefix of the anchor succession routes, which serve no document and
/// are never marked, not even by the "all" form: their `404` keeps meaning
/// that the anchor never rotated.
const SUCCESSION_ROUTE_PREFIX: &str = "/v3/anchors/";

/// Whether `route` is a `/v3` document route, one a mark can bind: the rule
/// of [`V3Seen::restore`].
fn is_document_route(route: &str) -> bool {
    route.starts_with("/v3/")
        && !route.starts_with(SUCCESSION_ROUTE_PREFIX)
        && !route.contains(['?', '#'])
}

/// What a healthy marks store holds.
enum SavedMarks {
    /// The routes marked.
    Routes(V3Seen),
    /// Every `/v3` document route, the form a damaged store healed to.
    All,
}

/// The marks of a store's text: an array of route paths, or the object
/// `{"all_routes_marked":true}` alone. `None` for anything else, which is
/// damage.
fn marks_of(text: &str) -> Option<SavedMarks> {
    match serde_json::from_str::<serde_json::Value>(text).ok()? {
        serde_json::Value::Array(entries) => {
            let routes = entries
                .iter()
                .map(|entry| entry.as_str())
                .collect::<Option<Vec<_>>>()?;
            let mut saved = V3Seen::new();
            saved.restore(&routes);
            Some(SavedMarks::Routes(saved))
        }
        serde_json::Value::Object(form)
            if form.len() == 1
                && form.get(ALL_ROUTES_MARKED_KEY) == Some(&serde_json::Value::Bool(true)) =>
        {
            Some(SavedMarks::All)
        }
        _ => None,
    }
}

/// The marks a follower holds: the routes it took a verified document from,
/// and whether its store healed to every route marked.
#[derive(Debug, Clone, Default)]
struct HeldMarks {
    routes: V3Seen,
    all: bool,
    /// The rewrite of a store found damaged was attempted in this process.
    /// It is attempted once: a store that stays damaged (a rewrite that
    /// fails) keeps every route marked for the process, without a write and
    /// a warning at every read.
    heal_written: bool,
}

impl HeldMarks {
    /// Whether a `404` on `route` is refused.
    fn is_seen(&self, route: &str) -> bool {
        (self.all && is_document_route(route)) || self.routes.is_seen(route)
    }

    /// The marks one read of `route` runs under: the routes held, with
    /// `route` among them when every route is marked.
    fn reading(&self, route: &str) -> V3Seen {
        let mut seen = self.routes.clone();
        if self.all && is_document_route(route) {
            seen.restore(&[route]);
        }
        seen
    }

    /// Take in what a store holds. `false` when it is damaged: it cannot be
    /// read, or holds neither healthy form.
    fn take_in(&mut self, stored: &Stored) -> bool {
        match stored {
            Stored::Absent => true,
            Stored::Text(text) => match marks_of(text) {
                Some(SavedMarks::Routes(routes)) => {
                    self.routes.restore(&routes.persisted());
                    true
                }
                Some(SavedMarks::All) => {
                    self.all = true;
                    true
                }
                None => false,
            },
            Stored::Unreadable => false,
        }
    }

    /// Count every route marked, after a store was found damaged, with one
    /// warning the first time. It names no path and quotes no stored byte.
    fn heal(&mut self) {
        if !self.all {
            self.all = true;
            log::warn!(
                "The saved /v3 routes could not be read: every /v3 route now counts as marked"
            );
        }
    }

    /// The text of the store for these marks.
    fn text(&self) -> String {
        if self.all {
            format!(r#"{{"{ALL_ROUTES_MARKED_KEY}":true}}"#)
        } else {
            serde_json::to_string(&self.routes.persisted()).expect("route paths serialize")
        }
    }

    /// One merge of a store with these marks ([`AnchorStore::update_stored`]):
    /// what it holds is taken in, a damaged store heals, and the text to
    /// write back is answered, `None` when it already holds these marks. A
    /// store healed to every route marked stays so: a route marked since
    /// changes nothing on disk. A damaged store is rewritten once per
    /// process ([`Self::heal_written`]).
    fn merge(&mut self, on_disk: &Stored) -> Option<String> {
        if !self.take_in(on_disk) {
            self.heal();
            if self.heal_written {
                return None;
            }
            self.heal_written = true;
        }
        let text = self.text();
        let unchanged = match on_disk {
            Stored::Text(saved) if self.all => matches!(marks_of(saved), Some(SavedMarks::All)),
            Stored::Text(saved) => {
                matches!(marks_of(saved), Some(SavedMarks::Routes(routes)) if routes == self.routes)
            }
            Stored::Absent => !self.all && self.routes == V3Seen::new(),
            Stored::Unreadable => false,
        };
        (!unchanged).then_some(text)
    }
}

/// Keep in `into`, for each route, the floor set under the newest anchors,
/// and of two set under the same anchors the higher: a floor never goes down
/// while its anchors hold.
fn merge_floors(into: &mut BTreeMap<String, Floor>, from: &BTreeMap<String, Floor>) {
    for (route, floor) in from {
        let held = into.entry(route.clone()).or_insert_with(|| floor.clone());
        if floor > held {
            *held = floor.clone();
        }
    }
}

/// One anchor as this process follows it: the [`FollowedAnchor`] of the
/// contract, the store it is kept in, and whether its chain was asked for
/// since the process started.
pub struct AnchorFollower {
    anchor: Anchor,
    held: Mutex<FollowedAnchor>,
    store: Option<Box<dyn AnchorStore>>,
    /// Set once the succession route answered in this process. Until then the
    /// first read asks for the chain before it reads its document.
    started: AtomicBool,
    /// The `/v3` routes a verified document was taken from, which a `404`
    /// no longer sends to the legacy route, and whether their store healed
    /// to every route marked.
    seen: Mutex<HeldMarks>,
    /// Where `seen` is kept between runs.
    seen_store: Option<Box<dyn AnchorStore>>,
    /// The generation of the newest document taken from each `/v3` route,
    /// with the anchors it verified under: an older one, validly signed and
    /// served again under those anchors, is refused.
    floors: Mutex<BTreeMap<String, Floor>>,
    /// Where `floors` is kept between runs.
    floor_store: Option<Box<dyn AnchorStore>>,
}

impl std::fmt::Debug for AnchorFollower {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchorFollower")
            .field("anchor", &self.anchor)
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}

impl AnchorFollower {
    /// The follower of `anchor` starting from `followed`, with the statements
    /// `store` kept replayed on top of it.
    #[must_use]
    pub fn new(
        followed: FollowedAnchor,
        anchor: Anchor,
        store: Option<Box<dyn AnchorStore>>,
    ) -> Self {
        let mut followed = followed;
        if let Some(text) = store.as_ref().and_then(|store| store.load()) {
            match serde_json::from_str::<AnchorSuccessionChain>(&text) {
                Ok(persisted) => {
                    let restored = followed.restore(&persisted);
                    if let Some(refusal) = restored.refusal {
                        log::warn!(
                            "The saved {} anchor was replayed only in part: {refusal}",
                            anchor.name()
                        );
                    }
                }
                Err(_) => log::warn!("The saved {} anchor does not parse", anchor.name()),
            }
        }
        Self {
            anchor,
            held: Mutex::new(followed),
            store,
            started: AtomicBool::new(false),
            seen: Mutex::new(HeldMarks::default()),
            seen_store: None,
            floors: Mutex::new(BTreeMap::new()),
            floor_store: None,
        }
    }

    /// This follower with the `/v3` routes it has taken a verified document
    /// from kept in `store`, and restored from it now. A store that cannot be
    /// read (damaged, unparsable, unreadable, empty) heals: it counts as every
    /// `/v3` document route marked ([`ALL_ROUTES_MARKED_KEY`]) and is
    /// rewritten so, with one warning, and the follower starts. A rewrite
    /// that fails is not tried again in the process and says once that it
    /// could not be saved; every route stays marked for the process, as does
    /// any mark that cannot be saved.
    #[must_use]
    pub fn with_seen_store(mut self, store: Option<Box<dyn AnchorStore>>) -> Self {
        self.seen_store = store;
        self.take_in_saved_marks(&mut self.seen_lock());
        self
    }

    /// Whether a verified document was taken from the `/v3` route `path`, or
    /// the store healed to every route marked, so that a `404` there is a
    /// refusal.
    #[must_use]
    pub fn has_seen(&self, path: &str) -> bool {
        self.seen_lock().is_seen(path)
    }

    /// Take into `held` the marks the store holds now, healing it when it is
    /// damaged. Nothing to read once every route is marked.
    fn take_in_saved_marks(&self, held: &mut HeldMarks) {
        let Some(store) = &self.seen_store else {
            return;
        };
        if held.all || held.take_in(&store.stored()) {
            return;
        }
        held.heal();
        store.update_stored(&mut |on_disk| held.merge(&on_disk));
    }

    /// This follower with the generation floor of each `/v3` route kept in
    /// `store`, and restored from it now. A store that cannot be read, or
    /// does not parse, counts as no floor; a floor that cannot be saved holds
    /// for the life of the process.
    #[must_use]
    pub fn with_floor_store(mut self, store: Option<Box<dyn AnchorStore>>) -> Self {
        if let Some(text) = store.as_ref().and_then(|store| store.load()) {
            match parse_floors(&text) {
                Some(floors) => merge_floors(&mut self.floors_lock(), &floors),
                None => log::warn!("The saved /v3 floors do not parse"),
            }
        }
        self.floor_store = store;
        self
    }

    /// The generation of the newest document taken from the `/v3` route
    /// `path`, `0` before any, whatever anchors it was taken under. The floors
    /// another process of the install saved (the iOS app and its tunnel
    /// extension share their file) are taken in first. Test-only: a reader
    /// rule over it would bind past an anchor rotation, which the floor
    /// check of [`read_document`] never does.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn floor(&self, path: &str) -> u64 {
        self.held_floors()
            .get(path)
            .map_or(0, |floor| floor.generation)
    }

    /// The generation below which a document of `path` read under the
    /// anchor generations `anchors` is refused ([`Floor::under`]).
    fn floor_under(&self, path: &str, anchors: &[u64]) -> u64 {
        self.held_floors()
            .get(path)
            .map_or(0, |floor| floor.under(anchors))
    }

    /// The floors held, the store's taken in first.
    fn held_floors(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Floor>> {
        let mut floors = self.floors_lock();
        if let Some(saved) = self.saved_floors() {
            merge_floors(&mut floors, &saved);
        }
        floors
    }

    /// The floors the store holds now, `None` without a store or a readable
    /// one.
    fn saved_floors(&self) -> Option<BTreeMap<String, Floor>> {
        parse_floors(&self.floor_store.as_ref()?.load()?)
    }

    fn floors_lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Floor>> {
        // Every floor only ever moves forward, one at a time, so a panic
        // while the map was held leaves floors that are still true.
        self.floors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Raise the floor of `path` to `generation`, taken under the anchor
    /// generations `anchors`, and bring the store up to the floors held.
    /// `false` when, meanwhile, another read raised the floor past
    /// `generation` under the same anchors: the document is then older than
    /// one taken, and is not handed on. As with the marks ([`Self::keep`]),
    /// the file may be shared with another process (the iOS app and its
    /// tunnel extension): its floors are taken in and the file written back
    /// in one merge under the lock both processes take
    /// ([`AnchorStore::update`]), so neither drops the other's newest floor.
    /// Merged under this process's lock too, so two reads of it cannot leave
    /// the lower floor on disk.
    fn raise_floor(&self, path: &str, anchors: Vec<u64>, generation: u64) -> bool {
        let mut floors = self.floors_lock();
        let taken = BTreeMap::from([(path.to_owned(), Floor::new(anchors.clone(), generation))]);
        let mut merge = |on_disk: Option<String>| {
            let on_disk = on_disk
                .as_deref()
                .and_then(parse_floors)
                .unwrap_or_default();
            merge_floors(&mut floors, &on_disk);
            let holds = floors
                .get(path)
                .is_none_or(|floor| generation >= floor.under(&anchors));
            merge_floors(&mut floors, &taken);
            (holds, (*floors != on_disk).then(|| floors_text(&floors)))
        };
        match &self.floor_store {
            Some(store) => {
                let mut holds = true;
                store.update(&mut |on_disk| {
                    let (held, text) = merge(on_disk);
                    holds = held;
                    text
                });
                holds
            }
            None => merge(None).0,
        }
    }

    fn seen_lock(&self) -> std::sync::MutexGuard<'_, HeldMarks> {
        // The set only ever grows, one route at a time, so a panic while it
        // was held leaves a set that is still true.
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// One `/v3` answer of `path`, read under the sticky rule, with the marks
    /// kept once a document verified. The marks another process of the
    /// install saved are taken in first, so its mark refuses a `404` here
    /// too, and a store found damaged heals first. The document is verified
    /// on a copy of the marks, outside their lock, so one read never waits
    /// behind the verification of another; marks only grow, so the copy is
    /// merged back.
    fn read_sticky<T, E>(
        &self,
        path: &str,
        status: u16,
        body: &str,
        verify: impl FnOnce(&str) -> Result<T, E>,
    ) -> V3Read<T, E> {
        let mut seen = {
            let mut held = self.seen_lock();
            self.take_in_saved_marks(&mut held);
            held.reading(path)
        };
        let sticky = read_v3_sticky(&mut seen, path, status, body, verify);
        if matches!(sticky.read, V3Read::Verified(_)) {
            self.keep(&seen);
        }
        sticky.read
    }

    /// Merge `read` into the marks held, and bring the store up to them.
    /// The file may be shared with another process (the iOS app and its
    /// tunnel extension keep theirs in one App Group container): its marks
    /// are taken in and the file written back in one merge under the lock
    /// both processes take ([`AnchorStore::update`]), so neither drops a mark
    /// the other saved. Merged under this process's lock too, so two reads of
    /// it cannot leave the smaller set on disk. A store found damaged here
    /// heals ([`HeldMarks::merge`]).
    fn keep(&self, read: &V3Seen) {
        let mut held = self.seen_lock();
        held.routes.restore(&read.persisted());
        let Some(store) = &self.seen_store else {
            return;
        };
        store.update_stored(&mut |on_disk| held.merge(&on_disk));
    }

    /// The follower of `anchor` that a build for `env` ships, restored from
    /// `store`. `None` when the environment has no such anchor, or when the
    /// anchor holds no current key that signs documents: no `/v3` document
    /// can verify under it, and the client reads the legacy route alone.
    #[must_use]
    pub fn shipped(
        env: ProductEnv,
        anchor: Anchor,
        store: Option<Box<dyn AnchorStore>>,
    ) -> Option<Self> {
        let table = env.contract_environment().anchor_table(anchor).ok()?;
        let followed = FollowedAnchor::shipped(&table).ok()?;
        if followed
            .anchor()
            .keys()
            .iter()
            .all(|key| key.purpose != KeyPurpose::Objects)
        {
            return None;
        }
        Some(Self::new(followed, anchor, store))
    }

    /// The anchor followed.
    #[must_use]
    pub const fn anchor(&self) -> Anchor {
        self.anchor
    }

    /// The generation held.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().generation()
    }

    /// What the `/v3` verifiers take: the anchor held and its document row.
    #[must_use]
    pub fn trust(&self) -> EnvelopeTrust {
        self.lock().trust()
    }

    /// The trust held and its generation, taken under one lock.
    fn trust_and_generation(&self) -> (EnvelopeTrust, u64) {
        let held = self.lock();
        (held.trust(), held.generation())
    }

    /// The path of this anchor's succession chain.
    #[must_use]
    pub fn succession_path(&self) -> String {
        ANCHOR_SUCCESSION_PATH_V3.replace("{anchor}", self.anchor.name())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FollowedAnchor> {
        // A panic while the lock was held leaves a follower that never moves
        // backwards (every step of the contract's follower is all or nothing
        // per statement), so its state is still the newest verified one.
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Ask for the succession chain and follow it. When the anchor moved to a
    /// later generation ([`Followed::advanced`]) the statements are saved. A
    /// `404` means the anchor never rotated, and the anchor held stays; so
    /// does it on any other answer that is not a chain.
    pub async fn follow<G, F>(&self, get: &G) -> Followed
    where
        G: Fn(String) -> F,
        F: Future<Output = Answer>,
    {
        let unmoved = Followed {
            advanced: false,
            refusal: None,
        };
        let Answer::Http { status, body } = get(self.succession_path()).await else {
            return unmoved;
        };
        self.started.store(true, Ordering::Release);
        if status != 200 {
            if status != 404 {
                log::debug!(
                    "The {} anchor succession route answered {status}",
                    self.anchor.name()
                );
            }
            return unmoved;
        }
        let Ok(chain) = serde_json::from_str::<AnchorSuccessionChain>(&body) else {
            log::warn!(
                "The {} anchor succession chain does not parse",
                self.anchor.name()
            );
            return unmoved;
        };
        let mut held = self.lock();
        let followed = held.apply_chain(&chain);
        if let Some(refusal) = &followed.refusal {
            log::warn!(
                "The {} anchor succession chain is refused: {refusal}",
                self.anchor.name()
            );
        }
        if followed.advanced {
            log::info!(
                "The {} anchor moved to generation {}",
                self.anchor.name(),
                held.generation()
            );
            // Saved under the lock, so two follows that both advanced cannot
            // leave the older state on disk.
            if let (Some(store), Ok(text)) = (&self.store, serde_json::to_string(&held.persisted()))
            {
                store.save(&text);
            }
        }
        followed
    }

    /// Read the `/v3` document at `path` and verify it with `verify` under
    /// the anchor held. The chain is asked for first when this process has
    /// not had it answered yet, and again after a refused document: when the
    /// anchor moved, the same body is verified once more under the new trust.
    /// A `404` on a route a verified document was taken from is refused
    /// ([`V3Refusal::Withdrawn`]); a verified document marks its route.
    /// `verify` carries the reader's acceptance rules too, so a document they
    /// refuse marks nothing.
    ///
    /// # Errors
    ///
    /// [`Unanswered`] when the document route gave no HTTP answer.
    ///
    /// Test-only: it neither checks nor raises the floor of the route, so
    /// every reader goes through [`read_document`].
    #[cfg(test)]
    pub(crate) async fn read<T, E, G, F>(
        &self,
        get: &G,
        path: &str,
        verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
    ) -> Result<V3Read<T, E>, Unanswered>
    where
        G: Fn(String) -> F,
        F: Future<Output = Answer>,
    {
        self.read_with(&[], get, path, verify).await
    }

    /// `read` of a document also signed under the anchors `also`
    /// follow (the multi-hop directory, under the server anchor and the
    /// multi-hop root): their chains are asked for at start and after a
    /// refused document too, and `verify` reads their trust itself. The
    /// routes seen are this follower's.
    ///
    /// # Errors
    ///
    /// [`Unanswered`] when the document route gave no HTTP answer.
    #[cfg(test)]
    pub(crate) async fn read_with<T, E, G, F>(
        &self,
        also: &[&AnchorFollower],
        get: &G,
        path: &str,
        verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
    ) -> Result<V3Read<T, E>, Unanswered>
    where
        G: Fn(String) -> F,
        F: Future<Output = Answer>,
    {
        self.read_refollowing(
            also,
            get,
            path,
            |raw, held: &Held| verify(raw, &held.trust),
            |_| true,
        )
        .await
    }

    /// The trust of this follower and of those `also` follow, with their
    /// generations, each follower's taken under its one lock.
    fn held_with(&self, also: &[&Self]) -> Held {
        let (trust, generation) = self.trust_and_generation();
        let (also, generations): (Vec<EnvelopeTrust>, Vec<u64>) = also
            .iter()
            .map(|follower| follower.trust_and_generation())
            .unzip();
        Held {
            trust,
            also,
            anchors: std::iter::once(generation).chain(generations).collect(),
        }
    }

    /// Read the `/v3` document at `path` and verify it with `verify` under
    /// the anchor held, and under those `also` follow (the multi-hop
    /// directory, under the server anchor and the multi-hop root). The
    /// chains are asked for first when this process has not had them
    /// answered yet. A `404` on a route a verified document was taken from is
    /// refused ([`V3Refusal::Withdrawn`]); a verified document marks its
    /// route. `untrusted` tells which refusals of `verify` may come from an
    /// anchor that moved: only those ask for the
    /// chains again. A document the reader's own rules refuse (it lapsed, it
    /// is older than one taken) verified under the anchors held, and a chain
    /// would change nothing about it. Each verification takes the trust of
    /// every anchor once ([`Held`]), and reads nothing of the followers after.
    async fn read_refollowing<T, E, G, F>(
        &self,
        also: &[&AnchorFollower],
        get: &G,
        path: &str,
        verify: impl Fn(&str, &Held) -> Result<T, E>,
        untrusted: impl Fn(&E) -> bool,
    ) -> Result<V3Read<T, E>, Unanswered>
    where
        G: Fn(String) -> F,
        F: Future<Output = Answer>,
    {
        for follower in std::iter::once(self).chain(also.iter().copied()) {
            if !follower.started.load(Ordering::Acquire) {
                // Logged by `follow`; the read goes on under whatever is held.
                let _ = follower.follow(get).await;
            }
        }
        let Answer::Http { status, body } = get(path.to_owned()).await else {
            return Err(Unanswered);
        };
        let held = self.held_with(also);
        let read = self.read_sticky(path, status, &body, |raw| verify(raw, &held));
        let V3Read::Refused(V3Refusal::Document(error)) = &read else {
            return Ok(read);
        };
        if !untrusted(error) {
            return Ok(read);
        }
        let mut advanced = false;
        for follower in std::iter::once(self).chain(also.iter().copied()) {
            advanced |= follower.follow(get).await.advanced;
        }
        if !advanced {
            return Ok(read);
        }
        let held = self.held_with(also);
        Ok(self.read_sticky(path, status, &body, |raw| verify(raw, &held)))
    }
}

/// The trust a `/v3` document is verified under, taken once per
/// verification: the reading follower's, those of the anchors it reads with,
/// and their generations, the reading follower's first. The floor of a
/// document is checked and raised under these generations alone, so a chain
/// another read follows meanwhile cannot file a document verified under the
/// retired key under the new anchor.
struct Held {
    trust: EnvelopeTrust,
    also: Vec<EnvelopeTrust>,
    anchors: Vec<u64>,
}

/// What a reader of one document does after its `/v3` read.
#[derive(Debug)]
pub enum DocumentRead<T> {
    /// The `/v3` document verified: the reader takes it as it would take
    /// a verified legacy one, its own freshness and rollback rules included.
    Verified(T),
    /// Read the legacy route: the `/v3` route answered `404` and no verified
    /// document was ever taken from it, or the build follows no anchor that
    /// `/v3` documents could verify under.
    Legacy,
    /// The `/v3` answer is refused. The reader keeps what it holds and never
    /// reads the legacy route on it.
    Refused {
        /// The status of a refused answer other than `200` and `404`, for a
        /// reader that retries a server error sooner; `None` for a document
        /// refused, and for a `404` on a route a document was taken from.
        status: Option<u16>,
    },
    /// The `/v3` route gave no HTTP answer: the reader retries as after any
    /// transport failure.
    Unanswered,
}

impl<T> DocumentRead<T> {
    /// The same read, its verified document mapped by `f`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> DocumentRead<U> {
        match self {
            Self::Verified(document) => DocumentRead::Verified(f(document)),
            Self::Legacy => DocumentRead::Legacy,
            Self::Refused { status } => DocumentRead::Refused { status },
            Self::Unanswered => DocumentRead::Unanswered,
        }
    }
}

/// Why a `/v3` document that reached the reader's rules is not taken.
#[derive(Debug)]
enum Unaccepted<E> {
    /// It does not verify.
    Verify(E),
    /// It verifies, and the reader's rules refuse it (it lapsed, or it is
    /// older than the one the reader holds).
    Refused,
    /// It verifies, and its generation is below the floor of its route: an
    /// older document than one already taken from it, served again.
    RolledBack,
}

impl<E: std::fmt::Display> std::fmt::Display for Unaccepted<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Verify(error) => error.fmt(f),
            Self::Refused => f.write_str("the document is not accepted"),
            Self::RolledBack => f.write_str("the document is older than one already taken"),
        }
    }
}

/// Read the `/v3` document at `path` under `follower`, as every reader of
/// the app does: [`DocumentRead::Legacy`] without a follower, or on a `404`
/// from a route no verified document was taken from yet.
///
/// Every rule that takes or refuses a document runs here, inside the
/// verification, before the route is marked: a document that verifies with
/// `verify` and that the reader's own rules `refused` (it lapsed, it is older
/// than the one the reader holds), or whose `generation` is below the floor
/// of its route (an older document than one already taken under the same
/// anchors, served again), is refused like one that does not verify. It marks
/// nothing, raises no floor, and asks for no succession chain, since it
/// verified under the anchors held. A floor set before a succession chain
/// moved an anchor on binds no more ([`Floor::under`]), so a document of an
/// inflated generation signed with a compromised key locks no route past the
/// rotation that retires that key. A reader then takes a
/// [`DocumentRead::Verified`] document as it is, with no second check of its
/// own. The refusal is logged by its class only.
pub async fn read_document<T, E, G, F>(
    follower: Option<&AnchorFollower>,
    get: &G,
    path: &str,
    verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
    refused: impl Fn(&T) -> bool,
    generation: impl Fn(&T) -> u64,
) -> DocumentRead<T>
where
    E: std::fmt::Display,
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    read_document_under(
        follower,
        get,
        path,
        verify,
        |document, _| refused(document),
        generation,
    )
    .await
    .map(|(document, _)| document)
}

/// [`read_document`] for a reader that keeps a limit of its own as a
/// [`Floor`]: `refused` is given the anchor generations the document verified
/// under, to judge that floor by ([`Floor::under`]), and a document taken
/// comes with them, to raise it by. A limit kept so is released by the
/// rotation that releases the floor of the route.
pub async fn read_document_under<T, E, G, F>(
    follower: Option<&AnchorFollower>,
    get: &G,
    path: &str,
    verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
    refused: impl Fn(&T, &[u64]) -> bool,
    generation: impl Fn(&T) -> u64,
) -> DocumentRead<(T, Vec<u64>)>
where
    E: std::fmt::Display,
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    read_document_with(
        follower,
        &[],
        get,
        path,
        |raw, held: &Held| verify(raw, &held.trust),
        refused,
        generation,
    )
    .await
}

/// The generations this process holds of `anchors`, in that order, `0` for
/// an anchor it follows no follower of: what a reader raises a limit of its
/// own under ([`Floor`]) after a read that verified nothing under them (a
/// legacy route, a copy loaded from its cache).
#[must_use]
pub fn anchors_held(anchors: &[Anchor]) -> Vec<u64> {
    anchors
        .iter()
        .map(|&anchor| follower(anchor).map_or(0, AnchorFollower::generation))
        .collect()
}

/// Follow the chain of each of `followers` that holds an older generation of
/// its anchor than `recorded` names for it (in the same order): a [`Floor`]
/// another process of the install recorded under those generations, which
/// that process reached by a chain this one has not followed. Once followed,
/// this process no longer verifies a document under a key that chain
/// retired. Judged before it, a process behind on one anchor and ahead on
/// another finds the floor released ([`Floor::under`]) while it still
/// verifies under the retired key, and would take an older document that key
/// signed. Asks for nothing when no follower is behind.
pub async fn follow_behind<G, F>(followers: &[&AnchorFollower], recorded: &[u64], get: &G)
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    for (follower, &recorded) in followers.iter().zip(recorded) {
        if recorded > follower.generation() {
            // Logged by `follow`; the reader goes on under whatever is held.
            let _ = follower.follow(get).await;
        }
    }
}

/// [`read_document`] of a document also signed under the anchors `also`
/// follow, whose trust `verify` takes from [`Held::also`].
async fn read_document_with<T, E, G, F>(
    follower: Option<&AnchorFollower>,
    also: &[&AnchorFollower],
    get: &G,
    path: &str,
    verify: impl Fn(&str, &Held) -> Result<T, E>,
    refused: impl Fn(&T, &[u64]) -> bool,
    generation: impl Fn(&T) -> u64,
) -> DocumentRead<(T, Vec<u64>)>
where
    E: std::fmt::Display,
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    let Some(follower) = follower else {
        return DocumentRead::Legacy;
    };
    // A floor of the route another process of the install recorded under a
    // newer generation of an anchor than this one holds: that process
    // followed a chain this one has not. Follow it first, so a document of the
    // key that chain retired no longer verifies here: a process behind on one
    // anchor and ahead on another would otherwise find the floor released and
    // take an older document of the retired key ([`follow_behind`]).
    let recorded = follower
        .held_floors()
        .get(path)
        .map(|floor| floor.anchors.clone());
    if let Some(recorded) = recorded {
        let followers = std::iter::once(follower)
            .chain(also.iter().copied())
            .collect::<Vec<&AnchorFollower>>();
        follow_behind(&followers, &recorded, get).await;
    }
    // The floor first: a reader's rule may act as it accepts (the Android
    // dial's check adopts the directory's signed client floor). The floor is
    // checked, and later raised, under the generations of the very trust the
    // document verified under ([`Held`], [`Floor::under`]); so are the limits
    // the reader keeps itself (`refused`).
    let accepted = |raw: &str, held: &Held| match verify(raw, held) {
        Ok(document) if generation(&document) < follower.floor_under(path, &held.anchors) => {
            Err(Unaccepted::RolledBack)
        }
        Ok(document) if refused(&document, &held.anchors) => Err(Unaccepted::Refused),
        Ok(document) => Ok((document, held.anchors.clone())),
        Err(error) => Err(Unaccepted::Verify(error)),
    };
    let read = follower
        .read_refollowing(also, get, path, accepted, |unaccepted| {
            matches!(unaccepted, Unaccepted::Verify(_))
        })
        .await;
    match read {
        Ok(V3Read::Verified((document, anchors))) => {
            if follower.raise_floor(path, anchors.clone(), generation(&document)) {
                DocumentRead::Verified((document, anchors))
            } else {
                // Another read of this route took a newer document meanwhile.
                log::warn!("{path}: a newer document was taken meanwhile, keeping what is held");
                DocumentRead::Refused { status: None }
            }
        }
        Ok(V3Read::FallBack) => DocumentRead::Legacy,
        Ok(V3Read::Refused(refusal)) => {
            log::warn!("{path}: {refusal}, keeping what is held");
            DocumentRead::Refused {
                status: match refusal {
                    V3Refusal::Status(status) => Some(status),
                    _ => None,
                },
            }
        }
        Err(Unanswered) => DocumentRead::Unanswered,
    }
}

/// The `/v3` multi-hop directory, read under `server` (its envelope) and
/// `root` (its operational certificate and node list), each followed along
/// its own succession chain, as every reader of the app reads it. The routes
/// seen are the server follower's. [`DocumentRead::Legacy`] when either
/// anchor is not followed. `refused` holds the reader's acceptance rules over
/// a directory that verifies, its raw body beside it (expiry, the floor the
/// reader holds, the check of the dial it feeds): a directory it refuses is
/// refused like one that does not verify, and marks nothing; so is one below
/// the floor of the route ([`read_document`]). The raw body comes with the
/// directory, for a reader that keeps it, and so do the server and root
/// generations it verified under, which `refused` is given too: a limit the
/// reader keeps itself is a [`Floor`] judged and raised under them
/// ([`read_document_under`]).
pub async fn read_multihop_directory_under<G, F>(
    server: Option<&AnchorFollower>,
    root: Option<&AnchorFollower>,
    get: &G,
    refused: impl Fn(&str, &VerifiedMultiHopDirectoryV3, &[u64]) -> bool,
) -> DocumentRead<((String, VerifiedMultiHopDirectoryV3), Vec<u64>)>
where
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    let Some(root) = root else {
        return DocumentRead::Legacy;
    };
    let verify = |raw: &str, held: &Held| {
        let trust = DirectoryTrustV3 {
            server: held.trust.clone(),
            // `held.also` is the root's trust, read with the server's.
            root: held.also.first().cloned().unwrap_or_else(|| root.trust()),
        };
        verify_multihop_directory_v3(raw, &trust).map(|directory| (raw.to_owned(), directory))
    };
    read_document_with(
        server,
        &[root],
        get,
        MULTIHOP_DIRECTORY_PATH_V3,
        verify,
        |(raw, directory), anchors| refused(raw, directory, anchors),
        |(_, directory)| directory.directory.generation,
    )
    .await
}

/// The `/v3` directory trust of this process: both anchors as its followers
/// hold them now, for a reader that verifies a directory it kept. `None`
/// when either anchor is not followed.
#[must_use]
pub fn directory_trust() -> Option<DirectoryTrustV3> {
    Some(DirectoryTrustV3 {
        server: follower(Anchor::ServerKey)?.trust(),
        root: follower(Anchor::MultihopRoot)?.trust(),
    })
}

/// The process-wide followers, one per anchor, installed once.
/// The anchors this build follows: the server anchor, which every `/v3`
/// document the app reads is signed under, and the multi-hop root, which
/// the `/v3` directory's operational certificate and node list are signed
/// under.
struct Followers {
    server: Option<AnchorFollower>,
    root: Option<AnchorFollower>,
}

static FOLLOWERS: OnceLock<Followers> = OnceLock::new();

/// Install the followers of this build's anchors, kept in `dir` (the daemon's
/// cache directory, the Android app's files directory, the iOS App Group
/// container), with the `/v3` routes they have taken a document from and the
/// generation floor of each kept beside them, under the scope of the API at
/// `api_url` ([`state_scope`]). The first call wins, and so does a read that
/// came before any call: it installs followers kept for the life of the
/// process only, for the compiled API. Call it before the first `/v3` read,
/// with the API base every read of the process goes to.
pub fn install_followers(dir: Option<&Path>, api_url: &str) {
    FOLLOWERS.get_or_init(|| followers_in(dir, crate::CURRENT, api_url));
}

fn followers_in(dir: Option<&Path>, env: ProductEnv, api_url: &str) -> Followers {
    let follower = |anchor| {
        let store = dir.map(|dir| Box::new(FileStore::in_dir(dir, anchor)) as Box<dyn AnchorStore>);
        AnchorFollower::shipped(env, anchor, store)
    };
    let scope = state_scope(env, api_url);
    let seen = dir.map(|dir| Box::new(FileStore::seen_in_dir(dir, &scope)) as Box<dyn AnchorStore>);
    let floors =
        dir.map(|dir| Box::new(FileStore::floors_in_dir(dir, &scope)) as Box<dyn AnchorStore>);
    Followers {
        // The routes seen and their floors are kept by the server follower
        // alone: every `/v3` document is read under it, the root follower
        // only lends its trust.
        server: follower(Anchor::ServerKey)
            .map(|follower| follower.with_seen_store(seen).with_floor_store(floors)),
        root: follower(Anchor::MultihopRoot),
    }
}

/// This process's follower of `anchor`, `None` when the build ships no
/// current key for it, or follows no such anchor: the client then reads the
/// legacy routes alone.
#[must_use]
pub fn follower(anchor: Anchor) -> Option<&'static AnchorFollower> {
    let followers = FOLLOWERS.get_or_init(|| followers_in(None, crate::CURRENT, crate::API_URL));
    match anchor {
        Anchor::ServerKey => followers.server.as_ref(),
        Anchor::MultihopRoot => followers.root.as_ref(),
        _ => None,
    }
}

#[cfg(any(test, feature = "test-helpers"))]
pub mod test_helpers;

#[cfg(test)]
mod tests;

//! The anchors a running client verifies its `/v3` documents under, followed
//! along their succession chains and kept between runs: the one place the
//! desktop daemon, the Android library and the iOS library read a `/v3`
//! document through.
//!
//! The rules themselves are the contract's ([`warren_contract::v3_read`]): a
//! `404` alone falls back to the legacy route, any other answer that does not
//! verify is a refusal, and the follower never moves to a lower generation.
//! This module adds what each platform would otherwise write three times: the
//! process-wide follower of each anchor, the store its statements are kept in,
//! the chain fetched once at start and again after a refused document, and the
//! document verified once more when the chain moved the anchor.
//!
//! The HTTP stays the platform's: every entry point takes a `get` that answers
//! one path of the API, so the daemon keeps its resolver, Android its
//! protected socket and iOS its REST stack.

use std::future::Future;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use warren_contract::envelope::EnvelopeTrust;
use warren_contract::product::{ANCHOR_SUCCESSION_PATH_V3, Anchor, AnchorSuccessionChain};
use warren_contract::v3_read::{Followed, FollowedAnchor, V3Read, V3Refusal, read_v3};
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

    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl AnchorStore for FileStore {
    fn load(&self) -> Option<String> {
        let file = std::fs::File::open(&self.path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut text = String::new();
        file.take(STORE_MAX_BYTES + 1)
            .read_to_string(&mut text)
            .ok()?;
        (text.len() as u64 <= STORE_MAX_BYTES).then_some(text)
    }

    fn save(&self, persisted: &str) {
        // A temporary file of an unpredictable name, created exclusively, so
        // two processes of one install (the iOS app and its extension, an old
        // and a new daemon) never share one, and a name planted in advance
        // (a symlink) is never written through.
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let written = tempfile::NamedTempFile::new_in(dir)
            .and_then(|mut tmp| {
                std::io::Write::write_all(&mut tmp, persisted.as_bytes())?;
                Ok(tmp)
            })
            .and_then(|tmp| tmp.persist(&self.path).map_err(|error| error.error));
        if let Err(error) = written {
            log::warn!("The followed anchor could not be saved: {}", error.kind());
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
        }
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
    ///
    /// # Errors
    ///
    /// [`Unanswered`] when the document route gave no HTTP answer.
    pub async fn read<T, E, G, F>(
        &self,
        get: &G,
        path: &str,
        verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
    ) -> Result<V3Read<T, E>, Unanswered>
    where
        G: Fn(String) -> F,
        F: Future<Output = Answer>,
    {
        if !self.started.load(Ordering::Acquire) {
            // Logged by `follow`; the read goes on under whatever is held.
            let _ = self.follow(get).await;
        }
        let Answer::Http { status, body } = get(path.to_owned()).await else {
            return Err(Unanswered);
        };
        let trust = self.trust();
        match read_v3(status, &body, |raw| verify(raw, &trust)) {
            V3Read::Refused(V3Refusal::Document(_)) if self.follow(get).await.advanced => {
                let trust = self.trust();
                Ok(read_v3(status, &body, |raw| verify(raw, &trust)))
            }
            read => Ok(read),
        }
    }
}

/// What a reader of one document does after its `/v3` read.
#[derive(Debug)]
pub enum DocumentRead<T> {
    /// The `/v3` document verified: the reader takes it as it would take
    /// a verified legacy one, its own freshness and rollback rules included.
    Verified(T),
    /// Read the legacy route: the `/v3` route answered `404`, or the build
    /// follows no anchor that `/v3` documents could verify under.
    Legacy,
    /// The `/v3` answer is refused. The reader keeps what it holds and never
    /// reads the legacy route on it.
    Refused {
        /// The status of a refused answer other than `200`, for a reader
        /// that retries a server error sooner; `None` for a document refused.
        status: Option<u16>,
    },
    /// The `/v3` route gave no HTTP answer: the reader retries as after any
    /// transport failure.
    Unanswered,
}

/// Read the `/v3` document at `path` under `follower`, as every reader of
/// the app does: [`DocumentRead::Legacy`] without a follower or on a `404`
/// alone. The refusal is logged by its class only.
pub async fn read_document<T, E, G, F>(
    follower: Option<&AnchorFollower>,
    get: &G,
    path: &str,
    verify: impl Fn(&str, &EnvelopeTrust) -> Result<T, E>,
) -> DocumentRead<T>
where
    E: std::fmt::Display,
    G: Fn(String) -> F,
    F: Future<Output = Answer>,
{
    let Some(follower) = follower else {
        return DocumentRead::Legacy;
    };
    match follower.read(get, path, verify).await {
        Ok(V3Read::Verified(document)) => DocumentRead::Verified(document),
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

/// The process-wide followers, one per anchor, installed once.
/// The anchors this build follows: the server anchor, which every `/v3`
/// document the app reads is signed under. The multi-hop root joins it when
/// the app reads a `/v3` document signed under that one.
struct Followers {
    server: Option<AnchorFollower>,
}

static FOLLOWERS: OnceLock<Followers> = OnceLock::new();

/// Install the followers of this build's anchors, kept in `dir` (the daemon's
/// cache directory, the Android app's files directory, the iOS App Group
/// container). The first call wins, and so does a read that came before any
/// call: it installs followers kept for the life of the process only. Call it
/// before the first `/v3` read.
pub fn install_followers(dir: Option<&Path>) {
    FOLLOWERS.get_or_init(|| followers_in(dir));
}

fn followers_in(dir: Option<&Path>) -> Followers {
    let follower = |anchor| {
        let store = dir.map(|dir| Box::new(FileStore::in_dir(dir, anchor)) as Box<dyn AnchorStore>);
        AnchorFollower::shipped(crate::CURRENT, anchor, store)
    };
    Followers {
        server: follower(Anchor::ServerKey),
    }
}

/// This process's follower of `anchor`, `None` when the build ships no
/// current key for it, or follows no such anchor: the client then reads the
/// legacy routes alone.
#[must_use]
pub fn follower(anchor: Anchor) -> Option<&'static AnchorFollower> {
    let followers = FOLLOWERS.get_or_init(|| followers_in(None));
    match anchor {
        Anchor::ServerKey => followers.server.as_ref(),
        _ => None,
    }
}

#[cfg(any(test, feature = "test-helpers"))]
pub mod test_helpers;

#[cfg(test)]
mod tests;

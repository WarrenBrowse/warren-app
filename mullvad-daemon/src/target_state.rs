use mullvad_types::states::TargetState;
use std::{
    future::Future,
    ops::Deref,
    path::{Path, PathBuf},
};
use talpid_types::ErrorExt;
use tokio::{fs, io};

/// State to use by default if there is no cache.
const DEFAULT_TARGET_STATE: TargetState = TargetState::Unsecured;
const TARGET_START_STATE_FILE: &str = "target-start-state.json";

/// Persists the target state to a file, which is only removed if the instance is dropped cleanly.
pub struct PersistentTargetState {
    state: TargetState,
    cache_path: PathBuf,
    locked: bool,
    /// True when this state came from a cache file the previous daemon left
    /// behind, which only happens when that daemon did not exit cleanly (a
    /// host crash, a power loss, a SIGKILL). It is the one signal that
    /// separates "the tunnel is up because the user asked" from "the tunnel
    /// is up because we restored it on their behalf", and neither
    /// `auto_connect` nor the GUI's launch-at-login can express it.
    restored_from_cache: bool,
    /// Whether the user wants a tunnel, for a task that must act only then
    /// (the directory updater's re-reads off a withdrawn pin).
    secured: tokio::sync::watch::Sender<bool>,
}

impl PersistentTargetState {
    /// Initialize using the current target state (if there is one)
    pub async fn new(cache_dir: &Path) -> Self {
        let cache_path = cache_dir.join(TARGET_START_STATE_FILE);
        let TargetStateInner {
            state,
            update_cache,
            restored_from_cache,
        } = Self::read_target_state(&cache_path, fs::read_to_string).await;
        let state = PersistentTargetState {
            secured: tokio::sync::watch::channel(state == TargetState::Secured).0,
            state,
            cache_path,
            locked: false,
            restored_from_cache,
        };
        if update_cache {
            state.save().await;
        }
        state
    }

    /// Construct a [`TargetState`] from cache.
    ///
    /// `read_cache` allows the caller to decide how to read from a cache of
    /// [`TargetState`].
    ///
    /// This function will always succeed, even in the presence of IO
    /// operations. Errors are handled gracefully by defaulting to safe target
    /// states if necessary.
    async fn read_target_state<F, R>(cache: &Path, read_cache: F) -> TargetStateInner
    where
        F: FnOnce(PathBuf) -> R,
        R: Future<Output = io::Result<String>>,
    {
        match read_cache(cache.to_path_buf()).await {
            Ok(content) => serde_json::from_str(&content)
                .map(|state| {
                    log::info!(
                        "Loaded cached target state \"{}\" from {}",
                        state,
                        cache.display()
                    );
                    TargetStateInner {
                        state,
                        update_cache: false,
                        restored_from_cache: true,
                    }
                })
                .unwrap_or_else(|error| {
                    log::error!(
                        "{}",
                        error.display_chain_with_msg("Failed to parse cached target tunnel state")
                    );
                    TargetStateInner {
                        state: TargetState::Secured,
                        update_cache: true,
                        restored_from_cache: true,
                    }
                }),

            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log::debug!("No cached target state to load");
                TargetStateInner {
                    state: DEFAULT_TARGET_STATE,
                    update_cache: false,
                    restored_from_cache: false,
                }
            }
            Err(error) => {
                log::error!(
                    "{}",
                    error.display_chain_with_msg("Failed to read cached target tunnel state")
                );
                TargetStateInner {
                    state: TargetState::Secured,
                    update_cache: true,
                    restored_from_cache: true,
                }
            }
        }
    }

    /// Whether this state was recovered from a cache file left behind by a
    /// daemon that did not exit cleanly. See the field's documentation.
    pub fn restored_from_cache(&self) -> bool {
        self.restored_from_cache
    }

    /// Force the initial target state to be 'secured'
    pub async fn new_secured(cache_dir: &Path) -> Self {
        let cache_path = cache_dir.join(TARGET_START_STATE_FILE);
        let state = PersistentTargetState {
            state: TargetState::Secured,
            cache_path,
            locked: false,
            // Forced by the `auto_connect` setting, not recovered from a
            // previous run: the user configured this and the UI says so.
            restored_from_cache: false,
            secured: tokio::sync::watch::channel(true).0,
        };
        state.save().await;
        state
    }

    pub async fn set(&mut self, new_state: TargetState) {
        if new_state != self.state {
            self.state = new_state;
            self.secured.send_replace(new_state == TargetState::Secured);
            self.save().await;
        }
    }

    /// Watches whether the user wants a tunnel.
    pub fn watch_secured(&self) -> tokio::sync::watch::Receiver<bool> {
        self.secured.subscribe()
    }

    /// Prevent the file from being removed when the instance is dropped.
    pub fn lock(&mut self) {
        self.locked = true;
    }

    /// Async destructor
    pub async fn finalize(mut self) {
        if self.locked {
            return;
        }
        let _ = fs::remove_file(&self.cache_path).await.map_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                log::error!(
                    "{}",
                    error.display_chain_with_msg("Cannot delete target tunnel state cache")
                );
            }
        });
        // prevent the sync destructor from running
        self.locked = true;
    }

    async fn save(&self) {
        log::trace!(
            "Saving tunnel target state to {}",
            self.cache_path.display()
        );
        match serde_json::to_string(&self.state) {
            Ok(data) => {
                if let Err(error) = fs::write(&self.cache_path, data).await {
                    log::error!(
                        "{}",
                        error.display_chain_with_msg("Failed to write cache target state")
                    );
                }
            }
            Err(error) => {
                log::error!(
                    "{}",
                    error.display_chain_with_msg("Failed to serialize cache target state")
                )
            }
        }
    }
}

impl Drop for PersistentTargetState {
    fn drop(&mut self) {
        if self.locked {
            return;
        }
        let _ = std::fs::remove_file(&self.cache_path).map_err(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                log::error!(
                    "{}",
                    error.display_chain_with_msg("Cannot delete target tunnel state cache")
                );
            }
        });
    }
}

impl Deref for PersistentTargetState {
    type Target = TargetState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

/// The result of calling `read_target_state`.
struct TargetStateInner {
    state: TargetState,
    /// In some circumstances, the target state cache should be updated on disk
    /// upon initialization a [`PersistentTargetState`]. This is signaled to the
    /// constructor of [`PersistentTargetState`] by setting this value to
    /// `true`.
    update_cache: bool,
    /// Whether a cache file was there to read at all. See
    /// [`PersistentTargetState::restored_from_cache`].
    restored_from_cache: bool,
}

impl Deref for TargetStateInner {
    type Target = TargetState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

#[cfg(test)]
mod test {
    use super::*;

    static DUMMY_CACHE_DIR: &str = "target-state-test";

    /// The directory updater re-reads the exit list off a withdrawn pin only
    /// while the user wants a tunnel, and learns it here.
    #[tokio::test]
    async fn whether_a_tunnel_is_wanted_is_watched_through_every_change() {
        let dir = std::env::temp_dir().join(format!(
            "warren-target-state-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = PersistentTargetState::new_secured(&dir).await;
        let secured = state.watch_secured();
        assert!(*secured.borrow());

        state.set(TargetState::Unsecured).await;

        assert!(!*secured.borrow());
        state.finalize().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// If no target state cache exist, the default target state is used. This
    /// is the most basic check.
    #[tokio::test]
    async fn test_target_state_initialization_empty() {
        let target_state =
            PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                // A completely blank slate. No target state cache file has been created yet.
                Err(io::ErrorKind::NotFound.into())
            })
            .await;
        assert_eq!(*target_state, DEFAULT_TARGET_STATE);
    }

    /// If a target state cache exist with some target state, the state can be
    /// read-back successfully.
    #[tokio::test]
    async fn test_target_state_initialization_existing() {
        for cached_state in [TargetState::Secured, TargetState::Unsecured] {
            let target_state =
                PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                    Ok(serde_json::to_string(&cached_state).unwrap())
                })
                .await;
            assert_eq!(*target_state, cached_state);
        }
    }

    /// The state can not be read-back successfully if the state file has become
    /// corrupt. In such cases, initializing a [`PersistentTargetState`] should
    /// yield a "better safe than sorry"-target state of `Secured`.
    #[tokio::test]
    async fn test_target_corrupt_state_cache() {
        let target_state =
            PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                // Intentionally corrupt the target state cache.
                Ok("Not a valid target state".to_string())
            })
            .await;
        // Reading back a corrupt target state cache should yield `TargetState::Secured`.
        assert_eq!(*target_state, TargetState::Secured);
    }

    /// No cache file means the previous daemon exited cleanly and removed it,
    /// so nothing was restored. This is the only branch that must report
    /// `false`: it is what separates a normal boot from a boot after a crash.
    #[tokio::test]
    async fn a_missing_cache_is_not_a_restore() {
        let target_state =
            PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                Err(io::ErrorKind::NotFound.into())
            })
            .await;
        assert!(!target_state.restored_from_cache);
    }

    /// A cache file that outlived the daemon that wrote it is a restore,
    /// whatever it holds. `Unsecured` is covered on purpose: the caller
    /// decides what to do with the pair, this flag only reports provenance.
    #[tokio::test]
    async fn a_surviving_cache_is_a_restore() {
        for cached_state in [TargetState::Secured, TargetState::Unsecured] {
            let target_state =
                PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                    Ok(serde_json::to_string(&cached_state).unwrap())
                })
                .await;
            assert!(target_state.restored_from_cache);
        }
    }

    /// A corrupt cache still proves the file outlived its writer, so it is a
    /// restore too. Reporting it as a clean boot would hide exactly the crash
    /// this flag exists to name.
    #[tokio::test]
    async fn a_corrupt_cache_is_a_restore() {
        let target_state =
            PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                Ok("Not a valid target state".to_string())
            })
            .await;
        assert!(target_state.restored_from_cache);
    }

    /// An unreadable cache (present, but the read failed for a reason other
    /// than absence) is treated as a restore for the same reason.
    #[tokio::test]
    async fn an_unreadable_cache_is_a_restore() {
        let target_state =
            PersistentTargetState::read_target_state(Path::new(DUMMY_CACHE_DIR), |_| async {
                Err(io::ErrorKind::PermissionDenied.into())
            })
            .await;
        assert!(target_state.restored_from_cache);
    }
}

//! Persistence and derivation of the user's BIP39 mnemonic: load it,
//! derive the pre-HKDF seed and the Ed25519 [`SigningKey`] via
//! [`warren_identity::derive_node_key`], and manage the on-disk copies.
//!
//! Two invariants this module enforces:
//! - **No identity exists until the user creates or imports one.** The
//!   only functions that write a mnemonic are the explicit onboarding
//!   paths ([`generate_and_store_mnemonic`], [`set_warren_mnemonic`]).
//!   Load paths are strictly read-only: a mnemonic minted outside the
//!   user's sight is a wallet the user cannot back up, and money paid
//!   onto it is lost.
//! - **In-memory identity hot-swaps live EXCLUSIVELY in
//!   [`crate::warren_identity_manager::WarrenIdentityManager`]**, the
//!   single mutation surface that keeps the signer and the SDK seed in
//!   lockstep; this module must never grow a helper that swaps one
//!   view without the other.
//!
//! ## Persistence layout (post-secret-storage refactor)
//!
//! The mnemonic is persisted via the [`crate::os_secret_storage`]
//! abstraction:
//!
//! - **macOS**: `/Library/Keychains/System.keychain` entry under
//!   the daemon's signing identifier as service
//!   (`"com.warrenbrowse.vpn.daemon"` in production), account
//!   `"warren_mnemonic"`.
//! - **Windows**: DPAPI ciphertext blob at
//!   `<settings_dir>/secrets/warren_mnemonic.dpapi`.
//! - **Linux** without `systemd-creds`, Windows without DPAPI, and every
//!   platform under `WARREN_USE_PLAINTEXT_STORAGE`: plaintext file at
//!   `<settings_dir>/secrets/warren_mnemonic.txt` with mode `0o600`
//!   root-only.
//!
//! A phrase found in that plaintext file while a native store is in use
//! (every macOS release before the System Keychain wrote it there) is
//! moved into the native store and the file erased: see
//! [`migrate_clear_copy`].
//!
//! ### Legacy compatibility
//!
//! The pre-refactor location was `<settings_dir>/warren_mnemonic.txt`
//! (in-place, no `secrets/` subdir). On boot, if the legacy file is
//! present, we migrate it to the active backend and remove it. See
//! [`migrate_legacy_mnemonic`].
//!
//! Dedicated module so we can wire/unwire Warren auth via a single
//! edit to the sole caller in `lib.rs`, and test the logic in
//! isolation (vs `lib.rs` which orchestrates all of boot and is
//! non-testable in unit).
//!
//! Error policy: load functions return `None` (with a `log::warn!` for
//! genuine storage failures) and the daemon boots on the placeholder
//! identity; the user can still create or import an account, which
//! surfaces any persistent storage problem in the onboarding UI.

use std::io;
use std::path::Path;

use ed25519_dalek::SigningKey;
use zeroize::Zeroizing;

use crate::os_secret_storage::{SecretStorage, clear_copy, get_storage};

/// Legacy file name for the BIP39 mnemonic, used by versions of
/// Warren prior to the introduction of [`crate::os_secret_storage`].
/// Still referenced because [`migrate_legacy_mnemonic`] looks for it
/// at boot.
pub const MNEMONIC_FILENAME: &str = "warren_mnemonic.txt";

/// Logical key under which the mnemonic is stored in the
/// [`SecretStorage`] backend.
const MNEMONIC_KEY: &str = "warren_mnemonic";

/// Loads the persisted BIP39 mnemonic in `settings_dir`, if any, and
/// derives it into the 32-byte pre-HKDF seed (the input to
/// `warren_identity::derive_node_key` / `WarrenIdentity::from_seed`).
///
/// Read-only: returns `None` both when no identity has been created yet
/// and when the storage backend fails. Never writes.
///
/// Sibling of [`load_signing_key`], extracted so a caller that needs
/// the SDK's `warren_identity::WarrenIdentity` (which only builds from
/// this seed, never from an already-derived `SigningKey`) does not have
/// to re-implement the mnemonic-loading logic. Both functions derive
/// from the same on-disk mnemonic and therefore always agree.
///
/// **No-log policy**: NEVER log the returned seed. The caller must
/// consume it then drop it.
#[must_use]
pub fn load_seed(settings_dir: &Path) -> Option<Zeroizing<[u8; 32]>> {
    let storage = get_storage(settings_dir);
    if storage.is_plaintext() {
        log::warn!(
            "Warren mnemonic is stored in PLAINTEXT via {} (no OS secret store available): \
             back up {} carefully and exclude it from automated/cloud backups",
            storage.backend_name(),
            settings_dir.join("secrets").display()
        );
    }
    let mnemonic = load_mnemonic_via_storage(&*storage, &*clear_copy(settings_dir), settings_dir)?;

    match warren_identity::seed_from_mnemonic(&mnemonic) {
        Ok(seed) => Some(seed),
        Err(e) => {
            log::warn!(
                "Warren auth disabled: persisted mnemonic failed BIP39 validation \
                 ({e}) - backend={}",
                storage.backend_name()
            );
            None
        }
    }
}

/// Loads the persisted BIP39 mnemonic in `settings_dir`, if any, and
/// derives it into an Ed25519 [`SigningKey`], without the wrapper.
///
/// Sibling of [`load_seed`]: exposes the raw cryptographic material
/// needed to assemble [`talpid_warren_tunnel::WarrenTunnelParameters`].
///
/// **No-log policy**: NEVER log the returned `SigningKey`
/// (see Warren rule). The caller must consume it then drop it.
#[must_use]
pub fn load_signing_key(settings_dir: &Path) -> Option<SigningKey> {
    load_seed(settings_dir).map(|seed| warren_identity::derive_node_key(&seed))
}

/// Migrates a legacy `<settings_dir>/warren_mnemonic.txt` (pre-secret
/// storage layout) into the active [`SecretStorage`] backend.
///
/// Behavior:
/// - Legacy file absent → no-op.
/// - Legacy present but storage already has an entry → assume storage
///   wins (= prior partial migration), delete legacy.
/// - Legacy present, storage empty → write to storage, then delete
///   legacy only after the write succeeded.
fn migrate_legacy_mnemonic(storage: &dyn SecretStorage, settings_dir: &Path) {
    let legacy_path = settings_dir.join(MNEMONIC_FILENAME);
    if !legacy_path.exists() {
        return;
    }

    let legacy_contents = match std::fs::read_to_string(&legacy_path) {
        Ok(s) => Zeroizing::new(s),
        Err(e) => {
            log::warn!(
                "legacy mnemonic file exists at {} but cannot be read ({e}); \
                 leaving alone",
                legacy_path.display()
            );
            return;
        }
    };

    if matches!(storage.load(MNEMONIC_KEY), Ok(Some(_))) {
        log::info!(
            "secret storage already has a mnemonic entry; removing redundant \
             legacy file at {}",
            legacy_path.display()
        );
        if let Err(e) = std::fs::remove_file(&legacy_path) {
            log::warn!("failed to remove redundant legacy mnemonic file: {e}");
        }
        return;
    }

    let trimmed = legacy_contents.trim();
    if let Err(e) = storage.store(MNEMONIC_KEY, trimmed.as_bytes()) {
        log::error!(
            "migration of legacy mnemonic to {} failed: {e} - keeping \
             legacy file as the only persistent copy",
            storage.backend_name()
        );
        return;
    }
    log::info!(
        "migrated legacy mnemonic to {} backend",
        storage.backend_name()
    );
    if let Err(e) = std::fs::remove_file(&legacy_path) {
        log::warn!("secret storage migration succeeded but legacy file removal failed: {e}");
    }
}

/// Moves the phrase out of the clear file `clear` into the native store
/// `storage`, and erases the file once `storage` gives the phrase back.
///
/// The clear copy wins over what `storage` held: every macOS release before
/// the System Keychain wrote only the clear file, and every writer since
/// erases it, so a clear copy is always the newer one. Until the move
/// succeeds the file stays, and stays the phrase in use.
fn migrate_clear_copy(storage: &dyn SecretStorage, clear: &dyn SecretStorage) {
    if storage.is_plaintext() {
        return;
    }
    let phrase = match clear.load(MNEMONIC_KEY) {
        Ok(Some(phrase)) => phrase,
        Ok(None) => return,
        Err(e) => {
            log::warn!("a recovery phrase in the clear could not be read ({e}); left in place");
            return;
        }
    };
    if let Err(e) = storage.store(MNEMONIC_KEY, &phrase) {
        log::error!(
            "moving the recovery phrase into {} failed ({e}); it stays in the clear file \
             until the next start",
            storage.backend_name()
        );
        return;
    }
    if !matches!(storage.load(MNEMONIC_KEY), Ok(Some(back)) if *back == *phrase) {
        log::error!(
            "{} did not give the recovery phrase back; it stays in the clear file until \
             the next start",
            storage.backend_name()
        );
        return;
    }
    match clear.delete(MNEMONIC_KEY) {
        Ok(()) => log::info!(
            "moved the recovery phrase from the clear file into {}",
            storage.backend_name()
        ),
        Err(e) => log::error!(
            "the recovery phrase is in {} but its clear file could not be erased: {e}",
            storage.backend_name()
        ),
    }
}

/// Reads the stored phrase, after moving any older copy into `storage`.
fn read_mnemonic(
    storage: &dyn SecretStorage,
    clear: &dyn SecretStorage,
    settings_dir: &Path,
) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    migrate_legacy_mnemonic(storage, settings_dir);
    migrate_clear_copy(storage, clear);
    if !storage.is_plaintext()
        && let Ok(Some(phrase)) = clear.load(MNEMONIC_KEY)
    {
        return Ok(Some(phrase));
    }
    storage.load(MNEMONIC_KEY)
}

/// Stores `phrase` as the identity, and erases any clear copy, which would
/// otherwise win over it at the next start and bring the previous identity
/// back.
fn store_mnemonic(
    storage: &dyn SecretStorage,
    clear: &dyn SecretStorage,
    phrase: &[u8],
) -> io::Result<()> {
    storage.store(MNEMONIC_KEY, phrase)?;
    if storage.is_plaintext() {
        return Ok(());
    }
    clear.delete(MNEMONIC_KEY)
}

/// Erases the identity from `storage` and any clear copy of it.
fn erase_mnemonic(storage: &dyn SecretStorage, clear: &dyn SecretStorage) -> io::Result<()> {
    storage.delete(MNEMONIC_KEY)?;
    if storage.is_plaintext() {
        return Ok(());
    }
    clear.delete(MNEMONIC_KEY)
}

/// Loads the mnemonic from the active storage backend, if present.
/// Read-only: an empty storage is the normal pre-onboarding state and
/// returns `None` silently; only genuine backend failures warn.
///
/// The return is wrapped in `Zeroizing` so the heap buffer is wiped
/// at the call site once the seed has been derived.
fn load_mnemonic_via_storage(
    storage: &dyn SecretStorage,
    clear: &dyn SecretStorage,
    settings_dir: &Path,
) -> Option<Zeroizing<String>> {
    match read_mnemonic(storage, clear, settings_dir) {
        Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
            Ok(s) => Some(Zeroizing::new(s.trim().to_string())),
            Err(e) => {
                log::warn!(
                    "Warren auth disabled: secret storage returned non-UTF8 mnemonic \
                     ({e}) - backend={}",
                    storage.backend_name()
                );
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            log::warn!(
                "Warren auth disabled: secret storage read failed ({e}) - backend={}",
                storage.backend_name()
            );
            None
        }
    }
}

/// Restores (= overwrites) the user's BIP39 mnemonic. BIP39
/// validation is performed BEFORE any write (= atomic rejection
/// without disturbing the existing identity).
///
/// **Use case**: identity restore from the GUI (ImportMnemonicView).
/// The GUI caller MUST display a strong confirmation before calling,
/// because the previous identity (and the subscription tied to it)
/// is IRREVERSIBLY replaced. The caller in
/// `mullvad-daemon::on_set_warren_mnemonic` pairs this disk-write
/// with `WarrenIdentityManager::reload_from_disk` + an
/// `account_manager.login(new_pubkey)` so the new identity is
/// activated in the running daemon without requiring a restart.
///
/// # Errors
///
/// - `InvalidData` if `mnemonic` is not a valid BIP39 (checksum,
///   wordlist, count) → existing storage entry untouched.
/// - Other `io::Error` on storage write failures (Keychain, DPAPI,
///   filesystem).
///
/// # No-log policy
///
/// NEVER log `mnemonic`. Only log the fact that a write
/// succeeded/failed (= audit trail) and the backend name.
pub fn set_warren_mnemonic(settings_dir: &Path, mnemonic: &str) -> io::Result<()> {
    // Validate BIP39 before any write so a bad phrase never overwrites a good one.
    warren_identity::seed_from_mnemonic(mnemonic).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid BIP39 mnemonic: {e}"),
        )
    })?;

    let storage = get_storage(settings_dir);
    store_mnemonic(
        &*storage,
        &*clear_copy(settings_dir),
        mnemonic.trim().as_bytes(),
    )?;

    // Remove any leftover legacy file so we never keep two persistent copies
    // after a successful overwrite.
    let legacy_path = settings_dir.join(MNEMONIC_FILENAME);
    if legacy_path.exists()
        && let Err(e) = std::fs::remove_file(&legacy_path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!(
            "set_warren_mnemonic stored via {} but failed to remove legacy \
             file at {}: {e}",
            storage.backend_name(),
            legacy_path.display()
        );
    }

    log::info!(
        "set_warren_mnemonic: identity overwritten via {} (content NEVER logged)",
        storage.backend_name()
    );
    Ok(())
}

/// Generates a fresh BIP39 mnemonic **in memory only**.
///
/// Deliberately bypasses `warren_identity::load_or_create_mnemonic`,
/// which unconditionally writes a plaintext file at its `path`
/// argument: Time Machine or Windows Shadow Copy could snapshot that
/// file during the brief window between write and delete, defeating
/// the "excluded-from-backup" guarantee of the OS-native secret
/// storage the caller persists into.
///
/// The SDK draws the phrase at the engine's length, so the desktop keeps
/// no length of its own; the returned `String` is wrapped in `Zeroizing`
/// so its heap buffer is wiped on drop. NEVER log the result.
fn generate_fresh_mnemonic() -> Zeroizing<String> {
    Zeroizing::new(warren_identity::generate_mnemonic())
}

/// Removes any leftover legacy plaintext mnemonic file at the
/// pre-secret-storage location, so we never keep a second persistent
/// copy after a vault write/delete. A missing file is a no-op.
fn remove_legacy_mnemonic_file(settings_dir: &Path, storage: &dyn SecretStorage) {
    let legacy_path = settings_dir.join(MNEMONIC_FILENAME);
    if legacy_path.exists()
        && let Err(e) = std::fs::remove_file(&legacy_path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!(
            "failed to remove legacy mnemonic file at {} (storage backend {}): {e}",
            legacy_path.display(),
            storage.backend_name()
        );
    }
}

/// Mints a brand-new identity: generates a fresh BIP39 mnemonic,
/// persists it via the active secret-storage backend (**overwriting**
/// any existing entry), removes any leftover legacy plaintext file,
/// and returns the new phrase.
///
/// **Use case**: GUI "Create a new account", via
/// `WarrenIdentityManager::mint_new_identity` (which swaps BOTH the
/// signer and the SDK seed to the new phrase) + an
/// `account_manager.login(new_pubkey)`, then the GUI shows the
/// returned phrase so the user can back it up before it is ever the
/// only copy.
///
/// This and [`set_warren_mnemonic`] are the ONLY writers of the
/// persisted identity: minting anywhere else would create a wallet the
/// user never saw and cannot back up.
///
/// # No-log policy
///
/// NEVER log the returned phrase. Only the backend name is logged.
pub fn generate_and_store_mnemonic(settings_dir: &Path) -> io::Result<Zeroizing<String>> {
    let phrase = generate_fresh_mnemonic();
    let storage = get_storage(settings_dir);
    store_mnemonic(&*storage, &*clear_copy(settings_dir), phrase.as_bytes())?;
    remove_legacy_mnemonic_file(settings_dir, &*storage);
    log::info!(
        "generate_and_store_mnemonic: new identity minted via {} (content NEVER logged)",
        storage.backend_name()
    );
    Ok(phrase)
}

/// Erases the persisted BIP39 mnemonic from the active secret-storage
/// backend and deletes any leftover legacy plaintext file. Idempotent:
/// deleting an absent entry succeeds.
///
/// **Use case**: GUI logout = true sign-out. After this call the device
/// no longer holds the identity; the account (and any subscription
/// tied to it) is unrecoverable on this device unless the user backed
/// up the recovery phrase. The caller MUST gate this behind a strong
/// confirmation.
///
/// # No-log policy
///
/// Only the backend name is logged, never any content.
pub fn clear_warren_mnemonic(settings_dir: &Path) -> io::Result<()> {
    let storage = get_storage(settings_dir);
    erase_mnemonic(&*storage, &*clear_copy(settings_dir))?;
    remove_legacy_mnemonic_file(settings_dir, &*storage);
    log::info!(
        "clear_warren_mnemonic: identity erased from {} (true sign-out)",
        storage.backend_name()
    );
    Ok(())
}

/// Reads the user's BIP39 mnemonic from the active storage backend.
///
/// Returns `None` if:
/// - the identity has never been bootstrapped (= empty storage and
///   no legacy file),
/// - the storage backend is inaccessible (= broken Keychain, missing
///   DPAPI, FS error).
///
/// Used by the gRPC `GetWarrenMnemonic` handler to allow the
/// Electron GUI to display the mnemonic in cleartext so the user can
/// back it up.
///
/// # No-log policy
///
/// The returned string is a cryptographic secret. The caller (gRPC
/// handler) must transmit it to the GUI then drop it. NEVER log the
/// content, even in debug.
#[must_use]
pub fn get_warren_mnemonic(settings_dir: &Path) -> Option<Zeroizing<String>> {
    let storage = get_storage(settings_dir);
    let bytes = read_mnemonic(&*storage, &*clear_copy(settings_dir), settings_dir)
        .ok()
        .flatten()?;
    let s = std::str::from_utf8(&bytes).ok()?;
    Some(Zeroizing::new(s.trim().to_string()))
}

/// Whether a wallet may be stored for this daemon: an entry in the secret
/// storage, a copy in the clear, a legacy file, or a storage that cannot
/// tell.
///
/// Read-only. Deliberately not "a wallet loaded": a stored mnemonic that fails
/// to load is still somebody's wallet, and deciding who may reach it must not
/// treat it as absent.
#[must_use]
pub fn mnemonic_may_be_stored(settings_dir: &Path) -> bool {
    mnemonic_may_be_stored_in(
        &*get_storage(settings_dir),
        &*clear_copy(settings_dir),
        settings_dir,
    )
}

fn mnemonic_may_be_stored_in(
    storage: &dyn SecretStorage,
    clear: &dyn SecretStorage,
    settings_dir: &Path,
) -> bool {
    settings_dir.join(MNEMONIC_FILENAME).exists()
        || !matches!(clear.load(MNEMONIC_KEY), Ok(None))
        || !matches!(storage.load(MNEMONIC_KEY), Ok(None))
}

/// Decide whether `device.json` must be re-aligned to the active signer.
///
/// The BIP39-derived signer is the cryptographic root of truth: it signs
/// every API request and builds the tunnel params. `device.json` is only
/// a cache of the logged-in pubkey and can drift from it. Returns
/// `Some(expected)` when the device records a DIFFERENT logged-in pubkey
/// and must be re-logged-in to `expected`; returns `None` when they
/// already match OR when `stored_pubkey` is `None` (logged out / revoked),
/// which is a deliberate state that must be preserved (never auto-login a
/// user who logged out).
#[must_use]
pub fn reconcile_login_target<'a>(
    signer_pubkey_ss58: &'a str,
    stored_pubkey: Option<&str>,
) -> Option<&'a str> {
    match stored_pubkey {
        Some(stored) if stored != signer_pubkey_ss58 => Some(signer_pubkey_ss58),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A secret storage that answers one fixed way, standing in for the OS
    /// store.
    struct FixedStorage(fn() -> io::Result<Option<Zeroizing<Vec<u8>>>>);

    impl SecretStorage for FixedStorage {
        fn store(&self, _: &str, _: &[u8]) -> io::Result<()> {
            unreachable!("never written by a presence check")
        }
        fn load(&self, _: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
            (self.0)()
        }
        fn delete(&self, _: &str) -> io::Result<()> {
            unreachable!("never deleted by a presence check")
        }
        fn is_plaintext(&self) -> bool {
            false
        }
        fn backend_name(&self) -> &'static str {
            "fixed"
        }
    }

    /// Only a storage that positively holds nothing, with no legacy file,
    /// means no wallet: an entry, a legacy file, or a failed read all count.
    #[test]
    fn a_wallet_is_absent_only_when_the_storage_says_so() {
        let dir = std::env::temp_dir().join(format!("wsigner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = FixedStorage(|| Ok(None));
        let stored = FixedStorage(|| Ok(Some(Zeroizing::new(b"abandon".to_vec()))));
        let unreadable = FixedStorage(|| Err(io::Error::other("keychain locked")));
        let no_clear_copy = MemoryStorage::default();

        assert!(!mnemonic_may_be_stored_in(&empty, &no_clear_copy, &dir));
        assert!(mnemonic_may_be_stored_in(&stored, &no_clear_copy, &dir));
        assert!(mnemonic_may_be_stored_in(&unreadable, &no_clear_copy, &dir));

        std::fs::write(dir.join(MNEMONIC_FILENAME), b"legacy").unwrap();
        assert!(mnemonic_may_be_stored_in(&empty, &no_clear_copy, &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    const OLDER_PHRASE: &str = "abandon abandon abandon abandon abandon abandon \
                                abandon abandon abandon abandon abandon about";
    const NEWER_PHRASE: &str = "legal winner thank year wave sausage worth useful \
                                legal winner thank yellow";

    /// An in-memory secret store, standing in for the native one or for the
    /// file in the clear.
    #[derive(Default)]
    struct MemoryStorage {
        entry: std::sync::Mutex<Option<Vec<u8>>>,
        refuses_writes: bool,
        gives_back: Option<&'static [u8]>,
        plaintext: bool,
    }

    impl MemoryStorage {
        fn holding(phrase: &str) -> Self {
            Self {
                entry: std::sync::Mutex::new(Some(phrase.as_bytes().to_vec())),
                ..Self::default()
            }
        }

        fn entry(&self) -> Option<Vec<u8>> {
            self.entry.lock().unwrap().clone()
        }
    }

    impl SecretStorage for MemoryStorage {
        fn store(&self, key: &str, value: &[u8]) -> io::Result<()> {
            assert_eq!(key, MNEMONIC_KEY);
            if self.refuses_writes {
                return Err(io::Error::other("System Keychain error (OSStatus=-61)"));
            }
            *self.entry.lock().unwrap() = Some(value.to_vec());
            Ok(())
        }
        fn load(&self, key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
            assert_eq!(key, MNEMONIC_KEY);
            if let Some(other) = self.gives_back {
                return Ok(Some(Zeroizing::new(other.to_vec())));
            }
            Ok(self.entry().map(Zeroizing::new))
        }
        fn delete(&self, key: &str) -> io::Result<()> {
            assert_eq!(key, MNEMONIC_KEY);
            *self.entry.lock().unwrap() = None;
            Ok(())
        }
        fn is_plaintext(&self) -> bool {
            self.plaintext
        }
        fn backend_name(&self) -> &'static str {
            "memory"
        }
    }

    fn read(storage: &MemoryStorage, clear: &MemoryStorage) -> Option<Vec<u8>> {
        let dir = isolated_tempdir();
        let phrase = read_mnemonic(storage, clear, &dir)
            .expect("read")
            .map(|p| p.to_vec());
        let _ = std::fs::remove_dir_all(&dir);
        phrase
    }

    #[test]
    fn a_clear_copy_moves_into_the_native_store_and_is_erased() {
        let native = MemoryStorage::default();
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        assert_eq!(
            read(&native, &clear).as_deref(),
            Some(OLDER_PHRASE.as_bytes())
        );
        assert_eq!(native.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
        assert_eq!(clear.entry(), None, "no copy in the clear may remain");
    }

    /// No release wrote the phrase anywhere but the clear file before the
    /// native store, and every writer erases the clear file, so a clear copy
    /// is always the newer of the two.
    #[test]
    fn a_clear_copy_replaces_what_the_native_store_held() {
        let native = MemoryStorage::holding(NEWER_PHRASE);
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        assert_eq!(
            read(&native, &clear).as_deref(),
            Some(OLDER_PHRASE.as_bytes())
        );
        assert_eq!(native.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
        assert_eq!(clear.entry(), None);
    }

    #[test]
    fn a_native_store_refusing_the_phrase_leaves_the_clear_copy_in_use() {
        let native = MemoryStorage {
            refuses_writes: true,
            ..MemoryStorage::default()
        };
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        assert_eq!(
            read(&native, &clear).as_deref(),
            Some(OLDER_PHRASE.as_bytes())
        );
        assert_eq!(clear.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
    }

    #[test]
    fn a_native_store_giving_back_another_phrase_leaves_the_clear_copy_in_use() {
        let native = MemoryStorage {
            gives_back: Some(NEWER_PHRASE.as_bytes()),
            ..MemoryStorage::default()
        };
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        assert_eq!(
            read(&native, &clear).as_deref(),
            Some(OLDER_PHRASE.as_bytes())
        );
        assert_eq!(clear.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
    }

    /// Under the development override the active store is the clear file
    /// itself, which must not be erased as a leftover of itself.
    #[test]
    fn the_clear_file_in_use_is_never_moved_onto_itself() {
        let in_use = MemoryStorage {
            plaintext: true,
            ..MemoryStorage::holding(OLDER_PHRASE)
        };
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        assert_eq!(
            read(&in_use, &clear).as_deref(),
            Some(OLDER_PHRASE.as_bytes())
        );
        assert_eq!(clear.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
        store_mnemonic(&in_use, &clear, NEWER_PHRASE.as_bytes()).expect("store");
        assert_eq!(clear.entry().as_deref(), Some(OLDER_PHRASE.as_bytes()));
    }

    /// A clear copy left behind would win over the new phrase at the next
    /// start and bring the previous identity back.
    #[test]
    fn a_new_phrase_erases_the_clear_copy_left_behind() {
        let native = MemoryStorage::default();
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        store_mnemonic(&native, &clear, NEWER_PHRASE.as_bytes()).expect("store");

        assert_eq!(clear.entry(), None);
        assert_eq!(
            read(&native, &clear).as_deref(),
            Some(NEWER_PHRASE.as_bytes())
        );
    }

    #[test]
    fn signing_out_erases_the_clear_copy_too() {
        let native = MemoryStorage::holding(NEWER_PHRASE);
        let clear = MemoryStorage::holding(OLDER_PHRASE);

        erase_mnemonic(&native, &clear).expect("erase");

        assert_eq!(native.entry(), None);
        assert_eq!(clear.entry(), None);
    }

    #[test]
    fn a_clear_copy_alone_counts_as_a_stored_wallet() {
        let dir = isolated_tempdir();
        let empty = MemoryStorage::default();

        assert!(!mnemonic_may_be_stored_in(
            &empty,
            &MemoryStorage::default(),
            &dir
        ));
        assert!(mnemonic_may_be_stored_in(
            &empty,
            &MemoryStorage::holding(OLDER_PHRASE),
            &dir
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_noop_when_device_matches_signer() {
        assert_eq!(reconcile_login_target("wbSIGNER", Some("wbSIGNER")), None);
    }

    #[test]
    fn reconcile_targets_signer_when_device_differs() {
        assert_eq!(
            reconcile_login_target("wbSIGNER", Some("wbOTHER")),
            Some("wbSIGNER")
        );
    }

    #[test]
    fn reconcile_skips_logged_out_or_revoked_device() {
        // `device.pubkey()` is None for LoggedOut/Revoked. A deliberate
        // logout/revocation must NEVER be silently re-logged-in.
        assert_eq!(reconcile_login_target("wbSIGNER", None), None);
    }

    fn isolated_tempdir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("warren-signer-{pid}-{nanos}-{n}"));
        std::fs::create_dir_all(&dir).expect("create tempdir");
        dir
    }

    fn address_on_disk(dir: &Path) -> Option<String> {
        load_signing_key(dir)
            .map(|key| warren_identity::ss58::encode(&key.verifying_key().to_bytes()))
    }

    #[test]
    fn load_seed_mints_nothing_on_fresh_storage() {
        // A load must never create an identity: a wallet minted outside
        // the user's sight cannot be backed up, and money paid onto it
        // is lost.
        let dir = isolated_tempdir();

        assert!(
            load_seed(&dir).is_none(),
            "no identity may exist before the user creates one"
        );
        assert!(
            get_warren_mnemonic(&dir).is_none(),
            "loading must leave the storage empty"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_signing_key_is_stable_across_calls_after_minting() {
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint identity");

        let first = address_on_disk(&dir).expect("first load");
        let second = address_on_disk(&dir).expect("second load");
        assert_eq!(
            first, second,
            "same settings_dir = same pubkey across boots"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_warren_mnemonic_returns_none_when_no_file_exists() {
        let dir = isolated_tempdir();

        let result = get_warren_mnemonic(&dir);
        assert!(
            result.is_none(),
            "absent identity must yield None, not panic or create"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_warren_mnemonic_returns_existing_mnemonic_after_persist() {
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint identity");

        let mnemonic = get_warren_mnemonic(&dir).expect("must return Some after persist");
        let word_count = mnemonic.split_whitespace().count();
        assert!(
            word_count == 12 || word_count == 24,
            "BIP39 mnemonic should be 12 or 24 words, got {word_count}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_warren_mnemonic_yields_deterministic_signing_key() {
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint identity");
        let signing_key = load_signing_key(&dir).expect("load key");
        let pubkey_via_signer = hex::encode(signing_key.verifying_key().as_bytes());

        let mnemonic = get_warren_mnemonic(&dir).expect("mnemonic exported");
        let seed = warren_identity::seed_from_mnemonic(&mnemonic).expect("re-derive seed");
        let re_derived = warren_identity::derive_node_key(&seed);
        let pubkey_via_export = hex::encode(re_derived.verifying_key().as_bytes());

        assert_eq!(
            pubkey_via_signer, pubkey_via_export,
            "exported mnemonic MUST re-derive identical pubkey, else backup is broken"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_seed_agrees_with_load_signing_key() {
        // Pins the observable contract: the same on-disk mnemonic
        // re-derives the exact same SigningKey via `derive_node_key`
        // through both load paths, otherwise the SDK-backed
        // `warren_api::WarrenApiClient` callers that only have the seed
        // would sign as a different identity than the signer.
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint identity");

        let signing_key = load_signing_key(&dir).expect("load key");
        let seed = load_seed(&dir).expect("load seed");
        let re_derived = warren_identity::derive_node_key(&seed);

        assert_eq!(
            signing_key.verifying_key().to_bytes(),
            re_derived.verifying_key().to_bytes(),
            "load_seed MUST re-derive to the same key as load_signing_key"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_and_store_mnemonic_persists_a_valid_phrase() {
        let dir = isolated_tempdir();

        let phrase = generate_and_store_mnemonic(&dir).expect("must mint an identity");
        let word_count = phrase.split_whitespace().count();
        assert!(
            matches!(word_count, 12 | 24),
            "a fresh Warren identity has a length the import screens open"
        );

        // The minted phrase must be the one retrievable from the vault.
        let stored = get_warren_mnemonic(&dir).expect("vault holds the new phrase");
        assert_eq!(stored.as_str(), phrase.as_str());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_and_store_mnemonic_rotates_to_a_distinct_identity() {
        // Regression for the "Create a new account is a no-op" bug:
        // two successive creations MUST yield different identities.
        let dir = isolated_tempdir();

        let first = generate_and_store_mnemonic(&dir).expect("first create");
        let first_pk = {
            let seed = warren_identity::seed_from_mnemonic(&first).expect("seed 1");
            hex::encode(
                warren_identity::derive_node_key(&seed)
                    .verifying_key()
                    .as_bytes(),
            )
        };

        let second = generate_and_store_mnemonic(&dir).expect("second create");
        assert_ne!(
            first.as_str(),
            second.as_str(),
            "a new account must mint a fresh phrase, not reuse the old one"
        );
        let second_pk = {
            let seed = warren_identity::seed_from_mnemonic(&second).expect("seed 2");
            hex::encode(
                warren_identity::derive_node_key(&seed)
                    .verifying_key()
                    .as_bytes(),
            )
        };
        assert_ne!(
            first_pk, second_pk,
            "distinct phrases must yield distinct pubkeys"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_warren_mnemonic_erases_identity_and_is_idempotent() {
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint identity");
        assert!(
            get_warren_mnemonic(&dir).is_some(),
            "identity present before clear"
        );

        clear_warren_mnemonic(&dir).expect("clear must succeed");
        assert!(
            get_warren_mnemonic(&dir).is_none(),
            "vault must be empty after a true sign-out"
        );

        // Idempotent: clearing an already-empty vault is a no-op success.
        clear_warren_mnemonic(&dir).expect("second clear is a no-op success");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_warren_mnemonic_rejects_invalid_bip39() {
        let dir = isolated_tempdir();
        let bogus = "not a valid bip39 mnemonic at all";

        let result = set_warren_mnemonic(&dir, bogus);
        assert!(
            result.is_err(),
            "set_warren_mnemonic must reject non-BIP39 input"
        );
        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "BIP39 rejection must surface as InvalidData (= grpc InvalidArgument)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_warren_mnemonic_accepts_valid_bip39_and_persists() {
        let dir = isolated_tempdir();
        let valid = "abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon about";

        set_warren_mnemonic(&dir, valid).expect("valid BIP39 must succeed");
        let read_back = get_warren_mnemonic(&dir).expect("must be readable after set");
        assert_eq!(
            read_back.as_str(),
            valid,
            "round-trip set->get must preserve the mnemonic byte-exact"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_warren_mnemonic_overwrites_existing_identity() {
        let dir = isolated_tempdir();
        let _ = generate_and_store_mnemonic(&dir).expect("mint original");
        let original_pubkey = address_on_disk(&dir).expect("original identity");

        let new_mnemonic = "abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon abandon abandon about";
        set_warren_mnemonic(&dir, new_mnemonic).expect("set new mnemonic");

        let new_key = load_signing_key(&dir).expect("new identity");
        let new_pubkey = hex::encode(new_key.verifying_key().as_bytes());

        assert_ne!(
            original_pubkey, new_pubkey,
            "after mnemonic replacement, loading the key from disk MUST return \
             the new pubkey so the G-3 identity-changed detection fires correctly"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mnemonic_derivation_is_consistent_with_load_signing_key() {
        let dir = isolated_tempdir();
        let mnemonic = "abandon abandon abandon abandon abandon abandon \
                        abandon abandon abandon abandon abandon about";

        set_warren_mnemonic(&dir, mnemonic).expect("set mnemonic");

        let inline_key = warren_identity::seed_from_mnemonic(mnemonic)
            .map(|seed| warren_identity::derive_node_key(&seed))
            .expect("derivation from known-valid mnemonic must not fail");
        let inline_pubkey = inline_key.verifying_key().as_bytes().to_vec();

        let loaded_key = load_signing_key(&dir).expect("load key from storage");
        let loaded_pubkey = loaded_key.verifying_key().as_bytes().to_vec();

        assert_eq!(
            inline_pubkey, loaded_pubkey,
            "inline derivation (identity-changed detection) MUST produce \
             the same pubkey as load_signing_key (boot path)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_mnemonic_file_is_migrated_on_first_load() {
        // Simulate a pre-secret-storage installation: a plaintext
        // mnemonic file at the legacy path with no storage entry.
        let dir = isolated_tempdir();
        let legacy_path = dir.join(MNEMONIC_FILENAME);
        let mnemonic = "abandon abandon abandon abandon abandon abandon \
                        abandon abandon abandon abandon abandon about";
        std::fs::write(&legacy_path, format!("{mnemonic}\n")).expect("seed legacy");

        // First call triggers migration.
        let pubkey = address_on_disk(&dir).expect("loaded with migrated mnemonic");

        // Legacy file should be gone after migration (and we ignore
        // failure on platforms where it cannot be removed for some
        // reason - the data is now in the storage backend either way).
        assert!(
            !legacy_path.exists(),
            "legacy mnemonic file must be removed after successful migration"
        );

        // Subsequent load returns the same identity (= read from
        // storage, not from a re-bootstrap).
        let pubkey2 = address_on_disk(&dir).expect("second load");
        assert_eq!(
            pubkey, pubkey2,
            "migrated mnemonic must yield a stable identity across loads"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

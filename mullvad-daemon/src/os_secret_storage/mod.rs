//! OS-native secret storage abstraction.
//!
//! Wraps the platform-specific secret stores (System Keychain on
//! macOS, DPAPI machine scope on Windows, `systemd-creds` on Linux)
//! behind a unified trait so that `warren_signer` can persist the BIP39
//! mnemonic without shipping it as plaintext in `<settings_dir>`. When
//! the native store cannot be opened on Windows or Linux, or
//! `WARREN_USE_PLAINTEXT_STORAGE` is set, a plaintext file is used
//! instead, with a warning in the log, rather than a custom encryption
//! scheme (the Signal Desktop "BasicTextEncryption" mistake). macOS has
//! no such fallback: a keychain that cannot be opened refuses the write.
//!
//! ## Threat model improvements vs raw `0o600 root:root` plaintext
//!
//! - macOS: the System Keychain file is encrypted at rest with a key
//!   derived from `/var/db/SystemKey`, which is `0o600 root:root`, so
//!   a copy of the keychain in a backup or off a disk does not decrypt
//!   on its own, and `securityd` hands the item only to the signed
//!   daemon (see `macos.rs`).
//! - Windows: DPAPI with `CRYPTPROTECT_LOCAL_MACHINE` ties the
//!   ciphertext to the machine's master key, so a copy taken to another
//!   machine does not decrypt. On the same machine the machine scope
//!   lets any process decrypt the blob it can read: what keeps other
//!   accounts out is the ACL of the settings directory (SYSTEM and
//!   administrators), and the entropy constant is public.
//! - Linux: `systemd-creds` seals to the TPM2 when there is one, and to
//!   the root-only host key otherwise (see `linux.rs`).
//!
//! ## What this trait is NOT
//!
//! It is **not** a full key-management system. The plaintext path
//! ([`SecretStorage::load`] return value) is exposed only inside the
//! daemon's secure boundary (root-owned process) and is always
//! wrapped in `zeroize::Zeroizing` by the caller. We do not attempt
//! to defend against an attacker who already has root on the machine
//! - that battle is lost upstream of this module.

use std::io;

use zeroize::Zeroizing;

/// Whitelists keys that can be safely embedded in a filesystem path
/// by the plaintext / DPAPI backends. Shared single source of truth so
/// macOS / Linux / Windows agree on what constitutes a valid key.
///
/// Accepts ASCII alphanumerics, `_`, and `-`. Rejects path
/// separators, traversal components (`.` / `..`), and everything
/// else by construction. This is stricter than strictly necessary
/// (`bip39_words.json` would not be a valid key, for example) but
/// matches our internal usage (`"warren_mnemonic"`) and provides
/// strong runtime guarantees against accidental path injection.
pub(crate) fn is_valid_storage_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

mod plaintext;

#[cfg(any(target_os = "macos", test))]
mod keychain_services;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

/// Persistent OS-native secret storage. Implementations are
/// per-platform; the daemon picks one at startup via
/// [`get_storage`] and uses it for the lifetime of the process.
///
/// The byte slice arguments and return values are wrapped in
/// `Zeroizing` so callers cannot accidentally let secret material
/// linger on the heap after use.
pub trait SecretStorage: Send + Sync {
    /// Persist `value` under the logical `key`. Overwrites any
    /// existing entry under the same key atomically (the trait
    /// contract is "last write wins" - implementations MUST NOT
    /// surface a "conflict" error when overwriting).
    fn store(&self, key: &str, value: &[u8]) -> io::Result<()>;

    /// Read the value stored under `key`. Returns `Ok(None)` when
    /// the key does not exist (= first-launch on this machine);
    /// returns `Err` only on transient I/O or OS-store failures.
    fn load(&self, key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;

    /// Remove the value stored under `key`. A no-op if the key
    /// does not exist (idempotent).
    fn delete(&self, key: &str) -> io::Result<()>;

    /// Returns `true` when this backend stores secrets **in
    /// plaintext** on disk (the fallback). The boot path uses
    /// this to surface a loud warning so the user knows their
    /// settings directory contains sensitive material in clear.
    fn is_plaintext(&self) -> bool;

    /// Short human-readable name of the backend, e.g. `"macOS
    /// System Keychain"`, `"Windows DPAPI (LocalMachine)"`,
    /// `"Linux plaintext file"`. Used in startup logs and the
    /// management interface for diagnostics.
    fn backend_name(&self) -> &'static str;
}

/// Env var that, when set to any non-empty value, forces the
/// plaintext file backend regardless of OS-native availability.
///
/// For development builds only. The keychain trusts an item to the
/// designated requirement of the binary that wrote it: a release signed
/// with the Developer ID keeps one across updates
/// (`ci/macos-keychain-acl`), while an ad hoc `cargo build` changes it on
/// every build and is refused the item the previous build stored.
/// `scripts/dev/warren-dev.sh` sets it; a release never does.
const PLAINTEXT_OVERRIDE_ENV: &str = "WARREN_USE_PLAINTEXT_STORAGE";

/// Returns the platform's secret store.
///
/// On macOS that is the System Keychain, or, when it cannot be opened, a
/// store that refuses every operation: there the recovery phrase is never
/// written to a file in the clear. Windows and Linux fall back to the
/// plaintext file when their native store cannot be built, with a warning.
/// Unit tests and [`PLAINTEXT_OVERRIDE_ENV`] always get the plaintext file.
///
/// `settings_dir` holds the plaintext file and, on Windows, the DPAPI
/// blob; the Keychain ignores it.
///
/// On macOS each call opens the keychain and runs its write probe again,
/// about a millisecond, paid at boot and on the rare identity operations
/// the user starts.
#[must_use]
pub fn get_storage(settings_dir: &std::path::Path) -> Box<dyn SecretStorage> {
    // A unit test must never write to the machine's own keychain, DPAPI or
    // credential store.
    if cfg!(test) {
        return Box::new(plaintext::PlaintextStorage::new(settings_dir));
    }
    if std::env::var_os(PLAINTEXT_OVERRIDE_ENV).is_some_and(|v| !v.is_empty()) {
        // `get_storage` is called multiple times during a single
        // daemon boot (once per call site in `warren_signer`).
        // Logging the override notice
        // every time would drown the boot log in three or four
        // identical lines. `std::sync::Once` guarantees at most one
        // INFO line per process lifetime; subsequent calls take the
        // override silently.
        static ANNOUNCE: std::sync::Once = std::sync::Once::new();
        ANNOUNCE.call_once(|| {
            log::info!(
                "{PLAINTEXT_OVERRIDE_ENV} is set: using plaintext storage instead of \
                 the OS-native secret store. This is intended for development builds \
                 that lack a stable code signature - DO NOT use in production."
            );
        });
        return Box::new(plaintext::PlaintextStorage::new(settings_dir));
    }
    native_storage(settings_dir)
}

/// The plaintext file, where a phrase lives under [`PLAINTEXT_OVERRIDE_ENV`],
/// after a boot whose native store failed, and on every macOS release that
/// predates the System Keychain. `warren_signer` moves it into the native
/// store and erases it.
pub(crate) fn clear_copy(settings_dir: &std::path::Path) -> Box<dyn SecretStorage> {
    Box::new(plaintext::PlaintextStorage::new(settings_dir))
}

#[cfg(target_os = "macos")]
fn native_storage(_settings_dir: &std::path::Path) -> Box<dyn SecretStorage> {
    native_or_refusal(macos::MacOsKeychainStorage::open())
}

#[cfg(any(target_os = "macos", test))]
fn native_or_refusal<S: SecretStorage + 'static>(opened: io::Result<S>) -> Box<dyn SecretStorage> {
    match opened {
        Ok(storage) => Box::new(storage),
        Err(e) => {
            log::error!(
                "System Keychain unavailable ({e}): the recovery phrase is neither \
                 stored nor read there until it opens, and never written in the clear"
            );
            Box::new(Unavailable(e.to_string()))
        }
    }
}

/// A native store that could not be opened, with the reason.
#[cfg(any(target_os = "macos", test))]
struct Unavailable(String);

#[cfg(any(target_os = "macos", test))]
impl Unavailable {
    fn error(&self) -> io::Error {
        io::Error::other(format!("secret store unavailable: {}", self.0))
    }
}

#[cfg(any(target_os = "macos", test))]
impl SecretStorage for Unavailable {
    fn store(&self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(self.error())
    }

    fn load(&self, _: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        Err(self.error())
    }

    fn delete(&self, _: &str) -> io::Result<()> {
        Err(self.error())
    }

    fn is_plaintext(&self) -> bool {
        false
    }

    fn backend_name(&self) -> &'static str {
        "unavailable native secret store"
    }
}

#[cfg(not(target_os = "macos"))]
fn native_storage(settings_dir: &std::path::Path) -> Box<dyn SecretStorage> {
    #[cfg(target_os = "windows")]
    {
        match windows::WindowsDpapiStorage::new(settings_dir) {
            Ok(s) => return Box::new(s),
            Err(e) => {
                log::warn!(
                    "Windows DPAPI unavailable ({e}); falling back to plaintext \
                     storage in settings_dir - backups of settings_dir will contain \
                     the BIP39 mnemonic in clear"
                );
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        match linux::SystemdCredsStorage::new(settings_dir) {
            Ok(s) => return Box::new(s),
            Err(e) => {
                log::warn!(
                    "systemd-creds unavailable ({e}); falling back to plaintext \
                     storage in settings_dir - backups of settings_dir will contain \
                     the BIP39 mnemonic in clear"
                );
            }
        }
    }

    Box::new(plaintext::PlaintextStorage::new(settings_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_store_that_cannot_open_refuses_rather_than_writing_in_the_clear() {
        let storage = native_or_refusal::<plaintext::PlaintextStorage>(Err(io::Error::other(
            "System Keychain error (OSStatus=-61)",
        )));

        assert!(storage.store("warren_mnemonic", b"abandon").is_err());
        assert!(storage.load("warren_mnemonic").is_err());
        assert!(storage.delete("warren_mnemonic").is_err());
        assert!(!storage.is_plaintext());
    }
}

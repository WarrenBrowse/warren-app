//! The phrase under one keychain service, and its adoption from the service the builds before
//! the release used.
//!
//! The headless macOS client never ran with `WARREN_USE_PLAINTEXT_STORAGE`, so its phrase is
//! already in the System Keychain, under the pre-release service name. A release reads it from
//! there once, stores it under its own service and removes the old item. An old item the release
//! may not read (stored by an ad hoc build, whose designated requirement no release matches) is
//! left alone and reads as no identity: it could never be used, and a write under the release's
//! own service is not blocked by it.

use std::io;

use zeroize::Zeroizing;

use super::SecretStorage;

/// The generic-password operations of one keychain, by service and account.
///
/// `find` answers `PermissionDenied` for an item the keychain refuses to hand this binary, and
/// `Ok(None)` for no item.
pub(super) trait Passwords: Send + Sync {
    fn find(&self, service: &str, account: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;
    fn set(&self, service: &str, account: &str, value: &[u8]) -> io::Result<()>;
    /// Removes the item, a no-op when there is none.
    fn remove(&self, service: &str, account: &str) -> io::Result<()>;
}

pub(super) struct ServiceStore<P> {
    pub(super) passwords: P,
    pub(super) service: &'static str,
    pub(super) pre_release_service: &'static str,
    pub(super) name: &'static str,
}

impl<P: Passwords> SecretStorage for ServiceStore<P> {
    fn store(&self, key: &str, value: &[u8]) -> io::Result<()> {
        self.passwords.set(self.service, key, value)
    }

    fn load(&self, key: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        if let Some(value) = self.passwords.find(self.service, key)? {
            return Ok(Some(value));
        }
        let value = match self.passwords.find(self.pre_release_service, key) {
            Ok(Some(value)) => value,
            Ok(None) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                log::warn!(
                    "an item under {} was stored by a build this one may not read; ignored",
                    self.pre_release_service
                );
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        match self.passwords.set(self.service, key, &value) {
            Ok(()) => match self.passwords.remove(self.pre_release_service, key) {
                Ok(()) => log::info!(
                    "moved the recovery phrase from {} to {}",
                    self.pre_release_service,
                    self.service
                ),
                Err(e) => log::warn!(
                    "the recovery phrase is under {} but its item under {} stays: {e}",
                    self.service,
                    self.pre_release_service
                ),
            },
            Err(e) => log::error!(
                "moving the recovery phrase to {} failed ({e}); it is read from {} meanwhile",
                self.service,
                self.pre_release_service
            ),
        }
        Ok(Some(value))
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        self.passwords.remove(self.service, key)?;
        match self.passwords.remove(self.pre_release_service, key) {
            Err(e) if e.kind() != io::ErrorKind::PermissionDenied => Err(e),
            _ => Ok(()),
        }
    }

    fn is_plaintext(&self) -> bool {
        false
    }

    fn backend_name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use super::*;

    const SERVICE: &str = "com.warrenbrowse.vpn.daemon";
    const PRE_RELEASE: &str = "net.warrenvpn.daemon";
    const KEY: &str = "warren_mnemonic";
    const OLDER: &[u8] = b"abandon abandon abandon abandon abandon abandon abandon abandon \
                           abandon abandon abandon about";
    const NEWER: &[u8] = b"legal winner thank year wave sausage worth useful legal winner \
                           thank yellow";

    #[derive(Default)]
    struct FakeKeychain {
        items: Mutex<HashMap<String, Vec<u8>>>,
        unreadable: HashSet<String>,
        refuses_writes: bool,
    }

    impl FakeKeychain {
        fn with(items: &[(&str, &[u8])]) -> Self {
            Self {
                items: Mutex::new(
                    items
                        .iter()
                        .map(|(service, value)| ((*service).to_owned(), value.to_vec()))
                        .collect(),
                ),
                ..Self::default()
            }
        }

        fn item(&self, service: &str) -> Option<Vec<u8>> {
            self.items.lock().unwrap().get(service).cloned()
        }
    }

    impl Passwords for FakeKeychain {
        fn find(&self, service: &str, account: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
            assert_eq!(account, KEY);
            if self.unreadable.contains(service) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "System Keychain error (OSStatus=-25308)",
                ));
            }
            Ok(self.item(service).map(Zeroizing::new))
        }

        fn set(&self, service: &str, account: &str, value: &[u8]) -> io::Result<()> {
            assert_eq!(account, KEY);
            if self.refuses_writes {
                return Err(io::Error::other("System Keychain error (OSStatus=-61)"));
            }
            self.items
                .lock()
                .unwrap()
                .insert(service.to_owned(), value.to_vec());
            Ok(())
        }

        fn remove(&self, service: &str, account: &str) -> io::Result<()> {
            assert_eq!(account, KEY);
            if self.unreadable.contains(service) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "System Keychain error (OSStatus=-25308)",
                ));
            }
            self.items.lock().unwrap().remove(service);
            Ok(())
        }
    }

    fn store(keychain: FakeKeychain) -> ServiceStore<FakeKeychain> {
        ServiceStore {
            passwords: keychain,
            service: SERVICE,
            pre_release_service: PRE_RELEASE,
            name: "fake keychain",
        }
    }

    fn unreadable_pre_release(items: &[(&str, &[u8])]) -> FakeKeychain {
        FakeKeychain {
            unreadable: HashSet::from([PRE_RELEASE.to_owned()]),
            ..FakeKeychain::with(items)
        }
    }

    #[test]
    fn a_phrase_under_the_pre_release_service_moves_to_the_release_one() {
        let storage = store(FakeKeychain::with(&[(PRE_RELEASE, OLDER)]));

        let loaded = storage.load(KEY).unwrap();

        assert_eq!(loaded.as_deref().map(Vec::as_slice), Some(OLDER));
        assert_eq!(storage.passwords.item(SERVICE).as_deref(), Some(OLDER));
        assert_eq!(storage.passwords.item(PRE_RELEASE), None);
    }

    /// Only a release writes its own service, so its item is always the newer one.
    #[test]
    fn the_release_service_wins_over_the_pre_release_one() {
        let storage = store(FakeKeychain::with(&[
            (SERVICE, NEWER),
            (PRE_RELEASE, OLDER),
        ]));

        assert_eq!(
            storage.load(KEY).unwrap().as_deref().map(Vec::as_slice),
            Some(NEWER)
        );
    }

    #[test]
    fn a_pre_release_phrase_stays_where_it_is_when_the_release_service_refuses_it() {
        let storage = store(FakeKeychain {
            refuses_writes: true,
            ..FakeKeychain::with(&[(PRE_RELEASE, OLDER)])
        });

        assert_eq!(
            storage.load(KEY).unwrap().as_deref().map(Vec::as_slice),
            Some(OLDER)
        );
        assert_eq!(storage.passwords.item(PRE_RELEASE).as_deref(), Some(OLDER));
    }

    #[test]
    fn a_pre_release_item_the_release_may_not_read_is_no_identity() {
        let storage = store(unreadable_pre_release(&[(PRE_RELEASE, OLDER)]));

        assert!(storage.load(KEY).unwrap().is_none());
        storage.store(KEY, NEWER).unwrap();
        assert_eq!(
            storage.load(KEY).unwrap().as_deref().map(Vec::as_slice),
            Some(NEWER)
        );
    }

    /// A pre-release item left behind would be adopted again at the next load.
    #[test]
    fn signing_out_erases_the_phrase_under_both_services() {
        let storage = store(FakeKeychain::with(&[
            (SERVICE, NEWER),
            (PRE_RELEASE, OLDER),
        ]));

        storage.delete(KEY).unwrap();

        assert_eq!(storage.passwords.item(SERVICE), None);
        assert_eq!(storage.passwords.item(PRE_RELEASE), None);
        assert!(storage.load(KEY).unwrap().is_none());
    }

    #[test]
    fn signing_out_goes_past_a_pre_release_item_the_release_may_not_read() {
        let storage = store(unreadable_pre_release(&[
            (SERVICE, NEWER),
            (PRE_RELEASE, OLDER),
        ]));

        storage.delete(KEY).unwrap();

        assert_eq!(storage.passwords.item(SERVICE), None);
    }
}

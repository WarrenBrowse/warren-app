use crate::{Error, Result};
use std::{env, path::PathBuf};

/// Creates and returns the cache directory pointed to by `WARREN_CACHE_DIR`,
/// `MULLVAD_CACHE_DIR` (back-compat upstream), or the default if neither is set.
///
/// The default parent on macOS (`/Library/Caches`) lets any account create
/// entries. A directory another account keeps recreating there each time it
/// is replaced is given up for [`FALLBACK_DIR_NAME`] in the settings
/// directory, whose parent only root may write to: no local account can keep
/// the daemon from starting that way.
pub fn cache_dir() -> Result<PathBuf> {
    let permissions = Some(crate::UserPermissions {
        read: true,
        write: false,
        execute: true,
    });
    let dir = get_cache_dir()?;
    crate::deny_default_dir(&dir, get_default_cache_dir);
    or_fallback(crate::create_dir(dir, permissions), || {
        crate::create_dir(crate::settings_dir()?.join(FALLBACK_DIR_NAME), permissions)
    })
}

/// The cache directory, inside the settings directory, used when the usual one
/// is taken over. The uninstallers remove it with the settings directory, and
/// with the cache where they keep the settings.
pub const FALLBACK_DIR_NAME: &str = "cache";

/// `created`, or the directory `fallback` creates when another account keeps
/// taking `created`'s place, said once in the log.
fn or_fallback(
    created: Result<PathBuf>,
    fallback: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    static SAID: std::sync::Once = std::sync::Once::new();
    match created {
        Err(Error::DirTakenOver(taken)) => {
            let fallback = fallback()?;
            SAID.call_once(|| {
                log::warn!(
                    "Another account keeps recreating the cache directory {taken}; using {} \
                     instead",
                    fallback.display()
                );
            });
            Ok(fallback)
        }
        other => other,
    }
}

pub fn get_cache_dir() -> Result<PathBuf> {
    match env::var_os("WARREN_CACHE_DIR").or_else(|| env::var_os("MULLVAD_CACHE_DIR")) {
        Some(path) => Ok(PathBuf::from(path)),
        None => get_default_cache_dir(),
    }
}

#[cfg(target_os = "linux")]
pub fn get_default_cache_dir() -> Result<PathBuf> {
    let dir = PathBuf::from("/var/cache").join(crate::PRODUCT_NAME);
    Ok(dir)
}

#[cfg(windows)]
pub fn get_default_cache_dir() -> Result<PathBuf> {
    let dir = crate::windows::get_allusersprofile_dir()?
        .join(crate::PRODUCT_NAME)
        .join("cache");
    Ok(dir)
}

#[cfg(target_os = "macos")]
pub fn get_default_cache_dir() -> Result<PathBuf> {
    let dir = std::path::Path::new("/Library/Caches").join(crate::PRODUCT_NAME);
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cache_directory_taken_over_gives_way_to_the_fallback() {
        let taken = Err(Error::DirTakenOver("/Library/Caches/warren-vpn".to_owned()));
        let used = or_fallback(taken, || Ok(PathBuf::from("/etc/warren-vpn/cache")));
        assert_eq!(used.unwrap(), PathBuf::from("/etc/warren-vpn/cache"));
    }

    #[test]
    fn any_other_outcome_is_kept() {
        let ok = or_fallback(Ok(PathBuf::from("/var/cache/warren-vpn")), || {
            unreachable!("no fallback for a usable directory")
        });
        assert_eq!(ok.unwrap(), PathBuf::from("/var/cache/warren-vpn"));
        let failed = or_fallback(
            Err(Error::CreateDirFailed(
                "x".to_owned(),
                std::io::Error::other("disk full"),
            )),
            || unreachable!("no fallback for another failure"),
        );
        assert!(matches!(failed, Err(Error::CreateDirFailed(..))));
    }
}

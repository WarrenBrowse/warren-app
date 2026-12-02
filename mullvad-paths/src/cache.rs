use crate::{Error, Result};
use std::{env, path::PathBuf};

/// Creates and returns the cache directory pointed to by `WARREN_CACHE_DIR`,
/// `MULLVAD_CACHE_DIR` (back-compat upstream), or the default if neither is set.
///
/// The default parent on macOS (`/Library/Caches`) lets any account create
/// entries. A directory another account keeps recreating there each time it
/// is replaced is given up for [`FALLBACK_DIR_NAME`] in the settings
/// directory, whose parent only root may write to: no local account can keep
/// the daemon from starting that way. Once used, the fallback stays the cache
/// directory for as long as it exists owned by root, so the daemon's state
/// does not split between two directories when the other account stops.
pub fn cache_dir() -> Result<PathBuf> {
    let permissions = Some(crate::UserPermissions {
        read: true,
        write: false,
        execute: true,
    });
    let dir = get_cache_dir()?;
    crate::deny_default_dir(&dir, get_default_cache_dir);
    let fallback = fallback_cache_dir()?;
    let fallback_is_ours = crate::is_root_owned_dir(&fallback);
    choose_cache_dir(dir, fallback, fallback_is_ours, |dir| {
        if dir.parent().is_some_and(|parent| !parent.exists()) {
            crate::settings_dir()?;
        }
        crate::create_dir(dir, permissions)
    })
}

/// Where the cache goes when another account keeps taking its usual place:
/// [`FALLBACK_DIR_NAME`] in the settings directory. Resolved, not created.
pub fn fallback_cache_dir() -> Result<PathBuf> {
    Ok(crate::settings::get_settings_dir()?.join(FALLBACK_DIR_NAME))
}

/// The other cache directory the daemon may have used besides `in_use`, when
/// it exists owned by root: a reset clears both.
pub fn other_cache_dir(in_use: &std::path::Path) -> Option<PathBuf> {
    let fallback = fallback_cache_dir().ok()?;
    let other = if in_use == fallback {
        get_cache_dir().ok()?
    } else {
        fallback
    };
    crate::is_root_owned_dir(&other).then_some(other)
}

/// The cache directory: `fallback` when it is already ours, else `primary`
/// unless another account keeps taking its place.
fn choose_cache_dir(
    primary: PathBuf,
    fallback: PathBuf,
    fallback_is_ours: bool,
    mut create: impl FnMut(PathBuf) -> Result<PathBuf>,
) -> Result<PathBuf> {
    if fallback_is_ours {
        return create(fallback);
    }
    let primary_created = create(primary);
    or_fallback(primary_created, || create(fallback))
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
    fn a_fallback_once_used_stays_the_cache_directory() {
        let mut created = Vec::new();
        let used = choose_cache_dir(
            PathBuf::from("/Library/Caches/warren-vpn"),
            PathBuf::from("/etc/warren-vpn/cache"),
            true,
            |dir| {
                created.push(dir.clone());
                Ok(dir)
            },
        );
        assert_eq!(used.unwrap(), PathBuf::from("/etc/warren-vpn/cache"));
        assert_eq!(created, vec![PathBuf::from("/etc/warren-vpn/cache")]);
    }

    #[test]
    fn the_cache_directory_falls_back_when_its_place_is_taken() {
        let used = choose_cache_dir(
            PathBuf::from("/Library/Caches/warren-vpn"),
            PathBuf::from("/etc/warren-vpn/cache"),
            false,
            |dir| {
                if dir.starts_with("/Library") {
                    Err(Error::DirTakenOver(dir.display().to_string()))
                } else {
                    Ok(dir)
                }
            },
        );
        assert_eq!(used.unwrap(), PathBuf::from("/etc/warren-vpn/cache"));
    }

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

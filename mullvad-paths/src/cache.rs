use crate::Result;
use std::{env, path::PathBuf};

/// Creates and returns the cache directory pointed to by `WARREN_CACHE_DIR`,
/// `MULLVAD_CACHE_DIR` (back-compat upstream), or the default if neither is set.
pub fn cache_dir() -> Result<PathBuf> {
    let permissions = Some(crate::UserPermissions {
        read: true,
        write: false,
        execute: true,
    });
    let dir = get_cache_dir()?;
    crate::deny_default_dir(&dir, get_default_cache_dir);
    crate::create_dir(dir, permissions)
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

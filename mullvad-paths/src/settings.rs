use crate::Result;
use std::{env, path::PathBuf};

/// The daemon's record of which account owns the wallet, in its settings
/// directory. Read by anything that must hold the owner's permission.
pub const WALLET_OWNER_FILENAME: &str = "wallet-owner.json";

/// Creates and returns the settings directory pointed to by `WARREN_SETTINGS_DIR`,
/// `MULLVAD_SETTINGS_DIR` (back-compat upstream), or the default one if neither is set.
pub fn settings_dir() -> Result<PathBuf> {
    let dir = get_settings_dir()?;
    crate::deny_default_dir(&dir, get_default_settings_dir);
    // No permissions to `create_dir`: an existing directory whose mode is
    // looser than asked would be removed and recreated, the wallet with it.
    // Its mode is tightened in place instead.
    let dir = crate::create_dir(dir, None)?;
    #[cfg(unix)]
    crate::unix::without_group_or_other_write(&dir)?;
    Ok(dir)
}

pub(crate) fn get_settings_dir() -> Result<PathBuf> {
    match env::var_os("WARREN_SETTINGS_DIR").or_else(|| env::var_os("MULLVAD_SETTINGS_DIR")) {
        Some(path) => Ok(PathBuf::from(path)),
        None => get_default_settings_dir(),
    }
}

#[cfg(windows)]
pub fn get_default_settings_dir() -> Result<PathBuf> {
    let dir = crate::windows::get_system_service_appdata()
        .map_err(|error| {
            log::error!("Failed to obtain system app data path: {error}");
            crate::Error::FindDirError
        })?
        .join(crate::PRODUCT_NAME);
    Ok(dir)
}

#[cfg(unix)]
pub fn get_default_settings_dir() -> Result<PathBuf> {
    let dir = PathBuf::from("/etc").join(crate::PRODUCT_NAME);
    Ok(dir)
}

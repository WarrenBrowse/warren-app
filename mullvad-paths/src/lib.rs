#![cfg(not(target_os = "android"))]

use std::io;

#[cfg(windows)]
pub mod windows;

#[cfg(windows)]
pub use windows::PRODUCT_NAME;

#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::PRODUCT_NAME;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("Failed to create directory {0}")]
    CreateDirFailed(String, #[source] io::Error),

    #[error("Failed to remove directory {0}")]
    RemoveDir(String, #[source] io::Error),

    #[error(
        "Directory {0} was recreated by another account each time it was replaced; refusing to \
         use it"
    )]
    DirTakenOver(String),

    #[error("Failed to get directory permissions on {0}")]
    GetDirPermissionFailed(String, #[source] io::Error),

    #[error("Failed to set directory permissions on {0}")]
    SetDirPermissionFailed(String, #[source] io::Error),

    #[cfg(any(windows, target_os = "macos"))]
    #[error("Not able to find requested directory")]
    FindDirError,

    #[cfg(windows)]
    #[error("Missing %ALLUSERSPROFILE% environment variable")]
    NoProgramDataDir,

    #[cfg(windows)]
    #[error("Refusing a privileged directory under the reparse point {0}")]
    ReparsePoint(String),

    #[cfg(windows)]
    #[error("Failed to create security attributes")]
    GetSecurityAttributes(#[source] io::Error),

    #[cfg(windows)]
    #[error(transparent)]
    ContainsNul(#[from] widestring::error::ContainsNul<u16>),

    #[error("Device data directory has not been set")]
    NoDataDir,
}

#[derive(Clone, Copy)]
pub struct UserPermissions {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl UserPermissions {
    pub fn read_only() -> Self {
        UserPermissions {
            read: true,
            write: false,
            execute: false,
        }
    }
}

#[cfg(unix)]
use unix::create_dir;

/// Whether `dir` is a directory root owns. Only Unix ever falls back to a
/// second cache directory, so elsewhere there is none to find.
#[cfg(unix)]
fn is_root_owned_dir(dir: &std::path::Path) -> bool {
    unix::is_root_owned_dir(dir)
}

#[cfg(windows)]
fn is_root_owned_dir(_dir: &std::path::Path) -> bool {
    false
}

/// Under the `deny-default-dirs` feature, which only test builds turn on:
/// panics when `dir` is the production directory `default` names. A test that
/// creates or writes there runs as whoever ran the tests, and leaves behind a
/// directory the daemon later finds owned by that account.
#[cfg_attr(
    not(feature = "deny-default-dirs"),
    expect(unused_variables, reason = "read only by the test-build guard")
)]
fn deny_default_dir(dir: &std::path::Path, default: fn() -> Result<std::path::PathBuf>) {
    #[cfg(feature = "deny-default-dirs")]
    if default().is_ok_and(|default| default == dir) {
        panic!(
            "a test resolved the production directory {}; hand it a temporary directory",
            dir.display()
        );
    }
}

#[cfg(windows)]
use windows::create_dir;

mod cache;
pub use crate::cache::{
    FALLBACK_DIR_NAME as FALLBACK_CACHE_DIR_NAME, cache_dir, fallback_cache_dir, get_cache_dir,
    get_default_cache_dir, other_cache_dir,
};

mod logs;
pub use crate::logs::{get_default_log_dir, get_log_dir, log_dir};

pub mod resources;
pub use crate::resources::{get_default_resource_dir, get_resource_dir};

mod rpc_socket;
pub use crate::rpc_socket::{
    get_default_rpc_socket_path, get_rpc_socket_path, rpc_socket_path_for,
};

mod settings;
pub use crate::settings::{WALLET_OWNER_FILENAME, get_default_settings_dir, settings_dir};

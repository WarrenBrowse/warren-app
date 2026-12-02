use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use crate::{Error, Result, UserPermissions};

// Renamed to `warren-vpn` for the Warren fork to avoid any
// collision with an upstream Mullvad client installed on the same
// machine (same RPC socket, same settings.json, same relays.json).
// See tests/warren_collision_safety.rs. Non-prod product environments
// get their own suffixed directory (`warren-vpn-beta`, ...) so a beta
// install coexists with prod without sharing state or the RPC socket.
pub const PRODUCT_NAME: &str = warren_product_env::UNIX_PRODUCT_DIR;

impl UserPermissions {
    fn fs_permissions(self) -> fs::Permissions {
        const OWNER_BITS: u32 = 0o700;

        let rbits = if self.read { 0o044 } else { 0 };
        let wbits = if self.write { 0o022 } else { 0 };
        let ebits = if self.execute { 0o011 } else { 0 };

        std::os::unix::fs::PermissionsExt::from_mode(OWNER_BITS | rbits | wbits | ebits)
    }
}

/// Create a directory at `dir`, setting the permissions given by `permissions`, unless it exists.
/// If the directory already exists, but the permissions are not at least as strict as expected,
/// then it will be deleted and recreated, at most [`CREATE_ATTEMPTS`] times: a directory another
/// account recreates each time is refused with [`Error::DirTakenOver`].
pub fn create_dir(dir: PathBuf, permissions: Option<UserPermissions>) -> Result<PathBuf> {
    create_dir_with(dir, permissions, &mut || {})
}

/// [`create_dir`], running `after_removal` each time it removed a directory it
/// found in the way.
fn create_dir_with(
    dir: PathBuf,
    permissions: Option<UserPermissions>,
    after_removal: &mut dyn FnMut(),
) -> Result<PathBuf> {
    let mut dir_builder = fs::DirBuilder::new();
    let fs_perms = permissions.as_ref().map(|perms| perms.fs_permissions());
    if let Some(fs_perms) = &fs_perms {
        dir_builder.mode(fs_perms.mode());
    }
    for _ in 0..CREATE_ATTEMPTS {
        match create_once(&dir_builder, &dir, fs_perms.as_ref())? {
            Created::Usable => return Ok(dir),
            Created::Removed => after_removal(),
        }
    }
    // Another account recreates the directory between each removal and the
    // create that follows it. Starting on a directory it owns would hand it
    // what the daemon keeps there, so the daemon refuses to start.
    Err(Error::DirTakenOver(dir.display().to_string()))
}

/// Times a directory found in the way is removed before [`create_dir`] gives
/// up on it.
const CREATE_ATTEMPTS: usize = 3;

/// What one attempt at creating the directory came to.
enum Created {
    /// It exists now, owned and moded as wanted.
    Usable,
    /// One that was not was in the way, and was removed.
    Removed,
}

fn create_once(
    dir_builder: &fs::DirBuilder,
    dir: &Path,
    fs_perms: Option<&fs::Permissions>,
) -> Result<Created> {
    match dir_builder.create(dir) {
        Ok(()) => Ok(Created::Usable),
        // The directory already exists
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // Recreate the directory if the ownership and permissions are unexpected
            if !dir_is_root_owned(dir, fs_perms)? {
                log::debug!(
                    "Removing old directory due to unexpected permissions: {}",
                    dir.display()
                );

                fs::remove_dir_all(dir)
                    .or_else(|err| {
                        // If the path is not a directory, try to remove the file
                        if err.kind() == io::ErrorKind::NotADirectory {
                            fs::remove_file(dir)
                        } else {
                            Err(err)
                        }
                    })
                    .map_err(|e| Error::RemoveDir(dir.display().to_string(), e))?;
                return Ok(Created::Removed);
            }
            // Correct permissions, so we're done
            Ok(Created::Usable)
        }
        // Fail on any other error
        Err(error) => Err(Error::CreateDirFailed(dir.display().to_string(), error)),
    }
}

/// Whether `dir` is a directory owned by root, reached without a link.
pub fn is_root_owned_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir() && meta.uid() == 0)
}

/// Takes group and other write away from `dir`: a directory created with the
/// process umask, or by an older build, may carry them, and the settings
/// directory is root's alone to write. Only the mode changes; nothing in it is
/// removed.
pub fn without_group_or_other_write(dir: &Path) -> Result<()> {
    if let Ok(metadata) = fs::metadata(dir)
        && metadata.permissions().mode() & 0o022 != 0
    {
        let mode = metadata.permissions().mode() & 0o7755;
        fs::set_permissions(dir, fs::Permissions::from_mode(mode))
            .map_err(|e| Error::SetDirPermissionFailed(dir.display().to_string(), e))?;
    }
    Ok(())
}

/// Return whether the directory is owned by root and, optionally, is no less strict
/// than the desired permissions
fn dir_is_root_owned(dir: &Path, perms: Option<&fs::Permissions>) -> Result<bool> {
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| Error::GetDirPermissionFailed(dir.display().to_string(), e))?;
    let matching_perms = perms
        .map(|perms| has_at_most_mask(meta.permissions().mode(), perms.mode()))
        .unwrap_or(true);
    Ok(matching_perms && meta.uid() == 0)
}

/// Return whether `mask` is *at least* as strict as `at_most`
/// This only considers the read, write, and exec bits.
fn has_at_most_mask(mask: u32, at_most: u32) -> bool {
    // Ignore "D" bit, setuid bit, etc.
    const RELEVANT_BITS: u32 = 0o777;
    ((mask & RELEVANT_BITS) & !(at_most & RELEVANT_BITS)) == 0
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn a_directory_another_account_keeps_recreating_is_refused_not_spun_on() {
        // `/Library/Caches` is world-writable (1777): any account can create
        // the daemon's directory between the removal of its own and the
        // daemon's create, as often as it likes.
        let parent = std::env::temp_dir().join(format!(
            "warren-paths-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&parent).unwrap();
        let dir = parent.join("taken");
        // Planted by another account: as root, handed to `nobody`.
        let plant = |dir: &Path| {
            fs::create_dir(dir).unwrap();
            if fs::metadata(dir).unwrap().uid() == 0 {
                std::os::unix::fs::chown(dir, Some(65534), Some(65534)).unwrap();
            }
        };
        plant(&dir);
        let mut removals = 0;

        let result = create_dir_with(dir.clone(), None, &mut || {
            removals += 1;
            assert!(
                removals <= 10,
                "kept removing a directory another account keeps recreating"
            );
            plant(&dir);
        });

        assert!(matches!(result, Err(Error::DirTakenOver(_))), "{result:?}");
        assert_eq!(removals, CREATE_ATTEMPTS);
        fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn the_settings_directory_loses_group_and_other_write_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!(
            "warren-paths-mode-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("settings.json"), "{}").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();

        without_group_or_other_write(&dir).unwrap();

        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(dir.join("settings.json").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_has_at_most_mask() {
        assert!(!has_at_most_mask(0o777, 0o577));
        assert!(!has_at_most_mask(0o777, 0o707));
        assert!(!has_at_most_mask(0o777, 0o770));

        assert!(has_at_most_mask(0o777, 0o777));
        assert!(has_at_most_mask(0o000, 0o777));
    }
}

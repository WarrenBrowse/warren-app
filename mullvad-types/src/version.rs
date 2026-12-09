use std::fmt::Display;

use serde::{Deserialize, Serialize};

/// AppVersionInfo represents the current stable and the current latest release versions of the
/// Mullvad VPN app.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppVersionInfo {
    /// False if Mullvad has stopped supporting the currently running version. This could mean
    /// a number of things. For example:
    /// * API endpoints it uses might not work any more.
    /// * Software bundled with this version has known security issues, so using it is no longer
    ///   recommended.
    ///
    /// The user should really upgrade when this is false.
    pub current_version_supported: bool,
    /// A newer version that may be upgraded to
    pub suggested_upgrade: Option<SuggestedUpgrade>,
    /// The API refuses this build's authentication for the account
    /// (`update_required`): the account registered its post-quantum key
    /// set, or the API refuses the wallet signature for everyone. It comes
    /// with `current_version_supported` false, and names why.
    #[serde(default)]
    pub account_update_required: bool,
}

impl Display for AppVersionInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(suggested_upgrade) = &self.suggested_upgrade {
            writeln!(f, "Suggested upgrade: {}", suggested_upgrade.version)?;
            if let Some(path) = &suggested_upgrade.verified_installer_path {
                writeln!(f, "verified installer path: '{}'", path.display())?;
            }
        }
        if self.current_version_supported {
            write!(f, "Current version supported")?;
        } else {
            write!(f, "Current version not supported")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SuggestedUpgrade {
    /// Version available for update
    pub version: mullvad_version::Version,
    /// Changelog, in English
    pub changelog: String,
    /// Changelog per language tag, for a UI running in another language.
    /// English (`changelog`) stays the fallback.
    pub changelog_translations: std::collections::BTreeMap<String, String>,
    /// Path to the available installer, iff it has been verified
    pub verified_installer_path: Option<std::path::PathBuf>,
    /// No installer of this release fits this install, so it can only be
    /// upgraded by hand (a Linux install no known package manager owns)
    pub manual_install_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppUpgradeDownloadProgress {
    pub server: String,
    pub progress: u32,
    pub time_left: Option<std::time::Duration>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AppUpgradeEvent {
    DownloadStarting,
    DownloadProgress(AppUpgradeDownloadProgress),
    Aborted,
    VerifyingInstaller,
    VerifiedInstaller,
    Error(AppUpgradeError),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AppUpgradeError {
    GeneralError,
    DownloadFailed,
    VerificationFailed,
}

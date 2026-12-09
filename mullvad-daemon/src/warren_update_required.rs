//! The API's word that it no longer accepts this build's authentication for
//! the account (HTTP 401 `{"error":"update_required"}`), shown as the
//! blocked update screen. The flag itself is the process's one
//! ([`warren_standing::api_auth::update_required`]), shared with the mobile
//! clients; this module turns it into what the GUI reads.

use mullvad_types::version::AppVersionInfo;
pub(crate) use warren_standing::api_auth::{note, noted};
use warren_standing::api_auth::{subscribe_update_required, update_required};

/// Told once when the API first refuses this build's authentication.
pub(crate) fn subscribe() -> tokio::sync::watch::Receiver<bool> {
    subscribe_update_required()
}

/// Whether the API refused this build's authentication.
#[must_use]
pub(crate) fn is_required() -> bool {
    update_required()
}

/// `info` as the GUI must see it: unsupported, naming the account as the
/// reason, once the API refused this build's authentication.
#[must_use]
pub(crate) fn apply(info: AppVersionInfo) -> AppVersionInfo {
    applied(info, is_required())
}

/// What the GUI is told when the version check has nothing to say (the
/// router is closed or failed) while the API refuses this build.
#[must_use]
pub(crate) fn without_version_check() -> Option<AppVersionInfo> {
    is_required().then(|| {
        applied(
            AppVersionInfo {
                current_version_supported: true,
                suggested_upgrade: None,
                account_update_required: false,
            },
            true,
        )
    })
}

fn applied(info: AppVersionInfo, required: bool) -> AppVersionInfo {
    if !required {
        return info;
    }
    AppVersionInfo {
        current_version_supported: false,
        account_update_required: true,
        ..info
    }
}

#[cfg(test)]
mod tests {
    use warren_api::ClientError;

    use super::*;

    fn supported() -> AppVersionInfo {
        AppVersionInfo {
            current_version_supported: true,
            suggested_upgrade: None,
            account_update_required: false,
        }
    }

    #[test]
    fn a_refused_build_is_unsupported_and_names_the_account() {
        let info = applied(supported(), true);

        assert!(!info.current_version_supported);
        assert!(info.account_update_required);
    }

    #[test]
    fn an_accepted_build_keeps_what_the_version_check_said() {
        assert_eq!(applied(supported(), false), supported());
    }

    #[test]
    fn the_process_flag_once_raised_reaches_the_gui_without_a_version_check() {
        let _ = noted::<()>(Err(ClientError::UpdateRequired));

        assert!(is_required());
        assert!(without_version_check().is_some_and(|info| info.account_update_required));
        assert!(!apply(supported()).current_version_supported);
    }
}

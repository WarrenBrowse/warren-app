package com.warrenbrowse.vpn.lib.usecase.inappnotification

import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.model.VersionInfo
import com.warrenbrowse.vpn.lib.repository.AppVersionInfoRepository
import com.warrenbrowse.vpn.lib.repository.UserPreferencesRepository
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged

/**
 * Emits [InAppNotification.UpdateAvailable] for sideload installs only.
 *
 * Google Play already notifies store installs about updates, so showing an in-app prompt there
 * would be redundant. The notification therefore fires only when ALL of the following hold:
 * - in-app version notifications are enabled ([isVersionInfoNotificationEnabled]),
 * - the signed manifest reported a newer stable version ([VersionInfo.availableUpgrade] is
 *   non-null), and
 * - the app was NOT installed from a store ([isInstalledFromStore] returns false), and
 * - this is not the build Google Play distributes ([isPlayBuild]).
 *
 * The Play build never raises it, whatever installed it: Play alone may update that build, and the
 * signed manifest can name a version Play has not yet rolled out to this user, so the prompt would
 * open a listing that offers no update. Its forced-update gate and its app info row still open the
 * store listing.
 *
 * The forced-update gate ([UnsupportedVersion]) is a separate, install-source agnostic concern
 * handled by [VersionNotificationUseCase] and is unaffected.
 *
 * The banner is dismissible per version: a user who is not ready to update would otherwise carry it
 * forever, and because the slot holds one card it would also hide the changelog underneath it.
 * Dismissing records the version, so the next release raises the prompt again.
 *
 * [isInstalledFromStore] is injected as a lambda rather than the concrete `InstallSourceProvider`
 * so this module does not depend on the app-listing feature module; the wiring in `:app` supplies
 * the provider's method reference.
 */
class UpdateAvailableNotificationUseCase(
    private val appVersionInfoRepository: AppVersionInfoRepository,
    private val userPreferencesRepository: UserPreferencesRepository,
    private val isVersionInfoNotificationEnabled: Boolean,
    private val isInstalledFromStore: () -> Boolean,
    private val isPlayBuild: Boolean,
) : InAppNotificationUseCase {

    override operator fun invoke() =
        combine(
                appVersionInfoRepository.versionInfo,
                userPreferencesRepository.dismissedUpgradeVersion(),
            ) { versionInfo, dismissedVersion ->
                updateAvailableNotification(versionInfo, dismissedVersion)
            }
            .distinctUntilChanged()

    private fun updateAvailableNotification(
        versionInfo: VersionInfo,
        dismissedVersion: String,
    ): InAppNotification? {
        if (!isVersionInfoNotificationEnabled || isPlayBuild) {
            return null
        }
        val upgrade = versionInfo.availableUpgrade ?: return null
        if (upgrade == dismissedVersion) {
            return null
        }
        // Store installs are notified by the store itself; suppress here.
        return if (isInstalledFromStore()) {
            null
        } else {
            InAppNotification.UpdateAvailable(upgrade)
        }
    }
}

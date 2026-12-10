package com.warrenbrowse.vpn.lib.repository

import androidx.datastore.core.DataStore
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import com.warrenbrowse.vpn.lib.model.BuildVersion
import com.warrenbrowse.vpn.repository.UserPreferences
import java.time.Instant

class UserPreferencesRepository(
    private val userPreferencesStore: DataStore<UserPreferences>,
    private val buildVersion: BuildVersion,
) {
    fun preferencesFlow(): Flow<UserPreferences> = userPreferencesStore.data

    fun showAndroid16ConnectWarning(): Flow<Boolean> =
        userPreferencesStore.data.map { it.showAndroid16ConnectWarning }

    suspend fun preferences(): UserPreferences = userPreferencesStore.data.first()

    suspend fun setPrivacyDisclosureAccepted() {
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setIsPrivacyDisclosureAccepted(true).build()
        }
    }

    suspend fun setHasDisplayedChangelogNotification() {
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setLastShownChangelogVersionCode(buildVersion.code).build()
        }
    }

    suspend fun setLocationInNotificationEnabled(enable: Boolean) {
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setShowLocationInSystemNotification(enable).build()
        }
    }

    /** Whether the advice to turn on the system's own block is shown; see [alwaysOnVpnAdviceDue]. */
    fun showAlwaysOnVpnAdvice(): Flow<Boolean> =
        userPreferencesStore.data.map { it.showAlwaysOnVpnAdvice }

    /**
     * Records how the OS runs the connected tunnel, read by the service once it is up: whether it
     * is the always-on VPN, and whether connections without it are blocked. The update restore reads
     * the first; the advice follows both.
     */
    suspend fun recordSystemVpnProtection(alwaysOnVpn: Boolean, lockdown: Boolean, recordedAt: Instant) =
        userPreferencesStore.updateData { prefs ->
            prefs
                .toBuilder()
                .setAlwaysOnVpn(alwaysOnVpn)
                .setAlwaysOnVpnLockdown(lockdown)
                .setSystemVpnProtectionRecordedAtMs(recordedAt.toEpochMilli())
                .setShowAlwaysOnVpnAdvice(
                    alwaysOnVpnAdviceDue(alwaysOnVpn, lockdown, prefs.alwaysOnVpnAdviceDismissed)
                )
                .build()
        }

    /** What [recordSystemVpnProtection] last recorded, or null when it never ran. */
    suspend fun recordedSystemVpnProtection(): RecordedVpnProtection? {
        val prefs = preferences()
        if (prefs.systemVpnProtectionRecordedAtMs == 0L) return null
        return RecordedVpnProtection(
            alwaysOnVpn = prefs.alwaysOnVpn,
            lockdown = prefs.alwaysOnVpnLockdown,
            recordedAt = Instant.ofEpochMilli(prefs.systemVpnProtectionRecordedAtMs),
        )
    }

    suspend fun dismissAlwaysOnVpnAdvice() =
        userPreferencesStore.updateData { prefs ->
            prefs
                .toBuilder()
                .setShowAlwaysOnVpnAdvice(false)
                .setAlwaysOnVpnAdviceDismissed(true)
                .build()
        }

    suspend fun setTunnelRequested(requested: Boolean) =
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setTunnelRequested(requested).build()
        }

    suspend fun setShowAndroid16ConnectWarning(show: Boolean) =
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setShowAndroid16ConnectWarning(show).build()
        }

    /**
     * Version of the update prompt the user dismissed, empty when none. Gating
     * on the version rather than a boolean is what makes the dismissal apply to
     * that release only: the next upgrade raises the banner again.
     */
    fun dismissedUpgradeVersion(): Flow<String> =
        userPreferencesStore.data.map { it.dismissedUpgradeVersion }

    suspend fun setDismissedUpgradeVersion(version: String) {
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setDismissedUpgradeVersion(version).build()
        }
    }

    /** Keys of the operator notices the user has put away. */
    fun dismissedNotices(): Flow<List<String>> =
        userPreferencesStore.data.map { it.dismissedNoticesList }

    /**
     * Puts one notice away for good. Append-only and de-duplicated: the same
     * notice dismissed on two runs must not grow the file forever.
     */
    suspend fun dismissNotice(key: String) {
        userPreferencesStore.updateData { prefs ->
            if (prefs.dismissedNoticesList.contains(key)) {
                prefs
            } else {
                prefs.toBuilder().addDismissedNotices(key).build()
            }
        }
    }

    /**
     * Drops every dismissal whose key starts with [prefix]. A wallet leaving
     * the device takes its port-forward strike dismissals with it
     * (`strike:` keys): they are digests of its case references, and the
     * device keeps no trace of the account's cases once it is gone.
     */
    suspend fun forgetDismissedNotices(prefix: String) {
        userPreferencesStore.updateData { prefs ->
            val kept = prefs.dismissedNoticesList.filterNot { it.startsWith(prefix) }
            if (kept.size == prefs.dismissedNoticesCount) {
                prefs
            } else {
                prefs.toBuilder().clearDismissedNotices().addAllDismissedNotices(kept).build()
            }
        }
    }

    /** Ids of the launch announcements the reader has put away. */
    fun dismissedAnnouncements(): Flow<List<String>> =
        userPreferencesStore.data.map { it.dismissedAnnouncementsList }

    /**
     * Puts one announcement away for good. Append-only and de-duplicated, like
     * the notices: the same announcement dismissed on two runs must not grow
     * the file forever.
     */
    suspend fun dismissAnnouncement(id: String) {
        userPreferencesStore.updateData { prefs ->
            if (prefs.dismissedAnnouncementsList.contains(id)) {
                prefs
            } else {
                prefs.toBuilder().addDismissedAnnouncements(id).build()
            }
        }
    }

    fun showSystemAppsSplitTunneling(): Flow<Boolean> =
        userPreferencesStore.data.map { it.showSystemAppsSplitTunneling }

    suspend fun setShowSystemAppsSplitTunneling(show: Boolean) {
        userPreferencesStore.updateData { prefs ->
            prefs.toBuilder().setShowSystemAppsSplitTunneling(show).build()
        }
    }
}

package com.warrenbrowse.vpn.lib.repository

import kotlin.time.Duration
import kotlin.time.Duration.Companion.hours
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import com.warrenbrowse.vpn.lib.model.BuildVersion
import com.warrenbrowse.vpn.lib.model.VersionInfo

/**
 * Exposes whether the running app version is still supported, driving the
 * "unsupported version" in-app banner + store deep-link (and the forced-update
 * gate), plus the newest stable version available for an in-app "update
 * available" notification. Both answers come from one fetch of the signed
 * `android.json` update manifest, Ed25519-verified in Rust via [WarrenJniBridge]
 * (the same verifier the desktop app uses).
 *
 * Starts as `isSupported = true` with no known upgrade (no false block / no
 * false prompt before the first check) and refreshes once on construction, then
 * on a periodic timer so a long-running app eventually notices a newly published
 * release without a restart. The JNI call blocks on a network fetch, so it runs
 * on [ioDispatcher]. Fail-open on support (any error keeps `isSupported = true`);
 * fail-closed on the upgrade prompt (any error keeps `availableUpgrade = null`).
 *
 * The API can also refuse this build's sign-in (`update_required`: the account
 * now signs in with its post-quantum key). The native side raises a process
 * flag on that refusal; it is read every [accountFlagInterval] and, once seen,
 * blocks the build for the rest of the process with [VersionInfo.accountUpdateRequired]
 * set, whatever the manifest says.
 */
class AppVersionInfoRepository(
    private val buildVersion: BuildVersion,
    private val jniBridge: WarrenJniBridge,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val refreshInterval: Duration = REFRESH_INTERVAL,
    private val accountFlagInterval: Duration = ACCOUNT_FLAG_INTERVAL,
) {
    // App-lifetime singleton, so an unmanaged scope is acceptable: it is never
    // cancelled because the repository lives for the whole process.
    private val scope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private val _versionInfo =
        MutableStateFlow(VersionInfo(currentVersion = buildVersion.name, isSupported = true))
    val versionInfo: StateFlow<VersionInfo> = _versionInfo.asStateFlow()

    // Set once, never cleared: the refusal holds for the whole process.
    @Volatile private var accountRefused = false

    init {
        scope.launch {
            while (isActive) {
                refresh()
                delay(refreshInterval)
            }
        }
        scope.launch {
            while (isActive && !accountRefused) {
                checkAccountUpdateRequired()
                delay(accountFlagInterval)
            }
        }
    }

    /**
     * Read the native `update_required` flag once and, when it is raised, block
     * this build in [versionInfo]. A failed read changes nothing.
     */
    fun checkAccountUpdateRequired() {
        if (accountRefused) return
        if (runCatching { jniBridge.accountUpdateRequired() }.getOrDefault(false)) {
            accountRefused = true
            _versionInfo.update { it.copy(isSupported = false, accountUpdateRequired = true) }
        }
    }

    /**
     * Re-fetch the signed manifest once and update both answers in
     * [versionInfo]. Fail-open on the support flag, fail-closed on the upgrade
     * prompt.
     */
    suspend fun refresh() {
        val verdict =
            withContext(ioDispatcher) {
                runCatching { jniBridge.fetchVersionInfo(buildVersion.name) }
                    .getOrDefault(WarrenVersionVerdict.UNKNOWN)
            }
        // `update`, so a refusal noticed while the manifest was in flight is
        // re-read on the retry rather than overwritten.
        _versionInfo.update {
            VersionInfo(
                currentVersion = buildVersion.name,
                isSupported = verdict.isSupported && !accountRefused,
                availableUpgrade = verdict.latestAvailable,
                accountUpdateRequired = accountRefused,
            )
        }
    }

    companion object {
        private val REFRESH_INTERVAL = 6.hours
        private val ACCOUNT_FLAG_INTERVAL = 15.seconds
    }
}

package com.warrenbrowse.vpn.jni

import com.warrenbrowse.vpn.lib.repository.WarrenAccountDeletionBridge
import com.warrenbrowse.vpn.lib.repository.WarrenDeviceBridge
import com.warrenbrowse.vpn.lib.repository.WarrenJniBridge
import com.warrenbrowse.vpn.lib.repository.WarrenStandingBridge
import com.warrenbrowse.vpn.lib.repository.WarrenVersionVerdict
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/**
 * Default [WarrenJniBridge] implementation: delegates each method to the global [WarrenJni] facade.
 * Kept in the `:app` module because [WarrenJni] (which holds the `System.loadLibrary("warren_jni")`
 * static-init block) lives here too.
 *
 * Every call first waits at [WarrenNativeRuntime]: the native init runs on its own thread at
 * process start, and these calls are all made off the main thread, so the wait is a no-op once the
 * init has run and the only way a call is served before it otherwise.
 *
 * Lifecycle-coupled exports of [WarrenJni] (initLogger, connectTunnel, etc.) intentionally do NOT
 * appear here; they stay app-private.
 */
@Suppress("TooManyFunctions") // one delegation per JNI export: the count is the surface's size
class WarrenJniBridgeImpl :
    WarrenJniBridge, WarrenStandingBridge, WarrenDeviceBridge, WarrenAccountDeletionBridge {
    override fun accountStanding(mnemonic: String): String = ready {
        WarrenJni.accountStanding(mnemonic)
    }

    override fun listDevices(mnemonic: String): String = ready { WarrenJni.listDevices(mnemonic) }

    override fun renameDevice(mnemonic: String, deviceId: String, name: String): String = ready {
        WarrenJni.renameDevice(mnemonic, deviceId, name)
    }

    override fun revokeDevice(mnemonic: String, deviceId: String): String = ready {
        WarrenJni.revokeDevice(mnemonic, deviceId)
    }

    override fun deviceRevoked(): Boolean = ready { WarrenJni.deviceRevoked() }

    override fun deviceRevocationVerified(): Boolean = ready {
        WarrenJni.deviceRevocationVerified()
    }

    override fun forgetDeviceRevocation() = ready { WarrenJni.forgetDeviceRevocation() }

    override fun accountClosed(walletAddress: String): Boolean = ready {
        WarrenJni.accountClosed(walletAddress)
    }

    override fun deleteAccount(mnemonic: String): Boolean = ready {
        WarrenJni.deleteAccount(mnemonic)
    }

    override fun forgetAccountStanding() = ready { WarrenJni.forgetAccountStanding() }

    override fun generateMnemonic(): String = ready { WarrenJni.generateMnemonic() }

    override fun mnemonicPubkeySs58(mnemonic: String): String = ready {
        WarrenJni.mnemonicPubkeySs58(mnemonic)
    }

    override fun isPhraseWord(word: String): Boolean = ready { WarrenJni.isPhraseWord(word) }

    override fun fetchVersionInfo(currentVersion: String): WarrenVersionVerdict =
        try {
            val obj =
                Json.parseToJsonElement(ready { WarrenJni.fetchVersionInfo(currentVersion) })
                    .jsonObject
            WarrenVersionVerdict(
                isSupported = obj["supported"]?.jsonPrimitive?.booleanOrNull ?: true,
                latestAvailable = obj["latest"]?.jsonPrimitive?.contentOrNull?.ifEmpty { null },
            )
        } catch (e: IllegalArgumentException) {
            // A malformed envelope reads as "nothing known", the same fail-open
            // and fail-closed pair the native side answers on its own failures.
            WarrenVersionVerdict.UNKNOWN
        }

    override fun accountUpdateRequired(): Boolean = ready { WarrenJni.accountUpdateRequired() }

    override fun fetchNetworkInfo(): String = ready { WarrenJni.fetchNetworkInfo() }

    override fun fetchNetworkStats(): String = ready { WarrenJni.fetchNetworkStats() }

    override fun forumLogin(mnemonic: String, sid: String, host: String): String = ready {
        WarrenJni.forumLogin(mnemonic, sid, host)
    }

    override fun forumLoginCancel(sid: String, host: String) = ready {
        WarrenJni.forumLoginCancel(sid, host)
    }

    override fun forumAttachLogs(
        mnemonic: String,
        sid: String,
        topicId: Long,
        host: String,
        logGz: ByteArray,
    ): String = ready { WarrenJni.forumAttachLogs(mnemonic, sid, topicId, host, logGz) }

    override fun forumAttachCancel(sid: String, host: String) = ready {
        WarrenJni.forumAttachCancel(sid, host)
    }

    override fun forumCodeProbe(sid: String, host: String, budgetMillis: Long): String = ready {
        WarrenJni.forumCodeProbe(sid, host, budgetMillis)
    }

    override fun forumReport(mnemonic: String, reportJson: String, logGz: ByteArray?): String =
        ready {
            WarrenJni.forumReport(mnemonic, reportJson, logGz)
        }

    override fun forumDigestFetch(): String = ready { WarrenJni.forumDigestFetch() }

    override fun noticesFetch(currentVersion: String): String = ready {
        WarrenJni.noticesFetch(currentVersion)
    }

    override fun announcementsFetch(currentVersion: String): String = ready {
        WarrenJni.announcementsFetch(currentVersion)
    }

    override fun campaignVoucher(mnemonic: String, campaignId: String): String = ready {
        WarrenJni.campaignVoucher(mnemonic, campaignId)
    }

    override fun forumNotifications(mnemonic: String): String = ready {
        WarrenJni.forumNotifications(mnemonic)
    }

    override fun forumNotificationsSeen(mnemonic: String): String = ready {
        WarrenJni.forumNotificationsSeen(mnemonic)
    }

    override fun reportPubkeyMismatch(
        mnemonic: String,
        exitIdHex: String,
        oldPubkeyHex: String,
        newPubkeyHex: String,
        countryCode: String,
        city: String,
    ): String = ready {
        WarrenJni.reportPubkeyMismatch(
            mnemonic,
            exitIdHex,
            oldPubkeyHex,
            newPubkeyHex,
            countryCode,
            city,
        )
    }

    override fun collectProblemReport(
        metadataJson: String,
        redactJson: String,
        appLogDir: String,
        outputPath: String,
        forSend: Boolean,
    ): String = ready {
        WarrenJni.collectProblemReport(metadataJson, redactJson, appLogDir, outputPath, forSend)
    }

    private inline fun <T> ready(call: () -> T): T {
        WarrenNativeRuntime.awaitReadyBlocking()
        return call()
    }
}

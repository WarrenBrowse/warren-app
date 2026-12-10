package com.warrenbrowse.vpn.app.forum

import android.content.Context
import android.os.Build
import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.BuildConfig
import com.warrenbrowse.vpn.lib.model.forum.ForumIdentity
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.repository.CollectedReport
import com.warrenbrowse.vpn.lib.repository.ForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.ForumPreflight
import com.warrenbrowse.vpn.lib.repository.ReportForm
import com.warrenbrowse.vpn.lib.repository.ReportSubmitOutcome
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenConnectedInfo
import com.warrenbrowse.vpn.lib.repository.WarrenJniBridge
import com.warrenbrowse.vpn.lib.repository.WarrenSupportReporter
import com.warrenbrowse.vpn.lib.repository.WarrenTunnelStateProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.Locale
import java.util.UUID
import java.util.zip.GZIPOutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long

/**
 * The platform facts of the report header, keyed as the header renders them. [ForumDiagnostics] is
 * the production reader; a test supplies the map, since the readers need a device.
 */
fun interface ForumFacts {
    fun collect(
        tunnelState: String,
        walletState: String,
        lastLoginClass: String?,
    ): Map<String, String>
}

/**
 * Compresses the collected report for the wire. Gzip in production; a test supplies the size it
 * wants to see refused or accepted at the cap.
 */
fun interface LogCompressor {
    fun compress(file: File): ByteArray
}

/** Gzip, streamed from the report file. */
object GzipLogCompressor : LogCompressor {
    override fun compress(file: File): ByteArray {
        val out = ByteArrayOutputStream()
        GZIPOutputStream(out).use { gz -> file.inputStream().use { it.copyTo(gz) } }
        return out.toByteArray()
    }
}

/**
 * The production [WarrenSupportReporter]: collects the redacted report through the shared Rust
 * collector (platform facts read here, everything else read and redacted in Rust), then signs and
 * sends it through `WarrenJni.forumReport` with the wallet mnemonic read silently, the way the
 * forum login signs.
 */
class WarrenSupportReporterImpl(
    private val context: Context,
    private val jni: WarrenJniBridge,
    private val walletRepository: WalletRepository,
    private val forumIdentityRepository: ForumIdentityRepository,
    private val tunnelState: WarrenTunnelStateProvider,
    private val journal: ForumJournal,
    private val appLogDir: File,
    private val facts: ForumFacts,
    private val compressor: LogCompressor = GzipLogCompressor,
) : WarrenSupportReporter {

    override fun preflight(): ForumPreflight {
        val verdict = ForumPreflight.of(tunnelState.connectedInfo.value)
        if (verdict is ForumPreflight.Defer) {
            journal.record(ForumEvent.REPORT_DEFERRED, JournalField.Class(verdict.tunnelClass))
        }
        return verdict
    }

    override suspend fun collect(forSend: Boolean): Result<CollectedReport> =
        withContext(Dispatchers.IO) {
            runCatching {
                val wallet = walletRepository.state.value
                val pubkey =
                    when (wallet) {
                        is WalletState.Ready -> wallet.pubkey.value
                        is WalletState.Locked -> wallet.pubkey.value
                        else -> null
                    }
                val walletWord =
                    when (wallet) {
                        is WalletState.Ready -> "ready"
                        is WalletState.Locked -> "locked"
                        else -> "absent"
                    }
                val metadata =
                    facts.collect(
                        tunnelState = tunnelStateWord(tunnelState.connectedInfo.value),
                        walletState = walletWord,
                        lastLoginClass = journal.lastClassOf(ForumEvent.LOGIN_RESULT),
                    )
                val metadataJson =
                    JsonObject(metadata.mapValues { JsonPrimitive(it.value) }).toString()
                val redactJson = buildJsonArray(listOfNotNull(pubkey))
                // Its own directory: the share sheet's FileProvider serves this
                // directory and nothing else in the cache.
                val reports = File(context.cacheDir, REPORT_DIR).apply { mkdirs() }
                pruneStaleReports(reports)
                val output = File(reports, "warren-report-${UUID.randomUUID()}.log")
                val raw =
                    jni.collectProblemReport(
                        metadataJson,
                        redactJson,
                        appLogDir.absolutePath,
                        output.absolutePath,
                        forSend,
                    )
                val root = Json.parseToJsonElement(raw).jsonObject
                if (root["ok"]?.jsonPrimitive?.boolean != true) {
                    val reason = root["error"]?.jsonPrimitive?.content ?: "unknown"
                    journal.record(
                        ForumEvent.REPORT_COLLECT,
                        JournalField.Class("failed"),
                        JournalField.Reason(collectReasonToken(reason)),
                    )
                    error("collect failed: $reason")
                }
                val bytes = root["bytes"]?.jsonPrimitive?.long ?: output.length()
                journal.record(
                    ForumEvent.REPORT_COLLECT,
                    JournalField.Class("ok"),
                    JournalField.Bytes(bytes),
                )
                CollectedReport(file = output, bytes = bytes)
            }
        }

    override suspend fun submit(form: ReportForm, report: CollectedReport?): ReportSubmitOutcome =
        if (walletRepository.state.value is WalletState.Absent) {
            journal.record(ForumEvent.REPORT_SUBMIT, JournalField.Class("wallet-absent"))
            ReportSubmitOutcome.WalletNotReady
        } else {
            // The logs are sized before the wallet is touched: a refusal at the
            // cap reads nothing and reaches nothing.
            when (val logs = compressForWire(report)) {
                is WireLogs.Refused -> logs.outcome
                is WireLogs.Ready -> signAndSend(form, logs.gz)
            }
        }

    /** The report's logs gzipped for the wire, or the outcome that refuses them. */
    private sealed interface WireLogs {
        class Ready(val gz: ByteArray?) : WireLogs

        class Refused(val outcome: ReportSubmitOutcome) : WireLogs
    }

    private suspend fun compressForWire(report: CollectedReport?): WireLogs {
        val logGz =
            try {
                withContext(Dispatchers.IO) { report?.let { compressor.compress(it.file) } }
            } catch (e: IOException) {
                Logger.w(throwable = e) { "WarrenSupportReporter: gzip failed" }
                journal.record(ForumEvent.REPORT_SUBMIT, JournalField.Class("gzip"))
                return WireLogs.Refused(ReportSubmitOutcome.Failure("gzip"))
            }
        return if (logGz != null && logGz.size > MAX_LOG_GZ_BYTES) {
            journal.record(
                ForumEvent.REPORT_SUBMIT,
                JournalField.Class("too-large"),
                JournalField.GzBytes(logGz.size.toLong()),
            )
            WireLogs.Refused(ReportSubmitOutcome.TooLarge)
        } else {
            WireLogs.Ready(logGz)
        }
    }

    // The keystore read and the JNI bridge each fail through an open set of
    // runtime exceptions (keystore, user-auth, bridge and native-panic classes),
    // and every one of them means the same thing here: this send failed and its
    // class goes to the journal. None may escape into the screen.
    @Suppress("TooGenericExceptionCaught")
    private suspend fun signAndSend(form: ReportForm, logGz: ByteArray?): ReportSubmitOutcome {
        val mnemonic =
            try {
                walletRepository.readMnemonic()
            } catch (e: Exception) {
                Logger.e(throwable = e) { "WarrenSupportReporter: mnemonic read failed" }
                journal.record(ForumEvent.REPORT_SUBMIT, JournalField.Class("wallet-read"))
                return ReportSubmitOutcome.Failure("wallet-read")
            }
        return withContext(Dispatchers.IO) {
            val started = System.currentTimeMillis()
            val outcome = mnemonic.use { m ->
                val raw =
                    try {
                        jni.forumReport(m.phrase, reportJson(form), logGz)
                    } catch (e: Exception) {
                        Logger.e(throwable = e) { "WarrenJni.forumReport threw" }
                        journal.record(ForumEvent.REPORT_SUBMIT, JournalField.Class("jni"))
                        return@use ReportSubmitOutcome.Failure("jni")
                    }
                parseReportOutcome(raw)
            }
            journal.record(
                ForumEvent.REPORT_SUBMIT,
                JournalField.Class(reportOutcomeClass(outcome)),
                JournalField.ElapsedMs(System.currentTimeMillis() - started),
                JournalField.WithLogs(logGz != null),
            )
            if (outcome is ReportSubmitOutcome.Created) {
                outcome.identity?.let(forumIdentityRepository::save)
            }
            outcome
        }
    }

    override fun discard(report: CollectedReport) {
        if (!report.file.delete()) {
            Logger.w("WarrenSupportReporter: could not delete a discarded report")
        }
    }

    /**
     * Deletes what an earlier run left in the report directory: the copies the share sheet was
     * handed (which a receiver may read long after the screen is gone, so they are never deleted
     * with the report they came from) and the reports of a process killed before its screen
     * discarded them. An hour is long enough for any share target to have read its copy.
     */
    private fun pruneStaleReports(reports: File) {
        val cutoff = System.currentTimeMillis() - STALE_REPORT_MILLIS
        reports
            .listFiles()
            ?.filter { it.isFile && it.lastModified() < cutoff }
            ?.forEach { stale ->
                if (!stale.delete()) {
                    Logger.w("WarrenSupportReporter: could not delete a stale report")
                }
            }
    }

    /** The connect contract's body, without the log field Rust adds. */
    private fun reportJson(form: ReportForm): String {
        val fields =
            linkedMapOf<String, JsonPrimitive>(
                "platform" to JsonPrimitive("android"),
                "area" to JsonPrimitive(form.area.token),
                "frequency" to JsonPrimitive(form.frequency.token),
                "what_happened" to JsonPrimitive(form.whatHappened.trim()),
                "app_version" to JsonPrimitive(BuildConfig.VERSION_NAME),
                "os_version" to JsonPrimitive(osVersionLine()),
                "locale" to JsonPrimitive(Locale.getDefault().language),
            )
        form.steps?.trim()?.takeIf { it.isNotEmpty() }?.let { fields["steps"] = JsonPrimitive(it) }
        return JsonObject(fields).toString()
    }

    private fun buildJsonArray(items: List<String>): String =
        kotlinx.serialization.json.JsonArray(items.map { JsonPrimitive(it) }).toString()

    /** The device line of the report body, capped to what the broker accepts. */
    private fun osVersionLine(): String =
        "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}) ${Build.MANUFACTURER} ${Build.MODEL}"
            .take(OS_VERSION_MAX_CHARS)

    companion object {
        /**
         * Largest gzip the app agrees to send: the broker's cap on the base64 field (warren-connect
         * `MAX_LOG_GZ_B64_CHARS`, 16,000,000 characters) translated to gzip bytes at 3 bytes per 4
         * characters, the same derivation as `warren_forum::MAX_LOG_GZ_BYTES` and the desktop's.
         */
        const val MAX_LOG_GZ_BYTES = 16_000_000 / 4 * 3

        /** How long a file in the report directory outlives its screen. */
        const val STALE_REPORT_MILLIS = 60L * 60L * 1000L

        /**
         * The cache subdirectory the collected reports live in: `res/xml/report_paths.xml` exposes
         * it and nothing else.
         */
        const val REPORT_DIR = "reports"

        /** The broker's cap on the `os_version` field. */
        private const val OS_VERSION_MAX_CHARS = 80
    }
}

/**
 * The header's `tunnel-state` word, from the typed projection: the state's name and nothing it
 * carries, so neither the NAT-PMP port the exit assigned, which a wallet-signed report must never
 * pair with the wallet, nor the engine reason.
 */
internal fun tunnelStateWord(info: WarrenConnectedInfo): String =
    when (info) {
        WarrenConnectedInfo.Disconnected -> "Disconnected"
        is WarrenConnectedInfo.Connecting -> "Connecting"
        is WarrenConnectedInfo.Reconnecting -> "Reconnecting"
        is WarrenConnectedInfo.Disconnecting -> "Disconnecting"
        is WarrenConnectedInfo.Connected -> "Connected"
        is WarrenConnectedInfo.Failed -> "Failed"
        is WarrenConnectedInfo.Blocking -> "Blocking"
    }

/**
 * The io error kind of a collector failure as a journal token: the Rust envelope says `<step>:
 * <Kind>`, and the step is already the class.
 */
internal fun collectReasonToken(reason: String): String =
    reason.substringAfterLast(':').trim().lowercase().ifEmpty { "unknown" }

/** The coarse class of an outcome, for the log and the journal. */
internal fun reportOutcomeClass(outcome: ReportSubmitOutcome): String =
    when (outcome) {
        is ReportSubmitOutcome.Created -> "created-${outcome.logs}"
        ReportSubmitOutcome.SubscriptionRequired -> "subscription-required"
        ReportSubmitOutcome.ClockSkew -> "clock-skew"
        ReportSubmitOutcome.RateLimited -> "rate-limited"
        ReportSubmitOutcome.TooLarge -> "too-large"
        ReportSubmitOutcome.UploadTimedOut -> "upload-timeout"
        ReportSubmitOutcome.Invalid -> "invalid"
        ReportSubmitOutcome.ServerError -> "server-error"
        ReportSubmitOutcome.WalletNotReady -> "wallet-absent"
        is ReportSubmitOutcome.Deferred -> "deferred-${outcome.tunnelClass}"
        is ReportSubmitOutcome.Failure -> outcome.reason
    }

/**
 * Map the `warren_forum::report_envelope` JSON to an outcome. Pure, so it is unit-testable
 * off-device; the tokens are the frozen contract with Rust.
 */
internal fun parseReportOutcome(rawJson: String): ReportSubmitOutcome =
    try {
        val root = Json.parseToJsonElement(rawJson).jsonObject
        if (root["ok"]?.jsonPrimitive?.boolean == true) createdOutcome(root)
        else refusedOutcome(root)
    } catch (e: SerializationException) {
        ReportSubmitOutcome.Failure("invalid-envelope")
    } catch (e: IllegalArgumentException) {
        // A field of the wrong JSON shape (an object where a primitive should
        // be, a non-number topic id) is as much a broken envelope as bad JSON.
        ReportSubmitOutcome.Failure("invalid-envelope")
    } catch (e: IllegalStateException) {
        ReportSubmitOutcome.Failure("invalid-envelope")
    }

private fun createdOutcome(root: JsonObject): ReportSubmitOutcome.Created {
    val handle = root["handle"]?.jsonPrimitive?.content
    return ReportSubmitOutcome.Created(
        topicId = root["topic_id"]?.jsonPrimitive?.long ?: 0L,
        topicUrl = forumTopicUrlOrEmpty(root["topic_url"]?.jsonPrimitive?.content),
        identity =
            handle?.let {
                ForumIdentity(handle = it, notifySlot = root["notify_slot"]?.jsonPrimitive?.int)
            },
        logs = root["logs"]?.jsonPrimitive?.content ?: "none",
    )
}

private fun refusedOutcome(root: JsonObject): ReportSubmitOutcome =
    when (root["error"]?.jsonPrimitive?.content) {
        "subscription-required" -> ReportSubmitOutcome.SubscriptionRequired
        "clock-skew" -> ReportSubmitOutcome.ClockSkew
        "rate-limited" -> ReportSubmitOutcome.RateLimited
        "too-large" -> ReportSubmitOutcome.TooLarge
        "invalid" -> ReportSubmitOutcome.Invalid
        "server-error" -> ReportSubmitOutcome.ServerError
        else ->
            when (val reason = root["reason"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() }) {
                "upload-timeout" -> ReportSubmitOutcome.UploadTimedOut
                else -> ReportSubmitOutcome.Failure(reason ?: "unknown")
            }
    }

/** The forum's host: the only origin a topic link the broker returns is opened on. */
internal const val FORUM_HOST = "forum.warrenbrowse.com"

/**
 * The topic URL the broker returned, kept only when it points at the forum over https; anything
 * else becomes the empty string and the screen shows the topic without a link. The value comes off
 * the wire, and the screen opens it in the browser on one tap as a link the app vouched for.
 */
internal fun forumTopicUrlOrEmpty(url: String?): String {
    val parsed =
        url?.takeIf { it.isNotEmpty() }?.let { runCatching { java.net.URI(it) }.getOrNull() }
    val onForum =
        parsed != null &&
            parsed.scheme == "https" &&
            parsed.host == FORUM_HOST &&
            parsed.userInfo == null
    return if (onForum) url.orEmpty() else ""
}

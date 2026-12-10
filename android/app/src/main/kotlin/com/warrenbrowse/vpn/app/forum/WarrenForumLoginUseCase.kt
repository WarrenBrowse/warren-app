package com.warrenbrowse.vpn.app.forum

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.lib.model.forum.ForumIdentity
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.repository.ForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.ForumPreflight
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenJniBridge
import com.warrenbrowse.vpn.lib.repository.WarrenTunnelStateProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** The result of a forum-login attempt, mirroring the desktop's outcomes. */
sealed interface WarrenForumLoginOutcome {
    /**
     * The provider accepted the signature. Carries the forum identity when the provider handed one
     * back, and the completion of a bound approval (the code the browser must present); without one
     * the browser completes the login on its own.
     */
    data class Approved(
        val identity: ForumIdentity?,
        val completion: ForumLoginCompletion? = null,
    ) : WarrenForumLoginOutcome

    /** The wallet has never subscribed to Warren; forum access is refused. */
    data object SubscriptionRequired : WarrenForumLoginOutcome

    /**
     * The provider refused the signature because this device's clock is off by more than its
     * accepted window. The one failure the user repairs themselves, so it must not collapse into
     * the generic message.
     */
    data object ClockSkew : WarrenForumLoginOutcome

    /** The browser session is gone: expired, cancelled or already consumed. */
    data object Expired : WarrenForumLoginOutcome

    /** No wallet on device: the user must set one up before signing in. */
    data object WalletNotReady : WarrenForumLoginOutcome

    /**
     * Not attempted: the tunnel is between states ([ForumPreflight]), so the connect host could not
     * be resolved. Nothing was signed and the session is untouched; the prompt stays open for a
     * retry once the tunnel is connected or off.
     */
    data class Deferred(val tunnelClass: String) : WarrenForumLoginOutcome

    /**
     * Any other failure, with its class (`transport`, `build`, `runtime`, `http-<status>`,
     * `wallet-read`, `jni`). Rendered generically; the class goes to the log and the events
     * journal, where a report can carry it.
     */
    data class Failure(val reason: String) : WarrenForumLoginOutcome
}

/**
 * Signs a community-forum login challenge and submits it.
 *
 * Mirrors [WarrenSubscriptionUseCase]: require a wallet, check the tunnel is in a state the connect
 * host can be resolved in ([ForumPreflight]), read the mnemonic silently (routine signing, no
 * prompt), then hand it to [WarrenJniBridge.forumLogin], which preflights the session, signs AND
 * POSTs `/v1/forum/login` inside Rust (the wallet signature never surfaces here). Only the opaque
 * `sid` and the allowlisted `host` are passed across. Must be called only after the user approves
 * the consent prompt. An approved login records the identity the provider returned, which is what
 * the account page and the activity badge read.
 */
class WarrenForumLoginUseCase(
    private val walletRepository: WalletRepository,
    private val forumIdentityRepository: ForumIdentityRepository,
    private val journal: ForumJournal,
    private val jni: WarrenJniBridge,
    private val tunnelState: WarrenTunnelStateProvider,
) {

    // Fire-and-forget scope for the cancel notify so it survives the consent
    // prompt being dismissed (a composition scope would cancel it mid-flight).
    private val cancelScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    suspend fun signIn(link: ForumLoginLink): WarrenForumLoginOutcome =
        refusedBeforeSigning() ?: signAndPost(link)

    /** The outcome that ends a sign-in before the mnemonic is read, or null to go on. */
    private fun refusedBeforeSigning(): WarrenForumLoginOutcome? {
        if (walletRepository.state.value is WalletState.Absent) {
            Logger.w("WarrenForumLoginUseCase: no wallet on device")
            journal.record(ForumEvent.LOGIN_RESULT, JournalField.Class("wallet-absent"))
            return WarrenForumLoginOutcome.WalletNotReady
        }
        // A deferred attempt must touch nothing.
        val preflight = ForumPreflight.of(tunnelState.connectedInfo.value)
        return if (preflight is ForumPreflight.Defer) {
            Logger.w("WarrenForumLoginUseCase: deferred, tunnel ${preflight.tunnelClass}")
            journal.record(ForumEvent.LOGIN_DEFERRED, JournalField.Class(preflight.tunnelClass))
            WarrenForumLoginOutcome.Deferred(preflight.tunnelClass)
        } else {
            null
        }
    }

    // The keystore read and the JNI bridge each fail through an open set of
    // runtime exceptions (keystore, user-auth, bridge and native-panic classes),
    // and every one of them means the same thing here: this attempt failed and
    // its class goes to the journal. None may escape into the consent prompt.
    @Suppress("TooGenericExceptionCaught")
    private suspend fun signAndPost(link: ForumLoginLink): WarrenForumLoginOutcome {
        val mnemonic =
            try {
                walletRepository.readMnemonic()
            } catch (e: Exception) {
                Logger.e(throwable = e) { "WarrenForumLoginUseCase: mnemonic read failed" }
                journal.record(ForumEvent.LOGIN_RESULT, JournalField.Class("wallet-read"))
                return WarrenForumLoginOutcome.Failure("wallet-read")
            }

        val started = System.currentTimeMillis()
        journal.record(ForumEvent.LOGIN_SIGNING, JournalField.CrossDevice(link.crossDevice))
        return withContext(Dispatchers.IO) {
            mnemonic.use { m ->
                val rawJson =
                    try {
                        jni.forumLogin(m.phrase, link.sid, link.host)
                    } catch (e: Exception) {
                        Logger.e(throwable = e) { "WarrenJniBridge.forumLogin threw" }
                        journal.record(ForumEvent.LOGIN_RESULT, JournalField.Class("jni"))
                        return@use WarrenForumLoginOutcome.Failure("jni")
                    }
                val outcome = parseForumLoginOutcome(rawJson, link.sid)
                journal.record(
                    ForumEvent.LOGIN_RESULT,
                    JournalField.Class(outcomeClass(outcome)),
                    JournalField.ElapsedMs(System.currentTimeMillis() - started),
                )
                if (outcome is WarrenForumLoginOutcome.Approved) {
                    outcome.identity?.let(forumIdentityRepository::save)
                } else {
                    Logger.w(
                        "WarrenForumLoginUseCase: sign-in not approved: ${outcomeClass(outcome)}",
                    )
                }
                outcome
            }
        }
    }

    /**
     * Best-effort: notify the provider the user declined so the waiting browser page unblocks.
     * Fire-and-forget on [cancelScope] so it is not cancelled when the consent prompt leaves
     * composition; nothing to report back.
     */
    // The bridge's failure classes are the same open set as in signAndPost, and
    // a decline that cannot be relayed is not the user's problem.
    @Suppress("TooGenericExceptionCaught")
    fun cancel(link: ForumLoginLink) {
        journal.record(ForumEvent.LOGIN_DECLINED)
        cancelScope.launch {
            try {
                jni.forumLoginCancel(link.sid, link.host)
            } catch (e: Exception) {
                Logger.w(throwable = e) { "WarrenJniBridge.forumLoginCancel threw" }
            }
        }
    }
}

/** The coarse class of an outcome, for the log and the journal. */
internal fun outcomeClass(outcome: WarrenForumLoginOutcome): String =
    when (outcome) {
        // A bound approval names itself, never its code: the journal rides
        // into every problem report.
        is WarrenForumLoginOutcome.Approved ->
            when {
                outcome.completion != null && outcome.identity != null -> "approved-bound-identity"
                outcome.completion != null -> "approved-bound"
                outcome.identity != null -> "approved-with-identity"
                else -> "approved"
            }
        WarrenForumLoginOutcome.SubscriptionRequired -> "subscription-required"
        WarrenForumLoginOutcome.ClockSkew -> "clock-skew"
        WarrenForumLoginOutcome.Expired -> "expired"
        WarrenForumLoginOutcome.WalletNotReady -> "wallet-absent"
        is WarrenForumLoginOutcome.Deferred -> "deferred-${outcome.tunnelClass}"
        is WarrenForumLoginOutcome.Failure -> outcome.reason
    }

/**
 * Map the `{"ok":..}` JNI envelope of the login of [sid] to an outcome. Pure (no JNI, no I/O) so it
 * is unit-testable off-device. Never surfaces the raw error string to the user: the `reason` of a
 * failure is a fixed class token, kept for the log only.
 */
internal fun parseForumLoginOutcome(rawJson: String, sid: String): WarrenForumLoginOutcome =
    try {
        val root = Json.parseToJsonElement(rawJson).jsonObject
        if (root["ok"]?.jsonPrimitive?.boolean == true) {
            val handle = root["handle"]?.jsonPrimitive?.content
            val slot = root["notify_slot"]?.jsonPrimitive?.int
            val completion = root["completion"]?.jsonObject
            WarrenForumLoginOutcome.Approved(
                identity = handle?.let { ForumIdentity(handle = it, notifySlot = slot) },
                completion =
                    completion?.let {
                        forumLoginCompletionOf(
                            code = it["code"]?.jsonPrimitive?.content,
                            handoffUrl = it["handoff_url"]?.jsonPrimitive?.content,
                            sid = sid,
                        )
                    },
            )
        } else {
            when (root["error"]?.jsonPrimitive?.content) {
                "subscription-required" -> WarrenForumLoginOutcome.SubscriptionRequired
                "clock-skew" -> WarrenForumLoginOutcome.ClockSkew
                "expired" -> WarrenForumLoginOutcome.Expired
                else ->
                    WarrenForumLoginOutcome.Failure(
                        root["reason"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() }
                            ?: "unknown",
                    )
            }
        }
    } catch (e: SerializationException) {
        WarrenForumLoginOutcome.Failure("invalid-envelope")
    } catch (e: IllegalArgumentException) {
        // A field of the wrong JSON shape is as much a broken envelope as bad JSON.
        WarrenForumLoginOutcome.Failure("invalid-envelope")
    } catch (e: IllegalStateException) {
        WarrenForumLoginOutcome.Failure("invalid-envelope")
    }

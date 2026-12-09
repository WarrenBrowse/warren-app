package com.warrenbrowse.vpn.lib.repository

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.SensitiveOpAuthorizer
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Whether a wallet just created in a beta build is still waiting for the answer to its beta grant.
 * While it is, a subscription read that found no subscription is the state the grant is about to
 * fix, so the out-of-time gate stays down.
 */
interface BetaAccessGrantState {
    val grantPending: StateFlow<Boolean>
}

/**
 * How long a grant may stay unanswered before the gate falls back to the expiry alone. A granted
 * access is published after three requests in a row (the register, the subscription read that
 * settles it, the refresh that caches it), each bounded by the engine transport's 15 s total
 * timeout. A grant still running past that is retrying a failing network, and the out-of-time
 * screen is where its retry lives.
 */
const val BETA_GRANT_PENDING_TIMEOUT_MS = 45_000L

/**
 * A beta wallet is granted its beta access the moment it is created, whatever screen created it.
 * The welcome skip link creates a wallet outside the wizard, so a grant left to the wizard's
 * beta-access step left that wallet unknown to the API and every screen saying "out of time"
 * (desktop `account.ts`, `activateBetaAccess`, fixed for the same reason).
 *
 * The grant is the empty voucher, which the server answers idempotently, so it may race the
 * wizard step or the out-of-time refresh. It runs on [scope] and never delays or fails the
 * creation: a refused or failed grant is left to those two screens, which retry it. An imported
 * phrase is not granted anything, as on desktop: it names an account that already exists.
 *
 * [subscriptions] is a provider because the invoker signs through this very repository.
 */
class BetaAccessOnCreateWalletRepository(
    private val delegate: WalletRepository,
    private val productFlags: WarrenProductFlags,
    private val subscriptions: () -> WarrenSubscriptionInvoker,
    private val scope: CoroutineScope,
) : WalletRepository by delegate, BetaAccessGrantState {

    private val pending = MutableStateFlow(false)
    override val grantPending: StateFlow<Boolean> = pending.asStateFlow()
    private val pendingWindow = AtomicReference<Job?>(null)

    override suspend fun createWallet(authorizer: SensitiveOpAuthorizer?): Mnemonic =
        delegate.createWallet(authorizer).also {
            if (productFlags.isBeta) {
                // Raised before the creation returns, so the new wallet's first subscription read
                // already finds it. It lives in memory only: a relaunch starts with it down, and
                // the verdict then comes from the cached expiry alone, a real lapse included.
                pending.value = true
                val grant = scope.launch { grantBetaAccess() }
                val window =
                    scope.launch {
                        withTimeoutOrNull(BETA_GRANT_PENDING_TIMEOUT_MS) { grant.join() }
                        pending.value = false
                    }
                // A second creation's window replaces the first, whose end must not close it.
                pendingWindow.getAndSet(window)?.cancel()
            }
        }

    // The redeem crosses the Keystore and the JNI engine, system boundaries whose failures are
    // one skipped grant, never a crash. Only the class name is logged: a message from the engine
    // may carry account material.
    @Suppress("TooGenericExceptionCaught")
    private suspend fun grantBetaAccess() {
        val invoker = subscriptions()
        val outcome =
            try {
                invoker.redeemVoucher("")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Logger.i { "Beta grant at creation threw (${e::class.simpleName}), screens retry" }
                return
            }
        if (outcome !is WarrenVoucherOutcome.Success) {
            Logger.i { "Beta access not granted at creation (${outcome::class.simpleName}), screens retry" }
            return
        }
        // The fetch publishes the granted expiry to every screen that observes it, the
        // out-of-time gate included.
        try {
            invoker.fetch()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Logger.i { "Expiry refresh after the beta grant threw (${e::class.simpleName})" }
        }
    }
}

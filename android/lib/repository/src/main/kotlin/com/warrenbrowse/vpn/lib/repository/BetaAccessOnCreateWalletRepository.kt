package com.warrenbrowse.vpn.lib.repository

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.SensitiveOpAuthorizer
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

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
) : WalletRepository by delegate {

    override suspend fun createWallet(authorizer: SensitiveOpAuthorizer?): Mnemonic =
        delegate.createWallet(authorizer).also {
            if (productFlags.isBeta) scope.launch { grantBetaAccess() }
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

package com.warrenbrowse.vpn.lib.usecase

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.lib.common.util.runCatchingCancellable
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenAccountDeletionBridge
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext

sealed interface WarrenDeleteAccountOutcome {
    /** The server holds nothing of the account, and its wallet left this device. */
    data object Deleted : WarrenDeleteAccountOutcome

    /** The server kept the account: nothing changed, on the server or on this device. */
    data object NotDeleted : WarrenDeleteAccountOutcome

    /**
     * The server deleted the account but its wallet is still on this device, for the reason
     * [logout] gives. A logout finishes the job.
     */
    data class DeletedWalletKept(val logout: WarrenLogoutOutcome) : WarrenDeleteAccountOutcome
}

/**
 * Deleting the account removes it from the server first, then logs this device out: a server that
 * kept the account leaves the wallet in place, so the user can still reach what they paid for, and
 * the logout takes the tunnel down before the wallet goes ([WarrenLogoutUseCase]).
 *
 * Once sent, the deletion runs to its end even if the caller leaves: the server may already have
 * deleted the account, and the wallet must not stay behind for it.
 */
class WarrenDeleteAccountUseCase(
    private val bridge: WarrenAccountDeletionBridge,
    private val wallet: WalletRepository,
    private val logOut: suspend () -> WarrenLogoutOutcome,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    suspend operator fun invoke(): WarrenDeleteAccountOutcome =
        withContext(NonCancellable) {
            if (!deletedOnServer()) return@withContext WarrenDeleteAccountOutcome.NotDeleted
            when (val logout = logOut()) {
                WarrenLogoutOutcome.LoggedOut -> WarrenDeleteAccountOutcome.Deleted
                else -> WarrenDeleteAccountOutcome.DeletedWalletKept(logout)
            }
        }

    private suspend fun deletedOnServer(): Boolean = runCatchingCancellable {
        withContext(io) {
            wallet.readMnemonic().use { it.useAsString(bridge::deleteAccount) }
        }
    }
        .onFailure { Logger.w { "account deletion: not sent (${it::class.simpleName})" } }
        .getOrDefault(false)
}

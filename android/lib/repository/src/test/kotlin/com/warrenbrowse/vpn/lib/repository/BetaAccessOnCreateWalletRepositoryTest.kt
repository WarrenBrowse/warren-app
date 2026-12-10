package com.warrenbrowse.vpn.lib.repository

import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.SensitiveOpAuthorizer
import com.warrenbrowse.vpn.lib.model.wallet.WalletAddress
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

@OptIn(ExperimentalCoroutinesApi::class)
class BetaAccessOnCreateWalletRepositoryTest {

    private val address = WalletAddress("wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB")
    private var pendingAtFetch: Boolean? = null

    private inner class FakeWallet : WalletRepository {
        private val flow = MutableStateFlow<WalletState>(WalletState.Absent)
        override val state: StateFlow<WalletState> = flow.asStateFlow()

        override suspend fun createWallet(authorizer: SensitiveOpAuthorizer?): Mnemonic {
            flow.value = WalletState.Ready(address)
            return Mnemonic(PHRASE)
        }

        override suspend fun importWallet(
            mnemonic: Mnemonic,
            authorizer: SensitiveOpAuthorizer?,
        ): WalletAddress {
            flow.value = WalletState.Ready(address)
            return address
        }

        override suspend fun unlock(authorizer: SensitiveOpAuthorizer, reason: String): Mnemonic =
            error("unused")

        override suspend fun readMnemonic(): Mnemonic = error("unused")

        override suspend fun erase() = error("unused")
    }

    private class FakeSubscriptions(
        private val redeem: suspend (String) -> WarrenVoucherOutcome = {
            WarrenVoucherOutcome.Success(EXPIRY)
        },
    ) : WarrenSubscriptionInvoker {
        val redeemed = mutableListOf<String>()
        var fetches = 0
        var onFetch: () -> Unit = {}

        override suspend fun fetch(): WarrenSubscriptionOutcome {
            fetches++
            onFetch()
            return WarrenSubscriptionOutcome.Success(EXPIRY)
        }

        override suspend fun redeemVoucher(voucher: String): WarrenVoucherOutcome {
            redeemed += voucher
            return redeem(voucher)
        }

        override fun startPurchasePoll(claim: PurchaseClaim, intervalMs: Long, deadlineMs: Long) =
            error("unused")
    }

    private fun repository(
        isBeta: Boolean,
        subscriptions: WarrenSubscriptionInvoker,
        scope: CoroutineScope,
    ) =
        BetaAccessOnCreateWalletRepository(
            delegate = FakeWallet(),
            productFlags = WarrenProductFlags(isBeta = isBeta),
            subscriptions = { subscriptions },
            scope = scope,
        )

    @Test
    fun a_wallet_created_on_beta_redeems_the_beta_voucher_and_refreshes_its_expiry() = runTest {
        val subscriptions = FakeSubscriptions()
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)

        wallet.createWallet()
        runCurrent()

        assertEquals(listOf(""), subscriptions.redeemed)
        assertEquals(1, subscriptions.fetches)
    }

    @Test
    fun a_wallet_created_on_prod_asks_for_nothing() = runTest {
        val subscriptions = FakeSubscriptions()
        val wallet = repository(isBeta = false, subscriptions, backgroundScope)

        wallet.createWallet()
        runCurrent()

        assertEquals(emptyList<String>(), subscriptions.redeemed)
        assertEquals(0, subscriptions.fetches)
    }

    @Test
    fun an_imported_phrase_on_beta_asks_for_nothing() = runTest {
        val subscriptions = FakeSubscriptions()
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)

        wallet.importWallet(Mnemonic(PHRASE))
        runCurrent()

        assertEquals(emptyList<String>(), subscriptions.redeemed)
    }

    @Test
    fun a_refused_grant_leaves_the_expiry_to_the_retry_surfaces() = runTest {
        val subscriptions =
            FakeSubscriptions(
                redeem = { WarrenVoucherOutcome.Failure(AccountRequestFailure.Engine) },
            )
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)

        wallet.createWallet()
        runCurrent()

        assertEquals(listOf(""), subscriptions.redeemed)
        assertEquals(0, subscriptions.fetches)
    }

    @Test
    fun a_grant_that_throws_does_not_fail_the_creation() = runTest {
        val subscriptions = FakeSubscriptions(redeem = { throw IllegalStateException("offline") })
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)

        val mnemonic = wallet.createWallet()
        runCurrent()

        assertNotNull(mnemonic)
        assertEquals(listOf(""), subscriptions.redeemed)
    }

    @Test
    fun a_beta_creation_is_pending_until_the_grant_has_published_its_expiry() = runTest {
        val answer = CompletableDeferred<WarrenVoucherOutcome>()
        val subscriptions = FakeSubscriptions(redeem = { answer.await() })
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)
        subscriptions.onFetch = { pendingAtFetch = wallet.grantPending.value }

        wallet.createWallet()
        assertTrue(wallet.grantPending.value, "pending from the moment the creation returns")
        runCurrent()
        assertTrue(wallet.grantPending.value, "still pending while the grant is unanswered")

        answer.complete(WarrenVoucherOutcome.Success(EXPIRY))
        runCurrent()

        assertEquals(true, pendingAtFetch, "the expiry is published before the gate may rise")
        assertFalse(wallet.grantPending.value)
    }

    @Test
    fun a_refused_grant_ends_the_pending_state() = runTest {
        val answer = CompletableDeferred<WarrenVoucherOutcome>()
        val wallet =
            repository(
                isBeta = true,
                FakeSubscriptions(redeem = { answer.await() }),
                backgroundScope,
            )

        wallet.createWallet()
        runCurrent()
        answer.complete(WarrenVoucherOutcome.Failure(AccountRequestFailure.Engine))
        runCurrent()

        assertFalse(wallet.grantPending.value)
    }

    @Test
    fun a_grant_that_never_answers_stops_being_pending_at_the_timeout() = runTest {
        val wallet =
            repository(
                isBeta = true,
                FakeSubscriptions(redeem = { awaitCancellation() }),
                backgroundScope,
            )

        wallet.createWallet()
        advanceTimeBy(BETA_GRANT_PENDING_TIMEOUT_MS - 1)
        assertTrue(wallet.grantPending.value)

        advanceTimeBy(2)
        assertFalse(wallet.grantPending.value)
    }

    @Test
    fun a_prod_creation_and_a_beta_import_are_never_pending() = runTest {
        val prod = repository(isBeta = false, FakeSubscriptions(), backgroundScope)
        val beta =
            repository(
                isBeta = true,
                FakeSubscriptions(redeem = { awaitCancellation() }),
                backgroundScope,
            )

        prod.createWallet()
        beta.importWallet(Mnemonic(PHRASE))
        runCurrent()

        assertFalse(prod.grantPending.value)
        assertFalse(beta.grantPending.value)
    }

    @Test
    fun the_creation_returns_without_waiting_for_the_grant() = runTest {
        val subscriptions = FakeSubscriptions(redeem = { awaitCancellation() })
        val wallet = repository(isBeta = true, subscriptions, backgroundScope)

        val mnemonic = withTimeout(CREATE_BUDGET_MS) { wallet.createWallet() }

        assertNotNull(mnemonic)
    }

    private companion object {
        const val EXPIRY = 1_900_000_000L
        const val CREATE_BUDGET_MS = 1_000L
        const val PHRASE =
            "abandon abandon abandon abandon abandon abandon " +
                "abandon abandon abandon abandon abandon abandon"
    }
}

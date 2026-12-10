package com.warrenbrowse.vpn.screen.outoftime

import app.cash.turbine.test
import com.warrenbrowse.vpn.lib.common.test.TestCoroutineRule
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.repository.AccountRequestFailure
import com.warrenbrowse.vpn.lib.repository.BETA_GRANT_PENDING_TIMEOUT_MS
import com.warrenbrowse.vpn.lib.repository.BetaAccessGrantState
import com.warrenbrowse.vpn.lib.repository.BetaAccessOnCreateWalletRepository
import com.warrenbrowse.vpn.lib.repository.NEVER_ACTIVATED_EXPIRY_UNIX_SECS
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenConnectedInfo
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenSubscriptionInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenSubscriptionOutcome
import com.warrenbrowse.vpn.lib.repository.WarrenTunnelStateProvider
import com.warrenbrowse.vpn.lib.repository.WarrenVoucherOutcome
import io.mockk.coEvery
import io.mockk.every
import io.mockk.mockk
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.ExtendWith

/**
 * The lapsed verdict the app shell collects instead of the expiry, the tunnel state and a clock of
 * its own.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@ExtendWith(TestCoroutineRule::class)
class OutOfTimeGateViewModelTest {

    private val expiry = MutableStateFlow(0L)
    private val connectedInfo =
        MutableStateFlow<WarrenConnectedInfo>(WarrenConnectedInfo.Disconnected)
    private var now = 1_000_000L

    private val noGrant =
        object : BetaAccessGrantState {
            override val grantPending = MutableStateFlow(false)
        }

    private fun viewModel(betaGrant: BetaAccessGrantState = noGrant): OutOfTimeGateViewModel {
        val settings = mockk<WarrenLocalSettingsRepository>()
        every { settings.cachedSubscriptionExpiry } returns expiry
        val tunnel = mockk<WarrenTunnelStateProvider>()
        every { tunnel.connectedInfo } returns connectedInfo
        return OutOfTimeGateViewModel(settings, tunnel, betaGrant, nowSecs = { now })
    }

    /** The real grant decorator over a created wallet, its redeem answering [redeem]. */
    private fun betaWallet(
        scope: CoroutineScope,
        redeem: suspend () -> WarrenVoucherOutcome,
    ): BetaAccessOnCreateWalletRepository {
        val delegate = mockk<WalletRepository>()
        coEvery { delegate.createWallet(any()) } returns Mnemonic(UNKNOWN_TO_BETA_PHRASE)
        val subscriptions = mockk<WarrenSubscriptionInvoker>()
        coEvery { subscriptions.redeemVoucher("") } coAnswers { redeem() }
        coEvery { subscriptions.fetch() } coAnswers
            {
                expiry.value = now + 86_400
                WarrenSubscriptionOutcome.Success(now + 86_400)
            }
        return BetaAccessOnCreateWalletRepository(
            delegate = delegate,
            productFlags = WarrenProductFlags(isBeta = true),
            subscriptions = { subscriptions },
            scope = scope,
        )
    }

    @Test
    fun `a 404 read while the beta grant is pending keeps the gate down until the grant is refused`() =
        runTest {
            val answer = CompletableDeferred<WarrenVoucherOutcome>()
            val wallet = betaWallet(backgroundScope) { answer.await() }
            val vm = viewModel(wallet)
            vm.lapsed.test {
                assertFalse(awaitItem())

                wallet.createWallet()
                // The first subscription read answers before the grant does.
                expiry.value = NEVER_ACTIVATED_EXPIRY_UNIX_SECS
                runCurrent()
                expectNoEvents()

                answer.complete(WarrenVoucherOutcome.Failure(AccountRequestFailure.Engine))

                assertTrue(awaitItem())
                cancelAndIgnoreRemainingEvents()
            }
        }

    @Test
    fun `a 404 read while the beta grant is pending raises the gate when the grant times out`() =
        runTest {
            val wallet = betaWallet(backgroundScope) { awaitCancellation() }
            val vm = viewModel(wallet)
            vm.lapsed.test {
                assertFalse(awaitItem())

                wallet.createWallet()
                expiry.value = NEVER_ACTIVATED_EXPIRY_UNIX_SECS
                advanceTimeBy(BETA_GRANT_PENDING_TIMEOUT_MS - 1)
                expectNoEvents()

                advanceTimeBy(2)

                assertTrue(awaitItem())
                cancelAndIgnoreRemainingEvents()
            }
        }

    @Test
    fun `a granted beta access never lets the gate rise over the 404 read`() = runTest {
        val wallet = betaWallet(backgroundScope) { WarrenVoucherOutcome.Success(now + 86_400) }
        val vm = viewModel(wallet)
        vm.lapsed.test {
            assertFalse(awaitItem())

            wallet.createWallet()
            expiry.value = NEVER_ACTIVATED_EXPIRY_UNIX_SECS
            advanceTimeBy(BETA_GRANT_PENDING_TIMEOUT_MS * 2)

            expectNoEvents()
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `a subscription still running is not lapsed`() = runTest {
        expiry.value = now + 3_600
        viewModel().lapsed.test {
            assertFalse(awaitItem())
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `the exit refusing the account lapses the verdict without an expiry`() = runTest {
        val vm = viewModel()
        vm.lapsed.test {
            assertFalse(awaitItem(), "an unknown expiry alone is not a lockout")

            connectedInfo.value = WarrenConnectedInfo.Failed("subscription expired", expired = true)

            assertTrue(awaitItem())
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `a tunnel transition that changes nothing about the account emits nothing`() = runTest {
        // The whole point of the view model: the shell must not recompose on
        // every Connecting / Connected / Disconnecting edge.
        expiry.value = now + 3_600
        viewModel().lapsed.test {
            assertFalse(awaitItem())

            connectedInfo.value = WarrenConnectedInfo.Connecting()
            connectedInfo.value =
                WarrenConnectedInfo.Connected("exit.example:443", null, true, false, null)
            connectedInfo.value = WarrenConnectedInfo.Disconnected

            expectNoEvents()
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `the verdict flips on the expiry boundary while the app is open`() = runTest {
        expiry.value = now + 30
        val vm = viewModel()
        vm.lapsed.test {
            assertFalse(awaitItem())

            // The clock passes the boundary; the re-evaluation is armed on it.
            now += 30
            advanceTimeBy(30_001)

            assertTrue(awaitItem())
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `credit landing clears the verdict at once`() = runTest {
        expiry.value = now - 60
        viewModel().lapsed.test {
            assertTrue(awaitItem())

            expiry.value = now + 3_600

            assertFalse(awaitItem())
            cancelAndIgnoreRemainingEvents()
        }
    }

    @Test
    fun `the re-evaluation lands on the boundary when it is near and on the tick otherwise`() {
        assertEquals(30L, reevaluationDelaySecs(expiryUnixSecs = now + 30, nowSecs = now))
        assertEquals(OUT_OF_TIME_TICK_SECS, reevaluationDelaySecs(now + 3_600, now))
        assertEquals(OUT_OF_TIME_TICK_SECS, reevaluationDelaySecs(now - 5, now))
        assertEquals(OUT_OF_TIME_TICK_SECS, reevaluationDelaySecs(0L, now))
    }

    private companion object {
        const val UNKNOWN_TO_BETA_PHRASE = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong"
    }
}

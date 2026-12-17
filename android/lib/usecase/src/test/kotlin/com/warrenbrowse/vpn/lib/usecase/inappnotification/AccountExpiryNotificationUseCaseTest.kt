package com.warrenbrowse.vpn.lib.usecase.inappnotification

import app.cash.turbine.test
import com.warrenbrowse.vpn.lib.common.test.TestCoroutineRule
import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.model.StatusLevel
import com.warrenbrowse.vpn.lib.model.VersionInfo
import com.warrenbrowse.vpn.lib.repository.BetaAccessGrantState
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import io.mockk.every
import io.mockk.mockk
import io.mockk.unmockkAll
import kotlin.test.assertEquals
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertNull
import org.junit.jupiter.api.extension.ExtendWith

private const val DAY_SECS = 86_400L
private const val NOW = 1_800_000_000L

// What the subscription read caches for a wallet the API does not know yet.
private const val NEVER_ACTIVATED = 1L

@ExtendWith(TestCoroutineRule::class)
class AccountExpiryNotificationUseCaseTest {

    private val expiry = MutableStateFlow(0L)
    private val grantPending = MutableStateFlow(false)
    private val localSettings: WarrenLocalSettingsRepository = mockk()
    private val betaGrant =
        object : BetaAccessGrantState {
            override val grantPending: StateFlow<Boolean> =
                this@AccountExpiryNotificationUseCaseTest.grantPending
        }

    private fun useCase(offersPurchase: Boolean = false): AccountExpiryNotificationUseCase {
        every { localSettings.cachedSubscriptionExpiry } returns expiry
        return AccountExpiryNotificationUseCase(
            localSettings,
            betaGrant,
            offersPurchase = offersPurchase,
            now = { NOW },
        )
    }

    @AfterEach
    fun teardown() {
        unmockkAll()
    }

    @Test
    fun `an unknown expiry raises nothing`() = runTest {
        expiry.value = 0L

        useCase()().test { assertNull(awaitItem()) }
    }

    @Test
    fun `an expiry beyond the warning window raises nothing`() = runTest {
        expiry.value = NOW + 10 * DAY_SECS

        useCase()().test { assertNull(awaitItem()) }
    }

    @Test
    fun `an expiry inside the warning window raises a yellow warning with the days left`() =
        runTest {
            expiry.value = NOW + 2 * DAY_SECS

            useCase()().test {
                val notification = awaitItem()
                assertEquals(InAppNotification.CloseToExpiry(daysLeft = 2), notification)
                assertEquals(StatusLevel.Warning, notification?.statusLevel)
            }
        }

    @Test
    fun `a partial day is rounded up so the last hours still read as one day`() = runTest {
        expiry.value = NOW + DAY_SECS / 2

        useCase()().test {
            assertEquals(InAppNotification.CloseToExpiry(daysLeft = 1), awaitItem())
        }
    }

    @Test
    fun `an expiry already past raises the error tier with no days left`() = runTest {
        expiry.value = NOW - DAY_SECS

        useCase()().test {
            val notification = awaitItem()
            assertEquals(InAppNotification.CloseToExpiry(daysLeft = 0), notification)
            assertEquals(StatusLevel.Error, notification?.statusLevel)
        }
    }

    @Test
    fun `the banner ranks below the unsupported version banner`() {
        val versionInfo = VersionInfo(currentVersion = "1.0", isSupported = false)
        assertEquals(
            true,
            InAppNotification.CloseToExpiry(daysLeft = 1).priority <
                InAppNotification.UnsupportedVersion(versionInfo).priority,
        )
    }

    @Test
    fun `a 404 read while the beta grant is pending raises nothing until the grant ends`() =
        runTest {
            grantPending.value = true
            expiry.value = NEVER_ACTIVATED

            useCase()().test {
                assertNull(awaitItem())
                grantPending.value = false
                assertEquals(InAppNotification.CloseToExpiry(daysLeft = 0), awaitItem())
            }
        }

    @Test
    fun `a granted access read while the grant is still pending raises nothing`() = runTest {
        grantPending.value = true
        expiry.value = NEVER_ACTIVATED

        useCase()().test {
            assertNull(awaitItem())
            expiry.value = NOW + 22 * DAY_SECS
            grantPending.value = false
            expectNoEvents()
        }
    }

    @Test
    fun `a pending grant never hides the days left of a live subscription`() = runTest {
        grantPending.value = true
        expiry.value = NOW + 2 * DAY_SECS

        useCase()().test {
            assertEquals(InAppNotification.CloseToExpiry(daysLeft = 2), awaitItem())
        }
    }

    @Test
    fun `a build that sells in the app lets its notice ask to buy more credit`() = runTest {
        expiry.value = NOW + 2 * DAY_SECS

        useCase(offersPurchase = true)().test {
            assertEquals(
                InAppNotification.CloseToExpiry(daysLeft = 2, offersPurchase = true),
                awaitItem(),
            )
        }
    }

    @Test
    fun `the store build's notice never asks to buy`() = runTest {
        expiry.value = NOW - DAY_SECS

        useCase(offersPurchase = false)().test {
            assertEquals(
                InAppNotification.CloseToExpiry(daysLeft = 0, offersPurchase = false),
                awaitItem(),
            )
        }
    }

    @Test
    fun `a beta build's pending grant holds its notice back whatever the build sells`() = runTest {
        // The beta flavor keeps offersPurchase on, so the hold must not depend on it.
        grantPending.value = true
        expiry.value = NEVER_ACTIVATED

        useCase(offersPurchase = true)().test { assertNull(awaitItem()) }
    }

    @Test
    fun `crossing into the window raises the banner without a restart`() = runTest {
        expiry.value = NOW + 10 * DAY_SECS

        useCase()().test {
            assertNull(awaitItem())
            expiry.value = NOW + DAY_SECS
            assertEquals(InAppNotification.CloseToExpiry(daysLeft = 1), awaitItem())
        }
    }
}

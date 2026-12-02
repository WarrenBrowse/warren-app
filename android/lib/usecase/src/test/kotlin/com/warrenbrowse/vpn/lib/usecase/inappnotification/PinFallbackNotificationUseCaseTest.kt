package com.warrenbrowse.vpn.lib.usecase.inappnotification

import app.cash.turbine.test
import com.warrenbrowse.vpn.lib.common.test.TestCoroutineRule
import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.model.TunnelState
import com.warrenbrowse.vpn.lib.repository.ConnectionProxy
import com.warrenbrowse.vpn.lib.repository.WarrenPinFallbackProvider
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

@ExtendWith(TestCoroutineRule::class)
class PinFallbackNotificationUseCaseTest {

    private val active = MutableStateFlow(false)
    private val tunnelState = MutableStateFlow<TunnelState>(TunnelState.Disconnected())
    private val connectionProxy: ConnectionProxy = mockk()

    private val provider =
        object : WarrenPinFallbackProvider {
            override val pinFallbackActive: StateFlow<Boolean>
                get() = this@PinFallbackNotificationUseCaseTest.active
        }

    private fun useCase(): PinFallbackNotificationUseCase {
        every { connectionProxy.tunnelState } returns tunnelState
        return PinFallbackNotificationUseCase(provider, connectionProxy)
    }

    private fun connected() =
        TunnelState.Connected(endpoint = mockk(), location = null, featureIndicators = emptyList())

    @AfterEach
    fun teardown() {
        unmockkAll()
    }

    @Test
    fun `a session on its pinned location raises nothing`() = runTest {
        tunnelState.value = connected()

        useCase()().test { assertNull(awaitItem()) }
    }

    @Test
    fun `a session outside its withdrawn location says the location is under maintenance`() =
        runTest {
            tunnelState.value = connected()
            active.value = true

            useCase()().test { assertEquals(InAppNotification.PinFallback, awaitItem()) }
        }

    @Test
    fun `no notice while no tunnel carries traffic`() = runTest {
        active.value = true

        useCase()().test { assertNull(awaitItem()) }
    }
}

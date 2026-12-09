package com.warrenbrowse.vpn.lib.usecase

import arrow.core.left
import com.warrenbrowse.vpn.lib.model.DeviceRegistryError
import com.warrenbrowse.vpn.lib.model.DeviceState
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.SensitiveOpAuthorizer
import com.warrenbrowse.vpn.lib.model.wallet.WalletAddress
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.repository.DeviceRepository
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenDeviceBridge
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

@OptIn(ExperimentalCoroutinesApi::class)
class DeviceRevocationUseCaseTest {

    private val events = mutableListOf<String>()

    private val bridge =
        object : WarrenDeviceBridge {
            var revoked = false
            var verified = true

            override fun listDevices(mnemonic: String) = error("not called")

            override fun renameDevice(mnemonic: String, deviceId: String, name: String) =
                error("not called")

            var revokeAnswer = """{"ok":true,"this_device":true}"""

            override fun revokeDevice(mnemonic: String, deviceId: String): String {
                events += "revoke $deviceId"
                if (revokeAnswer.contains("\"ok\":true")) revoked = true
                return revokeAnswer
            }

            override fun deviceRevoked() = revoked

            /** The wallets the API answered `account_closed` for, by address. */
            val closed = mutableSetOf<String>()

            override fun accountClosed(walletAddress: String) = walletAddress in closed

            override fun deviceRevocationVerified() = revoked && verified

            override fun forgetDeviceRevocation() {
                revoked = false
            }
        }

    private val wallet =
        object : WalletRepository {
            val flow =
                MutableStateFlow<WalletState>(
                    WalletState.Locked(
                        WalletAddress("wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB")
                    )
                )
            override val state: StateFlow<WalletState> = flow

            override suspend fun createWallet(authorizer: SensitiveOpAuthorizer?): Mnemonic =
                error("unused")

            override suspend fun importWallet(
                mnemonic: Mnemonic,
                authorizer: SensitiveOpAuthorizer?,
            ) = error("unused")

            override suspend fun unlock(
                authorizer: SensitiveOpAuthorizer,
                reason: String,
            ): Mnemonic = error("unused")

            override suspend fun readMnemonic(): Mnemonic =
                Mnemonic(
                    "abandon abandon abandon abandon abandon abandon " +
                        "abandon abandon abandon abandon abandon about"
                )

            override suspend fun erase() = error("unused")
        }

    private val devices = DeviceRepository(bridge, wallet, Dispatchers.Unconfined)

    private var logoutOutcome: WarrenLogoutOutcome = WarrenLogoutOutcome.LoggedOut

    private val useCase =
        DeviceRevocationUseCase(devices, wallet) {
            events += "logout while ${devices.deviceState.value}"
            logoutOutcome
        }

    @Test
    fun `a revocation logs the wallet out before the revoked screen shows`() = runTest {
        bridge.revoked = true

        useCase.takeInRevocation()

        assertEquals(listOf("logout while null"), events)
        assertEquals(DeviceState.Revoked, devices.deviceState.value)
    }

    @Test
    fun `an account the API closed is logged out and the login screen says it moved`() = runTest {
        bridge.closed += ADDRESS

        useCase.takeInRevocation()

        assertEquals(listOf("logout while null"), events)
        assertTrue(devices.accountClosed.value, "the login screen says account_closed")
        assertNull(devices.deviceState.value, "the login screen, not the revoked one")

        wallet.flow.value = WalletState.Absent
        useCase.takeInRevocation()
        assertEquals(1, events.size, "a wallet already gone is not logged out again")
        assertTrue(devices.accountClosed.value, "the notice stays until a sign-in")

        wallet.flow.value = WalletState.Locked(WalletAddress(OTHER_ADDRESS))
        useCase.takeInRevocation()
        assertTrue(!devices.accountClosed.value, "a sign-in with the new phrase clears it")
        assertEquals(1, events.size, "the new wallet stays")
    }

    @Test
    fun `an account the API closed whose logout did not complete is tried again`() = runTest {
        bridge.closed += ADDRESS
        logoutOutcome = WarrenLogoutOutcome.TunnelStillUp

        useCase.takeInRevocation()
        assertTrue(!devices.accountClosed.value)

        logoutOutcome = WarrenLogoutOutcome.LoggedOut
        useCase.takeInRevocation()
        assertEquals(2, events.size)
        assertTrue(devices.accountClosed.value)
    }

    @Test
    fun `a revocation the account did not sign keeps the wallet and says so`() = runTest {
        bridge.revoked = true
        bridge.verified = false

        useCase.takeInRevocation()

        assertEquals(emptyList<String>(), events, "the wallet must not be logged out")
        assertNull(devices.deviceState.value, "no revoked screen")
        assertTrue(devices.revocationUnconfirmed.value)
        assertTrue(!bridge.revoked, "the native flag is taken in once")

        wallet.flow.value = WalletState.Absent
        useCase.takeInRevocation()
        assertTrue(!devices.revocationUnconfirmed.value, "the banner leaves with the wallet")
    }

    @Test
    fun `a logout that did not complete is tried again on the next look`() = runTest {
        bridge.revoked = true
        logoutOutcome = WarrenLogoutOutcome.TunnelStillUp

        useCase.takeInRevocation()

        assertNull(devices.deviceState.value)
        assertTrue(bridge.revoked, "the revocation must stay pending")

        logoutOutcome = WarrenLogoutOutcome.LoggedOut
        useCase.takeInRevocation()

        assertEquals(2, events.size)
        assertEquals(DeviceState.Revoked, devices.deviceState.value)
    }

    @Test
    fun `a revocation learned once the wallet left is dropped without a screen`() = runTest {
        bridge.revoked = true
        wallet.flow.value = WalletState.Absent

        useCase.takeInRevocation()

        assertEquals(emptyList<String>(), events)
        assertNull(devices.deviceState.value)
        assertTrue(!bridge.revoked)
    }

    @Test
    fun `a device still registered is left alone`() = runTest {
        useCase.takeInRevocation()

        assertEquals(emptyList<String>(), events)
        assertNull(devices.deviceState.value)
    }

    @Test
    fun `a revocation is taken in on the tunnel's wake without waiting for the period`() =
        runTest {
            val wakes = MutableSharedFlow<Any?>()
            val watching = launch { useCase.watch(wakes) }
            runCurrent()

            // The native side ended the session on the revocation: the tunnel
            // state moves, which is the wake.
            bridge.revoked = true
            advanceTimeBy(1.seconds)
            wakes.emit(Unit)
            runCurrent()

            assertEquals(DeviceState.Revoked, devices.deviceState.value)
            watching.cancel()
        }

    @Test
    fun `a revocation learned with no tunnel is taken in within the period`() = runTest {
        val watching = launch { useCase.watch(MutableSharedFlow()) }
        runCurrent()

        bridge.revoked = true
        advanceTimeBy(DeviceRevocationUseCase.PERIOD - 1.seconds)
        assertNull(devices.deviceState.value)
        advanceTimeBy(2.seconds)

        assertEquals(DeviceState.Revoked, devices.deviceState.value)
        watching.cancel()
    }

    @Test
    fun `logging this device out revokes it, logs the wallet out, and shows no revoked screen`() =
        runTest {
            useCase.logOutThisDevice("dev1")

            assertEquals(listOf("revoke dev1", "logout while null"), events)
            assertNull(devices.deviceState.value)

            // The watcher looking right after finds nothing to act on.
            useCase.takeInRevocation()
            assertEquals(2, events.size)
        }

    @Test
    fun `a revocation the registry refused leaves the wallet in place`() = runTest {
        bridge.revokeAnswer = """{"ok":false,"error":"unavailable"}"""

        val result = useCase.logOutThisDevice("dev1")

        assertEquals(DeviceRegistryError.Unavailable.left(), result)
        assertEquals(listOf("revoke dev1"), events)
    }

    private companion object {
        const val ADDRESS = "wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB"
        const val OTHER_ADDRESS = "wb5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQ"
    }
}

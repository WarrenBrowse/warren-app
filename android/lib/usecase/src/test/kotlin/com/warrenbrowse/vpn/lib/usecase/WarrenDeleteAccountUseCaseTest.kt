package com.warrenbrowse.vpn.lib.usecase

import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.SensitiveOpAuthorizer
import com.warrenbrowse.vpn.lib.model.wallet.WalletAddress
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenAccountDeletionBridge
import java.io.IOException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Test

@OptIn(ExperimentalCoroutinesApi::class)
class WarrenDeleteAccountUseCaseTest {

    private val events = mutableListOf<String>()
    private val scope = TestScope(StandardTestDispatcher())

    private var serverDeletes = true
    private var nativeFailure: Exception? = null
    private var whileTheServerAnswers: () -> Unit = {}

    private val bridge = WarrenAccountDeletionBridge { mnemonic ->
        nativeFailure?.let { throw it }
        events += if (mnemonic == PHRASE) "delete" else "delete with another phrase"
        whileTheServerAnswers()
        serverDeletes
    }

    private var readFailure: Exception? = null
    private val handedOut = mutableListOf<Mnemonic>()

    private val wallet =
        object : WalletRepository {
            override val state: StateFlow<WalletState> =
                MutableStateFlow(
                    WalletState.Locked(
                        WalletAddress("wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB"),
                    ),
                )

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

            override suspend fun readMnemonic(): Mnemonic {
                readFailure?.let { throw it }
                return Mnemonic(PHRASE).also { handedOut += it }
            }

            override suspend fun erase() = error("the logout erases, never this use case")
        }

    private var logoutOutcome: WarrenLogoutOutcome = WarrenLogoutOutcome.LoggedOut

    private fun useCase() =
        WarrenDeleteAccountUseCase(
            bridge = bridge,
            wallet = wallet,
            logOut = {
                events += "logout"
                logoutOutcome
            },
            io = StandardTestDispatcher(scope.testScheduler),
        )

    @Test
    fun `an account the server deleted leaves the device with its wallet`() = scope.runTest {
        assertEquals(WarrenDeleteAccountOutcome.Deleted, useCase()())

        assertEquals(listOf("delete", "logout"), events)
    }

    @Test
    fun `an account the server kept stays on the device`() = scope.runTest {
        serverDeletes = false

        assertEquals(WarrenDeleteAccountOutcome.NotDeleted, useCase()())

        assertEquals(listOf("delete"), events)
    }

    @Test
    fun `a wallet that cannot be read sends nothing and keeps the account`() = scope.runTest {
        readFailure = IOException("keystore")

        assertEquals(WarrenDeleteAccountOutcome.NotDeleted, useCase()())

        assertEquals(emptyList<String>(), events)
    }

    @Test
    fun `a native call that throws keeps the account`() = scope.runTest {
        nativeFailure = IllegalStateException("runtime not ready")

        assertEquals(WarrenDeleteAccountOutcome.NotDeleted, useCase()())

        assertEquals(emptyList<String>(), events)
    }

    @Test
    fun `a deleted account whose logout did not finish says the wallet stayed`() = scope.runTest {
        logoutOutcome = WarrenLogoutOutcome.TunnelStillUp

        assertEquals(
            WarrenDeleteAccountOutcome.DeletedWalletKept(WarrenLogoutOutcome.TunnelStillUp),
            useCase()(),
        )
    }

    @Test
    fun `a deletion the screen stopped waiting for still logs the device out`() = scope.runTest {
        // The user leaves the account screen while the server deletes: the account is gone
        // either way, so the wallet must not stay behind for it.
        lateinit var deletion: Job
        whileTheServerAnswers = { deletion.cancel() }

        deletion = launch { useCase()() }
        advanceUntilIdle()

        assertEquals(listOf("delete", "logout"), events)
    }

    @Test
    fun `the phrase is wiped once the server answered`() = scope.runTest {
        useCase()()

        assertEquals(1, handedOut.size)
        assertThrows(IllegalStateException::class.java) { handedOut.single().phrase }
    }

    companion object {
        private const val PHRASE =
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon " +
                "abandon about"
    }
}

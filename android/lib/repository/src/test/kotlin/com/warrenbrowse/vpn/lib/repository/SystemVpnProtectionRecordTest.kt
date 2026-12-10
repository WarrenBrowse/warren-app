package com.warrenbrowse.vpn.lib.repository

import androidx.datastore.core.DataStore
import com.warrenbrowse.vpn.lib.model.BuildVersion
import com.warrenbrowse.vpn.repository.UserPreferences
import java.time.Instant
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

/** A DataStore held in memory: the file is the system boundary. */
private class InMemoryPreferences : DataStore<UserPreferences> {
    private val state = MutableStateFlow(UserPreferences.getDefaultInstance())
    override val data: Flow<UserPreferences> = state

    override suspend fun updateData(
        transform: suspend (t: UserPreferences) -> UserPreferences,
    ): UserPreferences = transform(state.value).also { state.value = it }
}

/**
 * The problem report reads how the OS ran the tunnel from what the service recorded: Android 17
 * refuses an app the `always_on_vpn_*` secure settings it used to read.
 */
class SystemVpnProtectionRecordTest {
    private val repository =
        UserPreferencesRepository(InMemoryPreferences(), BuildVersion("1.0", 1))

    @Test
    fun `nothing recorded yet reads as no record`() = runTest {
        assertNull(repository.recordedSystemVpnProtection())
    }

    @Test
    fun `a record keeps both values and when the service read them`() = runTest {
        val at = Instant.parse("2026-12-09T08:15:30.250Z")

        repository.recordSystemVpnProtection(alwaysOnVpn = true, lockdown = false, recordedAt = at)

        assertEquals(
            RecordedVpnProtection(alwaysOnVpn = true, lockdown = false, recordedAt = at),
            repository.recordedSystemVpnProtection(),
        )
    }
}

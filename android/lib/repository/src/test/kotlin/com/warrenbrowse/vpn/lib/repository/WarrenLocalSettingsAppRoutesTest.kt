package com.warrenbrowse.vpn.lib.repository

import android.content.Context
import android.content.SharedPreferences
import com.warrenbrowse.vpn.lib.model.AppExit
import com.warrenbrowse.vpn.lib.model.SplitTunnelMode
import io.mockk.every
import io.mockk.mockk
import io.mockk.verify
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.Test

/** The per-app settings: the split tunnelling mode, its app lists and locks, and app countries. */
class WarrenLocalSettingsAppRoutesTest {

    private val mockContext: Context = mockk()
    private val mockAppContext: Context = mockk()
    private val mockPrefs: SharedPreferences = mockk(relaxed = true)
    private val mockEditor: SharedPreferences.Editor = mockk(relaxed = true)

    @BeforeEach
    fun setUp() {
        every { mockContext.applicationContext } returns mockAppContext
        every { mockAppContext.getSharedPreferences(any(), any()) } returns mockPrefs
        every { mockPrefs.edit() } returns mockEditor
        every { mockEditor.putBoolean(any(), any()) } returns mockEditor
        every { mockEditor.putString(any(), any()) } returns mockEditor
        every { mockEditor.putInt(any(), any()) } returns mockEditor
        every { mockEditor.remove(any()) } returns mockEditor
        every { mockPrefs.getString(any(), any()) } returns null
    }

    @Test
    fun `an install that had split tunnelling on migrates to the exclude mode`() {
        every { mockPrefs.getBoolean("split_tunneling_enabled", false) } returns true
        every { mockPrefs.getStringSet("split_tunneling_excluded_apps", any()) } returns
            mutableSetOf("org.chat")

        val repo = WarrenLocalSettingsRepository(mockContext)

        assertEquals(SplitTunnelMode.Exclude, repo.splitMode.value)
        assertEquals(setOf("org.chat"), repo.excludedApps.value)
        verify { mockEditor.putString("split_tunneling_mode", "exclude") }
    }

    @Test
    fun `an install that had split tunnelling off migrates to the off mode`() {
        every { mockPrefs.getBoolean("split_tunneling_enabled", false) } returns false

        val repo = WarrenLocalSettingsRepository(mockContext)

        assertEquals(SplitTunnelMode.Off, repo.splitMode.value)
        verify { mockEditor.putString("split_tunneling_mode", "off") }
    }

    @Test
    fun `a stored split mode wins over the legacy switch`() {
        every { mockPrefs.getBoolean("split_tunneling_enabled", false) } returns true
        every { mockPrefs.getString("split_tunneling_mode", null) } returns "include_only"

        val repo = WarrenLocalSettingsRepository(mockContext)

        assertEquals(SplitTunnelMode.IncludeOnly, repo.splitMode.value)
        verify(exactly = 0) { mockEditor.putString("split_tunneling_mode", any()) }
    }

    @Test
    fun `an unreadable stored split mode reads back as off`() {
        every { mockPrefs.getBoolean("split_tunneling_enabled", false) } returns true
        every { mockPrefs.getString("split_tunneling_mode", null) } returns "sideways"

        val repo = WarrenLocalSettingsRepository(mockContext)

        assertEquals(SplitTunnelMode.Off, repo.splitMode.value)
    }

    @Test
    fun `switching the split mode keeps both app lists`() {
        every { mockPrefs.getString("split_tunneling_mode", null) } returns "exclude"
        every { mockPrefs.getStringSet("split_tunneling_excluded_apps", any()) } returns
            mutableSetOf("org.chat")
        every { mockPrefs.getStringSet("split_tunneling_included_apps", any()) } returns
            mutableSetOf("org.bank")
        val repo = WarrenLocalSettingsRepository(mockContext)

        repo.setSplitMode(SplitTunnelMode.IncludeOnly)

        assertEquals(SplitTunnelMode.IncludeOnly, repo.splitMode.value)
        assertEquals(setOf("org.chat"), repo.excludedApps.value)
        assertEquals(setOf("org.bank"), repo.includedApps.value)
        verify { mockEditor.putString("split_tunneling_mode", "include_only") }
        verify(exactly = 0) { mockEditor.putStringSet(any(), any()) }
    }

    @Test
    fun `included apps are added and removed through to disk`() {
        every { mockPrefs.getStringSet(any(), any()) } answers
            {
                secondArg<Set<String>?>()?.toMutableSet()
            }
        every { mockEditor.putStringSet(any(), any()) } returns mockEditor
        val repo = WarrenLocalSettingsRepository(mockContext)

        repo.addIncludedApp("org.bank")
        repo.addIncludedApp("org.browser")
        repo.removeIncludedApp("org.bank")

        assertEquals(setOf("org.browser"), repo.includedApps.value)
        verify { mockEditor.putStringSet("split_tunneling_included_apps", setOf("org.browser")) }
        assertEquals(emptySet<String>(), repo.excludedApps.value)
    }

    @Test
    fun `locking an app writes the lock and drops its exclusion, unlocking keeps it dropped`() {
        every { mockPrefs.getStringSet(any(), any()) } answers
            {
                secondArg<Set<String>?>()?.toMutableSet()
            }
        every { mockEditor.putStringSet(any(), any()) } returns mockEditor
        val repo = WarrenLocalSettingsRepository(mockContext)
        repo.addExcludedApp("org.bank")

        repo.lockApp("org.bank")
        assertEquals(setOf("org.bank"), repo.lockedApps.value)
        assertEquals(emptySet<String>(), repo.excludedApps.value)

        repo.unlockApp("org.bank")
        assertEquals(emptySet<String>(), repo.lockedApps.value)
        assertEquals(emptySet<String>(), repo.excludedApps.value)
        verify { mockEditor.putStringSet("split_tunneling_locked_apps", setOf("org.bank")) }
    }

    @Test
    fun `app countries seed from disk and skip an unreadable entry`() {
        every { mockPrefs.getBoolean("app_exits_enabled", false) } returns true
        every { mockPrefs.getStringSet("app_exits", any()) } returns
            mutableSetOf("org.browser\tse\t", "org.chat\tde\tBerlin", "org.bad\tswe\t", "junk")

        val repo = WarrenLocalSettingsRepository(mockContext)

        assertTrue(repo.appExitsEnabled.value)
        assertEquals(
            mapOf("org.browser" to AppExit("se"), "org.chat" to AppExit("de", "Berlin")),
            repo.appExits.value,
        )
    }

    @Test
    fun `choosing and removing an app country persists the whole map`() {
        every { mockEditor.putStringSet(any(), any()) } returns mockEditor
        val repo = WarrenLocalSettingsRepository(mockContext)

        repo.setAppExit("org.browser", AppExit("fi", "Helsinki"))
        repo.setAppExit("org.chat", AppExit("se"))
        repo.clearAppExit("org.browser")
        repo.setAppExitsEnabled(true)

        assertEquals(mapOf("org.chat" to AppExit("se")), repo.appExits.value)
        assertTrue(repo.appExitsEnabled.value)
        verify { mockEditor.putStringSet("app_exits", setOf("org.chat\tse\t")) }
        verify { mockEditor.putBoolean("app_exits_enabled", true) }
    }
}

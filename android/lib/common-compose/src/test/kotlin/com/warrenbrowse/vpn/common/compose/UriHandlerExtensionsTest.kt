package com.warrenbrowse.vpn.common.compose

import androidx.compose.ui.platform.UriHandler
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test

class UriHandlerExtensionsTest {

    private fun refusingWith(error: Exception) =
        object : UriHandler {
            override fun openUri(uri: String) = throw error
        }

    @Test
    fun `a link no app can open is reported instead of crashing the app`() {
        val result = refusingWith(IllegalArgumentException("no activity")).safeOpenUri(LINK)

        assertTrue(result.isLeft())
    }

    @Test
    fun `a link the platform refuses to open is reported instead of crashing the app`() {
        // Some Android 9 to 11 builds throw SecurityException when they refuse
        // to start the activity for a link.
        val result = refusingWith(SecurityException("refused")).safeOpenUri(LINK)

        assertTrue(result.isLeft())
    }

    @Test
    fun `a link no app can open falls back to the second one`() {
        val opened = mutableListOf<String>()
        val webOnly =
            object : UriHandler {
                override fun openUri(uri: String) {
                    require(uri.startsWith("https://")) { "no activity" }
                    opened += uri
                }
            }

        val result = webOnly.safeOpenUri(STORE_LINK, fallbackUri = LINK)

        assertTrue(result.isRight())
        assertEquals(listOf(LINK), opened)
    }

    @Test
    fun `the fallback stays closed once the first link opened`() {
        val opened = mutableListOf<String>()
        val anything =
            object : UriHandler {
                override fun openUri(uri: String) {
                    opened += uri
                }
            }

        anything.safeOpenUri(STORE_LINK, fallbackUri = LINK)

        assertEquals(listOf(STORE_LINK), opened)
    }

    private companion object {
        const val LINK = "https://beta.warren.ro/faq"
        const val STORE_LINK = "market://details?id=com.warrenbrowse.vpn"
    }
}

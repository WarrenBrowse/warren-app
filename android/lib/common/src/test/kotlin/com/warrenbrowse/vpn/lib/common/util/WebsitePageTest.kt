package com.warrenbrowse.vpn.lib.common.util

import kotlin.test.assertEquals
import org.junit.jupiter.api.Test

class WebsitePageTest {

    @Test
    fun `the Play build links no page that leads to a purchase`() {
        val unlinked = WebsitePage.entries.filterNot { it.linkedOn(isPlayBuild = true) }

        assertEquals(listOf(WebsitePage.FAQ, WebsitePage.REFUND_POLICY), unlinked)
    }

    @Test
    fun `a sideloaded build links every page`() {
        val unlinked = WebsitePage.entries.filterNot { it.linkedOn(isPlayBuild = false) }

        assertEquals(emptyList(), unlinked)
    }
}

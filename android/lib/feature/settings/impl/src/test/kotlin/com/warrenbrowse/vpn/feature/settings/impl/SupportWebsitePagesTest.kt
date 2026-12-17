package com.warrenbrowse.vpn.feature.settings.impl

import com.warrenbrowse.vpn.lib.common.util.WebsitePage
import kotlin.test.assertEquals
import org.junit.jupiter.api.Test

class SupportWebsitePagesTest {

    @Test
    fun `the Play build's support block links only the terms and the privacy policy`() {
        assertEquals(
            listOf(WebsitePage.TERMS_OF_USE, WebsitePage.PRIVACY_POLICY),
            supportWebsitePages(isPlayBuild = true),
        )
    }

    @Test
    fun `a sideloaded build's support block keeps the desktop order`() {
        assertEquals(
            listOf(
                WebsitePage.FAQ,
                WebsitePage.TERMS_OF_USE,
                WebsitePage.REFUND_POLICY,
                WebsitePage.PRIVACY_POLICY,
            ),
            supportWebsitePages(isPlayBuild = false),
        )
    }
}

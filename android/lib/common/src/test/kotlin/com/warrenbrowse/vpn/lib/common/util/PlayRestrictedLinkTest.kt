package com.warrenbrowse.vpn.lib.common.util

import kotlin.test.assertEquals
import org.junit.jupiter.api.Test

class PlayRestrictedLinkTest {

    @Test
    fun `a checkout, a sales page or a download is restricted on the Play build`() {
        val missed = RESTRICTED.filterNot(::isPlayRestrictedLink)

        assertEquals(emptyList(), missed)
    }

    @Test
    fun `any other destination stays open`() {
        val refused = OPEN.filter(::isPlayRestrictedLink)

        assertEquals(emptyList(), refused)
    }

    private companion object {
        val RESTRICTED =
            listOf(
                "https://checkout.warrenbrowse.com/?wpid=abc",
                "https://checkout.beta.warrenbrowse.com/",
                "https://warren.ro/tarif",
                "https://warren.ro/en/pricing",
                "https://WARREN.ro/ro/preturi/",
                "https://warren.ro/#pricing",
                "https://warren.ro/en/terms-of-sale",
                "https://warren.ro/fr/remboursement/demande",
                "https://warren.ro/en/withdrawal",
                "https://warren.ro/telecharger",
                "https://beta.warren.ro/en/download",
                "https://example.org/files/warren.apk",
                "not a link at all",
            )
        val OPEN =
            listOf(
                "https://warren.ro/blog/production-is-open",
                "https://warren.ro/en/privacy#section-8",
                "https://warren.ro/en/terms",
                "https://forum.warrenbrowse.com/t/launch/12",
                "https://warren.ro/en/pricing-history-of-the-beta",
            )
    }
}

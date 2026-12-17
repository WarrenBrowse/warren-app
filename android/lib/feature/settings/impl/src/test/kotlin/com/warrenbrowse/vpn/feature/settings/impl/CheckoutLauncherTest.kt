package com.warrenbrowse.vpn.feature.settings.impl

import androidx.compose.ui.platform.UriHandler
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * Every in-app purchase opens the web checkout through [openCheckout], so the store build's refusal
 * holds even for a button a screen forgot to hide.
 */
class CheckoutLauncherTest {

    private val opened = mutableListOf<String>()
    private val browser =
        object : UriHandler {
            override fun openUri(uri: String) {
                opened += uri
            }
        }

    @Test
    fun `the store build never opens the checkout`() {
        val claim = browser.openCheckout(STORE_BUILD, CHECKOUT, PUBKEY)

        assertNull(claim)
        assertTrue(opened.isEmpty(), "opened $opened")
    }

    @Test
    fun `a build that sells in the app opens the checkout bound to the claim it returns`() {
        val claim = browser.openCheckout(SELLING_BUILD, CHECKOUT, PUBKEY)

        // The short address rides in the fragment, for the landing page only.
        assertNotNull(claim)
        assertEquals(listOf("${claim!!.checkoutUrl(CHECKOUT)}#acct=5Grwva%E2%80%A6GKutQY"), opened)
    }

    private companion object {
        val STORE_BUILD = WarrenProductFlags(isBeta = false, offersPurchase = false)
        val SELLING_BUILD = WarrenProductFlags(isBeta = false, offersPurchase = true)
        const val CHECKOUT = "https://checkout.warrenbrowse.com/"
        const val PUBKEY = "5GrwvaEF5zXb26Fz9rcQpDWS57CtERHpNehXCPcNoHGKutQY"
    }
}

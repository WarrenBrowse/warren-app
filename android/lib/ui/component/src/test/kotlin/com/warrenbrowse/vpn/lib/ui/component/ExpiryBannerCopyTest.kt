package com.warrenbrowse.vpn.lib.ui.component

import com.warrenbrowse.vpn.lib.ui.resource.R
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/**
 * The line of the home expiry banner. A build that sells in the app ends it with "Buy more credit";
 * the store build may not ask for a purchase it cannot take through Play, so it states the
 * remaining time alone.
 */
class ExpiryBannerCopyTest {

    @Test
    fun `a build that sells in the app asks to buy more credit`() {
        assertEquals(
            R.string.connect_subscription_expired,
            expiredBannerMessage(offersPurchase = true),
        )
        assertEquals(
            R.plurals.connect_subscription_expires_in,
            expiringBannerMessage(offersPurchase = true),
        )
    }

    @Test
    fun `the store build states the remaining time without asking to buy`() {
        assertEquals(
            R.string.account_credit_has_expired,
            expiredBannerMessage(offersPurchase = false),
        )
        assertEquals(R.plurals.home_days_left, expiringBannerMessage(offersPurchase = false))
    }
}

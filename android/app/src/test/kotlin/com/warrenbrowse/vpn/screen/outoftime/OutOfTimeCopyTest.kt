package com.warrenbrowse.vpn.screen.outoftime

import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.ui.resource.R
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

/**
 * What the out-of-time screen says and offers on each build. A beta build sells nothing and offers
 * its refresh, so the body must not send the user to the checkout or to a voucher (desktop
 * `outOfTimeRecoveryHint`). The store build sells nothing either, because the Play Payments policy
 * forbids pointing at a payment method other than Play's: it keeps the voucher and a re-check of
 * time bought elsewhere, and names no purchase.
 */
class OutOfTimeCopyTest {

    @Test
    fun `a build that sells time offers buying credit or a voucher`() {
        assertEquals(
            R.string.out_of_time_recovery_browser,
            outOfTimeRecoveryHint(SELLING_BUILD, isBlocked = false),
        )
    }

    @Test
    fun `a beta build offers neither credit nor a voucher`() {
        assertNull(outOfTimeRecoveryHint(BETA_BUILD, isBlocked = false))
    }

    @Test
    fun `the store build's body points at no website`() {
        assertNull(outOfTimeRecoveryHint(STORE_BUILD, isBlocked = false))
    }

    @Test
    fun `every build asks to disconnect while blocked, the refresh needs the network too`() {
        for (build in listOf(BETA_BUILD, SELLING_BUILD, STORE_BUILD)) {
            assertEquals(
                R.string.out_of_time_recovery_disconnect,
                outOfTimeRecoveryHint(build, isBlocked = true),
            )
        }
    }

    @Test
    fun `a build that sells time offers buying credit, the payment re-check and a voucher`() {
        assertEquals(
            OutOfTimeActions(
                buysCredit = true,
                recheckLabel = R.string.out_of_time_completed_payment,
                redeemsVoucher = true,
                refreshesBetaAccess = false,
            ),
            outOfTimeActions(SELLING_BUILD, isBlocked = false),
        )
    }

    @Test
    fun `the store build offers a voucher and a re-check, and never a purchase`() {
        assertEquals(
            OutOfTimeActions(
                buysCredit = false,
                recheckLabel = R.string.out_of_time_check_again,
                redeemsVoucher = true,
                refreshesBetaAccess = false,
            ),
            outOfTimeActions(STORE_BUILD, isBlocked = false),
        )
        assertFalse(outOfTimeActions(STORE_BUILD, isBlocked = true).buysCredit)
    }

    @Test
    fun `a beta build offers its refresh and nothing to buy or redeem`() {
        assertEquals(
            OutOfTimeActions(
                buysCredit = false,
                recheckLabel = null,
                redeemsVoucher = false,
                refreshesBetaAccess = true,
            ),
            outOfTimeActions(BETA_BUILD, isBlocked = false),
        )
    }

    @Test
    fun `no re-check is offered while blocked, it would dead-end`() {
        assertNull(outOfTimeActions(SELLING_BUILD, isBlocked = true).recheckLabel)
        assertNull(outOfTimeActions(STORE_BUILD, isBlocked = true).recheckLabel)
    }

    private companion object {
        val BETA_BUILD = WarrenProductFlags(isBeta = true, offersPurchase = true)
        val SELLING_BUILD = WarrenProductFlags(isBeta = false, offersPurchase = true)
        val STORE_BUILD = WarrenProductFlags(isBeta = false, offersPurchase = false)
    }
}

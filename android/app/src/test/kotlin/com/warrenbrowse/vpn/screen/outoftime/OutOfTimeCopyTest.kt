package com.warrenbrowse.vpn.screen.outoftime

import com.warrenbrowse.vpn.lib.ui.resource.R
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

/**
 * The sentence after "You have no more VPN time left on this account." A beta build sells
 * nothing and offers its refresh under the body, so the body must not send the user to the
 * checkout or to a voucher (desktop `outOfTimeRecoveryHint`).
 */
class OutOfTimeCopyTest {

    @Test
    fun `a build that sells time offers buying credit or a voucher`() {
        assertEquals(
            R.string.out_of_time_recovery_browser,
            outOfTimeRecoveryHint(isBeta = false, isBlocked = false),
        )
    }

    @Test
    fun `a beta build offers neither credit nor a voucher`() {
        assertNull(outOfTimeRecoveryHint(isBeta = true, isBlocked = false))
    }

    @Test
    fun `every build asks to disconnect while blocked, the refresh needs the network too`() {
        assertEquals(
            R.string.out_of_time_recovery_disconnect,
            outOfTimeRecoveryHint(isBeta = true, isBlocked = true),
        )
        assertEquals(
            R.string.out_of_time_recovery_disconnect,
            outOfTimeRecoveryHint(isBeta = false, isBlocked = true),
        )
    }
}

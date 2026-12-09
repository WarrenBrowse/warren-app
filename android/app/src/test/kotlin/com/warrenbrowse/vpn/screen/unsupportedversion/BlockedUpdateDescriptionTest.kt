package com.warrenbrowse.vpn.screen.unsupportedversion

import com.warrenbrowse.vpn.R
import kotlin.test.assertEquals
import org.junit.jupiter.api.Test

class BlockedUpdateDescriptionTest {
    @Test
    fun `an account the API refuses for this build is told why`() {
        assertEquals(R.string.account_update_required, blockedUpdateDescription(true))
    }

    @Test
    fun `a build the manifest retired keeps the generic explanation`() {
        assertEquals(R.string.update_required_description, blockedUpdateDescription(false))
    }
}

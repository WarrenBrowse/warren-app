package com.warrenbrowse.vpn.feature.login.impl

import com.warrenbrowse.vpn.lib.ui.resource.R
import kotlin.test.assertEquals
import kotlin.test.assertNull
import org.junit.jupiter.api.Test

class AccountClosedNoticeTest {
    @Test
    fun `the login screen says the account moved after an account_closed logout`() {
        assertEquals(R.string.account_closed, accountClosedNotice(accountClosed = true))
    }

    @Test
    fun `the login screen says nothing of it otherwise`() {
        assertNull(accountClosedNotice(accountClosed = false))
    }
}

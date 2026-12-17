package com.warrenbrowse.vpn.feature.settings.impl

import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.usecase.WarrenDeleteAccountOutcome
import com.warrenbrowse.vpn.lib.usecase.WarrenLogoutOutcome
import kotlin.test.assertEquals
import kotlin.test.assertNull
import org.junit.jupiter.api.Test

class AccountDeletionErrorTest {

    @Test
    fun `a deleted account leaves no error behind`() {
        assertNull(accountDeletionError(WarrenDeleteAccountOutcome.Deleted))
    }

    @Test
    fun `an account the server kept says nothing changed`() {
        assertEquals(
            R.string.account_delete_failed,
            accountDeletionError(WarrenDeleteAccountOutcome.NotDeleted),
        )
    }

    @Test
    fun `a deleted account whose wallet stayed asks for a logout`() {
        assertEquals(
            R.string.account_deleted_logout_failed,
            accountDeletionError(
                WarrenDeleteAccountOutcome.DeletedWalletKept(WarrenLogoutOutcome.TunnelStillUp),
            ),
        )
    }
}

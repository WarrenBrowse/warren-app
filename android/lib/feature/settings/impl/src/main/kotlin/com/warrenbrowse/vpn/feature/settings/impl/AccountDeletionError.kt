package com.warrenbrowse.vpn.feature.settings.impl

import androidx.annotation.StringRes
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.usecase.WarrenDeleteAccountOutcome

/**
 * The error line an account deletion leaves on the account screen, `null` once the account left the
 * server and this device.
 */
@StringRes
internal fun accountDeletionError(outcome: WarrenDeleteAccountOutcome): Int? =
    when (outcome) {
        WarrenDeleteAccountOutcome.Deleted -> null
        WarrenDeleteAccountOutcome.NotDeleted -> R.string.account_delete_failed
        is WarrenDeleteAccountOutcome.DeletedWalletKept -> R.string.account_deleted_logout_failed
    }

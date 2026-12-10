package com.warrenbrowse.vpn.feature.login.impl

import androidx.annotation.StringRes
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * What the login screen says after the app logged the wallet out because the API answered that its
 * account moved to another recovery phrase, or `null` when it did not.
 */
@StringRes
internal fun accountClosedNotice(accountClosed: Boolean): Int? =
    if (accountClosed) R.string.account_closed else null

package com.warrenbrowse.vpn.screen.outoftime

import androidx.annotation.StringRes
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * The sentence the out-of-time body adds after
 * [R.string.account_credit_has_expired], or null for none (desktop
 * `outOfTimeRecoveryHint`). A beta build sells nothing and offers its refresh
 * under the body, so naming the checkout or a voucher there would contradict
 * it. While the kill switch blocks, every build needs the disconnect step
 * first: the refresh reaches the API like a purchase does.
 */
@StringRes
internal fun outOfTimeRecoveryHint(isBeta: Boolean, isBlocked: Boolean): Int? =
    when {
        isBlocked -> R.string.out_of_time_recovery_disconnect
        isBeta -> null
        else -> R.string.out_of_time_recovery_browser
    }

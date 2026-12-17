package com.warrenbrowse.vpn.screen.outoftime

import androidx.annotation.StringRes
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * The sentence the out-of-time body adds after [R.string.account_credit_has_expired], or null for
 * none (desktop `outOfTimeRecoveryHint`). A beta build sells nothing and offers its refresh under
 * the body, so naming the checkout or a voucher there would contradict it. The Play build sells
 * nothing in the app either ([WarrenProductFlags.offersPurchase]) and may not point at the website,
 * so its buttons speak for themselves. While the kill switch blocks, every build needs the
 * disconnect step first: the refresh reaches the API like a purchase does.
 */
@StringRes
internal fun outOfTimeRecoveryHint(flags: WarrenProductFlags, isBlocked: Boolean): Int? =
    when {
        isBlocked -> R.string.out_of_time_recovery_disconnect
        flags.isBeta || !flags.offersPurchase -> null
        else -> R.string.out_of_time_recovery_browser
    }

/**
 * The ways back the out-of-time screen offers under its body, besides the disconnect it shows while
 * the kill switch blocks. A beta build only refreshes its free access. The others redeem a voucher
 * and re-check the account, a check that would dead-end while blocked; only a build that sells in
 * the app also buys credit, and only there does the re-check speak of a payment.
 */
internal data class OutOfTimeActions(
    val buysCredit: Boolean,
    @param:StringRes val recheckLabel: Int?,
    val redeemsVoucher: Boolean,
    val refreshesBetaAccess: Boolean,
)

internal fun outOfTimeActions(flags: WarrenProductFlags, isBlocked: Boolean): OutOfTimeActions =
    if (flags.isBeta) {
        OutOfTimeActions(
            buysCredit = false,
            recheckLabel = null,
            redeemsVoucher = false,
            refreshesBetaAccess = true,
        )
    } else {
        OutOfTimeActions(
            buysCredit = flags.offersPurchase,
            recheckLabel =
                when {
                    isBlocked -> null
                    flags.offersPurchase -> R.string.out_of_time_completed_payment
                    else -> R.string.out_of_time_check_again
                },
            redeemsVoucher = true,
            refreshesBetaAccess = false,
        )
    }

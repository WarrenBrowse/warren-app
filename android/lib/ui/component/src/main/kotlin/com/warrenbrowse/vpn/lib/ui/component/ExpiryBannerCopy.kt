package com.warrenbrowse.vpn.lib.ui.component

import androidx.annotation.PluralsRes
import androidx.annotation.StringRes
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * The line under the expired title of the home expiry banner. Only a build that sells in the app
 * ends it with "Buy more credit": the Play build may not ask for a purchase outside Play Billing,
 * so it states the lapse alone.
 */
@StringRes
internal fun expiredBannerMessage(offersPurchase: Boolean): Int =
    if (offersPurchase) R.string.connect_subscription_expired
    else R.string.account_credit_has_expired

/**
 * The days-left line under the expires-soon title, with the same rule as [expiredBannerMessage].
 */
@PluralsRes
internal fun expiringBannerMessage(offersPurchase: Boolean): Int =
    if (offersPurchase) R.plurals.connect_subscription_expires_in else R.plurals.home_days_left
